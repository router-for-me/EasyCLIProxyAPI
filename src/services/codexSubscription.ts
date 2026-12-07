import { isOAuthCredentialFile } from './authFiles';
import { isRecord, managementApi, readString } from './managementApi';
import { codexMetadataFor } from './quotaMetadata';
import { quotaResetInstant } from './quotaTime';

const CODEX_ACCOUNTS_CHECK_URL = 'https://chatgpt.com/backend-api/accounts/check/v4-2023-04-27';
const CODEX_SUBSCRIPTION_URL = 'https://chatgpt.com/backend-api/subscriptions';
export const CODEX_ACCOUNTS_CHECK_PATH = '/backend-api/accounts/check/v4-2023-04-27';
export const CODEX_SUBSCRIPTION_PATH = '/backend-api/subscriptions';
const CHATGPT_WEB_REFERER = 'https://chatgpt.com/';
const CHATGPT_WEB_USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36';

const CODEX_SUBSCRIPTION_STORAGE_KEY = 'easy-cli-proxy-api.codex-subscriptions';
let storageKey = CODEX_SUBSCRIPTION_STORAGE_KEY;

export function selectCodexSubscriptionStore(endpoint: string | null) {
  storageKey = endpoint ? `${CODEX_SUBSCRIPTION_STORAGE_KEY}:${endpoint}` : CODEX_SUBSCRIPTION_STORAGE_KEY;
}

export type CodexSubscriptionSnapshot = {
  accountId?: string;
  plan?: string;
  subscriptionActiveUntil?: string;
  confirmedFree?: boolean;
};
export type StoredCodexSubscription = CodexSubscriptionSnapshot & { updatedAt: number };
type AccountCheckRecord = { key?: string; node: Record<string, unknown> };

export const codexSubscriptionHeaders = (targetPath: string): Record<string, string> => ({
  Authorization: 'Bearer $TOKEN$',
  Accept: 'application/json',
  Referer: CHATGPT_WEB_REFERER,
  'User-Agent': CHATGPT_WEB_USER_AGENT,
  'x-openai-target-path': targetPath,
  'x-openai-target-route': targetPath,
});

export const codexAccountsCheckUrl = (timezoneOffsetMin = new Date().getTimezoneOffset()): string =>
  `${CODEX_ACCOUNTS_CHECK_URL}?timezone_offset_min=${encodeURIComponent(String(Number.isFinite(timezoneOffsetMin) ? Math.trunc(timezoneOffsetMin) || 0 : 0))}`;

export const codexSubscriptionsUrl = (accountId: string): string =>
  `${CODEX_SUBSCRIPTION_URL}?account_id=${encodeURIComponent(accountId)}`;

const trimOpt = (value: string | undefined): string | undefined => value?.trim() || undefined;
const extractExpiry = (record: unknown, keys: string[]): string | undefined => {
  if (!isRecord(record)) return undefined;
  for (const key of keys) {
    const ms = quotaResetInstant(record[key]);
    if (ms !== undefined) return new Date(ms).toISOString();
  }
  return undefined;
};
const isActive = (value: string | undefined, nowMs = Date.now()): boolean => {
  const ms = value ? quotaResetInstant(value) : undefined;
  return ms !== undefined && ms > nowMs;
};

export const isFreeWithoutActiveSubscription = (
  snapshot: CodexSubscriptionSnapshot | null | undefined,
  nowMs = Date.now(),
): boolean => Boolean(snapshot && snapshot.plan?.toLowerCase() === 'free' && !isActive(snapshot.subscriptionActiveUntil, nowMs));

const buildSnapshot = (accountId?: string, plan?: string, subscriptionActiveUntil?: string, confirmedFree?: boolean): CodexSubscriptionSnapshot => ({
  ...(accountId ? { accountId } : {}),
  ...(plan ? { plan } : {}),
  ...(subscriptionActiveUntil ? { subscriptionActiveUntil } : {}),
  ...(confirmedFree !== undefined ? { confirmedFree } : {}),
});

const collectAccountRecords = (payload: unknown): AccountCheckRecord[] => {
  const records: AccountCheckRecord[] = [];
  if (isRecord(payload)) {
    const { accounts } = payload;
    if (Array.isArray(accounts)) accounts.forEach((item) => { if (isRecord(item)) records.push({ node: item }); });
    else if (isRecord(accounts)) Object.entries(accounts).forEach(([key, v]) => { if (isRecord(v)) records.push({ key, node: v }); });
  }
  if (!records.length && Array.isArray(payload)) {
    payload.forEach((item) => { if (isRecord(item)) records.push({ node: item }); });
  }
  return records;
};

