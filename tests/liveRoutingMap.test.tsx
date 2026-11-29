import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider } from '../src/i18n';
import appLogo from '../src/assets/logo.jpg';
import { RoutingMap } from '../src/components/routing/RoutingMap';
import { reconcilePresence } from '../src/components/routing/usePresence';
import {
  buildLiveRouting,
  buildRoutingTopology,
  formatRoutingCooldownShort,
  groupRoutingRoutes,
  routingCooldowns,
  routingModelId,
  routingTargetId,
} from '../src/services/usageRouting';
import type { UsageRecord } from '../src/services/usage';

const now = Date.parse('2026-11-19T08:00:00Z');
const request = (id: string, overrides: Partial<UsageRecord> = {}): UsageRecord => ({
  id,
  row_id: id,
  timestamp: new Date(now - 2000).toISOString(),
  latency_ms: 431,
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
  model: 'model-a',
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

const render = (view: ReturnType<typeof buildLiveRouting>, packets: UsageRecord[] = [], paused = false) =>
  renderToStaticMarkup(
    <I18nProvider>
      <RoutingMap view={view} packets={packets} now={now} paused={paused} />
    </I18nProvider>,
  );

const wires = (html: string) => html.match(/<svg class="live-routing-edges"[^>]*>([\s\S]*?)<\/svg>/)?.[1] ?? '';
const encoded = (value: string) =>
  value.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll("'", '&#x27;');
const pathFor = (html: string, side: 'model' | 'target', id: string) =>
  [...wires(html).matchAll(/<path\b[^>]*>/g)]
    .map((match) => match[0])
    .find((path) => path.includes(`data-${side}="${encoded(id)}"`)) ?? '';

describe('live route map (tile-and-lane topology)', () => {
  it('renders the floating gateway hub with the app mark, concentric orbits, and no caption clutter', () => {
    const html = render(buildLiveRouting([request('logo')], [], now));
    expect(html).toContain('data-testid="routing-gateway"');
    expect(html).toContain('data-route-gateway="true"');
    expect(html).toContain(`<img src="${encoded(appLogo)}" width="34" height="34" alt=""`);
    expect(html).toContain('live-routing-orbits');
    expect(html).not.toContain('>ECPA<');
    expect(wires(html)).not.toMatch(/<(text|tspan|title|foreignObject)\b/);
  });

  it('draws neutral hairline lanes between model tiles, gateway hub, and target credential tiles', () => {
    const records = [request('failed', { failed: true }), request('ok')];
    const html = render(buildLiveRouting(records, [], now));
    expect(wires(html)).not.toMatch(/<(text|tspan|title|foreignObject)\b/);
    expect(html).toContain('data-testid="routing-map"');
    expect(html).toContain(`data-route-model="${encoded(routingModelId(records[0]))}"`);
    expect(html).toContain(`data-route-target="${encoded(routingTargetId(records[0]))}"`);
    expect(html).toContain('2 req · 431 ms');
    expect(html).toContain('1 failed');
    // Partial failures keep solid neutral track; only 100% failed lanes dash.
    expect(pathFor(html, 'model', routingModelId(records[0]))).not.toContain('live-routing-edge-failing');
  });

  it('marks 100%-failing lanes with dashed failing style and cooling targets with resting style + badge', () => {
    const allFailed = [request('f1', { failed: true }), request('f2', { failed: true })];
    const failedHtml = render(buildLiveRouting(allFailed, [], now));
    expect(pathFor(failedHtml, 'model', routingModelId(allFailed[0]))).toContain('live-routing-edge-failing');
    expect(pathFor(failedHtml, 'target', routingTargetId(allFailed[0]))).toContain('live-routing-edge-failing');

    const cooldowns = routingCooldowns(
      {
        files: [
          {
            auth_index: 'main',
            name: 'Main credential',
            provider: 'openai',
            cooldowns: [
              {
                scope: 'credential',
                reason: 'quota',
                retry_at: new Date(now + 45_000).toISOString(),
                remaining_seconds: 45,
              },
            ],
          },
        ],
      },
      now,
    );
    const coolingHtml = render(buildLiveRouting([request('ok')], cooldowns, now));
    expect(pathFor(coolingHtml, 'target', 'auth:main')).toContain('live-routing-edge-resting');
    expect(coolingHtml).toContain('live-routing-node-resting');
    expect(coolingHtml).toContain('Cooling 45s');
  });

  it('shows resting credentials in the target column even when no requests arrived in the window', () => {
    const cooldowns = routingCooldowns(
      {
        files: [
          {
            auth_index: 'idle-cool',
            name: 'codex-backup.json',
            provider: 'codex',
            cooldowns: [
              {
                scope: 'credential',
                reason: 'rate_limit',
                retry_at: new Date(now + 180_000).toISOString(),
                remaining_seconds: 180,
              },
            ],
          },
        ],
      },
      now,
    );
    const html = render(buildLiveRouting([], cooldowns, now));
    expect(html).toContain('data-testid="routing-empty"');
    expect(html).toContain('codex-backup.json');
    expect(html).toContain('Cooling 3m');
    expect(pathFor(html, 'target', 'auth:idle-cool')).toContain('live-routing-edge-resting');
  });

  it('orders drawn models alphabetically for stable layout and folds overflow past 4 rows', () => {
    const records = [
      request('1', { model: 'z-model', auth_index: 't1' }),
      request('2', { model: 'a-model', auth_index: 't2' }),
      request('3', { model: 'm-model', auth_index: 't3' }),
      request('4', { model: 'b-model', auth_index: 't4' }),
      request('5', { model: 'extra-low', timestamp: new Date(now - 9000).toISOString(), auth_index: 't5' }),
      request('6', { model: 'z-model', auth_index: 't1' }),
    ];
    const topology = buildRoutingTopology(records, [], now);
    expect(topology.models.map((item) => item.name)).toEqual(['a-model', 'b-model', 'm-model', 'z-model']);
    expect(topology.hiddenModels).toBe(1);
    expect(topology.hiddenTargets).toBe(1);

    const html = render(buildLiveRouting(records, [], now));
    expect(html).toContain('+1 more models');
    expect(html).toContain('+1 more credentials');
  });

  it('groups multi-attempt failover requests by request_id in chronological order and ignores canceled requests', () => {
    const failAttempt = request('a1', {
      request_id: 'req-failover',
      auth_index: 'cred-1',
      failed: true,
      timestamp: new Date(now - 3000).toISOString(),
    });
    const okAttempt = request('a2', {
      request_id: 'req-failover',
      auth_index: 'cred-2',
      failed: false,
      timestamp: new Date(now - 2000).toISOString(),
    });
    const canceled = request('c1', { request_id: 'req-canceled', canceled: true, failed: true });
    const routes = groupRoutingRoutes([okAttempt, failAttempt, canceled]);
    expect(routes).toHaveLength(1);
    expect(routes[0].isRerouted).toBe(true);
    expect(routes[0].isFailed).toBe(false);
    expect(routes[0].attempts.map((item) => item.targetId)).toEqual(['auth:cred-1', 'auth:cred-2']);
  });

  it('keeps exiting presence entries in their original position and formats short cooldown units', () => {
    const initial = reconcilePresence([], ['a', 'b', 'c'], (x) => x);
    expect(initial.map((e) => e.phase)).toEqual(['entering', 'entering', 'entering']);
    const settled = reconcilePresence(initial, ['a', 'c'], (x) => x);
    expect(settled.map((e) => [e.key, e.phase])).toEqual([
      ['a', 'present'],
      ['b', 'exiting'],
      ['c', 'present'],
    ]);
    expect(formatRoutingCooldownShort(42)).toEqual({ value: 42, unit: 's' });
    expect(formatRoutingCooldownShort(180)).toEqual({ value: 3, unit: 'min' });
    expect(formatRoutingCooldownShort(7200)).toEqual({ value: 2, unit: 'h' });
  });

  it('retains reduced-motion and container-query spine layout rules in RoutingPanel.css', () => {
    const css = readFileSync(new URL('../src/components/routing/RoutingPanel.css', import.meta.url), 'utf8');
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)[\s\S]*?\.live-routing-packet\s*\{\s*display: none;/);
    expect(css).toContain('@container routingmap (max-width: 900px)');
    expect(css).toContain('@container routingmap (max-width: 620px)');
  });
});
