import { getRuntimeCapabilities } from './platform';
import { authFileHealth } from './authFileHealth';
import { authFileCooldownResetIndex, authFileName, dedupeAuthFiles, isOAuthCredentialFile } from './authFiles';
import { invalidateCredentialsCache, isRecord, managementApi, readBoolean, readString, responseList } from './managementApi';
import { getOAuthStatus, loadOAuthBrowserPreference, NO_AUTO_OPEN_BROWSER_ID, openOAuthUrl, startOAuthLogin } from './oauth';
import { getQuotaCacheSnapshot, updateQuotaCache } from './quotaCache';
import { idleQuota, quotaKey, type QuotaState } from './quotaService';
import {
  credentialProvider,
  currentCredentialConnectionFingerprint,
  hasStrongCredentialIdentity,
  isHealthyCredentialForReplacement,
  isHealthyCredentialStatusMessage,
  observeCredentialSignIn,
  readCredentialRefreshAtMs,
  readCredentialUpdatedAtMs,
  REAUTH_PROVIDERS,
  resolveCredentialAccountIdentity,
  sameCredentialIdentity,
  subscribeCredentialConnectionChange,
  subscribeObservedCredentialFiles,
  type AuthFile,
  type CredentialAccountIdentity,
} from './credentialSignIn';

const STORAGE_KEY = 'easy-cli-proxy-api.credential-reauth.v1';
const STORAGE_VERSION = 1;
const MAX_PENDING_REAUTHS = 16;
const MAX_PENDING_REAUTH_AGE_MS = 24 * 60 * 60 * 1000;
const OAUTH_POLL_INTERVAL_MS = 3000;

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

export type CredentialBaselineEvidence = {
  identityKey: string;
  fileName: string;
  authIndex: string;
  identity: CredentialAccountIdentity;
  refreshAtMs: number;
  updatedAtMs: number;
  statusMessage: string;
  hadError: boolean;
};
export type CredentialReauthBaseline = {
  provider: string;
  targetFileName: string;
  targetAuthIndex: string;
  targetIdentity: CredentialAccountIdentity;
  targetIdentityKey: string;
  startedAtMs: number;
  providerCredentials: CredentialBaselineEvidence[];
};
export type PendingCredentialReauth = CredentialReauthBaseline & { id: string; connectionFingerprint: string };
export type CredentialReauthReconciliation =
  | { status: 'confirmed'; file: AuthFile; replacedOldFile: boolean }
  | { status: 'identity-changed'; file: AuthFile; observedAccount: string }
  | { status: 'ambiguous' }
  | { status: 'unconfirmed' };
export type ReauthResult =
  | { status: 'success'; replacedFile?: string }
  | { status: 'identity-changed'; observedAccount: string }
  | { status: 'ambiguous' }
  | { status: 'unconfirmed' }
  | { status: 'error'; error: string }
  | { status: 'cancelled' };
export type ActiveCredentialReauthSnapshot = {
  pending: string | null;
  session: {
    file: AuthFile;
    provider: string;
    browser: string;
    url?: string;
    state?: string;
    userCode?: string;
  } | null;
  completedRevision: number;
};

let memoryPendingReauths: PendingCredentialReauth[] = [];
const normStr = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');
const normTs = (v: unknown): number => { const n = typeof v === 'number' ? v : Number(v); return Number.isFinite(n) && n > 0 ? Math.trunc(n) : 0; };
const getSessionStorage = (): StorageLike | null => {
  try { return typeof window !== 'undefined' && window.sessionStorage ? window.sessionStorage : null; } catch { return null; }
};

const identityKeyOf = (file: AuthFile, identity = resolveCredentialAccountIdentity(file)) =>
  JSON.stringify([identity.provider, identity.accountId, identity.member, readString(file, 'name'), authFileCooldownResetIndex(file) ?? '']);

function buildEvidence(file: AuthFile): CredentialBaselineEvidence {
  const identity = resolveCredentialAccountIdentity(file);
  const health = authFileHealth(file);
  return {
    identityKey: identityKeyOf(file, identity),
    fileName: readString(file, 'name'),
    authIndex: authFileCooldownResetIndex(file) ?? '',
    identity,
    refreshAtMs: readCredentialRefreshAtMs(file) ?? 0,
    updatedAtMs: readCredentialUpdatedAtMs(file) ?? 0,
    statusMessage: health.message,
    hadError: health.tone === 'error' || readBoolean(file, 'unavailable') || health.status === 'error',
  };
}

