import type {
  AccountGroup, AccountMetaPatch, AccountSummary, AccountSwitchCatalog,
  CpaImportCandidate, CpaImportSelection, GroupAction, PlatformRuntimeStatus, SwitchAccountOptions, SwitchPlatformId,
} from '../services/accountSwitch';

const clone = <T,>(value: T): T => structuredClone(value);
const DAY_MS = 86_400_000;
const DAY_SEC = 86_400;

const SYNC_TARGETS: Record<string, PlatformRuntimeStatus['syncTargets'][number]> = {
  opencode: { id: 'opencode', label: 'OpenCode', installed: true, targetPath: '~/.local/share/opencode/auth.json' },
  openclaw: { id: 'openclaw', label: 'OpenClaw', installed: true, targetPath: '~/.openclaw/agents/main/agent/auth-profiles.json' },
  hermes: { id: 'hermes', label: 'Hermes Agent', installed: false, targetPath: '~/.hermes/auth.json' },
  wsl: { id: 'wsl', label: 'WSL Codex', installed: true, targetPath: '\\\\wsl.localhost\\Ubuntu\\home\\dev\\.codex' },
};
const EMPTY_LOCAL = { detected: false, label: null, email: null, accountId: null, fingerprint: null, matchedAccountId: null };
const directProxy = (configPaths: string[] = []) => ({ mode: 'direct' as const, detail: null, canDecouple: false, configPaths });

type PlatformSpec = [SwitchPlatformId, PlatformRuntimeStatus['category'], string, Partial<Omit<PlatformRuntimeStatus, 'platform' | 'category' | 'displayName' | 'syncTargets'>> & { syncs?: string[] }];
type MetricSpec = [string, string, number, number, string?];
type AccountRow = [
  string, SwitchPlatformId, string, string, string, string[], string | null, string | null, AccountSummary['source'],
  number, number, number | null, number | null, number | null, number, MetricSpec[],
  { email?: string; hasRefreshToken?: boolean; isActive?: boolean }?,
];

