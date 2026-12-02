import {
  DEFAULT_RANKING_SYNC_INTERVAL_SECONDS,
  MAX_RANKING_SYNC_INTERVAL_SECONDS,
  MIN_RANKING_SYNC_INTERVAL_SECONDS,
  type RankingBoard,
  type RankingCompleteOutcome,
  type RankingLeaderboardEntry,
  type RankingLeaderboardResponse,
  type RankingPeriod,
  type RankingPreviewSnapshot,
  type RankingStatus,
  type RankingSyncResult,
} from '../types/ranking';
import type { BrowserMockScenario } from './browserMockRuntime';

function utcDayOffset(daysAgo: number): string {
  const d = new Date(Date.now() - daysAgo * 86_400_000);
  return d.toISOString().slice(0, 10);
}

const AVATAR_THEMES: readonly [string, string, string][] = [
  ['#6366f1', '#38bdf8', 'A'],
  ['#0ea5e9', '#14b8a6', 'K'],
  ['#f59e0b', '#f97316', 'S'],
  ['#8b5cf6', '#ec4899', 'N'],
  ['#2563eb', '#06b6d4', 'E'],
  ['#10b981', '#059669', 'V'],
  ['#ef4444', '#f97316', 'F'],
  ['#06b6d4', '#3b82f6', 'L'],
  ['#d946ef', '#8b5cf6', 'Q'],
  ['#14b8a6', '#22c55e', 'P'],
  ['#f97316', '#eab308', 'C'],
  ['#3b82f6', '#6366f1', 'H'],
  ['#ec4899', '#f43f5e', 'M'],
  ['#64748b', '#334155', 'R'],
  ['#0284c7', '#4f46e5', 'Z'],
];