function parseIdentity(value: unknown): CredentialAccountIdentity | null {
  if (!isRecord(value)) return null;
  const provider = normStr(value.provider);
  return provider ? { provider, accountId: normStr(value.accountId), member: normStr(value.member), invalid: value.invalid === true } : null;
}

function parseEvidence(value: unknown): CredentialBaselineEvidence | null {
  if (!isRecord(value)) return null;
  const identityKey = normStr(value.identityKey);
  const identity = parseIdentity(value.identity);
  if (!identityKey || !identity) return null;
  return {
    identityKey,
    fileName: normStr(value.fileName),
    authIndex: normStr(value.authIndex),
    identity,
    refreshAtMs: normTs(value.refreshAtMs),
    updatedAtMs: normTs(value.updatedAtMs),
    statusMessage: normStr(value.statusMessage),
    hadError: value.hadError === true,
  };
}

function parsePending(value: unknown): PendingCredentialReauth | null {
  if (!isRecord(value)) return null;
  const id = normStr(value.id);
  const connectionFingerprint = normStr(value.connectionFingerprint);
  const provider = normStr(value.provider);
  const targetFileName = normStr(value.targetFileName);
  const targetIdentity = parseIdentity(value.targetIdentity);
  const targetIdentityKey = normStr(value.targetIdentityKey);
  const startedAtMs = normTs(value.startedAtMs);
  if (!id || !connectionFingerprint || !provider || !targetFileName || !targetIdentity || !targetIdentityKey || startedAtMs <= 0) return null;
  return {
    id, connectionFingerprint, provider, targetFileName, targetIdentity, targetIdentityKey, startedAtMs,
    targetAuthIndex: normStr(value.targetAuthIndex),
    providerCredentials: Array.isArray(value.providerCredentials)
      ? value.providerCredentials.map(parseEvidence).filter((x): x is CredentialBaselineEvidence => x !== null) : [],
  };
}

function prunePending(items: readonly PendingCredentialReauth[], nowMs = Date.now()): PendingCredentialReauth[] {
  const cutoff = nowMs - MAX_PENDING_REAUTH_AGE_MS;
  const unique = new Map<string, PendingCredentialReauth>();
  for (const item of items) if (item.startedAtMs >= cutoff) unique.set(item.id, item);
  return [...unique.values()].sort((a, b) => a.startedAtMs - b.startedAtMs || a.id.localeCompare(b.id)).slice(-MAX_PENDING_REAUTHS);
}

function loadPending(storage: StorageLike | null = getSessionStorage(), nowMs = Date.now()): PendingCredentialReauth[] {
  let stored: PendingCredentialReauth[] = [];
  if (storage) {
    try {
      const parsed = JSON.parse(storage.getItem(STORAGE_KEY) ?? 'null') as { version?: number; items?: unknown } | null;
      if (parsed?.version === STORAGE_VERSION && Array.isArray(parsed.items)) {
        stored = parsed.items.map(parsePending).filter((x): x is PendingCredentialReauth => x !== null);
      }
    } catch {}
  }
  return prunePending([...stored, ...memoryPendingReauths], nowMs);
}

function writePending(items: readonly PendingCredentialReauth[], storage: StorageLike | null = getSessionStorage()): boolean {
  const next = prunePending(items);
  memoryPendingReauths = next;
  if (storage) {
    try {
      if (!next.length) storage.removeItem(STORAGE_KEY);
      else storage.setItem(STORAGE_KEY, JSON.stringify({ version: STORAGE_VERSION, items: next }));
    } catch {}
  }
  return true;
}

