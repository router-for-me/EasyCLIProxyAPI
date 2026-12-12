'use strict';

const { normalizeBaseUrl, messagesFor, toolsFor, requestProviderStream, clientHeaders, generationSession } = require('./provider-wire.cjs');
const { isOfficialOpenAI } = require('./reasoning.cjs');
const { readResponses, signatureFrom } = require('./responses-output.cjs');

function isCompatible(connection) {
  return !isOfficialOpenAI(connection);
}

function* callSignatures(request) {
  for (const content of request.contents || []) {
    if (content.role !== 'model') continue;
    for (const part of content.parts || []) {
      if (part.functionCall && !part.functionResponse) yield signatureFrom(part.thoughtSignature);
    }
  }
}

function inputContent(content) {
  if (typeof content === 'string') return content;
  return content.map(part => {
    if (part.type === 'text') return { type: 'input_text', text: part.text };
    return { type: 'input_image', image_url: part.image_url.url, detail: 'auto' };
  });
}

function prefixMessageParts(messages) {
  const parts = [];
  for (const message of messages) {
    if (!Array.isArray(message.content)) return null;
    for (const part of message.content) {
      let text;
      if (part?.type === 'output_text') text = part.text;
      else if (part?.type === 'refusal') text = part.refusal;
      if (typeof text !== 'string') return null;
      parts.push(text);
    }
  }
  return parts;
}

function collapseWhitespace(text) {
  let normalized = '';
  const starts = [];
  let space = -1;
  for (let index = 0; index < text.length; index++) {
    if (/\s/.test(text[index])) {
      if (normalized && space < 0) space = index;
      continue;
    }
    if (space >= 0) {
      normalized += ' ';
      starts.push(space);
      space = -1;
    }
    normalized += text[index];
    starts.push(index);
  }
  return { normalized, starts };
}

function matchPrefixSuffix(actual, expected, candidates) {
  if (actual.endsWith(expected)) return actual.length - expected.length;
  const { normalized, starts } = collapseWhitespace(actual);
  for (const candidate of candidates) {
    if (normalized.endsWith(candidate)) return starts[normalized.length - candidate.length];
  }
  return -1;
}

function originalTextOffset(input, start, offset) {
  let originalOffset = offset;
  for (let index = start; index < input.length && offset > input[index].content.length; index++) {
    offset -= input[index].content.length + 1;
    originalOffset--;
  }
  return originalOffset;
}

function consumePrefixText(input, content, messages) {
  if (!messages.length || (content && typeof content !== 'string')) return false;
  const parts = prefixMessageParts(messages);
  if (!parts) return false;
  const expected = parts.join('');
  if (!expected.trim()) return !content?.trim();

  const candidates = [...new Set([expected, parts.join(' ')].map(text => collapseWhitespace(text).normalized))];
  let start = input.length;
  let actual = content || '';
  let spaced = actual;
  let match = matchPrefixSuffix(actual, expected, candidates);
  while (match < 0 && input[start - 1]?.role === 'assistant' && typeof input[start - 1].content === 'string') {
    const previous = input[--start].content;
    actual = previous + actual;
    spaced = spaced ? `${previous}\n${spaced}` : previous;
    match = matchPrefixSuffix(actual, expected, candidates);
    if (match < 0) {
      const spacedMatch = matchPrefixSuffix(spaced, expected, candidates);
      if (spacedMatch >= 0) match = originalTextOffset(input, start, spacedMatch);
    }
  }
  if (match < 0) return false;
  input.length = start;
  const earlier = actual.slice(0, match);
  if (earlier) input.push({ role: 'assistant', content: earlier });
  return true;
}

function replayPrefix(input, content, prefix) {
  if (consumePrefixText(input, content, prefix.filter(item => item.type === 'message'))) {
    input.push(...prefix);
    return;
  }
  if (content) input.push({ role: 'assistant', content: inputContent(content) });
  input.push(...prefix.filter(item => item.type !== 'message'));
}