export function createAccountSwitchMock() {
  const now = Date.now();
  const nowSec = Math.floor(now / 1000);
  let groups: AccountGroup[] = [
    { id: 'grp-main', name: '主力账号', color: '#3b82f6', order: 0 },
    { id: 'grp-backup', name: '备用池', color: '#10b981', order: 1 },
  ];

  const platforms: PlatformRuntimeStatus[] = ([
    ['codex', 'official-cli', 'Codex', {
      running: true, runningPids: [14820], activeAccountId: 'codex-1', accountCount: 3, supportsOauth: true, supportsCpaImport: true, supportsClientRestart: true, syncs: ['opencode', 'openclaw', 'hermes', 'wsl'],
      proxy: { mode: 'cpa_proxy', detail: 'Codex config.toml routes through CPA reverse proxy (http://127.0.0.1:8317/v1)', canDecouple: true, configPaths: ['~/.codex/config.toml'] },
      localCredential: { detected: true, label: 'local-unimported@openai.test', email: 'local-unimported@openai.test', accountId: 'acct_local_99', fingerprint: 'fp_local_unimported', matchedAccountId: null },
    }],
    ['claude_code', 'official-cli', 'Claude Code', {
      proxy: directProxy(['~/.claude/settings.json']), activeAccountId: 'claude-1', accountCount: 2, supportsOauth: true, supportsCpaImport: true,
      localCredential: { detected: true, label: 'alice.claude@anthropic.test', email: 'alice.claude@anthropic.test', accountId: 'uuid-claude-1', fingerprint: 'fp_claude_1', matchedAccountId: 'claude-1' },
    }],
    ['antigravity', 'official-cli', 'Antigravity', { running: true, runningPids: [22410], activeAccountId: 'agy-1', accountCount: 1, supportsCpaImport: true, supportsClientRestart: true }],
    ['grok', 'official-cli', 'Grok / xAI', { proxy: directProxy(['~/.grok/config.toml']), supportsOauth: true, supportsCpaImport: true, syncs: ['opencode'] }],
    ['kimi', 'official-cli', 'Kimi Code', { proxy: directProxy(['~/.kimi-code/config.toml']), supportsOauth: true, supportsCpaImport: true }],
    ['github_copilot', 'ai-ide', 'GitHub Copilot', { running: true, runningPids: [19300], activeAccountId: 'gh-1', accountCount: 1, supportsOauth: true, supportsClientRestart: true, syncs: ['opencode'] }],
    ['windsurf_devin', 'ai-ide', 'Devin / Windsurf', { activeAccountId: 'devin-1', accountCount: 1, supportsCpaImport: true, supportsClientRestart: true }],
    ['workbuddy', 'ai-ide', 'WorkBuddy', { installed: false, supportsClientRestart: true }],
    ['workbuddy_ai', 'ai-ide', 'WorkBuddy AI', { installed: false, supportsClientRestart: true }],
    ['zcode', 'ai-ide', 'ZCode', { supportsClientRestart: true }],
    ['claude_desktop', 'ai-ide', 'Claude Desktop', { supportsClientRestart: true }],
  ] as PlatformSpec[]).map(([platform, category, displayName, { syncs = [], ...rest }]) => ({
    platform, category, displayName, installed: true, running: false, runningPids: [], proxy: directProxy(),
    activeAccountId: null, localCredential: { ...EMPTY_LOCAL }, accountCount: 0,
    supportsOauth: false, supportsCpaImport: false, supportsClientRestart: false,
    ...rest, syncTargets: syncs.map((id) => ({ ...SYNC_TARGETS[id] })),
  }));

  const accountsByPlatform = Object.fromEntries(platforms.map((p) => [p.platform, [] as AccountSummary[]])) as Record<SwitchPlatformId, AccountSummary[]>;
  const seedRows: AccountRow[] = [
    ['codex-1', 'codex', 'alice.dev@openai.test', 'acct_codex_001', 'Plus', ['work', 'daily'], 'grp-main', '主力开发号', 'local', DAY_MS * 5, 3_600_000, 1_800_000, 7200, DAY_SEC * 18, 600_000, [['5h', '5h Window', 82, 12_000], ['weekly', 'Weekly Window', 64, 320_000]], { isActive: true }],
    ['codex-2', 'codex', 'team-builder@openai.test', 'acct_codex_002', 'Team', ['team'], 'grp-backup', null, 'cpa_import', DAY_MS * 2, 7_200_000, null, 3600, DAY_SEC * 2 + 10_800, 1_200_000, [['5h', '5h Window', 100, 18_000], ['weekly', 'Weekly Window', 95, 420_000]]],
    ['codex-3', 'codex', 'spare.dev@openai.test', 'acct_codex_003', 'Free', ['backup'], 'grp-backup', '低额度测试号', 'json_import', DAY_MS * 8, DAY_MS, DAY_MS * 2, 1800, null, 900_000, [['5h', '5h Window', 28, 5_400], ['weekly', 'Weekly Window', 14, 190_000]]],
    ['claude-1', 'claude_code', 'alice.claude@anthropic.test', 'uuid-claude-1', 'Max 5x', ['prod'], 'grp-main', null, 'oauth', DAY_MS * 3, 3_600_000, 3_600_000, 5400, DAY_SEC * 25, 300_000, [['5h', '5h Session', 74, 9_000], ['7d', '7d All Models', 88, 410_000]], { isActive: true }],
    ['claude-2', 'claude_code', 'backup.claude@anthropic.test', 'uuid-claude-2', 'Pro', ['backup'], 'grp-backup', '高余量备用', 'cpa_import', DAY_MS * 6, 1_800_000, DAY_MS, 7200, DAY_SEC * 5, 600_000, [['5h', '5h Session', 96, 16_000], ['7d', '7d All Models', 92, 510_000]]],
    ['agy-1', 'antigravity', 'builder@google.test', 'proj-agy-01', 'Pro', ['work'], 'grp-main', null, 'cpa_import', DAY_MS, 600_000, 600_000, 3200, DAY_SEC * 20, 600_000, [['gemini-pro', 'Gemini Pro', 91, 14_400]], { isActive: true }],
    ['gh-1', 'github_copilot', 'octocat-dev', 'octocat-dev', 'Pro', ['ide'], 'grp-main', null, 'oauth', DAY_MS * 4, 3_600_000, 3_600_000, null, DAY_SEC * 14, 1_800_000, [['premium_interactions', 'Premium Requests', 78, 864_000, '234 / 300']], { email: 'octocat@github.test', hasRefreshToken: false, isActive: true }],
    ['devin-1', 'windsurf_devin', 'devin.pro@cognition.test', 'devin-user-1', 'Pro', ['ide'], null, null, 'local', DAY_MS, 3_600_000, 3_600_000, null, DAY_SEC * 14, 900_000, [['daily', 'Daily Quota', 85, 40_000], ['weekly', 'Weekly Quota', 60, 250_000]], { hasRefreshToken: false, isActive: true }],
  ];
  for (const [id, platform, label, accountId, plan, tags, groupId, notes, source, createdAgo, updatedAgo, lastUsedAgo, tokenExp, planExp, fetchedAgo, metrics, opts = {}] of seedRows) {
    accountsByPlatform[platform].push({
      id, platform, label, email: opts.email ?? label, accountId, planType: plan, fingerprint: `fp_${id.replace('-', '_')}`,
      tags, groupId, notes, source, createdAt: now - createdAgo, updatedAt: now - updatedAgo,
      lastUsedAt: lastUsedAgo === null ? null : now - lastUsedAgo,
      tokenExpiresAt: tokenExp === null ? null : nowSec + tokenExp, planExpiresAt: planExp === null ? null : nowSec + planExp,
      hasRefreshToken: opts.hasRefreshToken ?? true, isActive: opts.isActive ?? false,
      lastQuota: { fetchedAt: now - fetchedAgo, plan, error: null, metrics: metrics.map(([mid, mlabel, rem, resetSec, detail = null]) => ({ id: mid, label: mlabel, remainingPercent: rem, usedPercent: 100 - rem, resetAt: nowSec + resetSec, detail })) },
    });
  }

  const syncCounts = () => platforms.forEach((p) => { p.accountCount = accountsByPlatform[p.platform].length; });
  const findPlatform = (id: unknown): PlatformRuntimeStatus => {
    const key = String(id ?? 'codex');
    const match = platforms.find((p) => p.platform === key);
    if (!match) throw new Error(`Unsupported platform: ${key}`);
    return match;
  };
  const selectAccounts = (platform: SwitchPlatformId, rawIds: unknown) => {
    const ids = Array.isArray(rawIds) ? new Set((rawIds as string[]).filter(Boolean)) : null;
    return ids?.size ? accountsByPlatform[platform].filter((a) => ids.has(a.id)) : accountsByPlatform[platform];
  };
  const makeImported = (id: string, platform: SwitchPlatformId, label: string, source: AccountSummary['source'], extra: Partial<AccountSummary>): AccountSummary => {
    const ts = Date.now();
    return {
      id, platform, label, email: null, accountId: null, planType: null, fingerprint: `fp_${id}`, tags: [], groupId: null, notes: null,
      source, createdAt: ts, updatedAt: ts, lastUsedAt: null, tokenExpiresAt: Math.floor(ts / 1000) + 3600, hasRefreshToken: true, lastQuota: null, isActive: false, ...extra,
    };
  };
  const mockCpaCandidates: CpaImportCandidate[] = ([
    ['codex-cpa-pool.json', 'codex', 'cpa-imported@openai.test', 'acct_cpa_009', 'fp_cpa_codex_9'],
    ['claude-cpa-pool.json', 'claude_code', 'cpa-claude@anthropic.test', 'uuid_cpa_claude_2', 'fp_cpa_claude_2'],
  ] as const).map(([fileName, platform, email, accountId, fingerprint]) => ({
    fileName, filePath: `C:\\EasyCLIProxyAPI\\oauth\\${fileName}`, platform, label: email, email, accountId, fingerprint, action: 'import', existingAccountId: null,
  }));

  return {
    handle(command: string, payload?: Record<string, unknown>): unknown | undefined {
      if (!command.startsWith('account_switch_')) return undefined;
      syncCounts();
      switch (command) {
        case 'account_switch_get_catalog':
          return { vaultDir: 'C:\\EasyCLIProxyAPI\\account-switch', platforms: clone(platforms), groups: clone(groups) } satisfies AccountSwitchCatalog;
        case 'account_switch_list_accounts': {
          const s = findPlatform(payload?.platform);
          return { platform: s.platform, status: clone(s), accounts: clone(accountsByPlatform[s.platform]), groups: clone(groups) };
        }
        case 'account_switch_inspect_platform': return clone(findPlatform(payload?.platform));
        case 'account_switch_decouple_proxy': {
          const s = findPlatform(payload?.platform);
          const changed = s.proxy.mode !== 'direct';
          s.proxy = directProxy(s.proxy.configPaths);
          return { platform: s.platform, changed, message: `${s.displayName} has been switched back to official direct mode`, status: clone(s) };
        }
        case 'account_switch_import_local': {
          const s = findPlatform(payload?.platform);
          const id = `${s.platform}-local-${Date.now()}`;
          const created = makeImported(id, s.platform, s.localCredential.label ?? `${s.displayName} Local`, 'local', {
            email: s.localCredential.email, accountId: s.localCredential.accountId, planType: 'Pro', fingerprint: s.localCredential.fingerprint ?? `fp_${id}`,
          });
          accountsByPlatform[s.platform].unshift(created);
          s.localCredential.matchedAccountId = id;
          syncCounts();
          return clone(created);
        }
        case 'account_switch_preview_cpa_oauth':
          return clone(payload?.platform ? mockCpaCandidates.filter((i) => i.platform === String(payload.platform)) : mockCpaCandidates);
        case 'account_switch_import_cpa_oauth': {
          const added = ((payload?.entries as CpaImportSelection[]) ?? []).map((entry, idx) => {
            const c = mockCpaCandidates.find((i) => i.filePath === entry.filePath);
            const platform = (entry.platform ?? c?.platform ?? 'codex') as SwitchPlatformId;
            const id = `${platform}-cpa-${Date.now()}-${idx}`;
            const acc = makeImported(id, platform, c?.label ?? entry.fileName ?? 'CPA Account', 'cpa_import', {
              email: c?.email ?? null, accountId: c?.accountId ?? null, planType: 'Plus', fingerprint: c?.fingerprint ?? `fp_${id}`, tags: ['cpa'],
            });
            accountsByPlatform[platform].push(acc);
            return acc;
          });
          syncCounts();
          return { imported: added.length, updated: 0, skipped: 0, errors: [], accounts: clone(added) };
        }
        case 'account_switch_import_json': {
          const s = findPlatform(payload?.platform);
          const raw = JSON.parse(String(payload?.payload ?? '{}')) as Record<string, unknown>;
          const acc = makeImported(`${s.platform}-json-${Date.now()}`, s.platform, String(raw.email ?? raw.label ?? `${s.displayName} JSON`), 'json_import', {
            email: typeof raw.email === 'string' ? raw.email : null, accountId: typeof raw.account_id === 'string' ? raw.account_id : null,
            tokenExpiresAt: null, hasRefreshToken: Boolean(raw.refresh_token),
          });
          accountsByPlatform[s.platform].push(acc);
          syncCounts();
          return { imported: 1, updated: 0, skipped: 0, errors: [], accounts: [clone(acc)] };
        }
        case 'account_switch_export_json': {
          const s = findPlatform(payload?.platform);
          return JSON.stringify({
            format: 'easycliproxyapi-account-switch-v1', platform: s.platform, exportedAt: new Date().toISOString(),
            accounts: selectAccounts(s.platform, payload?.accountIds).map((acc) => ({
              ...acc, credential: { access_token: `mock_tok_${acc.id}_9f8e7d6c5b4a`, refresh_token: acc.hasRefreshToken ? `mock_ref_${acc.id}_1a2b3c4d5e6f` : null },
            })),
          }, null, 2);
        }
        case 'account_switch_switch_account': {
          const s = findPlatform(payload?.platform);
          const accountId = String(payload?.accountId ?? '');
          const opts = (payload?.options as SwitchAccountOptions | undefined) ?? { refreshBeforeSwitch: true, decoupleCpaProxy: true, syncTargets: [], restartClient: false };
          const decoupledProxy = Boolean(opts.decoupleCpaProxy && s.proxy.mode === 'cpa_proxy');
          if (decoupledProxy) s.proxy = directProxy(s.proxy.configPaths);
          s.activeAccountId = accountId;
          for (const acc of accountsByPlatform[s.platform]) { acc.isActive = acc.id === accountId; if (acc.isActive) acc.lastUsedAt = Date.now(); }
          return {
            platform: s.platform, accountId, decoupledProxy, refreshedToken: opts.refreshBeforeSwitch, clientRestarted: opts.restartClient, warnings: [],
            syncResults: (opts.syncTargets ?? []).map((target) => ({ target, status: 'synced', message: `Synced to ${target}` })), status: clone(s),
          };
        }
        case 'account_switch_refresh_quota': {
          const s = findPlatform(payload?.platform);
          const updated = selectAccounts(s.platform, payload?.accountIds);
          for (const acc of updated) {
            if (acc.hasRefreshToken) acc.tokenExpiresAt = Math.floor(Date.now() / 1000) + 10 * DAY_SEC;
            acc.lastQuota = {
              fetchedAt: Date.now(), plan: acc.planType ?? 'Pro', error: null,
              metrics: acc.lastQuota?.metrics.length ? acc.lastQuota.metrics : [{ id: 'main', label: 'Primary Window', remainingPercent: 92, usedPercent: 8, resetAt: Math.floor(Date.now() / 1000) + 14_400, detail: null }],
            };
          }
          return { platform: s.platform, updated: clone(updated), errors: [] };
        }
        case 'account_switch_update_account_meta': {
          const s = findPlatform(payload?.platform);
          const acc = accountsByPlatform[s.platform].find((i) => i.id === String(payload?.accountId ?? ''));
          if (!acc) throw new Error('Account not found');
          const p = (payload?.patch as AccountMetaPatch) ?? {};
          if (p.label) acc.label = p.label;
          if (p.notes !== undefined) acc.notes = p.notes;
          if (p.groupId !== undefined) acc.groupId = p.groupId;
          if (p.tags !== undefined) acc.tags = p.tags;
          acc.updatedAt = Date.now();
          return clone(acc);
        }
        case 'account_switch_delete_accounts': {
          const s = findPlatform(payload?.platform);
          const ids = new Set((payload?.accountIds as string[]) ?? []);
          const before = accountsByPlatform[s.platform].length;
          accountsByPlatform[s.platform] = accountsByPlatform[s.platform].filter((a) => !ids.has(a.id));
          if (s.activeAccountId && ids.has(s.activeAccountId)) s.activeAccountId = null;
          syncCounts();
          return before - accountsByPlatform[s.platform].length;
        }
        case 'account_switch_manage_groups': {
          const a = (payload?.action as GroupAction) ?? { action: 'create' };
          if (a.action === 'create' && a.name?.trim()) groups.push({ id: `grp-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`, name: a.name.trim(), color: a.color ?? null, order: groups.reduce((m, g) => Math.max(m, g.order), -1) + 1 });
          else if ((a.action === 'rename' || a.action === 'update') && a.id) {
            const t = groups.find((g) => g.id === a.id);
            if (t) { if (a.name?.trim()) t.name = a.name.trim(); if (a.color !== undefined) t.color = a.color; }
          } else if (a.action === 'delete' && a.id) {
            groups = groups.filter((g) => g.id !== a.id);
            Object.values(accountsByPlatform).flat().forEach((acc) => { if (acc.groupId === a.id) acc.groupId = null; });
          } else if (a.action === 'reorder' && Array.isArray(a.order)) {
            const m = new Map(a.order.map((id, idx) => [id, idx]));
            groups.forEach((g) => { const idx = m.get(g.id); if (idx !== undefined) g.order = idx; });
            groups.sort((x, y) => x.order - y.order);
          }
          return clone(groups);
        }
        case 'account_switch_restart_client': return true;
        case 'account_switch_oauth_start':
          return { sessionId: 'mock-oauth-1', platform: String(payload?.platform ?? 'codex'), flow: 'pkce_browser', status: 'pending', authUrl: 'https://example.test/oauth', userCode: 'MOCK-2026', verificationUri: 'https://example.test/device', expiresInSeconds: 300, error: null, account: null };
        case 'account_switch_oauth_poll': case 'account_switch_oauth_cancel':
          return { sessionId: String(payload?.sessionId ?? 'mock-oauth-1'), platform: 'codex', flow: 'pkce_browser', status: 'cancelled', authUrl: null, userCode: null, verificationUri: null, expiresInSeconds: null, error: null, account: null };
        default: return undefined;
      }
    },
  };
}
