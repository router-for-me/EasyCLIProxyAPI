'use strict';

const { once } = require('node:events');
const { performance } = require('node:perf_hooks');
const { MODEL_PREFIX, injectCatalogue, resolveVariant } = require('./native-models.cjs');
const { allowExternalRoles } = require('./orchestrator-roles.cjs');
const { prefixShape, digest } = require('./prefix-shape.cjs');
const { usesResponses, isOfficialOpenAI } = require('./reasoning.cjs');
const { screenReply } = require('./unoffered-tools.cjs');
const { hasStrippedToolIds } = require('./responses.cjs');
const { modelFailureMessage } = require('./model-provider-error.cjs');
const { cacheSample } = require('./provider-usage.cjs');

const MAX_HOST_STREAM_RETRIES = 2;
const HOST_RETRY_WINDOW_MS = 120_000;
const MAX_TRACKED_RETRY_KEYS = 256;

function errorBody(status, message, grpcStatus = 'FAILED_PRECONDITION') {
  return JSON.stringify({ error: { code: status, message, status: grpcStatus } });
}

function writeError(response, status, message) {
  response.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
  response.end(errorBody(status, message));
}

function declaredToolNames(request) {
  const names = new Set();
  for (const group of request?.tools || []) {
    for (const decl of group.functionDeclarations || []) {
      if (decl?.name) names.add(decl.name);
    }
  }
  return names;
}

function addReportedUsage(result, usage) {
  if (!usage) return;
  result.usageReports++;
  const totals = result.usage ??= {};
  for (const [field, value] of Object.entries(usage)) {
    if (Number.isFinite(value)) totals[field] = (totals[field] ?? 0) + value;
  }
  const sample = cacheSample(usage);
  if (sample) {
    result.cacheUsage.promptTokens += sample.promptTokens;
    result.cacheUsage.cachedTokens += sample.cachedTokens;
  }
}

async function generateWithOfferedTools(generate, options, offered, forward, result) {
  const maxGenerations = 3;
  let request = options.request;
  let forwarded = false;
  for (;;) {
    options.signal.throwIfAborted();
    let reply = screenReply(offered);
    let usage, cacheWriteTokens;
    const flushAttemptUsage = () => {
      addReportedUsage(result, usage);
      if (Number.isFinite(cacheWriteTokens)) {
        result.cacheWriteTokens = (result.cacheWriteTokens ?? 0) + cacheWriteTokens;
      }
      usage = undefined;
      cacheWriteTokens = undefined;
    };
    result.generations++;
    try {
      await generate({
        ...options, request,
        canRetryStream: () => !forwarded,
        onPost: () => {
          flushAttemptUsage();
          result.postAttempts++;
          if (reply.rejected.length || reply.dropped) reply = screenReply(offered);
        },
        onTransportFailure: ({ stage, elapsedMs, code, syscall, httpStatus, retry }) => {
          (result.transportFailures ??= []).push({
            attempt: result.postAttempts || undefined, stage, elapsedMs, code, syscall, httpStatus, retry,
          });
        },
        onUsage: (report, written) => {
          usage = report;
          cacheWriteTokens = written;
        },
        onChunk: async chunk => {
          const screened = reply.screen(chunk);
          if (!screened) return;
          forwarded = true;
          await forward(screened);
        },
      });
    } finally {
      flushAttemptUsage();
    }
    const unoffered = reply.rejected.length + reply.dropped;
    if (unoffered) result.unofferedCalls = (result.unofferedCalls || 0) + unoffered;
    if (!reply.rejected.length) return;
    if (result.generations >= maxGenerations) throw new Error('模型多次调用本轮未提供的工具，已停止自动续写。');
    request = reply.continued(request);
  }
}