const createId = (startedAtMs: number): string => {
  try { if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') return crypto.randomUUID(); } catch {}
  return `${startedAtMs.toString(36)}-${Math.random().toString(36).slice(2)}`;
};

export function createCredentialReauthBaseline({ file, files = [file], startedAtMs = Date.now() }: {
  file: AuthFile; files?: readonly AuthFile[]; startedAtMs?: number;
}): CredentialReauthBaseline | null {
  const provider = credentialProvider(file);
  const targetFileName = readString(file, 'name');
  const ts = normTs(startedAtMs);
  if (!provider || !targetFileName || ts <= 0) return null;
  const targetIdentity = resolveCredentialAccountIdentity(file);
  return {
    provider,
    targetFileName,
    targetAuthIndex: authFileCooldownResetIndex(file) ?? '',
    targetIdentity,
    targetIdentityKey: identityKeyOf(file, targetIdentity),
    startedAtMs: ts,
    providerCredentials: files.filter((c) => isOAuthCredentialFile(c) && credentialProvider(c) === provider).map(buildEvidence),
  };
}

export function recordPendingCredentialReauth({ connectionFingerprint, baseline, storage = getSessionStorage() }: {
  connectionFingerprint: string; baseline: CredentialReauthBaseline; storage?: StorageLike | null;
}): PendingCredentialReauth | null {
  const fp = connectionFingerprint.trim();
  if (!fp) return null;
  const item: PendingCredentialReauth = { ...baseline, id: createId(baseline.startedAtMs), connectionFingerprint: fp };
  const existing = loadPending(storage).filter((c) => c.connectionFingerprint !== fp || c.targetIdentityKey !== baseline.targetIdentityKey);
  return writePending([...existing, item], storage) ? item : null;
}

export function listPendingCredentialReauths(connectionFingerprint: string, storage: StorageLike | null = getSessionStorage(), nowMs = Date.now()): PendingCredentialReauth[] {
  const fp = connectionFingerprint.trim();
  return fp ? loadPending(storage, nowMs).filter((item) => item.connectionFingerprint === fp) : [];
}

export function acknowledgePendingCredentialReauths(ids: readonly string[], storage: StorageLike | null = getSessionStorage()): void {
  const ack = new Set(ids.map(normStr).filter(Boolean));
  if (ack.size) writePending(loadPending(storage).filter((item) => !ack.has(item.id)), storage);
}

const hasChangedEvidence = (cur: CredentialBaselineEvidence, base: CredentialBaselineEvidence | undefined): boolean =>
  !base
  || cur.refreshAtMs > base.refreshAtMs
  || cur.updatedAtMs > base.updatedAtMs
  || (base.statusMessage.length > 0 && cur.statusMessage !== base.statusMessage && isHealthyCredentialStatusMessage(cur.statusMessage))
  || (base.hadError && !cur.hadError);

export function reconcileCredentialReauth(
  baseline: CredentialReauthBaseline,
  files: readonly AuthFile[],
  quotas?: Readonly<Record<string, QuotaState>>,
): CredentialReauthReconciliation {
  const providerFiles = files.filter((f) => isOAuthCredentialFile(f) && credentialProvider(f) === baseline.provider);
  const healthy = providerFiles.filter((f) => isHealthyCredentialForReplacement(f, quotas?.[quotaKey(f)]));
  if (baseline.targetIdentity.invalid) return { status: 'unconfirmed' };
  const baseByKey = new Map(baseline.providerCredentials.map((e) => [e.identityKey, e]));
  if (baseline.provider === 'codex' && !hasStrongCredentialIdentity(baseline.targetIdentity)) return { status: 'unconfirmed' };

  if (!hasStrongCredentialIdentity(baseline.targetIdentity)) {
    const exact = healthy.find((f) => readString(f, 'name') === baseline.targetFileName
      && (!baseline.targetAuthIndex || (authFileCooldownResetIndex(f) ?? '') === baseline.targetAuthIndex));
    if (!exact) return { status: 'unconfirmed' };
    const ev = buildEvidence(exact);
    if (ev.identity.invalid) return { status: 'unconfirmed' };
    const prior = baseByKey.get(ev.identityKey) ?? baseline.providerCredentials.find((e) => e.fileName === baseline.targetFileName);
    return hasChangedEvidence(ev, prior) ? { status: 'confirmed', file: exact, replacedOldFile: false } : { status: 'unconfirmed' };
  }

  const changedMatches = healthy.filter((f) => {
    if (!sameCredentialIdentity(baseline.targetIdentity, resolveCredentialAccountIdentity(f))) return false;
    const ev = buildEvidence(f);
    return hasChangedEvidence(ev, baseByKey.get(ev.identityKey));
  });
  if (changedMatches.length > 1) return { status: 'ambiguous' };
  if (changedMatches.length === 1) {
    const matched = changedMatches[0];
    const matchedName = readString(matched, 'name');
    const oldStillExists = providerFiles.some((f) => readString(f, 'name') === baseline.targetFileName);
    return { status: 'confirmed', file: matched, replacedOldFile: Boolean(matchedName && matchedName !== baseline.targetFileName && oldStillExists) };
  }

  const newDifferent = healthy.filter((f) => {
    const ev = buildEvidence(f);
    return hasStrongCredentialIdentity(ev.identity) && !sameCredentialIdentity(baseline.targetIdentity, ev.identity) && !baseByKey.has(ev.identityKey);
  });
  if (newDifferent.length > 1) return { status: 'ambiguous' };
  if (newDifferent.length === 1) {
    const file = newDifferent[0];
    const id = resolveCredentialAccountIdentity(file);
    return { status: 'identity-changed', file, observedAccount: id.member || id.accountId || readString(file, 'email', 'account', 'label') || authFileName(file) };
  }
  return { status: 'unconfirmed' };
}

export function clearPendingCredentialReauthsForTests(): void {
  memoryPendingReauths = [];
  try { getSessionStorage()?.removeItem(STORAGE_KEY); } catch {}
}

// --- Active re-auth controller (survives page switches) -----------------------
let activeSessionId = 0;
let activeOAuthState: string | null = null;
let activePendingId: string | null = null;
let activeConnectionFingerprint: string | null = null;
let pendingCancellation: { fingerprint: string; request: Promise<unknown> } | null = null;
let snapshot: ActiveCredentialReauthSnapshot = { pending: null, session: null, completedRevision: 0 };
const stateListeners = new Set<() => void>();

const emitSnapshot = (next: ActiveCredentialReauthSnapshot) => {
  snapshot = next;
  stateListeners.forEach((l) => l());
};
export const getCredentialReauthSnapshot = () => snapshot;
export function subscribeCredentialReauth(listener: () => void) {
  stateListeners.add(listener);
  return () => { stateListeners.delete(listener); };
}

function clearStaleQuotaErrorsFor(files: readonly AuthFile[]) {
  const keys = files.map(quotaKey).filter(Boolean);
  if (!keys.length) return;
  updateQuotaCache((current) => {
    let changed = false;
    const next = { ...current };
    for (const key of keys) if (next[key]?.status === 'error') { next[key] = idleQuota(); changed = true; }
    return changed ? next : current;
  });
}

export function cancelCredentialReauth(options: { remoteSession?: boolean } = {}) {
  const state = activeOAuthState;
  const pendingId = activePendingId;
  const fingerprint = currentCredentialConnectionFingerprint();
  const sameConnection = activeConnectionFingerprint === fingerprint;
  activeSessionId += 1;
  activeOAuthState = activePendingId = activeConnectionFingerprint = null;
  if (pendingId) acknowledgePendingCredentialReauths([pendingId]);
  if (options.remoteSession !== false && state && sameConnection) {
    // Closing is immediate, but a replacement login must wait for the old session to end.
    const request = managementApi.delete('/oauth/session', { query: { state } });
    pendingCancellation = { fingerprint, request };
    const clear = () => {
      if (pendingCancellation?.request === request) pendingCancellation = null;
    };
    void request.then(clear, clear);
  }
  if (snapshot.pending !== null || snapshot.session !== null) emitSnapshot({ ...snapshot, pending: null, session: null });
}

subscribeCredentialConnectionChange(() => {
  if (activeOAuthState || snapshot.pending !== null || snapshot.session !== null) cancelCredentialReauth({ remoteSession: false });
});

subscribeObservedCredentialFiles((files, fp) => {
  const resolvedIds = listPendingCredentialReauths(fp)
    .filter((item) => item.id !== activePendingId && reconcileCredentialReauth(item, files, getQuotaCacheSnapshot()).status === 'confirmed')
    .map((item) => item.id);
  if (resolvedIds.length) acknowledgePendingCredentialReauths(resolvedIds);
});

export async function startCredentialReauth(file: AuthFile, currentFiles?: readonly AuthFile[]): Promise<ReauthResult> {
  const name = readString(file, 'name');
  const provider = credentialProvider(file);
  if (!name || !REAUTH_PROVIDERS.has(provider)) return { status: 'error', error: 'unsupported OAuth provider' };
  if (snapshot.pending !== null) return { status: 'cancelled' };

  const fp = currentCredentialConnectionFingerprint();
  let baselineFiles = currentFiles?.length ? dedupeAuthFiles([...currentFiles]) : [];
  if (!baselineFiles.length) {
    try { baselineFiles = dedupeAuthFiles(responseList(await managementApi.get('/credentials'), 'files')); } catch { baselineFiles = [file]; }
  }
  if (fp !== currentCredentialConnectionFingerprint() || snapshot.pending !== null) return { status: 'cancelled' };
  const baseline = createCredentialReauthBaseline({ file, files: baselineFiles });
  if (!baseline) return { status: 'error', error: 'invalid credential baseline' };

  const id = ++activeSessionId;
  activeConnectionFingerprint = fp;
  activePendingId = recordPendingCredentialReauth({ connectionFingerprint: fp, baseline })?.id ?? null;
  const browser = loadOAuthBrowserPreference() || 'default';
  const session = { file, provider, browser };
  emitSnapshot({ ...snapshot, pending: name, session });
  const isAlive = () => activeSessionId === id && currentCredentialConnectionFingerprint() === fp;

  try {
    if (pendingCancellation?.fingerprint === fp) {
      await pendingCancellation.request;
      if (!isAlive()) return { status: 'cancelled' };
    }
    const started = await startOAuthLogin({
      provider, browser: getRuntimeCapabilities().canOpenLocalBrowser ? browser : NO_AUTO_OPEN_BROWSER_ID,
    });
    if (!isAlive()) {
      if (started.state && currentCredentialConnectionFingerprint() === fp) {
        void managementApi.delete('/oauth/session', { query: { state: started.state } }).catch(() => undefined);
      }
      return { status: 'cancelled' };
    }
    if (!started.state || !started.url) return { status: 'error', error: 'missing OAuth state or URL' };
    activeOAuthState = started.state;
    emitSnapshot({ ...snapshot, session: {
      ...session, state: started.state, url: started.url, userCode: started.userCode?.trim(),
    } });
    if (!started.opened && browser !== NO_AUTO_OPEN_BROWSER_ID) {
      // The dialog keeps the link available if the browser blocks automatic opening.
      void openOAuthUrl({ url: started.url, browser }).catch(() => undefined);
    }

    while (isAlive()) {
      await new Promise((resolve) => window.setTimeout(resolve, OAUTH_POLL_INTERVAL_MS));
      if (!isAlive()) break;
      const result = await getOAuthStatus({ state: started.state });
      if (!isAlive()) break;
      const status = (result.status || '').toLowerCase();
      if (status === 'error') return { status: 'error', error: result.error || '' };
      if (status === 'ok') {
        invalidateCredentialsCache();
        const freshFiles = dedupeAuthFiles(responseList(await managementApi.get('/credentials'), 'files'));
        if (!isAlive()) return { status: 'cancelled' };
        const rec = reconcileCredentialReauth(baseline, freshFiles, getQuotaCacheSnapshot());
        if (rec.status === 'confirmed') {
          clearStaleQuotaErrorsFor([file, rec.file]);
          let replacedFile: string | undefined;
          let observed = freshFiles;
          if (rec.replacedOldFile) {
            try {
              await managementApi.delete('/credentials', { query: { name } });
              if (!isAlive()) return { status: 'cancelled' };
              replacedFile = authFileName(rec.file);
              observed = freshFiles.filter((c) => readString(c, 'name') !== name);
            } catch {}
          }
          if (!isAlive()) return { status: 'cancelled' };
          observeCredentialSignIn(observed);
          emitSnapshot({ pending: null, session: null, completedRevision: snapshot.completedRevision + 1 });
          return { status: 'success', ...(replacedFile ? { replacedFile } : {}) };
        }
        observeCredentialSignIn(freshFiles);
        emitSnapshot({ pending: null, session: null, completedRevision: snapshot.completedRevision + 1 });
        return rec.status === 'identity-changed' ? { status: 'identity-changed', observedAccount: rec.observedAccount } : { status: rec.status };
      }
    }
    return { status: 'cancelled' };
  } catch (error) {
    if (!isAlive()) return { status: 'cancelled' };
    return { status: 'error', error: error instanceof Error ? error.message : String(error) };
  } finally {
    if (activeSessionId === id) {
      if (activePendingId) acknowledgePendingCredentialReauths([activePendingId]);
      activeOAuthState = activePendingId = activeConnectionFingerprint = null;
      if (snapshot.pending !== null || snapshot.session !== null) emitSnapshot({ ...snapshot, pending: null, session: null });
    }
  }
}

export function resetCredentialReauthStateForTests() {
  activeSessionId += 1;
  pendingCancellation = null;
  activeOAuthState = activePendingId = activeConnectionFingerprint = null;
  snapshot = { pending: null, session: null, completedRevision: 0 };
  clearPendingCredentialReauthsForTests();
}
