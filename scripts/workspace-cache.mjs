import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { setCargoPackageVersion } from './version.mjs';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/**
 * Top-level binary shell crates are intentionally excluded from the internal
 * library workspace cache: they embed fresh `dist/` assets and carry the
 * release version, so they should always relink against the cached library
 * crates rather than invalidating or bloating the shared library cache.
 */
const EXCLUDED_SHELL_CRATES = new Set(['cpa-gui', 'ecpa-web']);

/**
 * Non-`src-tauri/` tracked files embedded at compile time via `include_str!` /
 * `include_bytes!` by internal library crates.
 */
export const EXTRA_EMBEDDED_INPUTS = [
  'plugins/acp-responses/codex-acp-instructions.md',
  'src/services/deepSeekHarnessSchema.json',
  'src/services/claudeDesktopModelRules.json',
];

/**
 * Returns true for crate-internal paths that only participate in `cargo test`
 * and never affect `cargo build --release` library artifacts.
 */
export function isTestOnlyCrateRelativePath(crateRelativePath) {
  const normalized = crateRelativePath.replaceAll('\\', '/');
  return (
    normalized.startsWith('tests/') ||
    normalized.startsWith('src/tests/') ||
    normalized === 'src/tests.rs' ||
    normalized === 'src/test_state.rs' ||
    normalized.includes('/tests/') ||
    normalized.includes('/fixtures/') ||
    normalized.endsWith('/tests.rs') ||
    normalized.endsWith('_tests.rs')
  );
}

export function discoverInternalLibraryCrates(rootDir = defaultRoot) {
  const cratesDir = join(rootDir, 'src-tauri', 'crates');
  if (!existsSync(cratesDir)) return [];
  const names = [];
  for (const entry of readdirSync(cratesDir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    if (EXCLUDED_SHELL_CRATES.has(entry.name)) continue;
    if (existsSync(join(cratesDir, entry.name, 'Cargo.toml'))) {
      names.push(entry.name);
    }
  }
  return names.sort();
}

function normalizeRootManifestForHash(contents) {
  // Strip `[workspace.package]` and `[package]` version bumps so release/PR/preview
  // version stamps do not invalidate the internal library cache key.
  return contents.replace(
    /^([ \t]*version[ \t]*=[ \t]*)"[^"]+"([ \t]*(?:#.*)?)$/gm,
    '$1"0.0.0"$2',
  );
}

function normalizeCargoLockForHash(contents) {
  // Keep only external dependency blocks (with `source =` or `checksum =`) so
  // local shell version bumps (`cpa-gui`, `ecpa-web`) do not alter the hash.
  const blocks = contents.match(/\[\[package\]\]\r?\n[\s\S]*?(?=\r?\n\[\[package\]\]|$)/g) ?? [];
  return blocks
    .filter((block) => /^source = /m.test(block) || /^checksum = /m.test(block))
    .join('\n');
}

function collectFilesRecursively(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === '.ws-cache' || entry.name === 'node_modules') {
      continue;
    }
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      collectFilesRecursively(full, out);
    } else if (entry.isFile()) {
      out.push(full);
    }
  }
  return out;
}

/**
 * Computes a deterministic short SHA-256 fingerprint of all inputs that affect
 * internal workspace library crate compilation (excluding frontend `dist/`,
 * shell-only binaries, and release version numbers).
 */
