'use strict';

const { randomUUID } = require('node:crypto');
const { performance } = require('node:perf_hooks');
const { setTimeout: sleep } = require('node:timers/promises');
const {
  postStream, reportTransportFailure, isTransientStreamError, STREAM_RETRIES, EMPTY_OUTPUT_RETRIES, RETRY_DELAY_MS,
} = require('./provider-transport.cjs');
const { withProviderDetails } = require('./model-provider-error.cjs');
const { sseData, responseFrames } = require('./provider-stream.cjs');

const LOOPBACK_HOSTS = new Set(['localhost', '127.0.0.1', '::1', '[::1]']);

function isLoopbackHost(hostname) {
  const lower = String(hostname || '').toLowerCase();
  return LOOPBACK_HOSTS.has(lower) || lower.endsWith('.localhost') || /^127\.\d+\.\d+\.\d+$/.test(lower);
}

// Plain HTTP is accepted only for loopback, private/LAN addresses, and local-only hostnames.
function isPrivateHost(hostname) {
  if (isLoopbackHost(hostname)) return true;
  const lower = String(hostname || '').toLowerCase();
  if (lower.startsWith('[')) return /^\[(f[cd][0-9a-f]{2}:|fe[89ab][0-9a-f]:)/.test(lower);
  const address = /^(\d+)\.(\d+)\.\d+\.\d+$/.exec(lower);
  if (!address) return !lower.includes('.') || /\.(local|internal|home\.arpa)$/.test(lower);
  const first = Number(address[1]);
  const second = Number(address[2]);
  return first === 10 || (first === 172 && second >= 16 && second <= 31) ||
    (first === 192 && second === 168) || (first === 169 && second === 254);
}

function normalizeBaseUrl(baseUrl) {
  const url = new URL(baseUrl);
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && isPrivateHost(url.hostname))) {
    throw new Error('接口地址需使用 HTTPS；未加密的 HTTP 仅限本机和内网地址。');
  }
  if (url.username || url.password || url.search || url.hash) {
    throw new Error('The model endpoint must not contain credentials, a query, or a fragment');
  }
  return url.href.replace(/\/+$/, '');
}

const INTEGER_KEYWORDS = new Set([
  'minItems', 'maxItems', 'minLength', 'maxLength', 'minProperties', 'maxProperties',
]);
const SUBSCHEMA_KEYS = new Set([
  'items', 'additionalProperties', 'additionalItems', 'unevaluatedProperties', 'unevaluatedItems',
  'contains', 'not', 'if', 'then', 'else', 'propertyNames', 'contentSchema',
]);
const SUBSCHEMA_ARRAY_KEYS = new Set(['allOf', 'anyOf', 'oneOf', 'prefixItems']);
const SUBSCHEMA_MAP_KEYS = new Set([
  'properties', 'patternProperties', '$defs', 'definitions', 'dependentSchemas', 'dependencies',
]);

function isPlainObject(value) {
  if (!value || typeof value !== 'object') return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function schemaForOpenAI(schema) {
  if (!schema || typeof schema !== 'object' || Array.isArray(schema)) return schema;
  return Object.fromEntries(Object.entries(schema).map(([key, value]) => {
    if (key === 'type' && typeof value === 'string') return [key, value.toLowerCase()];
    if (key === 'type' && Array.isArray(value)) {
      return [key, value.map((type) => typeof type === 'string' ? type.toLowerCase() : type)];
    }
    if (INTEGER_KEYWORDS.has(key) && typeof value === 'string' && /^\d+$/.test(value)) return [key, Number(value)];
    if ((key === 'items' || SUBSCHEMA_ARRAY_KEYS.has(key)) && Array.isArray(value)) {
      return [key, value.map(schemaForOpenAI)];
    }
    if (SUBSCHEMA_KEYS.has(key)) return [key, schemaForOpenAI(value)];
    if (SUBSCHEMA_MAP_KEYS.has(key) && isPlainObject(value)) {
      return [key, Object.fromEntries(Object.entries(value).map(([name, subschema]) => [name, schemaForOpenAI(subschema)]))];
    }
    return [key, value];
  }));
}

const RASTER_IMAGE_MIMES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
const TEXT_INLINE_MIMES = new Set(['application/json', 'application/xml', 'application/javascript', 'image/svg+xml']);

function baseMimeType(mimeType) {
  if (typeof mimeType !== 'string') return '';
  const base = mimeType.split(';')[0].trim().toLowerCase();
  return base === 'image/jpg' ? 'image/jpeg' : base;
}

function isTextInlineMime(mime) {
  return mime.startsWith('text/') || TEXT_INLINE_MIMES.has(mime);
}

function textAttachment(data, mimeType) {
  const bytes = Buffer.from(data, 'base64');
  const charset = /;\s*charset\s*=\s*(?:"([^"]+)"|([^;\s]+))/i.exec(mimeType);
  let encoding = charset?.[1] ?? charset?.[2] ?? 'utf-8';
  const bom = bytes.subarray(0, 4).toString('hex');
  if (bom === '0000feff' || bom === 'fffe0000') throw new Error('Unsupported text attachment encoding');
  if (bom.startsWith('fffe')) encoding = 'utf-16le';
  else if (bom.startsWith('feff')) encoding = 'utf-16be';
  else if (bom.startsWith('efbbbf')) encoding = 'utf-8';
  try {
    return new TextDecoder(encoding.trim(), { fatal: true }).decode(bytes);
  } catch (error) {
    const message = error instanceof RangeError ? 'Unsupported text attachment encoding' : 'Text attachment contains invalid encoded bytes';
    throw new Error(message, { cause: error });
  }
}

