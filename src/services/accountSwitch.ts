import { invoke } from './rpc';
import { managementApi } from './managementApi';
import type { AccountSwitchCategoryFilter } from '../navigation';

export type SwitchPlatformId =
  | 'codex' | 'claude_code' | 'antigravity' | 'grok' | 'kimi'
  | 'github_copilot' | 'windsurf_devin' | 'workbuddy' | 'workbuddy_ai' | 'zcode' | 'claude_desktop';

export type PlatformCategory = 'official-cli' | 'ai-ide';
export type ProxyMode = 'direct' | 'cpa_proxy' | 'custom_proxy' | 'unknown';
export type AccountSource = 'local' | 'oauth' | 'cpa_import' | 'json_import';

export interface ProxyInspection { mode: ProxyMode; detail: string | null; canDecouple: boolean; configPaths: string[] }
export interface SyncTargetInfo { id: string; label: string; installed: boolean; targetPath: string | null }
export interface QuotaMetric { id: string; label: string; remainingPercent: number | null; usedPercent: number | null; resetAt: number | null; detail: string | null }
export interface QuotaSnapshot { fetchedAt: number; plan: string | null; planExpiresAt?: number | null; metrics: QuotaMetric[]; error: string | null }
export interface AccountGroup { id: string; name: string; color: string | null; order: number }
export interface LocalCredentialPreview { detected: boolean; label: string | null; email: string | null; accountId: string | null; fingerprint: string | null; matchedAccountId: string | null }
export interface SwitchAccountOptions { refreshBeforeSwitch: boolean; decoupleCpaProxy: boolean; syncTargets: string[]; restartClient: boolean }
export interface SyncTargetResult { target: string; status: 'synced' | 'skipped' | 'error' | string; message: string | null }
export interface CpaImportSelection { filePath?: string; fileName?: string; rawJson?: unknown; platform?: SwitchPlatformId }
export interface ImportBatchResult { imported: number; updated: number; skipped: number; errors: string[]; accounts: AccountSummary[] }
export interface AccountMetaPatch { label?: string; notes?: string | null; groupId?: string | null; tags?: string[] }
export interface GroupAction { action: 'create' | 'rename' | 'update' | 'delete' | 'reorder'; id?: string; name?: string; color?: string | null; order?: string[] }
export interface DecoupleProxyResult { platform: SwitchPlatformId; changed: boolean; message: string; status: PlatformRuntimeStatus }
export interface RefreshQuotaResult { platform: SwitchPlatformId; updated: AccountSummary[]; errors: string[] }
export interface AccountSwitchCatalog { vaultDir: string; platforms: PlatformRuntimeStatus[]; groups: AccountGroup[] }
export interface PlatformAccountsPayload { platform: SwitchPlatformId; status: PlatformRuntimeStatus; accounts: AccountSummary[]; groups: AccountGroup[] }

export interface AccountSummary {
  id: string;
  platform: SwitchPlatformId;
  label: string;
  email: string | null;
  accountId: string | null;
  planType: string | null;
  fingerprint: string;
  tags: string[];
  groupId: string | null;
  notes: string | null;
  source: AccountSource;
  createdAt: number;
  updatedAt: number;
  lastUsedAt: number | null;
  tokenExpiresAt: number | null;
  planExpiresAt?: number | null;
  hasRefreshToken: boolean;
  lastQuota: QuotaSnapshot | null;
  isActive: boolean;
}

export interface PlatformRuntimeStatus {
  platform: SwitchPlatformId;
  category: PlatformCategory;
  displayName: string;
  installed: boolean;
  running: boolean;
  runningPids: number[];
  proxy: ProxyInspection;
  activeAccountId: string | null;
  localCredential: LocalCredentialPreview;
  accountCount: number;
  supportsOauth: boolean;
  supportsCpaImport: boolean;
  supportsClientRestart: boolean;
  syncTargets: SyncTargetInfo[];
}

export interface SwitchAccountResult {
  platform: SwitchPlatformId;
  accountId: string;
  decoupledProxy: boolean;
  refreshedToken: boolean;
  clientRestarted: boolean;
  warnings: string[];
  syncResults: SyncTargetResult[];
  status: PlatformRuntimeStatus;
}

export interface CpaImportCandidate {
  fileName: string;
  filePath: string;
  platform: SwitchPlatformId;
  label: string;
  email: string | null;
  accountId: string | null;
  fingerprint: string;
  action: 'import' | 'update' | string;
  existingAccountId: string | null;
}

export interface OAuthSessionView {
  sessionId: string;
  platform: SwitchPlatformId;
  flow: 'pkce_browser' | 'device_code' | string;
  status: 'pending' | 'completed' | 'error' | 'cancelled' | string;
  authUrl: string | null;
  userCode: string | null;
  verificationUri: string | null;
  expiresInSeconds: number | null;
  error: string | null;
  account: AccountSummary | null;
}

export type PlatformVisualMeta = {
  id: SwitchPlatformId;
  category: PlatformCategory;
  shortTag: string;
  accent: string;
  clientHint: string;
};

