import { spawnSync } from 'node:child_process';
import { existsSync, lstatSync, utimesSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/**
 * Restores each tracked file's filesystem mtime to the UTC author/committer
 * timestamp of the most recent Git commit that modified it.
 *
 * GitHub Actions `actions/checkout` assigns the current wall-clock time to
 * every checked-out file, which defeats Cargo's mtime-based freshness checks
 * even when `.fingerprint` files are restored from cache. Restoring Git commit
 * mtimes gives unchanged workspace crates identical whole-second timestamps
 * across runs and runners so Cargo treats them as Fresh.
 */
export function restoreGitMtimes({
  rootDir = defaultRoot,
  paths = [],
  quiet = false,
} = {}) {
  const trackedResult = spawnSync(
    'git',
    ['ls-files', '-z', ...(paths.length > 0 ? ['--', ...paths] : [])],
    { cwd: rootDir, encoding: 'buffer', maxBuffer: 64 * 1024 * 1024, windowsHide: true },
  );
  if (trackedResult.error) throw trackedResult.error;
  if (trackedResult.status !== 0) {
    throw new Error(
      `git ls-files failed (${trackedResult.status}): ${trackedResult.stderr.toString('utf8').trim()}`,
    );
  }

  const remaining = new Set(
    trackedResult.stdout
      .toString('utf8')
      .split('\0')
      .filter(Boolean),
  );
  if (remaining.size === 0) {
    return { totalTracked: 0, restored: 0, skipped: 0 };
  }

  const logArgs = [
    'log',
    '--format=COMMIT:%ct',
    '--name-only',
    '-z',
    '--no-renames',
    ...(paths.length > 0 ? ['--', ...paths] : []),
  ];
  const logResult = spawnSync('git', logArgs, {
    cwd: rootDir,
    encoding: 'buffer',
    maxBuffer: 256 * 1024 * 1024,
    windowsHide: true,
  });
  if (logResult.error) throw logResult.error;
  if (logResult.status !== 0) {
    throw new Error(
      `git log failed (${logResult.status}): ${logResult.stderr.toString('utf8').trim()}`,
    );
  }

  const raw = logResult.stdout.toString('utf8');
  const tokens = raw.split('\0');
  let currentTimestamp = null;
  let restored = 0;
  let skipped = 0;
  const totalTracked = remaining.size;

  for (const token of tokens) {
    if (!token) continue;
    // Commit headers begin with "COMMIT:<unix_seconds>" (possibly preceded by newlines from git).
    const trimmed = token.replace(/^\r?\n+/, '');
    if (trimmed.startsWith('COMMIT:')) {
      // git log -z separates the commit header and its first file path with a newline,
      // not NUL, so split on the first newline when present.
      const newlineIdx = trimmed.indexOf('\n');
      if (newlineIdx === -1) {
        const parsed = Number.parseInt(trimmed.slice('COMMIT:'.length).trim(), 10);
        currentTimestamp = Number.isFinite(parsed) ? parsed : null;
        continue;
      }
      const header = trimmed.slice(0, newlineIdx);
      const parsed = Number.parseInt(header.slice('COMMIT:'.length).trim(), 10);
      currentTimestamp = Number.isFinite(parsed) ? parsed : null;
      const firstPath = trimmed.slice(newlineIdx + 1).replace(/^\r?\n+/, '');
      if (firstPath && currentTimestamp !== null && remaining.has(firstPath)) {
        remaining.delete(firstPath);
        if (applyMtime(join(rootDir, firstPath), currentTimestamp)) {
          restored += 1;
        } else {
          skipped += 1;
        }
        if (remaining.size === 0) break;
      }
      continue;
    }

    if (currentTimestamp === null) continue;
    const relPath = trimmed;
    if (!remaining.has(relPath)) continue;
    remaining.delete(relPath);
    if (applyMtime(join(rootDir, relPath), currentTimestamp)) {
      restored += 1;
    } else {
      skipped += 1;
    }
    if (remaining.size === 0) break;
  }

  skipped += remaining.size;
  if (!quiet) {
    console.log(
      `Restored git commit mtimes for ${restored}/${totalTracked} tracked files (skipped ${skipped}).`,
    );
  }
  return { totalTracked, restored, skipped };
}

function applyMtime(filePath, unixSeconds) {
  if (!existsSync(filePath)) return false;
  try {
    const stats = lstatSync(filePath);
    if (stats.isSymbolicLink() || !stats.isFile()) return false;
    utimesSync(filePath, unixSeconds, unixSeconds);
    return true;
  } catch {
    return false;
  }
}

const entryPoint = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (import.meta.url === entryPoint) {
  const paths = process.argv.slice(2).filter(Boolean);
  restoreGitMtimes({ paths });
}
