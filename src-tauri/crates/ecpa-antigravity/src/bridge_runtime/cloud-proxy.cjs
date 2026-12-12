'use strict';

const http = require('node:http');
const https = require('node:https');
const path = require('node:path');
const { Inventory, MAX_SAMPLE, decodeBody, modelOf } = require('./cloud-inventory.cjs');
const { readBody, MAX_BODY, MAX_REQUEST_BODY } = require('./http-body.cjs');
const { DEFAULT_SPOOL_THRESHOLD, readGenerationBody, reportSpoolCleanupError } = require('./generation-body.cjs');
const bridge = require('./bridge-config.cjs');

const GENERATE_PATH = '/v1internal:streamGenerateContent';
const CATALOGUE_PATH = '/v1internal:fetchAvailableModels';
const EXPERIMENTS_PATH = '/v1internal:listExperiments';
const CATALOGUE_TIMEOUT_MS = 5000;
const UNCLASSIFIED_GENERATION = 'Could not identify the generation model';

const HOP_BY_HOP = new Set([
  'connection', 'keep-alive', 'proxy-authenticate', 'proxy-authorization', 'proxy-connection',
  'te', 'trailer', 'transfer-encoding', 'upgrade', 'host',
]);

function forwardedHeaders(rawHeaders, dropped = []) {
  const headers = [];
  for (let i = 0; i < rawHeaders.length; i += 2) {
    const name = rawHeaders[i].toLowerCase();
    if (!HOP_BY_HOP.has(name) && !dropped.includes(name)) headers.push(rawHeaders[i], rawHeaders[i + 1]);
  }
  return headers;
}

function isJson(contentType) {
  return /json/i.test(contentType || '');
}

function jsonBody(body, contentType) {
  if (!body.length || !isJson(contentType)) return undefined;
  try {
    return JSON.parse(body.toString('utf8'));
  } catch {
    return undefined;
  }
}

function hasContentEncoding(request) {
  const encoding = request.headers['content-encoding'];
  return typeof encoding === 'string' && encoding.trim() !== '' && encoding.trim().toLowerCase() !== 'identity';
}

function collectResponse(incoming, inventory, request) {
  const chunks = [];
  let size = 0;
  incoming.on('data', chunk => {
    size += chunk.length;
    if (size <= MAX_SAMPLE) chunks.push(chunk);
  });
  incoming.on('end', () => {
    if (size > MAX_SAMPLE) return;
    inventory.sampleResponse(request.method, request.url, Buffer.concat(chunks), incoming.headers);
  });
}

async function fetchExperimentCatalogue({ upstream, agent, inventory }, request, response, value) {
  const project = value?.project || value?.metadata?.duetProject;
  if (typeof project !== 'string' || !project) {
    throw Object.assign(new Error('Missing Cloud Code project'), { code: 'CLOUD_CATALOGUE_PROJECT_MISSING' });
  }
  const target = new URL(CATALOGUE_PATH, upstream);
  const client = target.protocol === 'https:' ? https : http;
  const body = JSON.stringify({ project });
  const headers = [
    'Host', target.host,
    ...forwardedHeaders(request.rawHeaders, ['content-type', 'content-encoding', 'content-length', 'x-goog-request-params']),
    'Content-Type', 'application/json', 'Content-Length', String(Buffer.byteLength(body)),
  ];
  const controller = new AbortController();
  const abort = () => controller.abort();
  response.once('close', abort);
  const deadline = AbortSignal.timeout(CATALOGUE_TIMEOUT_MS);
  const signal = AbortSignal.any([controller.signal, deadline]);
  let status = 'upstream-error';
  try {
    const incoming = await new Promise((resolve, reject) => {
      const outgoing = client.request(target, { method: 'POST', agent, headers, signal }, resolve);
      outgoing.on('error', reject);
      outgoing.end(body);
    });
    status = incoming.statusCode;
    if (status !== 200) {
      incoming.destroy();
      throw Object.assign(new Error('Unexpected Cloud Code catalogue status'), { statusCode: status });
    }
    const original = await readBody(incoming);
    return JSON.parse(decodeBody(original, incoming.headers['content-encoding'], MAX_BODY).toString('utf8'));
  } catch (error) {
    if (deadline.aborted) throw deadline.reason;
    throw error;
  } finally {
    response.off('close', abort);
    inventory.record({ method: 'POST', url: CATALOGUE_PATH, status });
  }
}

