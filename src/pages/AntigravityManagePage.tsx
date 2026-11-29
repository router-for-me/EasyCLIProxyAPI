import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Activity,
  CheckCircle2,
  Download,
  FolderOpen,
  Hammer,
  MessageSquare,
  Orbit,
  Play,
  Plus,
  RefreshCw,
  Search,
  Settings2,
  ShieldCheck,
  Sliders,
  Trash2,
  Wrench,
  AlertTriangle,
} from 'lucide-react';
import { Tabs, type TabItem } from '../components/Tabs';
import { Switch } from '../components/Switch';
import { Notice, type NoticeLevel } from '../components/Notice';
import { EmptyState } from '../components/EmptyState';
import { Dialog } from '../components/Dialog';
import { useI18n } from '../i18n';
import {
  agyManageText,
  type AntigravityManageMessageKey,
} from '../i18n/antigravityManage';
import { open as openFileDialog, useRuntimeCapabilities } from '../services/platform';
import {
  REASONING_EFFORT_OPTIONS,
  addAntigravityModels,
  buildAntigravityCopy,
  discoverAntigravityModels,
  downloadAntigravityElectron,
  getAntigravityLabStatus,
  launchAntigravityCopy,
  openAntigravityDirectory,
  removeAntigravityCopy,
  removeAntigravityModel,
  saveAntigravityLabSettings,
  testAntigravityModel,
  updateAntigravityModel,
  type AntigravityLabStatus,
  type ConnectionSource,
  type DiscoveredModel,
  type ModelTestResult,
  type PublicModelConnection,
  type WireMode,
} from '../services/antigravityLab';
import './AntigravityManagePage.css';

type SubTab = 'models' | 'copy' | 'diagnostics';

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatNumber(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—';
  return value.toLocaleString();
}

