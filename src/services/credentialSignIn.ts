import { isPermissionGranted, requestPermission, sendNotification } from '@tauri-apps/plugin-notification';
import { getCurrentLocale, translate } from '../i18n';
import { authFileHealth } from './authFileHealth';
import { authFileName, dedupeAuthFiles, isOAuthCredentialFile, normalizeOAuthProvider } from './authFiles';
import { isRecord, normalizeAuthIndex, readBoolean, readString } from './managementApi';
import { isTauri } from './platform';
import { getQuotaCacheSnapshot } from './quotaCache';
import { decodeQuotaToken } from './quotaMetadata';
import type { QuotaState } from './quotaService';

export type AuthFile = Record<string, unknown>;
export type CredentialAccountIdentity = { provider: string; accountId: string; member: string; invalid: boolean };
export type CredentialSignInEvaluation = 'required' | 'deactivated' | 'none';
export type SignInTransitionTrackerOptions = { initialKnown?: Iterable<string>; onChange?: (known: string[]) => void };

type AuthEvidenceKind = 'reauth' | 'deactivated' | 'positive';
type AuthEvidence = { kind: AuthEvidenceKind; observedAtMs: number | null; statusCode: number | null };

const credentialQuotaKey = (file: AuthFile) => `${authFileName(file)}::${normalizeAuthIndex(file.auth_index ?? file.authIndex)}`;
export const REAUTH_PROVIDERS = new Set(['claude', 'codex', 'antigravity']);
export const credentialProvider = (file: AuthFile) => normalizeOAuthProvider(readString(file, 'provider', 'type', 'account_type'));
export const canReauthenticate = (file: AuthFile) => REAUTH_PROVIDERS.has(credentialProvider(file));

// --- Strict account identity --------------------------------------------------
const CODEX_ID_FIELDS = ['chatgpt_account_id', 'chatgptAccountId', 'account_id', 'accountId'] as const;
const CODEX_NESTED = ['id_token', 'idToken', 'access_token', 'accessToken', 'metadata', 'attributes'] as const;
const GENERIC_ID_FIELDS = ['account_id', 'accountId', 'user_id', 'userId'] as const;
const GENERIC_NESTED = ['metadata', 'attributes', 'id_token', 'idToken'] as const;

const normalizeOpaqueId = (value: unknown): { value: string | null; present: boolean; valid: boolean } => {
  if (value === undefined || value === null) return { value: null, present: false, valid: true };
  if (typeof value === 'string') {
    const trimmed = value.replace(/^ +| +$/g, '');
    return trimmed ? { value: trimmed, present: true, valid: true } : { value: null, present: false, valid: true };
  }
  if (typeof value === 'number' && Number.isFinite(value)) return { value: String(value), present: true, valid: true };
  return { value: null, present: true, valid: false };
};

export function normalizeStrictEmail(value: unknown): string {
  if (typeof value !== 'string') return '';
  const s = value.replace(/^ +| +$/g, '');
  const at = s.indexOf('@');
  if (!s || at <= 0 || at === s.length - 1 || s.indexOf('@', at + 1) !== -1) return '';
  for (let i = 0; i < s.length; i += 1) {
    const code = s.charCodeAt(i);
    if (code <= 0x20 || code >= 0x7f) return '';
  }
  return s.toLowerCase();
}

function resolveAccountIdEvidence(
  file: AuthFile,
  idFields: readonly string[],
  nestedFields: readonly string[],
  expandOpenAiAuth: boolean,
): { accountId: string; invalid: boolean } {
  const candidates = new Set<string>();
  let invalid = false;
  const visited = new Set<object>();
  const visit = (input: unknown) => {
    if (!isRecord(input)) {
      const payload = decodeQuotaToken(input);
      if (payload) {
        visit(payload);
        if (expandOpenAiAuth && isRecord(payload['https://api.openai.com/auth'])) visit(payload['https://api.openai.com/auth']);
      }
      return;
    }
    if (visited.has(input)) return;
    visited.add(input);
    for (const field of idFields) {
      if (!Object.prototype.hasOwnProperty.call(input, field)) continue;
      const c = normalizeOpaqueId(input[field]);
      if (!c.present) continue;
      if (!c.valid || !c.value) { invalid = true; continue; }
      candidates.add(c.value);
    }
    for (const field of nestedFields) {
      const nested = input[field];
      if (nested !== undefined && nested !== null) visit(nested);
    }
  };
  visit(file);
  return invalid || candidates.size > 1 ? { accountId: '', invalid: true } : { accountId: candidates.values().next().value ?? '', invalid: false };
}

