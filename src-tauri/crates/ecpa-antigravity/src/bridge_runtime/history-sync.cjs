'use strict';

// Optionally links conversation history directories between the isolated copy and the
// original Antigravity installation before the language server starts.
// Summary databases stay copy-local because the language server rebuilds them on startup.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const HISTORY = ['conversations', 'brain', 'annotations', 'chapter_titles', 'presence'];
const MODES = ['separate', 'shared'];

function prepareChanges(copyAppDir, originalAppDir, mode, staging, platform) {
  const changes = [];
  for (const rel of HISTORY) {
    const target = path.join(copyAppDir, rel);
    const current = fs.lstatSync(target, { throwIfNoEntry: false });
    const backup = `${target}.ecpa-local`;
    const savedLink = path.join(staging, `${rel}.previous`);
    if (mode === 'separate') {
      const replacement = fs.lstatSync(backup, { throwIfNoEntry: false }) ? backup : null;
      if (current?.isSymbolicLink() || (!current && replacement)) {
        changes.push({ rel, target, previous: current ? savedLink : null, replacement, backup });
      }
      continue;
    }
    const source = path.join(originalAppDir, rel);
    fs.mkdirSync(source, { recursive: true });
    if (
      current?.isSymbolicLink() &&
      path.resolve(path.dirname(target), fs.readlinkSync(target)) === path.resolve(source)
    ) {
      continue;
    }
    if (current && !current.isSymbolicLink() && fs.lstatSync(backup, { throwIfNoEntry: false })) {
      throw new Error(`无法保留 ${target}：备份目录 ${backup} 已存在。`);
    }
    const replacement = path.join(staging, `${rel}.link`);
    fs.symlinkSync(source, replacement, platform === 'win32' ? 'junction' : 'dir');
    changes.push({
      rel,
      target,
      previous: current ? (current.isSymbolicLink() ? savedLink : backup) : null,
      replacement,
      backup,
    });
  }
  return changes;
}

function rollbackChanges(changes, mode) {
  const failures = [];
  for (const change of changes.reverse()) {
    try {
      if (change.installed) {
        if (mode === 'shared') fs.unlinkSync(change.target);
        else fs.renameSync(change.target, change.backup);
      }
      if (change.moved) fs.renameSync(change.previous, change.target);
    } catch (error) {
      failures.push(`${change.rel}: ${error.message}`);
    }
  }
  return failures;
}

function applyHistoryMode(copyAppDir, originalAppDir, mode, { platform = process.platform, log = console } = {}) {
  if (!MODES.includes(mode)) throw new Error('会话同步模式无效。');
  if (mode === 'separate' && !fs.existsSync(copyAppDir)) return;
  fs.mkdirSync(copyAppDir, { recursive: true });
  const staging = fs.mkdtempSync(path.join(copyAppDir, '.ecpa-history-'));
  let changes = [];
  let keepStaging = false;
  try {
    changes = prepareChanges(copyAppDir, originalAppDir, mode, staging, platform);
    for (const change of changes) {
      if (change.previous) {
        fs.renameSync(change.target, change.previous);
        change.moved = true;
      }
      if (change.replacement) {
        fs.renameSync(change.replacement, change.target);
        change.installed = true;
      }
    }
  } catch (error) {
    const failures = rollbackChanges(changes, mode);
    keepStaging = failures.length > 0;
    const recovery = keepStaging ? ` 回滚未完成：${failures.join('; ')}。中间文件保留在 ${staging}。` : '';
    throw new Error(`无法切换会话同步模式：${error.message}${recovery}`, { cause: error });
  } finally {
    if (!keepStaging) fs.rmSync(staging, { recursive: true, force: true });
  }
  for (const change of changes) log.info(`[ecpa-antigravity] history ${change.rel}: ${mode}`);
}

function processCheck(platform) {
  if (platform === 'win32') return ['tasklist', ['/FI', 'IMAGENAME eq Antigravity.exe', '/FO', 'CSV', '/NH']];
  if (platform === 'darwin') return ['pgrep', ['-f', 'Antigravity\\.app/Contents/MacOS/Antigravity']];
  return ['pgrep', ['-x', 'antigravity']];
}

function originalRunning(platform = process.platform, run = spawnSync) {
  const [command, args] = processCheck(platform);
  const result = run(command, args, { encoding: 'utf8', timeout: 3000, windowsHide: true });
  if (result.error) return false;
  if (platform === 'win32') return /"Antigravity\.exe"/i.test(result.stdout || '');
  return result.status === 0;
}

function warnIfOriginalRunning(app, dialog) {
  app.on('ready', () => {
    if (!originalRunning()) return;
    const choice = dialog.showMessageBoxSync({
      type: 'warning',
      buttons: ['退出 Antigravity CPA', '仍然打开'],
      defaultId: 0,
      cancelId: 0,
      message: '原版 Antigravity 正在运行',
      detail: 'Antigravity CPA 已开启与原版同步会话数据，同时运行可能导致对话列表缺失。建议先退出原版再打开。',
    });
    if (choice === 0) app.exit(0);
  });
}

module.exports = { HISTORY, applyHistoryMode, originalRunning, warnIfOriginalRunning };
