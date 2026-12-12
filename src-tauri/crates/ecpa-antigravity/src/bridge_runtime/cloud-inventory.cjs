'use strict';

const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const { cacheSample } = require('./provider-usage.cjs');

const SAMPLED = {
  '/v1internal:streamGenerateContent': { request: true, response: true },
  '/v1internal:fetchAvailableModels': { request: true, response: true, catalogue: true },
  '/v1internal:writeTrajectoryAcls': { request: true },
  '/v1internal:listExperiments': { response: true, orchestratorFlags: true },
};
const MAX_SAMPLE = 8 * 1024 * 1024;
const MAX_DEPTH = 24;
const MAX_VALUES = 64;
const MAX_FLAG_TEXT = 16 * 1024;
const SENSITIVE_KEY = /project|email|user|account|secret|password|credential|cookie|session|^auth|(?:access|refresh|id|auth|bearer|oauth)_?token|(?:api|private|access)_?key/i;
const ROLE_VALUE = new Set(['user', 'model', 'function', 'system', 'tool']);
const ROLE_PATHS = new Set(['.request.contents[].role', '.request.systemInstruction.role', '.response.candidates[].content.role']);
const ENUM_PATHS = new Set(['.request.toolConfig.functionCallingConfig.mode', '.response.candidates[].finishReason']);
const TOOL_PATHS = new Set([
  '.request.tools[].functionDeclarations[].name',
  '.request.contents[].parts[].functionCall.name', '.request.contents[].parts[].functionResponse.name',
  '.response.candidates[].content.parts[].functionCall.name',
]);
const MODEL_FIELDS = /^\.models\..+\.(?:displayName|model|apiProvider|modelProvider|maxTokens|maxOutputTokens|supportsImages|supportsThinking|recommended)$/;

function modelOf(document) {
  const model = document?.model ?? document?.request?.model;
  return typeof model === 'string' ? model : undefined;
}

function newShape() {
  return { types: new Set(), values: new Map(), fields: new Map(), items: undefined };
}

function keepValue(context, value) {
  if (context.sensitive) return false;
  if (context.catalogue && MODEL_FIELDS.test(context.path)) {
    return typeof value !== 'string' || value.length <= 200;
  }
  if (typeof value !== 'string') return false;
  if (ROLE_PATHS.has(context.path)) return ROLE_VALUE.has(value);
  if (ENUM_PATHS.has(context.path)) return /^[A-Z][A-Z0-9_]{1,63}$/.test(value);
  return TOOL_PATHS.has(context.path);
}

function addShape(shape, value, context) {
  const type = Array.isArray(value) ? 'array' : value === null ? 'null' : typeof value;
  shape.types.add(type);
  if (context.depth >= MAX_DEPTH || context.path.endsWith('.functionResponse.response')) return;
  if (type === 'array') {
    shape.items ??= newShape();
    for (const item of value) addShape(shape.items, item, { ...context, path: context.path + '[]', depth: context.depth + 1 });
    return;
  }
  if (type === 'object') {
    for (const [key, child] of Object.entries(value)) {
      if (!shape.fields.has(key)) shape.fields.set(key, newShape());
      addShape(shape.fields.get(key), child, {
        ...context, path: `${context.path}.${key}`, depth: context.depth + 1,
        sensitive: context.sensitive || SENSITIVE_KEY.test(key),
      });
    }
    return;
  }
  if (type === 'null' || !keepValue(context, value)) return;
  if (!shape.values.has(type)) shape.values.set(type, new Set());
  const values = shape.values.get(type);
  if (values.size < MAX_VALUES) values.add(value);
}

function serializeShape(shape) {
  const type = [...shape.types].sort().join('|');
  if (!shape.values.size && !shape.fields.size && !shape.items) return type;
  const out = { type };
  if (shape.values.size) out.values = Object.fromEntries([...shape.values].map(([name, set]) => [name, [...set]]));
  if (shape.fields.size) out.fields = Object.fromEntries([...shape.fields].map(([key, child]) => [key, serializeShape(child)]));
  if (shape.items) out.items = serializeShape(shape.items);
  return out;
}

function decodeBody(buffer, encoding, maxOutputLength = MAX_SAMPLE) {
  switch ((encoding || 'identity').toLowerCase()) {
    case 'identity': return buffer;
    case 'gzip': return zlib.gunzipSync(buffer, { maxOutputLength });
    case 'deflate': return zlib.inflateSync(buffer, { maxOutputLength });
    case 'br': return zlib.brotliDecompressSync(buffer, { maxOutputLength });
    default: throw new Error(`Unsupported content encoding: ${encoding}`);
  }
}

function planExecuteFlag(name, stringValue) {
  if (typeof stringValue !== 'string') return { name };
  try {
    const executionModel = JSON.parse(stringValue)?.executionModel;
    if (typeof executionModel === 'string' && /^MODEL_[A-Z0-9_]{1,96}$/.test(executionModel)) {
      return { name, stringValue: JSON.stringify({ executionModel }) };
    }
  } catch { /* ignore */ }
  return { name };
}