const PLATFORM_META_ROWS: ReadonlyArray<readonly [SwitchPlatformId, PlatformCategory, string, string, string]> = [
  ['codex', 'official-cli', 'CX', '#10a37f', 'Codex CLI / Desktop App'],
  ['claude_code', 'official-cli', 'CC', '#d97757', 'Claude Code CLI'],
  ['antigravity', 'official-cli', 'AG', '#4285f4', 'Antigravity App / IDE / agy CLI'],
  ['grok', 'official-cli', 'GK', '#64748b', 'Grok Build / Grok CLI'],
  ['kimi', 'official-cli', 'KM', '#0ea5e9', 'Kimi Code CLI'],
  ['github_copilot', 'ai-ide', 'GH', '#6366f1', 'VS Code Copilot / Copilot CLI'],
  ['windsurf_devin', 'ai-ide', 'DV', '#14b8a6', 'Devin / Windsurf IDE'],
  ['workbuddy', 'ai-ide', 'WB', '#3b82f6', 'WorkBuddy（国内版）'],
  ['workbuddy_ai', 'ai-ide', 'WA', '#2563eb', 'WorkBuddy AI（国际版）'],
  ['zcode', 'ai-ide', 'ZC', '#8b5cf6', 'ZCode Desktop (Z.ai / BigModel)'],
  ['claude_desktop', 'ai-ide', 'CD', '#c26d4a', 'Claude Desktop Snapshot'],
];

export const PLATFORM_VISUAL_META = Object.fromEntries(
  PLATFORM_META_ROWS.map(([id, category, shortTag, accent, clientHint]) => [id, { id, category, shortTag, accent, clientHint }]),
) as Record<SwitchPlatformId, PlatformVisualMeta>;

export const platformsInCategory = (
  platforms: readonly PlatformRuntimeStatus[],
  filter: AccountSwitchCategoryFilter,
): PlatformRuntimeStatus[] => (filter === 'all' ? [...platforms] : platforms.filter((item) => item.category === filter));

const optionalIds = (ids?: string[]) => (ids?.length ? ids : null);

export const accountSwitchApi = {
  getCatalog: () => invoke<AccountSwitchCatalog>('account_switch_get_catalog'),
  listAccounts: (platform: SwitchPlatformId) => invoke<PlatformAccountsPayload>('account_switch_list_accounts', { platform }),
  inspectPlatform: (platform: SwitchPlatformId) => invoke<PlatformRuntimeStatus>('account_switch_inspect_platform', { platform }),
  importLocal: (platform: SwitchPlatformId) => invoke<AccountSummary>('account_switch_import_local', { platform }),
  previewCpaOauth: (platform?: SwitchPlatformId) => invoke<CpaImportCandidate[]>('account_switch_preview_cpa_oauth', { platform: platform ?? null }),
  importCpaOauth: (entries: CpaImportSelection[]) => invoke<ImportBatchResult>('account_switch_import_cpa_oauth', { entries }),
  importJson: (platform: SwitchPlatformId, payload: string) => invoke<ImportBatchResult>('account_switch_import_json', { platform, payload }),
  exportJson: (platform: SwitchPlatformId, accountIds?: string[]) => invoke<string>('account_switch_export_json', { platform, accountIds: optionalIds(accountIds) }),
  startOauth: (platform: SwitchPlatformId) => invoke<OAuthSessionView>('account_switch_oauth_start', { platform }),
  pollOauth: (sessionId: string) => invoke<OAuthSessionView>('account_switch_oauth_poll', { sessionId }),
  cancelOauth: (sessionId: string) => invoke<OAuthSessionView>('account_switch_oauth_cancel', { sessionId }),
  decoupleProxy: (platform: SwitchPlatformId) => invoke<DecoupleProxyResult>('account_switch_decouple_proxy', { platform }),
  switchAccount: (platform: SwitchPlatformId, accountId: string, options: SwitchAccountOptions) =>
    invoke<SwitchAccountResult>('account_switch_switch_account', { platform, accountId, options }),
  refreshQuota: (platform: SwitchPlatformId, accountIds?: string[]) =>
    invoke<RefreshQuotaResult>('account_switch_refresh_quota', { platform, accountIds: optionalIds(accountIds) }),
  updateMeta: (platform: SwitchPlatformId, accountId: string, patch: AccountMetaPatch) =>
    invoke<AccountSummary>('account_switch_update_account_meta', { platform, accountId, patch }),
  deleteAccounts: (platform: SwitchPlatformId, accountIds: string[]) => invoke<number>('account_switch_delete_accounts', { platform, accountIds }),
  manageGroups: (action: GroupAction) => invoke<AccountGroup[]>('account_switch_manage_groups', { action }),
  restartClient: (platform: SwitchPlatformId) => invoke<boolean>('account_switch_restart_client', { platform }),

  async fetchRemoteCpaSelections(platform?: SwitchPlatformId): Promise<CpaImportSelection[]> {
    try {
      const list = await managementApi.get<{ files?: Array<Record<string, unknown>> }>('/credentials');
      const selections: CpaImportSelection[] = [];
      for (const file of Array.isArray(list?.files) ? list.files : []) {
        const name = typeof file.name === 'string' ? file.name : '';
        if (!name) continue;
        try {
          const downloaded = await managementApi.get<unknown>('/credentials/download', { name });
          selections.push({ fileName: name, rawJson: typeof downloaded === 'string' ? JSON.parse(downloaded) : downloaded, platform });
        } catch {
          /* skip unreadable remote files */
        }
      }
      return selections;
    } catch {
      return [];
    }
  },
};
