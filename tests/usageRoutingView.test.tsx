import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, supportedLocales, translate } from '../src/i18n';
import { RoutingMap } from '../src/components/routing/RoutingMap';
import { RoutingSnapshot } from '../src/components/routing/RoutingSnapshot';
import { buildLiveRouting, routingCooldowns, routingDestinationId } from '../src/services/usageRouting';
import {
  changeRoutingDisplay,
  DEFAULT_ROUTING_DISPLAY,
  groupRoutingTargets,
  LATEST_ROUTING_FOCUS,
  orderedRoutingRecords,
  parseRoutingDisplay,
  projectRoutingGroups,
  resolveRoutingFocus,
  routingGroupOpen,
  routingRecordForNode,
} from '../src/services/usageRoutingView';
import type { UsageRecord } from '../src/services/usage';
import { UsagePreferences } from '../src/services/usagePreferences';

const now = Date.parse('2026-11-19T09:00:00Z');
const record = (id: string, overrides: Partial<UsageRecord> = {}): UsageRecord => ({
  id,
  row_id: id,
  request_id: `request-${id}`,
  timestamp: new Date(now - 2000).toISOString(),
  latency_ms: 400,
  ttft_ms: null,
  source: '',
  source_display: 'Main credential',
  auth_index: 'main',
  failed: false,
  canceled: false,
  failure_status: 0,
  failure_body: '',
  provider: 'openai',
  client_agent: 'claude-code',
  model: 'shared-model',
  alias: '',
  reasoning_effort: '',
  endpoint: '',
  api_key_hash: '',
  api_key_display: '',
  api_key_remark: '',
  tokens: {
    input_tokens: 0,
    output_tokens: 0,
    reasoning_tokens: 0,
    cache_read_tokens: 0,
    cache_creation_tokens: 0,
    total_tokens: 0,
  },
  ...overrides,
});

const dense = (count = 12) =>
  Array.from({ length: count }, (_, i) =>
    record(`dense-${i}`, {
      auth_index: `credential-${i}`,
      source_display: `Credential ${i}`,
      latency_ms: 100 + i * 10,
    }),
  );

const render = (node: React.ReactNode) => renderToStaticMarkup(<I18nProvider>{node}</I18nProvider>);
const wires = (html: string) => html.match(/<svg class="live-routing-lanes"[^>]*>([\s\S]*?)<\/svg>/)?.[1] ?? '';

