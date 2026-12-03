import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Activity,
  AlertCircle,
  AlertTriangle,
  ArrowLeftRight,
  CheckCircle2,
  Download,
  FolderOpen,
  Hammer,
  HardDrive,
  Info,
  Layers,
  MessageSquare,
  Orbit,
  Package,
  Play,
  Plus,
  RefreshCw,
  Settings2,
  ShieldCheck,
  Sliders,
  Sparkles,
  Trash2,
  Wrench,
  X,
} from 'lucide-react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { Badge } from '../components/Badge';
import { Button, IconButton } from '../components/Button';
import { Checkbox } from '../components/Checkbox';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { SearchInput } from '../components/SearchInput';
import { SegmentedControl } from '../components/SegmentedControl';
import { SelectMenu, type SelectMenuOption } from '../components/SelectMenu';
import { Switch } from '../components/Switch';
import { Tabs, type TabItem } from '../components/Tabs';
import { useI18n } from '../i18n';
import {
  agyManageText,
  type AntigravityManageMessageKey,
} from '../i18n/antigravityManage';
import { open as openFileDialog, useRuntimeCapabilities } from '../services/platform';
import {
  DEFAULT_REASONING_EFFORTS,
  REASONING_EFFORT_OPTIONS,
  addAntigravityModels,
  buildAntigravityCopy,
  discoverAntigravityModels,
  downloadAntigravityElectron,
  getAntigravityBridgeStatus,
  launchAntigravityCopy,
  mergeAntigravityHistoryToOriginal,
  openAntigravityDirectory,
  removeAntigravityCopy,
  removeAntigravityModel,
  saveAntigravityBridgeSettings,
  testAntigravityModel,
  updateAntigravityModel,
  type AntigravityBridgeStatus,
  type ConnectionSource,
  type DiscoveredModel,
  type ModelTestResult,
  type PublicModelConnection,
  type WireMode,
} from '../services/antigravityBridge';
import './AntigravityManagePage.css';

type SubTab = 'models' | 'copy' | 'diagnostics';

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatNumber(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—';
  return value.toLocaleString();
}

function normalizeUrl(url: string): string {
  return url.trim().replace(/\/+$/, '');
}

