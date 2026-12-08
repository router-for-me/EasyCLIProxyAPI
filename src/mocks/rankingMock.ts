import {
  DEFAULT_RANKING_SYNC_INTERVAL_SECONDS, MAX_RANKING_SYNC_INTERVAL_SECONDS, MIN_RANKING_SYNC_INTERVAL_SECONDS,
  type RankingBoard, type RankingLeaderboardEntry, type RankingPeriod, type RankingStatus,
} from '../types/ranking';
import type { BrowserMockScenario } from './browserMockRuntime';

const SERVER_ID = '550e8400-e29b-41d4-a716-446655440000';
const utcDayOffset = (daysAgo: number) => new Date(Date.now() - daysAgo * 86_400_000).toISOString().slice(0, 10);

const AVATAR_THEMES: readonly [string, string, string][] = [
  ['#6366f1', '#38bdf8', 'A'], ['#0ea5e9', '#14b8a6', 'K'], ['#f59e0b', '#f97316', 'S'], ['#8b5cf6', '#ec4899', 'N'], ['#2563eb', '#06b6d4', 'E'],
  ['#10b981', '#059669', 'V'], ['#ef4444', '#f97316', 'F'], ['#06b6d4', '#3b82f6', 'L'], ['#d946ef', '#8b5cf6', 'Q'], ['#14b8a6', '#22c55e', 'P'],
  ['#f97316', '#eab308', 'C'], ['#3b82f6', '#6366f1', 'H'], ['#ec4899', '#f43f5e', 'M'], ['#64748b', '#334155', 'R'], ['#0284c7', '#4f46e5', 'Z'],
];