function contentParts(parts) {
  return parts.map((part) => {
    if (typeof part.text === 'string') return { type: 'text', text: part.text };
    const { data, mimeType, displayName } = part.inlineData ?? {};
    if (typeof data !== 'string') throw new Error('The selected provider does not support this message attachment');
    const mime = baseMimeType(mimeType);
    if (RASTER_IMAGE_MIMES.has(mime)) {
      return { type: 'image_url', image_url: { url: `data:${mime};base64,${data}` } };
    }
    if (isTextInlineMime(mime)) {
      const text = textAttachment(data, mimeType);
      const label = displayName ? `${displayName} (${mime})` : mime;
      return { type: 'text', text: `[${label}]\n${text}`, attachment: true };
    }
    throw new Error('The selected provider does not support this message attachment');
  });
}

function compactContent(parts) {
  if (parts.some(part => part.type === 'image_url')) {
    return parts.map(part => part.type === 'text' ? { type: 'text', text: part.text } : part);
  }
  let content = '';
  let previousAttachment = false;
  for (const part of parts) {
    if (content && (part.attachment || previousAttachment) && !content.endsWith('\n')) content += '\n';
    content += part.text;
    previousAttachment = part.attachment;
  }
  return content;
}

function plainSystemInstructionText(parts) {
  let text = '';
  for (const part of parts) {
    if (typeof part.text !== 'string') return;
    text += part.text;
  }
  return text;
}

function modelThoughtKind(part) {
  if (part.thought && typeof part.text === 'string') return 'text';
  if ((part.thought || typeof part.thoughtSignature === 'string') &&
      Object.keys(part).every(key => key === 'thought' || key === 'thoughtSignature')) return 'standalone';
}

function systemInstructionText(parts) {
  const plain = plainSystemInstructionText(parts);
  if (plain !== undefined) return plain;
  const parsed = contentParts(parts);
  if (parsed.some(part => part.type !== 'text' || part.attachment)) {
    throw new Error('System instructions must contain text');
  }
  return compactContent(parsed);
}