const parts = (item: AccountCheckRecord) => ({
  account: isRecord(item.node.account) ? item.node.account : item.node,
  entitlement: isRecord(item.node.entitlement) ? item.node.entitlement : null,
});
const workspaceIdOf = (item: AccountCheckRecord, expected?: string): string | undefined =>
  readString(parts(item).account, 'account_id', 'id', 'chatgpt_account_id', 'workspace_id')
  || (expected && item.key?.trim() === expected ? expected : undefined);

export const parseCodexAccountCheckSnapshot = (
  payload: unknown,
  identity: { accountId?: string; organizationId?: string } = {},
  nowMs = Date.now(),
): CodexSubscriptionSnapshot | null => {
  const records = collectAccountRecords(payload);
  if (!records.length) return null;
  const orgId = trimOpt(identity.organizationId);
  const accId = trimOpt(identity.accountId);
  const orgMatches = (item: AccountCheckRecord) => Boolean(orgId && item.key?.trim() === orgId);
  const selected = records.find(orgMatches)
    ?? (accId ? records.find((item) => workspaceIdOf(item, accId) === accId) : undefined)
    ?? records.find((item) => parts(item).account.is_default === true)
    ?? records.find((item) => {
      const { account, entitlement } = parts(item);
      const p = (readString(entitlement, 'subscription_plan', 'subscriptionPlan') || readString(account, 'plan_type', 'planType')).toLowerCase();
      return Boolean(p && p !== 'free');
    })
    ?? records[0];

  const { account, entitlement } = parts(selected);
  const resolvedAccountId = workspaceIdOf(selected, accId);
  if (accId && resolvedAccountId !== accId && !orgMatches(selected)) return { accountId: accId };

  const expiry = extractExpiry(entitlement, ['expires_at', 'expiresAt']) ?? extractExpiry(account, ['expires_at', 'expiresAt']);
  const accountPlan = readString(account, 'plan_type', 'planType').toLowerCase() || undefined;
  const entitlementPlan = readString(entitlement, 'subscription_plan', 'subscriptionPlan').toLowerCase() || undefined;
  const plan = expiry !== undefined && !isActive(expiry, nowMs) && accountPlan === 'free'
    ? accountPlan
    : (entitlementPlan || accountPlan);
  return buildSnapshot(resolvedAccountId, plan, expiry);
};

export const parseCodexSubscriptionSnapshot = (payload: unknown, fallbackAccountId?: string): CodexSubscriptionSnapshot => {
  const accountId = trimOpt(fallbackAccountId);
  if (!isRecord(payload)) return accountId ? { accountId } : {};
  const plan = readString(payload, 'subscription_plan', 'subscriptionPlan', 'plan_type', 'planType').toLowerCase() || undefined;
  const expiry = extractExpiry(payload, ['active_until', 'activeUntil', 'expires_at', 'expiresAt']);
  return buildSnapshot(accountId, plan, expiry);
};

export async function resolveCodexSubscriptionStatus(
  identity: { accountId?: string; organizationId?: string },
  fetchAccountCheck: () => Promise<unknown>,
  fetchSubscriptions: (accountId: string) => Promise<unknown>,
  nowMs = Date.now(),
): Promise<CodexSubscriptionSnapshot | undefined> {
  let accountCheck: CodexSubscriptionSnapshot | null = null;
  try { accountCheck = parseCodexAccountCheckSnapshot(await fetchAccountCheck(), identity, nowMs); } catch {}
  if (isFreeWithoutActiveSubscription(accountCheck, nowMs)) {
    return buildSnapshot(accountCheck?.accountId, 'free', undefined, true);
  }
  const hasActiveEntitlement = isActive(accountCheck?.subscriptionActiveUntil, nowMs);
  const effectiveAccountId = accountCheck?.accountId || trimOpt(identity.accountId);
  if (effectiveAccountId) {
    try {
      const subs = parseCodexSubscriptionSnapshot(await fetchSubscriptions(effectiveAccountId), effectiveAccountId);
      const expiry = subs.subscriptionActiveUntil ?? accountCheck?.subscriptionActiveUntil;
      const plan = hasActiveEntitlement ? accountCheck?.plan : (subs.plan ?? accountCheck?.plan);
      if (isFreeWithoutActiveSubscription({ plan, subscriptionActiveUntil: expiry }, nowMs)) {
        return buildSnapshot(effectiveAccountId, 'free', undefined, true);
      }
      if (expiry || plan) return buildSnapshot(effectiveAccountId, plan, expiry, false);
    } catch {
      return accountCheck?.subscriptionActiveUntil
        ? buildSnapshot(effectiveAccountId, accountCheck.plan, accountCheck.subscriptionActiveUntil, false)
        : undefined;
    }
  }
  return accountCheck?.subscriptionActiveUntil
    ? buildSnapshot(accountCheck.accountId, accountCheck.plan, accountCheck.subscriptionActiveUntil, false)
    : undefined;
}