export function AntigravityManagePage() {
  const { locale } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const { notice, revision, showNotice, clearNotice } = useAppNotice();
  const t = useCallback(
    (key: AntigravityManageMessageKey, vars?: Record<string, string | number>) =>
      agyManageText(key, locale, vars),
    [locale],
  );

  const [activeTab, setActiveTab] = useState<SubTab>('models');
  const [status, setStatus] = useState<AntigravityBridgeStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  // Add Models dialog state
  const [addDialogOpen, setAddDialogOpen] = useState(false);
  const [sourceKind, setSourceKind] = useState<ConnectionSource>('cpa');
  const [customBaseUrl, setCustomBaseUrl] = useState('');
  const [customApiKey, setCustomApiKey] = useState('');
  const [manualModelId, setManualModelId] = useState('');
  const [discovered, setDiscovered] = useState<DiscoveredModel[]>([]);
  const [discoveryQueried, setDiscoveryQueried] = useState(false);
  const [discovering, setDiscovering] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [modelFilter, setModelFilter] = useState('');

  // Model testing results keyed by connection id
  const [testResults, setTestResults] = useState<Record<string, ModelTestResult>>({});
  const [testingKey, setTestingKey] = useState<string | null>(null);

  // Edit model dialog
  const [editingModel, setEditingModel] = useState<PublicModelConnection | null>(null);
  const [editDisplayName, setEditDisplayName] = useState('');
  const [editContextK, setEditContextK] = useState('512');
  const [editWireMode, setEditWireMode] = useState<WireMode>('auto');
  const [editSupportsImages, setEditSupportsImages] = useState(true);
  const [editEfforts, setEditEfforts] = useState<string[]>([
    ...DEFAULT_REASONING_EFFORTS,
  ]);
  const [editError, setEditError] = useState<string | null>(null);

  // Copy settings inputs
  const [sourcePathDraft, setSourcePathDraft] = useState('');
  const [confirmRemoveCopy, setConfirmRemoveCopy] = useState(false);
  const [syncHistoryDialogOpen, setSyncHistoryDialogOpen] = useState(false);

  const syncDrafts = useCallback((next: AntigravityBridgeStatus) => {
    setSourcePathDraft(next.source.path);
  }, []);

  const refreshStatus = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const next = await getAntigravityBridgeStatus();
        setStatus(next);
        syncDrafts(next);
      } catch (error) {
        showNotice(errorMessage(error), 'error');
      } finally {
        setLoading(false);
      }
    },
    [showNotice, syncDrafts],
  );

  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus]);

  const filteredDiscovered = useMemo(() => {
    const q = modelFilter.trim().toLowerCase();
    if (!q) return discovered;
    return discovered.filter((m) => m.id.toLowerCase().includes(q));
  }, [discovered, modelFilter]);

  const connectedModelIds = useMemo(() => {
    const ids = new Set<string>();
    if (!status) return ids;
    const normalizedCustom = normalizeUrl(customBaseUrl);
    for (const conn of status.connections) {
      if (conn.source !== sourceKind) continue;
      if (
        sourceKind === 'custom'
        && normalizedCustom
        && normalizeUrl(conn.baseUrl) !== normalizedCustom
      ) {
        continue;
      }
      ids.add(conn.model);
    }
    return ids;
  }, [status, sourceKind, customBaseUrl]);

  const visibleSelectedCount = useMemo(
    () => filteredDiscovered.filter((m) => selectedIds.has(m.id)).length,
    [filteredDiscovered, selectedIds],
  );

  const allVisibleSelected =
    filteredDiscovered.length > 0
    && visibleSelectedCount === filteredDiscovered.length;
  const someVisibleSelected =
    visibleSelectedCount > 0 && !allVisibleSelected;

  const cpaKeyOptions: SelectMenuOption[] = useMemo(
    () =>
      (status?.cpa.availableKeys ?? []).map((item) => ({
        value: item.key,
        label: item.remark ? `${item.remark} (${item.masked})` : item.masked,
      })),
    [status?.cpa.availableKeys],
  );

  const wireModeOptions: SelectMenuOption[] = useMemo(
    () => [
      { value: 'auto', label: t('wireAuto') },
      { value: 'chat_completions', label: t('wireChat') },
      { value: 'responses', label: t('wireResponses') },
    ],
    [t],
  );

  const sourceSegmentItems = useMemo(
    () => [
      { value: 'cpa' as const, label: t('sourceCpa') },
      { value: 'custom' as const, label: t('sourceCustom') },
    ],
    [t],
  );

  const fetchModelsFor = useCallback(
    async (
      targetSource: ConnectionSource,
      opts?: { cpaApiKey?: string; baseUrl?: string; apiKey?: string },
    ) => {
      if (targetSource === 'custom' && !(opts?.baseUrl ?? customBaseUrl).trim()) {
        return;
      }
      setDiscovering(true);
      setDiscoveryQueried(false);
      try {
        const models = await discoverAntigravityModels({
          source: targetSource,
          baseUrl: targetSource === 'custom' ? (opts?.baseUrl ?? customBaseUrl) : undefined,
          apiKey: targetSource === 'custom' ? (opts?.apiKey ?? customApiKey) : undefined,
          cpaApiKey:
            targetSource === 'cpa'
              ? (opts?.cpaApiKey ?? status?.cpa.selectedApiKey)
              : undefined,
        });
        setDiscovered(models);
        setSelectedIds(new Set());
        setDiscoveryQueried(true);
      } catch (error) {
        showNotice(errorMessage(error), 'error');
      } finally {
        setDiscovering(false);
      }
    },
    [customApiKey, customBaseUrl, showNotice, status?.cpa.selectedApiKey],
  );

  const openAddDialog = () => {
    setAddDialogOpen(true);
    setSelectedIds(new Set());
    setModelFilter('');
    setManualModelId('');
    if (sourceKind === 'cpa') {
      void fetchModelsFor('cpa');
    }
  };

  const handleSourceKindChange = (nextKind: ConnectionSource) => {
    if (nextKind === sourceKind) return;
    setSourceKind(nextKind);
    setDiscovered([]);
    setDiscoveryQueried(false);
    setSelectedIds(new Set());
    setModelFilter('');
    if (nextKind === 'cpa') {
      void fetchModelsFor('cpa');
    }
  };

  const handleAddSelected = async () => {
    if (busyAction || selectedIds.size === 0) return;
    const chosen = discovered.filter((m) => selectedIds.has(m.id));
    if (!chosen.length) return;
    setBusyAction('add-models');
    try {
      const next = await addAntigravityModels({
        source: sourceKind,
        baseUrl: sourceKind === 'custom' ? customBaseUrl : undefined,
        apiKey: sourceKind === 'custom' ? customApiKey : undefined,
        models: chosen.map((m) => ({
          id: m.id,
          reasoningEfforts: m.reasoningEfforts,
          contextTokens: m.contextTokens,
        })),
      });
      setStatus(next);
      syncDrafts(next);
      setSelectedIds(new Set());
      setAddDialogOpen(false);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleManualAdd = async () => {
    const id = manualModelId.trim();
    if (!id || busyAction) return;
    setBusyAction('manual-add');
    try {
      const next = await addAntigravityModels({
        source: sourceKind,
        baseUrl: sourceKind === 'custom' ? customBaseUrl : undefined,
        apiKey: sourceKind === 'custom' ? customApiKey : undefined,
        models: [{ id }],
      });
      setStatus(next);
      syncDrafts(next);
      setManualModelId('');
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleCpaKeyChange = async (key: string) => {
    if (busyAction || key === status?.cpa.selectedApiKey) return;
    setBusyAction('save-key');
    try {
      const next = await saveAntigravityBridgeSettings({ defaultCpaApiKey: key });
      setStatus(next);
      syncDrafts(next);
      if (addDialogOpen && sourceKind === 'cpa') {
        void fetchModelsFor('cpa', { cpaApiKey: key });
      }
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleToggleEnabled = async (conn: PublicModelConnection, enabled: boolean) => {
    if (busyAction) return;
    setBusyAction(`toggle:${conn.id}`);
    try {
      const next = await updateAntigravityModel({ id: conn.id, enabled });
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleRemoveModel = async (conn: PublicModelConnection) => {
    if (busyAction) return;
    setBusyAction(`remove:${conn.id}`);
    try {
      const next = await removeAntigravityModel(conn.id);
      setStatus(next);
      syncDrafts(next);
      setTestResults((prev) => {
        const copy = { ...prev };
        delete copy[conn.id];
        return copy;
      });
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleTestModel = async (conn: PublicModelConnection, mode: 'chat' | 'tools') => {
    if (testingKey) return;
    setTestingKey(`${conn.id}:${mode}`);
    try {
      const result = await testAntigravityModel(conn.id, mode);
      setTestResults((prev) => ({ ...prev, [conn.id]: result }));
    } catch (error) {
      setTestResults((prev) => ({
        ...prev,
        [conn.id]: {
          ok: false,
          mode,
          wireUsed: conn.wireMode,
          message: errorMessage(error),
          latencyMs: 0,
        },
      }));
    } finally {
      setTestingKey(null);
    }
  };

  const openEditDialog = (conn: PublicModelConnection) => {
    setEditingModel(conn);
    setEditDisplayName(conn.displayName ?? '');
    setEditContextK(String(Math.round(conn.contextTokens / 1000)));
    setEditWireMode(conn.wireMode);
    setEditSupportsImages(conn.supportsImages);
    setEditEfforts(conn.reasoningEfforts);
    setEditError(null);
  };

  const handleSaveEdit = async () => {
    if (!editingModel || busyAction) return;
    const contextK = Math.round(Number(editContextK));
    if (!Number.isFinite(contextK) || contextK < 8 || contextK > 10000) {
      setEditError(t('contextRangeError'));
      return;
    }
    setEditError(null);
    setBusyAction('save-edit');
    try {
      const next = await updateAntigravityModel({
        id: editingModel.id,
        displayName: editDisplayName,
        contextTokens: contextK * 1000,
        wireMode: editWireMode,
        supportsImages: editSupportsImages,
        reasoningEfforts: editEfforts,
      });
      setStatus(next);
      syncDrafts(next);
      setEditingModel(null);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleBrowsePath = async (kind: 'source' | 'electron') => {
    const picked = await openFileDialog({
      directory: kind === 'source',
      multiple: false,
      filters: kind === 'electron' ? [{ name: 'ZIP', extensions: ['zip'] }] : undefined,
    });
    if (!picked) return;
    setBusyAction(`save-${kind}`);
    try {
      const next = await saveAntigravityBridgeSettings(
        kind === 'source'
          ? { sourcePath: picked }
          : { electronArchivePath: picked },
      );
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleSaveSourceDraft = async () => {
    if (busyAction) return;
    setBusyAction('save-source');
    try {
      const next = await saveAntigravityBridgeSettings({ sourcePath: sourcePathDraft });
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleDownloadElectron = async () => {
    if (busyAction) return;
    setBusyAction('download-electron');
    try {
      const next = await downloadAntigravityElectron();
      setStatus(next);
      syncDrafts(next);
      showNotice(
        t('electronVerified', {
          name: next.electron.archiveName,
          size: ((next.electron.sizeBytes ?? 0) / (1024 * 1024)).toFixed(1),
        }),
        'success',
      );
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleBuildCopy = async () => {
    if (busyAction) return;
    setBusyAction('build-copy');
    try {
      const next = await buildAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
      showNotice(
        t('copyReady', { version: next.copy.metadata?.version ?? '' }),
        'success',
      );
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleRemoveCopy = async () => {
    setConfirmRemoveCopy(false);
    if (busyAction) return;
    setBusyAction('remove-copy');
    try {
      const next = await removeAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleLaunchCopy = async () => {
    if (busyAction) return;
    setBusyAction('launch-copy');
    try {
      const next = await launchAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const openSyncHistoryDialog = () => {
    setSyncHistoryDialogOpen(true);
    void refreshStatus(true);
  };

  const handleMergeHistoryToOriginal = async () => {
    if (!status) return;
    setBusyAction('merge-history');
    try {
      const res = await mergeAntigravityHistoryToOriginal();
      setStatus(res.status);
      syncDrafts(res.status);
      showNotice(
        res.mergedConversations > 0
          ? t('mergeHistoryDoneNotice', {
              merged: res.mergedConversations,
              skipped: res.skippedExisting,
            })
          : t('mergeHistoryNoneNotice', { skipped: res.skippedExisting }),
        res.mergedConversations > 0 ? 'success' : 'info',
      );
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const handleToggleSyncHistory = async () => {
    if (!status) return;
    const nextEnabled = !status.syncConversationHistory;
    setBusyAction('sync-history');
    try {
      const next = await saveAntigravityBridgeSettings({
        syncConversationHistory: nextEnabled,
      });
      setStatus(next);
      syncDrafts(next);
      setSyncHistoryDialogOpen(false);
      showNotice(
        next.copy.running
          ? t('syncHistoryRestartNotice')
          : nextEnabled
            ? t('syncHistoryEnabledNotice')
            : t('syncHistoryDisabledNotice'),
        'success',
      );
    } catch (error) {
      showNotice(errorMessage(error), 'error');
    } finally {
      setBusyAction(null);
    }
  };

  const connectedCount = status?.connections.length ?? 0;

  const tabItems: TabItem<SubTab>[] = useMemo(
    () => [
      {
        value: 'models',
        id: 'agy-tab-models',
        panelId: 'agy-panel-models',
        label: (
          <span className="agy-tab-label">
            <Layers size={14} aria-hidden="true" />
            <span>{t('tabModels')}</span>
            {connectedCount > 0 ? (
              <span className="agy-tab-count">{connectedCount}</span>
            ) : null}
          </span>
        ),
      },
      {
        value: 'copy',
        id: 'agy-tab-copy',
        panelId: 'agy-panel-copy',
        label: (
          <span className="agy-tab-label">
            <Package size={14} aria-hidden="true" />
            <span>{t('tabCopy')}</span>
          </span>
        ),
      },
      {
        value: 'diagnostics',
        id: 'agy-tab-diag',
        panelId: 'agy-panel-diag',
        label: (
          <span className="agy-tab-label">
            <Activity size={14} aria-hidden="true" />
            <span>{t('tabDiagnostics')}</span>
          </span>
        ),
      },
    ],
    [connectedCount, t],
  );

  const statusTone = status?.copy.running
    ? 'success'
    : status?.copy.built
      ? 'info'
      : 'neutral';

  return (
    <div className="agy-manage-page">
      <FloatingNotice notice={notice} revision={revision} onDismiss={clearNotice} />

      <header className="agy-header">
        <div className="agy-header-title">
          <div className="agy-title-row">
            <h1>{t('title')}</h1>
            {status ? (
              <Badge tone={statusTone} dot>
                {status.copy.running
                  ? t('copyRunning')
                  : status.copy.built
                    ? t('copyReady', { version: status.copy.metadata?.version ?? '' })
                    : t('copyNotBuilt')}
              </Badge>
            ) : null}
          </div>
          <p>{t('description')}</p>
        </div>
        <div className="agy-header-actions">
          <Button
            variant="secondary"
            size="sm"
            icon={<RefreshCw size={14} className={loading ? 'agy-spin' : undefined} />}
            disabled={loading || Boolean(busyAction)}
            onClick={() => void refreshStatus()}
          >
            {t('refresh')}
          </Button>
          {capabilities.canOpenFileManager ? (
            <Button
              variant="secondary"
              size="sm"
              icon={<FolderOpen size={14} />}
              disabled={!status}
              onClick={() =>
                void openAntigravityDirectory('root').catch((e) =>
                  showNotice(errorMessage(e), 'error'),
                )
              }
            >
              {t('openDataDir')}
            </Button>
          ) : null}
          {status ? (
            <Button
              variant="secondary"
              size="sm"
              className={`agy-sync-btn${status.syncConversationHistory ? ' is-synced' : ''}`}
              icon={<ArrowLeftRight size={14} />}
              loading={busyAction === 'sync-history' || busyAction === 'merge-history'}
              disabled={Boolean(busyAction)}
              onClick={openSyncHistoryDialog}
            >
              {status.syncConversationHistory
                ? t('syncHistoryActiveButton')
                : t('syncHistoryButton')}
            </Button>
          ) : null}
          {status?.copy.built && capabilities.canLaunchDesktopApps ? (
            <Button
              variant="primary"
              size="sm"
              icon={<Play size={14} />}
              loading={busyAction === 'launch-copy'}
              disabled={Boolean(busyAction)}
              onClick={() => void handleLaunchCopy()}
            >
              {t('launchCopy')}
            </Button>
          ) : null}
        </div>
      </header>

      <nav className="agy-tabs-bar" aria-label={t('title')}>
        <Tabs
          className="agy-page-tabs secondary-page-tabs"
          items={tabItems}
          value={activeTab}
          onChange={setActiveTab}
          variant="underline"
        />
      </nav>

      {loading && !status ? (
        <div className="agy-loading-card surface-card">{t('loading')}</div>
      ) : !status ? null : activeTab === 'models' ? (
        <div
          id="agy-panel-models"
          role="tabpanel"
          aria-labelledby="agy-tab-models"
          className="agy-section-stack"
        >
          {/* Compact readiness strip shown only before copy is built */}
          {!status.copy.built && status.platformSupported ? (
            <section className="agy-setup-strip surface-card">
              <div className="agy-setup-strip-body">
                <div className="agy-setup-strip-title">
                  {status.source.hashVerified ? (
                    <Package size={16} aria-hidden="true" />
                  ) : (
                    <AlertTriangle size={16} aria-hidden="true" />
                  )}
                  <strong>
                    {status.source.hashVerified
                      ? t('setupReadyTitle')
                      : status.source.exists
                        ? t('setupSourceIncompatibleTitle')
                        : t('setupNeedSourceTitle')}
                  </strong>
                </div>
                <p className="agy-hint-line">
                  {status.source.hashVerified
                    ? t('setupReadyDesc', { version: status.electron.expectedVersion })
                    : status.source.exists
                      ? t('setupSourceIncompatibleDesc', {
                          version: status.source.version ?? '?',
                          versions: status.supportedVersions.join(' / '),
                        })
                      : t('setupNeedSourceDesc', {
                        versions: status.supportedVersions.join(' / '),
                      })}
                </p>
                <div className="agy-setup-checks">
                  <Badge
                    size="sm"
                    tone={status.source.hashVerified ? 'success' : 'warning'}
                    icon={
                      status.source.hashVerified ? (
                        <CheckCircle2 size={12} />
                      ) : (
                        <AlertTriangle size={12} />
                      )
                    }
                  >
                    {status.source.hashVerified
                      ? t('setupCheckSourceOk', { version: status.source.version ?? '' })
                      : status.source.exists
                        ? t('sourceStatusFoundUnverified', {
                            version: status.source.version ?? '?',
                            msg: status.source.message ?? '',
                          })
                        : t('sourceStatusMissing', {
                          versions: status.supportedVersions.join(' / '),
                        })}
                  </Badge>
                  <Badge
                    size="sm"
                    tone={status.electron.verified ? 'success' : 'neutral'}
                  >
                    {status.electron.verified
                      ? t('setupCheckElectronReady')
                      : t('setupCheckElectronAuto')}
                  </Badge>
                  <Badge size="sm" tone="neutral" icon={<HardDrive size={12} />}>
                    {t('setupCheckStorage')}
                  </Badge>
                </div>
              </div>
              <div className="agy-setup-strip-actions">
                {status.source.hashVerified ? (
                  <Button
                    variant="primary"
                    size="sm"
                    icon={<Hammer size={14} />}
                    loading={busyAction === 'build-copy'}
                    disabled={Boolean(busyAction)}
                    onClick={() => void handleBuildCopy()}
                  >
                    {busyAction === 'build-copy' ? t('buildingCopy') : t('oneClickBuild')}
                  </Button>
                ) : (
                  <Button
                    variant="primary"
                    size="sm"
                    icon={<FolderOpen size={14} />}
                    disabled={Boolean(busyAction)}
                    onClick={() => void handleBrowsePath('source')}
                  >
                    {t('setupPickSource')}
                  </Button>
                )}
              </div>
            </section>
          ) : null}

          {/* Primary card: Connected models */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <div className="agy-card-head-title">
                <h2>
                  <Sparkles size={16} aria-hidden="true" />
                  {t('savedModelsTitle')}
                </h2>
                <Badge size="sm" tone={status.connections.length > 0 ? 'accent' : 'neutral'}>
                  {status.connections.length}
                </Badge>
              </div>
              <Button
                variant="primary"
                size="sm"
                icon={<Plus size={14} />}
                disabled={Boolean(busyAction)}
                onClick={openAddDialog}
              >
                {t('addModelsButton')}
              </Button>
            </div>

            <p className="agy-hint-line agy-hint-with-icon">
              <Info size={14} aria-hidden="true" />
              <span>{t('savedModelsRestartHint')}</span>
            </p>

            {status.connections.length === 0 ? (
              <EmptyState
                variant="compact"
                icon={<Orbit size={26} />}
                title={t('noSavedModels')}
                action={
                  <Button
                    variant="primary"
                    size="sm"
                    icon={<Plus size={14} />}
                    onClick={openAddDialog}
                  >
                    {t('addModelsButton')}
                  </Button>
                }
              >
                {t('noSavedModelsHint')}
              </EmptyState>
            ) : (
              <ul className="agy-model-list">
                {status.connections.map((conn) => {
                  const testRes = testResults[conn.id];
                  const activeEfforts =
                    conn.reasoningEfforts.length > 0
                      ? conn.reasoningEfforts
                      : conn.defaultReasoningEfforts;
                  return (
                    <li
                      key={conn.id}
                      className={`agy-model-item${conn.enabled ? '' : ' is-disabled'}`}
                    >
                      <div className="agy-model-row-top">
                        <div className="agy-model-main">
                          <div className="agy-model-title-row">
                            <Switch
                              size="sm"
                              checked={conn.enabled}
                              disabled={Boolean(busyAction)}
                              onChange={(e) =>
                                void handleToggleEnabled(conn, e.target.checked)
                              }
                              aria-label={conn.model}
                            />
                            <span className="agy-model-name">
                              {conn.displayName || conn.model}
                            </span>
                            <Badge
                              size="sm"
                              tone={conn.source === 'cpa' ? 'info' : 'neutral'}
                            >
                              {conn.source === 'cpa' ? t('badgeCpa') : t('badgeCustom')}
                            </Badge>
                            <Badge size="sm" tone="neutral">
                              {Math.round(conn.contextTokens / 1000)}K
                            </Badge>
                            <Badge size="sm" tone="neutral">
                              {conn.wireMode === 'responses'
                                ? t('wireResponses')
                                : conn.wireMode === 'chat_completions'
                                  ? t('wireChat')
                                  : t('wireAuto')}
                            </Badge>
                            {conn.supportsImages ? (
                              <Badge size="sm" tone="accent">
                                {t('imagesToggle')}
                              </Badge>
                            ) : null}
                          </div>
                          <div className="agy-model-meta">
                            <code>{conn.model}</code>
                            <span className="agy-meta-dot" aria-hidden="true">·</span>
                            <span className="agy-meta-url" title={conn.baseUrl}>
                              {conn.baseUrl}
                            </span>
                            {activeEfforts.length > 0 ? (
                              <>
                                <span className="agy-meta-dot" aria-hidden="true">·</span>
                                <span>
                                  {t('effortsLabel')}: {activeEfforts.join(', ')}
                                </span>
                              </>
                            ) : null}
                          </div>
                        </div>

                        <div className="agy-model-actions">
                          <Button
                            variant="secondary"
                            size="xs"
                            icon={<MessageSquare size={13} />}
                            loading={testingKey === `${conn.id}:chat`}
                            disabled={Boolean(testingKey) || Boolean(busyAction)}
                            onClick={() => void handleTestModel(conn, 'chat')}
                          >
                            {testingKey === `${conn.id}:chat`
                              ? t('testing')
                              : t('testChat')}
                          </Button>
                          <Button
                            variant="secondary"
                            size="xs"
                            icon={<Wrench size={13} />}
                            loading={testingKey === `${conn.id}:tools`}
                            disabled={Boolean(testingKey) || Boolean(busyAction)}
                            onClick={() => void handleTestModel(conn, 'tools')}
                          >
                            {testingKey === `${conn.id}:tools`
                              ? t('testing')
                              : t('testTools')}
                          </Button>
                          <Button
                            variant="secondary"
                            size="xs"
                            icon={<Settings2 size={13} />}
                            disabled={Boolean(busyAction)}
                            onClick={() => openEditDialog(conn)}
                          >
                            {t('editModel')}
                          </Button>
                          <Button
                            variant="danger"
                            size="xs"
                            icon={<Trash2 size={13} />}
                            loading={busyAction === `remove:${conn.id}`}
                            disabled={Boolean(busyAction)}
                            onClick={() => void handleRemoveModel(conn)}
                          >
                            {t('remove')}
                          </Button>
                        </div>
                      </div>

                      {testRes ? (
                        <div
                          className={`agy-test-feedback ${
                            testRes.ok ? 'is-ok' : 'is-fail'
                          }`}
                        >
                          <span className="agy-test-feedback-main">
                            {testRes.ok ? (
                              <CheckCircle2 size={14} aria-hidden="true" />
                            ) : (
                              <AlertCircle size={14} aria-hidden="true" />
                            )}
                            <span>
                              {testRes.ok
                                ? t('testPassed', {
                                    ms: testRes.latencyMs,
                                    wire: testRes.wireUsed,
                                    msg: testRes.message,
                                  })
                                : t('testFailed', {
                                    ms: testRes.latencyMs,
                                    wire: testRes.wireUsed,
                                    msg: testRes.message,
                                  })}
                            </span>
                          </span>
                          <IconButton
                            variant="ghost"
                            size="xs"
                            aria-label={t('dismissTestResult')}
                            onClick={() =>
                              setTestResults((prev) => {
                                const copy = { ...prev };
                                delete copy[conn.id];
                                return copy;
                              })
                            }
                          >
                            <X size={13} aria-hidden="true" />
                          </IconButton>
                        </div>
                      ) : null}
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        </div>
      ) : activeTab === 'copy' ? (
        <div
          id="agy-panel-copy"
          role="tabpanel"
          aria-labelledby="agy-tab-copy"
          className="agy-section-stack"
        >
          <Notice
            tone="info"
            title={t('isolationBannerTitle')}
            icon={<ShieldCheck size={16} />}
            live={false}
          >
            {t('isolationBannerDesc')}
          </Notice>

          {!status.platformSupported ? (
            <Notice tone="warn" live={false}>
              {t('platformUnsupported')}
            </Notice>
          ) : null}

          {/* Unified runtime-directory storage & build lifecycle */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <h2>
                <HardDrive size={16} aria-hidden="true" />
                {t('storageCardTitle')}
              </h2>
              <Badge tone={statusTone} dot>
                {status.copy.running
                  ? t('copyRunning')
                  : status.copy.built
                    ? t('copyReady', { version: status.copy.metadata?.version ?? '' })
                    : t('copyNotBuilt')}
              </Badge>
            </div>

            <div className="agy-storage-list">
              <div className="agy-storage-row">
                <span className="agy-storage-label">{t('storageRootLabel')}</span>
                <code className="agy-storage-path" title={status.bridgeRootDir}>
                  {status.bridgeRootDir}
                </code>
              </div>
              <div className="agy-storage-row">
                <span className="agy-storage-label">{t('storageCopyPathLabel')}</span>
                <code className="agy-storage-path" title={status.copy.outputDir}>
                  {status.copy.outputDir}
                </code>
              </div>
              <div className="agy-storage-row">
                <span className="agy-storage-label">{t('storageProfilePathLabel')}</span>
                <code className="agy-storage-path" title={status.profileDir}>
                  {status.profileDir}
                </code>
              </div>
            </div>

            {status.copy.metadata ? (
              <div className="agy-meta-grid">
                <div className="agy-meta-tile">
                  <span className="agy-meta-label">{t('buildMetaVersion')}</span>
                  <strong>v{status.copy.metadata.version}</strong>
                </div>
                <div className="agy-meta-tile">
                  <span className="agy-meta-label">{t('buildMetaTime')}</span>
                  <strong>
                    {new Date(status.copy.metadata.builtAt).toLocaleString()}
                  </strong>
                </div>
                <div className="agy-meta-tile">
                  <span className="agy-meta-label">{t('buildMetaPatches')}</span>
                  <div className="agy-patch-pills">
                    {status.copy.metadata.loginIsolated ? (
                      <Badge size="sm" tone="success">
                        {t('patchLoginIsolated')}
                      </Badge>
                    ) : null}
                    {status.copy.metadata.contextCapLifted ? (
                      <Badge size="sm" tone="success">
                        {t('patchContextCap')}
                      </Badge>
                    ) : null}
                    {status.copy.metadata.rendererPatched ? (
                      <Badge size="sm" tone="success">
                        {t('patchRenderer')}
                      </Badge>
                    ) : null}
                  </div>
                </div>
              </div>
            ) : null}

            <div className="agy-card-actions agy-build-actions">
              <Button
                variant="primary"
                size="sm"
                icon={<Hammer size={14} />}
                loading={busyAction === 'build-copy'}
                disabled={
                  Boolean(busyAction)
                  || !status.platformSupported
                  || !status.source.hashVerified
                  || status.copy.running
                }
                onClick={() => void handleBuildCopy()}
              >
                {busyAction === 'build-copy'
                  ? t('buildingCopy')
                  : status.copy.built
                    ? t('rebuildCopy')
                    : t('buildCopy')}
              </Button>
              {status.copy.built && capabilities.canLaunchDesktopApps ? (
                <Button
                  variant="secondary"
                  size="sm"
                  icon={<Play size={14} />}
                  loading={busyAction === 'launch-copy'}
                  disabled={Boolean(busyAction)}
                  onClick={() => void handleLaunchCopy()}
                >
                  {t('launchCopy')}
                </Button>
              ) : null}
              {status.copy.built && capabilities.canOpenFileManager ? (
                <Button
                  variant="secondary"
                  size="sm"
                  icon={<FolderOpen size={14} />}
                  disabled={Boolean(busyAction)}
                  onClick={() =>
                    void openAntigravityDirectory('copy').catch((e) =>
                      showNotice(errorMessage(e), 'error'),
                    )
                  }
                >
                  {t('openCopyDir')}
                </Button>
              ) : null}
              {capabilities.canOpenFileManager ? (
                <Button
                  variant="secondary"
                  size="sm"
                  icon={<FolderOpen size={14} />}
                  disabled={Boolean(busyAction)}
                  onClick={() =>
                    void openAntigravityDirectory('profile').catch((e) =>
                      showNotice(errorMessage(e), 'error'),
                    )
                  }
                >
                  {t('openProfileDir')}
                </Button>
              ) : null}
              {status.copy.built ? (
                <Button
                  variant="danger"
                  size="sm"
                  className="agy-action-end"
                  icon={<Trash2 size={14} />}
                  disabled={Boolean(busyAction) || status.copy.running}
                  onClick={() => setConfirmRemoveCopy(true)}
                >
                  {t('removeCopy')}
                </Button>
              ) : null}
            </div>
          </section>

          {/* Official Antigravity source (read-only) */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <h2>{t('stepSourceTitle')}</h2>
              <Badge
                tone={
                  status.source.hashVerified
                    ? 'success'
                    : status.source.exists
                      ? 'warning'
                      : 'neutral'
                }
                icon={
                  status.source.hashVerified ? (
                    <CheckCircle2 size={13} />
                  ) : (
                    <AlertTriangle size={13} />
                  )
                }
              >
                {status.source.hashVerified
                  ? t('sourceStatusVerified', {
                      version: status.source.version ?? '',
                    })
                  : status.source.exists
                    ? t('sourceStatusFoundUnverified', {
                        version: status.source.version ?? '?',
                        msg: status.source.message ?? '',
                      })
                    : t('sourceStatusMissing', {
                        versions: status.supportedVersions.join(' / '),
                      })}
              </Badge>
            </div>
            <label className="agy-field">
              <span>{t('sourcePathLabel')}</span>
              <div className="agy-path-row">
                <input
                  type="text"
                  className="agy-input agy-input-mono"
                  value={sourcePathDraft}
                  onChange={(e) => setSourcePathDraft(e.target.value)}
                  onBlur={() => {
                    if (sourcePathDraft !== status.source.path) {
                      void handleSaveSourceDraft();
                    }
                  }}
                />
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={Boolean(busyAction)}
                  onClick={() => void handleBrowsePath('source')}
                >
                  {t('browse')}
                </Button>
              </div>
            </label>
          </section>

          {/* Copy options & optional runtime cache management */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <h2>{t('advancedCardTitle')}</h2>
              <Badge
                tone={status.electron.verified ? 'success' : 'neutral'}
                icon={status.electron.verified ? <CheckCircle2 size={13} /> : undefined}
              >
                {status.electron.verified
                  ? t('electronVerified', {
                      name: status.electron.archiveName,
                      size: (
                        (status.electron.sizeBytes ?? 0) /
                        (1024 * 1024)
                      ).toFixed(1),
                    })
                  : t('electronMissing', { name: status.electron.archiveName })}
              </Badge>
            </div>

            <div className="agy-toggle-box">
              <Switch
                checked={status.shareGeminiConfig}
                disabled={Boolean(busyAction)}
                label={t('shareGeminiLabel')}
                onChange={(e) =>
                  void saveAntigravityBridgeSettings({
                    shareGeminiConfig: e.target.checked,
                  })
                    .then((next) => {
                      setStatus(next);
                      syncDrafts(next);
                    })
                    .catch((err) => showNotice(errorMessage(err), 'error'))
                }
              />
              <p className="agy-hint-line">{t('shareGeminiHint')}</p>
            </div>

            <p className="agy-hint-line">
              {t('electronDesc', { version: status.electron.expectedVersion })}
            </p>
            {status.electron.error ? (
              <Notice tone="error" live={false}>
                {status.electron.error}
              </Notice>
            ) : null}
            <div className="agy-card-actions">
              <Button
                variant="secondary"
                size="sm"
                icon={<Download size={14} />}
                loading={busyAction === 'download-electron'}
                disabled={Boolean(busyAction)}
                onClick={() => void handleDownloadElectron()}
              >
                {busyAction === 'download-electron'
                  ? t('downloadingElectron')
                  : t('downloadElectron', {
                      version: status.electron.expectedVersion,
                    })}
              </Button>
              <Button
                variant="secondary"
                size="sm"
                disabled={Boolean(busyAction)}
                onClick={() => void handleBrowsePath('electron')}
              >
                {t('pickLocalArchive')}
              </Button>
            </div>
          </section>
        </div>
      ) : (
        <div
          id="agy-panel-diag"
          role="tabpanel"
          aria-labelledby="agy-tab-diag"
          className="agy-section-stack"
        >
          {/* Catalogue injection preview */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <h2>
                <Layers size={16} aria-hidden="true" />
                {t('cataloguePreviewTitle')}
              </h2>
            </div>
            <p className="agy-hint-line">{t('cataloguePreviewHint')}</p>
            {status.diagnostics.cataloguePreview.length === 0 ? (
              <p className="agy-muted-note">{t('noCatalogueEntries')}</p>
            ) : (
              <div className="agy-table-wrap">
                <table className="agy-table">
                  <thead>
                    <tr>
                      <th>{t('colDisplayName')}</th>
                      <th>{t('colModelId')}</th>
                      <th>{t('colSlot')}</th>
                      <th>{t('colContext')}</th>
                      <th>{t('colCapabilities')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {status.diagnostics.cataloguePreview.map((entry) => (
                      <tr key={entry.id}>
                        <td className="agy-cell-strong">{entry.displayName}</td>
                        <td>
                          <code>{entry.id}</code>
                        </td>
                        <td>
                          <code>{entry.placeholderModel}</code>
                        </td>
                        <td className="agy-cell-num">
                          {Math.round(entry.contextTokens / 1000)}K /{' '}
                          {Math.round(entry.maxOutputTokens / 1000)}K
                        </td>
                        <td>
                          <div className="agy-patch-pills">
                            {entry.supportsThinking ? (
                              <Badge size="sm" tone="info">
                                Thinking ({entry.effort})
                              </Badge>
                            ) : null}
                            {entry.supportsImages ? (
                              <Badge size="sm" tone="accent">
                                Vision
                              </Badge>
                            ) : null}
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>

          {/* Diagnostics stats */}
          <section className="agy-card surface-card">
            <div className="agy-card-head">
              <h2>
                <Activity size={16} aria-hidden="true" />
                {t('diagnosticsStatsTitle')}
              </h2>
              {capabilities.canOpenFileManager ? (
                <Button
                  variant="secondary"
                  size="xs"
                  icon={<FolderOpen size={13} />}
                  onClick={() =>
                    void openAntigravityDirectory('diagnostics').catch((e) =>
                      showNotice(errorMessage(e), 'error'),
                    )
                  }
                >
                  {t('openDiagnosticsDir')}
                </Button>
              ) : null}
            </div>

            <div className="agy-stats-grid">
              <div className="agy-stat-box">
                <span>{t('statTotalRequests')}</span>
                <strong>{formatNumber(status.diagnostics.totalRequests)}</strong>
              </div>
              <div className="agy-stat-box">
                <span>{t('statExternalRequests')}</span>
                <strong>{formatNumber(status.diagnostics.externalRequests)}</strong>
              </div>
              <div className="agy-stat-box">
                <span>{t('statPromptTokens')}</span>
                <strong>{formatNumber(status.diagnostics.promptTokens)}</strong>
              </div>
              <div className="agy-stat-box">
                <span>{t('statCacheHitRate')}</span>
                <strong>
                  {(status.diagnostics.cacheHitRate * 100).toFixed(1)}%
                </strong>
              </div>
            </div>

            <h3 className="agy-subhead">{t('recentCallsTitle')}</h3>
            {status.diagnostics.recentCalls.length === 0 ? (
              <p className="agy-muted-note">{t('noRecentCalls')}</p>
            ) : (
              <div className="agy-table-wrap">
                <table className="agy-table">
                  <thead>
                    <tr>
                      <th>{t('colTime')}</th>
                      <th>{t('colModel')}</th>
                      <th>{t('colTurns')}</th>
                      <th>{t('colTokens')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {status.diagnostics.recentCalls.map((call, idx) => (
                      <tr key={`${call.at ?? ''}-${idx}`}>
                        <td className="agy-cell-num">
                          {call.at ? new Date(call.at).toLocaleTimeString() : '—'}
                        </td>
                        <td>
                          <code>{call.model ?? '—'}</code>
                        </td>
                        <td className="agy-cell-num">{call.userTurns ?? '—'}</td>
                        <td className="agy-cell-num">
                          {formatNumber(call.promptTokens)} /{' '}
                          {formatNumber(call.cachedTokens)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </div>
      )}

      {/* Add Models Dialog */}
      {addDialogOpen && status ? (
        <Dialog
          title={t('addModelsDialogTitle')}
          subtitle={t('addModelsDialogSubtitle')}
          size="lg"
          scrollable
          actionsClassName="agy-add-dialog-actions"
          onClose={() => setAddDialogOpen(false)}
          actions={
            <>
              <div className="agy-picker-foot-left">
                {discovered.length > 0 ? (
                  <span className="agy-muted-note">
                    {t('selectedCount', {
                      selected: selectedIds.size,
                      total: discovered.length,
                    })}
                  </span>
                ) : null}
                {selectedIds.size > 0 ? (
                  <Button
                    variant="link"
                    muted
                    onClick={() => setSelectedIds(new Set())}
                  >
                    {t('clearSelection')}
                  </Button>
                ) : null}
              </div>
              <div className="agy-dialog-action-buttons">
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => setAddDialogOpen(false)}
                >
                  {t('close')}
                </Button>
                <Button
                  variant="primary"
                  size="sm"
                  icon={<Plus size={14} />}
                  loading={busyAction === 'add-models'}
                  disabled={selectedIds.size === 0 || Boolean(busyAction)}
                  onClick={() => void handleAddSelected()}
                >
                  {busyAction === 'add-models'
                    ? t('addingModels')
                    : selectedIds.size > 0
                      ? t('addSelectedModelsCount', { count: selectedIds.size })
                      : t('addSelectedModels')}
                </Button>
              </div>
            </>
          }
        >
          <div className="agy-add-dialog-body">
            <div className="agy-add-source-bar">
              <SegmentedControl
                className="agy-source-segmented"
                items={sourceSegmentItems}
                value={sourceKind}
                onChange={handleSourceKindChange}
              />
              <Button
                variant="secondary"
                size="sm"
                icon={<RefreshCw size={14} />}
                loading={discovering}
                disabled={
                  discovering
                  || Boolean(busyAction)
                  || (sourceKind === 'custom' && !customBaseUrl.trim())
                }
                onClick={() => void fetchModelsFor(sourceKind)}
              >
                {discovering
                  ? t('fetchingModels')
                  : discoveryQueried
                    ? t('refreshModels')
                    : t('fetchModels')}
              </Button>
            </div>

            {sourceKind === 'cpa' ? (
              <div className="agy-form-grid">
                <label className="agy-field">
                  <span>{t('cpaEndpointLabel')}</span>
                  <input
                    type="text"
                    className="agy-input agy-input-mono is-readonly"
                    value={status.cpa.baseUrl}
                    readOnly
                  />
                </label>
                <div className="agy-field">
                  <span>{t('cpaKeyLabel')}</span>
                  <SelectMenu
                    className="agy-select-menu"
                    value={status.cpa.selectedApiKey}
                    options={cpaKeyOptions}
                    ariaLabel={t('cpaKeyLabel')}
                    disabled={Boolean(busyAction)}
                    onChange={(value) => void handleCpaKeyChange(value)}
                  />
                </div>
              </div>
            ) : (
              <div className="agy-form-grid">
                <label className="agy-field">
                  <span>{t('customBaseUrlLabel')}</span>
                  <input
                    type="url"
                    className="agy-input agy-input-mono"
                    value={customBaseUrl}
                    placeholder={t('customBaseUrlPlaceholder')}
                    onChange={(e) => setCustomBaseUrl(e.target.value)}
                  />
                </label>
                <label className="agy-field">
                  <span>{t('customApiKeyLabel')}</span>
                  <input
                    type="password"
                    className="agy-input"
                    autoComplete="off"
                    value={customApiKey}
                    placeholder={t('customApiKeyPlaceholder')}
                    onChange={(e) => setCustomApiKey(e.target.value)}
                  />
                </label>
              </div>
            )}

            {/* Discovered model list */}
            {discovering ? (
              <div className="agy-picker-empty">{t('fetchingModels')}</div>
            ) : discoveryQueried ? (
              discovered.length === 0 ? (
                <div className="agy-picker-empty">{t('noDiscoveredModels')}</div>
              ) : (
                <div className="agy-picker">
                  <div className="agy-picker-head">
                    <div className="agy-picker-head-left">
                      <Checkbox
                        size="sm"
                        checked={allVisibleSelected}
                        indeterminate={someVisibleSelected}
                        label={t('selectAll')}
                        onChange={(e) => {
                          const next = new Set(selectedIds);
                          for (const m of filteredDiscovered) {
                            if (e.target.checked) next.add(m.id);
                            else next.delete(m.id);
                          }
                          setSelectedIds(next);
                        }}
                      />
                      <Badge size="sm" tone="neutral">
                        {modelFilter.trim()
                          ? `${filteredDiscovered.length} / ${discovered.length}`
                          : discovered.length}
                      </Badge>
                    </div>
                    <SearchInput
                      size="compact"
                      containerClassName="agy-picker-search"
                      value={modelFilter}
                      placeholder={t('searchModelsPlaceholder')}
                      aria-label={t('searchModelsPlaceholder')}
                      onChange={setModelFilter}
                    />
                  </div>
                  {filteredDiscovered.length === 0 ? (
                    <div className="agy-picker-empty">{t('noMatchingModels')}</div>
                  ) : (
                    <div className="agy-picker-list agy-picker-list-modal">
                      {filteredDiscovered.map((model) => {
                        const checked = selectedIds.has(model.id);
                        const alreadyConnected = connectedModelIds.has(model.id);
                        return (
                          <label
                            key={model.id}
                            className={`agy-picker-row${checked ? ' is-selected' : ''}${alreadyConnected ? ' is-added' : ''}`}
                          >
                            <Checkbox
                              size="sm"
                              checked={checked}
                              onChange={(e) => {
                                const next = new Set(selectedIds);
                                if (e.target.checked) next.add(model.id);
                                else next.delete(model.id);
                                setSelectedIds(next);
                              }}
                            />
                            <span className="agy-picker-id" title={model.id}>
                              {model.id}
                            </span>
                            <span className="agy-picker-badges">
                              {alreadyConnected ? (
                                <Badge size="sm" tone="success">
                                  {t('alreadyAdded')}
                                </Badge>
                              ) : null}
                              {model.contextTokens ? (
                                <Badge size="sm" tone="neutral">
                                  {Math.round(model.contextTokens / 1000)}K
                                </Badge>
                              ) : null}
                              {model.reasoningEfforts?.length ? (
                                <Badge size="sm" tone="neutral">
                                  {model.reasoningEfforts.join('/')}
                                </Badge>
                              ) : null}
                            </span>
                          </label>
                        );
                      })}
                    </div>
                  )}
                </div>
              )
            ) : sourceKind === 'custom' ? (
              <div className="agy-picker-empty">{t('customFetchPrompt')}</div>
            ) : null}

            {/* Manual direct model ID input */}
            <div className="agy-manual-section">
              <span className="agy-manual-label">{t('manualAddLabel')}</span>
              <div className="agy-manual-add">
                <input
                  type="text"
                  className="agy-input agy-input-mono"
                  value={manualModelId}
                  placeholder={t('manualModelPlaceholder')}
                  onChange={(e) => setManualModelId(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      void handleManualAdd();
                    }
                  }}
                />
                <Button
                  variant="secondary"
                  size="sm"
                  icon={<Plus size={14} />}
                  loading={busyAction === 'manual-add'}
                  disabled={
                    !manualModelId.trim()
                    || Boolean(busyAction)
                    || (sourceKind === 'custom' && !customBaseUrl.trim())
                  }
                  onClick={() => void handleManualAdd()}
                >
                  {t('manualAddButton')}
                </Button>
              </div>
            </div>
          </div>
        </Dialog>
      ) : null}

      {/* Configure Model Dialog */}
      {editingModel ? (
        <Dialog
          title={`${t('editModel')} · ${editingModel.model}`}
          size="md"
          actionsClassName="agy-dialog-actions"
          onClose={() => {
            setEditingModel(null);
            setEditError(null);
          }}
          actions={
            <>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  setEditingModel(null);
                  setEditError(null);
                }}
              >
                {t('cancel')}
              </Button>
              <Button
                variant="primary"
                size="sm"
                loading={busyAction === 'save-edit'}
                disabled={Boolean(busyAction)}
                onClick={() => void handleSaveEdit()}
              >
                {t('saveChanges')}
              </Button>
            </>
          }
        >
          <div className="agy-dialog-form">
            <label className="agy-field">
              <span>{t('displayNameLabel')}</span>
              <input
                type="text"
                className="agy-input"
                value={editDisplayName}
                placeholder={t('displayNamePlaceholder')}
                onChange={(e) => setEditDisplayName(e.target.value)}
              />
            </label>
            <div className="agy-form-grid">
              <label className="agy-field">
                <span>{t('contextLabel')}</span>
                <input
                  type="number"
                  className={`agy-input${editError ? ' is-invalid' : ''}`}
                  min={8}
                  max={10000}
                  step={1}
                  value={editContextK}
                  aria-invalid={Boolean(editError)}
                  onChange={(e) => {
                    setEditContextK(e.target.value);
                    if (editError) setEditError(null);
                  }}
                />
                {editError ? (
                  <small className="agy-field-error">{editError}</small>
                ) : null}
              </label>
              <div className="agy-field">
                <span>{t('wireModeLabel')}</span>
                <SelectMenu
                  className="agy-select-menu"
                  value={editWireMode}
                  options={wireModeOptions}
                  ariaLabel={t('wireModeLabel')}
                  onChange={(value) => setEditWireMode(value as WireMode)}
                />
              </div>
            </div>
            <div className="agy-field">
              <span>
                <Sliders size={13} aria-hidden="true" />
                {t('effortsLabel')}
              </span>
              <div className="agy-effort-pills">
                {REASONING_EFFORT_OPTIONS.map((effort) => {
                  const selected = editEfforts.includes(effort);
                  return (
                    <button
                      key={effort}
                      type="button"
                      className={`agy-effort-btn${selected ? ' active' : ''}`}
                      onClick={() =>
                        setEditEfforts((prev) => {
                          const next = prev.includes(effort)
                            ? prev.filter((item) => item !== effort)
                            : [...prev, effort];
                          return REASONING_EFFORT_OPTIONS.filter((item) =>
                            next.includes(item),
                          );
                        })
                      }
                    >
                      {effort}
                    </button>
                  );
                })}
              </div>
              <small className="agy-muted-note">
                {editEfforts.length === 0
                  ? editingModel.defaultReasoningEfforts.length > 0
                    ? t('effortsAutoHint', {
                        efforts: editingModel.defaultReasoningEfforts.join(', '),
                      })
                    : t('effortsNone')
                  : editEfforts.join(', ')}
              </small>
            </div>
            <Switch
              checked={editSupportsImages}
              label={t('imagesToggle')}
              onChange={(e) => setEditSupportsImages(e.target.checked)}
            />
          </div>
        </Dialog>
      ) : null}

      {/* Conversation history sync & merge dialog */}
      {syncHistoryDialogOpen && status ? (
        <Dialog
          title={t('syncHistoryDialogTitle')}
          size="md"
          actionsClassName="agy-dialog-actions"
          onClose={() => {
            if (busyAction !== 'sync-history' && busyAction !== 'merge-history') {
              setSyncHistoryDialogOpen(false);
            }
          }}
          actions={
            <>
              <Button
                variant="secondary"
                size="sm"
                disabled={busyAction === 'sync-history' || busyAction === 'merge-history'}
                onClick={() => setSyncHistoryDialogOpen(false)}
              >
                {t('close')}
              </Button>
              <Button
                variant="primary"
                size="sm"
                icon={<ArrowLeftRight size={14} />}
                loading={busyAction === 'sync-history'}
                disabled={Boolean(busyAction)}
                onClick={() => void handleToggleSyncHistory()}
              >
                {status.syncConversationHistory
                  ? t('syncHistoryDisableAction')
                  : t('syncHistoryEnableAction')}
              </Button>
            </>
          }
        >
          <div className="agy-sync-dialog-body">
            <div className="agy-sync-section">
              <div>
                <Badge
                  tone={status.syncConversationHistory ? 'success' : 'neutral'}
                  dot
                >
                  {status.syncConversationHistory
                    ? t('syncHistoryStatusSynced')
                    : t('syncHistoryStatusSeparate')}
                </Badge>
              </div>
              <p className="agy-confirm-text">{t('syncHistoryDesc')}</p>
              <p className="agy-hint-line">{t('syncHistoryBackupNote')}</p>
              {status.originalRunning && !status.syncConversationHistory ? (
                <Notice tone="warn" live={false}>
                  {t('syncHistoryOriginalRunningWarning')}
                </Notice>
              ) : null}
              {status.copy.running ? (
                <Notice tone="info" live={false}>
                  {t('syncHistoryRestartHint')}
                </Notice>
              ) : null}
              <Notice tone="warn" live={false}>
                {t('syncHistoryConcurrentWarning')}
              </Notice>
            </div>

            <div className="agy-sync-section agy-sync-section-divider">
              <div className="agy-sync-merge-head">
                <strong>{t('mergeHistoryTitle')}</strong>
                <Badge
                  size="sm"
                  tone={status.localHistory.mergeableCount > 0 ? 'accent' : 'neutral'}
                >
                  {status.localHistory.mergeableCount} / {status.localHistory.copyConversationCount}
                </Badge>
              </div>
              <p className="agy-confirm-text">
                {status.localHistory.copyConversationCount === 0
                  ? t('mergeHistoryEmpty')
                  : status.localHistory.mergeableCount === 0
                    ? t('mergeHistoryAllMerged', {
                        total: status.localHistory.copyConversationCount,
                      })
                    : t('mergeHistorySummary', {
                        total: status.localHistory.copyConversationCount,
                        mergeable: status.localHistory.mergeableCount,
                      })}
                {status.localHistory.fromBackup && status.localHistory.copyConversationCount > 0
                  ? ` ${t('mergeHistoryFromBackupNote')}`
                  : ''}
              </p>
              <p className="agy-hint-line">{t('mergeHistorySafetyNote')}</p>
              {(status.copy.running || status.originalRunning) &&
              status.localHistory.mergeableCount > 0 ? (
                <Notice tone="warn" live={false}>
                  {t('mergeHistoryCloseAppsFirst')}
                </Notice>
              ) : null}
              <div className="agy-sync-merge-actions">
                <Button
                  variant="secondary"
                  size="sm"
                  icon={<Download size={14} />}
                  loading={busyAction === 'merge-history'}
                  disabled={
                    Boolean(busyAction) ||
                    status.localHistory.mergeableCount === 0 ||
                    status.copy.running ||
                    status.originalRunning
                  }
                  onClick={() => void handleMergeHistoryToOriginal()}
                >
                  {busyAction === 'merge-history'
                    ? t('mergingHistory')
                    : status.localHistory.mergeableCount > 0
                      ? t('mergeHistoryAction', {
                          count: status.localHistory.mergeableCount,
                        })
                      : t('mergeHistoryActionEmpty')}
                </Button>
              </div>
            </div>
          </div>
        </Dialog>
      ) : null}

      {/* Confirm delete isolated copy dialog */}
      {confirmRemoveCopy ? (
        <Dialog
          title={t('removeCopy')}
          tone="danger"
          size="sm"
          actionsClassName="agy-dialog-actions"
          onClose={() => setConfirmRemoveCopy(false)}
          actions={
            <>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setConfirmRemoveCopy(false)}
              >
                {t('cancel')}
              </Button>
              <Button
                variant="danger"
                size="sm"
                onClick={() => void handleRemoveCopy()}
              >
                {t('removeCopy')}
              </Button>
            </>
          }
        >
          <p className="agy-confirm-text">{t('confirmRemoveCopy')}</p>
        </Dialog>
      ) : null}
    </div>
  );
}
