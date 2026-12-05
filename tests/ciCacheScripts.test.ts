import { describe, expect, it } from 'bun:test';
import { spawnSync } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { restoreGitMtimes } from '../scripts/restore-git-mtime.mjs';
import {
  computeWorkspaceCacheKey,
  discoverInternalLibraryCrates,
  EXTRA_EMBEDDED_INPUTS,
  isTestOnlyCrateRelativePath,
  restoreWorkspaceArtifacts,
  stageWorkspaceArtifacts,
} from '../scripts/workspace-cache.mjs';
import { classifyCacheBucket, selectCachesToPrune } from '../scripts/prune-ci-caches.mjs';

const REPO_ROOT = resolve(import.meta.dir, '..');

describe('restore-git-mtime script', () => {
  it('restores deterministic UTC commit timestamps for tracked files', () => {
    const dir = mkdtempSync(join(tmpdir(), 'git-mtime-'));
    try {
      const git = (args: string[], env: Record<string, string> = {}) => {
        const res = spawnSync('git', args, {
          cwd: dir,
          env: {
            ...process.env,
            GIT_AUTHOR_NAME: 'test',
            GIT_AUTHOR_EMAIL: 'test@example.com',
            GIT_COMMITTER_NAME: 'test',
            GIT_COMMITTER_EMAIL: 'test@example.com',
            ...env,
          },
          encoding: 'utf8',
        });
        if (res.status !== 0) throw new Error(`git ${args.join(' ')} failed: ${res.stderr}`);
      };

      git(['init', '-b', 'main']);
      writeFileSync(join(dir, 'a.rs'), 'fn a() {}\n');
      git(['add', 'a.rs']);
      git(['commit', '-m', 'first'], {
        GIT_AUTHOR_DATE: '1700000000 +0000',
        GIT_COMMITTER_DATE: '1700000000 +0000',
      });

      writeFileSync(join(dir, 'b.rs'), 'fn b() {}\n');
      git(['add', 'b.rs']);
      git(['commit', '-m', 'second'], {
        GIT_AUTHOR_DATE: '1700003600 +0000',
        GIT_COMMITTER_DATE: '1700003600 +0000',
      });

      // Simulate actions/checkout assigning current wall-clock time to all files.
      const now = Math.floor(Date.now() / 1000);
      utimesSync(join(dir, 'a.rs'), now, now);
      utimesSync(join(dir, 'b.rs'), now, now);

      const summary = restoreGitMtimes({ rootDir: dir, quiet: true });
      expect(summary).toEqual({ totalTracked: 2, restored: 2, skipped: 0 });
      expect(Math.trunc(statSync(join(dir, 'a.rs')).mtimeMs / 1000)).toBe(1700000000);
      expect(Math.trunc(statSync(join(dir, 'b.rs')).mtimeMs / 1000)).toBe(1700003600);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe('workspace-cache script', () => {
  it('excludes shell binaries and ignores version bumps in workspace cache key', () => {
    const dir = mkdtempSync(join(tmpdir(), 'ws-cache-key-'));
    try {
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src'), { recursive: true });
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-web', 'src'), { recursive: true });
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'Cargo.toml'), '[package]\nname = "ecpa-core"\nversion = "0.1.0"\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'lib.rs'), 'pub fn x() {}\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-web', 'Cargo.toml'), '[package]\nname = "ecpa-web"\nversion.workspace = true\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-web', 'src', 'main.rs'), 'fn main() {}\n');
      writeFileSync(join(dir, 'src-tauri', 'Cargo.toml'), '[workspace.package]\nversion = "0.3.130"\n[package]\nname = "cpa-gui"\nversion.workspace = true\n');
      writeFileSync(join(dir, 'src-tauri', 'Cargo.lock'), '[[package]]\nname = "cpa-gui"\nversion = "0.3.130"\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry"\n');

      expect(discoverInternalLibraryCrates(dir)).toEqual(['ecpa-core']);
      const key1 = computeWorkspaceCacheKey({ rootDir: dir, rustcVersion: 'rustc 1.97.0', rustTarget: '', rustFlags: '' });

      // Bumping release version and editing ecpa-web must NOT change the internal library cache key.
      writeFileSync(join(dir, 'src-tauri', 'Cargo.toml'), '[workspace.package]\nversion = "0.3.131"\n[package]\nname = "cpa-gui"\nversion.workspace = true\n');
      writeFileSync(join(dir, 'src-tauri', 'Cargo.lock'), '[[package]]\nname = "cpa-gui"\nversion = "0.3.131"\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry"\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-web', 'src', 'main.rs'), 'fn main() { println!("hi"); }\n');
      const key2 = computeWorkspaceCacheKey({ rootDir: dir, rustcVersion: 'rustc 1.97.0', rustTarget: '', rustFlags: '' });
      expect(key2).toBe(key1);

      // Editing an internal library crate MUST change the key.
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'lib.rs'), 'pub fn x() -> u32 { 42 }\n');
      const key3 = computeWorkspaceCacheKey({ rootDir: dir, rustcVersion: 'rustc 1.97.0', rustTarget: '', rustFlags: '' });
      expect(key3).not.toBe(key1);

      // Editing test-only files inside an internal library crate must NOT invalidate the release cache key.
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'tests'), { recursive: true });
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'sub'), { recursive: true });
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'tests', 'unit.rs'), '#[test] fn t() {}\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'sub', 'tests.rs'), '#[test] fn t2() {}\n');
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'src', 'real_kernel_tests.rs'), '#[test] fn t3() {}\n');
      const key4 = computeWorkspaceCacheKey({ rootDir: dir, rustcVersion: 'rustc 1.97.0', rustTarget: '', rustFlags: '' });
      expect(key4).toBe(key3);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('stages and restores both lib and build-script artifacts per crate while pruning stale hashes', () => {
    const dir = mkdtempSync(join(tmpdir(), 'ws-cache-build-script-'));
    try {
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-core'), { recursive: true });
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'Cargo.toml'), '[package]\nname = "ecpa-core"\n');

      const targetDir = join(dir, 'src-tauri', 'target');
      const fpLib = join(targetDir, 'release', '.fingerprint', 'ecpa-core-111111');
      const fpBuildOld = join(targetDir, 'release', '.fingerprint', 'ecpa-core-222222');
      const fpBuildNew = join(targetDir, 'release', '.fingerprint', 'ecpa-core-333333');
      const buildOutNew = join(targetDir, 'release', 'build', 'ecpa-core-333333');
      const depsDir = join(targetDir, 'release', 'deps');
      for (const p of [fpLib, fpBuildOld, fpBuildNew, buildOutNew, depsDir]) {
        mkdirSync(p, { recursive: true });
      }
      writeFileSync(join(fpLib, 'lib-ecpa_core'), 'lib-fp');
      writeFileSync(join(depsDir, 'libecpa_core-111111.rlib'), 'lib-rlib');
      writeFileSync(join(fpBuildOld, 'run-build-script-build-script-build'), 'old-build-fp');
      writeFileSync(join(fpBuildNew, 'run-build-script-build-script-build'), 'new-build-fp');
      writeFileSync(join(buildOutNew, 'output'), 'cargo:rerun-if-changed=build.rs\n');
      utimesSync(join(fpBuildOld, 'run-build-script-build-script-build'), 1700000100, 1700000100);
      utimesSync(join(fpBuildNew, 'run-build-script-build-script-build'), 1700000200, 1700000200);

      const stagingDir = join(dir, 'src-tauri', '.ws-cache');
      const staged = stageWorkspaceArtifacts({ rootDir: dir, targetDir, stagingDir, rustTarget: '' });
      expect(staged).toEqual({ stagedFingerprints: 2, stagedDeps: 1, crateCount: 1 });

      const freshTarget = join(dir, 'fresh-target');
      restoreWorkspaceArtifacts({ rootDir: dir, targetDir: freshTarget, stagingDir, rustTarget: '' });
      expect(existsSync(join(freshTarget, 'release', '.fingerprint', 'ecpa-core-111111', 'lib-ecpa_core'))).toBe(true);
      expect(existsSync(join(freshTarget, 'release', '.fingerprint', 'ecpa-core-333333', 'run-build-script-build-script-build'))).toBe(true);
      expect(existsSync(join(freshTarget, 'release', '.fingerprint', 'ecpa-core-222222'))).toBe(false);
      expect(existsSync(join(freshTarget, 'release', 'build', 'ecpa-core-333333', 'output'))).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('tracks every non-test external include_str!/include_bytes! in EXTRA_EMBEDDED_INPUTS', () => {
    for (const rel of EXTRA_EMBEDDED_INPUTS) {
      expect(existsSync(join(REPO_ROOT, rel))).toBe(true);
    }

    const collectRs = (dir: string, out: string[] = []): string[] => {
      if (!existsSync(dir)) return out;
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) collectRs(full, out);
        else if (entry.isFile() && entry.name.endsWith('.rs')) out.push(full);
      }
      return out;
    };

    const stripCfgTestTail = (source: string) => {
      const idx = source.search(/^#\[cfg\(test\)\]\r?\nmod\s+\w+\s*\{/m);
      return idx >= 0 ? source.slice(0, idx) : source;
    };

    const trackedExtras = new Set(EXTRA_EMBEDDED_INPUTS);
    const missing: string[] = [];

    for (const crateName of discoverInternalLibraryCrates(REPO_ROOT)) {
      const crateDir = join(REPO_ROOT, 'src-tauri', 'crates', crateName);
      for (const filePath of collectRs(join(crateDir, 'src'))) {
        const crateRel = relative(crateDir, filePath);
        if (isTestOnlyCrateRelativePath(crateRel)) continue;
        const prodSource = stripCfgTestTail(readFileSync(filePath, 'utf8'));
        for (const match of prodSource.matchAll(/include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)/g)) {
          const resolved = resolve(dirname(filePath), match[1]!);
          const repoRel = relative(REPO_ROOT, resolved).replaceAll('\\', '/');
          const coveredByCrate = repoRel.startsWith(`src-tauri/crates/${crateName}/`);
          const coveredByResources = repoRel.startsWith('src-tauri/resources/');
          if (!coveredByCrate && !coveredByResources && !trackedExtras.has(repoRel)) {
            missing.push(`${relative(REPO_ROOT, filePath)} -> ${repoRel}`);
          }
        }
      }
    }

    expect(missing).toEqual([]);
  });

  it('keeps zero cargo feature unification diffs between preview (cpa-gui) and full (cpa-gui + ecpa-web) builds', () => {
    const parseTree = (extraArgs: string[]) => {
      const res = spawnSync(
        'cargo',
        [
          'tree',
          '--manifest-path',
          join(REPO_ROOT, 'src-tauri', 'Cargo.toml'),
          '--edges',
          'normal',
          '--prefix',
          'none',
          '-f',
          '{p} | {f}',
          ...extraArgs,
        ],
        { cwd: REPO_ROOT, encoding: 'utf8' },
      );
      if (res.status !== 0) {
        throw new Error(`cargo tree failed: ${res.stderr}`);
      }
      const map = new Map<string, Set<string>>();
      for (const line of res.stdout.split(/\r?\n/)) {
        const sep = line.indexOf(' | ');
        if (sep < 0) continue;
        const pkg = line.slice(0, sep).trim();
        const feat = line.slice(sep + 3).replace(/\(\*\)/g, '').trim();
        let set = map.get(pkg);
        if (!set) {
          set = new Set();
          map.set(pkg, set);
        }
        set.add(feat);
      }
      return map;
    };

    const preview = parseTree(['-p', 'cpa-gui', '-F', 'cpa-gui/custom-protocol']);
    const full = parseTree(['-p', 'cpa-gui', '-F', 'cpa-gui/custom-protocol', '-p', 'ecpa-web']);
    const diffs: string[] = [];
    for (const [pkg, previewFeats] of preview.entries()) {
      const fullFeats = full.get(pkg);
      if (!fullFeats) continue;
      const a = [...previewFeats].sort().join(';');
      const b = [...fullFeats].sort().join(';');
      if (a !== b) {
        diffs.push(`${pkg}: preview=[${a}] vs full=[${b}]`);
      }
    }
    expect(diffs).toEqual([]);
  });

  it('stages and restores only internal library crate artifacts while preserving mtimes', () => {
    const dir = mkdtempSync(join(tmpdir(), 'ws-cache-stage-'));
    try {
      mkdirSync(join(dir, 'src-tauri', 'crates', 'ecpa-core'), { recursive: true });
      writeFileSync(join(dir, 'src-tauri', 'crates', 'ecpa-core', 'Cargo.toml'), '[package]\nname = "ecpa-core"\n');

      const targetDir = join(dir, 'src-tauri', 'target');
      const fpCoreOld = join(targetDir, 'release', '.fingerprint', 'ecpa-core-000000');
      const fpCore = join(targetDir, 'release', '.fingerprint', 'ecpa-core-abc123');
      const fpSerde = join(targetDir, 'release', '.fingerprint', 'serde-def456');
      const depsDir = join(targetDir, 'release', 'deps');
      mkdirSync(fpCoreOld, { recursive: true });
      mkdirSync(fpCore, { recursive: true });
      mkdirSync(fpSerde, { recursive: true });
      mkdirSync(depsDir, { recursive: true });

      const fpOldFile = join(fpCoreOld, 'lib-ecpa_core');
      const rlibOldFile = join(depsDir, 'libecpa_core-000000.rlib');
      const fpFile = join(fpCore, 'lib-ecpa_core');
      const rlibFile = join(depsDir, 'libecpa_core-abc123.rlib');
      writeFileSync(fpOldFile, 'stale-fp');
      writeFileSync(rlibOldFile, 'stale-rlib');
      writeFileSync(fpFile, 'fp-data');
      writeFileSync(join(fpSerde, 'lib-serde'), 'serde-fp');
      writeFileSync(rlibFile, 'rlib-data');
      writeFileSync(join(depsDir, 'libserde-def456.rlib'), 'serde-rlib');
      utimesSync(fpOldFile, 1699999000, 1699999000);
      utimesSync(rlibOldFile, 1699999000, 1699999000);
      utimesSync(fpFile, 1700001234, 1700001234);
      utimesSync(rlibFile, 1700001234, 1700001234);

      const stagingDir = join(dir, 'src-tauri', '.ws-cache');
      const staged = stageWorkspaceArtifacts({ rootDir: dir, targetDir, stagingDir, rustTarget: '' });
      expect(staged).toEqual({ stagedFingerprints: 1, stagedDeps: 1, crateCount: 1 });

      // Simulate a fresh target dir restored from Tier-1 rust-cache (third-party only).
      const freshTarget = join(dir, 'fresh-target');
      const restored = restoreWorkspaceArtifacts({ rootDir: dir, targetDir: freshTarget, stagingDir, rustTarget: '' });
      expect(restored).toEqual({ restoredFingerprints: 1, restoredDeps: 1 });
      expect(readFileSync(join(freshTarget, 'release', '.fingerprint', 'ecpa-core-abc123', 'lib-ecpa_core'), 'utf8')).toBe('fp-data');
      expect(Math.trunc(statSync(join(freshTarget, 'release', 'deps', 'libecpa_core-abc123.rlib')).mtimeMs / 1000)).toBe(1700001234);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe('prune-ci-caches script', () => {
  it('groups caches across runner image upgrades and keeps only the newest per bucket and ref', () => {
    expect(classifyCacheBucket('v0-rust-macos-15-amd64-Darwin-arm64-aaaa-bbbb')).toBe('rust-deps:darwin-amd64');
    expect(classifyCacheBucket('v0-rust-macos-26-amd64-Darwin-arm64-cccc-dddd')).toBe('rust-deps:darwin-amd64');
    expect(classifyCacheBucket('ws-crates-v1-ubuntu-22.04-amd64-0123456789abcdef')).toBe('ws-crates:linux-amd64');
    expect(classifyCacheBucket('ws-crates-v1-ubuntu-22.04-amd64-full-0123456789abcdef')).toBe('ws-crates:linux-amd64-full');
    expect(classifyCacheBucket('frontend-dist-v1-1.3.14-abcdef012345')).toBe('frontend:dist');
    expect(classifyCacheBucket('bun-frontend-1.3.14-abcdef012345')).toBe('bun:frontend');

    const stale = selectCachesToPrune([
      { id: 1, ref: 'refs/heads/main', key: 'v0-rust-macos-15-amd64-Darwin-arm64-aaaa-1111', created_at: '2026-12-01T00:00:00Z', size_in_bytes: 800 },
      { id: 2, ref: 'refs/heads/main', key: 'v0-rust-macos-26-amd64-Darwin-arm64-bbbb-2222', created_at: '2026-12-03T00:00:00Z', size_in_bytes: 700 },
      { id: 3, ref: 'refs/heads/preview', key: 'v0-rust-windows-2025-amd64-Windows_NT-x64-cccc-3333', created_at: '2026-12-02T00:00:00Z', size_in_bytes: 600 },
      { id: 4, ref: 'refs/heads/main', key: 'ws-crates-v1-ubuntu-22.04-amd64-full-0000000000000001', created_at: '2026-12-01T00:00:00Z', size_in_bytes: 50 },
      { id: 5, ref: 'refs/heads/main', key: 'ws-crates-v1-ubuntu-22.04-amd64-full-0000000000000002', created_at: '2026-12-03T00:00:00Z', size_in_bytes: 55 },
    ]);
    expect(stale.map((c) => c.id)).toEqual([1, 4]);
  });
});
