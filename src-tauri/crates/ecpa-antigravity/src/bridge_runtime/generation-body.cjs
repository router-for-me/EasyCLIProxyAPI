'use strict';

// Reads /v1internal:streamGenerateContent JSON requests without capping official traffic at
// an in-memory buffer limit. Small payloads stay in RAM; larger uploads spill to a private
// temporary file while a streaming JSON scanner extracts `model` / `request.model` in O(1) RAM.
const { randomUUID } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { bodyTooLargeError, MAX_REQUEST_BODY } = require('./http-body.cjs');

const DEFAULT_SPOOL_THRESHOLD = 16 * 1024 * 1024;
const MAX_KEY_BYTES = 64;
const MAX_MODEL_BYTES = 4096;
const MAX_SKIP_DEPTH = 8192;
const NON_STRING = Symbol('non-string');
const INVALID = Symbol('invalid');
const WINDOWS_DELETE_ON_CLOSE = 0x0040;

const isWhitespace = b => b === 0x20 || b === 0x09 || b === 0x0a || b === 0x0d;
const isPrimitiveStart = b => (b >= 0x30 && b <= 0x39) || b === 0x2d || b === 0x74 || b === 0x66 || b === 0x6e;
const isPrimitiveByte = b => (b >= 0x30 && b <= 0x39) || (b >= 0x61 && b <= 0x7a) || b === 0x45 || b === 0x2e || b === 0x2b || b === 0x2d;
const isCompoundTokenByte = b => isWhitespace(b) || b === 0x3a || b === 0x2c || isPrimitiveByte(b);
const isDelimiter = b => isWhitespace(b) || b === 0x2c || b === 0x7d || b === 0x5d;

function parseJsonString(bytes) {
  try {
    return JSON.parse('"' + Buffer.from(bytes).toString('utf8') + '"');
  } catch {
    return INVALID;
  }
}