export const resolveCodexAccountIdEvidence = (file: AuthFile) =>
  resolveAccountIdEvidence(file, CODEX_ID_FIELDS, CODEX_NESTED, true);

function resolveStrictMemberEvidence(file: AuthFile): { member: string; invalid: boolean } {
  const candidates = new Set<string>();
  const sources: Record<string, unknown>[] = [file];
  for (const key of ['metadata', 'attributes'] as const) {
    if (isRecord(file[key])) sources.push(file[key] as Record<string, unknown>);
  }
  for (const tokenKey of ['id_token', 'idToken'] as const) {
    for (const host of [...sources]) {
      const payload = decodeQuotaToken(host[tokenKey]);
      if (payload) sources.push(payload);
    }
  }
  for (const source of sources) {
    for (const field of ['accountSnapshot', 'account_snapshot', 'account', 'email'] as const) {
      const normalized = normalizeStrictEmail(source[field]);
      if (normalized) candidates.add(normalized);
    }
  }
  return candidates.size > 1 ? { member: '', invalid: true } : { member: candidates.values().next().value ?? '', invalid: false };
}

export function resolveCredentialAccountIdentity(file: AuthFile): CredentialAccountIdentity {
  const provider = credentialProvider(file);
  const memberEv = resolveStrictMemberEvidence(file);
  const idEv = provider === 'codex'
    ? resolveCodexAccountIdEvidence(file)
    : resolveAccountIdEvidence(file, GENERIC_ID_FIELDS, GENERIC_NESTED, false);
  const invalid = idEv.invalid || memberEv.invalid;
  return { provider, accountId: invalid ? '' : idEv.accountId, member: invalid ? '' : memberEv.member, invalid };
}

export const hasStrongCredentialIdentity = (identity: CredentialAccountIdentity): boolean =>
  Boolean(identity.provider && !identity.invalid && (identity.provider === 'codex' ? identity.accountId && identity.member : identity.accountId || identity.member));

export function sameCredentialIdentity(a: CredentialAccountIdentity, b: CredentialAccountIdentity): boolean {
  if (!a.provider || a.provider !== b.provider || a.invalid || b.invalid) return false;
  if (a.provider === 'codex') return Boolean(a.accountId && a.member) && a.accountId === b.accountId && a.member === b.member;
  if (a.accountId && b.accountId && a.member && b.member) return a.accountId === b.accountId && a.member === b.member;
  return Boolean((a.accountId && b.accountId && a.accountId === b.accountId) || (a.member && b.member && a.member === b.member));
}

export const sameCredentialAccount = (left: AuthFile, right: AuthFile): boolean =>
  sameCredentialIdentity(resolveCredentialAccountIdentity(left), resolveCredentialAccountIdentity(right));

// --- Timestamps & multi-source evidence arbitration ---------------------------
const HEALTHY_STATUS_MESSAGES = new Set(['ok', 'healthy', 'ready', 'success', 'successful', 'available', 'active', 'enabled']);
export const isHealthyCredentialStatusMessage = (value: string): boolean => {
  const s = value.trim().toLowerCase();
  return !s || HEALTHY_STATUS_MESSAGES.has(s);
};

function parseTimestampMs(value: unknown): number | null {
  if (value === null || value === undefined || value === '') return null;
  if (typeof value === 'number') return Number.isFinite(value) && value > 0 ? Math.trunc(value < 1e12 ? value * 1000 : value) : null;
  if (typeof value === 'string') {
    const s = value.trim();
    if (!s) return null;
    const n = Number(s);
    if (Number.isFinite(n) && n > 0) return Math.trunc(n < 1e12 ? n * 1000 : n);
    const parsed = Date.parse(s);
    return Number.isFinite(parsed) && parsed > 0 ? Math.trunc(parsed) : null;
  }
  return null;
}

