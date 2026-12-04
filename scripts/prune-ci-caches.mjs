import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';

/**
 * Classifies a GitHub Actions cache key into a logical retention bucket so that
 * superseded caches for the same platform (including older lockfile hashes,
 * older workspace source hashes, or previous macOS runner images) can be pruned
 * to stay comfortably below GitHub's 10 GB repository cache quota.
 */
export function classifyCacheBucket(key) {
  // Swatinem/rust-cache: v0-rust-<runner>-<arch>-<OS>-<CPU>-<env>-<lock>
  // e.g. v0-rust-macos-26-amd64-Darwin-arm64-... or v0-rust-ubuntu-22.04-amd64-Linux-x64-...
  const rustMatch = key.match(/^v\d+-rust-(.+)-(amd64|aarch64)-(Linux|Darwin|Windows_NT)-/);
  if (rustMatch) {
    const [, , arch, osName] = rustMatch;
    return `rust-deps:${osName.toLowerCase()}-${arch}`;
  }

  // Tier-2 workspace crate cache: ws-crates-v1-<runner>-<arch>[-<variant>]-<hash>
  const wsMatch = key.match(/^ws-crates-v\d+-(.+)-(amd64|aarch64)(?:-(full|gui))?-[0-9a-f]+$/);
  if (wsMatch) {
    const [, runner, arch, variant] = wsMatch;
    const osBucket = runner.startsWith('ubuntu')
      ? 'linux'
      : runner.startsWith('macos')
        ? 'darwin'
        : runner.startsWith('windows')
          ? 'windows'
          : runner;
    return `ws-crates:${osBucket}-${arch}${variant ? `-${variant}` : ''}`;
  }

  // Core archive cache: core-v2-<os>-<arch>-<hash>
  const coreMatch = key.match(/^core-v\d+-(linux|darwin|windows)-(amd64|aarch64)-/);
  if (coreMatch) {
    return `core:${coreMatch[1]}-${coreMatch[2]}`;
  }

  // Frontend built dist cache: frontend-dist-v1-<bunVer>-<hash>
  if (/^frontend-dist-v\d+-/.test(key)) {
    return 'frontend:dist';
  }

  // Frontend Bun package cache: bun-frontend-<ver>-<hash>
  if (/^bun-frontend-[\d.]+-/.test(key)) {
    return 'bun:frontend';
  }

  // Bun package cache: bun-<runner>-<arch>-<ver>-<hash>
  const bunMatch = key.match(/^bun-(.+)-(amd64|aarch64)-[\d.]+-/);
  if (bunMatch) {
    const [, runner, arch] = bunMatch;
    const osBucket = runner.startsWith('ubuntu')
      ? 'linux'
      : runner.startsWith('macos')
        ? 'darwin'
        : runner.startsWith('windows')
          ? 'windows'
          : runner;
    return `bun:${osBucket}-${arch}`;
  }

  return null;
}

/**
 * Given a list of GitHub Actions cache objects `{ id, key, ref, created_at, size_in_bytes }`,
 * returns the superseded entries that should be deleted while keeping the newest
 * `keepPerBucket` caches per `(ref, bucket)`.
 */
export function selectCachesToPrune(caches, { keepPerBucket = 1 } = {}) {
  const groups = new Map();
  for (const cache of caches) {
    const bucket = classifyCacheBucket(cache.key);
    if (!bucket) continue;
    const groupKey = `${cache.ref ?? ''}::${bucket}`;
    const list = groups.get(groupKey) ?? [];
    list.push(cache);
    groups.set(groupKey, list);
  }

  const toDelete = [];
  for (const list of groups.values()) {
    list.sort((a, b) => {
      const ta = Date.parse(a.created_at ?? a.last_accessed_at ?? 0);
      const tb = Date.parse(b.created_at ?? b.last_accessed_at ?? 0);
      return tb - ta;
    });
    for (const stale of list.slice(keepPerBucket)) {
      toDelete.push(stale);
    }
  }
  return toDelete;
}

function runGh(args, env = process.env) {
  return spawnSync('gh', args, {
    encoding: 'utf8',
    env,
    maxBuffer: 32 * 1024 * 1024,
    windowsHide: true,
  });
}

export function pruneRepositoryCaches({
  repo = process.env.GH_REPO || process.env.GITHUB_REPOSITORY || '',
  keepPerBucket = 1,
  dryRun = false,
} = {}) {
  if (!repo) {
    throw new Error('Missing GH_REPO or GITHUB_REPOSITORY');
  }

  const list = runGh([
    'api',
    '--paginate',
    `repos/${repo}/actions/caches?per_page=100`,
    '--jq',
    '.actions_caches[] | @json',
  ]);
  if (list.error) throw list.error;
  if (list.status !== 0) {
    throw new Error(`Failed to list repository caches: ${list.stderr.trim()}`);
  }

  const caches = list.stdout
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => JSON.parse(line));

  const stale = selectCachesToPrune(caches, { keepPerBucket });
  let reclaimedBytes = 0;
  let deleted = 0;

  for (const cache of stale) {
    if (dryRun) {
      console.log(`[dry-run] Would delete cache ${cache.id}: ${cache.key} (${(cache.size_in_bytes / 1024 / 1024).toFixed(1)} MB)`);
      reclaimedBytes += cache.size_in_bytes ?? 0;
      deleted += 1;
      continue;
    }
    const res = runGh(['api', '--method', 'DELETE', `repos/${repo}/actions/caches/${cache.id}`]);
    if (res.status === 0) {
      reclaimedBytes += cache.size_in_bytes ?? 0;
      deleted += 1;
      console.log(`Deleted superseded cache ${cache.id}: ${cache.key}`);
    } else {
      console.warn(`Could not delete cache ${cache.id} (${cache.key}): ${res.stderr.trim()}`);
    }
  }

  console.log(
    `Pruned ${deleted}/${stale.length} superseded caches (reclaimed ${(reclaimedBytes / 1024 / 1024).toFixed(1)} MB across ${caches.length} total caches).`,
  );
  return { total: caches.length, staleCount: stale.length, deleted, reclaimedBytes };
}

const entryPoint = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (import.meta.url === entryPoint) {
  const dryRun = process.argv.includes('--dry-run');
  pruneRepositoryCaches({ dryRun });
}
