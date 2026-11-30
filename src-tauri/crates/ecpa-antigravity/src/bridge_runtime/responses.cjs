'use strict';

const { normalizeBaseUrl, messagesFor, toolsFor, sseData, responseChunk, httpError, postStream, clientHeaders } = require('./provider-wire.cjs');
const { isOfficialOpenAI } = require('./reasoning.cjs');

const SIGNATURE_PREFIX = 'ecpa-openai-reasoning-v1:';

function isCompatible(connection) {
  return !isOfficialOpenAI(connection);
}

function signatureFor(call, prefix) {
  if (prefix.some(item => item.type === 'reasoning' && !item.encrypted_content)) {
    throw new Error('The model provider did not return encrypted reasoning for the tool call');
  }
  return Buffer.from(SIGNATURE_PREFIX + JSON.stringify({ call, prefix })).toString('base64');
}

function signatureFrom(signature) {
  if (!signature) return undefined;
  const decoded = Buffer.from(signature, 'base64').toString();
  if (!decoded.startsWith(SIGNATURE_PREFIX)) return undefined;
  const metadata = JSON.parse(decoded.slice(SIGNATURE_PREFIX.length));
  if (metadata.call?.type !== 'function_call' || !metadata.call.call_id ||
      !Array.isArray(metadata.prefix) || metadata.prefix.some(item =>
        item.type !== 'message' && (item.type !== 'reasoning' || !item.encrypted_content))) {
    throw new Error('The conversation contains invalid encrypted reasoning');
  }
  return metadata;
}

function callSignatures(request) {
  const signatures = new Map();
  let generatedId = 0;
  for (const content of request.contents || []) {
    if (content.role !== 'model') continue;
    for (const part of content.parts || []) {
      if (!part.functionCall) continue;
      const id = part.functionCall.id || `call_history_${++generatedId}`;
      const metadata = signatureFrom(part.thoughtSignature);
      if (metadata) signatures.set(id, metadata);
    }
  }
  return signatures;
}

function inputContent(content) {
  if (typeof content === 'string') return content;
  return content.map(part => {
    if (part.type === 'text') return { type: 'input_text', text: part.text };
    return { type: 'input_image', image_url: part.image_url.url, detail: 'auto' };
  });
}

function replayPrefix(input, content, prefix) {
  const messages = prefix.filter(item => item.type === 'message');
  if (!messages.length) {
    if (content) input.push({ role: 'assistant', content: inputContent(content) });
    input.push(...prefix);
    return;
  }
  const expected = messages.flatMap(item => item.content).map(part => {
    if (part.type === 'output_text') return part.text;
    if (part.type === 'refusal') return part.refusal;
    throw new Error(`Unsupported assistant message content: ${part.type}`);
  }).join('');
  if (content && typeof content !== 'string') throw new Error('Cannot replay this assistant message');
  let actual = content || '';
  while (actual.length < expected.length && input.at(-1)?.role === 'assistant' &&
         typeof input.at(-1).content === 'string') {
    actual = input.pop().content + actual;
  }
  if (actual !== expected) throw new Error('Cannot replay the assistant message preceding this tool call');
  input.push(...prefix);
}

function inputFor(request) {
  const signatures = callSignatures(request);
  const originalCallIds = new Map();
  const input = [];
  for (const message of messagesFor(request)) {
    if (message.role === 'tool') {
      input.push({
        type: 'function_call_output',
        call_id: originalCallIds.get(message.tool_call_id) || message.tool_call_id,
        output: message.content,
      });
      continue;
    }
    if (message.role !== 'assistant') {
      input.push({ role: message.role, content: inputContent(message.content) });
      continue;
    }
    let content = message.content;
    for (const call of message.tool_calls || []) {
      const metadata = signatures.get(call.id);
      if (metadata) {
        replayPrefix(input, content, metadata.prefix);
        input.push(metadata.call);
        originalCallIds.set(call.id, metadata.call.call_id);
      } else {
        if (content) input.push({ role: 'assistant', content: inputContent(content) });
        input.push({
          type: 'function_call', call_id: call.id,
          name: call.function.name, arguments: call.function.arguments,
        });
      }
      content = null;
    }
    if (content) input.push({ role: 'assistant', content: inputContent(content) });
  }
  return input;
}

function toolFields(request, allowedTools) {
  const calling = request.toolConfig?.functionCallingConfig;
  if (calling?.mode && !['AUTO', 'ANY', 'NONE'].includes(calling.mode)) {
    throw new Error(`Unsupported tool calling mode: ${calling.mode}`);
  }
  const tools = toolsFor(request).map(({ function: fn }) => ({ type: 'function', ...fn, strict: false }));
  let callable = allowedTools ?? tools.map(tool => tool.name);
  if (calling?.allowedFunctionNames?.length) {
    callable = callable.filter(name => calling.allowedFunctionNames.includes(name));
    if (!callable.length) throw new Error('No requested tool is available for this model');
  }
  if (!tools.length) return {};
  if (calling?.mode === 'NONE' || !callable.length) {
    if (calling?.mode === 'ANY') throw new Error('No requested tool is available for this model');
    return { tools, tool_choice: 'none' };
  }
  const mode = calling?.mode === 'ANY' ? 'required' : 'auto';
  if (callable.length === tools.length) return mode === 'required' ? { tools, tool_choice: mode } : { tools };
  return {
    tools,
    tool_choice: {
      type: 'allowed_tools', mode, tools: callable.map(name => ({ type: 'function', name })),
    },
  };
}

