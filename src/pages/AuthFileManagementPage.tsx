import { AuthFileBatchDialog } from '../components/AuthFileBatchDialog';
import { CredentialTagManager } from '../components/CredentialTagManager';
import { refreshCredential } from '../services/authFileOperations';
import { mergeCredentialTags } from '../services/credentialTags';
import { EmptyState } from '../components/EmptyState';
import { SearchInput } from '../components/SearchInput';
import { ResourceSkeleton } from '../components/Skeleton';
import { CredentialCardActions } from '../components/CredentialCardActions';
import { Checkbox } from '../components/Checkbox';
import { commitFetchedQuota } from '../services/quotaEnrichment';
import { ChangeEvent, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useConfirmation } from '../components/ConfirmationDialog';
import { QuotaActionFeedback } from '../components/QuotaActionFeedback';
import { AuthFileQuotaPanel, CodexQuotaUpdatedAt } from '../components/AuthFileQuotaPanel';
import { applyCodexObservations, mergeCodexObservations, type CodexObservedQuota } from '../services/codexObservedQuota';
import { useCredentialTrafficRefresh } from '../services/useCredentialTrafficRefresh';
import { AuthFileDetailDrawer, type AuthFileDetailTab } from '../components/AuthFileDetailDrawer';
import { AuthFileSettingsDialog } from '../components/AuthFileSettingsDialog';
import { useCredentialQuotaUsage } from '../services/credentialWindowUsage';
import { useQuotaReset } from '../components/useQuotaReset';
import { CardLayoutGrid, CardLayoutSwitch, useCardLayout, useExpandedCards, useSettledHeights, type StackedColumns } from '../components/CardLayout';
import { estimateCredentialCardHeight, lowestQuotaRow } from '../services/quotaLayout';
import './AuthFileManagementPage.css';
import { MessageNotice, FloatingNotice, useAppNotice } from '../appNotice';
import { AuthFileModelsDialog } from '../components/AuthFileModelsDialog';
import { AuthFileRequestStatus } from '../components/AuthFileRequestStatus';
import { AuthFileHealthStatus } from '../components/AuthFileHealthStatus';
import { AuthFileUsageSummary } from '../components/AuthFileUsageSummary';
import { useCredentialReauth } from '../components/useCredentialSignIn';
import { Notice } from '../components/Notice';
import { useRuntimeCapabilities } from '../services/platform';
import { Dialog } from '../components/Dialog';
import { DropdownMenu, type DropdownMenuItem } from '../components/DropdownMenu';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  FileDown,
  FolderOpen,
  Gauge,
  Import,
  LoaderCircle,
  LogIn,
  RefreshCw,
  Settings2,
  X,
} from 'lucide-react';
import antigravityIcon from '../assets/icons/antigravity.svg';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import geminiIcon from '../assets/icons/gemini.svg';
import grokIcon from '../assets/icons/grok.svg';
import devinIcon from '../assets/icons/devin.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import metaIcon from '../assets/icons/meta.svg';
import vertexIcon from '../assets/icons/vertex.svg';
import {
  formatDate,
  isRecord,
  managementApi,
  readBoolean,
  readNumber,
  readString,
  responseList,
} from '../services/managementApi';
import {
  idleQuota,
  loadQuota,
  quotaProviderForFile,
  quotaKey,
} from '../services/quotaService';
import {
  captureQuotaCacheGeneration,
  getQuotaCacheSnapshot,
  pruneQuotaCache,
  updateQuotaCache,
  useQuotaCache,
} from '../services/quotaCache';
import {
  authFileName,
  authFileIdentities,
  countAuthFileTags,
  normalizeAuthFileTags,
  authFileCooldownResetIndex,
  dedupeAuthFiles,
  isOAuthCredentialFile,
  isRuntimeOnlyAuthFile,
  oauthModelProvidersFromAuthFiles,
  normalizeOAuthProvider,
  parseAuthFilePriority,
  resetAuthFileCooldown,
  setOAuthCredentialFileDisabled,
  sortAuthFilesByPriority,
} from '../services/authFiles';
import { authFileHealth, normalizeAuthFileCooldowns } from '../services/authFileHealth';
import { canReauthenticate, credentialsNeedingSignIn, observeCredentialSignIn } from '../services/credentialSignIn';
import { getCredentialReauthSnapshot } from '../services/credentialReauth';
import { resolveCodexMetadata } from '../services/codexSubscription';
import { quotaResetInstant, useQuotaClock } from '../services/quotaTime';
import {
  modelMatchesRule,
  normalizeOAuthExcludedRules,
  openOAuthModelNames,
  setOAuthModelsExcluded,
  type OAuthModelDefinition,
} from '../services/oauthModels';
import {
  loadOAuthModelSettings,
  saveOAuthModelSettings,
  type OAuthModelSettings,
  type OAuthModelTarget,
} from '../services/oauthModelSettings';
import { getCurrentLocale, translate, useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import { Select } from '../components/Select';
import { PluginLogo, usePluginList } from '../components/ProviderLogo';
import { findPluginLogo, resolveProviderIcon } from '../services/pluginLogos';

type AuthFile = Record<string, unknown>;

const providerIcons: Record<string, string> = {
  antigravity: antigravityIcon,
  claude: claudeIcon,
  codex: codexIcon,
  copilot: copilotIcon,
  gemini: geminiIcon,
  kimi: kimiIcon,
  vertex: vertexIcon,
  xai: grokIcon,
  devin: devinIcon,
  meta: metaIcon,
};

const providerName = (file: AuthFile) => {
  const value = normalizeOAuthProvider(readString(file, 'provider', 'type', 'account_type'));
  if (value === 'claude') return 'Claude';
  if (value === 'antigravity') return 'Antigravity';
  if (value === 'xai') return 'xAI';
  if (value === 'devin') return 'Devin';
  if (value === 'copilot') return 'GitHub Copilot';
  if (value === 'meta') return 'Muse (Meta)';
  return value ? value.charAt(0).toUpperCase() + value.slice(1) : translate(getCurrentLocale(), 'authFiles.unknownProvider');
};

const providerKey = (file: AuthFile) => {
  return normalizeOAuthProvider(readString(file, 'provider', 'type', 'account_type'));
};

const fileName = authFileName;

const isRuntimeOnly = isRuntimeOnlyAuthFile;
const hasQuota = (file: AuthFile) => Boolean(quotaProviderForFile(file));

// Stacked matches .auth-file-card-grid (420px minimum, 12px gap); Compact packs narrower glance cards.
const credentialColumns: StackedColumns = { stacked: { minWidth: 420, gap: 12 }, compact: { minWidth: 280, gap: 8 } };

export function AuthFileManagementPage({
  initialProvider,
  initialStatusFilter,
  onOpenSignIn,
}: {
  initialProvider?: string;
  initialStatusFilter?: 'all' | 'enabled' | 'disabled' | 'runtime' | 'problem';
  onOpenSignIn?: () => void;
} = {}) {
  const { t } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const privacy = usePrivacyMask();
  const now = useQuotaClock();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [fileSnapshot, setFileSnapshot] = useState<{
    files: AuthFile[];
    receivedAtMs: number;
    observedAt?: string;
  }>({ files: [], receivedAtMs: 0 });
  const { files, receivedAtMs, observedAt } = fileSnapshot;
  const [filter, setFilter] = useState('');
  const [tagFilter, setTagFilter] = useState('');
  const [untaggedOnly, setUntaggedOnly] = useState(false);
  const [tagManagerOpen, setTagManagerOpen] = useState(false);

  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(10);
  const [detailTarget, setDetailTarget] = useState<{ key: string; tab?: AuthFileDetailTab } | null>(null);
  const [layout, setLayout] = useCardLayout('cpa-gui.auth-files-layout.v1');
  const [openGlances, toggleGlance] = useExpandedCards();
  const settledHeight = useSettledHeights();
  const [providerFilter, setProviderFilter] = useState(() => (
    initialProvider ? providerName({ provider: initialProvider }) : 'all'
  ));
  const [statusFilter, setStatusFilter] = useState<'all' | 'enabled' | 'disabled' | 'runtime' | 'problem'>(
    initialStatusFilter ?? 'all',
  );
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchScope, setBatchScope] = useState<Set<string>>(new Set());
  const [toolsMenuOpen, setToolsMenuOpen] = useState(false);
  const toolsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const toolsWrapRef = useRef<HTMLDivElement | null>(null);
  const refreshPending = useRef(false);
  const [quotaRefreshing, setQuotaRefreshing] = useState(false);
  const [cooldownResetting, setCooldownResetting] = useState<Set<string>>(() => new Set());
  const [error, setError] = useState('');
  const resetQuota = useQuotaReset(askConfirmation, setError);
  const feedback = useAppNotice();
  const { showNotice } = feedback;
  const [copied, setCopied] = useState('');
  const [copiedModelId, setCopiedModelId] = useState('');
  const [settingsName, setSettingsName] = useState<string | null>(null);
  const [oauthModelTarget, setOauthModelTarget] = useState<OAuthModelTarget | null>(null);
  const [oauthModelSettings, setOauthModelSettings] = useState<OAuthModelSettings | null>(null);
  const [oauthExcludedRulesText, setOauthExcludedRulesText] = useState('');
  const [modelViewName, setModelViewName] = useState<string | null>(null);
  // Display-only names; requests, filters and copy keep the raw file name.
  const shownName = privacy.credentialName;
  const shownNameFor = (name: string) =>
    privacy.text(name, authFileIdentities(files.find((file) => fileName(file) === name) ?? {}));
  const [oauthModelSearch, setOauthModelSearch] = useState('');
  const [oauthModelLoading, setOauthModelLoading] = useState(false);
  const [oauthModelSaving, setOauthModelSaving] = useState(false);
  const [oauthModelError, setOauthModelError] = useState('');
  const queriedQuotas = useQuotaCache();
  // Passive observations belong to this page/connection, not the shared manual quota cache.
  const [observations, setObservations] = useState<Map<string, CodexObservedQuota>>(() => new Map());
  const ingestObservations = useCallback((snapshotFiles: AuthFile[], pruneMissing = false) => {
    setObservations((previous) => {
      const next = pruneMissing ? new Map<string, CodexObservedQuota>() : new Map(previous);
      let changed = false;
      for (const file of snapshotFiles) {
        if (quotaProviderForFile(file) !== 'codex') continue;
        const key = quotaKey(file);
        const prior = previous.get(key);
        const observation = mergeCodexObservations(prior, file);
        if (observation) next.set(key, observation);
        if (observation !== prior) changed = true;
      }
      return changed || next.size !== previous.size ? next : previous;
    });
  }, []);
  const quotas = useMemo(() => {
    const display = { ...queriedQuotas };
    for (const file of files) {
      if (quotaProviderForFile(file) !== 'codex') continue;
      const key = quotaKey(file);
      const queried = queriedQuotas[key] ?? idleQuota();
      const result = applyCodexObservations(queried, observations.get(key));
      // A passive percentage says nothing about the subscription. Preserve the
      // file metadata until an explicit query has supplied the account details.
      display[key] = queried.status !== 'success' && result.status === 'success'
        ? { ...result, subscriptionActiveUntil: resolveCodexMetadata(file).subscriptionActiveUntil }
        : result;
    }
    return display;
  }, [files, observations, queriedQuotas]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const mountedRef = useRef(true);
  const fileRequestRef = useRef(0);
  const cooldownResetPendingRef = useRef(new Set<string>());
  const oauthModelRequestRef = useRef(0);
  const oauthModelSaveRef = useRef(false);
  const oauthModels = oauthModelSettings?.models ?? [];
  const oauthExcludedRules = normalizeOAuthExcludedRules(oauthExcludedRulesText.split(/\r?\n/));
  const excludedOauthModelCount = oauthModels.length - openOAuthModelNames(oauthModels, oauthExcludedRules).size;
  const oauthModelProviders = useMemo(() => oauthModelProvidersFromAuthFiles(files)
    .map((provider) => ({ provider, label: providerName({ provider }) }))
    .sort((a, b) => a.label.localeCompare(b.label)), [files]);

  const loadFiles = useCallback(async (showLoading = true) => {
    const requestId = ++fileRequestRef.current;
    if (showLoading) setLoading(true);
    setError('');
    try {
      const payload = await managementApi.get('/credentials');
      if (!mountedRef.current || requestId !== fileRequestRef.current) return;
      const nextFiles = sortAuthFilesByPriority(mergeCredentialTags(dedupeAuthFiles(responseList(payload, 'files'))));
      observeCredentialSignIn(nextFiles);
      ingestObservations(nextFiles, true);
      setFileSnapshot({ files: nextFiles, receivedAtMs: Date.now(), observedAt: readString(payload, 'observed_at') });
      const validQuotaKeys = new Set(nextFiles.map(quotaKey));
      pruneQuotaCache(validQuotaKeys);
      updateQuotaCache((current) => {
        const next = { ...current };
        nextFiles.forEach((file) => {
          const key = quotaKey(file);
          if (!next[key]) next[key] = idleQuota();
        });
        return next;
      });
    } catch (requestError) {
      if (mountedRef.current && requestId === fileRequestRef.current) setError(String(requestError));
    } finally {
      if (mountedRef.current && requestId === fileRequestRef.current) setLoading(false);
    }
  }, [ingestObservations]);

  const hasCodex = files.some((file) => quotaProviderForFile(file) === 'codex');
  useCredentialTrafficRefresh(hasCodex, async () => {
    // Read only the core's snapshot. Reloading the full page here would prune the
    // shared cache and could cancel an in-flight manual quota query or reset.
    const listRevision = fileRequestRef.current;
    const payload = await managementApi.get('/credentials');
    if (mountedRef.current && listRevision === fileRequestRef.current && isRecord(payload) && Array.isArray(payload.files)) {
      ingestObservations(dedupeAuthFiles(responseList(payload, 'files')));
    }
  });

  const resetCooldown = async (file: AuthFile) => {
    const authIndex = authFileCooldownResetIndex(file);
    if (!authIndex || busy || loading || cooldownResetPendingRef.current.has(authIndex)
      || !normalizeAuthFileCooldowns(file.cooldowns, receivedAtMs, observedAt)?.records?.length) return;
    const name = shownName(file);
    cooldownResetPendingRef.current.add(authIndex);
    try {
      const confirmed = await askConfirmation({
        title: t('authFiles.cooldown.resetTitle'),
        message: t('authFiles.cooldown.resetConfirm', { name }),
        confirmText: t('authFiles.cooldown.resetButton'),
      });
      if (!confirmed || !mountedRef.current) return;
      setCooldownResetting((current) => new Set(current).add(authIndex));
      feedback.clearNotice();
      setError('');
      await resetAuthFileCooldown(authIndex);
      if (!mountedRef.current) return;
      // Discard list requests started before the reset. Keep other cards' timer anchors intact.
      fileRequestRef.current += 1;
      setFileSnapshot((current) => ({
        ...current,
        files: current.files.map((item) => authFileCooldownResetIndex(item) === authIndex
          ? { ...item, cooldowns: [] } : item),
      }));
      showNotice({ key: 'authFiles.cooldown.resetSuccess', variables: { name } });
      await loadFiles(false);
    } catch (requestError) {
      if (mountedRef.current) setError(t('authFiles.cooldown.resetFailed', {
        name, message: requestError instanceof Error ? requestError.message : String(requestError),
      }));
    } finally {
      cooldownResetPendingRef.current.delete(authIndex);
      if (mountedRef.current) setCooldownResetting((current) => {
        const next = new Set(current);
        next.delete(authIndex);
        return next;
      });
    }
  };

  const refreshQuota = async (file: AuthFile) => {
    if (readBoolean(file, 'disabled')) return;
    const key = quotaKey(file);
    if (getQuotaCacheSnapshot()[key]?.status === 'loading') return;
    const cacheGeneration = captureQuotaCacheGeneration();
    updateQuotaCache((current) => ({ ...current, [key]: { status: 'loading', rows: [] } }));
    const result = await loadQuota(file);
    commitFetchedQuota(cacheGeneration, file, result);
  };

  const refreshAllQuotas = async (targetFiles: AuthFile[] = files) => {
    if (quotaRefreshing || busy || loading) return;
    const queryable = targetFiles.filter((file) => !readBoolean(file, 'disabled') && hasQuota(file));
    if (!queryable.length) return;
    setQuotaRefreshing(true);
    setError('');
    try {
      for (let index = 0; index < queryable.length; index += 4) {
        await Promise.all(queryable.slice(index, index + 4).map((file) => refreshQuota(file)));
      }
    } finally {
      if (mountedRef.current) setQuotaRefreshing(false);
    }
  };

  const closeOauthModels = () => {
    if (oauthModelSaveRef.current) return;
    oauthModelRequestRef.current += 1;
    setOauthModelTarget(null);
    setOauthModelSettings(null);
  };

  const openOauthModelSettings = async (target: OAuthModelTarget) => {
    if (oauthModelSaveRef.current) return;
    const requestId = oauthModelRequestRef.current + 1;
    oauthModelRequestRef.current = requestId;
    setOauthModelTarget(target);
    setOauthModelSettings(null);
    setOauthExcludedRulesText('');
    setOauthModelSearch('');
    setOauthModelError('');
    setOauthModelLoading(true);
    try {
      const settings = await loadOAuthModelSettings(target);
      if (oauthModelRequestRef.current !== requestId) return;
      setOauthModelSettings(settings);
      setOauthExcludedRulesText(settings.excludedRules.join('\n'));
    } catch (requestError) {
      if (oauthModelRequestRef.current === requestId) setOauthModelError(String(requestError));
    } finally {
      if (oauthModelRequestRef.current === requestId) setOauthModelLoading(false);
    }
  };

  const saveOauthModels = async () => {
    if (!oauthModelSettings || oauthModelLoading || oauthModelSaveRef.current) return;
    const settings = oauthModelSettings;
    oauthModelSaveRef.current = true;
    setOauthModelSaving(true);
    setOauthModelError('');
    try {
      await saveOAuthModelSettings(settings, oauthExcludedRules, managementApi, { syncCredentials: true });
      showNotice(settings.target.scope === 'credential'
        ? { key: 'authFiles.models.credentialUpdated', variables: { name: shownNameFor(settings.target.name) } }
        : { key: 'authFiles.models.updated', variables: { provider: settings.target.label } });
      oauthModelSaveRef.current = false;
      closeOauthModels();
      if (settings.target.scope === 'credential') void loadFiles(false);
    } catch (requestError) {
      setOauthModelError(String(requestError));
    } finally {
      oauthModelSaveRef.current = false;
      setOauthModelSaving(false);
    }
  };

  const visibleOauthModels = useMemo(() => {
    const query = oauthModelSearch.trim().toLowerCase();
    if (!query) return oauthModels;
    return oauthModels.filter((model) =>
      `${model.id} ${model.displayName ?? ''}`.toLowerCase().includes(query),
    );
  }, [oauthModelSearch, oauthModels]);

  const setOauthModelsExcluded = (models: OAuthModelDefinition[], excluded: boolean) => {
    if (oauthModelSaveRef.current) return;
    setOauthExcludedRulesText((current) =>
      setOAuthModelsExcluded(current.split(/\r?\n/), models, excluded).join('\n'),
    );
  };

  const plugins = usePluginList();

  useEffect(() => {
    mountedRef.current = true;
    void loadFiles();
    return () => {
      mountedRef.current = false;
      fileRequestRef.current += 1;
    };
  }, [loadFiles]);

  const providers = useMemo(
    () => Array.from(new Set(files.map(providerName))).sort((left, right) => left.localeCompare(right)),
    [files],
  );

  const tags = useMemo(() => [...new Set(files.flatMap(file => normalizeAuthFileTags(file.tags)))].sort((left, right) => left.localeCompare(right)), [files]);
  const tagCounts = useMemo(() => countAuthFileTags(files), [files]);
  const untaggedFilterValue = `untagged:${JSON.stringify(tags)}`;
  useEffect(() => {
    if (tagFilter && !tagCounts.has(tagFilter)) setTagFilter('');
  }, [tagFilter, tagCounts]);
  const tagIdentities = files.flatMap(authFileIdentities);

  const signInRequiredKeys = useMemo(
    () => new Set(credentialsNeedingSignIn(files, queriedQuotas).map(quotaKey)),
    [files, queriedQuotas],
  );

  const visibleFiles = useMemo(() => {
    const query = filter.trim().toLowerCase();
    return files.filter((file) => {
      const providerMatch = providerFilter === 'all' || providerName(file) === providerFilter;
      const disabled = readBoolean(file, 'disabled');
      const runtimeMatch =
        statusFilter === 'all' ||
        (statusFilter === 'disabled' && disabled) ||
        (statusFilter === 'enabled' && !disabled) ||
        (statusFilter === 'runtime' && isRuntimeOnly(file)) ||
        (statusFilter === 'problem' && !disabled && (
          ['error', 'warning'].includes(authFileHealth(file).tone)
          || (Array.isArray(file.cooldowns) && file.cooldowns.length > 0)
          || signInRequiredKeys.has(quotaKey(file))
        ));
      const searchMatch =
        !query ||
        [fileName(file), providerName(file), readString(file, 'email', 'account', 'label'), readString(file, 'note'), readString(file, 'prefix'), ...normalizeAuthFileTags(file.tags)]
          .join(' ')
          .toLowerCase()
          .includes(query);
      return providerMatch && runtimeMatch && searchMatch && (untaggedOnly ? !normalizeAuthFileTags(file.tags).length : !tagFilter || normalizeAuthFileTags(file.tags).includes(tagFilter));
    });
  }, [files, filter, providerFilter, signInRequiredKeys, statusFilter, tagFilter, untaggedOnly]);

  const pageCount = Math.max(1, Math.ceil(visibleFiles.length / pageSize));
  const currentPage = Math.min(page, pageCount);
  const pageFiles = useMemo(
    () => visibleFiles.slice((currentPage - 1) * pageSize, currentPage * pageSize),
    [currentPage, pageSize, visibleFiles],
  );
  const { historyByKey, windowsByKey } = useCredentialQuotaUsage(pageFiles, quotas);
  useEffect(() => setPage(1), [filter, providerFilter, statusFilter, tagFilter, untaggedOnly, pageSize]);
  useEffect(() => setPage((current) => Math.min(current, pageCount)), [pageCount]);

  const openCredentialModels = (file: AuthFile) => {
    const name = fileName(file);
    if (isOAuthCredentialFile(file)) {
      void openOauthModelSettings({
        provider: providerKey(file),
        label: providerName(file),
        scope: 'credential',
        name,
      });
    } else {
      setModelViewName(name);
    }
  };

  const copyModelId = async (modelId: string) => {
    try {
      await navigator.clipboard.writeText(modelId);
      setCopiedModelId(modelId);
      window.setTimeout(() => setCopiedModelId((current) => (current === modelId ? '' : current)), 1500);
    } catch {
      setOauthModelError(t('common.copyFailed'));
    }
  };

  const openDetails = (key: string, tab?: AuthFileDetailTab) => {
    setDetailTarget((current) => (current?.key === key && !tab ? null : { key, tab }));
  };

  const handleUpload = async (event: ChangeEvent<HTMLInputElement>) => {
    const selected = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = '';
    if (selected.length === 0) return;
    setBusy(true);
    setError('');
    let uploaded = 0;
    const failures: string[] = [];
    for (const file of selected) {
      try {
        await managementApi.uploadAuthFile(file);
        uploaded += 1;
      } catch (requestError) {
        failures.push(`${file.name}：${String(requestError)}`);
      }
    }
    try {
      await loadFiles();
      if (uploaded > 0) showNotice({ key: 'authFiles.uploaded', variables: { count: uploaded } });
      if (failures.length > 0) setError(t('authFiles.uploadFailed', { count: failures.length, errors: failures.join('; ') }));
    } catch (requestError) {
      setError(String(requestError));
    } finally {
      setBusy(false);
    }
  };

  const refreshToken = async (file: AuthFile) => {
    if (refreshPending.current || busy || loading) return;
    refreshPending.current = true;
    setBusy(true);
    setError('');
    try {
      await refreshCredential(file);
      if (!mountedRef.current) return;
      showNotice({ key: 'authFiles.operations.done', variables: { success: 1, failed: 0 } });
      await loadFiles(false);
    } catch (reason) { if (mountedRef.current) setError(String(reason)); }
    finally { refreshPending.current = false; if (mountedRef.current) setBusy(false); }
  };

  const reauth = useCredentialReauth();
  const lastReauthRevision = useRef(reauth.completedRevision);
  useEffect(() => {
    if (reauth.completedRevision === lastReauthRevision.current) return;
    lastReauthRevision.current = reauth.completedRevision;
    void loadFiles(false);
  }, [loadFiles, reauth.completedRevision]);

  const signInAgain = async (file: AuthFile) => {
    if (reauth.pending) return;
    const name = shownName(file);
    feedback.clearNotice();
    setError('');
    const result = await reauth.signInAgain(file, files);
    if (!mountedRef.current || result.status === 'cancelled') return;
    lastReauthRevision.current = getCredentialReauthSnapshot().completedRevision;
    if (result.status === 'success') {
      showNotice({ key: result.replacedFile ? 'authFiles.signIn.successReplaced' : 'authFiles.signIn.success', variables: { name } }, 'success');
      await loadFiles(false);
    } else if (result.status === 'identity-changed') {
      setError(t('authFiles.signIn.identityChanged', { name, observed: privacy.text(result.observedAccount, [result.observedAccount]) }));
      await loadFiles(false);
    } else if (result.status === 'ambiguous') {
      setError(t('authFiles.signIn.ambiguous', { name }));
      await loadFiles(false);
    } else if (result.status === 'unconfirmed') {
      setError(t('authFiles.signIn.unconfirmed', { name }));
      await loadFiles(false);
    } else {
      setError(t('authFiles.signIn.failed', { name, error: result.error || t('oauth.authFailed') }));
    }
  };

  const toggleStatus = async (file: AuthFile) => {
    feedback.clearNotice();
    setBusy(true);
    setError('');
    try {
      await setOAuthCredentialFileDisabled(file, !readBoolean(file, 'disabled'));
      await loadFiles(false);
    } catch (requestError) {
      setError(String(requestError));
    } finally {
      setBusy(false);
    }
  };

  const deleteFile = async (file: AuthFile) => {
    const name = fileName(file);
    if (isRuntimeOnly(file)) {
      setError(t('authFiles.runtimeDeleteError'));
      return;
    }
    if (!await askConfirmation({ title: t('common.delete'), message: t('authFiles.deleteConfirm', { name: shownName(file) }), confirmText: t('common.delete'), variant: 'danger' })) return;
    setBusy(true);
    setError('');
    try {
      await managementApi.delete('/credentials', { query: { name } });
      showNotice({ key: 'authFiles.deleted' });
      await loadFiles();
    } catch (requestError) {
      setError(String(requestError));
    } finally {
      setBusy(false);
    }
  };

  const openAuthFilesDirectory = async () => {
    setBusy(true);
    setError('');
    try {
      await managementApi.openAuthFilesDirectory();
    } catch (requestError) {
      setError(String(requestError));
    } finally {
      setBusy(false);
    }
  };

  const copyName = async (name: string) => {
    try {
      await navigator.clipboard.writeText(name);
      setCopied(name);
      window.setTimeout(() => setCopied((current) => (current === name ? '' : current)), 1500);
    } catch {
      setError(t('common.copyFailed'));
    }
  };

  const disabledCount = files.filter((file) => readBoolean(file, 'disabled')).length;
  const signInCount = signInRequiredKeys.size;
  const runtimeCount = files.filter(isRuntimeOnly).length;
  const problemCount = useMemo(
    () => files.filter((file) => !readBoolean(file, 'disabled') && (
      ['error', 'warning'].includes(authFileHealth(file).tone)
      || (Array.isArray(file.cooldowns) && file.cooldowns.length > 0)
      || signInRequiredKeys.has(quotaKey(file))
    )).length,
    [files, signInRequiredKeys],
  );
  const providerPills = useMemo(() => {
    const counts = new Map<string, { label: string; rawKey: string; count: number; pluginHint?: string }>();
    files.forEach((file) => {
      const label = providerName(file);
      const rawKey = providerKey(file);
      const existing = counts.get(label);
      if (existing) {
        existing.count += 1;
      } else {
        counts.set(label, {
          label,
          rawKey,
          count: 1,
          pluginHint: readString(file, 'quota_plugin_id', 'quotaPluginId') || undefined,
        });
      }
    });
    return Array.from(counts.values()).sort((a, b) => a.label.localeCompare(b.label));
  }, [files]);
  const toolsMenuItems = useMemo<DropdownMenuItem[]>(() => [
    {
      key: 'oauth-models',
      label: t('authFiles.models.toolbarButton'),
      icon: <Settings2 size={14} aria-hidden="true" />,
      disabled: loading || busy || oauthModelSaving || oauthModelProviders.length === 0,
      onSelect: () => {
        const provider = oauthModelProviders.find((item) => item.label === providerFilter) ?? oauthModelProviders[0];
        if (provider) void openOauthModelSettings({ ...provider, scope: 'provider' });
      },
    },
    ...(capabilities.canOpenFileManager ? [{
      key: 'open-dir',
      label: t('authFiles.openDirectory'),
      icon: <FolderOpen size={14} aria-hidden="true" />,
      disabled: busy,
      onSelect: () => { void openAuthFilesDirectory(); },
    } satisfies DropdownMenuItem] : []),
    {
      key: 'quota-overview',
      label: t('ui.ux.openQuotaOverview'),
      icon: <Gauge size={14} aria-hidden="true" />,
      separatorBefore: true,
      onSelect: () => {
        window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'quota' }));
      },
    },
  ], [busy, capabilities.canOpenFileManager, loading, oauthModelProviders, oauthModelSaving, providerFilter, t]);

  return (
    <section className="page management-page auth-files-page">
      {confirmationDialog}
      <header className="auth-files-heading">
        <div>
          <h2>{t('authFiles.title')}</h2>
          <p>{t('authFiles.summary', { files: files.length, disabled: disabledCount })}</p>
          {problemCount > 0 ? (
            <button
              type="button"
              className="auth-heading-attention-pill"
              aria-pressed={statusFilter === 'problem'}
              onClick={() => setStatusFilter((current) => (current === 'problem' ? 'all' : 'problem'))}
            >
              {t('ui.credQuota.attentionCount', { count: problemCount })}
            </button>
          ) : null}
        </div>
        <div className="auth-files-heading-actions">
          <button type="button" className="secondary-button small-button ghost" disabled={busy || loading} onClick={() => { setBatchScope(new Set(visibleFiles.map(quotaKey))); setBatchOpen(true); }}>{t('authFiles.operations.title')}</button>
          <button type="button" className="secondary-button small-button ghost" disabled={busy || loading} onClick={() => setTagManagerOpen(true)}>{t('authFiles.tags.manage')}</button>
          <div className="auth-files-tools-wrap" ref={toolsWrapRef}>
            <button
              ref={toolsTriggerRef}
              type="button"
              className="secondary-button small-button ghost"
              aria-haspopup="menu"
              aria-expanded={toolsMenuOpen}
              onClick={() => setToolsMenuOpen((current) => !current)}
            >
              <Settings2 size={14} aria-hidden="true" />
              {t('ui.credQuota.toolsMenu')}
              <ChevronDown size={13} aria-hidden="true" />
            </button>
            <DropdownMenu
              open={toolsMenuOpen}
              onClose={() => setToolsMenuOpen(false)}
              triggerRef={toolsTriggerRef}
              containerRef={toolsWrapRef}
              ariaLabel={t('ui.credQuota.toolsMenu')}
              portal
              items={toolsMenuItems}
            />
          </div>
          <span className="auth-heading-divider" aria-hidden="true" />
          <button type="button" className="secondary-button small-button ghost" onClick={() => void loadFiles()} disabled={loading || busy}>
            <RefreshCw size={15} className={loading ? 'spin' : ''} />{t('authFiles.toolbar.refreshList')}
          </button>
          {(() => {
            const isFiltered = Boolean(filter.trim() || tagFilter || untaggedOnly || providerFilter !== 'all' || statusFilter !== 'all');
            const scopeFiles = isFiltered ? visibleFiles : files;
            const queryableCount = scopeFiles.filter((file) => !readBoolean(file, 'disabled') && hasQuota(file)).length;
            return (
              <button type="button" className="secondary-button small-button" onClick={() => void refreshAllQuotas(scopeFiles)} disabled={loading || busy || quotaRefreshing || queryableCount === 0}>
                <RefreshCw size={15} className={quotaRefreshing ? 'spin' : ''} />
                {isFiltered ? t('ui.ux.refreshFilteredQuota', { count: queryableCount }) : t('authFiles.toolbar.refreshQuota')}
              </button>
            );
          })()}
          <button type="button" className="primary-button small-button" onClick={() => fileInputRef.current?.click()} disabled={busy}>
            <Import size={15} />{t('authFiles.import')}
          </button>
          <input ref={fileInputRef} type="file" accept=".json,application/json" multiple hidden onChange={(event) => void handleUpload(event)} />
        </div>
      </header>

      {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
      {signInCount > 0 ? (
        <Notice tone="warn" className="auth-signin-banner" title={t('authFiles.signIn.bannerTitle', { count: signInCount })}
          action={statusFilter !== 'problem' ? (
            <button type="button" className="secondary-button compact-button" onClick={() => setStatusFilter('problem')}>{t('authFiles.signIn.showAccounts')}</button>
          ) : null}>
          <p>{t('authFiles.signIn.bannerBody')}</p>
        </Notice>
      ) : null}

      <section className="panel surface-bare auth-files-panel real-auth-files-panel">
        {providerPills.length > 1 ? (
          <div className="auth-provider-strip" role="group" aria-label={t('authFiles.filter.allProviders')}>
            <button
              type="button"
              className="auth-provider-pill"
              aria-pressed={providerFilter === 'all'}
              onClick={() => setProviderFilter('all')}
            >
              <span>{t('quota.filter.all')}</span>
              <span className="auth-provider-pill-count">{files.length}</span>
            </button>
            {providerPills.map((item) => {
              const pillIcon = resolveProviderIcon(item.rawKey, providerIcons, findPluginLogo(plugins, item.rawKey, item.pluginHint ?? ''));
              return (
                <button
                  key={item.label}
                  type="button"
                  className="auth-provider-pill"
                  aria-pressed={providerFilter === item.label}
                  onClick={() => setProviderFilter((current) => (current === item.label ? 'all' : item.label))}
                >
                  {pillIcon.kind === 'builtin' ? (
                    <img
                      src={pillIcon.src}
                      alt=""
                      data-provider={item.rawKey}
                      data-monochrome={item.rawKey === 'kimi' || item.rawKey === 'xai' || item.rawKey === 'openai' || item.rawKey === 'copilot' ? 'true' : undefined}
                      className={item.rawKey === 'devin' ? 'devin-logo' : undefined}
                    />
                  ) : (
                    <PluginLogo src={pillIcon.kind === 'plugin' ? pillIcon.src : ''} size={14} className="auth-provider-pill-logo" />
                  )}
                  <span>{item.label}</span>
                  <span className="auth-provider-pill-count">{item.count}</span>
                </button>
              );
            })}
          </div>
        ) : null}
        <div className="auth-files-toolbar">
          <SearchInput
            size="compact"
            containerClassName="auth-files-search"
            value={filter}
            onChange={setFilter}
            placeholder={t('authFiles.searchPlaceholder')}
            aria-label={t('authFiles.searchPlaceholder')}
          />
          <div className="auth-files-filters">
          <Select value={untaggedOnly ? untaggedFilterValue : tagFilter} onChange={(event) => { setUntaggedOnly(event.currentTarget.selectedIndex === 1); setTagFilter(event.currentTarget.selectedIndex === 1 ? '' : event.currentTarget.value); }} aria-label={t('authFiles.tags.label')}>
            <option value="">{t('authFiles.tags.all')}</option>
            <option value={untaggedFilterValue}>{t('authFiles.tags.untagged')} ({files.filter(file => !normalizeAuthFileTags(file.tags).length).length})</option>
            {tags.map(tag => <option key={tag} value={tag}>{privacy.text(tag, tagIdentities)} ({tagCounts.get(tag) ?? 0})</option>)}
          </Select>
          {tagFilter || untaggedOnly ? (
            <button
              type="button"
              className="filter-chip auth-active-tag-badge"
              onClick={() => { setTagFilter(''); setUntaggedOnly(false); }}
              title={t("authFiles.tags.filterClear")}
              aria-label={t("authFiles.tags.filterClear")}
            >
              <span>{untaggedOnly ? t('authFiles.tags.untagged') : privacy.text(tagFilter, tagIdentities)}</span>
              <X size={12} aria-hidden="true" />
            </button>
          ) : null}
          <Select value={providerFilter} onChange={(event) => setProviderFilter(event.currentTarget.value)} aria-label={t('authFiles.filter.allProviders')}>
            <option value="all">{t('authFiles.filter.allProviders')}</option>
            {providers.map((provider) => <option key={provider} value={provider}>{provider}</option>)}
          </Select>
          <Select value={statusFilter} onChange={(event) => setStatusFilter(event.currentTarget.value as typeof statusFilter)} aria-label={t('authFiles.filter.allStatuses')}>
            <option value="all">{t('authFiles.filter.allStatuses')}</option>
            <option value="enabled">{t('authFiles.filter.enabled')}</option>
            <option value="disabled">{t('authFiles.filter.disabled')}</option>
            <option value="problem">{t('authFiles.filter.problem')}</option>
            <option value="runtime">{t('authFiles.filter.runtime')}</option>
          </Select>
          </div>
          <CardLayoutSwitch className="auth-files-layout-control" value={layout} onChange={setLayout} />
        </div>

        {loading ? (
          <ResourceSkeleton variant="rows" rows={4} label={t('authFiles.loading')} />
        ) : visibleFiles.length === 0 ? (
          <EmptyState
            className="management-empty"
            icon={<FileDown size={24} />}
            title={files.length ? t('authFiles.empty.filtered') : t('authFiles.empty.none')}
            action={
              files.length ? (
                <button
                  type="button"
                  className="secondary-button compact-button"
                  onClick={() => {
                    setFilter('');
                    setTagFilter('');
                    setUntaggedOnly(false);
                    setProviderFilter('all');
                    setStatusFilter('all');
                  }}
                >
                  {t('ui.ux.clearFilters')}
                </button>
              ) : onOpenSignIn ? (
                <button type="button" className="primary-button compact-button" onClick={onOpenSignIn}>
                  {t('ui.ux.homeQuickStartOAuth')}
                </button>
              ) : undefined
            }
          >
            {files.length ? t('authFiles.empty.tryFilter') : t('authFiles.empty.upload')}
          </EmptyState>
        ) : (
          <div className="auth-file-table-scroll">
          <div className="auth-file-list-head" aria-hidden="true">
            <span>{t('authFiles.list.credential')}</span>
            <span>{t('authFiles.list.plan')}</span><span>{t('authFiles.list.status')}</span>
            <span>{t('authFiles.list.recent')}</span><span title={t('authFiles.requests.totalsHint')}>{t('authFiles.usage.title')}</span>
            <span>{t('authFiles.list.quota')}</span>
            <span>{t('authFiles.list.actions')}</span>
          </div>
          <CardLayoutGrid layout={layout} className="auth-file-card-grid" role="list" aria-label={t('authFiles.title')} columns={credentialColumns}
            heights={pageFiles.map((file) => settledHeight(quotaKey(file), estimateCredentialCardHeight({
              quota: quotas[quotaKey(file)] ?? idleQuota(),
              tags: normalizeAuthFileTags(file.tags).length > 0,
              cooldown: Boolean(normalizeAuthFileCooldowns(file.cooldowns, receivedAtMs, observedAt)?.records?.length),
              expanded: false,
              glance: layout === 'compact' && !openGlances.has(quotaKey(file)),
            }), (quotas[quotaKey(file)] ?? idleQuota()).status === 'loading'))}>
            {pageFiles.map((file) => {
              const name = fileName(file);
              const key = quotaKey(file);
              const icon = resolveProviderIcon(providerKey(file), providerIcons, findPluginLogo(plugins, providerKey(file), readString(file, 'quota_plugin_id', 'quotaPluginId')));
              const disabled = readBoolean(file, 'disabled');
              const priority = parseAuthFilePriority(file.priority) ?? 0;
              const identities = authFileIdentities(file);
              const identity = privacy.text(readString(file, 'email', 'project_id', 'label'), identities);
              const displayName = privacy.text(name, identities);
              const quota = quotas[quotaKey(file)] ?? idleQuota();
              const quotaProvider = quotaProviderForFile(file);
              const metadata = providerKey(file) === 'codex' ? resolveCodexMetadata(file) : undefined;
              const plan = quota.plan || metadata?.plan || readString(file, 'plan_type', 'plan');
              const expiry = quota.status === 'success' ? quota.subscriptionActiveUntil : metadata?.subscriptionActiveUntil;
              const expiryMs = quotaResetInstant(expiry);
              const health = authFileHealth(file);
              const cooldownSnapshot = normalizeAuthFileCooldowns(file.cooldowns, receivedAtMs, observedAt);
              const hasCooldown = Boolean(cooldownSnapshot?.records?.length);
              // A suspension is terminal, so it keeps its own strip even without
              // cooldown data; its long prose belongs on that line, not in the badge.
              const suspended = health.suspension !== undefined;
              const showCooldown = hasCooldown || cooldownSnapshot?.records === null || suspended;
              const needsSignIn = signInRequiredKeys.has(key);
              const signingIn = reauth.pending === name;
              const statusLabel = needsSignIn ? t('authFiles.signIn.required')
                : hasCooldown && !health.disabled ? t('authFiles.list.cooling')
                : health.label === 'authFiles.health.active' ? t('authFiles.list.available')
                  : suspended ? t('authFiles.status.disabled') : t(health.label);
              const expanded = detailTarget?.key === key;
              const detailsId = `auth-file-details-${encodeURIComponent(key)}`;
              const cooldownResetIndex = authFileCooldownResetIndex(file);
              const resettingCooldown = Boolean(cooldownResetIndex && cooldownResetting.has(cooldownResetIndex));
              const glance = layout === 'compact' && !openGlances.has(key);
              const lowest = glance ? lowestQuotaRow(quota) : null;
              return (
                <article className={`auth-file-card surface-card ${disabled ? 'is-disabled' : ''}`} key={key} role="listitem" aria-label={identity || displayName} data-glance={glance ? '' : undefined}>
                  <div className="auth-credential-row">
                  <header className={`auth-card-header auth-list-cell ${identity ? '' : 'filename-only'}`}>
                    {icon.kind === 'builtin'
                      ? <img
                          src={icon.src}
                          alt=""
                          data-provider={providerKey(file)}
                          data-monochrome={providerKey(file) === 'kimi' || providerKey(file) === 'xai' || providerKey(file) === 'openai' || providerKey(file) === 'copilot' ? 'true' : undefined}
                          className={providerKey(file) === 'devin' ? 'provider-logo devin-logo' : 'provider-logo'}
                        />
                      : <PluginLogo src={icon.kind === 'plugin' ? icon.src : ''} size={35} />}
                    <div className="auth-card-identity">
                      <strong title={identity || displayName}>{identity || displayName}</strong>
                      {glance ? <span className="auth-card-glance-line">{plan ? <span className="auth-card-glance-plan" title={plan}>{plan}</span> : null}{lowest ? <span title={`${lowest.label} · ${t('authFiles.settings.quotaRemaining')}`}>{lowest.label} {Math.round(Math.max(0, Math.min(100, lowest.remainingPercent ?? 0)))}%</span> : null}</span> : null}
                      {glance ? <CodexQuotaUpdatedAt file={file} quota={quota} /> : null}
                      <span className="auth-card-filename" title={displayName}>{identity ? displayName : providerName(file)}</span>
                      {normalizeAuthFileTags(file.tags).length > 0 ? <div className="auth-card-tags-container">
                        <div className="auth-file-tags" role="group" aria-label={t("authFiles.tags.label")}>
                          {normalizeAuthFileTags(file.tags).map((tag) => (
                            <button
                              key={tag}
                              type="button"
                              className={`filter-chip auth-tag-chip ${tagFilter === tag ? "active" : ""}`}
                              onClick={(e) => {
                                e.stopPropagation();
                                setUntaggedOnly(false);
                                setTagFilter((current) => (current === tag ? "" : tag));
                              }}
                              title={t(tagFilter === tag ? "authFiles.tags.filterClear" : "authFiles.tags.filterBy", {
                                tag: privacy.text(tag, identities),
                              })}
                              aria-pressed={tagFilter === tag}
                            >
                              <span>{privacy.text(tag, identities)}</span>
                            </button>
                          ))}
                        </div>
                      </div> : null}
                      {isRuntimeOnly(file) ? <span className="auth-card-provider">{t('authFiles.runtime')}</span> : null}
                    </div>
                  </header>
                  <div className="auth-list-cell auth-list-plan" data-label={t('authFiles.list.plan')}>
                    {plan ? <span title={plan}>{plan}</span> : null}
                    {expiryMs !== undefined ? <small title={t('authFiles.list.expiry', { time: formatDate(new Date(expiryMs).toISOString()) })}>{expiryMs <= now ? t('authFiles.list.expired') : t('authFiles.list.daysRemaining', { count: Math.ceil((expiryMs - now) / 86_400_000) })}</small> : null}
                    {priority !== 0 ? <small className="auth-priority-meta">{t('authFiles.priority.button', { priority })}</small> : null}
                  </div>
                  <div className="auth-list-cell auth-list-status" data-label={t('authFiles.list.status')}>
                    <span className={`auth-status-badge ${needsSignIn ? 'error' : hasCooldown && !health.disabled ? 'warning' : health.tone}`} title={needsSignIn && health.message ? health.message : statusLabel}>{statusLabel}</span>
                    {layout === 'compact' ? <button type="button" className="secondary-button tiny-button auth-card-glance-toggle" onClick={() => toggleGlance(key)} aria-expanded={!glance}
                      aria-label={`${t(glance ? 'cardLayout.details.show' : 'cardLayout.details.hide')}: ${identity || displayName}`} title={t(glance ? 'cardLayout.details.show' : 'cardLayout.details.hide')}>
                      <ChevronDown size={14} aria-hidden="true" />
                    </button> : null}
                  </div>
                  <div className="auth-list-cell auth-list-recent" data-label={t('authFiles.list.recent')}><AuthFileRequestStatus file={file} compact /></div>
                  <div className="auth-list-cell auth-list-usage" data-label={t('authFiles.usage.title')}><AuthFileUsageSummary file={file} history={historyByKey[key]} /></div>
                  <div className="auth-list-cell auth-list-quota" data-label={t('authFiles.list.quota')}>
                    {quotaProvider ? (
                      <AuthFileQuotaPanel
                        compact
                        dense
                        quota={quota}
                        file={file}
                        disabled={busy || disabled}
                        windowUsage={windowsByKey[key]}
                        onInspectWindow={() => openDetails(key, 'quota')}
                        onRefresh={() => void refreshQuota(file)}
                        onReset={quotaProvider === 'codex' || quotaProvider === 'claude' ? () => void resetQuota(file, queriedQuotas[key] ?? idleQuota()) : undefined}
                      />
                    ) : <span className="auth-list-muted">{t('authFiles.list.noQuota')}</span>}
                    <QuotaActionFeedback quota={quota} name={displayName} />
                  </div>
                  {needsSignIn || showCooldown ? (
                    <div className="auth-list-cell auth-list-alerts">
                      {needsSignIn ? (
                        <div className="auth-signin-strip" role="group" aria-label={t('authFiles.signIn.required')}>
                          <LogIn size={15} aria-hidden="true" />
                          <span>{signingIn ? t('authFiles.signIn.waiting') : t('authFiles.signIn.hint')}</span>
                          {signingIn && reauth.openFailure?.name === name ? (
                            <button type="button" className="secondary-button small-button" onClick={() => {
                              const url = reauth.openFailure?.url ?? '';
                              void navigator.clipboard.writeText(url).then(() => showNotice({ key: 'oauth.linkCopied' }, 'success'), () => setError(t('common.copyFailed')));
                            }}>{t('authFiles.signIn.copyLink')}</button>
                          ) : null}
                          {signingIn ? (
                            <button type="button" className="secondary-button small-button" onClick={reauth.cancel}>{t('common.cancel')}</button>
                          ) : canReauthenticate(file) ? (
                            <button type="button" className="primary-button small-button" disabled={busy || Boolean(reauth.pending)}
                              aria-label={`${t('authFiles.signIn.action')}: ${identity || displayName}`} onClick={() => void signInAgain(file)}>
                              <LogIn size={14} aria-hidden="true" />{t('authFiles.signIn.action')}
                            </button>
                          ) : null}
                        </div>
                      ) : null}
                      {showCooldown ? <AuthFileHealthStatus compact file={file} receivedAtMs={receivedAtMs} observedAt={observedAt}
                        resetting={resettingCooldown} resetDisabled={busy || loading}
                        onReset={cooldownResetIndex ? () => void resetCooldown(file) : undefined} /> : null}
                    </div>
                  ) : null}
                  <CredentialCardActions
                    identity={identity || displayName} disabled={disabled} busy={busy} resettingCooldown={resettingCooldown}
                    oauth={isOAuthCredentialFile(file)} runtimeOnly={isRuntimeOnly(file)} hasProvider={Boolean(providerKey(file))}
                    canRefresh={Boolean(quotaProvider)} refreshing={quota.status === 'loading'}
                    expanded={expanded} detailsId={detailsId}
                    onRefresh={() => void refreshQuota(file)} onSettings={() => setSettingsName(name)}
                    onModels={() => openCredentialModels(file)} onDelete={() => void deleteFile(file)}
                    onToggle={() => void toggleStatus(file)} onDetails={() => openDetails(key)} />
                  </div>
                </article>
              );
            })}
          </CardLayoutGrid>
          </div>
        )}
        {!loading && visibleFiles.length > 0 && files.length > 10 ? <nav className="auth-list-pagination" aria-label={t('authFiles.title')}>
          <span>{t('authFiles.list.pageSummary', { page: currentPage, pages: pageCount, start: (currentPage - 1) * pageSize + 1, end: Math.min(currentPage * pageSize, visibleFiles.length), total: visibleFiles.length })}</span>
          <label>{t('authFiles.list.pageSize')}<Select value={pageSize} onChange={(event) => setPageSize(Number(event.currentTarget.value))}>
            {[10, 20, 50].map((size) => <option key={size} value={size}>{t('authFiles.list.perPage', { count: size })}</option>)}
          </Select></label>
          <button type="button" className="secondary-button small-button" disabled={currentPage === 1} onClick={() => setPage(currentPage - 1)}><ChevronLeft size={14} aria-hidden="true" />{t('authFiles.list.previous')}</button>
          <button type="button" className="secondary-button small-button" disabled={currentPage === pageCount} onClick={() => setPage(currentPage + 1)}>{t('authFiles.list.next')}<ChevronRight size={14} aria-hidden="true" /></button>
        </nav> : null}
      </section>
      {runtimeCount > 0 ? <p className="page-footnote">{t('authFiles.runtimeFootnote', { count: runtimeCount })}</p> : null}

      {batchOpen ? <AuthFileBatchDialog files={files.filter(file => batchScope.has(quotaKey(file)))} onClose={() => setBatchOpen(false)} onChanged={() => loadFiles(false)} /> : null}
      {tagManagerOpen ? <CredentialTagManager files={files} onClose={() => setTagManagerOpen(false)} onChanged={() => loadFiles(false)} onFilter={tag => {
        setTagFilter(tag ?? ''); setUntaggedOnly(tag === null); setTagManagerOpen(false);
      }} /> : null}
      {settingsName ? <AuthFileSettingsDialog key={settingsName} name={settingsName} displayName={shownNameFor(settingsName)} provider={providerKey(files.find((file) => fileName(file) === settingsName) ?? {})}
          existingTags={tags} existingTagCounts={tagCounts} onClose={() => { setSettingsName(null); void loadFiles(false); }} onSaved={() => {
        showNotice({ key: 'authFiles.settings.updated', variables: { name: shownNameFor(settingsName) } });
        setSettingsName(null);
        void loadFiles(false);
      }} /> : null}

      {modelViewName ? <AuthFileModelsDialog name={modelViewName} displayName={shownNameFor(modelViewName)} onClose={() => setModelViewName(null)} /> : null}

      {(() => {
        if (!detailTarget) return null;
        const targetFile = files.find((item) => quotaKey(item) === detailTarget.key);
        if (!targetFile) return null;
        const targetName = fileName(targetFile);
        const targetKey = quotaKey(targetFile);
        const targetQuota = quotas[targetKey] ?? idleQuota();
        const targetQuotaProvider = quotaProviderForFile(targetFile);
        const targetIcon = resolveProviderIcon(providerKey(targetFile), providerIcons, findPluginLogo(plugins, providerKey(targetFile), readString(targetFile, 'quota_plugin_id', 'quotaPluginId')));
        const targetCooldownIndex = authFileCooldownResetIndex(targetFile);
        const targetResettingCooldown = Boolean(targetCooldownIndex && cooldownResetting.has(targetCooldownIndex));
        return (
          <AuthFileDetailDrawer
            id={`auth-file-details-${encodeURIComponent(targetKey)}`}
            file={targetFile}
            providerLabel={providerName(targetFile)}
            iconNode={targetIcon.kind === 'builtin'
              ? <img
                  src={targetIcon.src}
                  alt=""
                  data-provider={providerKey(targetFile)}
                  data-monochrome={providerKey(targetFile) === 'kimi' || providerKey(targetFile) === 'xai' || providerKey(targetFile) === 'openai' || providerKey(targetFile) === 'copilot' ? 'true' : undefined}
                  className={providerKey(targetFile) === 'devin' ? 'provider-logo devin-logo' : 'provider-logo'}
                />
              : <PluginLogo src={targetIcon.kind === 'plugin' ? targetIcon.src : ''} size={36} />}
            quota={targetQuota}
            quotaTimestamp={<CodexQuotaUpdatedAt file={targetFile} quota={targetQuota} />}
            initialTab={detailTarget.tab}
            initialHistory={historyByKey[targetKey]}
            initialWindows={windowsByKey[targetKey]}
            receivedAtMs={receivedAtMs}
            observedAt={observedAt}
            busy={busy}
            copied={copied === targetName}
            needsSignIn={signInRequiredKeys.has(targetKey)}
            signingIn={reauth.pending === targetName}
            canSignIn={canReauthenticate(targetFile)}
            resettingCooldown={targetResettingCooldown}
            onClose={() => setDetailTarget(null)}
            onRefreshQuota={() => void refreshQuota(targetFile)}
            onResetQuota={targetQuotaProvider === 'codex' || targetQuotaProvider === 'claude' ? () => void resetQuota(targetFile, queriedQuotas[targetKey] ?? idleQuota()) : undefined}
            onRefreshToken={() => void refreshToken(targetFile)}
            onResetCooldown={targetCooldownIndex ? () => void resetCooldown(targetFile) : undefined}
            onSignIn={() => void signInAgain(targetFile)}
            onCancelSignIn={reauth.cancel}
            onSettings={() => setSettingsName(targetName)}
            onModels={() => openCredentialModels(targetFile)}
            onCopy={() => void copyName(targetName)}
            onDelete={() => void deleteFile(targetFile)}
            onToggle={() => void toggleStatus(targetFile)}
          />
        );
      })()}

      {oauthModelTarget ? (
        <Dialog className="model-discovery-dialog auth-model-dialog" backdropClassName="model-discovery-backdrop" labelledBy="oauth-model-title" onClose={closeOauthModels} closeDisabled={oauthModelSaving} dismissOnBackdrop>
          <div className="model-discovery-header">
            <div>
              <h2 id="oauth-model-title">{t(oauthModelTarget.scope === 'credential' ? 'authFiles.models.title' : 'authFiles.models.globalButton')}</h2>
              {oauthModelTarget.scope === 'credential' ? (
                <span className="auth-model-target" title={shownNameFor(oauthModelTarget.name)}>{shownNameFor(oauthModelTarget.name)}</span>
              ) : (
                <label className="auth-model-provider">
                  <span>{t('authFiles.models.provider')}</span>
                  <Select value={oauthModelTarget.provider} disabled={oauthModelSaving} onChange={(event) => {
                    const provider = oauthModelProviders.find((item) => item.provider === event.currentTarget.value);
                    if (provider) void openOauthModelSettings({ ...provider, scope: 'provider' });
                  }}>
                    {oauthModelProviders.map((provider) => <option key={provider.provider} value={provider.provider}>{provider.label}</option>)}
                  </Select>
                </label>
              )}
              <span>{t(oauthModelTarget.scope === 'credential' ? 'authFiles.models.description' : 'authFiles.models.globalDescription', { provider: oauthModelTarget.label })}</span>
              {oauthModelTarget.scope === 'provider' ? <small className="auth-model-sync-hint" style={{ display: 'block', marginTop: '4px', color: 'var(--text-tertiary)' }}>{t('authFiles.models.syncHint')}</small> : null}
            </div>
            <button type="button" className="icon-button quiet" onClick={closeOauthModels} disabled={oauthModelSaving} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
          </div>

          <SearchInput
            autoFocus
            containerClassName="model-discovery-search"
            value={oauthModelSearch}
            onChange={setOauthModelSearch}
            placeholder={t('authFiles.models.search')}
            aria-label={t('authFiles.models.search')}
          />

          <div className="model-discovery-toolbar">
            <span>{t('authFiles.models.summary', { total: oauthModels.length, excluded: excludedOauthModelCount })}</span>
            <div>
              <button type="button" className="secondary-button small-button" onClick={() => setOauthModelsExcluded(oauthModels, true)} disabled={oauthModelLoading || oauthModelSaving || oauthModels.length === 0} title={t('authFiles.models.excludeAllHint')}>{t('authFiles.models.excludeAll')}</button>
              <button type="button" className="secondary-button small-button" onClick={() => setOauthModelsExcluded(oauthModels, false)} disabled={oauthModelLoading || oauthModelSaving || oauthModels.length === 0} title={t('authFiles.models.clearHint')}>{t('authFiles.models.clearSelected')}</button>
            </div>
          </div>

          <div className="surface-section model-discovery-content">
            {oauthModelLoading ? (
              <div className="model-discovery-message"><LoaderCircle size={20} className="spin" />{t('authFiles.models.loading')}</div>
            ) : oauthModelError && !oauthModelSettings ? (
              <div className="model-discovery-message error"><strong>{t('authFiles.models.loadFailed')}</strong><span>{oauthModelError}</span></div>
            ) : (
              <div className="model-discovery-results">
                <div>
                  {oauthModelError ? <MessageNotice message={oauthModelError} onDismiss={() => setOauthModelError('')} /> : null}
                  {oauthModelSettings?.catalogError ? <MessageNotice tone="info" message={t('authFiles.models.catalogUnavailable')} /> : null}
                </div>
                {visibleOauthModels.length === 0 ? (
                  <div className="model-discovery-message"><strong>{oauthModels.length ? t('authFiles.models.noMatch') : t('authFiles.models.empty')}</strong></div>
                ) : (
                  <div className="model-discovery-list">
                    {visibleOauthModels.map((model) => {
                      const wildcardRule = oauthExcludedRules.find((rule) => rule.includes('*') && modelMatchesRule(model.id, rule));
                      const checked = oauthExcludedRules.some((rule) => modelMatchesRule(model.id, rule));
                      return (
                        <label className={['model-discovery-row', checked ? 'selected' : '', wildcardRule ? 'rule-blocked' : ''].join(' ')} key={model.id}>
                          <Checkbox checked={checked} disabled={oauthModelSaving || Boolean(wildcardRule)} onChange={(event) => setOauthModelsExcluded([model], event.currentTarget.checked)} />
                          <span><strong title={model.id}>{model.id}</strong>{model.displayName ? <small title={model.displayName}>{model.displayName}</small> : null}{wildcardRule ? <small>{t('authFiles.models.wildcardBlocked', { rule: wildcardRule })}</small> : null}</span>
                          <button
                            type="button"
                            className="icon-button quiet tiny-button auth-model-copy-btn"
                            title={t('authFiles.models.copyModel')}
                            aria-label={`${t('authFiles.models.copyModel')}: ${model.id}`}
                            onClick={(event) => {
                              event.preventDefault();
                              event.stopPropagation();
                              void copyModelId(model.id);
                            }}
                          >
                            {copiedModelId === model.id ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                          </button>
                        </label>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
          </div>

          <label className="auth-model-rules" htmlFor="oauth-model-rules">
            <span>{t('authFiles.models.rulesLabel')}</span>
            <textarea id="oauth-model-rules" rows={3} spellCheck={false} value={oauthExcludedRulesText} disabled={oauthModelLoading || oauthModelSaving || !oauthModelSettings} onChange={(event) => setOauthExcludedRulesText(event.currentTarget.value)} placeholder={t('authFiles.models.rulesPlaceholder')} aria-describedby="oauth-model-rules-hint" />
            <small id="oauth-model-rules-hint">{t('authFiles.models.rulesHint')}</small>
          </label>

          <div className="model-discovery-actions">
            <button type="button" className="secondary-button" onClick={closeOauthModels} disabled={oauthModelSaving}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={() => void saveOauthModels()} disabled={oauthModelLoading || oauthModelSaving || !oauthModelSettings}>{oauthModelSaving ? t('common.saving') : t('authFiles.models.save', { count: oauthExcludedRules.length })}</button>
          </div>
        </Dialog>
      ) : null}
    </section>
  );
}
