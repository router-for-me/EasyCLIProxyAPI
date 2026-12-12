'use strict';

const { usageTracker } = require('./provider-usage.cjs');
const { responseFrames, responseChunk, responseMetadataTracker } = require('./provider-wire.cjs');
const { emptyModelOutputError, withProviderDetails } = require('./model-provider-error.cjs');
const { responseOutputDiagnostics } = require('./responses-diagnostics.cjs');

const SIGNATURE_PREFIX = 'ecpa-openai-reasoning-v1:';
const MESSAGE_TEXT_FIELDS = new Map([['output_text', 'text'], ['refusal', 'refusal']]);
const DELTA_TYPES = new Map([
  ['response.output_text.delta', 'output_text'],
  ['response.refusal.delta', 'refusal'],
  ['response.reasoning_summary_text.delta', 'summary_text'],
  ['response.reasoning_text.delta', 'reasoning_text'],
]);
const MESSAGE_DONE_EVENTS = new Set([
  'response.output_text.done', 'response.refusal.done', 'response.content_part.done', 'response.output_item.done',
]);
const REPORTABLE_EVENTS = new Set([
  ...DELTA_TYPES.keys(), 'error', 'response.created', 'response.queued', 'response.in_progress',
  'response.completed', 'response.incomplete', 'response.failed',
  'response.output_item.added', 'response.content_part.added', ...MESSAGE_DONE_EVENTS,
  'response.reasoning_summary_part.added', 'response.reasoning_summary_part.done',
  'response.reasoning_summary_text.done', 'response.reasoning_text.done',
  'response.function_call_arguments.delta', 'response.function_call_arguments.done',
]);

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
      throw new Error('The model returned an unsupported output item');
    }
    if (!item.call_id || !item.name) throw new Error('The model returned an incomplete function call');
    let args;
    try {
      args = JSON.parse(item.arguments || '{}');
    } catch {
      throw new Error('The model returned invalid JSON arguments for a tool call');
    }
    if (!args || Array.isArray(args) || typeof args !== 'object') {
      throw new Error('The model returned non-object arguments for a tool call');
    }
    const part = { functionCall: { id: item.call_id, name: item.name, args } };
    part.thoughtSignature = signatureFor(item, prefix);
    prefix = [];
    parts.push(part);
  }
  return parts;
}

function textPart(kind, text) {
  if (typeof text !== 'string') throw new Error('The model returned invalid text content');
  return kind === 'summary_text' || kind === 'reasoning_text' ? { text, thought: true } : { text };
}

function isVisibleText(part) {
  return !part.thought && Boolean(part.text.trim());
}

function partKey(kind, outputIndex, partIndex) {
  if (!Number.isInteger(outputIndex) || !Number.isInteger(partIndex)) return kind;
  return `${outputIndex}:${partIndex}:${kind}`;
}

function stripBlankPrefix(text, prefix) {
  return prefix && text.startsWith(prefix) ? text.slice(prefix.length) : text;
}

function snapshotText(output, streamed, streamedBlank, openai) {
  const parts = [];
  for (const [outputIndex, item] of output.entries()) {
    const add = (kind, index, text) => {
      const key = partKey(kind, outputIndex, index);
      if (streamed.has(kind) || streamed.has(key)) return;
      const part = textPart(kind, text);
      const prefix = streamedBlank.get(key) ?? streamedBlank.get(kind);
      if (prefix && !part.text.trim()) return;
      part.text = stripBlankPrefix(part.text, prefix);
      parts.push(part);
    };
    if (item.type === 'message') {
      for (const [index, part] of (item.content || []).entries()) {
        const field = MESSAGE_TEXT_FIELDS.get(part.type);
        if (field) add(part.type, index, part[field]);
      }
    } else if (item.type === 'reasoning') {
      const summary = item.summary || [];
      const content = summary.length || openai ? summary : item.content || [];
      for (const [index, part] of content.entries()) {
        if (part.type === 'summary_text' || (!openai && part.type === 'reasoning_text')) {
          add(part.type, index, part.text);
        }
      }
    }
  }
  return parts;
}