describe('routing projection and view helpers', () => {
  it('isolates Agent, requested model, and recorded upstream provider with stable polling identities', () => {
    const first = record('a');
    const otherAgent = record('b', { client_agent: 'codex' });
    const otherProvider = record('c', { provider: 'antigravity' });
    const otherModel = record('d', { alias: 'client-alias' });
    const records = [first, otherAgent, otherProvider, otherModel];
    const groups = groupRoutingTargets(buildLiveRouting(records, [], now).targets);
    expect(groups).toHaveLength(4);
    const refreshed = groupRoutingTargets(buildLiveRouting([...records].reverse(), [], now + 1).targets);
    expect(refreshed.map((group) => group.id)).toEqual(groups.map((group) => group.id));
    const inventory = [{ id: 'auth:main', name: 'Renamed', provider: 'generic-catalog', disabled: false, unavailable: false }];
    expect(groupRoutingTargets(buildLiveRouting(records, [], now, inventory).targets).map((group) => group.id)).toEqual(
      groups.map((group) => group.id),
    );
  });

  it('weights summary latency by requests, sums failures, and surfaces cooling credentials in the tile map', () => {
    const rows = [
      record('1', { latency_ms: 100 }),
      record('2', { latency_ms: 100 }),
      record('3', { latency_ms: 100 }),
      record('4', { latency_ms: 900, auth_index: 'backup', failed: true }),
      record('5', { latency_ms: 200, auth_index: 'third', failed: true }),
    ];
    const cooldowns = routingCooldowns(
      {
        files: [
          {
            auth_index: 'backup',
            name: 'Backup',
            provider: 'openai',
            cooldowns: [
              {
                scope: 'credential',
                reason: 'quota',
                remaining_seconds: 20,
                retry_at: new Date(now + 20_000).toISOString(),
              },
            ],
          },
        ],
      },
      now,
    );
    const view = buildLiveRouting(rows, cooldowns, now);
    const [group] = groupRoutingTargets(view.targets);
    expect(group.count).toBe(5);
    expect(group.latency).toBe(280);
    expect(group.failures).toBe(2);
    expect(group.credentialCount).toBe(3);
    expect(group.coolingCount).toBe(1);
    const html = render(<RoutingMap view={view} packets={[]} now={now} />);
    expect(html).toContain('shared-model');
    expect(html).toContain('1 failed');
    expect(html).toContain('Quota exceeded, back in 20 s');
    expect(wires(html)).not.toMatch(/<(text|tspan|title|foreignObject)\b/);
  });

  it('changes global depth and persists safe preferences without storing raw credentials', async () => {
    const [group] = groupRoutingTargets(buildLiveRouting(dense(), [], now).targets);
    let display = changeRoutingDisplay(DEFAULT_ROUTING_DISPLAY, { depth: 'credentials' });
    expect(routingGroupOpen(group, display)).toBe(true);
    display = changeRoutingDisplay(display, { toggle: group });
    expect(routingGroupOpen(group, display)).toBe(false);
    expect(JSON.stringify(display)).not.toContain('shared-model');
    expect(JSON.stringify(display)).not.toContain('credential-');

    const cached = new Map<string, string>();
    const storage = {
      get length() {
        return cached.size;
      },
      key: (index: number) => [...cached.keys()][index] || null,
      getItem: (key: string) => cached.get(key) ?? null,
      setItem: (key: string, value: string) => cached.set(key, value),
      removeItem: (key: string) => cached.delete(key),
      clear: () => cached.clear(),
    } as Storage;
    const preferences = new UsagePreferences(() => storage);
    let saved: Record<string, string> = {};
    await preferences.initialize({
      load: async () => ({}),
      save: async (values) => {
        saved = values;
      },
    });
    preferences.setItem('cpa-gui.usage-routing-display.v1', JSON.stringify(display));
    await preferences.flush();
    expect(parseRoutingDisplay(saved['cpa-gui.usage-routing-display.v1'])).toEqual(display);
    expect(projectRoutingGroups(groupRoutingTargets(buildLiveRouting([record('one')], [], now).targets), DEFAULT_ROUTING_DISPLAY).rows).toHaveLength(1);
  });

  it('orders records deterministically and never leaks raw failure bodies or secret tokens into RoutingSnapshot', () => {
    const old = record('10', {
      request_id: 'private@email.test/token=secret',
      alias: 'requested-model',
      failed: true,
      failure_status: 429,
      failure_body: 'authorization: Bearer raw-secret',
    });
    const newest = record('11', { client_agent: 'codex', timestamp: new Date(now - 500).toISOString() });
    const tied = record('12', { timestamp: newest.timestamp });
    expect(orderedRoutingRecords([old, newest, tied])[0]).toBe(tied);
    expect(resolveRoutingFocus(LATEST_ROUTING_FOCUS, [old, newest]).record).toBe(newest);
    expect(routingRecordForNode([old, newest], { agentId: 'agent:codex' })).toBe(newest);
    expect(routingRecordForNode([old, newest], { targetIds: [routingDestinationId(old)] })).toBe(old);

    const html = render(<RoutingSnapshot view={buildLiveRouting([old, newest], [], now)} packets={[]} now={now} />);
    expect(html).toContain('requested-model');
    expect(html).toContain('<b>2</b> req/min');
    expect(html).toContain('1 failed');
    for (const secret of ['raw-secret', 'private@email.test', 'token=secret']) {
      expect(html).not.toContain(secret);
    }
  });

  it('uses RoutingPanel on the live-routing tab and localizes all liveRouting labels in every locale', () => {
    const source = readFileSync(new URL('../src/pages/UsageRecordsPage.tsx', import.meta.url), 'utf8');
    const live = source.match(/\{activeTab === 'live-routing' \? [\s\S]*? : null\}/)?.[0] ?? '';
    expect(live).not.toContain('UsageStatGrid');
    expect(live).toContain('<RoutingPanel');
    for (const locale of supportedLocales) {
      for (const key of [
        'ui.liveRouting.liveBadge',
        'ui.liveRouting.rate',
        'ui.liveRouting.clientsAria',
        'ui.liveRouting.modelsAria',
        'ui.liveRouting.targetsAria',
        'ui.liveRouting.emptyTitle',
        'ui.liveRouting.emptyHint',
        'ui.liveRouting.failedShort',
        'ui.liveRouting.quotaExceeded',
        'ui.liveRouting.rateLimited',
        'ui.liveRouting.resting',
        'ui.liveRouting.backIn',
        'ui.liveRouting.backAt',
        'ui.liveRouting.unitS',
        'ui.liveRouting.unitMin',
        'ui.liveRouting.unitH',
      ] as const) {
        expect(translate(locale, key, { count: 2, cause: 'Rate limited', value: 15, unit: 's', time: '12:30' })).not.toBe(key);
        expect(translate(locale, key, { count: 2, cause: 'Rate limited', value: 15, unit: 's', time: '12:30' }).length).toBeGreaterThan(0);
      }
    }
  });
});