function messagesFor(request, historyUpdates = [], updateRole = 'user', stringifyToolValue = JSON.stringify) {
  const messages = [];
  const pendingCalls = [];
  const pendingUserParts = [];
  let callNumber = 0;
  if (request.systemInstruction?.parts?.length) {
    messages.push({ role: 'system', content: systemInstructionText(request.systemInstruction.parts) });
  }

  function addToolResult(result) {
    const position = pendingCalls.findIndex((call) =>
      result.id ? call.id === result.id : call.name === result.name);
    if (position < 0) throw new Error('A tool result has no matching call in the conversation');
    const [call] = pendingCalls.splice(position, 1);
    const value = result.response;
    const content = typeof value === 'string' ? value : stringifyToolValue(value ?? {});
    messages.push({ role: 'tool', tool_call_id: call.id, content });
    if (result.parts?.length) pendingUserParts.push(...contentParts(result.parts));
  }

  function flushUserParts() {
    if (pendingCalls.length || !pendingUserParts.length) return;
    messages.push({ role: 'user', content: compactContent(pendingUserParts.splice(0)) });
  }

  const contents = request.contents || [];
  let nextUpdate = 0;
  for (let index = 0; index <= contents.length; index++) {
    const update = historyUpdates[nextUpdate];
    if (update?.after === index) {
      messages.push({ role: updateRole, content: update.text });
      nextUpdate++;
    }
    if (index === contents.length) break;
    const item = contents[index];
    if (item.role && item.role !== 'user' && item.role !== 'model') {
      throw new Error(`Unsupported message role: ${item.role}`);
    }
    const parts = [];
    for (const part of item.parts || []) {
      if (part.functionResponse) addToolResult(part.functionResponse);
      else parts.push(part);
    }
    if (item.role === 'model') {
      flushUserParts();
      if (!parts.length) continue;
      if (pendingCalls.length) throw new Error('The conversation has unfinished tool results');
      const calls = [];
      const text = [];
      const thought = [];
      for (const part of parts) {
        if (part.functionCall) {
          const { name, args, id } = part.functionCall;
          if (!name) throw new Error('A tool call in the conversation has no name');
          const callId = id || `call_history_${++callNumber}`;
          calls.push({ id: callId, type: 'function', function: { name, arguments: stringifyToolValue(args ?? {}) } });
          pendingCalls.push({ id: callId, name });
          continue;
        }
        const kind = modelThoughtKind(part);
        if (kind === 'text') thought.push(part.text);
        else if (!kind) text.push(...contentParts([part]));
      }
      const content = compactContent(text);
      if (!content && !calls.length && !thought.length) continue;
      const message = { role: 'assistant', content: content || null };
      if (thought.length) message.reasoning_content = thought.join('');
      if (calls.length) message.tool_calls = calls;
      messages.push(message);
      continue;
    }
    for (const part of parts) pendingUserParts.push(...contentParts([part]));
    flushUserParts();
  }
  if (pendingCalls.length) throw new Error('The conversation has unfinished tool results');
  return messages;
}

function toolsFor(request) {
  const declarations = [];
  for (const group of request.tools || []) {
    if (!Array.isArray(group.functionDeclarations)) {
      throw new Error('The selected provider does not support a requested tool');
    }
    for (const declaration of group.functionDeclarations) {
      if (!declaration.name) throw new Error('A requested tool has no name');
      declarations.push({
        type: 'function',
        function: {
          name: declaration.name,
          ...(declaration.description ? { description: declaration.description } : {}),
          parameters: declaration.parametersJsonSchema ?? (
            declaration.parameters == null ? { type: 'object', properties: {} } : schemaForOpenAI(declaration.parameters)
          ),
        },
      });
    }
  }
  return declarations;
}

const MAX_ERROR_BODY_BYTES = 16 * 1024;

async function shortErrorBody(body) {
  if (!body) return '';
  const reader = body.getReader();
  const chunks = [];
  let bytes = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return Buffer.concat(chunks, bytes).toString('utf8').trim();
      bytes += value.byteLength;
      if (bytes > MAX_ERROR_BODY_BYTES) {
        await reader.cancel();
        return '';
      }
      chunks.push(value);
    }
  } catch {
    return '';
  } finally {
    reader.releaseLock();
  }
}

function plainTextProblem(value) {
  const message = value.trim();
  return message && !'<{['.includes(message[0]) ? { message } : undefined;
}

async function readHttpProblem(response) {
  const contentType = response.headers.get('content-type')?.split(';', 1)[0].trim().toLowerCase();
  if (contentType === 'text/html' || contentType === 'application/xhtml+xml') {
    await response.body?.cancel().catch(() => {});
    return undefined;
  }
  const text = await shortErrorBody(response.body);
  if (!text) return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return contentType === 'text/plain' ? plainTextProblem(text) : undefined;
  }
}

async function httpError(response, apiKey, formatError) {
  const body = await readHttpProblem(response);
  const error = formatError
    ? formatError(body, response.status)
    : new Error(`Model provider returned HTTP ${response.status}`);
  const problem = typeof body === 'string' ? plainTextProblem(body) : body;
  return withProviderDetails(error, response, problem, apiKey);
}

