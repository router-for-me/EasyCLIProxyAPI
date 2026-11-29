import { describe, expect, test } from 'bun:test';
import { sortAccountSummaries } from '../src/pages/accountSwitch/AccountSwitchHelpers';
import type { AccountSummary } from '../src/services/accountSwitch';

function makeAccount(
  id: string,
  overrides: Partial<AccountSummary> = {},
): AccountSummary {
  return {
    id,
    platform: 'codex',
    label: `${id}@example.test`,
    email: `${id}@example.test`,
    accountId: `acct_${id}`,
    planType: 'Plus',
    fingerprint: `fp_${id}`,
    tags: [],
    groupId: null,
    notes: null,
    source: 'local',
    createdAt: 1000,
    updatedAt: 1000,
    lastUsedAt: null,
    tokenExpiresAt: null,
    planExpiresAt: null,
    hasRefreshToken: true,
    lastQuota: null,
    isActive: false,
    ...overrides,
  };
}

describe('account switch default ordering stability', () => {
  test('default order does not move credentials when switching active account', () => {
    const before = [
      makeAccount('acc-1', { createdAt: 1000, updatedAt: 1000, isActive: true }),
      makeAccount('acc-2', { createdAt: 2000, updatedAt: 2000, isActive: false }),
      makeAccount('acc-3', { createdAt: 3000, updatedAt: 3000, isActive: false }),
    ];

    const after = [
      makeAccount('acc-1', { createdAt: 1000, updatedAt: 1000, isActive: false }),
      makeAccount('acc-2', {
        createdAt: 2000,
        updatedAt: 9999,
        lastUsedAt: 9999,
        isActive: true,
      }),
      makeAccount('acc-3', { createdAt: 3000, updatedAt: 3000, isActive: false }),
    ];

    expect(sortAccountSummaries(before, 'default', 'desc').map((a) => a.id)).toEqual([
      'acc-1',
      'acc-2',
      'acc-3',
    ]);
    expect(sortAccountSummaries(after, 'default', 'desc').map((a) => a.id)).toEqual([
      'acc-1',
      'acc-2',
      'acc-3',
    ]);
    expect(sortAccountSummaries(after, 'default', 'asc').map((a) => a.id)).toEqual([
      'acc-3',
      'acc-2',
      'acc-1',
    ]);
  });

  test('explicit last_used sort still orders by most recently switched', () => {
    const accounts = [
      makeAccount('acc-1', { lastUsedAt: 100 }),
      makeAccount('acc-2', { lastUsedAt: 500, isActive: true }),
      makeAccount('acc-3', { lastUsedAt: 300 }),
    ];

    expect(sortAccountSummaries(accounts, 'last_used', 'desc').map((a) => a.id)).toEqual([
      'acc-2',
      'acc-3',
      'acc-1',
    ]);
  });
});