function createJsonModelScanner() {
  let phase = 'start';
  let depth = 0;
  let inRequest = false;
  let currentKey = null;
  let topModel;
  let requestModel;
  let invalid = false;
  let overflowed = false;
  let escape = false;
  let capture = [];
  let captureTooLong = false;
  const skipStack = [];

  function setModel(value) {
    if (depth === 1) topModel = value;
    else if (depth === 2 && inRequest) requestModel = value;
  }

  function closeTrackedObject() {
    if (depth === 2) {
      depth = 1;
      inRequest = false;
      phase = 'obj_comma_or_end';
    } else {
      depth = 0;
      phase = 'done';
    }
  }

  function startSkipValue(byte) {
    if (byte === 0x22) { escape = false; phase = 'skip_str'; return true; }
    if (byte === 0x7b || byte === 0x5b) { skipStack.push(byte === 0x7b ? 0x7d : 0x5d); phase = 'skip_compound'; return true; }
    if (isPrimitiveStart(byte)) { phase = 'skip_prim'; return true; }
    return false;
  }

  function startValue(byte) {
    if (depth === 1 && currentKey === 'request') {
      requestModel = undefined;
      if (byte === 0x7b) { depth = 2; inRequest = true; phase = 'obj_key_or_end'; return true; }
      return startSkipValue(byte);
    }
    if (currentKey === 'model') {
      if (byte === 0x22) { capture = []; captureTooLong = false; escape = false; phase = 'model_str'; return true; }
      if (byte === 0x6e) { capture = [byte]; phase = 'model_null'; return true; }
      setModel(NON_STRING);
      return startSkipValue(byte);
    }
    return startSkipValue(byte);
  }

  function captureByte(byte, maxBytes) {
    if (escape) {
      if (byte < 0x20) return false;
      if (!captureTooLong) { if (capture.length < maxBytes) capture.push(byte); else captureTooLong = true; }
      escape = false;
      return true;
    }
    if (byte === 0x5c) {
      if (!captureTooLong) { if (capture.length < maxBytes) capture.push(byte); else captureTooLong = true; }
      escape = true;
      return true;
    }
    if (byte < 0x20) return false;
    if (!captureTooLong) { if (capture.length < maxBytes) capture.push(byte); else captureTooLong = true; }
    return true;
  }

  function push(chunk) {
    if (invalid) return;
    const len = chunk.length;
    for (let i = 0; i < len; i++) {
      const byte = chunk[i];
      if (phase === 'skip_str') {
        if (escape) { if (byte < 0x20) { invalid = true; return; } escape = false; continue; }
        while (i < len) {
          const c = chunk[i];
          if (c === 0x22) { phase = skipStack.length ? 'skip_compound' : 'obj_comma_or_end'; break; }
          if (c === 0x5c) { escape = true; break; }
          if (c < 0x20) { invalid = true; return; }
          i++;
        }
        continue;
      }
      if (phase === 'skip_compound') {
        if (byte === 0x22) { escape = false; phase = 'skip_str'; }
        else if (byte === 0x7b || byte === 0x5b) {
          if (skipStack.length >= MAX_SKIP_DEPTH) { invalid = true; return; }
          skipStack.push(byte === 0x7b ? 0x7d : 0x5d);
        } else if (byte === 0x7d || byte === 0x5d) {
          if (skipStack.pop() !== byte) { invalid = true; return; }
          if (!skipStack.length) phase = 'obj_comma_or_end';
        } else if (!isCompoundTokenByte(byte)) { invalid = true; return; }
        continue;
      }
      if (phase === 'skip_prim') {
        if (isDelimiter(byte)) { phase = 'obj_comma_or_end'; i--; }
        else if (!isPrimitiveByte(byte)) { invalid = true; return; }
        continue;
      }
      if (phase === 'key_str') {
        if (!escape && byte === 0x22) {
          if (captureTooLong) currentKey = null;
          else {
            const decoded = parseJsonString(capture);
            if (decoded === INVALID) { invalid = true; return; }
            currentKey = decoded === 'model' || (depth === 1 && decoded === 'request') ? decoded : null;
          }
          capture = [];
          phase = 'colon';
        } else if (!captureByte(byte, MAX_KEY_BYTES)) { invalid = true; return; }
        continue;
      }
      if (phase === 'model_str') {
        if (!escape && byte === 0x22) {
          if (captureTooLong) { overflowed = true; setModel(NON_STRING); }
          else {
            const decoded = parseJsonString(capture);
            if (decoded === INVALID) { invalid = true; return; }
            setModel(decoded);
          }
          capture = [];
          phase = 'obj_comma_or_end';
        } else if (!captureByte(byte, MAX_MODEL_BYTES)) { invalid = true; return; }
        continue;
      }
      if (phase === 'model_null') {
        if (isDelimiter(byte)) {
          if (Buffer.from(capture).toString('ascii') !== 'null') { invalid = true; return; }
          setModel(null);
          capture = [];
          phase = 'obj_comma_or_end';
          i--;
        } else if (capture.length < 4 && isPrimitiveByte(byte)) capture.push(byte);
        else { invalid = true; return; }
        continue;
      }
      if (isWhitespace(byte)) continue;
      if (phase === 'start') {
        if (byte !== 0x7b) { invalid = true; return; }
        depth = 1;
        phase = 'obj_key_or_end';
      } else if (phase === 'obj_key_or_end') {
        if (byte === 0x7d) closeTrackedObject();
        else if (byte === 0x22) { capture = []; captureTooLong = false; escape = false; phase = 'key_str'; }
        else { invalid = true; return; }
      } else if (phase === 'obj_key') {
        if (byte !== 0x22) { invalid = true; return; }
        capture = []; captureTooLong = false; escape = false; phase = 'key_str';
      } else if (phase === 'colon') {
        if (byte !== 0x3a) { invalid = true; return; }
        phase = 'value';
      } else if (phase === 'value') {
        if (!startValue(byte)) { invalid = true; return; }
      } else if (phase === 'obj_comma_or_end') {
        if (byte === 0x2c) phase = 'obj_key';
        else if (byte === 0x7d) closeTrackedObject();
        else { invalid = true; return; }
      } else if (phase === 'done') {
        invalid = true;
        return;
      }
    }
  }

  return {
    push,
    topLevelModel() { return !invalid && typeof topModel === 'string' ? topModel : undefined; },
    finish() {
      if (invalid || phase !== 'done') return { model: undefined, valid: false, overflowed };
      const resolved = topModel !== undefined && topModel !== null ? topModel : requestModel;
      return { model: typeof resolved === 'string' ? resolved : undefined, valid: true, overflowed };
    },
  };
}