export function computeWorkspaceCacheKey({
  rootDir = defaultRoot,
  rustTarget = process.env.RUST_TARGET || '',
  rustFlags = process.env.RUSTFLAGS || '',
  rustcVersion = '',
} = {}) {
  const versionOutput = rustcVersion || (() => {
    const res = spawnSync('rustc', ['--version', '--verbose'], {
      cwd: rootDir,
      encoding: 'utf8',
      windowsHide: true,
    });
    return res.status === 0 ? res.stdout.trim() : 'unknown';
  })();

  const hasher = createHash('sha256');
  hasher.update(`rustc:${versionOutput}\n`);
  hasher.update(`target:${rustTarget}\n`);
  hasher.update(`rustflags:${rustFlags}\n`);

  const rootManifest = join(rootDir, 'src-tauri', 'Cargo.toml');
  if (existsSync(rootManifest)) {
    hasher.update('manifest:src-tauri/Cargo.toml\n');
    hasher.update(normalizeRootManifestForHash(readFileSync(rootManifest, 'utf8')));
    hasher.update('\n');
  }

  const cargoLock = join(rootDir, 'src-tauri', 'Cargo.lock');
  if (existsSync(cargoLock)) {
    hasher.update('lock:src-tauri/Cargo.lock\n');
    hasher.update(normalizeCargoLockForHash(readFileSync(cargoLock, 'utf8')));
    hasher.update('\n');
  }

  const cargoConfig = join(rootDir, '.cargo', 'config.toml');
  if (existsSync(cargoConfig)) {
    hasher.update('config:.cargo/config.toml\n');
    hasher.update(readFileSync(cargoConfig));
    hasher.update('\n');
  }
  const tauriCargoConfig = join(rootDir, 'src-tauri', '.cargo', 'config.toml');
  if (existsSync(tauriCargoConfig)) {
    hasher.update('config:src-tauri/.cargo/config.toml\n');
    hasher.update(readFileSync(tauriCargoConfig));
    hasher.update('\n');
  }

  const inputFiles = [];
  for (const crateName of discoverInternalLibraryCrates(rootDir)) {
    const crateDir = join(rootDir, 'src-tauri', 'crates', crateName);
    const crateFiles = collectFilesRecursively(crateDir, []);
    for (const filePath of crateFiles) {
      const crateRel = relative(crateDir, filePath);
      if (isTestOnlyCrateRelativePath(crateRel)) continue;
      inputFiles.push(filePath);
    }
  }
  collectFilesRecursively(join(rootDir, 'src-tauri', 'resources'), inputFiles);
  for (const rel of EXTRA_EMBEDDED_INPUTS) {
    const full = join(rootDir, rel);
    if (existsSync(full)) inputFiles.push(full);
  }

  inputFiles.sort((a, b) => relative(rootDir, a).localeCompare(relative(rootDir, b)));
  for (const filePath of inputFiles) {
    const rel = relative(rootDir, filePath).replaceAll('\\', '/');
    hasher.update(`file:${rel}\n`);
    hasher.update(readFileSync(filePath));
    hasher.update('\n');
  }

  return hasher.digest('hex').slice(0, 16);
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function newestFileMtimeMs(dirPath) {
  let latest = 0;
  try {
    for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
      const full = join(dirPath, entry.name);
      const stat = lstatSync(full);
      if (stat.isFile() && stat.mtimeMs > latest) {
        latest = stat.mtimeMs;
      } else if (stat.isDirectory()) {
        const nested = newestFileMtimeMs(full);
        if (nested > latest) latest = nested;
      }
    }
  } catch {
    return latest;
  }
  return latest;
}

function fingerprintArtifactKind(fpEntryDir) {
  try {
    const files = readdirSync(fpEntryDir);
    if (files.some((file) => file.startsWith('run-build-script-'))) return 'run-build-script';
    if (files.some((file) => file.startsWith('build-script-'))) return 'build-script';
    if (files.some((file) => file.startsWith('bin-'))) return 'bin';
    if (files.some((file) => file.startsWith('lib-'))) return 'lib';
  } catch {
    return 'unknown';
  }
  return 'unknown';
}

function selectActiveCrateFingerprints(fpDir, crateNames) {
  // For each internal crate and artifact kind (e.g. `lib`, `build-script`,
  // `run-build-script`) in a profile dir, keep only the newest active Cargo
  // metadata hash so stale hashes restored from partial cache hits never
  // accumulate while build-script crates remain fully staged if ever added.
  const active = new Map();
  if (!existsSync(fpDir)) return active;
  const entries = readdirSync(fpDir);
  for (const name of crateNames) {
    const underscored = name.replaceAll('-', '_');
    const pattern = new RegExp(`^(?:${escapeRegExp(name)}|${escapeRegExp(underscored)})-([0-9a-f]+)$`);
    const bestByKind = new Map();
    for (const entry of entries) {
      const match = entry.match(pattern);
      if (!match) continue;
      const hash = match[1];
      const fullEntry = join(fpDir, entry);
      const kind = fingerprintArtifactKind(fullEntry);
      const mtimeMs = newestFileMtimeMs(fullEntry);
      const prev = bestByKind.get(kind);
      if (!prev || mtimeMs > prev.mtimeMs) {
        bestByKind.set(kind, { entry, hash, underscored, kind, mtimeMs });
      }
    }
    for (const [kind, record] of bestByKind.entries()) {
      active.set(`${name}:${kind}`, record);
    }
  }
  return active;
}

