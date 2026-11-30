import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, test } from 'bun:test';
import {
  generatePortableUpdateManifest,
  portableUpdateManifestName,
  portableUpdateManifestNames,
} from '../scripts/manifest.mjs';

test('macOS uses a new primary channel and keeps the legacy manifest alias', () => {
  expect(portableUpdateManifestName('windows')).toBe('portable-update-windows.json');
  expect(portableUpdateManifestName('linux')).toBe('portable-update-linux.json');
  expect(portableUpdateManifestName('darwin')).toBe('portable-update-darwin-v2.json');
  expect(portableUpdateManifestNames('darwin')).toEqual([
    'portable-update-darwin-v2.json',
    'portable-update-darwin.json',
  ]);
  expect(portableUpdateManifestNames('linux')).toEqual(['portable-update-linux.json']);
});

test('macOS manifest CLI publishes both aliases with older stable release notes', async () => {
  const root = await mkdtemp(join(tmpdir(), 'easycli-darwin-manifest-cli-'));
  try {
    for (const arch of ['amd64', 'aarch64']) {
      await writeFile(
        join(root, `EasyCLIProxyAPI-v1.2.3-Darwin-${arch}.dmg`),
        `darwin ${arch} release`,
      );
    }
    const script = fileURLToPath(new URL('../scripts/manifest.mjs', import.meta.url));
    const notes = { 'zh-CN': '## 新增\n\n- 软件更新说明。\n', en: '## Added\n\n- Release notes.\n' };
    const notesPath = join(root, 'release-notes.json');
    await writeFile(notesPath, JSON.stringify(notes), 'utf8');
    for (const tag of ['v1.1.10', 'v1.2.2', 'v1.2.2-beta.1', 'v1.2.3', 'v1.2.10', 'only-preview']) {
      const directory = join(root, 'docs', 'release-notes', tag);
      await mkdir(directory, { recursive: true });
      await writeFile(join(directory, 'ja.md'), `Notes for ${tag}\n`);
    }
    const result = spawnSync('node', [
      script,
      '--directory',
      root,
      '--platform',
      'darwin',
      '--repository',
      'router-for-me/EasyCLIProxyAPI',
      '--tag',
      'v1.2.3',
      '--release-notes',
      notesPath,
    ], { cwd: root, encoding: 'utf8' });

    expect(result.status).toBe(0);
    expect(result.stderr).toBe('');
    const primary = JSON.parse(
      await readFile(join(root, 'portable-update-darwin-v2.json'), 'utf8'),
    );
    const legacy = JSON.parse(
      await readFile(join(root, 'portable-update-darwin.json'), 'utf8'),
    );
    expect(legacy).toEqual(primary);
    expect(primary.releaseNotes).toEqual(notes);
    expect(primary.releaseNotes.ja).toBeUndefined();
    expect(primary.releaseNotesHistory).toEqual({
      '1.1.10': { ja: 'Notes for v1.1.10\n' },
      '1.2.2': { ja: 'Notes for v1.2.2\n' },
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

describe('Windows 便携更新清单', () => {
  test('URL、大小和哈希与实际上传资产一致', async () => {
    const root = await mkdtemp(join(tmpdir(), 'easycli-manifest-test-'));
    try {
      const payloads = {
        amd64: Buffer.from('amd64 full portable package'),
        aarch64: Buffer.from('aarch64 full portable package'),
      };
      for (const [arch, contents] of Object.entries(payloads)) {
        await writeFile(
          join(root, `EasyCLIProxyAPI-v1.2.3-Windows-${arch}.zip`),
          contents,
        );
      }

      const output = join(root, 'portable-update-windows.json');
      const manifest = await generatePortableUpdateManifest({
        directory: root,
        output,
        repository: 'router-for-me/EasyCLIProxyAPI',
        gitcodeRepository: 'mirror-owner/EasyCLIProxyAPI',
        tag: 'v1.2.3',
        publishedAt: '2026-07-24T00:00:00.000Z',
      });
      const saved = JSON.parse(await readFile(output, 'utf8'));

      expect(saved).toEqual(manifest);
      for (const arch of ['amd64', 'aarch64'] as const) {
        const asset = manifest.assets[`windows-${arch}`];
        expect(asset.url).toBe(
          `https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/EasyCLIProxyAPI-v1.2.3-Windows-${arch}.zip`,
        );
        expect(asset.fallbackUrls).toEqual([
          `https://api.gitcode.com/api/v5/repos/mirror-owner/EasyCLIProxyAPI/releases/v1.2.3/attach_files/EasyCLIProxyAPI-v1.2.3-Windows-${arch}.zip/download`,
        ]);
        expect(asset.sizeBytes).toBe(payloads[arch].byteLength);
        expect(asset.sha256).toBe(createHash('sha256').update(payloads[arch]).digest('hex'));
      }
      expect(manifest.fullAssets).toBeUndefined();
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('缺少任一架构资产时拒绝生成清单', async () => {
    const root = await mkdtemp(join(tmpdir(), 'easycli-manifest-missing-'));
    try {
      await writeFile(
        join(root, 'EasyCLIProxyAPI-v1.2.3-Windows-amd64.zip'),
        'amd64',
      );
      await expect(generatePortableUpdateManifest({
        directory: root,
        output: join(root, 'portable-update-windows.json'),
        repository: 'router-for-me/EasyCLIProxyAPI',
        tag: 'v1.2.3',
      })).rejects.toThrow();
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

});

describe('跨平台便携更新清单', () => {
  test.each([
    ['linux', 'Linux', 'tar.gz'],
    ['darwin', 'Darwin', 'dmg'],
  ] as const)('%s 清单直接引用完整发布包', async (platform, display, suffix) => {
    const root = await mkdtemp(join(tmpdir(), `easycli-${platform}-manifest-test-`));
    try {
      for (const arch of ['amd64', 'aarch64']) {
        await writeFile(
          join(root, `EasyCLIProxyAPI-v1.2.3-${display}-${arch}.${suffix}`),
          `${platform} ${arch} full package`,
        );
      }
      const output = join(root, portableUpdateManifestName(platform));
      const manifest = await generatePortableUpdateManifest({
        directory: root,
        platform,
        repository: 'router-for-me/EasyCLIProxyAPI',
        tag: 'v1.2.3',
        publishedAt: '2026-08-10T00:00:00.000Z',
      });

      expect(manifest.fullAssets).toBeUndefined();
      for (const arch of ['amd64', 'aarch64']) {
        expect(manifest.assets[`${platform}-${arch}`].url).toEndWith(
          `/EasyCLIProxyAPI-v1.2.3-${display}-${arch}.${suffix}`,
        );
      }
      expect(JSON.parse(await readFile(output, 'utf8'))).toEqual(manifest);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('only-preview 标签保留发布标签并引用带版本号文件名', async () => {
    const root = await mkdtemp(join(tmpdir(), 'easycli-preview-manifest-test-'));
    try {
      for (const arch of ['amd64']) {
        await writeFile(
          join(root, `EasyCLIProxyAPI-v0.3.6-preview-Windows-${arch}.zip`),
          `windows ${arch} preview package`,
        );
      }
      const manifest = await generatePortableUpdateManifest({
        directory: root,
        output: join(root, 'portable-update-windows.json'),
        repository: 'router-for-me/EasyCLIProxyAPI',
        tag: 'only-preview',
        version: '0.3.6-preview',
        publishedAt: '2026-11-03T00:00:00.000Z',
      });

      for (const arch of ['amd64']) {
        expect(manifest.assets[`windows-${arch}`].url).toEndWith(
          `/releases/download/only-preview/EasyCLIProxyAPI-v0.3.6-preview-Windows-${arch}.zip`,
        );
      }
      expect(manifest.releaseUrl).toBe(
        'https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/only-preview',
      );
      expect(manifest.version).toBe('0.3.6-preview');
      expect(Object.keys(manifest.assets)).toEqual(['windows-amd64']);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
});

for (const tag of ['preview-20261121-0146', 'v0.3.117-preview.20261121-0146']) {
  test(`Preview ${tag} requires only Windows x64 and refuses other platform manifests`, async () => {
    const root = await mkdtemp(join(tmpdir(), 'easycli-preview-x64-'));
    const version = '0.3.117-preview.20261121-0146';
    try {
      await writeFile(join(root, `EasyCLIProxyAPI-v${version}-Windows-amd64.zip`), 'preview');
      const options = { directory: root, tag, version };
      const manifest = await generatePortableUpdateManifest(options);
      expect(Object.keys(manifest.assets)).toEqual(['windows-amd64']);
      expect(manifest.assets['windows-amd64'].url).toContain(`/download/${tag}/`);
      for (const platform of ['linux', 'darwin']) {
        await expect(generatePortableUpdateManifest({ ...options, platform })).rejects.toThrow('Windows x64 only');
      }
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
}

describe('WebUI 便携更新清单', () => {
  test.each([
    ['windows', 'Windows', 'zip', 'zip'],
    ['linux', 'Linux', 'tar.gz', 'tar.gz'],
    ['darwin', 'Darwin', 'dmg', 'tar.gz'],
  ] as const)('%s 清单在存在 WebUI 包时写入 webAssets', async (platform, display, suffix, webSuffix) => {
    const root = await mkdtemp(join(tmpdir(), `easycli-web-manifest-${platform}-`));
    try {
      for (const arch of ['amd64', 'aarch64']) {
        await writeFile(join(root, `EasyCLIProxyAPI-v1.2.3-${display}-${arch}.${suffix}`), `${platform} desktop ${arch}`);
        await writeFile(join(root, `EasyCLIProxyAPI-web-v1.2.3-${display}-${arch}.${webSuffix}`), `${platform} web ${arch}`);
      }
      const manifest = await generatePortableUpdateManifest({
        directory: root,
        platform,
        repository: 'router-for-me/EasyCLIProxyAPI',
        gitcodeRepository: 'mirror-owner/EasyCLIProxyAPI',
        tag: 'v1.2.3',
        publishedAt: '2026-11-30T00:00:00.000Z',
      });
      expect(manifest.webAssets).toBeDefined();
      for (const arch of ['amd64', 'aarch64']) {
        const asset = manifest.webAssets[`${platform}-${arch}`];
        expect(asset.url).toBe(
          `https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/EasyCLIProxyAPI-web-v1.2.3-${display}-${arch}.${webSuffix}`,
        );
        expect(asset.fallbackUrls).toEqual([
          `https://api.gitcode.com/api/v5/repos/mirror-owner/EasyCLIProxyAPI/releases/v1.2.3/attach_files/EasyCLIProxyAPI-web-v1.2.3-${display}-${arch}.${webSuffix}/download`,
        ]);
      }
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  test('WebUI 包只存在单一架构时拒绝生成不完整清单', async () => {
    const root = await mkdtemp(join(tmpdir(), 'easycli-web-manifest-partial-'));
    try {
      for (const arch of ['amd64', 'aarch64']) {
        await writeFile(join(root, `EasyCLIProxyAPI-v1.2.3-Linux-${arch}.tar.gz`), `desktop ${arch}`);
      }
      await writeFile(join(root, 'EasyCLIProxyAPI-web-v1.2.3-Linux-amd64.tar.gz'), 'web amd64 only');
      await expect(generatePortableUpdateManifest({
        directory: root,
        platform: 'linux',
        tag: 'v1.2.3',
      })).rejects.toThrow('Incomplete headless WebUI release assets');
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
});
