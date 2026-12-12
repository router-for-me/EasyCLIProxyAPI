'use strict';

// One-way sync of global MCP configuration from `~/.gemini/config/mcp_config.json` into
// the isolated copy's `<userData>/gemini/config/mcp_config.json`.
// Never modifies the original file. Backs up a pre-existing copy-local file as
// `mcp_config.json.ecpa-local` and refuses to overwrite a copy-local file that the user
// edited after the last sync.
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { parseMcpConfig } = require('./mcp-json.cjs');

const STATE_FILE = 'mcp-sync-state.json';

function sha256(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function readState(statePath) {
  try {
    const parsed = JSON.parse(fs.readFileSync(statePath, 'utf8'));
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch {
    return {};
  }
}

function writeAtomic(filePath, content) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmp = `${filePath}.ecpa-tmp-${process.pid}-${Date.now()}`;
  fs.writeFileSync(tmp, content);
  try {
    fs.renameSync(tmp, filePath);
  } catch (error) {
    fs.rmSync(tmp, { force: true });
    throw error;
  }
}

function writeState(statePath, state) {
  writeAtomic(statePath, `${JSON.stringify(state, null, 2)}\n`);
}

function isFile(filePath) {
  const stat = fs.lstatSync(filePath, { throwIfNoEntry: false });
  return Boolean(stat && stat.isFile());
}

function applyMcpMode(userDataDir, originalGeminiDir, mode, { log = console } = {}) {
  const targetDir = path.join(userDataDir, 'gemini', 'config');
  const targetFile = path.join(targetDir, 'mcp_config.json');
  const backupFile = `${targetFile}.ecpa-local`;
  const statePath = path.join(userDataDir, STATE_FILE);
  const sourceFile = path.join(originalGeminiDir, 'config', 'mcp_config.json');

  if (mode === 'separate') {
    const state = readState(statePath);
    if (!state.syncedHash) return { status: 'separate-noop' };
    if (isFile(targetFile)) {
      const currentHash = sha256(fs.readFileSync(targetFile));
      if (currentHash !== state.syncedHash) {
        // User edited the synced copy locally: keep their edits and clear sync tracking.
        writeState(statePath, {});
        log.info('[ecpa-antigravity] mcp_config.json was modified locally; keeping local edits in separate mode');
        return { status: 'kept-local-edits' };
      }
    }
    if (isFile(backupFile)) {
      fs.renameSync(backupFile, targetFile);
      writeState(statePath, {});
      log.info('[ecpa-antigravity] restored mcp_config.json from .ecpa-local backup');
      return { status: 'restored-backup' };
    }
    if (isFile(targetFile)) fs.rmSync(targetFile, { force: true });
    writeState(statePath, {});
    return { status: 'cleared-synced' };
  }

  if (mode !== 'shared') {
    throw new Error(`Invalid MCP sync mode: ${mode}`);
  }

  if (!fs.existsSync(sourceFile)) {
    return { status: 'source-missing' };
  }

  const rawSource = fs.readFileSync(sourceFile, 'utf8');
  const parsed = parseMcpConfig(rawSource);
  const normalized = `${JSON.stringify(parsed, null, 2)}\n`;
  const nextHash = sha256(Buffer.from(normalized, 'utf8'));

  const state = readState(statePath);
  if (isFile(targetFile)) {
    const currentHash = sha256(fs.readFileSync(targetFile));
    if (currentHash === nextHash) {
      if (state.syncedHash !== nextHash) writeState(statePath, { syncedHash: nextHash, updatedAt: new Date().toISOString() });
      return { status: 'unchanged' };
    }
    if (state.syncedHash) {
      if (currentHash !== state.syncedHash) {
        log.warn('[ecpa-antigravity] mcp_config.json has local edits since last sync; skipping overwrite');
        return { status: 'skipped-local-edits' };
      }
    } else if (!isFile(backupFile)) {
      fs.renameSync(targetFile, backupFile);
      log.info('[ecpa-antigravity] backed up local mcp_config.json to mcp_config.json.ecpa-local');
    } else {
      log.warn('[ecpa-antigravity] local mcp_config.json exists alongside .ecpa-local backup; skipping overwrite');
      return { status: 'skipped-backup-exists' };
    }
  }

  writeAtomic(targetFile, normalized);
  writeState(statePath, { syncedHash: nextHash, updatedAt: new Date().toISOString() });
  log.info('[ecpa-antigravity] synced global mcp_config.json (one-way)');
  return { status: 'synced' };
}

module.exports = {
  STATE_FILE,
  applyMcpMode,
};