function profileDirsForBuild(targetDir, rustTarget, profile = 'release') {
  const dirs = [
    { label: `host-${profile}`, path: join(targetDir, profile) },
  ];
  if (rustTarget) {
    dirs.push({ label: `${rustTarget}-${profile}`, path: join(targetDir, rustTarget, profile) });
  }
  return dirs;
}

function copyPreservingMtime(src, dst) {
  const stat = lstatSync(src);
  if (stat.isDirectory()) {
    mkdirSync(dst, { recursive: true });
    for (const entry of readdirSync(src)) {
      copyPreservingMtime(join(src, entry), join(dst, entry));
    }
    // Intentionally skip utimesSync on directories: Cargo only inspects file
    // mtimes, and calling utimesSync on directories can fail with EPERM on Windows.
  } else if (stat.isFile()) {
    mkdirSync(dirname(dst), { recursive: true });
    cpSync(src, dst, { force: true, preserveTimestamps: true });
    utimesSync(dst, stat.atime, stat.mtime);
  }
}

/**
 * Copies only the active internal workspace library crate artifacts
 * (`.fingerprint/*` and `deps/*`) from `src-tauri/target` into `stagingDir`
 * so they can be cached independently of third-party crates without accumulating
 * stale hashes across partial cache restores.
 */
export function stageWorkspaceArtifacts({
  rootDir = defaultRoot,
  targetDir = join(rootDir, 'src-tauri', 'target'),
  stagingDir = join(rootDir, 'src-tauri', '.ws-cache'),
  rustTarget = process.env.RUST_TARGET || '',
  profile = 'release',
} = {}) {
  const crateNames = discoverInternalLibraryCrates(rootDir);

  rmSync(stagingDir, { recursive: true, force: true });
  mkdirSync(stagingDir, { recursive: true });

  let stagedFingerprints = 0;
  let stagedDeps = 0;

  for (const { label, path: profileDir } of profileDirsForBuild(targetDir, rustTarget, profile)) {
    const fpDir = join(profileDir, '.fingerprint');
    const activeByCrate = selectActiveCrateFingerprints(fpDir, crateNames);

    const depMatchers = [];
    const buildDirNames = new Set();
    for (const { entry, hash, underscored, kind } of activeByCrate.values()) {
      copyPreservingMtime(
        join(fpDir, entry),
        join(stagingDir, label, '.fingerprint', entry),
      );
      stagedFingerprints += 1;
      depMatchers.push(
        new RegExp(`^(?:lib)?${escapeRegExp(underscored)}-${escapeRegExp(hash)}(?:\\.|$)`),
      );
      if (kind === 'build-script' || kind === 'run-build-script') {
        buildDirNames.add(entry);
      }
    }

    const buildDir = join(profileDir, 'build');
    if (existsSync(buildDir) && buildDirNames.size > 0) {
      for (const entry of buildDirNames) {
        const srcBuildEntry = join(buildDir, entry);
        if (existsSync(srcBuildEntry)) {
          copyPreservingMtime(
            srcBuildEntry,
            join(stagingDir, label, 'build', entry),
          );
        }
      }
    }

    const depsDir = join(profileDir, 'deps');
    if (existsSync(depsDir) && depMatchers.length > 0) {
      for (const entry of readdirSync(depsDir)) {
        if (!depMatchers.some((re) => re.test(entry))) continue;
        copyPreservingMtime(
          join(depsDir, entry),
          join(stagingDir, label, 'deps', entry),
        );
        stagedDeps += 1;
      }
    }
  }

  console.log(
    `Staged ${stagedFingerprints} fingerprint dirs and ${stagedDeps} dep artifacts for ${crateNames.length} internal crates.`,
  );
  return { stagedFingerprints, stagedDeps, crateCount: crateNames.length };
}

/**
 * Restores staged internal workspace library crate artifacts back into
 * `src-tauri/target`, preserving exact timestamps so Cargo treats unchanged
 * workspace crates as Fresh.
 */