async function requestProviderStream(url, init, {
  apiKey, formatError, onTransportFailure, onResponseHeaders, onChunk, canRetryStream,
  streamRetries = STREAM_RETRIES, emptyOutputRetries = EMPTY_OUTPUT_RETRIES, streamRetryDelay = RETRY_DELAY_MS, ...transport
}, consume) {
  const retryBudget = { postSend: 0 };
  let emptyRetries = 0;
  let emitted = false;
  async function emitChunk(chunk) {
    emitted = true;
    try {
      return await onChunk(chunk);
    } catch (error) {
      if (error && typeof error === 'object') error.downstreamFailure = true;
      throw error;
    }
  }
  for (;;) {
    const response = await postStream(url, init, {
      ...transport, delay: streamRetryDelay, onTransportFailure, retryBudget, postSendRetriesLimit: streamRetries,
    });
    onResponseHeaders?.(response.headers, response.status);
    const started = performance.now();
    if (!response.ok) {
      const error = await httpError(response, apiKey, formatError);
      init.signal?.throwIfAborted();
      reportTransportFailure(onTransportFailure, { stage: 'http_response', started, httpStatus: response.status });
      throw error;
    }
    try {
      if (!response.body) {
        throw Object.assign(new Error('The model provider returned an empty response · format=empty · end=EOF'), { transientStream: true });
      }
      return await consume(response, emitChunk);
    } catch (error) {
      init.signal?.throwIfAborted();
      const emptyOutput = error?.downstreamFailure !== true && error?.code === 'MODEL_OUTPUT_EMPTY';
      const transient = !emptyOutput && isTransientStreamError(error);
      const canRetry = retryBudget.postSend < streamRetries && (canRetryStream?.() ?? !emitted);
      let retry;
      if (canRetry && transient) retry = 'stream_reset';
      else if (canRetry && emptyOutput && emptyRetries < emptyOutputRetries) retry = 'empty_output';
      if (!error?.downstreamFailure) {
        reportTransportFailure(onTransportFailure, { stage: 'response_stream', started, error, httpStatus: response.status, retry });
      }
      if (!retry) {
        const failure = withProviderDetails(error, response, undefined, apiKey);
        if (transient) failure.transientStreamFailure = true;
        throw failure;
      }
      if (emptyOutput) emptyRetries++;
      const attempt = ++retryBudget.postSend;
      console.error(`[ecpa-antigravity] Model stream failed before output; retry=${retry} attempt=${attempt}.`);
      await sleep(streamRetryDelay * 2 ** (attempt - 1), undefined, { signal: init.signal });
    }
  }
}

const XAI_ORIGIN = 'https://api.x.ai';
const OPENCODE_HOST = 'opencode.ai';
const USER_AGENT = 'ecpa-antigravity';

function isOpencodeUrl(baseUrl) {
  if (!baseUrl) return false;
  try {
    const url = baseUrl instanceof URL ? baseUrl : new URL(baseUrl);
    return url.protocol === 'https:' &&
      (url.hostname === OPENCODE_HOST || url.hostname.endsWith(`.${OPENCODE_HOST}`));
  } catch {
    return false;
  }
}

function clientHeaders(connection, session) {
  const headers = { 'user-agent': USER_AGENT };
  if (!session) return headers;
  headers['x-session-id'] = session;
  try {
    const url = new URL(connection.baseUrl);
    if (url.origin === XAI_ORIGIN) headers['x-grok-conv-id'] = session;
    if (isOpencodeUrl(url)) headers['x-opencode-session'] = session;
  } catch { /* ignore invalid URL */ }
  return headers;
}

function generationSession(connection, session) {
  if (session) return session;
  if (isOpencodeUrl(connection?.baseUrl)) return `ecpa-agy-${randomUUID()}`;
  return undefined;
}

function responseChunk(parts, finishReason) {
  const candidate = { index: 0, content: { role: 'model', parts } };
  if (finishReason) candidate.finishReason = finishReason;
  return { candidates: [candidate] };
}

function cleanResponseField(value) {
  if (typeof value !== 'string') return undefined;
  const trimmed = value.trim();
  return trimmed || undefined;
}

function responseMetadataTracker(fallbackModel) {
  let modelVersion = cleanResponseField(fallbackModel);
  let responseId;
  return {
    observe(snapshot) {
      if (!snapshot || typeof snapshot !== 'object') return;
      const model = cleanResponseField(snapshot.model);
      if (model) modelVersion = model;
      const id = cleanResponseField(snapshot.id);
      if (id) responseId = id;
    },
    attach(chunk) {
      if (!modelVersion && !responseId) return chunk;
      return {
        ...chunk,
        ...(modelVersion ? { modelVersion } : {}),
        ...(responseId ? { responseId } : {}),
      };
    },
  };
}

module.exports = {
  isLoopbackHost, isPrivateHost, normalizeBaseUrl, messagesFor, toolsFor, sseData, responseFrames,
  responseChunk, responseMetadataTracker, requestProviderStream, clientHeaders, generationSession,
  modelThoughtKind, plainSystemInstructionText, httpError, postStream,
};
