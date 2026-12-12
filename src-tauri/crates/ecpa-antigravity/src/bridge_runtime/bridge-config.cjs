'use strict';

const fs = require('node:fs');
const path = require('node:path');

const TARGET_FILE = path.join(__dirname, 'bridge-target.json');

function readTarget() {
  if (process.env.ECPA_AGY_BRIDGE_CONFIG) {
    return {
      bridgeConfigPath: process.env.ECPA_AGY_BRIDGE_CONFIG,
      diagnosticsDir: process.env.ECPA_AGY_DIAGNOSTICS_DIR || path.dirname(process.env.ECPA_AGY_BRIDGE_CONFIG),
    };
  }
  try {
    return JSON.parse(fs.readFileSync(TARGET_FILE, 'utf8'));
  } catch {
    return {};
  }
}

function readBridgeConfig() {
  const target = readTarget();
  const fallback = {
    connections: [],
    shareGeminiConfig: true,
    syncConversationHistory: false,
    syncMcpConfig: false,
    diagnosticsDir: target.diagnosticsDir,
  };
  if (!target.bridgeConfigPath || !fs.existsSync(target.bridgeConfigPath)) return fallback;
  try {
    const parsed = JSON.parse(fs.readFileSync(target.bridgeConfigPath, 'utf8'));
    return {
      connections: Array.isArray(parsed.connections) ? parsed.connections : [],
      shareGeminiConfig: parsed.shareGeminiConfig !== false,
      syncConversationHistory: parsed.syncConversationHistory === true,
      syncMcpConfig: parsed.syncMcpConfig === true,
      diagnosticsDir: parsed.diagnosticsDir || target.diagnosticsDir,
    };
  } catch (error) {
    console.error('[ecpa-antigravity] Failed to read EasyCLIProxyAPI bridge config:', error.message);
    return fallback;
  }
}

function mapConnection(row, includeKey) {
  const effortOverride = Array.isArray(row.reasoningEffortsOverride)
    ? row.reasoningEffortsOverride
    : undefined;
  const reasoningEfforts = effortOverride !== undefined
    ? undefined
    : (Array.isArray(row.reasoningEfforts) && row.reasoningEfforts.length ? row.reasoningEfforts : undefined);
  return {
    id: row.id,
    source: row.source || 'cpa',
    model: row.model,
    displayName: row.displayName || undefined,
    baseUrl: row.baseUrl,
    ...(includeKey ? { apiKey: row.apiKey || '' } : {}),
    wireMode: row.wireMode || 'auto',
    contextTokens: row.contextTokens,
    orchestratorContextTokens: row.orchestratorContextTokens || undefined,
    orchestratorOnly: row.orchestratorOnly === true,
    effortOverride,
    reasoningEfforts,
    supportsImages: row.supportsImages !== false,
  };
}

function listConnections() {
  return readBridgeConfig()
    .connections
    .filter(item => item && item.enabled !== false && item.id && item.model && item.baseUrl)
    .map(row => mapConnection(row, false));
}

async function resolveConnection(id) {
  const row = readBridgeConfig().connections.find(item => item && item.id === id && item.enabled !== false);
  if (!row) throw new Error('该模型连接已移除或已停用，请在 EasyCLIProxyAPI 的 Antigravity管理中检查配置。');
  return mapConnection(row, true);
}

function diagnosticsDir(fallbackUserData) {
  const target = readTarget();
  const configured = readBridgeConfig().diagnosticsDir || target.diagnosticsDir;
  if (configured) {
    try {
      fs.mkdirSync(configured, { recursive: true, mode: 0o700 });
      return configured;
    } catch { /* Fall back to Electron userData */ }
  }
  return fallbackUserData;
}

function bridgeConfigPath() {
  return readTarget().bridgeConfigPath || '';
}

module.exports = {
  readBridgeConfig,
  listConnections,
  resolveConnection,
  diagnosticsDir,
  bridgeConfigPath,
};