function rewriteResponse(incoming, response, inventory, request, rewrite, record) {
  const chunks = [];
  let size = 0;
  function rejectOversizedResponse() {
    record(502);
    response.writeHead(502, { 'content-type': 'application/json; charset=utf-8' });
    response.end(JSON.stringify({ error: { code: 502, message: 'Cloud response exceeds the proxy limit' } }));
  }
  incoming.on('data', chunk => {
    if (response.writableEnded || response.destroyed) return;
    size += chunk.length;
    if (size > MAX_BODY) {
      chunks.length = 0;
      rejectOversizedResponse();
      incoming.destroy();
      return;
    }
    chunks.push(chunk);
  });
  incoming.on('end', async () => {
    if (response.writableEnded || response.destroyed) return;
    const original = Buffer.concat(chunks);
    inventory.sampleResponse(request.method, request.url, original, incoming.headers);
    const headers = forwardedHeaders(incoming.rawHeaders, ['content-encoding', 'content-length']);
    let body;
    try {
      const decoded = decodeBody(original, incoming.headers['content-encoding'], MAX_BODY);
      body = Buffer.from(JSON.stringify(await rewrite(JSON.parse(decoded.toString('utf8')))));
    } catch (error) {
      if (response.writableEnded || response.destroyed) return;
      if (error.code === 'ERR_BUFFER_TOO_LARGE') {
        rejectOversizedResponse();
        return;
      }
      console.error('[ecpa-antigravity] 无法在云端响应中加入外部模型：', error.message);
      record(incoming.statusCode);
      response.writeHead(incoming.statusCode, incoming.statusMessage, forwardedHeaders(incoming.rawHeaders));
      response.end(original);
      return;
    }
    if (response.writableEnded || response.destroyed) return;
    record(incoming.statusCode);
    response.writeHead(incoming.statusCode, incoming.statusMessage, [...headers, 'Content-Length', String(body.length)]);
    response.end(body);
  });
}

function trackForward(inventory, request, streaming, { model, jsonParsingSkipped }) {
  const { method, url } = request;
  const contentType = request.headers['content-type'];
  let recorded = false;
  let done = !streaming;
  let pendingStatus;
  let chunks = streaming ? [] : undefined;
  let size = 0;

  function flush(status) {
    if (recorded) return;
    recorded = true;
    inventory.record({ method, url, model, status, jsonParsingSkipped });
  }
  function sample(chunk) {
    if (!chunks) return;
    size += chunk.length;
    if (size > MAX_SAMPLE) chunks = undefined;
    else chunks.push(chunk);
  }
  function finish(status) {
    if (!done) {
      done = true;
      request.off('data', sample);
      if (status === undefined && size) {
        if (chunks) {
          const value = jsonBody(Buffer.concat(chunks, size), contentType);
          model = modelOf(value);
          inventory.sampleRequest(method, url, value);
        } else {
          jsonParsingSkipped = isJson(contentType);
        }
      }
      chunks = undefined;
    }
    const finalStatus = pendingStatus ?? status;
    if (finalStatus !== undefined) flush(finalStatus);
  }
  function record(status) {
    if (done) flush(status);
    else pendingStatus ??= status;
  }
  return { sample, finish, record };
}

