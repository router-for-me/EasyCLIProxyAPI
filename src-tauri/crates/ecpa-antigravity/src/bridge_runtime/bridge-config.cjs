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
  if (!target.bridgeConfigPath || !fs.existsSync(target.bridgeConfigPath)) {
    return {
      connections: [],
      shareGeminiConfig: true,
      syncConversationHistory: false,
      diagnosticsDir: target.diagnosticsDir,
    };
  }
  try {
    const parsed = JSON.parse(fs.readFileSync(target.bridgeConfigPath, 'utf8'));
    return {
      connections: Array.isArray(parsed.connections) ? parsed.connections : [],
      shareGeminiConfig: parsed.shareGeminiConfig !== false,
      syncConversationHistory: parsed.syncConversationHistory === true,
      diagnosticsDir: parsed.diagnosticsDir || target.diagnosticsDir,
    };
  } catch (error) {
    console.error('[ecpa-antigravity] Failed to read EasyCLIProxyAPI bridge config:', error.message);
    return {
      connections: [],
      shareGeminiConfig: true,
      syncConversationHistory: false,
      diagnosticsDir: target.diagnosticsDir,
    };
  }
}

function listConnections() {
  return readBridgeConfig()
    .connections
    .filter(item => item && item.enabled !== false && item.id && item.model && item.baseUrl)
    .map(({ id, source, model, displayName, baseUrl, wireMode, contextTokens, reasoningEfforts, supportsImages }) => ({
      id,
      source: source || 'cpa',
      model,
      displayName: displayName || undefined,
      baseUrl,
      wireMode: wireMode || 'auto',
      contextTokens,
      reasoningEfforts: Array.isArray(reasoningEfforts) && reasoningEfforts.length ? reasoningEfforts : undefined,
      supportsImages: supportsImages !== false,
    }));
}

async function resolveConnection(id) {
  const row = readBridgeConfig().connections.find(item => item && item.id === id && item.enabled !== false);
  if (!row) throw new Error('该模型连接已移除或已停用，请在 EasyCLIProxyAPI 的 Antigravity管理中检查配置。');
  return {
    id: row.id,
    source: row.source || 'cpa',
    model: row.model,
    displayName: row.displayName || undefined,
    baseUrl: row.baseUrl,
    apiKey: row.apiKey || '',
    wireMode: row.wireMode || 'auto',
    contextTokens: row.contextTokens,
    reasoningEfforts: Array.isArray(row.reasoningEfforts) && row.reasoningEfforts.length ? row.reasoningEfforts : undefined,
    supportsImages: row.supportsImages !== false,
  };
}

function diagnosticsDir(fallbackUserData) {
  const target = readTarget();
  const configured = readBridgeConfig().diagnosticsDir || target.diagnosticsDir;
  if (configured) {
    try {
      fs.mkdirSync(configured, { recursive: true, mode: 0o700 });
      return configured;
    } catch {
      // Fall back to Electron userData
    }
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