const maxTimestampMs = (values: unknown[]): number | null => {
  let latest = 0;
  for (const v of values) { const p = parseTimestampMs(v); if (p !== null && p > latest) latest = p; }
  return latest > 0 ? latest : null;
};

export const readCredentialUpdatedAtMs = (file: AuthFile) => maxTimestampMs([file.updated_at, file.updatedAt, file.modtime]);
export const readCredentialRefreshAtMs = (file: AuthFile) => maxTimestampMs([file.last_refresh, file.lastRefresh]);
export const readCredentialObservedAtMs = (file: AuthFile) => maxTimestampMs([file.updated_at, file.updatedAt, file.modtime, file.last_refresh, file.lastRefresh]);

const normalizeHttpStatus = (value: unknown): number | null => {
  if (typeof value === 'number') return Number.isInteger(value) && value >= 100 && value <= 599 ? value : null;
  if (typeof value === 'string' && /^\s*\d{3}\s*$/.test(value)) {
    const n = Number.parseInt(value.trim(), 10);
    return n >= 100 && n <= 599 ? n : null;
  }
  return null;
};

const readHttpStatusFromText = (text: string): number | null => {
  if (!text) return null;
  const m = text.match(/(?:\bhttp\s*|\bstatus(?:[_ -]?code)?\s*[:=]?\s*|\bcode["']?\s*[:=]\s*|\()([1-5]\d{2})\b/i)
    ?? text.match(/\b(401|402|403|408|409|413|422|429|499|5\d{2})\b/);
  return m ? normalizeHttpStatus(m[1]) : null;
};

const DEACTIVATED_RE = /\b(?:account[_ -]?deactivated|deactivated[_ -]?workspace|tos[_ -]?violation)\b/i;
const NEUTRAL_TRANSPORT_RE = /\b(?:context[_ -]?cancel(?:ed|led)|request[_ -]?cancel(?:ed|led)|client[_ -]?cancel(?:ed|led)?|cancel(?:ed|led)[_ -]?by[_ -]?client|client[_ -]?(?:disconnect(?:ed)?|closed[_ -]?(?:request|connection))|unexpected[_ -]?eof[_ -]?(?:from|by)[_ -]?client)\b|websocket:\s*close\s*100[01]\b/i;
const HIGH_CONFIDENCE_REAUTH_RE = /\b(?:invalid[_ -]?grant|refresh[_ -]?token[_ -]?reused|refresh[_ -]?token[^a-z0-9]*(?:has |is |was |has been )?(?:expired|revoked|invalid(?:ated)?|not found|reused|already used)|(?:oauth[_ -]?)?token[_ -]?(?:revoked|invalidated|expired)|invalidated[_ -]?oauth[_ -]?token|(?:authentication|access|oauth)?[_ -]?token (?:has |is |was |has been )?(?:expired|revoked|invalidated)|invalid[_ -]?token|invalid or expired credentials?|no[_ -]?auth[_ -]?context|auth[_ -]?unavailable|(?:sign ?in|log ?in) again|requires? re-?(?:authori[sz]ation|authentication)|re-?authenticat(?:e|ion required))\b/i;
const QUOTA_LIMIT_RE = /\b(?:insufficient[_ -]?quota|quota[_ -]?(?:exceeded|depleted|exhausted|limited|reached)|credits?[_ -]?(?:depleted|exhausted|limited)|rate[_ -]?limit(?:ed|[_ -]?(?:exceeded|reached))?|too many requests|usage[_ -]?limit(?:ed|[_ -]?(?:exceeded|reached))?)\b/i;
const REVIEW_PERMISSION_RE = /\b(?:forbidden|permission[_ -]?denied)\b/i;
const REQUEST_ERROR_RE = /\b(?:invalid[_ -]?request(?:[_ -]?error)?|bad[_ -]?request(?:[_ -]?error)?|malformed[_ -]?request|unsupported[_ -]?(?:parameter|model)|unprocessable[_ -]?entity|payload[_ -]?too[_ -]?large)\b/i;
const NON_AUTH_STATUSES = new Set([400, 408, 409, 413, 422, 499]);
const HIGH_CONFIDENCE_HEALTH = new Set(['authFiles.health.reason.invalidGrant', 'authFiles.health.reason.tokenExpired']);

function classifyAuthSignal(statusCode: number | null, text: string, healthLabel?: string): AuthEvidenceKind | 'neutral' | null {
  if (DEACTIVATED_RE.test(text)) return 'deactivated';
  if (statusCode === 499 || NEUTRAL_TRANSPORT_RE.test(text)) return 'neutral';
  if ((healthLabel && HIGH_CONFIDENCE_HEALTH.has(healthLabel)) || HIGH_CONFIDENCE_REAUTH_RE.test(text)) return 'reauth';
  if (statusCode !== null && (NON_AUTH_STATUSES.has(statusCode) || statusCode >= 500)) return 'neutral';
  if (statusCode === 429 || statusCode === 402 || QUOTA_LIMIT_RE.test(text)) return 'positive';
  if (statusCode === 403 || REVIEW_PERMISSION_RE.test(text)) return 'neutral';
  if (statusCode === 401 || healthLabel === 'authFiles.health.reason.unauthorized' || /\b(?:unauthori[sz]ed|unauthenticated)\b/i.test(text)) return 'reauth';
  if (REQUEST_ERROR_RE.test(text)) return 'neutral';
  return statusCode !== null && statusCode >= 200 && statusCode < 400 ? 'positive' : null;
}

function getCredentialStatusEvidence(file: AuthFile): AuthEvidence | null {
  const health = authFileHealth(file);
  const rawDetails = [health.message, readString(file, 'error', 'error_code', 'errorCode', 'error_type', 'errorType')].filter(Boolean).join(' ');
  let statusCode: number | null = null;
  for (const f of ['error_status', 'errorStatus', 'status_code', 'statusCode', 'http_status', 'httpStatus']) {
    statusCode = normalizeHttpStatus(file[f]);
    if (statusCode !== null) break;
  }
  statusCode ??= readHttpStatusFromText(rawDetails);
  const observedAtMs = readCredentialObservedAtMs(file);
  if (rawDetails || statusCode !== null || health.tone === 'error') {
    const kind = classifyAuthSignal(statusCode, rawDetails, health.label);
    if (kind === 'deactivated' || kind === 'reauth' || kind === 'positive') return { kind, observedAtMs, statusCode };
    if (health.tone === 'error') return null;
  }
  const msg = readString(file, 'status_message', 'statusMessage').trim().toLowerCase();
  if (health.status === 'active' || health.status === 'ready' || health.label === 'authFiles.health.active' || (msg && HEALTHY_STATUS_MESSAGES.has(msg))) {
    return { kind: 'positive', observedAtMs, statusCode };
  }
  const refreshAtMs = readCredentialRefreshAtMs(file);
  return refreshAtMs !== null && !readBoolean(file, 'unavailable') ? { kind: 'positive', observedAtMs: refreshAtMs, statusCode } : null;
}

function getQuotaStatusEvidence(quota: QuotaState | undefined): AuthEvidence | null {
  if (!quota || quota.status === 'idle' || quota.status === 'loading') return null;
  if (quota.status === 'success') return { kind: 'positive', observedAtMs: parseTimestampMs(quota.fetchedAt), statusCode: 200 };
  const text = typeof quota.error === 'string' ? quota.error.trim() : '';
  const statusCode = normalizeHttpStatus(quota.errorStatus) ?? readHttpStatusFromText(text);
  const kind = classifyAuthSignal(statusCode, text);
  return kind === 'deactivated' || kind === 'reauth' || kind === 'positive'
    ? { kind, observedAtMs: maxTimestampMs([quota.failedAtMs, quota.fetchedAt]), statusCode }
    : null;
}

export function evaluateCredentialSignIn(file: AuthFile, quota?: QuotaState): CredentialSignInEvaluation {
  if (!isOAuthCredentialFile(file)) return 'none';
  const health = authFileHealth(file);
  if (health.disabled || health.suspension !== undefined) return 'none';
  const evidences = [getCredentialStatusEvidence(file), getQuotaStatusEvidence(quota)].filter((x): x is AuthEvidence => x !== null);
  let latestPositive = 0;
  for (const e of evidences) if (e.kind === 'positive' && e.observedAtMs !== null && e.observedAtMs > latestPositive) latestPositive = e.observedAtMs;
  const isCurrent = (e: AuthEvidence) => e.observedAtMs === null || latestPositive <= e.observedAtMs;
  if (evidences.some((e) => e.kind === 'deactivated' && isCurrent(e))) return 'deactivated';
  return evidences.some((e) => e.kind === 'reauth' && isCurrent(e)) ? 'required' : 'none';
}

export const credentialNeedsSignIn = (file: AuthFile, quota?: QuotaState): boolean => evaluateCredentialSignIn(file, quota) === 'required';

export function isHealthyCredentialForReplacement(file: AuthFile, quota?: QuotaState): boolean {
  if (!isOAuthCredentialFile(file)) return false;
  const health = authFileHealth(file);
  if (health.disabled || health.tone === 'error' || health.suspension !== undefined || readBoolean(file, 'unavailable') || health.status === 'error') return false;
  return evaluateCredentialSignIn(file, quota) === 'none';
}

export function signInReplacement(file: AuthFile, files: readonly AuthFile[], quotas?: Readonly<Record<string, QuotaState>>): AuthFile | undefined {
  if (!credentialNeedsSignIn(file, quotas?.[credentialQuotaKey(file)])) return undefined;
  const name = authFileName(file);
  return files.find((other) => authFileName(other) !== name && isHealthyCredentialForReplacement(other, quotas?.[credentialQuotaKey(other)]) && sameCredentialAccount(file, other));
}

export const credentialRequiresSignIn = (file: AuthFile, files: readonly AuthFile[], quotas?: Readonly<Record<string, QuotaState>>): boolean =>
  credentialNeedsSignIn(file, quotas?.[credentialQuotaKey(file)]) && !signInReplacement(file, files, quotas);

export const credentialsNeedingSignIn = (files: readonly AuthFile[], quotas?: Readonly<Record<string, QuotaState>>): AuthFile[] =>
  files.filter((file) => credentialRequiresSignIn(file, files, quotas));

// --- Transition tracker & connection-scoped state -----------------------------
export function createSignInTransitionTracker(options: SignInTransitionTrackerOptions = {}) {
  let known = new Set<string>(options.initialKnown ?? []);
  return (files: readonly AuthFile[], quotas?: Readonly<Record<string, QuotaState>>): AuthFile[] => {
    const current = credentialsNeedingSignIn(files, quotas);
    const entered = current.filter((file) => !known.has(authFileName(file)));
    const nextKnown = new Set(current.map(authFileName));
    const changed = nextKnown.size !== known.size || Array.from(nextKnown).some((n) => !known.has(n));
    known = nextKnown;
    if (changed) options.onChange?.(Array.from(nextKnown));
    return entered;
  };
}

const PREFERENCE_KEY = 'easy-cli-proxy-api.sign-in-notifications';
const NOTIFIED_PREFIX = 'easy-cli-proxy-api.sign-in-notified.v1';

let currentEndpoint: string | null = null;
let alertNames: readonly string[] = [];
let latestObservedFiles: AuthFile[] = [];
const connectionListeners = new Set<(fingerprint: string) => void>();
const observedListeners = new Set<(files: readonly AuthFile[], fingerprint: string) => void>();
const preferenceListeners = new Set<() => void>();
const alertListeners = new Set<() => void>();

const subscribe = <T extends (...args: never[]) => void>(set: Set<T>) => (listener: T) => {
  set.add(listener);
  return () => { set.delete(listener); };
};

export const currentCredentialConnectionFingerprint = () => (currentEndpoint ? `remote:${currentEndpoint}` : 'local');
export const subscribeCredentialConnectionChange = subscribe(connectionListeners);
export const subscribeObservedCredentialFiles = subscribe(observedListeners);
export const subscribeSignInNotificationsPreference = subscribe(preferenceListeners);
export const subscribeSignInAlerts = subscribe(alertListeners);
export const readSignInAlerts = () => alertNames;

const notifiedKey = (endpoint: string | null) => (endpoint ? `${NOTIFIED_PREFIX}:${endpoint}` : NOTIFIED_PREFIX);
const readStoredNotifiedNames = (endpoint: string | null): string[] => {
  try {
    const parsed = JSON.parse(window.localStorage.getItem(notifiedKey(endpoint)) ?? 'null') as unknown;
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string' && x.trim().length > 0) : [];
  } catch { return []; }
};
const writeStoredNotifiedNames = (endpoint: string | null, names: readonly string[]) => {
  try {
    const key = notifiedKey(endpoint);
    if (!names.length) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify(names));
  } catch {}
};

export function signInNotificationsEnabled(): boolean {
  try { return window.localStorage.getItem(PREFERENCE_KEY) !== 'off'; } catch { return true; }
}
export function setSignInNotificationsEnabled(enabled: boolean) {
  try { window.localStorage.setItem(PREFERENCE_KEY, enabled ? 'on' : 'off'); } catch {}
  preferenceListeners.forEach((l) => l());
}

function setAlertNames(names: readonly string[]) {
  if (names.join('\n') === alertNames.join('\n')) return;
  alertNames = names;
  alertListeners.forEach((l) => l());
}

const providerLabel = (file: AuthFile) => {
  const p = credentialProvider(file);
  return p === 'xai' ? 'xAI' : p === 'copilot' ? 'GitHub Copilot' : p ? p.charAt(0).toUpperCase() + p.slice(1) : '';
};

let permissionGranted = false;
let permissionRequested = false;
let permissionInFlight: Promise<boolean> | null = null;

async function ensureNotificationPermission(): Promise<boolean> {
  if (permissionGranted) return true;
  if (permissionInFlight) return permissionInFlight;
  permissionInFlight = (async () => {
    if (await isPermissionGranted()) { permissionGranted = true; return true; }
    if (permissionRequested) return false;
    permissionRequested = true;
    const granted = (await requestPermission()) === 'granted';
    if (granted) permissionGranted = true;
    return granted;
  })().catch(() => false).finally(() => { permissionInFlight = null; });
  return permissionInFlight;
}

async function notifySignInRequired(file: AuthFile) {
  if (!isTauri() || !signInNotificationsEnabled() || !(await ensureNotificationPermission())) return;
  const locale = getCurrentLocale();
  const name = readString(file, 'email', 'account', 'label') || authFileName(file);
  sendNotification({
    title: translate(locale, 'notifications.signIn.title', { provider: providerLabel(file) }),
    body: translate(locale, 'notifications.signIn.body', { name }),
  });
}

const createPersistentTracker = (endpoint: string | null) => createSignInTransitionTracker({
  initialKnown: readStoredNotifiedNames(endpoint),
  onChange: (known) => writeStoredNotifiedNames(endpoint, known),
});

let tracker = createPersistentTracker(currentEndpoint);

export function selectCredentialSignInStore(endpoint: string | null) {
  const normalized = endpoint?.trim() || null;
  if (normalized === currentEndpoint) return;
  currentEndpoint = normalized;
  latestObservedFiles = [];
  tracker = createPersistentTracker(currentEndpoint);
  setAlertNames([]);
  const fp = currentCredentialConnectionFingerprint();
  connectionListeners.forEach((l) => l(fp));
}

function applyObservation(files: AuthFile[], quotas: Readonly<Record<string, QuotaState>>, notifyObserved: boolean) {
  const entered = tracker(files, quotas);
  setAlertNames(credentialsNeedingSignIn(files, quotas).map(authFileName));
  for (const file of entered) void notifySignInRequired(file).catch((e) => console.warn('Failed to send sign-in notification', e));
  if (notifyObserved) {
    const fp = currentCredentialConnectionFingerprint();
    observedListeners.forEach((l) => l(files, fp));
  }
}

export function observeCredentialSignIn(files: readonly AuthFile[], quotas: Readonly<Record<string, QuotaState>> = getQuotaCacheSnapshot()) {
  latestObservedFiles = dedupeAuthFiles([...files]);
  applyObservation(latestObservedFiles, quotas, true);
}

export function refreshObservedCredentialSignIn(quotas: Readonly<Record<string, QuotaState>> = getQuotaCacheSnapshot()) {
  if (latestObservedFiles.length) applyObservation(latestObservedFiles, quotas, false);
}

export function resetCredentialSignInStateForTests() {
  currentEndpoint = null;
  latestObservedFiles = [];
  permissionGranted = false;
  permissionRequested = false;
  permissionInFlight = null;
  tracker = createPersistentTracker(null);
  setAlertNames([]);
}