function forward({ upstream, agent, inventory }, request, response, { body, bodyFile, model, jsonParsingSkipped, rewrite }) {
  const target = new URL(upstream.origin + request.url);
  const client = target.protocol === 'https:' ? https : http;
  const streaming = body === undefined && bodyFile === undefined;
  const { record, sample, finish } = trackForward(inventory, request, streaming, { model, jsonParsingSkipped });
  const headers = ['Host', target.host, ...forwardedHeaders(request.rawHeaders, streaming || bodyFile ? ['expect'] : [])];
  if (streaming && request.headers['transfer-encoding']) headers.push('Transfer-Encoding', 'chunked');
  const contentLength = body?.length ?? bodyFile?.size;
  if (contentLength && request.headers['content-length'] === undefined) headers.push('Content-Length', String(contentLength));
  const controller = new AbortController();
  let outgoing;
  let fileStream;
  let replied = false;
  let stoppedUploadEarly = false;

  function releaseBodyFile() {
    if (fileStream && outgoing) fileStream.unpipe(outgoing);
    if (!bodyFile) return;
    const handle = bodyFile;
    bodyFile = undefined;
    void handle.close();
  }
  function abortUpload() {
    if (streaming && outgoing) request.unpipe(outgoing);
    releaseBodyFile();
    finish('aborted');
    controller.abort();
    outgoing?.destroy();
  }
  response.once('close', () => {
    if (!response.writableFinished || stoppedUploadEarly || (streaming && !request.readableEnded)) abortUpload();
  });
  if (streaming) {
    request.once('aborted', abortUpload);
    request.once('error', abortUpload);
    request.once('close', () => finish(request.complete ? undefined : 'aborted'));
  }
  const onResponse = incoming => {
    replied = true;
    incoming.on('error', () => {
      releaseBodyFile();
      finish('upstream-error');
      if (!response.destroyed && !response.writableEnded) response.destroy();
    });
    const earlyReply = streaming && !request.readableEnded;
    if (earlyReply) response.setHeader('connection', 'close');
    if (earlyReply && incoming.statusCode >= 300) {
      stoppedUploadEarly = true;
      request.unpipe(outgoing);
      request.resume();
    }
    if (rewrite && incoming.statusCode === 200) {
      rewriteResponse(incoming, response, inventory, request, rewrite, record);
      return;
    }
    record(incoming.statusCode);
    response.writeHead(incoming.statusCode, incoming.statusMessage, forwardedHeaders(incoming.rawHeaders));
    if (earlyReply) response.flushHeaders();
    if (inventory.wantsResponse(request.url)) collectResponse(incoming, inventory, request);
    incoming.pipe(response);
  };
  function onError(error) {
    if (streaming && outgoing) request.unpipe(outgoing);
    releaseBodyFile();
    if ((streaming || fileStream) && replied) return;
    finish(controller.signal.aborted ? 'aborted' : 'upstream-error');
    if (response.writableEnded || response.destroyed) return;
    if (response.headersSent) {
      response.destroy();
      return;
    }
    if (streaming && !request.complete) response.setHeader('connection', 'close');
    response.writeHead(502, { 'content-type': 'application/json; charset=utf-8' });
    response.end(JSON.stringify({ error: { code: 502, message: `Cloud endpoint unreachable: ${error.code || error.message}` } }));
  }
  if (controller.signal.aborted || response.destroyed || request.aborted) {
    abortUpload();
    return;
  }
  try {
    outgoing = client.request(target, { method: request.method, agent, headers, signal: controller.signal }, onResponse);
    outgoing.on('error', onError);
    if (controller.signal.aborted || response.destroyed || request.aborted) {
      abortUpload();
    } else if (bodyFile) {
      fileStream = bodyFile.createReadStream();
      fileStream.on('error', onError);
      fileStream.once('close', releaseBodyFile);
      outgoing.once('finish', releaseBodyFile);
      outgoing.once('close', releaseBodyFile);
      fileStream.pipe(outgoing);
    } else if (!streaming) {
      outgoing.end(body);
    } else if (request.readableEnded) {
      finish();
      outgoing.end();
    } else {
      request.on('data', sample);
      request.once('end', () => finish());
      request.pipe(outgoing);
    }
  } catch (error) {
    onError(error);
  }
}

