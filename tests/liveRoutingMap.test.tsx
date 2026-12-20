import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, translate } from '../src/i18n';
import { cooldownUntilText } from '../src/components/routing/CooldownLabel';
import { RoutingMap } from '../src/components/routing/RoutingMap';
import { RoutingMapSkeleton } from '../src/components/routing/RoutingMapSkeleton';
import {
  COMPACT_MAP_WIDTH,
  computeRoutingLayout,
  laneBetween,
  routingMetrics,
  spreadColumn,
} from '../src/components/routing/routingLayout';
import { cubicLengthOf } from '../src/components/routing/routingPackets';
import { reconcilePresence } from '../src/components/routing/usePresence';
import {
  buildLiveRouting,
  buildRoutingTopology,
  edgeIdOf,
  formatRoutingCooldownShort,
  groupRoutingRoutes,
  MAX_DRAWN_PER_STAGE,
  routingActiveCooldown,
  routingClientId,
  routingCooldowns,
  routingCredentials,
  routingModelId,
  routingTargetId,
  topologyFromLiveView,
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

const lanesSvg = (html: string) => html.match(/<svg class="live-routing-lanes"[^>]*>([\s\S]*?)<\/svg>/)?.[1] ?? '';
const encoded = (value: string) =>
  value.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll("'", '&#x27;');

describe('live route map (client, model and credential topology)', () => {
  it('draws three columns (client, model, credential) with neutral S-curve lanes and no gateway hub', () => {
    const records = [
      request('r1', { client_agent: 'claude-code', model: 'claude-sonnet-4-6', provider: 'claude', auth_index: 'auth-c' }),
      request('r2', { client_agent: 'codex', alias: 'fast', model: 'gpt-5-mini', provider: 'openai', auth_index: 'auth-1' }),
    ];
    const html = render(buildLiveRouting(records, [], now));
    expect(html).toContain('data-testid="routing-map"');
    expect(html).not.toContain('data-testid="routing-gateway"');
    expect(html).toContain(`data-node="${encoded(routingClientId(records[0]))}"`);
    expect(html).toContain(`data-node="${encoded(routingClientId(records[1]))}"`);
    expect(html).toContain(`data-node="${encoded(routingModelId(records[0]))}"`);
    expect(html).toContain(`data-node="${encoded(routingModelId(records[1]))}"`);
    expect(html).toContain(`data-node="${encoded(routingTargetId(records[0]))}"`);
    expect(html).toContain(`data-node="${encoded(routingTargetId(records[1]))}"`);
    expect(html).toContain('Claude Code');
    expect(html).toContain('Codex');
    expect(html).toContain('fast');
    expect(html).toContain('gpt-5-mini');
    expect(html).toContain('1 req/min');
    expect(lanesSvg(html)).not.toMatch(/<(text|tspan|title|foreignObject)\b/);
    expect(lanesSvg(html)).toMatch(/d="M [\d.]+ [\d.]+ C /);
  });

  it('states refusals and cooldowns on credentials only, never repeating them on clients or models', () => {
    const failedReq = request('f1', {
      client_agent: 'codex',
      model: 'gpt-5',
      auth_index: 'auth-fail',
      source_display: 'Backup key',
      failed: true,
    });
    const okReq = request('ok1', {
      client_agent: 'claude-code',
      model: 'gpt-5',
      auth_index: 'auth-ok',
      source_display: 'Primary key',
      failed: false,
    });
    const html = render(buildLiveRouting([failedReq, okReq], [], now));
    const nodeMatches = [...html.matchAll(/<div[^>]*data-testid="routing-(client|model|target)"[^>]*>[\s\S]*?<\/div>/g)];
    const failingNodes = nodeMatches.filter((match) => match[0].includes('failed'));
    expect(failingNodes).toHaveLength(1);
    expect(failingNodes[0][1]).toBe('target');
    expect(failingNodes[0][0]).toContain('auth:auth-fail');
    // Lanes stay neutral without dashed error classes.
    expect(lanesSvg(html)).not.toContain('live-routing-edge-failing');

    const cooldowns = routingCooldowns(
      {
        files: [
          {
            auth_index: 'auth-ok',
            name: 'Primary key',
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
    const coolingHtml = render(buildLiveRouting([okReq], cooldowns, now));
    expect(coolingHtml).toContain('live-routing-node-resting');
    expect(coolingHtml).toContain('Quota exceeded, back in 45 s');
    expect(routingActiveCooldown(cooldowns[0], now)?.cause).toBe('quota');
  });

  it('releases the credential while a longer cooldown stays on just one model route', () => {
    const payload = { files: [{
      auth_index: 'main', name: 'Main', provider: 'openai',
      cooldowns: [
        { scope: 'credential', reason: 'quota', retry_at: new Date(now + 5_000).toISOString(), remaining_seconds: 5 },
        { scope: 'model', model_key: 'model-a', reason: 'not_found', retry_at: new Date(now + 90_000).toISOString(), remaining_seconds: 90 },
      ],
    }] };
    const records = [
      request('a', { alias: 'fast' }),
      request('again', { alias: 'fast' }),
      request('backup', { alias: 'fast', auth_index: 'backup' }),
      request('b', { model: 'model-b' }),
    ];
    const cooldowns = routingCooldowns(payload, now);
    const viewAt = (time: number) => buildLiveRouting(records, cooldowns, time, routingCredentials(payload));
    expect(render(viewAt(now))).toContain('Quota exceeded, back in 5 s');
    const later = now + 5_000;
    const released = viewAt(later);
    expect(released.metrics).toMatchObject({ ready: 1, cooling: 0 });
    expect(released.targets.every((target) => !target.cooldown)).toBe(true);
    const html = renderToStaticMarkup(<I18nProvider><RoutingMap view={released} packets={[]} now={later} /></I18nProvider>);
    expect(html).not.toContain('live-routing-node-resting');
    expect(html.match(/1 cooling/g)).toHaveLength(1);
    const topology = topologyFromLiveView(released, later);
    expect(topology.models.find((node) => node.name === 'fast')?.coolingRoutes?.size).toBe(1);
    expect(topology.models.find((node) => node.name === 'model-b')).toBeDefined();
    expect(topology.models.find((node) => node.name === 'model-b')?.coolingRoutes).toBeUndefined();
    const backupOnly = buildRoutingTopology([records[2]], cooldowns, later);
    expect(backupOnly.models[0].coolingRoutes).toBeUndefined();
    const expired = buildRoutingTopology([request('fresh', { timestamp: new Date(now + 89_000).toISOString() })], cooldowns, now + 90_000);
    expect(expired.models[0].coolingRoutes).toBeUndefined();
    expect(buildLiveRouting([], cooldowns, later, routingCredentials(payload)).targets).toHaveLength(0);
    expect(buildRoutingTopology(records, cooldowns, later).targets.every((target) => !target.cooldown)).toBe(true);
  });

  it('keeps links intact when a model alias contains special characters like >', () => {
    const topology = buildRoutingTopology(
      [request('special', { alias: 'chat>preview', client_agent: 'codex', auth_index: 'auth-1' })],
      [],
      now,
    );
    expect(topology.edges.map((edge) => [edge.from, edge.to]).sort()).toEqual([
      ['client:codex', 'model:chat>preview'],
      ['model:chat>preview', 'auth:auth-1'],
    ]);
    expect(topology.edges.map((edge) => edge.id)).toContain(edgeIdOf('client:codex', 'model:chat>preview'));
  });

  it('orders columns via barycentre to minimize crossings without reshuffling as traffic grows', () => {
    const records = [
      request('1', { client_agent: 'claude-code', model: 'zeta', auth_index: 'auth-z' }),
      request('2', { client_agent: 'codex', model: 'alpha', auth_index: 'auth-a' }),
      request('3', { client_agent: 'codex', model: 'alpha', auth_index: 'auth-a' }),
    ];
    const topology = buildRoutingTopology(records, [], now);
    expect(topology.clients.map((node) => node.id)).toEqual(['client:claude-code', 'client:codex']);
    expect(topology.models.map((node) => node.id)).toEqual(['model:zeta', 'model:alpha']);
    expect(topology.targets.map((node) => node.id)).toEqual(['auth:auth-z', 'auth:auth-a']);

    const busier = buildRoutingTopology(
      [
        ...records,
        request('4', { client_agent: 'claude-code', model: 'zeta', auth_index: 'auth-z' }),
        request('5', { client_agent: 'claude-code', model: 'zeta', auth_index: 'auth-z' }),
        request('6', { client_agent: 'claude-code', model: 'zeta', auth_index: 'auth-z' }),
      ],
      [],
      now,
    );
    expect(busier.models.map((node) => node.id)).toEqual(topology.models.map((node) => node.id));
  });

  it('caps drawn nodes to 4 per stage, pins resting credentials, and omits edges to folded nodes', () => {
    const records: UsageRecord[] = [];
    let seq = 0;
    for (let index = 0; index <= MAX_DRAWN_PER_STAGE; index += 1) {
      for (let call = 0; call <= index; call += 1) {
        records.push(
          request(`r-${++seq}`, {
            model: `model-${index}`,
            auth_index: `busy-${index}`,
            source_display: `Busy ${index}`,
          }),
        );
      }
    }
    records.push(
      request(`r-${++seq}`, {
        model: `model-${MAX_DRAWN_PER_STAGE}`,
        auth_index: 'resting',
        source_display: 'Resting cred',
        failed: true,
        failure_status: 429,
      }),
    );
    const cooldowns = routingCooldowns(
      {
        files: [
          {
            auth_index: 'resting',
            name: 'Resting cred',
            provider: 'openai',
            cooldowns: [
              {
                scope: 'credential',
                reason: 'rate_limit',
                http_status: 429,
                retry_at: new Date(now + 15_000).toISOString(),
                remaining_seconds: 15,
              },
            ],
          },
        ],
      },
      now,
    );

    const topology = buildRoutingTopology(records, cooldowns, now);
    expect(topology.models).toHaveLength(MAX_DRAWN_PER_STAGE);
    expect(topology.targets).toHaveLength(MAX_DRAWN_PER_STAGE);
    expect(topology.hidden.model).toBe(1);
    expect(topology.models.some((node) => node.id === 'model:model-0')).toBe(false);
    expect(topology.targets.some((node) => node.id === 'auth:resting' && Boolean(node.cooldown))).toBe(true);
    expect(topology.edges.every((edge) => edge.from !== 'model:model-0')).toBe(true);
  });

  it('groups multi-attempt failover requests chronologically and counts requests vs attempts accurately', () => {
    const failAttempt = request('a1', {
      request_id: 'req-failover',
      client_agent: 'codex',
      auth_index: 'cred-1',
      failed: true,
      timestamp: new Date(now - 3000).toISOString(),
    });
    const okAttempt = request('a2', {
      request_id: 'req-failover',
      client_agent: 'codex',
      auth_index: 'cred-2',
      failed: false,
      timestamp: new Date(now - 2000).toISOString(),
    });
    const canceled = request('c1', { request_id: 'req-canceled', canceled: true, failed: true });
    const routes = groupRoutingRoutes([okAttempt, failAttempt, canceled]);
    expect(routes).toHaveLength(1);
    expect(routes[0].clientId).toBe('client:codex');
    expect(routes[0].isRerouted).toBe(true);
    expect(routes[0].isFailed).toBe(false);
    expect(routes[0].attempts.map((item) => item.targetId)).toEqual(['auth:cred-1', 'auth:cred-2']);

    const topology = buildRoutingTopology([okAttempt, failAttempt, canceled], [], now);
    expect(topology.requests).toBe(1);
    expect(topology.attempts).toBe(2);
    expect(topology.clients[0].count).toBe(1);
    expect(topology.models[0].count).toBe(1);
    expect(topology.targets.reduce((sum, node) => sum + node.count, 0)).toBe(2);
  });

  it('keeps fixed plane heights matching empty CSS rules, bends every lane, and never mirrors sides', () => {
    const css = readFileSync(new URL('../src/components/routing/RoutingPanel.css', import.meta.url), 'utf8');
    const emptyWide = css.match(/\.live-routing-quiet\s*\{[^}]*min-height:\s*(\d+)px/);
    const emptyCompact = css.match(
      new RegExp(`@container routingmap \\(width < ${COMPACT_MAP_WIDTH}px\\)\\s*\\{\\s*\\.live-routing-quiet\\s*\\{\\s*min-height:\\s*(\\d+)px`),
    );
    expect(Number(emptyWide?.[1])).toBe(routingMetrics(COMPACT_MAP_WIDTH).planeHeight);
    expect(Number(emptyCompact?.[1])).toBe(routingMetrics(COMPACT_MAP_WIDTH - 1).planeHeight);

    const width = 1200;
    const metrics = routingMetrics(width);
    const range = (prefix: string, count: number) => Array.from({ length: count }, (_, index) => `${prefix}:${index}`);
    const shapes: Array<[number, number, number, Array<[number, number]>, Array<[number, number]>]> = [
      [1, 1, 1, [[0, 0]], [[0, 0]]],
      [2, 2, 2, [[0, 0], [1, 1]], [[0, 0], [0, 1], [1, 1]]],
      [2, 2, 4, [[0, 0], [1, 1]], [[0, 0], [0, 1], [1, 2], [1, 3]]],
      [1, 3, 4, [[0, 0], [0, 1], [0, 2]], [[0, 0], [1, 1], [2, 2], [2, 3]]],
      [4, 4, 4, [[0, 0], [1, 1], [2, 2], [3, 3]], [[0, 0], [1, 1], [2, 2], [3, 3]]],
    ];
    const centres: number[] = [];
    for (const [clients, models, targets, clientLinks, targetLinks] of shapes) {
      const columns = {
        client: range('client', clients),
        model: range('model', models),
        target: range('auth', targets),
      };
      const links = [
        ...clientLinks.map(([from, to]) => [`client:${from}`, `model:${to}`] as const),
        ...targetLinks.map(([from, to]) => [`model:${from}`, `auth:${to}`] as const),
      ];
      const layout = computeRoutingLayout({ width, columns, links });
      const ys = (ids: string[]) => ids.map((id) => layout.get(id)!.y);
      const modelYs = ys(columns.model);
      centres.push((modelYs[0] + modelYs[modelYs.length - 1]) / 2);

      for (const [from, to] of links) {
        expect(Math.abs(layout.get(from)!.y - layout.get(to)!.y)).toBeGreaterThanOrEqual(metrics.pitch / 3);
      }
      for (const col of [ys(columns.client), modelYs, ys(columns.target)]) {
        col.slice(1).forEach((y, index) => expect(y - col[index]).toBeGreaterThanOrEqual(metrics.pitch - 1));
      }
      for (const point of layout.values()) {
        expect(point.y).toBeGreaterThanOrEqual(0);
        expect(point.y + metrics.cardHeight).toBeLessThanOrEqual(metrics.planeHeight);
      }
      if (clients === 2 && models === 2) {
        const clientOffsets = ys(columns.client).map((y, index) => y - modelYs[index]);
        const targetOffsets = ys(columns.target).slice(0, 2).map((y, index) => y - modelYs[index]);
        expect(clientOffsets).not.toEqual(targetOffsets);
      }
    }
    expect(centres.every((centre) => Math.abs(centre - centres[0]) < 1)).toBe(true);

    const single = computeRoutingLayout({
      width,
      columns: { client: ['c'], model: ['m'], target: ['t'] },
      links: [['c', 'm'], ['m', 't']],
    });
    const curve = laneBetween(single.get('c')!, single.get('m')!, metrics);
    expect(curve).toMatch(/^M [\d.]+ [\d.]+ C /);
    const length = cubicLengthOf(curve)!;
    const dx = single.get('m')!.x - (single.get('c')!.x + metrics.cardWidth);
    const dy = single.get('m')!.y - single.get('c')!.y;
    expect(length).toBeGreaterThanOrEqual(Math.hypot(dx, dy));
    expect(spreadColumn([10, 12], 50, 20, 200)).toEqual([20, 70]);
  });

  it('keeps exiting presence entries in place, formats short cooldown units, and retains reduced-motion CSS', () => {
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

    const css = readFileSync(new URL('../src/components/routing/RoutingPanel.css', import.meta.url), 'utf8');
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)[\s\S]*?\.live-routing-packet\s*\{\s*display: none;/);
    expect(css).toContain('@container routingmap (width < 480px)');
  });

  it('renders the topology loading skeleton, unknown client fallback, and static clock-time cooldown readout', () => {
    const skeletonHtml = renderToStaticMarkup(
      <I18nProvider>
        <RoutingMapSkeleton />
      </I18nProvider>,
    );
    expect(skeletonHtml).toContain('data-testid="routing-skeleton"');
    expect(skeletonHtml).toContain('height:320px');
    expect(skeletonHtml.match(/live-routing-node-skeleton/g)).toHaveLength(8);
    expect(skeletonHtml.match(/live-routing-lane-placeholder/g)).toHaveLength(7);

    const unknownHtml = render(buildLiveRouting([request('anon', { client_agent: null })], [], now));
    expect(unknownHtml).toContain('data-node="client:unknown"');
    expect(unknownHtml).toContain('Unknown client');

    const [cooldown] = routingCooldowns(
      {
        files: [
          {
            auth_index: 'main',
            name: 'Main',
            provider: 'openai',
            cooldowns: [
              {
                scope: 'credential',
                reason: 'rate_limit',
                http_status: 429,
                retry_at: new Date(now + 120_000).toISOString(),
                remaining_seconds: 120,
              },
            ],
          },
        ],
      },
      now,
    );
    const until = cooldownUntilText(
      (key, params) => translate('en', key, params),
      cooldown,
      now,
    );
    expect(until).toMatch(/^Rate limited, back at \d{2}:\d{2}$/);
    expect(until).not.toMatch(/back in/);
  });
});
