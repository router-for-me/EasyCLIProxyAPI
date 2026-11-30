'use strict';

const { once } = require('node:events');
const { MODEL_PREFIX, injectCatalogue, resolveVariant } = require('./native-models.cjs');
const { prefixShape, digest } = require('./prefix-shape.cjs');
const { usesResponses, isOfficialOpenAI } = require('./reasoning.cjs');
const { PromptStability, withUnavailableTools } = require('./prompt-stability.cjs');
const { screenReply } = require('./unoffered-tools.cjs');

const MAX_CONTINUATIONS = 2;

function writeError(response, status, message) {
  response.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
  response.end(JSON.stringify({ error: { code: status, message, status: 'FAILED_PRECONDITION' } }));
}

function cacheKeyFor(connection) {
  return `ecpa-agy-${digest(connection.id, connection.model)}`;
}

function cacheFor(connection, request, effort, stability) {
  const key = cacheKeyFor(connection);
  const session = request.sessionId ? `ecpa-agy-${digest(connection.id, connection.model, request.sessionId)}` : undefined;
  const plain = { request, cache: { key, session } };
  if (!stability) return plain;
  if (isOfficialOpenAI(connection) && usesResponses(connection, request, effort)) {
    const stable = stability.apply(connection.id, request);
    return {
      request: stable.request,
      cache: { key, allowedTools: stable.allowedTools, systemUpdate: stable.systemUpdate },
    };
  }
  if (!request.tools?.length) return plain;
  const stable = stability.apply(connection.id, request);
  if (!stable.allowedTools) return plain;
  const unavailable = PromptStability.unavailableTools(stable.request, stable.allowedTools);
  return {
    request: stable.request,
    cache: { key, session, systemUpdate: withUnavailableTools(stable.systemUpdate, unavailable) },
    offered: unavailable.length ? new Set(stable.allowedTools) : undefined,
  };
}

function createNativeRoute({ listConnections, getConnection, generate, slotTable, signatures, stability }) {
  function matches(model) {
    // Keep removed bridge model IDs local until the host refreshes its catalogue.
    return typeof model === 'string' && model.startsWith(MODEL_PREFIX);
  }

  async function handle(envelope, response) {
    const controller = new AbortController();
    response.on('close', () => {
      if (!response.writableFinished) controller.abort();
    });
    let variant;
    let connection;
    try {
      variant = resolveVariant(envelope.model, listConnections());
      if (!variant) throw new Error('该模型连接或推理档位已移除，请重新选择模型。');
      connection = await getConnection(variant.connectionId, controller.signal);
    } catch (error) {
      writeError(response, 400, error.message);
      return;
    }
    const providerLabel = connection.source === 'cpa' ? 'CPA' : new URL(connection.baseUrl).host;
    const provider = `${connection.model}（${providerLabel}）`;
    const original = structuredClone(envelope.request || {});
    const signatureContext = signatures.track({ connectionId: connection.id, sessionId: original.sessionId }, original.contents);
    const { request, cache, offered } = cacheFor(connection, original, variant.effort, stability);
    const result = {
      session: request.sessionId ? digest(request.sessionId).slice(0, 8) : null,
      requestType: envelope.requestType,
      userTurns: (request.contents || []).filter(content => content.role === 'user' &&
        (content.parts || []).some(part => typeof part.text === 'string')).length,
      shape: prefixShape(request),
      systemUpdate: Boolean(cache?.systemUpdate),
      usage: undefined,
    };
    async function forward(chunk) {
      if (chunk.usageMetadata) result.usage = chunk.usageMetadata;
      for (const candidate of chunk.candidates || []) signatureContext.conceal(candidate.content?.parts || []);
      if (!response.headersSent) {
        response.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache' });
      }
      if (!response.write(`data: ${JSON.stringify({ response: chunk })}\r\n\r\n`)) {
        await once(response, 'drain', { signal: controller.signal });
      }
    }
    try {
      let current = request;
      for (let continuations = 0; ; continuations++) {
        const reply = screenReply(offered);
        const outcome = await generate({
          connection, request: current, reasoningEffort: variant.effort, signal: controller.signal, cache,
          onChunk: async chunk => {
            const screened = reply.screen(chunk);
            if (screened) await forward(screened);
          },
        });
        result.cacheWriteTokens = outcome?.cacheWriteTokens;
        if (!reply.rejected.length) break;
        if (continuations === MAX_CONTINUATIONS) throw new Error('模型多次调用本轮未提供的工具');
        result.unofferedCalls = (result.unofferedCalls || 0) + reply.rejected.length;
        current = reply.continued(current);
      }
      response.end();
    } catch (error) {
      if (controller.signal.aborted) return result;
      if (response.headersSent) response.destroy(error);
      else writeError(response, 400, `外部模型 ${provider} 调用失败：${error.message}`);
    }
    return result;
  }

  function rewriteCatalogue(catalogue) {
    return injectCatalogue(catalogue, listConnections(), slotTable).catalogue;
  }

  return { matches, handle, rewriteCatalogue };
}

module.exports = { createNativeRoute };