function orchestratorFlags(document, found = []) {
  if (Array.isArray(document)) {
    for (const item of document) orchestratorFlags(item, found);
  } else if (document && typeof document === 'object') {
    const name = ['name', 'flag', 'flagName', 'key', 'id'].map(key => document[key]).find(value => typeof value === 'string');
    if (name && /orchestrator|aicode/i.test(name)) {
      found.push(JSON.stringify(document).slice(0, MAX_FLAG_TEXT));
    } else if (name === 'enable-inference-traffic-migration') {
      const { boolValue } = document;
      found.push(JSON.stringify(typeof boolValue === 'boolean' ? { name, boolValue } : { name }));
    } else if (name === 'plan-execute-config') {
      found.push(JSON.stringify(planExecuteFlag(name, document.stringValue)));
    } else {
      for (const value of Object.values(document)) orchestratorFlags(value, found);
    }
  }
  return found;
}

function payloads(text, contentType) {
  if (!/event-stream/i.test(contentType || '')) return [JSON.parse(text)];
  return text.split(/\r?\n/).filter(line => line.startsWith('data:'))
    .map(line => line.slice(5).trim()).filter(data => data && data !== '[DONE]')
    .map(data => JSON.parse(data));
}

const MAX_VARIANTS = 10;
const MAX_CALLS = 200;

function withVariant(variants = {}, hash, description) {
  const { [hash]: _, ...others } = variants;
  return Object.fromEntries([...Object.entries(others), [hash, description]].slice(-MAX_VARIANTS));
}

class Inventory {
  constructor(file) {
    this.file = file;
    this.entries = new Map();
    this.timer = undefined;
    this.loggedVariants = new Set();
    if (file) this.appendCalls(calls => fs.writeFileSync(calls, '', { mode: 0o600 }));
  }

  appendCalls(write) {
    if (!this.file) return;
    try {
      write(path.join(path.dirname(this.file), 'external-calls.jsonl'));
    } catch (error) {
      console.error('[ecpa-antigravity] 无法保存外部调用记录：', error.message);
    }
  }

  logCall(url, call, shape) {
    if (!this.file) return;
    const lines = [];
    for (const [kind, hash, description] of [
      ['system', shape.system, shape.systemSections], ['tools', shape.tools, shape.toolList],
    ]) {
      if (this.loggedVariants.has(kind + hash)) continue;
      this.loggedVariants.add(kind + hash);
      lines.push({ variant: kind, hash, description });
    }
    lines.push({ path: url, ...call });
    this.appendCalls(calls => fs.appendFileSync(calls, lines.map(line => JSON.stringify(line) + '\n').join(''), { mode: 0o600 }));
  }

  entry(method, url) {
    const parsed = new URL(url, 'http://localhost');
    const key = `${method} ${parsed.pathname}`;
    if (!this.entries.has(key)) {
      this.entries.set(key, { method, path: parsed.pathname, count: 0, queryKeys: [], models: {}, statuses: {} });
    }
    return { entry: this.entries.get(key), parsed };
  }

  record({ method, url, model, status, jsonParsingSkipped }) {
    const { entry, parsed } = this.entry(method, url);
    entry.count += 1;
    for (const name of parsed.searchParams.keys()) {
      if (!entry.queryKeys.includes(name)) entry.queryKeys.push(name);
    }
    if (model) entry.models[model] = (entry.models[model] || 0) + 1;
    if (jsonParsingSkipped) entry.unparsedJsonRequests = (entry.unparsedJsonRequests ?? 0) + 1;
    entry.statuses[status] = (entry.statuses[status] || 0) + 1;
    this.scheduleWrite();
  }

  outline(url, contents) {
    const { entry } = this.entry('POST', url);
    const ids = new Map();
    const outline = (contents || []).map(content => `${content.role}: ` + (content.parts || []).map(part => {
      if (part.functionCall) {
        const { id, name } = part.functionCall;
        if (id) ids.set(id, `c${ids.size + 1}`);
        return `call(${name}${id ? `#${ids.get(id)}` : ''}${part.thoughtSignature ? ',sig' : ''})`;
      }
      if (part.functionResponse) {
        const { id, name } = part.functionResponse;
        return `result(${name}${id ? `#${ids.get(id) || 'unknown'}` : ''})`;
      }
      if (part.thought) return 'thought';
      if (typeof part.text === 'string') return 'text';
      return Object.keys(part).join('+');
    }).join(', '));
    entry.recentOutlines = [...(entry.recentOutlines || []), outline].slice(-3);
    this.scheduleWrite();
  }