async function startCloudProxy({
  upstream, inventoryFile, external,
  maxRequestBody = MAX_REQUEST_BODY,
  maxInMemoryRequestBody = Math.min(DEFAULT_SPOOL_THRESHOLD, maxRequestBody),
  spoolDir,
}) {
  const upstreamUrl = new URL(upstream);
  if (upstreamUrl.pathname !== '/' || upstreamUrl.search) throw new Error('Cloud endpoint must be an origin');
  const inventory = new Inventory(inventoryFile);
  const agent = new (upstreamUrl.protocol === 'https:' ? https : http).Agent({ keepAlive: true });
  const context = { upstream: upstreamUrl, agent, inventory };
  const externalGenerations = new Map();
  const activeUploads = new Map();
  const activeSpools = new Set();
  let closing;

  function trackSpool(payload) {
    if (payload.kind !== 'file') return payload;
    let cleanup;
    const tracked = {
      ...payload,
      close() {
        cleanup ??= payload.close().catch(reportSpoolCleanupError).finally(() => activeSpools.delete(tracked));
        return cleanup;
      },
    };
    activeSpools.add(tracked);
    return tracked;
  }

  function rejectRequest(request, response, status, message) {
    inventory.record({ method: request.method, url: request.url, status: 'rejected' });
    if (response.destroyed || response.writableEnded) return;
    response.writeHead(status, { 'content-type': 'application/json; charset=utf-8', connection: 'close' });
    response.end(JSON.stringify({ error: { code: status, message } }));
  }

  function generationAborted(request, response, error) {
    const disconnected = request.aborted || response.destroyed || response.writableEnded || response.socket?.destroyed;
    if (!closing && !disconnected && error?.code !== 'REQUEST_ABORTED') return false;
    inventory.record({ method: request.method, url: request.url, status: 'aborted' });
    if (!response.destroyed && !response.writableEnded) response.destroy();
    return true;
  }

  async function serveExternal(method, url, model, value, response) {
    inventory.outline(url, value.request?.contents);
    const result = await external.handle(value, response);
    if (result) inventory.externalCall(url, { ...result, model });
    const aborted = result?.cancelled || (response.destroyed && !response.writableFinished);
    inventory.record({ method, url, model, status: aborted ? 'aborted' : response.statusCode });
  }

  async function routeGeneration(request, response, pathname) {
    const contentType = request.headers['content-type'];
    if (!isJson(contentType) || hasContentEncoding(request)) {
      forward(context, request, response, {});
      return;
    }
    let payload;
    const upload = readGenerationBody(request, {
      external, externalLimit: maxRequestBody, memoryLimit: maxInMemoryRequestBody, spoolDir,
    });
    activeUploads.set(request, upload);
    try {
      payload = trackSpool(await upload);
    } catch (error) {
      if (generationAborted(request, response, error)) return;
      if (error.code === 'BODY_TOO_LARGE') {
        rejectRequest(request, response, 413, error.message);
        return;
      }
      throw error;
    } finally {
      activeUploads.delete(request);
    }
    if (generationAborted(request, response)) {
      await payload.close();
      return;
    }
    const sampleLimit = Math.min(MAX_SAMPLE, maxInMemoryRequestBody);
    const identified = payload.valid && !payload.overflowed && Boolean(payload.model);
    if (!identified && payload.size > maxRequestBody) {
      await payload.close();
      if (!generationAborted(request, response)) rejectRequest(request, response, 413, UNCLASSIFIED_GENERATION);
      return;
    }
    const needFullParse = !identified || payload.size <= sampleLimit || external.matches(payload.model);
    if (!needFullParse) {
      if (payload.kind === 'file') {
        forward(context, request, response, { bodyFile: payload, model: payload.model, jsonParsingSkipped: true });
      } else {
        forward(context, request, response, { body: payload.body, model: payload.model, jsonParsingSkipped: true });
      }
      return;
    }
    let body;
    try {
      body = payload.kind === 'file' ? await payload.readBuffer() : payload.body;
    } catch (error) {
      if (generationAborted(request, response)) return;
      throw error;
    } finally {
      await payload.close();
    }
    if (generationAborted(request, response)) return;
    const value = jsonBody(body, contentType);
    const model = modelOf(value);
    if (!model) {
      rejectRequest(request, response, 400, UNCLASSIFIED_GENERATION);
      return;
    }
    if (external.matches(model)) {
      const envelope = value.model === model ? value : { ...value, model };
      const generation = serveExternal(request.method, '/ecpa-external' + pathname, model, envelope, response);
      externalGenerations.set(response, generation);
      try {
        await generation;
      } finally {
        externalGenerations.delete(response);
      }
      return;
    }
    if (body.length && body.length <= MAX_SAMPLE) inventory.sampleRequest(request.method, request.url, value);
    forward(context, request, response, { body, model });
  }

  const handle = async (request, response) => {
    if (closing) {
      response.destroy();
      return;
    }
    if (!request.url.startsWith('/') || request.url.startsWith('//')) {
      inventory.record({ method: request.method, url: '/', status: 'rejected' });
      response.writeHead(400, { 'content-type': 'application/json; charset=utf-8' });
      response.end(JSON.stringify({ error: { code: 400, message: 'Only Cloud Code paths are forwarded' } }));
      return;
    }
    const pathname = new URL(request.url, 'http://localhost').pathname;
    if (external && pathname === GENERATE_PATH) {
      await routeGeneration(request, response, pathname);
      return;
    }
    const rewritesExperiments = pathname === EXPERIMENTS_PATH && external?.rewriteExperiments;
    if (!rewritesExperiments) {
      const rewrite = pathname === CATALOGUE_PATH ? external?.rewriteCatalogue : undefined;
      forward(context, request, response, { rewrite });
      return;
    }
    let body;
    try {
      body = await readBody(request, maxRequestBody);
    } catch (error) {
      if (error.code === 'BODY_TOO_LARGE') {
        rejectRequest(request, response, 413, error.message);
        return;
      }
      if (request.aborted || response.destroyed || response.writableEnded) {
        inventory.record({ method: request.method, url: request.url, status: 'aborted' });
        return;
      }
      throw error;
    }
    const value = jsonBody(body, request.headers['content-type']);
    const model = modelOf(value);
    if (body.length && body.length <= MAX_SAMPLE) inventory.sampleRequest(request.method, request.url, value);
    const rewrite = document => external.rewriteExperiments(document, () => fetchExperimentCatalogue(context, request, response, value));
    forward(context, request, response, { body, model, rewrite });
  };

  let host;
  const server = http.createServer((request, response) => {
    if (request.headers.origin !== undefined || request.headers.host !== host) {
      inventory.record({ method: request.method, url: '/', status: 'rejected' });
      response.writeHead(403, { 'content-type': 'application/json; charset=utf-8', connection: 'close' });
      response.end(JSON.stringify({ error: { code: 403, message: 'Only local language servers may use this proxy' } }));
      return undefined;
    }
    return handle(request, response).catch(error => {
      const code = typeof error?.code === 'string' && /^[A-Z0-9_]{1,32}$/.test(error.code)
        ? error.code : 'INTERNAL_ERROR';
      console.error(`[ecpa-antigravity] Local cloud proxy request failed (${code})`);
      if (response.writableEnded || response.destroyed) return;
      if (response.headersSent) {
        response.destroy();
        return;
      }
      response.writeHead(502, { 'content-type': 'application/json; charset=utf-8' });
      response.end(JSON.stringify({ error: { code: 502, message: 'Local cloud proxy error' } }));
    });
  });
  server.requestTimeout = 0;
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  host = `127.0.0.1:${server.address().port}`;
  function close() {
    closing ??= (async () => {
      const serverClosed = new Promise(resolve => {
        server.close(resolve);
        server.closeAllConnections();
      });
      for (const response of externalGenerations.keys()) response.destroy();
      for (const request of activeUploads.keys()) request.destroy();
      agent.destroy();
      const closingSpools = [...activeSpools].map(spool => spool.close());
      const settlingUploads = [...activeUploads.values()].map(upload =>
        upload.then(payload => payload.close().catch(reportSpoolCleanupError), () => {}));
      const results = await Promise.allSettled([serverClosed, ...externalGenerations.values(), ...closingSpools, ...settlingUploads]);
      inventory.close();
      const failed = results.find(result => result.status === 'rejected');
      if (failed) throw failed.reason;
    })();
    return closing;
  }
  return { url: `http://${host}`, inventory, handle, close };
}

