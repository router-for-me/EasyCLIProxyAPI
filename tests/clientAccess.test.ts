import { describe, expect, it } from 'bun:test';
import { localCpaConnection, useConnectionTarget } from '../src/services/remoteCpa';
import {
  clientApiProfiles,
  formatListenAddress,
  isWildcardListenHost,
  webUiManagementUrl,
} from '../src/services/clientAccess';

describe('客户端 API 接入信息', () => {
  it('生成 OpenAI、Claude 和 Gemini 三种正确格式', () => {
    const profiles = clientApiProfiles(9527);

    expect(profiles.map((profile) => profile.id)).toEqual(['openai', 'claude', 'gemini']);
    expect(profiles[0].baseUrl).toBe('http://127.0.0.1:9527/v1');
    expect(profiles[1].baseUrl).toBe('http://127.0.0.1:9527');
    expect(profiles[2].baseUrl).toBe('http://127.0.0.1:9527');
  });

  it('端口无效时回退到 8317，缺少局域网地址时保持为空', () => {
    const [openai] = clientApiProfiles(0);

    expect(openai.baseUrl).toBe('http://127.0.0.1:8317/v1');
  });

  it('TLS 开启时生成 HTTPS 客户端地址', () => {
    const profiles = clientApiProfiles(9527, true);

    expect(profiles[0].baseUrl).toBe('https://127.0.0.1:9527/v1');
    expect(profiles[1].baseUrl).toBe('https://127.0.0.1:9527');
  });

  it('preserves external proxy prefixes even when the remote server listens on loopback', () => {
    try {
      useConnectionTarget({ ...localCpaConnection, remoteActive: true, remoteSelected: true, endpoint: 'https://example.test/team/cpa/', revision: 1 });
      expect(webUiManagementUrl(8317)).toBe('https://example.test/team/cpa/management.html#/login');
    } finally { useConnectionTarget(localCpaConnection); }
  });

  it('使用当前内核端口生成 WebUI 登录地址', () => {
    expect(webUiManagementUrl(9527)).toBe(
      'http://127.0.0.1:9527/management.html#/login',
    );
    expect(webUiManagementUrl(0)).toBe(
      'http://127.0.0.1:8317/management.html#/login',
    );
    expect(webUiManagementUrl(9527, true)).toBe(
      'https://127.0.0.1:9527/management.html#/login',
    );
  });

  it('uses the configured listen IP for API and WebUI URLs', () => {
    const [openai] = clientApiProfiles(9527, true, '192.168.1.20');

    expect(openai.baseUrl).toBe('https://192.168.1.20:9527/v1');
    expect(webUiManagementUrl(9527, true, '192.168.1.20')).toBe(
      'https://192.168.1.20:9527/management.html#/login',
    );
  });

  it('converts wildcard and IPv6 listen IPs to connectable URL hosts', () => {
    expect(webUiManagementUrl(8317, false, '0.0.0.0')).toBe(
      'http://127.0.0.1:8317/management.html#/login',
    );
    expect(webUiManagementUrl(8317, false, '::')).toBe(
      'http://[::1]:8317/management.html#/login',
    );
    expect(clientApiProfiles(8317, false, '2001:db8::1')[0].baseUrl).toBe(
      'http://[2001:db8::1]:8317/v1',
    );
  });

  it('exposes LAN endpoints and formatted listen address for wildcard hosts', () => {
    expect(isWildcardListenHost('0.0.0.0')).toBe(true);
    expect(isWildcardListenHost('::')).toBe(true);
    expect(isWildcardListenHost('')).toBe(true);
    expect(isWildcardListenHost('127.0.0.1')).toBe(false);
    expect(isWildcardListenHost('192.168.1.20')).toBe(false);

    expect(formatListenAddress('0.0.0.0', 8317)).toBe('0.0.0.0:8317');
    expect(formatListenAddress('', 8317)).toBe('0.0.0.0:8317');
    expect(formatListenAddress('::', 8317)).toBe('[::]:8317');
    expect(formatListenAddress('127.0.0.1', 8317)).toBe('127.0.0.1:8317');

    const [openai, claude] = clientApiProfiles(8317, false, '0.0.0.0', '192.168.100.100');
    expect(openai.wildcardListen).toBe(true);
    expect(openai.baseUrl).toBe('http://127.0.0.1:8317/v1');
    expect(openai.lanBaseUrl).toBe('http://192.168.100.100:8317/v1');
    expect(claude.lanBaseUrl).toBe('http://192.168.100.100:8317');

    const [loopback] = clientApiProfiles(8317, false, '127.0.0.1', '192.168.100.100');
    expect(loopback.wildcardListen).toBe(false);
    expect(loopback.lanBaseUrl).toBeUndefined();
  });
});