function recordDoneText(type, event, done) {
  const rawItemId = event.item_id ?? event.item?.id;
  const itemId = typeof rawItemId === 'string' ? rawItemId : undefined;
  const add = (kind, rawIndex, text) => {
    if (typeof text !== 'string' || !text.trim()) return;
    const index = Number.isInteger(rawIndex) ? rawIndex : undefined;
    const outputIndex = Number.isInteger(event.output_index) ? event.output_index : undefined;
    const key = outputIndex !== undefined && index !== undefined ? partKey(kind, outputIndex, index)
      : itemId ? JSON.stringify([itemId, index, kind]) : kind;
    done.set(key, { kind, outputIndex, index, itemId: itemId ?? done.get(key)?.itemId, text });
  };
  const addPart = (part, index) => {
    const field = MESSAGE_TEXT_FIELDS.get(part?.type);
    if (field) add(part.type, index, part[field]);
  };
  switch (type) {
    case 'response.output_text.done':
      add('output_text', event.content_index, event.text);
      break;
    case 'response.refusal.done':
      add('refusal', event.content_index, event.refusal);
      break;
    case 'response.content_part.done':
      addPart(event.part, event.content_index);
      break;
    case 'response.output_item.done':
      if (event.item?.type === 'message' && Array.isArray(event.item.content)) event.item.content.forEach(addPart);
      break;
  }
}

function recoverDoneText(done, streamedBlank) {
  const parts = [...done.values()];
  const indexed = parts.filter(part => part.outputIndex !== undefined && part.index !== undefined);
  indexed.sort((a, b) => a.outputIndex - b.outputIndex || a.index - b.index);
  const recovered = [...indexed];
  for (const part of parts) {
    if (part.outputIndex !== undefined && part.index !== undefined) continue;
    const { kind, itemId, index, text } = part;
    const duplicates = other => other.kind === kind && other.itemId === itemId &&
      (index === undefined ? other.text === text : other.index === index);
    if (!itemId && parts.some(other => other.kind === kind &&
      (other.itemId || (other.outputIndex !== undefined && other.index !== undefined)))) continue;
    if (itemId && (indexed.some(duplicates) || (index === undefined &&
      parts.some(other => other.index !== undefined && duplicates(other))))) continue;
    recovered.push(part);
  }
  return recovered.map(({ kind, outputIndex, index, text }) => ({
    text: stripBlankPrefix(text, streamedBlank.get(partKey(kind, outputIndex, index)) ?? streamedBlank.get(kind)),
  }));
}

async function emitCompleted(response, onChunk, { openai }, { streamed, streamedBlank, done, hasText, usage }) {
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
    const status = ['queued', 'in_progress', 'incomplete', 'cancelled'].includes(response.status) ? response.status : 'unknown';
    throw new Error(`The model response did not complete: ${status}`);
  }
  let text = snapshotText(response.output || [], streamed, streamedBlank, openai);
  if (reason === 'STOP' && !parts.length && !hasText && !text.some(isVisibleText)) {
    const recovered = recoverDoneText(done, streamedBlank);
    if (!recovered.length) throw emptyModelOutputError();
    text = [...text.filter(part => part.thought), ...recovered];
  }
  if (text.length) await onChunk(responseChunk(text));
  await onChunk(responseChunk(parts, reason));
  if (usage) await onChunk({ usageMetadata: usage.metadata });
  return { cacheWriteTokens: usage?.cacheWriteTokens };
}

function parseFrame({ data, format }) {
  try {
    const value = JSON.parse(data);
    if (value && typeof value === 'object' && !Array.isArray(value)) return value;
  } catch { /* ignore */ }
  throw new Error(format === 'JSON' ? 'The model provider returned invalid JSON' : 'The model provider returned invalid stream data');
}

