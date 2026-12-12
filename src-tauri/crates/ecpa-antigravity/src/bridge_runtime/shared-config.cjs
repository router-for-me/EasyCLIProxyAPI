'use strict';

const fs = require('node:fs');
const path = require('node:path');

const SHARED = [
  { rel: 'GEMINI.md', dir: false },
  { rel: 'skills', dir: true },
  { rel: path.join('config', 'skills'), dir: true },
];

function sameLink(target, source) {
  try {
    return path.resolve(path.dirname(target), fs.readlinkSync(target)) === path.resolve(source);
  } catch {
    return false;
  }
}

function freeName(base) {
  let name = base;
  for (let i = 2; fs.existsSync(name); i++) name = `${base}-${i}`;
  return name;
}

function seedOriginal(source, target, current, dir) {
  fs.mkdirSync(path.dirname(source), { recursive: true });
  if (current && !current.isSymbolicLink()) {
    fs.cpSync(target, source, { recursive: dir });
    return true;
  }
  return false;
}

function linkOne(isolatedDir, originalDir, { rel, dir }, platform) {
  const source = path.join(originalDir, rel);
  const target = path.join(isolatedDir, rel);
  const current = fs.lstatSync(target, { throwIfNoEntry: false });
  if (!fs.existsSync(source)) {
    if (!seedOriginal(source, target, current, dir)) return 'missing';
  }
  if (current?.isSymbolicLink() && sameLink(target, source)) return 'linked';

  fs.mkdirSync(path.dirname(target), { recursive: true });
  const pending = freeName(`${target}.ecpa-link`);
  const type = dir ? (platform === 'win32' ? 'junction' : 'dir') : 'file';
  fs.symlinkSync(source, pending, type);
  let kept = null;
  if (current?.isSymbolicLink()) {
    fs.unlinkSync(target);
  } else if (current) {
    kept = freeName(`${target}.ecpa-local`);
    fs.renameSync(target, kept);
  }
  fs.renameSync(pending, target);
  return kept ? `linked; previous local copy kept at ${kept}` : 'linked';
}

function linkSharedConfig(isolatedDir, originalDir, { platform = process.platform, log = console } = {}) {
  for (const entry of SHARED) {
    try {
      const result = linkOne(isolatedDir, originalDir, entry, platform);
      if (result.startsWith('linked;')) log.info(`[ecpa-antigravity] shared ${entry.rel}: ${result}`);
    } catch (error) {
      log.error(`[ecpa-antigravity] could not share ${entry.rel} with the original app: ${error.message}`);
    }
  }
}

module.exports = { linkSharedConfig, SHARED };