function makeMockAvatarDataUrl(id: string): string {
  let num = Number.parseInt(id, 10);
  if (!Number.isFinite(num) || num < 1) { num = 1; for (let i = 0; i < id.length; i += 1) num += id.charCodeAt(i); }
  const [c1, c2, glyph] = AVATAR_THEMES[(num - 1) % AVATAR_THEMES.length];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="${c1}"/><stop offset="100%" stop-color="${c2}"/></linearGradient></defs><rect width="64" height="64" rx="32" fill="url(#g)"/><circle cx="48" cy="16" r="14" fill="#ffffff" fill-opacity="0.16"/><circle cx="14" cy="52" r="10" fill="#ffffff" fill-opacity="0.12"/><text x="32" y="34" text-anchor="middle" dominant-baseline="central" fill="#ffffff" font-family="system-ui,sans-serif" font-size="26" font-weight="700">${glyph}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

// [displayName, clients, metric, totalTokens, reqCount, successRate, cacheReadRate, ttftMs, latencyMs]
const SAMPLE_ENTRIES: readonly RankingLeaderboardEntry[] = ([
  ['aurora-labs', ['easy-cliproxyapi'], '94.62', '184250000', '4280', '99.42', '68.40', '285.00', '1420.00'],
  ['kestrel-dev', ['oh-my-cpa'], '91.85', '156900000', '3810', '99.18', '64.20', '310.00', '1580.00'],
  ['solstice-ai', ['keeper'], '89.74', '132400000', '3150', '98.76', '59.90', '355.00', '1750.00'],
  ['nebula-cache', ['easy-cliproxyapi'], '87.92', '98600000', '2490', '99.05', '82.65', '390.00', '1640.00'],
  ['ecpa-local', ['easy-cliproxyapi'], '85.40', '76840000', '1820', '99.12', '62.10', '345.00', '1540.00'],
  ['veritas-ops', ['oh-my-cpa'], '84.18', '68500000', '2140', '99.91', '57.30', '420.00', '1890.00'],
  ['flash-relay', ['easy-cliproxyapi', 'oh-my-cpa'], '82.64', '61200000', '1960', '98.54', '54.80', '198.00', '1120.00'],
  ['lumen-forge', ['keeper'], '80.52', '54300000', '1640', '98.90', '60.45', '378.00', '1760.00'],
  ['quartz-studio', ['easy-cliproxyapi'], '78.95', '47800000', '1490', '98.35', '58.20', '412.00', '1830.00'],
  ['polar-agent', ['oh-my-cpa'], '76.40', '41200000', '1280', '97.92', '52.10', '445.00', '2010.00'],
  ['cobalt-mesh', ['easy-cliproxyapi'], '74.15', '35900000', '1110', '98.40', '49.60', '468.00', '2150.00'],
  ['harbor-cli', ['keeper'], '71.88', '29400000', '940', '97.65', '46.80', '495.00', '2290.00'],
  ['meridian-dev', ['easy-cliproxyapi'], '69.24', '24100000', '780', '98.12', '51.40', '520.00', '2340.00'],
  ['ridge-runner', ['oh-my-cpa'], '66.70', '19800000', '650', '97.30', '44.20', '560.00', '2480.00'],
  ['zenith-proxy', ['easy-cliproxyapi'], '63.95', '15600000', '520', '96.95', '41.50', '590.00', '2620.00'],
] as const).map(
  ([display_name, reporting_clients, metric, total_tokens, request_count, success_rate, cache_read_rate, ttft_mean_ms, latency_mean_ms], i) => ({
    rank: i + 1, client_id: String(101 + i), display_name, avatar_id: String(i + 1), avatar_url: null,
    reporting_clients: [...reporting_clients], metric,
    details: { total_tokens, request_count, success_rate, cache_read_rate, ttft_mean_ms, latency_mean_ms },
  }),
);

// [model, total, input, output, cacheRead, cacheWrite, reasoning, reqs, ok, ttftMs, latencyMs]
const PREVIEW_ITEMS = ([
  ['claude-sonnet-4-5', '12400000', '9200000', '3200000', '6100000', '420000', '580000', '280', '278', 310, 1480],
  ['gpt-5', '6000000', '4200000', '1800000', '2100000', '0', '420000', '140', '139', 420, 1710],
] as const).map(
  ([model, total_tokens, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, request_count, success_count, ttft_avg_ms, latency_avg_ms]) => ({
    model, total_tokens, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
    request_count, success_count, ttft_avg_ms, ttft_samples: success_count, latency_avg_ms, latency_samples: success_count,
  }),
);

const str = (v: unknown) => typeof v === 'string' ? v : '';

export function createRankingMock(scenario: BrowserMockScenario) {
  const today = utcDayOffset(0);
  const yesterday = utcDayOffset(1);
  const running = scenario === 'running';
  const makeDay = (utc_day: string, rev: number, reqs: number, tokens: number, models: number, agoMs: number): RankingStatus['today'] => ({
    utc_day, status: running ? 'synced' : 'idle',
    committed_revision: running ? rev : 0, committed_requests: running ? reqs : 0,
    committed_tokens: running ? tokens : 0, committed_models: running ? models : 0,
    committed_at_ms: running ? Date.now() - agoMs : null, has_pending: false,
    local_requests: reqs, local_tokens: tokens, local_models: models,
    local_source: 'usage_events', pending_inbox_count: 0, has_ingest_gap: false, consecutive_failures: 0,
  });

  let status: RankingStatus = {
    service_url: 'https://ranking.router-for.ai', is_default_service: true,
    participation_state: running ? 'paused' : 'not_joined', reporting_enabled: false, has_credential: running,
    client_id: running ? '105' : '', display_name: running ? 'ecpa-local' : '', avatar_id: running ? '5' : '', avatar_url: '',
    bound_server_id: running ? SERVER_ID : '', cpa_server_id: SERVER_ID, cpa_server_id_checked: true, server_id_matched: true,
    usage_ingest_active: scenario !== 'stopped', pending_oauth: null, last_sync_at_ms: running ? Date.now() - 180_000 : null,
    today: makeDay(today, 3, 420, 18_400_000, 4, 180_000), yesterday: makeDay(yesterday, 2, 890, 36_200_000, 5, 86_400_000),
    sync_interval_seconds: 120, config_revision: 1,
  };
  let completePollCount = 0;

  const commit = (patch: Partial<RankingStatus>, bump = true): RankingStatus => {
    status = { ...status, ...patch, ...(bump ? { config_revision: status.config_revision + 1 } : {}) };
    return structuredClone(status);
  };

  const projectForBoard = (board: RankingBoard): RankingLeaderboardEntry[] => {
    if (scenario === 'empty') return [];
    const mapped = SAMPLE_ENTRIES.map((e) => {
      if (board === 'overall') return { ...e };
      const d = e.details!;
      const metric = board === 'usage'
        ? d.total_tokens
        : board === 'cost'
          ? (Number(BigInt(d.total_tokens) / 100_000n) * 0.42).toFixed(2)
          : board === 'cache'
            ? (d.cache_read_rate ?? '0.00')
            : board === 'success'
              ? d.success_rate
              : (d.ttft_mean_ms ?? '300');
      return { ...e, metric, details: null };
    });
    if (board === 'usage') mapped.sort((a, b) => Number(BigInt(b.metric) - BigInt(a.metric)));
    else if (board === 'cost' || board === 'cache' || board === 'success') mapped.sort((a, b) => Number.parseFloat(b.metric) - Number.parseFloat(a.metric));
    else if (board === 'ttft') mapped.sort((a, b) => Number.parseFloat(a.metric) - Number.parseFloat(b.metric));
    return mapped.map((entry, idx) => ({ ...entry, rank: idx + 1 }));
  };

  return {
    handle(command: string, payload: Record<string, unknown>): unknown | undefined {
      switch (command) {
        case 'get_ranking_status': return structuredClone(status);
        case 'get_ranking_avatar': {
          const key = str(payload.avatarId).trim() || str(payload.githubAvatarUrl).trim();
          return { data_url: key ? makeMockAvatarDataUrl(key) : '' };
        }
        case 'get_ranking_leaderboard': {
          const board = (str(payload.board) || 'overall') as RankingBoard;
          const period = (str(payload.period) || 'today') as RankingPeriod;
          const entries = projectForBoard(board);
          const myClientId = status.client_id || undefined;
          return {
            board, period, start: period === 'yesterday' ? yesterday : today, end: period === 'all' ? null : utcDayOffset(-1),
            generated_at: new Date().toISOString(), my_client_id: myClientId,
            my_entry: myClientId ? entries.find((e) => e.client_id === myClientId) ?? null : null,
            entries, total_entries: entries.length,
          };
        }
        case 'get_ranking_preview':
          return {
            utc_day: str(payload.day) === 'yesterday' ? yesterday : today, schema_version: 1, reporting_client: 'easy-cliproxyapi',
            source: 'usage_events', is_detail_retained: true, pending_inbox_count: 0, has_ingest_gap: false,
            total_requests: scenario === 'empty' ? 0 : 420, total_tokens: scenario === 'empty' ? 0 : 18_400_000,
            model_count: scenario === 'empty' ? 0 : 2, items: scenario === 'empty' ? [] : structuredClone(PREVIEW_ITEMS),
          };
        case 'update_ranking_settings': {
          const patch: Partial<RankingStatus> = {};
          let changed = false;
          if (typeof payload.syncIntervalSeconds === 'number') {
            const s = payload.syncIntervalSeconds;
            if (!Number.isInteger(s) || s < MIN_RANKING_SYNC_INTERVAL_SECONDS || s > MAX_RANKING_SYNC_INTERVAL_SECONDS) {
              throw new Error(JSON.stringify({ code: 'invalid_parameter', message: `sync interval must be between ${MIN_RANKING_SYNC_INTERVAL_SECONDS} and ${MAX_RANKING_SYNC_INTERVAL_SECONDS} seconds` }));
            }
            patch.sync_interval_seconds = s; changed = true;
          }
          if (typeof payload.reportingEnabled === 'boolean') {
            patch.reporting_enabled = payload.reportingEnabled;
            patch.participation_state = payload.reportingEnabled ? 'active' : 'paused';
            changed = true;
          }
          return changed ? commit(patch) : structuredClone(status);
        }
        case 'start_ranking_registration': {
          completePollCount = 0;
          const now = Date.now();
          return commit({
            participation_state: status.client_id ? status.participation_state : 'pending_oauth', has_credential: true,
            pending_oauth: { authorize_url: 'https://ranking.router-for.ai/oauth/github?state=mock', started_at_ms: now, expires_at_ms: now + 600_000, is_expired: false },
          });
        }
        case 'complete_ranking_registration': {
          if (++completePollCount < 2) return { outcome: 'pending', retry_after_seconds: 2, status: structuredClone(status) };
          const keepActive = Boolean(status.client_id) && status.participation_state === 'active' && status.reporting_enabled && status.usage_ingest_active;
          return {
            outcome: 'completed', created: true,
            status: commit({
              participation_state: keepActive ? 'active' : 'paused', reporting_enabled: keepActive, has_credential: true,
              client_id: '105', display_name: 'ecpa-local', avatar_id: '5', bound_server_id: SERVER_ID, pending_oauth: null,
            }),
          };
        }
        case 'cancel_ranking_pending_registration':
          return commit({ participation_state: status.client_id ? status.participation_state : 'not_joined', pending_oauth: null });
        case 'sync_ranking_now': {
          const now = Date.now();
          return {
            synced_days: [today], skipped_days: [yesterday], failed_days: [],
            status: commit({
              last_sync_at_ms: now,
              today: {
                ...status.today, status: 'synced', committed_revision: status.today.committed_revision + 1,
                committed_requests: status.today.local_requests, committed_tokens: status.today.local_tokens,
                committed_models: status.today.local_models, committed_at_ms: now,
              },
            }, false),
          };
        }
        case 'withdraw_ranking':
          return commit({ participation_state: 'withdrawn', reporting_enabled: false, pending_oauth: null });
        case 'reset_ranking_local':
          return commit({
            participation_state: 'not_joined', reporting_enabled: false, has_credential: false,
            client_id: '', display_name: '', avatar_id: '', avatar_url: '', bound_server_id: '',
            pending_oauth: null, last_sync_at_ms: null, sync_interval_seconds: DEFAULT_RANKING_SYNC_INTERVAL_SECONDS,
          });
        default: return undefined;
      }
    },
  };
}