async function emitDelta(type, event, onChunk, openai, streamed, streamedBlank) {
  const kind = DELTA_TYPES.get(type);
  if (!kind || (openai && kind === 'reasoning_text')) return;
  const part = textPart(kind, event.delta);
  const index = kind === 'summary_text' ? event.summary_index : event.content_index;
  const visible = isVisibleText(part);
  const key = partKey(kind, event.output_index, index);
  if (part.thought ? part.text : visible) {
    streamed.add(key);
    streamedBlank.delete(key);
  } else if (!part.thought && part.text && !streamed.has(key)) {
    streamedBlank.set(key, (streamedBlank.get(key) || '') + part.text);
  }
  await onChunk(responseChunk([part]));
  return visible;
}

async function readResponses(response, onChunk, options) {
  const { openai, apiKey, signal, fallbackModel } = options;
  const streamed = new Set();
  const streamedBlank = new Map();
  const done = new Map();
  const outputDiagnostics = responseOutputDiagnostics();
  const observeUsage = usageTracker(options.onUsage);
  const meta = responseMetadataTracker(fallbackModel);
  const emit = chunk => onChunk(meta.attach(chunk));
  let format;
  let lastEvent = 'none';
  let end = 'EOF';
  let usage;
  let problem;
  let completedOutput;
  let hasText = false;
  try {
    for await (const frame of responseFrames(response, { signal })) {
      format = frame.format;
      if (format === 'SSE' && frame.data === '[DONE]') {
        end = '[DONE]';
        break;
      }
      end = 'invalid_data';
      const event = parseFrame(frame);
      const type = event.type ?? frame.event ?? (event.error ? 'error' : undefined);
      const snapshot = event.response ?? event;
      if (format === 'JSON' || event.response || type === 'response.completed' || type === 'response.incomplete') {
        meta.observe(snapshot);
      }
      usage = observeUsage(snapshot.usage) ?? usage;
      if (format === 'SSE') lastEvent = REPORTABLE_EVENTS.has(type) ? type : 'unknown';
      if (snapshot.error || event.error || type === 'response.failed' || type === 'error' ||
          (format === 'JSON' && snapshot.status === 'failed')) {
        end = 'provider_error';
        problem = event;
        throw new Error('The model provider reported a response error');
      }
      if (format === 'JSON' || type === 'response.completed' || type === 'response.incomplete') {
        if ((format === 'JSON' || snapshot.output != null) && !Array.isArray(snapshot.output)) {
          throw new Error('The model provider returned a response without a valid output list');
        }
        completedOutput = snapshot.output;
        return await emitCompleted(snapshot, emit, options, { streamed, streamedBlank, done, hasText, usage });
      }
      outputDiagnostics.observe(type, event);
      if (!hasText && MESSAGE_DONE_EVENTS.has(type)) recordDoneText(type, event, done);
      if (await emitDelta(type, event, emit, openai, streamed, streamedBlank) && !hasText) {
        hasText = true;
        done.clear();
      }
      end = 'read_error';
    }
    format ??= 'SSE';
    if (end !== '[DONE]') end = 'EOF';
    const error = new Error('The model stream ended before a finish event');
    if (end === 'EOF') error.transientStream = true;
    throw error;
  } catch (error) {
    if (signal?.aborted || !format) throw error;
    const details = [`format=${format}`];
    if (format === 'SSE') details.push(`last_event=${lastEvent}`);
    if (error.code === 'MODEL_OUTPUT_EMPTY') {
      details.push('end=empty_output', outputDiagnostics.describe(completedOutput, usage?.counts));
    } else {
      details.push(`end=${end}`);
    }
    throw withProviderDetails(error, response, problem, apiKey, details);
  }
}

module.exports = { readResponses, signatureFor, signatureFrom };