async function writeFull(handle, buffer, position) {
  let offset = 0;
  while (offset < buffer.length) {
    const { bytesWritten } = await handle.write(buffer, offset, buffer.length - offset, position + offset);
    if (!bytesWritten) throw new Error('Short write while spooling request body');
    offset += bytesWritten;
  }
}

async function openSpool(spoolDir = os.tmpdir()) {
  const filePath = path.join(spoolDir, `ecpa-proxy-${process.pid}-${randomUUID()}.tmp`);
  const { O_CREAT, O_EXCL, O_RDWR } = fs.constants;
  const windows = process.platform === 'win32';
  const flags = O_CREAT | O_EXCL | O_RDWR | (windows ? WINDOWS_DELETE_ON_CLOSE : 0);
  const handle = await fs.promises.open(filePath, flags, 0o600);
  if (!windows) {
    try {
      await fs.promises.unlink(filePath);
    } catch (error) {
      await handle.close().catch(reportSpoolCleanupError);
      throw error;
    }
  }
  let size = 0;
  let activeStream;
  let closing;

  async function close() {
    closing ??= (async () => {
      if (activeStream && !activeStream.closed) {
        const closed = new Promise(resolve => activeStream.once('close', resolve));
        activeStream.destroy();
        await closed;
      }
      await handle.close();
    })();
    return closing;
  }

  return {
    get size() { return size; },
    async append(chunk) {
      if (!chunk.length) return;
      await writeFull(handle, chunk, size);
      size += chunk.length;
    },
    async readBuffer() {
      const buffer = Buffer.allocUnsafe(size);
      let offset = 0;
      while (offset < size) {
        const { bytesRead } = await handle.read(buffer, offset, size - offset, offset);
        if (!bytesRead) throw new Error('Unexpected EOF while reading spooled request body');
        offset += bytesRead;
      }
      return buffer;
    },
    createReadStream() {
      activeStream = handle.createReadStream({ start: 0, autoClose: false });
      return activeStream;
    },
    close,
  };
}

function reportSpoolCleanupError(error) {
  const code = /^[A-Z0-9_]{1,32}$/.test(error.code || '') ? error.code : 'INTERNAL_ERROR';
  console.error(`[ecpa-antigravity] Could not close temporary generation upload (${code})`);
}

async function readGenerationBody(request, {
  external,
  externalLimit = MAX_REQUEST_BODY,
  memoryLimit = Math.min(DEFAULT_SPOOL_THRESHOLD, externalLimit),
  spoolDir,
} = {}) {
  const declared = Number(request.headers['content-length']);
  const scanner = createJsonModelScanner();
  let chunks = [];
  let size = 0;
  let spool;

  const isOversizedExternal = () => {
    const candidate = scanner.topLevelModel();
    return Boolean(candidate && external?.matches(candidate) && (declared > externalLimit || size > externalLimit));
  };

  try {
    for await (const chunk of request.iterator({ destroyOnReturn: false })) {
      scanner.push(chunk);
      size += chunk.length;
      if (isOversizedExternal()) throw bodyTooLargeError();
      if (!spool && (size > memoryLimit || declared > memoryLimit)) {
        spool = await openSpool(spoolDir);
        for (const buffered of chunks) await spool.append(buffered);
        chunks = undefined;
      }
      if (spool) await spool.append(chunk);
      else chunks.push(chunk);
    }
    if (!request.complete) {
      throw Object.assign(new Error('Request aborted'), { code: 'REQUEST_ABORTED' });
    }
    const { model, valid, overflowed } = scanner.finish();
    const matchedExternal = Boolean(valid && external?.matches(model));
    if (matchedExternal && size > externalLimit) throw bodyTooLargeError();
    if (!spool) {
      return {
        kind: 'memory',
        body: Buffer.concat(chunks, size),
        size, model, valid, overflowed,
        close: () => Promise.resolve(),
      };
    }
    return {
      kind: 'file',
      size, model, valid, overflowed,
      readBuffer: () => spool.readBuffer(),
      createReadStream: () => spool.createReadStream(),
      close: () => spool.close(),
    };
  } catch (error) {
    await spool?.close().catch(reportSpoolCleanupError);
    throw error;
  }
}

module.exports = { DEFAULT_SPOOL_THRESHOLD, createJsonModelScanner, readGenerationBody, reportSpoolCleanupError };
