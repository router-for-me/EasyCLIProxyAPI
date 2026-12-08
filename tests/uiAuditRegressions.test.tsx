import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { CpaTargetSwitcher } from '../src/components/CpaTargetSwitcher';
import { I18nProvider } from '../src/i18n';
import { sortAccountSummaries } from '../src/pages/accountSwitch/AccountSwitchHelpers';
import { oauthTemplateGroups } from '../src/services/oauthTemplateFields';
import type { AccountSummary } from '../src/services/accountSwitch';

function makeAccount(id: string, label: string, planExpiresAt: number | null = null): AccountSummary {
  return {
    id,
    platform: 'codex',
    label,
    email: null,
    accountId: null,
    planType: null,
    planExpiresAt,
    tokenExpiresAt: null,
    isActive: false,
    groupId: null,
    tags: [],
    notes: null,
    quota: null,
    createdAt: 1,
    updatedAt: 1,
    lastUsedAt: null,
    autoSwitchDisabled: false,
    disabledReason: null,
  };
}

describe('UI audit regression tests', () => {
  it('CpaTargetSwitcher handles malformed remote endpoint URLs without throwing', () => {
    const html = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <CpaTargetSwitcher remote endpoint="not-a-valid-url" />
      </I18nProvider>,
    );
    expect(html).toContain('not-a-valid-url');
  });

  it('sortAccountSummaries orders accounts with missing expiry without NaN comparator', () => {
    const items = [
      makeAccount('a', 'A', null),
      makeAccount('b', 'B', Date.UTC(2026, 0, 1)),
      makeAccount('c', 'C', null),
      makeAccount('d', 'D', Date.UTC(2025, 0, 1)),
    ];
    const asc = sortAccountSummaries(items, 'expires_at', 'asc');
    const desc = sortAccountSummaries(items, 'expires_at', 'desc');
    expect(desc.slice(0, 2).map((x) => x.id)).toEqual(['d', 'b']);
    expect(new Set(desc.slice(2).map((x) => x.id))).toEqual(new Set(['a', 'c']));
    expect(asc.slice(-2).map((x) => x.id)).toEqual(['b', 'd']);
    expect(new Set(asc.slice(0, 2).map((x) => x.id))).toEqual(new Set(['a', 'c']));
  });

  it('oauthTemplateFields tosPause validator rejects mid-string signs like 6h-30m', () => {
    const pauseField = oauthTemplateGroups
      .flatMap((group) => group.fields)
      .find((field) => field.path.at(-1) === 'tos-pause-window');
    expect(pauseField).toBeDefined();
    expect(pauseField!.validate?.('6h30m')).toBeNull();
    expect(pauseField!.validate?.('-6h')).toBeNull();
    expect(pauseField!.validate?.('6h-30m')).not.toBeNull();
    expect(pauseField!.validate?.('1h+2m')).not.toBeNull();
  });
});
