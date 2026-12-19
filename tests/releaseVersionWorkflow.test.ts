import { describe, expect, it } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readAppVersion } from '../scripts/version.mjs';
import { fullReleaseMatrix, resolveBuildMatrix } from '../scripts/release-matrix.mjs';
import {
  maskWorkspaceVersionForRustCache,
  unmaskWorkspaceVersionAfterRustCache,
} from '../scripts/workspace-cache.mjs';

const releaseWorkflow = Bun.YAML.parse(readFileSync('.github/workflows/release.yml', 'utf8')) as any;
const sourceVersion = await readAppVersion();
const baseVersion = sourceVersion.split(/[-+]/)[0];

function runResolveVersionScript(env: Record<string, string>, sourceOverride?: string) {
  const versionJob = releaseWorkflow.jobs.version;
  const resolveStep = versionJob.steps.find((step: any) => step.id === 'resolve');
  const script = sourceOverride
    ? resolveStep.run.replace('source_version="$(node scripts/version.mjs)"', `source_version="${sourceOverride}"`)
    : resolveStep.run;

  const tempDir = mkdtempSync(join(tmpdir(), 'resolve-ver-'));
  const outputPath = join(tempDir, 'output');
  try {
    const result = spawnSync('bash', ['-c', script], {
      env: {
        ...process.env,
        GITHUB_OUTPUT: outputPath,
        GITHUB_RUN_NUMBER: '10',
        GITHUB_RUN_ATTEMPT: '1',
        PR_NUMBER: '42',
        MANUAL_PRERELEASE: 'true',
        ...env,
      },
      encoding: 'utf8',
    });

    if (result.status !== 0) {
      throw new Error(`Script failed: ${result.stderr}`);
    }

    const lines = readFileSync(outputPath, 'utf8').trim().split('\n');
    const outputs: Record<string, string> = {};
    for (const line of lines) {
      const match = line.match(/^([^=]+)=(.*)$/);
      if (match) {
        outputs[match[1]] = match[2];
      }
    }
    return outputs;
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
}

describe('release version resolution workflow', () => {
  it('normalizes bare semver to v-prefixed tag', () => {
    const outputs = runResolveVersionScript({
      REQUESTED_VERSION: '1.2.3',
      GITHUB_EVENT_NAME: 'workflow_dispatch',
    });
    expect(outputs.tag).toBe('v1.2.3');
    expect(outputs.version).toBe('1.2.3');
  });

  it('preserves v-prefixed semver tag', () => {
    const outputs = runResolveVersionScript({
      REQUESTED_VERSION: 'v2.0.0-rc.1',
      GITHUB_EVENT_NAME: 'workflow_dispatch',
    });
    expect(outputs.tag).toBe('v2.0.0-rc.1');
    expect(outputs.version).toBe('2.0.0-rc.1');
  });

  it('defaults to source version when requested version is empty', () => {
    const outputs = runResolveVersionScript({
      REQUESTED_VERSION: '',
      GITHUB_EVENT_NAME: 'workflow_dispatch',
    });
    expect(outputs.tag).toBe(`v${sourceVersion}`);
    expect(outputs.version).toBe(sourceVersion);
  });

  it('resolves pull request tag and version', () => {
    const outputs = runResolveVersionScript({
      REQUESTED_VERSION: '',
      GITHUB_EVENT_NAME: 'pull_request',
    });
    expect(outputs.tag).toBe(`v${baseVersion}-pr.42.10.1`);
    expect(outputs.version).toBe(`${baseVersion}-pr.42.10.1`);
  });

  it('builds pull requests only from Roomen', () => {
    expect(String(releaseWorkflow.jobs.version.if)).toContain("github.event.pull_request.user.login == 'Roomen'");
    expect(releaseWorkflow.on.pull_request.types).not.toContain('edited');
  });
});

describe('resolved release build matrix', () => {
  it('uses the six-platform matrix across stable, manual, and PR builds', () => {
    expect(fullReleaseMatrix.map(({ os, arch }) => `${os}-${arch}`)).toEqual([
      'linux-amd64', 'linux-aarch64', 'darwin-amd64', 'darwin-aarch64', 'windows-amd64', 'windows-aarch64',
    ]);
    expect(resolveBuildMatrix().matrix.include).toEqual(fullReleaseMatrix);
  });

  it('connects the matrix output and six-platform manifest generation', () => {
    expect(releaseWorkflow.jobs.build.strategy.matrix).toBe('${{ fromJSON(needs.version.outputs.build_matrix) }}');
    expect(releaseWorkflow.on.workflow_call).toBeUndefined();
    expect(releaseWorkflow.on.push).toBeUndefined();
    expect(releaseWorkflow.jobs['publish-preview']).toBeUndefined();
    const manifests = releaseWorkflow.jobs.publish.steps.find((step: any) => step.name === 'Generate portable update manifests');
    expect(manifests.run).toContain('platforms=(windows linux darwin)');
  });
});

it('executes the matrix workflow step and outputs all six platforms', () => {
  const step = releaseWorkflow.jobs.version.steps.find((step: any) => step.id === 'matrix');
  const tempDir = mkdtempSync(join(tmpdir(), 'release-matrix-'));
  try {
    const output = join(tempDir, 'matrix');
    const result = spawnSync('bash', ['-c', step.run], { encoding: 'utf8', env: {
      ...process.env, GITHUB_OUTPUT: output, MACOS_RUNNER: '',
    } });
    expect(result.status).toBe(0);
    const lines = Object.fromEntries(readFileSync(output, 'utf8').trim().split('\n').map(line => {
      const index = line.indexOf('=');
      return [line.slice(0, index), line.slice(index + 1)];
    }));
    expect(JSON.parse(lines.matrix).include).toHaveLength(6);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

describe('CI Rust cache sharing and quota safeguards', () => {
  const tagReleaseWorkflow = Bun.YAML.parse(readFileSync('.github/workflows/tag-release.yml', 'utf8')) as any;

  it('uses two-tier Rust caching (deps via rust-cache + workspace crates with git mtimes) and prunes superseded caches', () => {
    const steps: any[] = releaseWorkflow.jobs.build.steps;
    const checkoutStep = steps.find((step) => step.uses === 'actions/checkout@v7');
    expect(checkoutStep.with['fetch-depth']).toBe(0);

    const mtimeIdx = steps.findIndex((step) => step.name === 'Restore Git file timestamps');
    const maskVerIdx = steps.findIndex((step) => step.name === 'Normalize workspace version for Rust cache key');
    const releaseCacheIdx = steps.findIndex((step) => step.uses === 'Swatinem/rust-cache@v2');
    const unmaskVerIdx = steps.findIndex((step) => step.name === 'Restore workspace version after Rust cache key');
    const wsRestoreIdx = steps.findIndex((step) => step.id === 'ws-cache');
    const wsHydrateIdx = steps.findIndex((step) => step.name === 'Hydrate cached workspace crates');
    const buildIdx = steps.findIndex((step) => step.name === 'Build release binaries');
    const wsStageIdx = steps.findIndex((step) => step.name === 'Stage workspace crate build cache');

    expect(mtimeIdx).toBeGreaterThan(-1);
    expect(maskVerIdx).toBeGreaterThan(mtimeIdx);
    expect(releaseCacheIdx).toBe(maskVerIdx + 1);
    expect(unmaskVerIdx).toBe(releaseCacheIdx + 1);
    expect(steps[unmaskVerIdx].if).toBe('always()');
    expect(wsRestoreIdx).toBeGreaterThan(unmaskVerIdx);
    expect(wsHydrateIdx).toBeGreaterThan(wsRestoreIdx);
    expect(buildIdx).toBeGreaterThan(wsHydrateIdx);
    expect(wsStageIdx).toBeGreaterThan(buildIdx);

    // macOS build jobs only invoke bunx for @tauri-apps/cli during DMG bundling and must not carry stale Bun package cache steps.
    expect(steps.some((step) => step.id === 'bun-cache' || step.name === 'Restore Bun packages' || step.name === 'Save Bun packages')).toBe(false);
    expect(steps.some((step) => step.uses === 'oven-sh/setup-bun@v2')).toBe(true);

    const releaseCacheStep = steps[releaseCacheIdx];
    expect(releaseCacheStep.with['shared-key']).toBe('${{ matrix.runner }}-${{ matrix.arch }}');
    expect(releaseCacheStep.with['cache-workspace-crates']).toBe(false);
    expect(releaseCacheStep.with['save-if']).toContain("github.ref == 'refs/heads/main'");
    expect(releaseCacheStep.with['save-if']).not.toContain("github.event_name != 'pull_request'");

    // Linux linker flags must be configured before rust-cache so restore and save hashes stay identical.
    const linuxDepsIdx = steps.findIndex((step) => step.name === 'Install Linux build dependencies (mold + WebKit/GTK)');
    expect(linuxDepsIdx).toBeGreaterThan(-1);
    expect(linuxDepsIdx).toBeLessThan(releaseCacheIdx);

    // Windows Defender exclusions and lld-link configuration must run before rust-cache extraction.
    const defenderIdx = steps.findIndex((step) => step.name === 'Exclude CI build directories from Windows Defender');
    const winLinkerIdx = steps.findIndex((step) => step.name === 'Configure fast Windows linker (lld-link)');
    expect(defenderIdx).toBeGreaterThan(-1);
    expect(defenderIdx).toBeLessThan(releaseCacheIdx);
    expect(winLinkerIdx).toBeGreaterThan(-1);
    expect(winLinkerIdx).toBeLessThan(releaseCacheIdx);

    // Tier-2 workspace cache key is shared across full (main) and gui-only (preview) builds.
    expect(steps[wsRestoreIdx].with.key).not.toContain('BUILD_WEBUI');

    // Frontend job caches built dist/ so Rust-only commits skip bun install and vite build.
    const frontendSteps: any[] = releaseWorkflow.jobs.frontend.steps;
    const distRestore = frontendSteps.find((step) => step.id === 'dist-cache');
    expect(distRestore).toBeDefined();
    expect(distRestore.with.path).toBe('dist');
    const frontendBuild = frontendSteps.find((step) => step.name === 'Build frontend');
    expect(frontendBuild.if).toContain("steps.dist-cache.outputs.cache-hit != 'true'");

    // Publish job prunes superseded caches to stay well under GitHub's 10 GB cache quota.
    expect(releaseWorkflow.jobs.publish.permissions.actions).toBe('write');
    const pruneStep = releaseWorkflow.jobs.publish.steps.find(
      (step: any) => step.name === 'Prune superseded CI caches',
    );
    expect(pruneStep).toBeDefined();
    expect(pruneStep.run).toContain('scripts/prune-ci-caches.mjs');
  });

  it('builds cpa-gui and ecpa-web in a single unified cargo invocation and enforces headless link assertions', () => {
    expect(releaseWorkflow.jobs['build-webui']).toBeUndefined();
    const steps: any[] = releaseWorkflow.jobs.build.steps;
    const buildIdx = steps.findIndex((step) => step.name === 'Build release binaries');
    const linuxAssertIdx = steps.findIndex((step) => step.name === 'Assert zero GUI/GTK/WebKit/DBus dynamic links (Linux)');
    const macosAssertIdx = steps.findIndex((step) => step.name === 'Assert zero WebKit/AppKit dynamic links (macOS)');
    expect(buildIdx).toBeGreaterThan(-1);
    expect(steps[buildIdx].run).toContain('-p cpa-gui --features cpa-gui/custom-protocol');
    expect(steps[buildIdx].run).toContain('-p ecpa-web');
    expect(linuxAssertIdx).toBeGreaterThan(buildIdx);
    expect(macosAssertIdx).toBeGreaterThan(buildIdx);
  });

  it('freezes the bundled kernel for stable manual releases and forwarded tag pushes', () => {
    const syncStep = releaseWorkflow.jobs.build.steps.find(
      (step: any) => step.name === 'Sync bundled core version',
    );
    expect(syncStep.run).toContain('inputs.from_tag_push == true');
    expect(syncStep.run).toContain("inputs.release_tag != '' && !inputs.prerelease");
    expect(syncStep.run).toContain("'--freeze'");
  });

  it('forwards pushed release tags to release.yml on the default branch without duplicate tag triggers', () => {
    expect(releaseWorkflow.on.push).toBeUndefined();
    expect(tagReleaseWorkflow.on.push.tags).toEqual(['v*']);
    expect(tagReleaseWorkflow.permissions.actions).toBe('write');

    const forwardStep = tagReleaseWorkflow.jobs.dispatch.steps[0];
    const runForward = (tagName: string) => {
      const summaryDir = mkdtempSync(join(tmpdir(), 'tag-forward-'));
      try {
        const result = spawnSync('bash', ['-c', `
          gh() { printf '%s\\n' "$*"; }
          ${forwardStep.run}
        `], {
          env: {
            ...process.env,
            GH_TOKEN: 'test-token',
            GH_REPO: 'router-for-me/EasyCLIProxyAPI',
            TAG_NAME: tagName,
            TAG_SHA: 'deadbeef1234',
            DEFAULT_BRANCH: 'main',
            GITHUB_STEP_SUMMARY: join(summaryDir, 'summary.md'),
          },
          encoding: 'utf8',
        });
        expect(result.status).toBe(0);
        return result.stdout.trim();
      } finally {
        rmSync(summaryDir, { recursive: true, force: true });
      }
    };

    expect(runForward('v0.3.125')).toBe(
      'workflow run release.yml --repo router-for-me/EasyCLIProxyAPI --ref main -f release_tag=v0.3.125 -f prerelease=false -f source_sha=deadbeef1234 -f from_tag_push=true',
    );
    expect(runForward('v0.3.125-rc.1')).toContain('-f prerelease=true');
  });

  it('publishes forwarded tag releases against the tag commit without rewriting tags', () => {
    const publish = releaseWorkflow.jobs.publish.steps.find((step: any) => step.name === 'Publish release');
    const result = spawnSync('bash', ['-c', `
      gh() {
        case "$1 $2" in
          'release view') return 1 ;;
          'release create') printf '%s\\n' "$*" ;;
          'api'|'release list'|'release delete') printf '%s\\n' "unexpected $1 $2" ;;
          *) return 2 ;;
        esac
      }
      ${publish.run}
    `], {
      env: {
        ...process.env,
        RELEASE_TAG: 'v0.3.125',
        GITHUB_REF_TYPE: 'branch',
        GITHUB_SHA: 'main-head',
        TARGET_SHA: 'tag-commit-sha',
        FROM_TAG_PUSH: 'true',
        MANUAL_PRERELEASE: 'false',
        RUNNER_TEMP: tmpdir(),
      },
      encoding: 'utf8',
    });
    expect(result.status).toBe(0);
    expect(result.stdout).toContain('release create v0.3.125');
    expect(result.stdout).toContain('--target tag-commit-sha');
    expect(result.stdout).not.toContain('unexpected');
  });

  it('allows overriding macOS runner image via workflow_dispatch input without touching Linux or Windows', () => {
    const matrixStep = releaseWorkflow.jobs.version.steps.find((step: any) => step.id === 'matrix');
    expect(matrixStep.env.MACOS_RUNNER).toBe("${{ inputs.macos_runner || '' }}");
    expect(releaseWorkflow.on.workflow_dispatch.inputs.macos_runner.default).toBe('default');
    expect(releaseWorkflow.on.workflow_dispatch.inputs.macos_runner.options).toEqual([
      'default',
      'macos-15',
      'macos-15-intel',
      'macos-26',
      'macos-26-intel',
    ]);

    const defaults = resolveBuildMatrix({ macosRunner: 'default' });
    const defaultDarwin = defaults.matrix.include
      .filter((item) => item.os === 'darwin')
      .map((item) => ({ arch: item.arch, runner: item.runner, target: item.macos_deployment_target }));
    expect(defaultDarwin).toEqual([
      { arch: 'amd64', runner: 'macos-15-intel', target: '10.15' },
      { arch: 'aarch64', runner: 'macos-26', target: '11.0' },
    ]);

    const overridden = resolveBuildMatrix({
      macosRunner: 'macos-15-intel',
    });
    const darwinRunners = overridden.matrix.include.filter((item) => item.os === 'darwin').map((item) => item.runner);
    const nonDarwinRunners = overridden.matrix.include.filter((item) => item.os !== 'darwin').map((item) => item.runner);
    expect(darwinRunners).toEqual(['macos-15-intel', 'macos-15-intel']);
    expect(nonDarwinRunners).toEqual(['ubuntu-22.04', 'ubuntu-22.04-arm', 'windows-2025', 'windows-11-arm']);
  });

  it('masks and restores workspace.package.version with original mtime for stable rust-cache keys', () => {
    const tempDir = mkdtempSync(join(tmpdir(), 'ws-mask-ver-'));
    try {
      const tauriDir = join(tempDir, 'src-tauri');
      const manifestPath = join(tauriDir, 'Cargo.toml');
      const statePath = join(tempDir, 'state.json');
      mkdirSync(tauriDir, { recursive: true });
      const original = [
        '[workspace]',
        'members = []',
        '',
        '[workspace.package]',
        'version = "0.3.155"',
        'edition = "2021"',
        '',
        '[package]',
        'name = "cpa-gui"',
        'version.workspace = true',
        '',
      ].join('\n');
      writeFileSync(manifestPath, original, 'utf8');
      const fixedTime = new Date('2026-01-02T03:04:05.000Z');
      utimesSync(manifestPath, fixedTime, fixedTime);

      const maskResult = maskWorkspaceVersionForRustCache({ rootDir: tempDir, statePath });
      expect(maskResult.masked).toBe(true);
      const maskedText = readFileSync(manifestPath, 'utf8');
      expect(maskedText).toContain('version = "0.0.0"');
      expect(maskedText).not.toContain('0.3.155');

      const unmaskResult = unmaskWorkspaceVersionAfterRustCache({ statePath });
      expect(unmaskResult.restored).toBe(true);
      expect(readFileSync(manifestPath, 'utf8')).toBe(original);
      expect(Math.trunc(statSync(manifestPath).mtimeMs)).toBe(fixedTime.getTime());
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