  externalCall(url, {
    model, providerModel, reasoningEffort, usage, cacheUsage, session, requestType, userTurns,
    contentsCount, matchedPrefixCount, stabilityResetReason, shape, systemUpdate, cacheWriteTokens, unofferedCalls,
    generations, postAttempts, usageReports, failed, cancelled, durationMs, transportFailures,
    systemUpdateBytes, sessionSingleTool, hostRetryHint,
  }) {
    const { entry } = this.entry('POST', url);
    const totals = entry.cache ??= { promptTokens: 0, cachedTokens: 0, hitRate: null };
    const sample = cacheUsage ?? cacheSample(usage);
    const input = usage?.promptTokenCount ?? 0;
    totals.promptTokens += input;
    totals.cachedTokens += sample?.cachedTokens ?? 0;
    const unreported = input - (sample?.promptTokens ?? 0);
    if (unreported) totals.unreportedPromptTokens = (totals.unreportedPromptTokens ?? 0) + unreported;
    const knownInput = totals.promptTokens - (totals.unreportedPromptTokens ?? 0);
    totals.hitRate = knownInput ? Number((totals.cachedTokens / knownInput).toFixed(3)) : null;
    entry.systemVariants = withVariant(entry.systemVariants, shape.system, shape.systemSections);
    entry.toolVariants = withVariant(entry.toolVariants, shape.tools, shape.toolList);
    const call = {
      at: new Date().toISOString(), model, providerModel, reasoningEffort, session, requestType, userTurns,
      ...(contentsCount !== undefined ? { contentsCount } : {}),
      ...(matchedPrefixCount !== undefined ? { matchedPrefixCount } : {}),
      ...(stabilityResetReason ? { stabilityResetReason } : {}),
      system: shape.system, tools: shape.tools, systemUpdate, generations, postAttempts, usageReports,
      ...(sessionSingleTool && { sessionSingleTool }),
      ...(systemUpdateBytes && { systemUpdateBytes }),
      ...(hostRetryHint && { hostRetryHint }),
      promptTokens: usage?.promptTokenCount, cachedTokens: usage?.cachedContentTokenCount, cacheWriteTokens,
      ...(unreported ? { unreportedPromptTokens: unreported } : {}),
      outputTokens: usage?.outputTokenCount, reasoningTokens: usage?.thoughtsTokenCount,
      failed, cancelled,
      ...(unofferedCalls ? { unofferedCalls } : {}),
      ...(transportFailures?.length ? { durationMs, transportFailures } : {}),
    };
    entry.recentCalls = [...(entry.recentCalls || []), call].slice(-MAX_CALLS);
    this.logCall(url, call, shape);
    this.scheduleWrite();
  }

  wantsResponse(url) {
    return Boolean(SAMPLED[new URL(url, 'http://localhost').pathname]?.response);
  }

  sampleRequest(method, url, document) {
    const { entry, parsed } = this.entry(method, url);
    entry.modelNamesInBody ??= {};
    const model = modelOf(document);
    if (model) entry.modelNamesInBody[model] = (entry.modelNamesInBody[model] || 0) + 1;
    const target = SAMPLED[parsed.pathname];
    if (!target?.request) return;
    if (document === undefined) {
      entry.sampleErrors = (entry.sampleErrors || 0) + 1;
      return;
    }
    this.addSample(entry, 'requestShape', [document], false);
  }

  sampleResponse(method, url, body, headers) {
    const { entry, parsed } = this.entry(method, url);
    const target = SAMPLED[parsed.pathname];
    if (!target?.response || !body.length || body.length > MAX_SAMPLE) return;
    let documents;
    try {
      documents = payloads(decodeBody(body, headers['content-encoding']).toString('utf8'), headers['content-type']);
    } catch {
      entry.sampleErrors = (entry.sampleErrors || 0) + 1;
      return;
    }
    this.addSample(entry, 'responseShape', documents, Boolean(target.catalogue));
    if (target.orchestratorFlags) entry.orchestratorFlags = documents.flatMap(document => orchestratorFlags(document));
  }

  addSample(entry, field, documents, catalogue) {
    entry[field] ??= newShape();
    for (const document of documents) {
      addShape(entry[field], document, { path: '', depth: 0, sensitive: false, catalogue });
    }
    this.scheduleWrite();
  }

  snapshot() {
    return [...this.entries.values()].sort((a, b) => b.count - a.count).map(entry => ({
      ...entry,
      ...(entry.requestShape ? { requestShape: serializeShape(entry.requestShape) } : {}),
      ...(entry.responseShape ? { responseShape: serializeShape(entry.responseShape) } : {}),
    }));
  }

  scheduleWrite() {
    if (!this.file || this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.write();
    }, 500);
    this.timer.unref();
  }

  write() {
    if (!this.file) return;
    const content = JSON.stringify({ updatedAt: new Date().toISOString(), requests: this.snapshot() }, null, 2);
    try {
      const temporary = `${this.file}.${process.pid}.tmp`;
      fs.writeFileSync(temporary, content + '\n', { mode: 0o600 });
      fs.renameSync(temporary, this.file);
    } catch (error) {
      console.error('[ecpa-antigravity] 无法保存云端请求清单：', error.message);
    }
  }

  flush() {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.write();
  }

  close() {
    this.flush();
    this.file = undefined;
  }
}

module.exports = { Inventory, MAX_SAMPLE, decodeBody, modelOf };
