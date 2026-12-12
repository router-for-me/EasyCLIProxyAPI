'use strict';

const fs = require('node:fs');
const { isDeepStrictEqual } = require('node:util');
const { contentHashes, commonPrefixLength, prepareInstructions } = require('./prompt-history.cjs');

const TOOL_TTL_MS = 14 * 24 * 60 * 60 * 1000;
const MAX_SESSIONS = 100;

function sameToolSchema(left, right) {
  return isDeepStrictEqual(left.parameters, right.parameters)
    && isDeepStrictEqual(left.parametersJsonSchema, right.parametersJsonSchema);
}

function updateTools(catalog, declarations, now, { freezeDescription = false } = {}) {
  let changed = false;
  for (const declaration of declarations) {
    const entry = catalog.find(item => item.declaration.name === declaration.name);
    if (!entry) {
      catalog.push({ declaration, seenAt: now });
      changed = true;
      continue;
    }
    if (!isDeepStrictEqual(entry.declaration, declaration)) {
      if (!freezeDescription || !sameToolSchema(entry.declaration, declaration)) {
        entry.declaration = declaration;
        changed = true;
      }
    }
    entry.seenAt = now;
  }
  const entries = catalog.filter(item => now - item.seenAt <= TOOL_TTL_MS);
  return { entries, changed: changed || entries.length !== catalog.length };
}

function allowsCheckpointTools(warmTools, callableTools) {
  if (!warmTools?.length) return false;
  if (!callableTools.length) return true;
  const byName = new Map(warmTools.map(tool => [tool.name, tool]));
  return callableTools.every(tool => {
    const warm = byName.get(tool.name);
    return warm && sameToolSchema(warm, tool);
  });
}

function withoutToolNameFilter(toolConfig, mode) {
  const { allowedFunctionNames, ...calling } = toolConfig?.functionCallingConfig || {};
  return { ...toolConfig, functionCallingConfig: { ...calling, mode } };
}

class PromptStability {
  constructor(file) {
    this.file = file;
    this.catalogs = this.readCatalogs();
    this.sessions = new Map();
  }

  readCatalogs() {
    try {
      return this.file && fs.existsSync(this.file) ? JSON.parse(fs.readFileSync(this.file, 'utf8')) : {};
    } catch {
      return {};
    }
  }

  stableTools(connectionId, declarations, now = Date.now(), options) {
    const { entries, changed } = updateTools(this.catalogs[connectionId] || [], declarations, now, options);
    this.catalogs[connectionId] = entries;
    if (changed) this.save();
    return entries.map(item => item.declaration);
  }

  apply(connectionId, request, { describeUnavailable = false, sessionId = request.sessionId, requestType } = {}) {
    const offered = (request.tools || []).flatMap(group => group.functionDeclarations || []);
    if ((request.tools || []).some(group => !Array.isArray(group.functionDeclarations))) return { request };
    const calling = request.toolConfig?.functionCallingConfig;
    const mode = calling?.mode;
    const requested = new Set(calling?.allowedFunctionNames);
    const callableTools = mode === 'NONE' ? [] : offered.filter(tool => !requested.size || requested.has(tool.name));
    const plain = mode === 'NONE' ? {
      request: { ...request, toolConfig: withoutToolNameFilter(request.toolConfig, mode) },
      allowedTools: [],
      ...(describeUnavailable && { offered: new Set() }),
    } : { request };
    if (mode !== 'NONE' && requested.size && !callableTools.length) return plain;

    const planTools = offered.some(tool => tool.name === 'enter_plan_mode' || tool.name === 'exit_plan_mode');
    const isCheckpoint = requestType === 'checkpoint';
    const lane = planTools ? 'plan' : offered.length ? 'tools' : 'plain';
    const allowed = new Set(callableTools.map(tool => tool.name));
    let toolConfig = describeUnavailable && requested.size
      ? withoutToolNameFilter(request.toolConfig, mode) : plain.request.toolConfig;
    let session, hashes;
    if (isCheckpoint) {
      if (!offered.length && mode && mode !== 'AUTO' && mode !== 'NONE') return plain;
      const prepared = this.checkpointHistoryFor(connectionId, sessionId, lane, request.contents, callableTools);
      if (!prepared && describeUnavailable && requested.size && mode !== 'NONE') {
        return {
          request: { ...request, tools: [{ functionDeclarations: callableTools }], toolConfig },
          allowedTools: [...allowed], offered: allowed,
        };
      }
      if (!prepared) return plain;
      ({ session, hashes } = prepared);
      if (!offered.length) toolConfig = withoutToolNameFilter(toolConfig, 'NONE');
    } else {
      if (describeUnavailable && !offered.length) return plain;
      session = this.sessionFor(connectionId, sessionId, lane);
    }

    let tools, unavailable;
    const stable = prepareInstructions(session, request, {
      planTools, isCheckpoint, hashes,
      unavailableFor: freezeDescription => {
        tools = isCheckpoint ? session.lastTools
          : this.updateSessionTools(connectionId, session, offered, freezeDescription);
        unavailable = describeUnavailable ? tools.map(tool => tool.name).filter(name => !allowed.has(name)) : [];
        return unavailable;
      },
    });
    return {
      request: {
        ...request, systemInstruction: stable.systemInstruction, toolConfig,
        tools: tools.length ? [{ functionDeclarations: tools }] : undefined,
      },
      allowedTools: [...allowed],
      historyUpdates: stable.historyUpdates,
      offered: describeUnavailable && (planTools || unavailable.length) ? allowed : undefined,
      diagnostics: stable.diagnostics,
    };
  }

  updateSessionTools(connectionId, session, offered, freezeDescription) {
    const tools = this.stableTools(connectionId, offered, Date.now(), { freezeDescription });
    if (session && offered.length) session.lastTools = tools;
    return tools;
  }

  checkpointHistoryFor(connectionId, sessionId, preferredLane, contents = [], callableTools) {
    if (!sessionId) return;
    const lanes = new Map(['plan', 'tools'].map(lane => [JSON.stringify([connectionId, sessionId, lane]), lane]));
    let best, hashes, bestLane, bestPrefix = -1;
    for (const [key, session] of this.sessions) {
      const lane = lanes.get(key);
      if (!lane || !session.history || !allowsCheckpointTools(session.lastTools, callableTools)) continue;
      hashes ??= contentHashes(contents);
      const prefix = commonPrefixLength(session.lastHashes, hashes);
      if (prefix < bestPrefix || (prefix === bestPrefix && bestLane === preferredLane && lane !== preferredLane)) continue;
      best = session;
      bestLane = lane;
      bestPrefix = prefix;
    }
    if (best) return { session: best, hashes };
  }

  sessionFor(connectionId, sessionId, lane) {
    if (!sessionId) return;
    const key = JSON.stringify([connectionId, sessionId, lane]);
    const session = this.sessions.get(key) || {};
    this.sessions.delete(key);
    this.sessions.set(key, session);
    if (this.sessions.size > MAX_SESSIONS) this.sessions.delete(this.sessions.keys().next().value);
    return session;
  }

  save() {
    if (!this.file) return;
    const temporary = `${this.file}.${process.pid}.tmp`;
    try {
      fs.writeFileSync(temporary, JSON.stringify(this.catalogs) + '\n', { mode: 0o600 });
      fs.renameSync(temporary, this.file);
    } catch (error) {
      console.error('[ecpa-antigravity] 无法保存外部模型工具目录：', error.message);
    }
  }
}

module.exports = { PromptStability };