export function AntigravityManagePage() {
  const { locale } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const t = useCallback(
    (key: AntigravityManageMessageKey, vars?: Record<string, string | number>) =>
      agyManageText(key, locale, vars),
    [locale],
  );

  const [activeTab, setActiveTab] = useState<SubTab>('models');
  const [status, setStatus] = useState<AntigravityLabStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ tone: NoticeLevel; message: string } | null>(null);

  // Model discovery & adding state
  const [sourceKind, setSourceKind] = useState<ConnectionSource>('cpa');
  const [customBaseUrl, setCustomBaseUrl] = useState('');
  const [customApiKey, setCustomApiKey] = useState('');
  const [manualModelId, setManualModelId] = useState('');
  const [discovered, setDiscovered] = useState<DiscoveredModel[]>([]);
  const [discoveryQueried, setDiscoveryQueried] = useState(false);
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
  const [editSupportsImages, setEditSupportsImages] = useState(false);
  const [editEfforts, setEditEfforts] = useState<string[]>([]);

  // Copy settings inputs
  const [sourcePathDraft, setSourcePathDraft] = useState('');
  const [outputDirDraft, setOutputDirDraft] = useState('');
  const [confirmRemoveCopy, setConfirmRemoveCopy] = useState(false);

  const syncDrafts = useCallback((next: AntigravityLabStatus) => {
    setSourcePathDraft(next.source.path);
    setOutputDirDraft(next.copy.outputDir);
  }, []);

  const refreshStatus = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const next = await getAntigravityLabStatus();
        setStatus(next);
        syncDrafts(next);
      } catch (error) {
        setNotice({ tone: 'error', message: errorMessage(error) });
      } finally {
        setLoading(false);
      }
    },
    [syncDrafts],
  );

  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus]);

  const filteredDiscovered = useMemo(() => {
    const q = modelFilter.trim().toLowerCase();
    if (!q) return discovered;
    return discovered.filter((m) => m.id.toLowerCase().includes(q));
  }, [discovered, modelFilter]);

  const allVisibleSelected =
    filteredDiscovered.length > 0
    && filteredDiscovered.every((m) => selectedIds.has(m.id));

  const handleFetchModels = async () => {
    if (busyAction) return;
    setBusyAction('discover');
    setNotice(null);
    setDiscoveryQueried(false);
    try {
      const models = await discoverAntigravityModels({
        source: sourceKind,
        baseUrl: sourceKind === 'custom' ? customBaseUrl : undefined,
        apiKey: sourceKind === 'custom' ? customApiKey : undefined,
        cpaApiKey: sourceKind === 'cpa' ? status?.cpa.selectedApiKey : undefined,
      });
      setDiscovered(models);
      setSelectedIds(new Set());
      setDiscoveryQueried(true);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleAddSelected = async () => {
    if (busyAction || selectedIds.size === 0) return;
    const chosen = discovered.filter((m) => selectedIds.has(m.id));
    if (!chosen.length) return;
    setBusyAction('add-models');
    setNotice(null);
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
      setNotice({ tone: 'success', message: t('savedModelsRestartHint') });
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleManualAdd = async () => {
    const id = manualModelId.trim();
    if (!id || busyAction) return;
    setBusyAction('manual-add');
    setNotice(null);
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
      setNotice({ tone: 'success', message: t('savedModelsRestartHint') });
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleCpaKeyChange = async (key: string) => {
    if (busyAction) return;
    setBusyAction('save-key');
    try {
      const next = await saveAntigravityLabSettings({ defaultCpaApiKey: key });
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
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
      setNotice({ tone: 'error', message: errorMessage(error) });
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
      setNotice({ tone: 'error', message: errorMessage(error) });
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
  };

  const handleSaveEdit = async () => {
    if (!editingModel || busyAction) return;
    const contextK = Math.round(Number(editContextK));
    if (!Number.isFinite(contextK) || contextK < 8 || contextK > 10000) {
      setNotice({ tone: 'error', message: 'Context window must be between 8K and 10000K.' });
      return;
    }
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
      setNotice({ tone: 'success', message: t('savedModelsRestartHint') });
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleBrowsePath = async (kind: 'source' | 'output' | 'electron') => {
    const picked = await openFileDialog({
      directory: kind !== 'electron',
      multiple: false,
      filters: kind === 'electron' ? [{ name: 'ZIP', extensions: ['zip'] }] : undefined,
    });
    if (!picked) return;
    setBusyAction(`save-${kind}`);
    try {
      const next = await saveAntigravityLabSettings(
        kind === 'source'
          ? { sourcePath: picked }
          : kind === 'output'
            ? { outputDir: picked }
            : { electronArchivePath: picked },
      );
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleSavePathDraft = async (kind: 'source' | 'output') => {
    if (busyAction) return;
    setBusyAction(`save-${kind}`);
    try {
      const next = await saveAntigravityLabSettings(
        kind === 'source'
          ? { sourcePath: sourcePathDraft }
          : { outputDir: outputDirDraft },
      );
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleDownloadElectron = async () => {
    if (busyAction) return;
    setBusyAction('download-electron');
    setNotice(null);
    try {
      const next = await downloadAntigravityElectron();
      setStatus(next);
      syncDrafts(next);
      setNotice({
        tone: 'success',
        message: t('electronVerified', {
          name: next.electron.archiveName,
          size: ((next.electron.sizeBytes ?? 0) / (1024 * 1024)).toFixed(1),
        }),
      });
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleBuildCopy = async () => {
    if (busyAction) return;
    setBusyAction('build-copy');
    setNotice(null);
    try {
      const next = await buildAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
      setNotice({
        tone: 'success',
        message: t('copyReady', { version: next.copy.metadata?.version ?? '' }),
      });
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleRemoveCopy = async () => {
    setConfirmRemoveCopy(false);
    if (busyAction) return;
    setBusyAction('remove-copy');
    setNotice(null);
    try {
      const next = await removeAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const handleLaunchCopy = async () => {
    if (busyAction) return;
    setBusyAction('launch-copy');
    setNotice(null);
    try {
      const next = await launchAntigravityCopy();
      setStatus(next);
      syncDrafts(next);
    } catch (error) {
      setNotice({ tone: 'error', message: errorMessage(error) });
    } finally {
      setBusyAction(null);
    }
  };

  const tabItems: TabItem<SubTab>[] = useMemo(
    () => [
      { value: 'models', id: 'agy-tab-models', label: t('tabModels') },
      { value: 'copy', id: 'agy-tab-copy', label: t('tabCopy') },
      { value: 'diagnostics', id: 'agy-tab-diag', label: t('tabDiagnostics') },
    ],
    [t],
  );

  return (
    <div className="agy-manage-page">
      <header className="agy-header">
        <div className="agy-header-title">
          <div className="agy-title-row">
            <h1>{t('title')}</h1>
            {status ? (
              <span
                className={`agy-status-pill ${
                  status.copy.running
                    ? 'is-running'
                    : status.copy.built
                      ? 'is-ready'
                      : 'is-idle'
                }`}
              >
                {status.copy.running
                  ? t('copyRunning')
                  : status.copy.built
                    ? t('copyReady', { version: status.copy.metadata?.version ?? '' })
                    : t('copyNotBuilt')}
              </span>
            ) : null}
          </div>
          <p>{t('description')}</p>
        </div>
        <div className="agy-header-actions">
          <button
            type="button"
            className="secondary-button"
            disabled={loading || Boolean(busyAction)}
            onClick={() => void refreshStatus()}
          >
            <RefreshCw size={14} className={loading ? 'agy-spin' : undefined} />
            {t('refresh')}
          </button>
          {capabilities.canOpenFileManager ? (
            <button
              type="button"
              className="secondary-button"
              disabled={!status}
              onClick={() => void openAntigravityDirectory('root').catch((e) => setNotice({ tone: 'error', message: errorMessage(e) }))}
            >
              <FolderOpen size={14} />
              {t('openDataDir')}
            </button>
          ) : null}
          {status?.copy.built && capabilities.canLaunchDesktopApps ? (
            <button
              type="button"
              className="primary-button"
              disabled={Boolean(busyAction)}
              onClick={() => void handleLaunchCopy()}
            >
              <Play size={14} />
              {t('launchCopy')}
            </button>
          ) : null}
        </div>
      </header>

      {notice ? (
        <Notice tone={notice.tone} onDismiss={() => setNotice(null)}>
          {notice.message}
        </Notice>
      ) : null}

      <Tabs
        items={tabItems}
        value={activeTab}
        onChange={setActiveTab}
        variant="underline"
      />

      {loading && !status ? (
        <div className="agy-loading-card">{t('loading')}</div>
      ) : !status ? null : activeTab === 'models' ? (
        <div className="agy-section-stack">
          {/* Source & discovery card */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>{t('sourceCardTitle')}</h2>
              <div className="agy-source-switch" role="group">
                <button
                  type="button"
                  className={sourceKind === 'cpa' ? 'active' : ''}
                  onClick={() => {
                    setSourceKind('cpa');
                    setDiscovered([]);
                    setDiscoveryQueried(false);
                    setSelectedIds(new Set());
                  }}
                >
                  {t('sourceCpa')}
                </button>
                <button
                  type="button"
                  className={sourceKind === 'custom' ? 'active' : ''}
                  onClick={() => {
                    setSourceKind('custom');
                    setDiscovered([]);
                    setDiscoveryQueried(false);
                    setSelectedIds(new Set());
                  }}
                >
                  {t('sourceCustom')}
                </button>
              </div>
            </div>

            {sourceKind === 'cpa' ? (
              <div className="agy-form-grid">
                <label className="agy-field">
                  <span>{t('cpaEndpointLabel')}</span>
                  <input type="text" value={status.cpa.baseUrl} readOnly />
                </label>
                <label className="agy-field">
                  <span>{t('cpaKeyLabel')}</span>
                  <select
                    value={status.cpa.selectedApiKey}
                    disabled={Boolean(busyAction)}
                    onChange={(e) => void handleCpaKeyChange(e.target.value)}
                  >
                    {status.cpa.availableKeys.map((item) => (
                      <option key={item.key} value={item.key}>
                        {item.remark ? `${item.remark} (${item.masked})` : item.masked}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
            ) : (
              <div className="agy-form-grid">
                <label className="agy-field">
                  <span>{t('customBaseUrlLabel')}</span>
                  <input
                    type="url"
                    value={customBaseUrl}
                    placeholder={t('customBaseUrlPlaceholder')}
                    onChange={(e) => setCustomBaseUrl(e.target.value)}
                  />
                </label>
                <label className="agy-field">
                  <span>{t('customApiKeyLabel')}</span>
                  <input
                    type="password"
                    autoComplete="off"
                    value={customApiKey}
                    placeholder={t('customApiKeyPlaceholder')}
                    onChange={(e) => setCustomApiKey(e.target.value)}
                  />
                </label>
              </div>
            )}

            <div className="agy-card-actions">
              <div className="agy-manual-add">
                <input
                  type="text"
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
                <button
                  type="button"
                  className="secondary-button"
                  disabled={!manualModelId.trim() || Boolean(busyAction)}
                  onClick={() => void handleManualAdd()}
                >
                  <Plus size={14} />
                  {t('manualAddButton')}
                </button>
              </div>
              <button
                type="button"
                className="primary-button"
                disabled={
                  Boolean(busyAction)
                  || (sourceKind === 'custom' && !customBaseUrl.trim())
                }
                onClick={() => void handleFetchModels()}
              >
                <RefreshCw
                  size={14}
                  className={busyAction === 'discover' ? 'agy-spin' : undefined}
                />
                {busyAction === 'discover' ? t('fetchingModels') : t('fetchModels')}
              </button>
            </div>

            {discoveryQueried ? (
              discovered.length === 0 ? (
                <p className="agy-muted-note">{t('noDiscoveredModels')}</p>
              ) : (
                <div className="agy-picker">
                  <div className="agy-picker-head">
                    <label className="agy-check">
                      <input
                        type="checkbox"
                        checked={allVisibleSelected}
                        onChange={(e) => {
                          const next = new Set(selectedIds);
                          for (const m of filteredDiscovered) {
                            if (e.target.checked) next.add(m.id);
                            else next.delete(m.id);
                          }
                          setSelectedIds(next);
                        }}
                      />
                      <span>{t('selectAll')}</span>
                    </label>
                    <div className="agy-search-box">
                      <Search size={14} />
                      <input
                        type="search"
                        value={modelFilter}
                        placeholder={t('searchModelsPlaceholder')}
                        onChange={(e) => setModelFilter(e.target.value)}
                      />
                    </div>
                  </div>
                  <div className="agy-picker-list">
                    {filteredDiscovered.map((model) => {
                      const checked = selectedIds.has(model.id);
                      return (
                        <label key={model.id} className="agy-picker-row">
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={(e) => {
                              const next = new Set(selectedIds);
                              if (e.target.checked) next.add(model.id);
                              else next.delete(model.id);
                              setSelectedIds(next);
                            }}
                          />
                          <span className="agy-picker-id">{model.id}</span>
                          {model.contextTokens ? (
                            <span className="agy-mini-badge">
                              {Math.round(model.contextTokens / 1000)}K
                            </span>
                          ) : null}
                          {model.reasoningEfforts?.length ? (
                            <span className="agy-mini-badge">
                              {model.reasoningEfforts.join('/')}
                            </span>
                          ) : null}
                        </label>
                      );
                    })}
                  </div>
                  <div className="agy-picker-foot">
                    <span className="agy-muted-note">
                      {t('selectedCount', {
                        selected: selectedIds.size,
                        total: discovered.length,
                      })}
                    </span>
                    <button
                      type="button"
                      className="primary-button"
                      disabled={selectedIds.size === 0 || Boolean(busyAction)}
                      onClick={() => void handleAddSelected()}
                    >
                      <Plus size={14} />
                      {busyAction === 'add-models'
                        ? t('addingModels')
                        : t('addSelectedModels')}
                    </button>
                  </div>
                </div>
              )
            ) : null}
          </section>

          {/* Saved models list */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>{t('savedModelsTitle', { count: status.connections.length })}</h2>
            </div>
            <p className="agy-hint-line">{t('savedModelsRestartHint')}</p>

            {status.connections.length === 0 ? (
              <EmptyState
                icon={<Orbit size={28} />}
                title={t('noSavedModels')}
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
                      className={`agy-model-item ${conn.enabled ? '' : 'is-disabled'}`}
                    >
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
                          <span
                            className={`agy-source-badge ${
                              conn.source === 'cpa' ? 'is-cpa' : 'is-custom'
                            }`}
                          >
                            {conn.source === 'cpa' ? t('badgeCpa') : t('badgeCustom')}
                          </span>
                          <span className="agy-mini-badge">
                            {Math.round(conn.contextTokens / 1000)}K
                          </span>
                          <span className="agy-mini-badge">
                            {conn.wireMode === 'responses'
                              ? t('wireResponses')
                              : conn.wireMode === 'chat_completions'
                                ? t('wireChat')
                                : t('wireAuto')}
                          </span>
                          {conn.supportsImages ? (
                            <span className="agy-mini-badge">{t('imagesToggle')}</span>
                          ) : null}
                        </div>
                        <div className="agy-model-meta">
                          <code>{conn.model}</code>
                          <span>·</span>
                          <span>{conn.baseUrl}</span>
                          {activeEfforts.length > 0 ? (
                            <>
                              <span>·</span>
                              <span>
                                {t('effortsLabel')}: {activeEfforts.join(', ')}
                              </span>
                            </>
                          ) : null}
                        </div>
                        {testRes ? (
                          <div
                            className={`agy-test-feedback ${
                              testRes.ok ? 'is-ok' : 'is-fail'
                            }`}
                          >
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
                          </div>
                        ) : null}
                      </div>
                      <div className="agy-model-actions">
                        <button
                          type="button"
                          className="secondary-button tiny-button"
                          disabled={Boolean(testingKey) || Boolean(busyAction)}
                          onClick={() => void handleTestModel(conn, 'chat')}
                        >
                          <MessageSquare size={13} />
                          {testingKey === `${conn.id}:chat`
                            ? t('testing')
                            : t('testChat')}
                        </button>
                        <button
                          type="button"
                          className="secondary-button tiny-button"
                          disabled={Boolean(testingKey) || Boolean(busyAction)}
                          onClick={() => void handleTestModel(conn, 'tools')}
                        >
                          <Wrench size={13} />
                          {testingKey === `${conn.id}:tools`
                            ? t('testing')
                            : t('testTools')}
                        </button>
                        <button
                          type="button"
                          className="secondary-button tiny-button"
                          disabled={Boolean(busyAction)}
                          onClick={() => openEditDialog(conn)}
                        >
                          <Settings2 size={13} />
                          {t('editModel')}
                        </button>
                        <button
                          type="button"
                          className="secondary-button danger-button tiny-button"
                          disabled={Boolean(busyAction)}
                          onClick={() => void handleRemoveModel(conn)}
                        >
                          <Trash2 size={13} />
                          {t('remove')}
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        </div>
      ) : activeTab === 'copy' ? (
        <div className="agy-section-stack">
          <Notice
            tone="info"
            title={t('isolationBannerTitle')}
            icon={<ShieldCheck size={16} />}
          >
            {t('isolationBannerDesc')}
          </Notice>

          {!status.platformSupported ? (
            <Notice tone="warn">{t('platformUnsupported')}</Notice>
          ) : null}

          {/* Step 1: Official Antigravity source */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>{t('stepSourceTitle')}</h2>
              <span
                className={`agy-step-badge ${
                  status.source.hashVerified
                    ? 'is-ok'
                    : status.source.exists
                      ? 'is-warn'
                      : 'is-missing'
                }`}
              >
                {status.source.hashVerified ? (
                  <CheckCircle2 size={14} />
                ) : (
                  <AlertTriangle size={14} />
                )}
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
              </span>
            </div>
            <div className="agy-path-row">
              <input
                type="text"
                value={sourcePathDraft}
                onChange={(e) => setSourcePathDraft(e.target.value)}
                onBlur={() => {
                  if (sourcePathDraft !== status.source.path) {
                    void handleSavePathDraft('source');
                  }
                }}
              />
              <button
                type="button"
                className="secondary-button"
                disabled={Boolean(busyAction)}
                onClick={() => void handleBrowsePath('source')}
              >
                {t('browse')}
              </button>
            </div>
          </section>

          {/* Step 2: Electron 44.9.1 runtime */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>
                {t('stepElectronTitle', {
                  version: status.electron.expectedVersion,
                })}
              </h2>
              <span
                className={`agy-step-badge ${
                  status.electron.verified ? 'is-ok' : 'is-missing'
                }`}
              >
                {status.electron.verified ? (
                  <>
                    <CheckCircle2 size={14} />
                    {t('electronVerified', {
                      name: status.electron.archiveName,
                      size: (
                        (status.electron.sizeBytes ?? 0) /
                        (1024 * 1024)
                      ).toFixed(1),
                    })}
                  </>
                ) : (
                  t('electronMissing', { name: status.electron.archiveName })
                )}
              </span>
            </div>
            <p className="agy-hint-line">
              {t('electronDesc', { version: status.electron.expectedVersion })}
            </p>
            {status.electron.error ? (
              <Notice tone="error">{status.electron.error}</Notice>
            ) : null}
            <div className="agy-card-actions">
              <button
                type="button"
                className="primary-button"
                disabled={Boolean(busyAction)}
                onClick={() => void handleDownloadElectron()}
              >
                <Download size={14} />
                {busyAction === 'download-electron'
                  ? t('downloadingElectron')
                  : t('downloadElectron', {
                      version: status.electron.expectedVersion,
                    })}
              </button>
              <button
                type="button"
                className="secondary-button"
                disabled={Boolean(busyAction)}
                onClick={() => void handleBrowsePath('electron')}
              >
                {t('pickLocalArchive')}
              </button>
            </div>
          </section>

          {/* Step 3: Build & lifecycle */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>{t('stepBuildTitle')}</h2>
            </div>

            <label className="agy-field">
              <span>{t('outputDirLabel')}</span>
              <div className="agy-path-row">
                <input
                  type="text"
                  value={outputDirDraft}
                  onChange={(e) => setOutputDirDraft(e.target.value)}
                  onBlur={() => {
                    if (outputDirDraft !== status.copy.outputDir) {
                      void handleSavePathDraft('output');
                    }
                  }}
                />
                <button
                  type="button"
                  className="secondary-button"
                  disabled={Boolean(busyAction)}
                  onClick={() => void handleBrowsePath('output')}
                >
                  {t('browse')}
                </button>
              </div>
            </label>

            <div className="agy-toggle-row">
              <Switch
                checked={status.shareGeminiConfig}
                disabled={Boolean(busyAction)}
                label={t('shareGeminiLabel')}
                onChange={(e) =>
                  void saveAntigravityLabSettings({
                    shareGeminiConfig: e.target.checked,
                  })
                    .then((next) => {
                      setStatus(next);
                      syncDrafts(next);
                    })
                    .catch((err) =>
                      setNotice({ tone: 'error', message: errorMessage(err) }),
                    )
                }
              />
              <p className="agy-hint-line">{t('shareGeminiHint')}</p>
            </div>

            {status.copy.metadata ? (
              <div className="agy-meta-grid">
                <div>
                  <span className="agy-meta-label">{t('buildMetaVersion')}</span>
                  <strong>v{status.copy.metadata.version}</strong>
                </div>
                <div>
                  <span className="agy-meta-label">{t('buildMetaTime')}</span>
                  <strong>
                    {new Date(status.copy.metadata.builtAt).toLocaleString()}
                  </strong>
                </div>
                <div>
                  <span className="agy-meta-label">{t('buildMetaPatches')}</span>
                  <div className="agy-patch-pills">
                    {status.copy.metadata.loginIsolated ? (
                      <span className="agy-mini-badge is-ok">
                        {t('patchLoginIsolated')}
                      </span>
                    ) : null}
                    {status.copy.metadata.contextCapLifted ? (
                      <span className="agy-mini-badge is-ok">
                        {t('patchContextCap')}
                      </span>
                    ) : null}
                    {status.copy.metadata.rendererPatched ? (
                      <span className="agy-mini-badge is-ok">
                        {t('patchRenderer')}
                      </span>
                    ) : null}
                  </div>
                </div>
              </div>
            ) : null}

            <div className="agy-card-actions">
              <button
                type="button"
                className="primary-button"
                disabled={
                  Boolean(busyAction)
                  || !status.platformSupported
                  || !status.source.hashVerified
                  || !status.electron.verified
                }
                onClick={() => void handleBuildCopy()}
              >
                <Hammer size={14} />
                {busyAction === 'build-copy'
                  ? t('buildingCopy')
                  : status.copy.built
                    ? t('rebuildCopy')
                    : t('buildCopy')}
              </button>
              {status.copy.built && capabilities.canLaunchDesktopApps ? (
                <button
                  type="button"
                  className="secondary-button"
                  disabled={Boolean(busyAction)}
                  onClick={() => void handleLaunchCopy()}
                >
                  <Play size={14} />
                  {t('launchCopy')}
                </button>
              ) : null}
              {status.copy.built && capabilities.canOpenFileManager ? (
                <button
                  type="button"
                  className="secondary-button"
                  disabled={Boolean(busyAction)}
                  onClick={() =>
                    void openAntigravityDirectory('copy').catch((e) =>
                      setNotice({ tone: 'error', message: errorMessage(e) }),
                    )
                  }
                >
                  <FolderOpen size={14} />
                  {t('openCopyDir')}
                </button>
              ) : null}
              {status.copy.built ? (
                <button
                  type="button"
                  className="secondary-button danger-button"
                  disabled={Boolean(busyAction) || status.copy.running}
                  onClick={() => setConfirmRemoveCopy(true)}
                >
                  <Trash2 size={14} />
                  {t('removeCopy')}
                </button>
              ) : null}
            </div>
          </section>
        </div>
      ) : (
        <div className="agy-section-stack">
          {/* Catalogue injection preview */}
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>{t('cataloguePreviewTitle')}</h2>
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
                        <td>{entry.displayName}</td>
                        <td>
                          <code>{entry.id}</code>
                        </td>
                        <td>
                          <code>{entry.placeholderModel}</code>
                        </td>
                        <td>
                          {Math.round(entry.contextTokens / 1000)}K /{' '}
                          {Math.round(entry.maxOutputTokens / 1000)}K
                        </td>
                        <td>
                          <div className="agy-patch-pills">
                            {entry.supportsThinking ? (
                              <span className="agy-mini-badge">
                                Thinking ({entry.effort})
                              </span>
                            ) : null}
                            {entry.supportsImages ? (
                              <span className="agy-mini-badge">Vision</span>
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
          <section className="agy-card">
            <div className="agy-card-head">
              <h2>
                <Activity size={16} />
                {t('diagnosticsStatsTitle')}
              </h2>
              {capabilities.canOpenFileManager ? (
                <button
                  type="button"
                  className="secondary-button tiny-button"
                  onClick={() =>
                    void openAntigravityDirectory('diagnostics').catch((e) =>
                      setNotice({ tone: 'error', message: errorMessage(e) }),
                    )
                  }
                >
                  <FolderOpen size={13} />
                  {t('openDiagnosticsDir')}
                </button>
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
                        <td>
                          {call.at ? new Date(call.at).toLocaleTimeString() : '—'}
                        </td>
                        <td>
                          <code>{call.model ?? '—'}</code>
                        </td>
                        <td>{call.userTurns ?? '—'}</td>
                        <td>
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

      {/* Configure Model Dialog */}
      {editingModel ? (
        <Dialog
          title={`${t('editModel')} · ${editingModel.model}`}
          size="md"
          onClose={() => setEditingModel(null)}
          actions={
            <>
              <button
                type="button"
                className="secondary-button"
                onClick={() => setEditingModel(null)}
              >
                {t('cancel')}
              </button>
              <button
                type="button"
                className="primary-button"
                disabled={Boolean(busyAction)}
                onClick={() => void handleSaveEdit()}
              >
                {t('saveChanges')}
              </button>
            </>
          }
        >
          <div className="agy-dialog-form">
            <label className="agy-field">
              <span>{t('displayNameLabel')}</span>
              <input
                type="text"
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
                  min={8}
                  max={10000}
                  step={1}
                  value={editContextK}
                  onChange={(e) => setEditContextK(e.target.value)}
                />
              </label>
              <label className="agy-field">
                <span>{t('wireModeLabel')}</span>
                <select
                  value={editWireMode}
                  onChange={(e) => setEditWireMode(e.target.value as WireMode)}
                >
                  <option value="auto">{t('wireAuto')}</option>
                  <option value="chat_completions">{t('wireChat')}</option>
                  <option value="responses">{t('wireResponses')}</option>
                </select>
              </label>
            </div>
            <div className="agy-field">
              <span>
                <Sliders size={13} /> {t('effortsLabel')}
              </span>
              <div className="agy-effort-pills">
                {REASONING_EFFORT_OPTIONS.map((effort) => {
                  const selected = editEfforts.includes(effort);
                  return (
                    <button
                      key={effort}
                      type="button"
                      className={`agy-effort-btn ${selected ? 'active' : ''}`}
                      onClick={() =>
                        setEditEfforts((prev) =>
                          prev.includes(effort)
                            ? prev.filter((item) => item !== effort)
                            : [...prev, effort],
                        )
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

      {/* Confirm delete isolated copy dialog */}
      {confirmRemoveCopy ? (
        <Dialog
          title={t('removeCopy')}
          tone="danger"
          size="sm"
          onClose={() => setConfirmRemoveCopy(false)}
          actions={
            <>
              <button
                type="button"
                className="secondary-button"
                onClick={() => setConfirmRemoveCopy(false)}
              >
                {t('cancel')}
              </button>
              <button
                type="button"
                className="primary-button danger-button"
                onClick={() => void handleRemoveCopy()}
              >
                {t('removeCopy')}
              </button>
            </>
          }
        >
          <p>{t('confirmRemoveCopy')}</p>
        </Dialog>
      ) : null}
    </div>
  );
}