function requestFor(connection, request, effort, cache = {}) {
  if (!connection?.model) throw new Error('A model name is required');
  if (request.generationConfig?.responseMimeType &&
      request.generationConfig.responseMimeType !== 'text/plain') {
    throw new Error('The selected provider does not support this response format');
  }
  const input = inputFor(request);
  const compatible = isCompatible(connection);
  if (cache.systemUpdate) input.push({ role: compatible ? 'user' : 'developer', content: cache.systemUpdate });
  const tools = toolFields(request, cache.allowedTools);
  const payload = {
    model: connection.model,
    input,
    store: false,
    stream: true,
    parallel_tool_calls: false,
  };
  if (!compatible) {
    payload.include = ['reasoning.encrypted_content'];
    if (cache.key) payload.prompt_cache_key = cache.key;
  }
  if (effort) payload.reasoning = { effort };
  if (request.generationConfig?.maxOutputTokens != null) {
    payload.max_output_tokens = request.generationConfig.maxOutputTokens;
  }
  return { ...payload, ...tools };
}

function toolParts(output, openai) {
  const parts = [];
  let prefix = [];
  for (const item of output) {
    if (item.type === 'reasoning' && !openai && !item.encrypted_content) continue;
    if (item.type === 'reasoning' || item.type === 'message') {
      prefix.push(item);
      continue;
    }
    if (item.type !== 'function_call') {
      if (!openai) continue;
      throw new Error(`Unsupported OpenAI output item: ${item.type}`);
    }
    if (!item.call_id || !item.name) throw new Error('The model returned an incomplete function call');
    const args = JSON.parse(item.arguments || '{}');
    if (!args || Array.isArray(args) || typeof args !== 'object') {
      throw new Error(`The model returned non-object arguments for tool ${item.name}`);
    }
    const part = { functionCall: { id: item.call_id, name: item.name, args } };
    part.thoughtSignature = signatureFor(item, prefix);
    prefix = [];
    parts.push(part);
  }
  return parts;
}

async function emitCompleted(response, onChunk, openai) {
  let parts = [];
  let reason;
  if (response.status === 'completed') {
    parts = toolParts(response.output || [], openai);
    reason = 'STOP';
  } else if (response.status === 'incomplete' && response.incomplete_details?.reason === 'max_output_tokens') {
    reason = 'MAX_TOKENS';
  } else if (response.status === 'incomplete' && response.incomplete_details?.reason === 'content_filter') {
    reason = 'SAFETY';
  } else {
    throw new Error(`The model response did not complete: ${response.incomplete_details?.reason || response.status}`);
  }
  await onChunk(responseChunk(parts, reason));
  const usage = response.usage;
  if (usage) {
    await onChunk({ usageMetadata: {
      promptTokenCount: usage.input_tokens,
      candidatesTokenCount: usage.output_tokens,
      totalTokenCount: usage.total_tokens,
      cachedContentTokenCount: usage.input_tokens_details?.cached_tokens ?? 0,
      thoughtsTokenCount: usage.output_tokens_details?.reasoning_tokens ?? 0,
    } });
  }
}

async function generateResponses({ connection, request, signal, onChunk, reasoningEffort, cache }) {
  const openai = !isCompatible(connection);
  const url = normalizeBaseUrl(connection?.baseUrl) + '/responses';
  const payload = requestFor(connection, request, reasoningEffort, cache);
  const headers = { 'content-type': 'application/json', accept: 'text/event-stream', ...clientHeaders(connection, cache?.session) };
  if (connection.apiKey) headers.authorization = `Bearer ${connection.apiKey}`;
  const response = await postStream(url, {
    method: 'POST', headers, body: JSON.stringify(payload), signal, redirect: 'error',
  });
  if (!response.ok) throw await httpError(response);
  if (!response.body) throw new Error('The model provider returned an empty response');

  let finished = false;
  let completed;
  for await (const data of sseData(response.body)) {
    if (data === '[DONE]') break;
    const event = JSON.parse(data);
    if (event.type === 'response.output_text.delta' || event.type === 'response.refusal.delta') {
      await onChunk(responseChunk([{ text: event.delta }]));
    } else if (event.type === 'response.reasoning_summary_text.delta' ||
               (!openai && event.type === 'response.reasoning_text.delta')) {
      await onChunk(responseChunk([{ text: event.delta, thought: true }]));
    } else if (event.type === 'response.completed' || event.type === 'response.incomplete') {
      if (finished) throw new Error('The model returned multiple finish events');
      await emitCompleted(event.response, onChunk, openai);
      completed = event.response;
      finished = true;
    } else if (event.type === 'response.failed' || event.type === 'error') {
      const error = event.error || event.response?.error || event;
      const detail = [error.code, error.message].filter(Boolean).join(': ') || JSON.stringify(event);
      throw new Error(`The model provider reported a response error${detail ? `: ${detail.slice(0, 500)}` : ''}`);
    }
  }
  if (!finished) throw new Error('The model stream ended before a finish event');
  return { cacheWriteTokens: completed.usage?.input_tokens_details?.cache_write_tokens };
}

module.exports = { generateResponses, requestFor };
