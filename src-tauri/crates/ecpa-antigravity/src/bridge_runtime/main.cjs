'use strict';

const path = require('node:path');
const fs = require('node:fs');
const os = require('node:os');
const { app, dialog, MenuItem, shell } = require('electron');
const bridge = require('./bridge-config.cjs');
const { inventoryPath } = require('./cloud-proxy.cjs');
const lsRestart = require('./ls-restart.cjs');
const historySync = require('./history-sync.cjs');
const mcpSync = require('./mcp-sync.cjs');

const bridgeConfig = bridge.readBridgeConfig();
const userDataDir = app.getPath('userData');
const originalGeminiDir = path.join(os.homedir(), '.gemini');

if (bridgeConfig.shareGeminiConfig !== false) {
  require('./shared-config.cjs').linkSharedConfig(
    path.join(userDataDir, 'gemini'),
    originalGeminiDir,
  );
}

const historyMode = bridgeConfig.syncConversationHistory ? 'shared' : 'separate';
historySync.applyHistoryMode(
  path.join(userDataDir, 'gemini', 'ecpa-antigravity'),
  path.join(originalGeminiDir, 'antigravity'),
  historyMode,
);
if (historyMode === 'shared') historySync.warnIfOriginalRunning(app, dialog);

try {
  mcpSync.applyMcpMode(
    userDataDir,
    originalGeminiDir,
    bridgeConfig.syncMcpConfig ? 'shared' : 'separate',
  );
} catch (error) {
  console.error(`[ecpa-antigravity] MCP sync skipped: ${error.message}`);
}

function showCloudInventory() {
  const file = inventoryPath();
  if (fs.existsSync(file)) shell.showItemInFolder(file);
  else void shell.openPath(path.dirname(file));
}

function showBridgeConfig() {
  const file = bridge.bridgeConfigPath();
  if (file && fs.existsSync(file)) shell.showItemInFolder(file);
  else void shell.openPath(userDataDir);
}

function reloadModels() {
  void lsRestart.restartWith(() => undefined).catch(error => {
    console.error('[ecpa-antigravity] Failed to restart language server:', error.message);
  });
}

function bridgeMenuItems() {
  return [
    { id: 'ecpa-agy-reload-models', label: '重新加载 CPA 模型目录', click: reloadModels },
    { id: 'ecpa-agy-cloud-inventory', label: '显示云端请求清单', click: showCloudInventory },
    { id: 'ecpa-agy-bridge-config', label: '打开 CPA 桥接配置位置', click: showBridgeConfig },
  ];
}

function addModelMenu(menu) {
  if (menu.getMenuItemById('ecpa-agy-reload-models')) return;
  const submenu = menu.items[0]?.submenu;
  if (!submenu) return;
  bridgeMenuItems().forEach((item, index) => {
    submenu.insert(Math.min(index + 1, submenu.items.length), new MenuItem(item));
  });
}

function addTrayMenu(insertTrayMenuItem) {
  insertTrayMenuItem(3, { type: 'separator' });
  bridgeMenuItems().forEach((item, index) => insertTrayMenuItem(4 + index, item));
}

module.exports = { addModelMenu, addTrayMenu };
