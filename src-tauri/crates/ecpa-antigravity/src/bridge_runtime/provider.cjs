'use strict';

const { randomUUID } = require('node:crypto');
const { usesResponses, isOfficialOpenAI } = require('./reasoning.cjs');
const {
  normalizeBaseUrl, messagesFor, toolsFor, sseData, responseChunk, responseMetadataTracker,
  requestProviderStream, clientHeaders, generationSession,
} = require('./provider-wire.cjs');
const { emptyModelOutputError, withProviderDetails } = require('./model-provider-error.cjs');
const { generateResponses } = require('./responses.cjs');
const { usageTracker } = require('./provider-usage.cjs');

function requestFor(connection, request, reasoningEffort, cache = {}) {
  if (!connection?.model || typeof connection.model !== 'string') throw new Error('A model name is required');
  const historyUpdates = cache.historyUpdates ?? (cache.systemUpdate ? [{ after: (request.contents || []).length, text: cache.systemUpdate }] : []);
  const messages = messagesFor(request, historyUpdates);
  const payload = {
    model: connection.model,
    messages,
    stream: true,
    stream_options: { include_usage: true },
  };
  if (cache.key && isOfficialOpenAI(connection)) payload.prompt_cache_key = cache.key;
  const config = request.generationConfig || {};
  if (config.temperature != null) payload.temperature = config.temperature;
  if (config.topP != null) payload.top_p = config.topP;
  if (config.maxOutputTokens != null) {
    payload[isOfficialOpenAI(connection) ? 'max_completion_tokens' : 'max_tokens'] = config.maxOutputTokens;
  }
  if (config.stopSequences?.length) payload.stop = config.stopSequences;
  if (config.responseMimeType && config.responseMimeType !== 'text/plain') {
    throw new Error('The selected provider does not support this response format');
  }

  let tools = toolsFor(request);
  const calling = request.toolConfig?.functionCallingConfig;
  if (calling?.allowedFunctionNames?.length) {
    tools = tools.filter((tool) => calling.allowedFunctionNames.includes(tool.function.name));
    if (!tools.length) throw new Error('No requested tool is available for this model');
  }
  if (reasoningEffort !== undefined) payload.reasoning_effort = reasoningEffort;
  if (tools.length) {
    payload.tools = tools;
    if (connection.model === 'gpt-6-luna' && reasoningEffort === undefined) {
      payload.reasoning_effort = 'none';
    }
  }
  if (calling?.mode === 'ANY') payload.tool_choice = 'required';
  else if (calling?.mode === 'NONE') payload.tool_choice = 'none';
  else if (calling?.mode && calling.mode !== 'AUTO') {
    throw new Error(`Unsupported tool calling mode: ${calling.mode}`);
  }
  return payload;
}

function finishReasonFor(reason) {
  if (reason === 'stop' || reason === 'tool_calls') return 'STOP';
  if (reason === 'length') return 'MAX_TOKENS';
  if (reason === 'content_filter') return 'SAFETY';
  throw new Error(`Unsupported model finish reason: ${reason}`);
}

function toolParts(calls) {
  return [...calls.entries()].sort(([left], [right]) => left - right).map(([, call]) => {
    if (!call.name) throw new Error('The model returned a tool call without a name');
    let args;
    try {
      args = JSON.parse(call.arguments || '{}');
    } catch {
      throw new Error(`The model returned invalid arguments for tool ${call.name}`);
    }
    if (!args || Array.isArray(args) || typeof args !== 'object') {
      throw new Error(`The model returned non-object arguments for tool ${call.name}`);
    }
    return { functionCall: { id: call.id || `call_${randomUUID()}`, name: call.name, args } };
  });
}

async function generate(options) {
  const {
    connection, request, signal, onChunk, onPost, onTransportFailure, onUsage, reasoningEffort, cache,
    canRetryStream, streamRetries, streamRetryDelay,
  } = options;
  if (usesResponses(connection, request, reasoningEffort)) {
    return generateResponses(options);
  }
  const url = normalizeBaseUrl(connection?.baseUrl) + '/chat/completions';
  const payload = requestFor(connection, request, reasoningEffort, cache);
  const headers = {
    'content-type': 'application/json',
    accept: 'text/event-stream',
    ...clientHeaders(connection, generationSession(connection, cache?.session)),
  };
  if (connection.apiKey) headers.authorization = `Bearer ${connection.apiKey}`;
  return requestProviderStream(url, {
    method: 'POST', headers, body: JSON.stringify(payload), signal, redirect: 'error',
  }, { apiKey: connection.apiKey, onPost, onTransportFailure, onChunk, canRetryStream, streamRetries, streamRetryDelay },
  (response, emitChunk) => readCompletions(response, emitChunk, onUsage, connection.apiKey, connection.model));
}

async function readCompletions(response, onChunk, onUsage, apiKey, fallbackModel) {
  const calls = new Map();
  const observeUsage = usageTracker(onUsage);
  const meta = responseMetadataTracker(fallbackModel);
  const emit = chunk => onChunk(meta.attach(chunk));
  let finished = false;
  let sawDone = false;
  let hasText = false;
  let emptyStop = false;
  for await (const data of sseData(response.body)) {
    if (data === '[DONE]') {
      sawDone = true;
      break;
    }
    let event;
    try {
      event = JSON.parse(data);
    } catch {
      throw new Error('The model provider returned invalid stream data');
    }
    meta.observe(event);
    const usage = observeUsage(event.usage);
    if (event.error) {
      throw withProviderDetails(new Error('The model provider reported a stream error'), response, event, apiKey);
    }
    const choice = event.choices?.find((item) => item.index === 0 || item.index == null);
    if (choice) {
      const delta = choice.delta || {};
      const reasoning = delta.reasoning_content ?? delta.reasoning;
      if (typeof reasoning === 'string' && reasoning) {
        await emit(responseChunk([{ text: reasoning, thought: true }]));
      }
      const texts = [delta.content, delta.refusal].filter(text => typeof text === 'string' && text);
      for (const text of texts) {
        hasText ||= Boolean(text.trim());
        await emit(responseChunk([{ text }]));
      }
      for (const fragment of delta.tool_calls || []) {
        if (!Number.isInteger(fragment.index) || fragment.index < 0) {
          throw new Error('The model returned a tool call without an index');
        }
        const call = calls.get(fragment.index) || { id: '', name: '', arguments: '' };
        if (fragment.id) call.id += fragment.id;
        if (fragment.function?.name) call.name += fragment.function.name;
        if (fragment.function?.arguments) call.arguments += fragment.function.arguments;
        calls.set(fragment.index, call);
      }
      if (choice.finish_reason) {
        if (finished) throw new Error('The model returned multiple finish events');
        if (choice.finish_reason === 'tool_calls' && !calls.size) {
          throw new Error('The model reported tool calls without returning any');
        }
        const finishReason = finishReasonFor(choice.finish_reason);
        const parts = finishReason === 'STOP' ? toolParts(calls) : [];
        emptyStop = finishReason === 'STOP' && !hasText && !parts.length;
        if (!emptyStop) await emit(responseChunk(parts, finishReason));
        finished = true;
      }
    }
    if (usage && !emptyStop) await emit({ usageMetadata: usage.metadata });
  }
  if (!finished) {
    const error = new Error('The model stream ended before a finish event');
    if (!sawDone) error.transientStream = true;
    throw error;
  }
  if (emptyStop) throw emptyModelOutputError();
  return {};
}

module.exports = { generate, normalizeBaseUrl, requestFor };