function cacheFor(connection, request, effort, stability, scope, requestType) {
  const { connectionId, sessionId } = scope;
  const key = `ecpa-agy-${digest(connectionId, connection.model)}`;
  const session = sessionId ? `ecpa-agy-${digest(connectionId, connection.model, sessionId)}` : undefined;
  const plain = { request, cache: { key, session } };
  if (!stability) return plain;
  const serverLimitsTools = isOfficialOpenAI(connection) && usesResponses(connection, request, effort);
  if (!serverLimitsTools && !request.tools?.length && requestType !== 'checkpoint') return plain;
  const stable = stability.apply(connectionId, request, {
    sessionId, requestType, describeUnavailable: !serverLimitsTools,
  });
  if (!stable.allowedTools) return plain;
  return {
    request: stable.request,
    cache: {
      key, session,
      allowedTools: serverLimitsTools ? stable.allowedTools : undefined,
      historyUpdates: stable.historyUpdates,
    },
    offered: stable.offered,
    diagnostics: stable.diagnostics,
  };
}

function createNativeRoute({
  listConnections, getConnection, generate, slotTable, signatures, stability, includeOrchestratorExec = true,
}) {
  const hostStreamRetries = new Map();
  const strippedToolIdSessions = new Set();

  function tracksStrippedToolIds(sessionId, request, requestType) {
    const calling = request.toolConfig?.functionCallingConfig;
    if (!sessionId) return false;
    const known = strippedToolIdSessions.has(sessionId);
    if (requestType === 'checkpoint' || calling?.mode === 'NONE') return known;
    if (!known && !hasStrippedToolIds(request)) return false;
    const tools = declaredToolNames(request);
    if (!tools.size || (calling?.allowedFunctionNames?.length &&
        !calling.allowedFunctionNames.some(name => tools.has(name)))) return known;
    strippedToolIdSessions.delete(sessionId);
    strippedToolIdSessions.add(sessionId);
    if (strippedToolIdSessions.size > MAX_TRACKED_RETRY_KEYS) {
      strippedToolIdSessions.delete(strippedToolIdSessions.values().next().value);
    }
    return true;
  }

  function allowHostStreamRetry(fingerprint) {
    const now = performance.now();
    for (const [key, record] of hostStreamRetries) {
      if (record.expiresAt <= now) hostStreamRetries.delete(key);
    }
    const record = hostStreamRetries.get(fingerprint);
    if (record) {
      if (record.count >= MAX_HOST_STREAM_RETRIES) return false;
      record.count++;
      return true;
    }
    if (hostStreamRetries.size >= MAX_TRACKED_RETRY_KEYS) return false;
    hostStreamRetries.set(fingerprint, { count: 1, expiresAt: now + HOST_RETRY_WINDOW_MS });
    return true;
  }

  function matches(model) {
    return typeof model === 'string' && model.startsWith(MODEL_PREFIX);
  }

  async function handle(envelope, response) {
    if (response.destroyed || response.writableEnded || response.socket?.destroyed) return;
    const controller = new AbortController();
    response.on('close', () => {
      if (!response.writableFinished) controller.abort();
    });
    let variant, connection;
    try {
      variant = resolveVariant(envelope.model, listConnections());
      if (!variant) throw new Error('该模型连接或推理档位已不可用，请重新选择模型。');
      connection = await getConnection(variant.connectionId, controller.signal);
    } catch (error) {
      if (controller.signal.aborted) return;
      const reason = modelFailureMessage(error);
      writeError(response, 400, variant ? `外部模型 ${variant.label} 无法连接：${reason}` : reason);
      return;
    }
    if (controller.signal.aborted) return;
    const providerLabel = connection.source === 'cpa' ? 'CPA' : new URL(connection.baseUrl).host;
    const provider = `${connection.model}（${providerLabel}）`;
    const original = structuredClone(envelope.request || {});
    const sessionId = original.sessionId;
    const retryFingerprint = () => digest(connection.id, connection.model, variant.effort || '', sessionId || '', original.contents || []);

    let signatureContext, prepared;
    try {
      signatureContext = signatures.track({ connectionId: connection.id, sessionId }, original.contents);
      prepared = cacheFor(connection, original, variant.effort, stability, { connectionId: connection.id, sessionId }, envelope.requestType);
    } catch (error) {
      if (controller.signal.aborted) return;
      const reason = error instanceof SyntaxError ? '状态文件不是有效的 JSON' : modelFailureMessage(error, connection.apiKey);
      writeError(response, 500, `无法读取本机模型状态：${reason}`);
      return;
    }
    if (controller.signal.aborted) return;

    const { request, offered, diagnostics } = prepared;
    const singleToolCall = tracksStrippedToolIds(sessionId, original, envelope.requestType);
    const cache = { ...prepared.cache, ...(singleToolCall ? { singleToolCall: true } : {}) };
    const lastUpdate = cache.historyUpdates?.at(-1);
    const systemUpdate = lastUpdate?.after === (request.contents?.length ?? 0);
    const result = {
      sessionSingleTool: singleToolCall,
      session: sessionId ? digest(sessionId).slice(0, 8) : null,
      providerModel: connection.model,
      reasoningEffort: variant.effort,
      requestType: envelope.requestType,
      userTurns: (request.contents || []).filter(content => content.role === 'user' &&
        (content.parts || []).some(part => typeof part.text === 'string')).length,
      contentsCount: diagnostics?.contentsCount ?? (original.contents?.length ?? 0),
      ...(diagnostics?.matchedPrefixCount !== undefined ? { matchedPrefixCount: diagnostics.matchedPrefixCount } : {}),
      ...(diagnostics?.stabilityResetReason ? { stabilityResetReason: diagnostics.stabilityResetReason } : {}),
      shape: prefixShape(request),
      systemUpdate,
      ...(systemUpdate ? { systemUpdateBytes: Buffer.byteLength(lastUpdate.text) } : {}),
      generations: 0, postAttempts: 0, usageReports: 0,
      cacheUsage: { promptTokens: 0, cachedTokens: 0 },
    };

    let terminalForwarded = false;
    async function forward(chunk) {
      for (const candidate of chunk.candidates || []) {
        signatureContext.conceal(candidate.content?.parts || []);
      }
      controller.signal.throwIfAborted();
      if (!response.headersSent) {
        response.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache' });
      }
      terminalForwarded ||= Boolean(chunk.candidates?.some(candidate => candidate.finishReason));
      if (!response.write(`data: ${JSON.stringify({ response: chunk })}\r\n\r\n`)) {
        await once(response, 'drain', { signal: controller.signal });
      }
    }

    const startedAt = performance.now();
    try {
      await generateWithOfferedTools(generate, {
        connection, request, reasoningEffort: variant.effort, signal: controller.signal, cache,
      }, offered, forward, result);
      response.end();
      if (hostStreamRetries.size) hostStreamRetries.delete(retryFingerprint());
    } catch (error) {
      if (controller.signal.aborted) {
        result.cancelled = true;
        return result;
      }
      result.failed = true;
      const message = `外部模型 ${provider} 调用失败：${modelFailureMessage(error, connection.apiKey)}`;
      if (!response.headersSent) writeError(response, 400, message);
      else {
        const retryable = !terminalForwarded && error?.transientStreamFailure === true && allowHostStreamRetry(retryFingerprint());
        if (retryable) result.hostRetryHint = true;
        const status = retryable ? 503 : 400;
        const grpcStatus = retryable ? 'UNAVAILABLE' : 'FAILED_PRECONDITION';
        response.end(errorBody(status, message, grpcStatus) + '\r\n\r\n');
      }
    } finally {
      if (result.transportFailures) result.durationMs = Math.round(performance.now() - startedAt);
    }
    return result;
  }

  function rewriteCatalogue(catalogue) {
    return injectCatalogue(catalogue, listConnections(), slotTable, { includeOrchestratorExec }).catalogue;
  }

  function rewriteExperiments(document, fetchCatalogue) {
    return allowExternalRoles(document, listConnections(), fetchCatalogue);
  }

  return { matches, handle, rewriteCatalogue, rewriteExperiments, modelPrefix: MODEL_PREFIX };
}

module.exports = { createNativeRoute };