export function restoreWorkspaceArtifacts({
  rootDir = defaultRoot,
  targetDir = join(rootDir, 'src-tauri', 'target'),
  stagingDir = join(rootDir, 'src-tauri', '.ws-cache'),
  rustTarget = process.env.RUST_TARGET || '',
  profile = 'release',
} = {}) {
  if (!existsSync(stagingDir)) {
    console.log('No staged workspace crate cache directory found; skipping restore.');
    return { restoredFingerprints: 0, restoredDeps: 0 };
  }

  let restoredFingerprints = 0;
  let restoredDeps = 0;

  for (const { label, path: profileDir } of profileDirsForBuild(targetDir, rustTarget, profile)) {
    const stagedFpDir = join(stagingDir, label, '.fingerprint');
    if (existsSync(stagedFpDir)) {
      for (const entry of readdirSync(stagedFpDir)) {
        copyPreservingMtime(
          join(stagedFpDir, entry),
          join(profileDir, '.fingerprint', entry),
        );
        restoredFingerprints += 1;
      }
    }

    const stagedDepsDir = join(stagingDir, label, 'deps');
    if (existsSync(stagedDepsDir)) {
      for (const entry of readdirSync(stagedDepsDir)) {
        copyPreservingMtime(
          join(stagedDepsDir, entry),
          join(profileDir, 'deps', entry),
        );
        restoredDeps += 1;
      }
    }

    const stagedBuildDir = join(stagingDir, label, 'build');
    if (existsSync(stagedBuildDir)) {
      for (const entry of readdirSync(stagedBuildDir)) {
        copyPreservingMtime(
          join(stagedBuildDir, entry),
          join(profileDir, 'build', entry),
        );
      }
    }
  }

  console.log(
    `Restored ${restoredFingerprints} workspace fingerprint dirs and ${restoredDeps} dep artifacts into ${targetDir}.`,
  );
  return { restoredFingerprints, restoredDeps };
}

function defaultManifestStatePath() {
  return join(process.env.RUNNER_TEMP || tmpdir(), 'ecpa-rust-cache-manifest.json');
}

/**
 * Temporarily normalizes `[workspace.package]` / `[package]` version in
 * `src-tauri/Cargo.toml` to `"0.0.0"` before `Swatinem/rust-cache@v2` computes
 * its lockfile/manifest hash so release version bumps keep an exact cache hit
 * and skip re-uploading unchanged third-party dependencies.
 */
export function maskWorkspaceVersionForRustCache({
  rootDir = defaultRoot,
  statePath = defaultManifestStatePath(),
} = {}) {
  const manifestPath = join(rootDir, 'src-tauri', 'Cargo.toml');
  const stat = lstatSync(manifestPath);
  const contents = readFileSync(manifestPath, 'utf8');
  const masked = setCargoPackageVersion(contents, '0.0.0', manifestPath);
  if (masked === contents) {
    return { masked: false, manifestPath, statePath };
  }
  mkdirSync(dirname(statePath), { recursive: true });
  writeFileSync(
    statePath,
    JSON.stringify({
      manifestPath,
      contents,
      atimeMs: stat.atimeMs,
      mtimeMs: stat.mtimeMs,
    }),
    'utf8',
  );
  writeFileSync(manifestPath, masked, 'utf8');
  return { masked: true, manifestPath, statePath };
}

/**
 * Restores the exact original `src-tauri/Cargo.toml` contents and timestamps
 * saved by `maskWorkspaceVersionForRustCache`.
 */
export function unmaskWorkspaceVersionAfterRustCache({
  statePath = defaultManifestStatePath(),
} = {}) {
  if (!existsSync(statePath)) {
    return { restored: false, manifestPath: null };
  }
  const saved = JSON.parse(readFileSync(statePath, 'utf8'));
  writeFileSync(saved.manifestPath, saved.contents, 'utf8');
  utimesSync(saved.manifestPath, new Date(saved.atimeMs), new Date(saved.mtimeMs));
  rmSync(statePath, { force: true });
  return { restored: true, manifestPath: saved.manifestPath };
}

const entryPoint = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (import.meta.url === entryPoint) {
  const command = process.argv[2];
  if (command === 'key') {
    console.log(computeWorkspaceCacheKey());
  } else if (command === 'stage') {
    stageWorkspaceArtifacts();
  } else if (command === 'restore') {
    restoreWorkspaceArtifacts();
  } else if (command === 'mask-version') {
    maskWorkspaceVersionForRustCache();
  } else if (command === 'unmask-version') {
    unmaskWorkspaceVersionAfterRustCache();
  } else {
    throw new Error('Usage: node scripts/workspace-cache.mjs <key|stage|restore|mask-version|unmask-version>');
  }
}