function makeMockAvatarDataUrl(id: string): string {
  let num = Number.parseInt(id, 10);
  if (!Number.isFinite(num) || num < 1) {
    num = 1;
    for (let i = 0; i < id.length; i += 1) {
      num += id.charCodeAt(i);
    }
  }
  const [c1, c2, glyph] = AVATAR_THEMES[(num - 1) % AVATAR_THEMES.length];
  const svg = [
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">`,
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">`,
    `<stop offset="0%" stop-color="${c1}"/><stop offset="100%" stop-color="${c2}"/>`,
    `</linearGradient></defs>`,
    `<rect width="64" height="64" rx="32" fill="url(#g)"/>`,
    `<circle cx="48" cy="16" r="14" fill="#ffffff" fill-opacity="0.16"/>`,
    `<circle cx="14" cy="52" r="10" fill="#ffffff" fill-opacity="0.12"/>`,
    `<text x="32" y="34" text-anchor="middle" dominant-baseline="central" fill="#ffffff" font-family="system-ui,sans-serif" font-size="26" font-weight="700">${glyph}</text>`,
    `</svg>`,
  ].join('');
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

const SAMPLE_ENTRIES: readonly RankingLeaderboardEntry[] = [
  {
    rank: 1,
    client_id: '101',
    display_name: 'aurora-labs',
    avatar_id: '1',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '94.62',
    details: {
      total_tokens: '184250000',
      request_count: '4280',
      success_rate: '99.42',
      cache_read_rate: '68.40',
      ttft_mean_ms: '285.00',
      latency_mean_ms: '1420.00',
    },
  },
  {
    rank: 2,
    client_id: '102',
    display_name: 'kestrel-dev',
    avatar_id: '2',
    avatar_url: null,
    reporting_clients: ['oh-my-cpa'],
    metric: '91.85',
    details: {
      total_tokens: '156900000',
      request_count: '3810',
      success_rate: '99.18',
      cache_read_rate: '64.20',
      ttft_mean_ms: '310.00',
      latency_mean_ms: '1580.00',
    },
  },
  {
    rank: 3,
    client_id: '103',
    display_name: 'solstice-ai',
    avatar_id: '3',
    avatar_url: null,
    reporting_clients: ['keeper'],
    metric: '89.74',
    details: {
      total_tokens: '132400000',
      request_count: '3150',
      success_rate: '98.76',
      cache_read_rate: '59.90',
      ttft_mean_ms: '355.00',
      latency_mean_ms: '1750.00',
    },
  },
  {
    rank: 4,
    client_id: '104',
    display_name: 'nebula-cache',
    avatar_id: '4',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '87.92',
    details: {
      total_tokens: '98600000',
      request_count: '2490',
      success_rate: '99.05',
      cache_read_rate: '82.65',
      ttft_mean_ms: '390.00',
      latency_mean_ms: '1640.00',
    },
  },
  {
    rank: 5,
    client_id: '105',
    display_name: 'ecpa-local',
    avatar_id: '5',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '85.40',
    details: {
      total_tokens: '76840000',
      request_count: '1820',
      success_rate: '99.12',
      cache_read_rate: '62.10',
      ttft_mean_ms: '345.00',
      latency_mean_ms: '1540.00',
    },
  },
  {
    rank: 6,
    client_id: '106',
    display_name: 'veritas-ops',
    avatar_id: '6',
    avatar_url: null,
    reporting_clients: ['oh-my-cpa'],
    metric: '84.18',
    details: {
      total_tokens: '68500000',
      request_count: '2140',
      success_rate: '99.91',
      cache_read_rate: '57.30',
      ttft_mean_ms: '420.00',
      latency_mean_ms: '1890.00',
    },
  },
  {
    rank: 7,
    client_id: '107',
    display_name: 'flash-relay',
    avatar_id: '7',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi', 'oh-my-cpa'],
    metric: '82.64',
    details: {
      total_tokens: '61200000',
      request_count: '1960',
      success_rate: '98.54',
      cache_read_rate: '54.80',
      ttft_mean_ms: '198.00',
      latency_mean_ms: '1120.00',
    },
  },
  {
    rank: 8,
    client_id: '108',
    display_name: 'lumen-forge',
    avatar_id: '8',
    avatar_url: null,
    reporting_clients: ['keeper'],
    metric: '80.52',
    details: {
      total_tokens: '54300000',
      request_count: '1640',
      success_rate: '98.90',
      cache_read_rate: '60.45',
      ttft_mean_ms: '378.00',
      latency_mean_ms: '1760.00',
    },
  },
  {
    rank: 9,
    client_id: '109',
    display_name: 'quartz-studio',
    avatar_id: '9',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '78.95',
    details: {
      total_tokens: '47800000',
      request_count: '1490',
      success_rate: '98.35',
      cache_read_rate: '58.20',
      ttft_mean_ms: '412.00',
      latency_mean_ms: '1830.00',
    },
  },
  {
    rank: 10,
    client_id: '110',
    display_name: 'polar-agent',
    avatar_id: '10',
    avatar_url: null,
    reporting_clients: ['oh-my-cpa'],
    metric: '76.40',
    details: {
      total_tokens: '41200000',
      request_count: '1280',
      success_rate: '97.92',
      cache_read_rate: '52.10',
      ttft_mean_ms: '445.00',
      latency_mean_ms: '2010.00',
    },
  },
  {
    rank: 11,
    client_id: '111',
    display_name: 'cobalt-mesh',
    avatar_id: '11',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '74.15',
    details: {
      total_tokens: '35900000',
      request_count: '1110',
      success_rate: '98.40',
      cache_read_rate: '49.60',
      ttft_mean_ms: '468.00',
      latency_mean_ms: '2150.00',
    },
  },
  {
    rank: 12,
    client_id: '112',
    display_name: 'harbor-cli',
    avatar_id: '12',
    avatar_url: null,
    reporting_clients: ['keeper'],
    metric: '71.88',
    details: {
      total_tokens: '29400000',
      request_count: '940',
      success_rate: '97.65',
      cache_read_rate: '46.80',
      ttft_mean_ms: '495.00',
      latency_mean_ms: '2290.00',
    },
  },
  {
    rank: 13,
    client_id: '113',
    display_name: 'meridian-dev',
    avatar_id: '13',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '69.24',
    details: {
      total_tokens: '24100000',
      request_count: '780',
      success_rate: '98.12',
      cache_read_rate: '51.40',
      ttft_mean_ms: '520.00',
      latency_mean_ms: '2340.00',
    },
  },
  {
    rank: 14,
    client_id: '114',
    display_name: 'ridge-runner',
    avatar_id: '14',
    avatar_url: null,
    reporting_clients: ['oh-my-cpa'],
    metric: '66.70',
    details: {
      total_tokens: '19800000',
      request_count: '650',
      success_rate: '97.30',
      cache_read_rate: '44.20',
      ttft_mean_ms: '560.00',
      latency_mean_ms: '2480.00',
    },
  },
  {
    rank: 15,
    client_id: '115',
    display_name: 'zenith-proxy',
    avatar_id: '15',
    avatar_url: null,
    reporting_clients: ['easy-cliproxyapi'],
    metric: '63.95',
    details: {
      total_tokens: '15600000',
      request_count: '520',
      success_rate: '96.95',
      cache_read_rate: '41.50',
      ttft_mean_ms: '590.00',
      latency_mean_ms: '2620.00',
    },
  },
];

export function createRankingMock(scenario: BrowserMockScenario) {
  const today = utcDayOffset(0);
  const yesterday = utcDayOffset(1);
  let status: RankingStatus = {
    service_url: 'https://ranking.router-for.ai',
    is_default_service: true,
    participation_state: scenario === 'running' ? 'paused' : 'not_joined',
    reporting_enabled: false,
    has_credential: scenario === 'running',
    client_id: scenario === 'running' ? '105' : '',
    display_name: scenario === 'running' ? 'ecpa-local' : '',
    avatar_id: scenario === 'running' ? '5' : '',
    avatar_url: '',
    bound_server_id: scenario === 'running' ? '550e8400-e29b-41d4-a716-446655440000' : '',
    cpa_server_id: '550e8400-e29b-41d4-a716-446655440000',
    cpa_server_id_checked: true,
    server_id_matched: true,
    usage_ingest_active: scenario !== 'stopped',
    pending_oauth: null,
    last_sync_at_ms: scenario === 'running' ? Date.now() - 180_000 : null,
    today: {
      utc_day: today,
      status: scenario === 'running' ? 'synced' : 'idle',
      committed_revision: scenario === 'running' ? 3 : 0,
      committed_requests: scenario === 'running' ? 420 : 0,
      committed_tokens: scenario === 'running' ? 18_400_000 : 0,
      committed_models: scenario === 'running' ? 4 : 0,
      committed_at_ms: scenario === 'running' ? Date.now() - 180_000 : null,
      has_pending: false,
      local_requests: 420,
      local_tokens: 18_400_000,
      local_models: 4,
      local_source: 'usage_events',
      pending_inbox_count: 0,
      has_ingest_gap: false,
      consecutive_failures: 0,
    },
    yesterday: {
      utc_day: yesterday,
      status: scenario === 'running' ? 'synced' : 'idle',
      committed_revision: scenario === 'running' ? 2 : 0,
      committed_requests: scenario === 'running' ? 890 : 0,
      committed_tokens: scenario === 'running' ? 36_200_000 : 0,
      committed_models: scenario === 'running' ? 5 : 0,
      committed_at_ms: scenario === 'running' ? Date.now() - 86_400_000 : null,
      has_pending: false,
      local_requests: 890,
      local_tokens: 36_200_000,
      local_models: 5,
      local_source: 'usage_events',
      pending_inbox_count: 0,
      has_ingest_gap: false,
      consecutive_failures: 0,
    },
    sync_interval_seconds: 120,
    config_revision: 1,
  };

  let completePollCount = 0;

  const projectForBoard = (board: RankingBoard): RankingLeaderboardEntry[] => {
    if (scenario === 'empty') return [];
    const mapped = SAMPLE_ENTRIES.map((entry) => {
      const d = entry.details!;
      if (board === 'overall') return { ...entry };
      if (board === 'usage') return { ...entry, metric: d.total_tokens, details: null };
      if (board === 'cache') return { ...entry, metric: d.cache_read_rate ?? '0.00', details: null };
      if (board === 'success') return { ...entry, metric: d.success_rate, details: null };
      return { ...entry, metric: d.ttft_mean_ms ?? '300', details: null };
    });

    if (board === 'usage') {
      mapped.sort((a, b) => Number(BigInt(b.metric) - BigInt(a.metric)));
    } else if (board === 'cache' || board === 'success') {
      mapped.sort((a, b) => Number.parseFloat(b.metric) - Number.parseFloat(a.metric));
    } else if (board === 'ttft') {
      mapped.sort((a, b) => Number.parseFloat(a.metric) - Number.parseFloat(b.metric));
    }

    return mapped.map((entry, idx) => ({ ...entry, rank: idx + 1 }));
  };

  return {
    getStatus: (): RankingStatus => structuredClone(status),
    getAvatar: (avatarId?: string, githubAvatarUrl?: string): { data_url: string } => {
      const key = avatarId?.trim() || githubAvatarUrl?.trim() || '';
      return { data_url: key ? makeMockAvatarDataUrl(key) : '' };
    },
    getLeaderboard: (board: RankingBoard, period: RankingPeriod): RankingLeaderboardResponse => {
      const entries = projectForBoard(board);
      const myClientId = status.client_id || undefined;
      const myEntry = myClientId ? entries.find((e) => e.client_id === myClientId) ?? null : null;
      return {
        board,
        period,
        start: period === 'yesterday' ? yesterday : today,
        end: period === 'all' ? null : utcDayOffset(-1),
        generated_at: new Date().toISOString(),
        my_client_id: myClientId,
        my_entry: myEntry,
        entries,
        total_entries: entries.length,
      };
    },
    getPreview: (day: 'today' | 'yesterday'): RankingPreviewSnapshot => ({
      utc_day: day === 'yesterday' ? yesterday : today,
      schema_version: 1,
      reporting_client: 'easy-cliproxyapi',
      source: 'usage_events',
      is_detail_retained: true,
      pending_inbox_count: 0,
      has_ingest_gap: false,
      total_requests: scenario === 'empty' ? 0 : 420,
      total_tokens: scenario === 'empty' ? 0 : 18_400_000,
      model_count: scenario === 'empty' ? 0 : 2,
      items: scenario === 'empty' ? [] : [
        {
          model: 'claude-sonnet-4-5',
          total_tokens: '12400000',
          input_tokens: '9200000',
          output_tokens: '3200000',
          cache_read_tokens: '6100000',
          cache_write_tokens: '420000',
          reasoning_tokens: '580000',
          request_count: '280',
          success_count: '278',
          ttft_avg_ms: 310,
          ttft_samples: '278',
          latency_avg_ms: 1480,
          latency_samples: '278',
        },
        {
          model: 'gpt-5',
          total_tokens: '6000000',
          input_tokens: '4200000',
          output_tokens: '1800000',
          cache_read_tokens: '2100000',
          cache_write_tokens: '0',
          reasoning_tokens: '420000',
          request_count: '140',
          success_count: '139',
          ttft_avg_ms: 420,
          ttft_samples: '139',
          latency_avg_ms: 1710,
          latency_samples: '139',
        },
      ],
    }),
    updateSettings: (reportingEnabled?: boolean, syncIntervalSeconds?: number): RankingStatus => {
      let next = { ...status };
      let changed = false;
      if (typeof syncIntervalSeconds === 'number') {
        if (
          !Number.isInteger(syncIntervalSeconds)
          || syncIntervalSeconds < MIN_RANKING_SYNC_INTERVAL_SECONDS
          || syncIntervalSeconds > MAX_RANKING_SYNC_INTERVAL_SECONDS
        ) {
          throw new Error(JSON.stringify({
            code: 'invalid_parameter',
            message: `sync interval must be between ${MIN_RANKING_SYNC_INTERVAL_SECONDS} and ${MAX_RANKING_SYNC_INTERVAL_SECONDS} seconds`,
          }));
        }
        next.sync_interval_seconds = syncIntervalSeconds;
        changed = true;
      }
      if (typeof reportingEnabled === 'boolean') {
        next.reporting_enabled = reportingEnabled;
        next.participation_state = reportingEnabled ? 'active' : 'paused';
        changed = true;
      }
      if (changed) {
        next.config_revision = status.config_revision + 1;
        status = next;
      }
      return structuredClone(status);
    },
    startRegistration: (): RankingStatus => {
      completePollCount = 0;
      status = {
        ...status,
        participation_state: status.client_id ? status.participation_state : 'pending_oauth',
        has_credential: true,
        pending_oauth: {
          authorize_url: 'https://ranking.router-for.ai/oauth/github?state=mock',
          started_at_ms: Date.now(),
          expires_at_ms: Date.now() + 600_000,
          is_expired: false,
        },
        config_revision: status.config_revision + 1,
      };
      return structuredClone(status);
    },
    completeRegistration: (): RankingCompleteOutcome => {
      completePollCount += 1;
      if (completePollCount < 2) {
        return { outcome: 'pending', retry_after_seconds: 2, status: structuredClone(status) };
      }
      const keepActive = Boolean(status.client_id)
        && status.participation_state === 'active'
        && status.reporting_enabled
        && status.usage_ingest_active;
      status = {
        ...status,
        participation_state: keepActive ? 'active' : 'paused',
        reporting_enabled: keepActive,
        has_credential: true,
        client_id: '105',
        display_name: 'ecpa-local',
        avatar_id: '5',
        bound_server_id: '550e8400-e29b-41d4-a716-446655440000',
        pending_oauth: null,
        config_revision: status.config_revision + 1,
      };
      return { outcome: 'completed', created: true, status: structuredClone(status) };
    },
    cancelPending: (): RankingStatus => {
      status = {
        ...status,
        participation_state: status.client_id ? status.participation_state : 'not_joined',
        pending_oauth: null,
        config_revision: status.config_revision + 1,
      };
      return structuredClone(status);
    },
    syncNow: (): RankingSyncResult => {
      status = {
        ...status,
        last_sync_at_ms: Date.now(),
        today: {
          ...status.today,
          status: 'synced',
          committed_revision: status.today.committed_revision + 1,
          committed_requests: status.today.local_requests,
          committed_tokens: status.today.local_tokens,
          committed_models: status.today.local_models,
          committed_at_ms: Date.now(),
        },
      };
      return {
        synced_days: [today],
        skipped_days: [yesterday],
        failed_days: [],
        status: structuredClone(status),
      };
    },
    withdraw: (): RankingStatus => {
      status = {
        ...status,
        participation_state: 'withdrawn',
        reporting_enabled: false,
        pending_oauth: null,
        config_revision: status.config_revision + 1,
      };
      return structuredClone(status);
    },
    resetLocal: (): RankingStatus => {
      status = {
        ...status,
        participation_state: 'not_joined',
        reporting_enabled: false,
        has_credential: false,
        client_id: '',
        display_name: '',
        avatar_id: '',
        avatar_url: '',
        bound_server_id: '',
        pending_oauth: null,
        last_sync_at_ms: null,
        sync_interval_seconds: DEFAULT_RANKING_SYNC_INTERVAL_SECONDS,
        config_revision: status.config_revision + 1,
      };
      return structuredClone(status);
    },
  };
}