let shared;

function inventoryPath() {
  const { app } = require('electron');
  return path.join(bridge.diagnosticsDir(app.getPath('userData')), 'cloud-request-inventory.json');
}

function nativeRoute() {
  const { app } = require('electron');
  const { generate } = require('./provider.cjs');
  const { SlotTable } = require('./native-models.cjs');
  const { SignatureStore } = require('./native-signatures.cjs');
  const { createNativeRoute } = require('./native-route.cjs');
  const { PromptStability } = require('./prompt-stability.cjs');
  const data = app.getPath('userData');
  return createNativeRoute({
    listConnections: bridge.listConnections,
    getConnection: bridge.resolveConnection,
    generate,
    slotTable: new SlotTable(path.join(data, 'native-model-slots.json')),
    signatures: new SignatureStore(path.join(data, 'native-signatures.json')),
    stability: new PromptStability(path.join(data, 'native-tool-catalog.json')),
    includeOrchestratorExec: true,
  });
}

async function cloudEndpoint(officialEndpoint) {
  shared ??= startCloudProxy({
    upstream: officialEndpoint, inventoryFile: inventoryPath(), external: nativeRoute(),
  }).catch(error => {
    shared = undefined;
    throw error;
  });
  return (await shared).url;
}

module.exports = { startCloudProxy, cloudEndpoint, inventoryPath };
