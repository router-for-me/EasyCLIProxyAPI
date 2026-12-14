import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export const fullReleaseMatrix = [
  { runner: 'ubuntu-22.04', os: 'linux', display_os: 'Linux', arch: 'amd64', suffix: 'tar.gz' },
  { runner: 'ubuntu-22.04-arm', os: 'linux', display_os: 'Linux', arch: 'aarch64', suffix: 'tar.gz' },
  { runner: 'macos-15-intel', os: 'darwin', display_os: 'Darwin', arch: 'amd64', suffix: 'dmg', rust_target: 'x86_64-apple-darwin', macos_deployment_target: '10.15' },
  { runner: 'macos-26', os: 'darwin', display_os: 'Darwin', arch: 'aarch64', suffix: 'dmg', rust_target: 'aarch64-apple-darwin', macos_deployment_target: '11.0' },
  { runner: 'windows-2025', os: 'windows', display_os: 'Windows', arch: 'amd64', suffix: 'zip' },
  { runner: 'windows-11-arm', os: 'windows', display_os: 'Windows', arch: 'aarch64', suffix: 'zip' },
];

export const allowedMacosRunners = new Set([
  'macos-15',
  'macos-15-intel',
  'macos-26',
  'macos-26-intel',
]);

export function resolveBuildMatrix({ macosRunner = '' } = {}) {
  const rawMacosRunner = String(macosRunner ?? '').trim();
  const requestedMacosRunner = rawMacosRunner === 'default' ? '' : rawMacosRunner;
  if (requestedMacosRunner && !allowedMacosRunners.has(requestedMacosRunner)) {
    throw new Error(`Unsupported macOS runner: ${requestedMacosRunner}`);
  }
  return {
    matrix: {
      include: fullReleaseMatrix.map((entry) => (
        entry.os === 'darwin' && requestedMacosRunner
          ? { ...entry, runner: requestedMacosRunner }
          : { ...entry }
      )),
    },
  };
}

if (import.meta.url === (process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '')) {
  const { matrix } = resolveBuildMatrix({
    macosRunner: process.env.MACOS_RUNNER,
  });
  console.log(`matrix=${JSON.stringify(matrix)}`);
}