function consumeMergedPrefix(input, content, signatures) {
  if (signatures.length < 2 || signatures.some(metadata => !metadata)) return false;
  if (!signatures.slice(1).some(({ prefix }) => prefix.some(item => item.type === 'message'))) return false;
  const messages = signatures.flatMap(({ prefix }) => prefix.filter(item => item.type === 'message'));
  return consumePrefixText(input, content, messages);
}

function inputFor(request, historyUpdates, updateRole) {
  const signatures = callSignatures(request);
  const originalCallIds = new Map();
  const input = [];
  for (const message of messagesFor(request, historyUpdates, updateRole)) {
    if (message.role === 'tool') {
      input.push({
        type: 'function_call_output',
        call_id: originalCallIds.get(message.tool_call_id) || message.tool_call_id,
        output: message.content,
      });
      originalCallIds.delete(message.tool_call_id);
      continue;
    }
    if (message.role !== 'assistant') {
      input.push({ role: message.role, content: inputContent(message.content) });
      continue;
    }
    let content = message.content;
    const calls = message.tool_calls || [];
    const metadataByCall = calls.map(() => signatures.next().value);
    const merged = consumeMergedPrefix(input, content, metadataByCall);
    for (const [index, call] of calls.entries()) {
      const metadata = metadataByCall[index];
      if (metadata) {
        if (merged) input.push(...metadata.prefix);
        else replayPrefix(input, content, metadata.prefix);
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

function hasStrippedToolIds(request) {
  for (const content of request.contents || []) {
    for (const part of content.parts || []) {
      if (part.functionCall && !part.functionCall.id) return true;
      if (part.functionResponse && !part.functionResponse.id) return true;
    }
  }
  return false;
}

function requestFor(connection, request, effort, cache = {}) {
  if (!connection?.model) throw new Error('A model name is required');
  if (request.generationConfig?.responseMimeType &&
      request.generationConfig.responseMimeType !== 'text/plain') {
    throw new Error('The selected provider does not support this response format');
  }
  const updateRole = isCompatible(connection) ? 'user' : 'developer';
  const historyUpdates = cache.historyUpdates ?? (cache.systemUpdate ? [{ after: (request.contents || []).length, text: cache.systemUpdate }] : []);
  const input = inputFor(request, historyUpdates, updateRole);
  const tools = toolFields(request, cache.allowedTools);
  const singleToolCall = Boolean(tools.tools) && (Boolean(cache.singleToolCall) || hasStrippedToolIds(request));
  const payload = {
    model: connection.model,
    input,
    store: false,
    stream: true,
  };
  if (singleToolCall) payload.parallel_tool_calls = false;
  if (!isCompatible(connection)) {
    payload.include = ['reasoning.encrypted_content'];
    if (cache.key) payload.prompt_cache_key = cache.key;
  }
  if (effort) payload.reasoning = { effort };
  if (request.generationConfig?.maxOutputTokens != null) {
    payload.max_output_tokens = request.generationConfig.maxOutputTokens;
  }
  return { ...payload, ...tools };
}

async function generateResponses({
  connection, request, signal, onChunk, onPost, onTransportFailure, onResponseHeaders, onUsage, reasoningEffort, cache,
  canRetryStream, streamRetries, streamRetryDelay,
}) {
  const openai = !isCompatible(connection);
  const url = normalizeBaseUrl(connection?.baseUrl) + '/responses';
  const payload = requestFor(connection, request, reasoningEffort, cache);
  const headers = {
    'content-type': 'application/json',
    accept: 'text/event-stream',
    ...clientHeaders(connection, generationSession(connection, cache?.session)),
  };
  if (connection.apiKey) headers.authorization = `Bearer ${connection.apiKey}`;
  return requestProviderStream(url, {
    method: 'POST', headers, body: JSON.stringify(payload), signal, redirect: 'error',
  }, {
    apiKey: connection.apiKey, onPost, onTransportFailure, onResponseHeaders,
    onChunk, canRetryStream, streamRetries, streamRetryDelay,
  }, (response, emitChunk) => readResponses(response, emitChunk, {
    openai, apiKey: connection.apiKey, signal, onUsage, fallbackModel: connection.model,
  }));
}

module.exports = { generateResponses, hasStrippedToolIds, requestFor };
