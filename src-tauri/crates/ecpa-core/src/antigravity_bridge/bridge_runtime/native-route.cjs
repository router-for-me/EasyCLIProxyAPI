'use strict';

const { once } = require('node:events');
const { injectCatalogue, resolveVariant } = require('./native-models.cjs');
const { prefixShape, digest } = require('./prefix-shape.cjs');
const { usesOpenAIResponses } = require('./reasoning.cjs');

const OPENAI_ORIGIN = 'https://api.openai.com';

function writeError(response, status, message) {
  response.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
  response.end(JSON.stringify({ error: { code: status, message, status: 'FAILED_PRECONDITION' } }));
}

function cacheKeyFor(connection) {
  return `ecpa-agy-${digest(connection.id, connection.model)}`;
}

function cacheFor(connection, request, effort, stability) {
  const key = cacheKeyFor(connection);
  if (!stability || new URL(connection.baseUrl).origin !== OPENAI_ORIGIN ||
      !usesOpenAIResponses(connection, request, effort)) {
    return { request, cache: { key } };
  }
  const stable = stability.apply(connection.id, request);
  return {
    request: stable.request,
    cache: { key, allowedTools: stable.allowedTools, systemUpdate: stable.systemUpdate },
  };
}

function createNativeRoute({ listConnections, getConnection, generate, slotTable, signatures, stability }) {
  function matches(model) {
    return Boolean(resolveVariant(model, listConnections()));
  }

  async function handle(envelope, response) {
    const variant = resolveVariant(envelope.model, listConnections());
    const controller = new AbortController();
    response.on('close', () => {
      if (!response.writableFinished) controller.abort();
    });
    let connection;
    try {
      connection = await getConnection(variant.connectionId, controller.signal);
    } catch (error) {
      writeError(response, 400, error.message);
      return;
    }
    const providerLabel = connection.source === 'cpa' ? 'CPA' : new URL(connection.baseUrl).host;
    const provider = `${connection.model}（${providerLabel}）`;
    const original = structuredClone(envelope.request || {});
    signatures.reveal(original.contents);
    const { request, cache } = cacheFor(connection, original, variant.effort, stability);
    const result = {
      session: request.sessionId ? digest(request.sessionId).slice(0, 8) : null,
      requestType: envelope.requestType,
      userTurns: (request.contents || []).filter(content => content.role === 'user' &&
        (content.parts || []).some(part => typeof part.text === 'string')).length,
      shape: prefixShape(request),
      systemUpdate: Boolean(cache?.systemUpdate),
      usage: undefined,
    };
    try {
      const outcome = await generate({
        connection, request, reasoningEffort: variant.effort, signal: controller.signal, cache,
        onChunk: async chunk => {
          if (chunk.usageMetadata) result.usage = chunk.usageMetadata;
          for (const candidate of chunk.candidates || []) signatures.conceal(candidate.content?.parts || []);
          if (!response.headersSent) {
            response.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache' });
          }
          if (!response.write(`data: ${JSON.stringify({ response: chunk })}\r\n\r\n`)) {
            await once(response, 'drain', { signal: controller.signal });
          }
        },
      });
      result.cacheWriteTokens = outcome?.cacheWriteTokens;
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
