import { describe, expect, it } from 'bun:test';
import { usageClientIpMeaningKey } from '../src/services/usage';
import { en } from '../src/i18n/locales/en';

describe('usage client IP meaning', () => {
  it('labels missing, peer, trusted-proxy and proxy-peer addresses', () => {
    expect(usageClientIpMeaningKey({})).toBe('usage.clientIp.none');
    expect(usageClientIpMeaningKey({ recorded_client_ip: null, recorded_client_ip_kind: 'peer' })).toBe('usage.clientIp.none');
    expect(usageClientIpMeaningKey({ recorded_client_ip: '192.168.1.20', recorded_client_ip_kind: 'peer' })).toBe('usage.clientIp.peer');
    expect(usageClientIpMeaningKey({ recorded_client_ip: '192.168.1.30', recorded_client_ip_kind: 'forwarded' })).toBe('usage.clientIp.forwarded');
    expect(usageClientIpMeaningKey({ recorded_client_ip: '127.0.0.1', recorded_client_ip_kind: 'proxy-peer' })).toBe('usage.clientIp.proxyPeer');
    for (const key of ['usage.column.clientIp', 'usage.clientIp.none', 'usage.clientIp.peer', 'usage.clientIp.forwarded', 'usage.clientIp.proxyPeer'] as const) {
      expect(en[key]).toBeTruthy();
    }
  });
});
