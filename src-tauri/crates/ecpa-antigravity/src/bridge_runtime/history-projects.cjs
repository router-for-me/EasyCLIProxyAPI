'use strict';

// Merges copy-local project definitions (`config/projects/<id>.json`) into the shared
// `~/.gemini/config/projects` folder before replacing the copy directory with a link.
const fs = require('node:fs');
const path = require('node:path');

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    return null;
  }
}

function displayNameOf(record) {
  if (!record || typeof record !== 'object') return null;
  for (const key of ['name', 'displayName', 'title']) {
    if (typeof record[key] === 'string' && record[key].trim()) return { key, value: record[key].trim() };
  }
  return null;
}

function listProjectFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const entries = fs.readdirSync(dir, { withFileTypes: true });
  return entries
    .filter(entry => (entry.isFile() || entry.isSymbolicLink()) && entry.name.endsWith('.json'))
    .map(entry => entry.name)
    .sort();
}

function uniqueDisplayName(baseName, existingNames) {
  if (!existingNames.has(baseName)) return baseName;
  let n = 2;
  while (existingNames.has(`${baseName} (${n})`)) n += 1;
  return `${baseName} (${n})`;
}

function writeAtomic(file, content) {
  const dir = path.dirname(file);
  const tmp = path.join(dir, `.ecpa-projects-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}.tmp`);
  fs.writeFileSync(tmp, content, 'utf8');
  try {
    fs.renameSync(tmp, file);
  } catch (error) {
    fs.rmSync(tmp, { force: true });
    throw error;
  }
}

function mergeProjectsIntoOriginal(copyProjectsDir, originalProjectsDir) {
  const added = [];
  const stat = fs.lstatSync(copyProjectsDir, { throwIfNoEntry: false });
  if (!stat || stat.isSymbolicLink() || !stat.isDirectory()) return added;

  fs.mkdirSync(originalProjectsDir, { recursive: true });
  const existingFiles = new Set(listProjectFiles(originalProjectsDir));
  const existingNames = new Set();
  for (const name of existingFiles) {
    const parsed = readJson(path.join(originalProjectsDir, name));
    const display = displayNameOf(parsed);
    if (display) existingNames.add(display.value);
  }

  for (const name of listProjectFiles(copyProjectsDir)) {
    if (existingFiles.has(name)) continue;
    const srcPath = path.join(copyProjectsDir, name);
    const dstPath = path.join(originalProjectsDir, name);
    const raw = fs.readFileSync(srcPath, 'utf8');
    let out = raw;
    try {
      const parsed = JSON.parse(raw);
      const display = displayNameOf(parsed);
      if (display) {
        const nextName = uniqueDisplayName(display.value, existingNames);
        existingNames.add(nextName);
        if (nextName !== display.value) {
          parsed[display.key] = nextName;
          out = `${JSON.stringify(parsed, null, 2)}\n`;
        }
      }
    } catch {
      // Non-JSON or malformed file: copy verbatim.
    }
    writeAtomic(dstPath, out);
    existingFiles.add(name);
    added.push(dstPath);
  }
  return added;
}

function rollbackMergedProjects(addedPaths) {
  const failures = [];
  for (const filePath of [...addedPaths].reverse()) {
    try {
      fs.rmSync(filePath, { force: true });
    } catch (error) {
      failures.push(`${path.basename(filePath)}: ${error.message}`);
    }
  }
  return failures;
}

module.exports = {
  mergeProjectsIntoOriginal,
  rollbackMergedProjects,
  uniqueDisplayName,
};
