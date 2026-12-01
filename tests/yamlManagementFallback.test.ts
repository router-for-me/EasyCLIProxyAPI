import { describe, expect, test } from 'bun:test';
import {
  generateManagementSecretKey,
  isHashedManagementSecretKey,
  patchYamlManagementFallback,
  readManagementFallbackState,
} from '../src/pages/configManagement/yamlManagementFallback';

describe('yamlManagementFallback', () => {
  test('reads and patches v8 management section while preserving comments', () => {
    const input = [
      '# keep header comment',
      'config-version: 8',
      'server:',
      '  host: 127.0.0.1',
      '  port: 8317',
      'management:',
      '  # keep remote comment',
      '  allow-remote: false',
      '  secret-key: "$2a$10$existingbcrypt"',
      '',
    ].join('\n');

    const before = readManagementFallbackState(input);
    expect(before).toEqual({
      valid: true,
      section: 'management',
      allowRemote: false,
      secretKey: '$2a$10$existingbcrypt',
      isHashedSecretKey: true,
    });

    const updated = patchYamlManagementFallback(input, {
      allowRemote: true,
      secretKey: 'webui-new-secret-key',
    });
    expect(updated).toContain('# keep header comment');
    expect(updated).toContain('# keep remote comment');

    const after = readManagementFallbackState(updated);
    expect(after).toEqual({
      valid: true,
      section: 'management',
      allowRemote: true,
      secretKey: 'webui-new-secret-key',
      isHashedSecretKey: false,
    });
  });

  test('reads and patches legacy remote-management section when config-version is absent', () => {
    const legacy = [
      'host: 127.0.0.1',
      'port: 8317',
      'remote-management:',
      '  allow-remote: false',
      '  secret-key: ""',
      '',
    ].join('\n');

    const before = readManagementFallbackState(legacy);
    expect(before.valid).toBe(true);
    expect(before.section).toBe('remote-management');
    expect(before.allowRemote).toBe(false);
    expect(before.secretKey).toBe('');
    expect(before.isHashedSecretKey).toBe(false);

    const updated = patchYamlManagementFallback(legacy, {
      allowRemote: true,
      secretKey: 'webui-legacy-recovery',
    });
    expect(updated).toContain('remote-management:');
    expect(updated).not.toContain('\nmanagement:');
    const after = readManagementFallbackState(updated);
    expect(after.allowRemote).toBe(true);
    expect(after.secretKey).toBe('webui-legacy-recovery');
  });

  test('creates management section when missing or document is empty', () => {
    const updated = patchYamlManagementFallback('', {
      allowRemote: true,
      secretKey: 'webui-fresh-key',
    });
    const state = readManagementFallbackState(updated);
    expect(state).toEqual({
      valid: true,
      section: 'management',
      allowRemote: true,
      secretKey: 'webui-fresh-key',
      isHashedSecretKey: false,
    });
  });

  test('reports invalid YAML safely and throws on patch', () => {
    expect(readManagementFallbackState('management: [broken').valid).toBe(false);
    expect(() => patchYamlManagementFallback('management: [broken', { allowRemote: true })).toThrow();
  });

  test('detects hashed management keys and generates strong plaintext keys', () => {
    expect(isHashedManagementSecretKey('$2a$10$abc')).toBe(true);
    expect(isHashedManagementSecretKey('argon2id:xyz')).toBe(true);
    expect(isHashedManagementSecretKey('sha256:deadbeef')).toBe(true);
    expect(isHashedManagementSecretKey('webui-plain-key')).toBe(false);

    const generated = generateManagementSecretKey();
    expect(generated).toMatch(/^webui-[0-9a-f]{48}$/);
    expect(isHashedManagementSecretKey(generated)).toBe(false);
  });
});