const readStoredMap = (): Map<string, StoredCodexSubscription> => {
  if (typeof localStorage === 'undefined') return new Map();
  try {
    const payload: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '{}');
    if (!isRecord(payload)) return new Map();
    const map = new Map<string, StoredCodexSubscription>();
    for (const [name, raw] of Object.entries(payload)) {
      if (!isRecord(raw) || typeof raw.updatedAt !== 'number' || !Number.isFinite(raw.updatedAt)) continue;
      const accountId = readString(raw, 'accountId') || undefined;
      const plan = readString(raw, 'plan').toLowerCase() || undefined;
      const expiry = extractExpiry(raw, ['subscriptionActiveUntil']);
      const confirmedFree = raw.confirmedFree === true;
      if (!expiry && !confirmedFree && !plan) continue;
      map.set(name, { ...buildSnapshot(accountId, plan, expiry, confirmedFree ? true : undefined), updatedAt: raw.updatedAt });
    }
    return map;
  } catch { return new Map(); }
};

export const saveCodexSubscription = (file: Record<string, unknown>, snapshot: StoredCodexSubscription): void => {
  const name = readString(file, 'name');
  if (!name || typeof localStorage === 'undefined') return;
  const accountId = trimOpt(snapshot.accountId) ?? trimOpt(codexMetadataFor(file).accountId);
  const plan = trimOpt(snapshot.plan)?.toLowerCase();
  const expiry = extractExpiry(snapshot, ['subscriptionActiveUntil']);
  const confirmedFree = snapshot.confirmedFree === true;
  if (!expiry && !confirmedFree && !plan) return;
  try {
    const stored = readStoredMap();
    stored.set(name, { ...buildSnapshot(accountId, plan, expiry, confirmedFree ? true : undefined), updatedAt: snapshot.updatedAt });
    localStorage.setItem(storageKey, JSON.stringify(Object.fromEntries(stored)));
  } catch {}
};

export const resolveCodexMetadata = (file: Record<string, unknown>) => {
  const metadata = codexMetadataFor(file);
  const name = readString(file, 'name');
  const stored = name ? readStoredMap().get(name) : undefined;
  if (!stored || (stored.accountId && metadata.accountId && stored.accountId !== metadata.accountId)) return metadata;
  const metaExpiryMs = quotaResetInstant(metadata.subscriptionActiveUntil);
  if (stored.confirmedFree) {
    if (metaExpiryMs !== undefined && metaExpiryMs > stored.updatedAt) return metadata;
    return { accountId: metadata.accountId || stored.accountId || '', plan: stored.plan || 'free', subscriptionActiveUntil: undefined };
  }
  const storedExpiryMs = quotaResetInstant(stored.subscriptionActiveUntil);
  if (storedExpiryMs !== undefined && metaExpiryMs !== undefined && metaExpiryMs > storedExpiryMs) return metadata;
  return {
    accountId: metadata.accountId || stored.accountId || '',
    plan: stored.plan || metadata.plan,
    subscriptionActiveUntil: stored.subscriptionActiveUntil ?? metadata.subscriptionActiveUntil,
  };
};

export const buildCodexSubscriptionFieldPatch = (file: Record<string, unknown>, snapshot: CodexSubscriptionSnapshot): Record<string, unknown> | null => {
  if (!isOAuthCredentialFile(file)) return null;
  const name = readString(file, 'name');
  if (!name) return null;
  const patch: Record<string, unknown> = { name };
  let hasField = false;
  if (snapshot.confirmedFree === true) { patch.subscription_active_until = null; hasField = true; }
  else {
    const expiry = extractExpiry(snapshot, ['subscriptionActiveUntil']);
    if (expiry) { patch.subscription_active_until = expiry; hasField = true; }
  }
  const plan = trimOpt(snapshot.plan)?.toLowerCase();
  if (plan) { patch.chatgpt_plan_type = plan; hasField = true; }
  return hasField ? patch : null;
};

export const syncCodexSubscriptionToCredentialFile = async (
  file: Record<string, unknown>,
  snapshot: CodexSubscriptionSnapshot,
  api: Pick<typeof managementApi, 'patch'> = managementApi,
): Promise<boolean> => {
  const patch = buildCodexSubscriptionFieldPatch(file, snapshot);
  if (!patch) return false;
  try { await api.patch('/credentials/fields', patch); return true; } catch { return false; }
};
