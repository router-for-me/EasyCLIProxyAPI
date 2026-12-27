import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  Activity, AlertCircle, AlertTriangle, ArrowLeftRight, CheckCircle2, Download, FolderOpen,
  Hammer, HardDrive, Info, Layers, MessageSquare, Orbit, Package, Play, Plus, RefreshCw,
  Settings2, ShieldCheck, Sliders, Sparkles, Trash2, Wrench, X, type LucideIcon,
} from 'lucide-react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { Badge, type BadgeTone } from '../components/Badge';
import { Button, IconButton } from '../components/Button';
import { Checkbox } from '../components/Checkbox';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { SearchInput } from '../components/SearchInput';
import { SegmentedControl } from '../components/SegmentedControl';
import { Select } from '../components/Select';
import { Switch } from '../components/Switch';
import { Tabs, type TabItem } from '../components/Tabs';
import { useI18n } from '../i18n';
import { agyManageText, type AntigravityManageMessageKey } from '../i18n/antigravityManage';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import { open as openFileDialog, useRuntimeCapabilities, type RuntimeCapabilities } from '../services/platform';
import * as bridge from '../services/antigravityBridge';
import type {
  AddModelEntryInput, AntigravityBridgeStatus, BridgeDirectoryTarget, ConnectionSource,
  DiscoveredModel, ModelTestMode, ModelTestResult, PublicModelConnection, WireMode,
} from '../services/antigravityBridge';
import './AntigravityManagePage.css';

type SubTab = 'models' | 'copy' | 'diagnostics';
type MsgKey = AntigravityManageMessageKey;
type TFn = (key: MsgKey, vars?: Record<string, string | number>) => string;
type NoticeFn = (message: string, tone?: 'info' | 'success' | 'error') => void;
type RunAction = (
  key: string,
  task: () => Promise<AntigravityBridgeStatus>,
  onSuccess?: (next: AntigravityBridgeStatus) => void,
) => Promise<void>;
type PageCtx = {
  t: TFn; locale: string; capabilities: RuntimeCapabilities;
  runAction: RunAction; showNotice: NoticeFn;
  openDir: (target: BridgeDirectoryTarget) => void;
  buildCopy: () => void; launchCopy: () => void;
  browsePath: (kind: 'source' | 'electron') => void;
};

const DATE_TIME_FMT: Intl.DateTimeFormatOptions = { dateStyle: 'short', timeStyle: 'medium' };
const TIME_FMT: Intl.DateTimeFormatOptions = { timeStyle: 'medium' };
const WIRE_MODES: readonly WireMode[] = ['auto', 'chat_completions', 'responses'];
const WIRE_KEYS: Record<WireMode, MsgKey> = { auto: 'wireAuto', chat_completions: 'wireChat', responses: 'wireResponses' };
const TAB_DEFS: readonly { value: SubTab; id: string; panelId: string; labelKey: MsgKey; Icon: LucideIcon }[] = [
  { value: 'models', id: 'agy-tab-models', panelId: 'agy-panel-models', labelKey: 'tabModels', Icon: Layers },
  { value: 'copy', id: 'agy-tab-copy', panelId: 'agy-panel-copy', labelKey: 'tabCopy', Icon: Package },
  { value: 'diagnostics', id: 'agy-tab-diag', panelId: 'agy-panel-diag', labelKey: 'tabDiagnostics', Icon: Activity },
];
const TEST_ACTIONS: readonly [ModelTestMode, LucideIcon, MsgKey][] = [
  ['chat', MessageSquare, 'testChat'],
  ['tools', Wrench, 'testTools'],
];
const PATCH_FLAGS: readonly ['loginIsolated' | 'contextCapLifted' | 'rendererPatched', MsgKey][] = [
  ['loginIsolated', 'patchLoginIsolated'],
  ['contextCapLifted', 'patchContextCap'],
  ['rendererPatched', 'patchRenderer'],
];
const CATALOGUE_COLS: readonly MsgKey[] = ['colDisplayName', 'colModelId', 'colSlot', 'colContext', 'colCapabilities'];
const CALLS_COLS: readonly MsgKey[] = ['colTime', 'colModel', 'colTurns', 'colTokens', 'colStatus'];

const errMsg = (e: unknown): string => (e instanceof Error ? e.message : String(e));
const normUrl = (url: string): string => url.trim().replace(/\/+$/, '');
const fmtK = (tokens: number): string => `${Math.round(tokens / 1000)}K`;
const fmtMb = (bytes: number | null): string => ((bytes ?? 0) / (1024 * 1024)).toFixed(1);
const fmtNum = (locale: string, v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : formatCachedNumber(locale, v);
const fmtTime = (locale: string, v: string | null, opts: Intl.DateTimeFormatOptions): string => {
  if (!v) return '—';
  const d = new Date(v);
  return Number.isNaN(d.getTime()) ? '—' : formatCachedDate(locale, d, opts);
};

function CopyBadge({ copy, t }: { copy: AntigravityBridgeStatus['copy']; t: TFn }) {
  if (copy.archMismatch) return <Badge tone="warning" dot>{t('copyArchMismatch')}</Badge>;
  const tone: BadgeTone = copy.running ? 'success' : copy.built ? 'info' : 'neutral';
  const label = copy.running ? t('copyRunning') : copy.built ? t('copyReady', { version: copy.metadata?.version ?? '' }) : t('copyNotBuilt');
  return <Badge tone={tone} dot>{label}</Badge>;
}

function sourceFailure(source: AntigravityBridgeStatus['source'], t: TFn) {
  if (!source.exists) return t('setupNeedSourceDesc', { versions: source.minimumVersion });
  if (!source.version) return source.message || t('sourceStatusUnreadable');
  if (!source.supportedVersion) {
    return t('setupSourceIncompatibleDesc', { version: source.version, versions: source.minimumVersion });
  }
  return [t('setupSourceCheckFailed'), source.message].filter(Boolean).join(' ');
}

function SourceBadge({ source, compact, t }: {
  source: AntigravityBridgeStatus['source']; compact?: boolean; t: TFn;
}) {
  const label = source.version
    ? t('sourceStatusDetected', { version: source.version })
    : source.exists
      ? t('sourceStatusUnreadable')
      : t('sourceStatusMissing', { versions: source.minimumVersion });
  return <Badge size={compact ? 'sm' : undefined} tone={source.canBuild ? 'neutral' : 'warning'}>{label}</Badge>;
}

function SectionCard({ title, extra, children }: { title: ReactNode; extra?: ReactNode; children: ReactNode }) {
  return (
    <section className="agy-card surface-card">
      <div className="agy-card-head">{title}{extra}</div>
      {children}
    </section>
  );
}

function Field({ label, as = 'label', children }: { label: ReactNode; as?: 'label' | 'div'; children: ReactNode }) {
  const Tag = as;
  return <Tag className="agy-field"><span>{label}</span>{children}</Tag>;
}

function PickerEmpty({ text }: { text: string }) {
  return <div className="agy-picker-empty">{text}</div>;
}

function DataTable<T>({ columns, emptyText, rows, getKey, renderRow, t }: {
  columns: readonly MsgKey[]; emptyText: string; rows: readonly T[];
  getKey: (row: T, index: number) => string; renderRow: (row: T) => ReactNode; t: TFn;
}) {
  if (rows.length === 0) return <p className="agy-muted-note">{emptyText}</p>;
  return (
    <div className="agy-table-wrap">
      <table className="agy-table">
        <thead><tr>{columns.map((col) => <th key={col}>{t(col)}</th>)}</tr></thead>
        <tbody>{rows.map((row, idx) => <tr key={getKey(row, idx)}>{renderRow(row)}</tr>)}</tbody>
      </table>
    </div>
  );
}

const SetupReadinessStrip = memo(function SetupReadinessStrip({
  status, busyAction, ctx,
}: { status: AntigravityBridgeStatus; busyAction: string | null; ctx: PageCtx }) {
  const { t, buildCopy, browsePath } = ctx;
  const { source, electron } = status;
  const { canBuild } = source;
  const invalidLocalZip = electron.localOverride && !electron.verified;
  const titleKey: MsgKey = canBuild ? 'setupReadyTitle' : source.exists ? 'setupSourceIncompatibleTitle' : 'setupNeedSourceTitle';
  const desc = !canBuild ? sourceFailure(source, t)
    : invalidLocalZip ? t('invalidLocalElectron')
    : t('setupReadyDesc', { version: electron.expectedVersion });

  return (
    <section className="agy-setup-strip surface-card">
      <div className="agy-setup-strip-body">
        <div className="agy-setup-strip-title">
          {canBuild ? <Package size={16} aria-hidden="true" /> : <AlertTriangle size={16} aria-hidden="true" />}
          <strong>{t(titleKey)}</strong>
        </div>
        <p className="agy-hint-line">{desc}</p>
        <div className="agy-setup-checks">
          <SourceBadge source={source} compact t={t} />
          {!invalidLocalZip && (
            <Badge size="sm" tone={electron.verified ? 'success' : 'neutral'}>
              {t(electron.verified ? 'setupCheckElectronReady' : 'setupCheckElectronAuto')}
            </Badge>
          )}
          <Badge size="sm" tone="neutral" icon={<HardDrive size={12} />}>{t('setupCheckStorage')}</Badge>
        </div>
      </div>
      <div className="agy-setup-strip-actions">
        {canBuild ? (
          <Button variant="primary" size="sm" icon={<Hammer size={14} />} loading={busyAction === 'build-copy'} disabled={Boolean(busyAction) || !status.platformSupported || status.copy.running || invalidLocalZip} onClick={buildCopy}>
            {t(busyAction === 'build-copy' ? 'buildingCopy' : 'oneClickBuild')}
          </Button>
        ) : (
          <Button variant="primary" size="sm" icon={<FolderOpen size={14} />} disabled={Boolean(busyAction)} onClick={() => browsePath('source')}>
            {t('setupPickSource')}
          </Button>
        )}
      </div>
    </section>
  );
});

const ModelConnectionItem = memo(function ModelConnectionItem({
  conn, testRes, testingMode, anyTesting, anyBusy, isRemoving, onTest, onEdit, onDismissTest, ctx,
}: {
  conn: PublicModelConnection; testRes?: ModelTestResult; testingMode: ModelTestMode | null;
  anyTesting: boolean; anyBusy: boolean; isRemoving: boolean;
  onTest: (conn: PublicModelConnection, mode: ModelTestMode) => void;
  onEdit: (conn: PublicModelConnection) => void;
  onDismissTest: (id: string) => void;
  ctx: PageCtx;
}) {
  const { t, runAction } = ctx;
  const hasExplicitOverride = Array.isArray(conn.reasoningEffortsOverride);
  const activeEfforts = hasExplicitOverride
    ? conn.reasoningEffortsOverride!
    : conn.reasoningEfforts.length > 0
      ? conn.reasoningEfforts
      : conn.defaultReasoningEfforts;
  return (
    <li className={`agy-model-item${conn.enabled ? '' : ' is-disabled'}`}>
      <div className="agy-model-row-top">
        <div className="agy-model-main">
          <div className="agy-model-title-row">
            <Switch
              size="sm" checked={conn.enabled} disabled={anyBusy} aria-label={conn.model}
              onChange={(e) => void runAction(`toggle:${conn.id}`, () => bridge.updateAntigravityModel({ id: conn.id, enabled: e.target.checked }))}
            />
            <span className="agy-model-name">{conn.displayName || conn.model}</span>
            <Badge size="sm" tone={conn.source === 'cpa' ? 'info' : 'neutral'}>{t(conn.source === 'cpa' ? 'badgeCpa' : 'badgeCustom')}</Badge>
            <Badge size="sm" tone="neutral">{fmtK(conn.contextTokens)}</Badge>
            {conn.orchestratorContextTokens ? (
              <Badge size="sm" tone="neutral">{t('badgeExecContext', { k: fmtK(conn.orchestratorContextTokens) })}</Badge>
            ) : null}
            {conn.orchestratorOnly ? <Badge size="sm" tone="warning">{t('badgeOrchestratorOnly')}</Badge> : null}
            <Badge size="sm" tone="neutral">{t(WIRE_KEYS[conn.wireMode])}</Badge>
            {conn.supportsImages ? <Badge size="sm" tone="accent">{t('imagesToggle')}</Badge> : null}
          </div>
          <div className="agy-model-meta">
            <code>{conn.model}</code>
            <span className="agy-meta-dot" aria-hidden="true">·</span>
            <span className="agy-meta-url" title={conn.baseUrl}>{conn.baseUrl}</span>
            {activeEfforts.length > 0 ? (
              <><span className="agy-meta-dot" aria-hidden="true">·</span><span>{t('effortsLabel')}: {activeEfforts.join(', ')}</span></>
            ) : hasExplicitOverride ? (
              <><span className="agy-meta-dot" aria-hidden="true">·</span><span>{t('effortsNone')}</span></>
            ) : null}
          </div>
        </div>
        <div className="agy-model-actions">
          {TEST_ACTIONS.map(([mode, Icon, labelKey]) => (
            <Button
              key={mode} variant="secondary" size="xs" icon={<Icon size={13} />}
              loading={testingMode === mode} disabled={anyTesting || anyBusy} onClick={() => onTest(conn, mode)}
            >
              {t(testingMode === mode ? 'testing' : labelKey)}
            </Button>
          ))}
          <Button variant="secondary" size="xs" icon={<Settings2 size={13} />} disabled={anyBusy} onClick={() => onEdit(conn)}>
            {t('editModel')}
          </Button>
          <Button
            variant="danger" size="xs" icon={<Trash2 size={13} />} loading={isRemoving} disabled={anyBusy}
            onClick={() => void runAction(`remove:${conn.id}`, () => bridge.removeAntigravityModel(conn.id), () => onDismissTest(conn.id))}
          >
            {t('remove')}
          </Button>
        </div>
      </div>
      {testRes ? (
        <div className={`agy-test-feedback ${testRes.ok ? 'is-ok' : 'is-fail'}`}>
          <span className="agy-test-feedback-main">
            {testRes.ok ? <CheckCircle2 size={14} aria-hidden="true" /> : <AlertCircle size={14} aria-hidden="true" />}
            <span>{t(testRes.ok ? 'testPassed' : 'testFailed', { ms: testRes.latencyMs, wire: testRes.wireUsed, msg: testRes.message })}</span>
          </span>
          <IconButton variant="ghost" size="xs" aria-label={t('dismissTestResult')} onClick={() => onDismissTest(conn.id)}>
            <X size={13} aria-hidden="true" />
          </IconButton>
        </div>
      ) : null}
    </li>
  );
});

const CopySettingsPanel = memo(function CopySettingsPanel({
  status, busyAction, onRequestRemove, ctx,
}: { status: AntigravityBridgeStatus; busyAction: string | null; onRequestRemove: () => void; ctx: PageCtx }) {
  const { t, locale, capabilities, runAction, showNotice, openDir, buildCopy, launchCopy, browsePath } = ctx;
  const [sourcePathDraft, setSourcePathDraft] = useState(status.source.path);
  useEffect(() => { setSourcePathDraft(status.source.path); }, [status]);

  const anyBusy = Boolean(busyAction);
  const { copy, source, electron } = status;
  const invalidLocalZip = electron.localOverride && !electron.verified;
  const electronError = electron.archiveNameMismatch ? t('electronMismatch', { name: electron.archiveName })
    : invalidLocalZip && electron.archiveExists && !electron.checksumsExists
      ? t('electronChecksumMissing', { name: electron.checksumsPath.split(/[\\/]/).pop() ?? '' })
      : electron.error;
  const meta = copy.metadata;
  const storageRows: readonly [MsgKey, string][] = [
    ['storageRootLabel', status.bridgeRootDir],
    ['storageCopyPathLabel', copy.outputDir],
    ['storageProfilePathLabel', status.profileDir],
  ];
  const dirButtons: readonly [BridgeDirectoryTarget, MsgKey, boolean][] = [
    ['copy', 'openCopyDir', copy.built],
    ['profile', 'openProfileDir', true],
  ];
  const metaTiles: readonly [MsgKey, ReactNode][] = meta ? [
    ['buildMetaVersion', <strong>{`v${meta.version}`}</strong>],
    ['buildMetaTime', <strong>{fmtTime(locale, meta.builtAt, DATE_TIME_FMT)}</strong>],
    ['buildMetaPatches', (
      <div className="agy-patch-pills">
        {PATCH_FLAGS.map(([field, key]) => meta[field] ? <Badge key={field} size="sm" tone="success">{t(key)}</Badge> : null)}
      </div>
    )],
  ] : [];

  const handleDownloadElectron = () =>
    void runAction('download-electron', bridge.downloadAntigravityElectron, (next) => {
      showNotice(t('electronVerified', { name: next.electron.archiveName, size: fmtMb(next.electron.sizeBytes) }), 'success');
    });

  return (
    <>
      <Notice tone="info" title={t('isolationBannerTitle')} icon={<ShieldCheck size={16} />} live={false}>{t('isolationBannerDesc')}</Notice>
      {!status.platformSupported ? <Notice tone="warn" live={false}>{t('platformUnsupported')}</Notice> : null}

      <SectionCard title={<h2><HardDrive size={16} aria-hidden="true" />{t('storageCardTitle')}</h2>} extra={<CopyBadge copy={copy} t={t} />}>
        <div className="agy-storage-list">
          {storageRows.map(([labelKey, path]) => (
            <div key={labelKey} className="agy-storage-row">
              <span className="agy-storage-label">{t(labelKey)}</span>
              <code className="agy-storage-path" title={path}>{path}</code>
            </div>
          ))}
        </div>
        {metaTiles.length > 0 ? (
          <div className="agy-meta-grid">
            {metaTiles.map(([labelKey, content]) => (
              <div key={labelKey} className="agy-meta-tile"><span className="agy-meta-label">{t(labelKey)}</span>{content}</div>
            ))}
          </div>
        ) : null}
        <div className="agy-card-actions agy-build-actions">
          <Button
            variant="primary" size="sm" icon={<Hammer size={14} />} loading={busyAction === 'build-copy'}
            disabled={anyBusy || !status.platformSupported || !source.canBuild || copy.running || invalidLocalZip} onClick={buildCopy}
          >
            {t(busyAction === 'build-copy' ? 'buildingCopy' : copy.built ? 'rebuildCopy' : 'buildCopy')}
          </Button>
          {copy.built && capabilities.canLaunchDesktopApps ? (
            <Button variant="secondary" size="sm" icon={<Play size={14} />} loading={busyAction === 'launch-copy'} disabled={anyBusy} onClick={launchCopy}>
              {t('launchCopy')}
            </Button>
          ) : null}
          {capabilities.canOpenFileManager && dirButtons.map(([target, labelKey, show]) => show ? (
            <Button key={target} variant="secondary" size="sm" icon={<FolderOpen size={14} />} disabled={anyBusy} onClick={() => openDir(target)}>
              {t(labelKey)}
            </Button>
          ) : null)}
          {copy.built ? (
            <Button variant="danger" size="sm" className="agy-action-end" icon={<Trash2 size={14} />} disabled={anyBusy || copy.running} onClick={onRequestRemove}>
              {t('removeCopy')}
            </Button>
          ) : null}
        </div>
      </SectionCard>

      <SectionCard title={<h2>{t('stepSourceTitle')}</h2>} extra={<SourceBadge source={source} t={t} />}>
        {!source.canBuild && source.exists && <Notice tone="warn" live={false}>{sourceFailure(source, t)}</Notice>}
        <Field label={t('sourcePathLabel')}>
          <div className="agy-path-row">
            <input
              type="text" className="agy-input agy-input-mono" value={sourcePathDraft}
              onChange={(e) => setSourcePathDraft(e.target.value)}
              onBlur={() => {
                if (sourcePathDraft !== source.path) void runAction('save-source', () => bridge.saveAntigravityBridgeSettings({ sourcePath: sourcePathDraft }));
              }}
            />
            <Button variant="secondary" size="sm" disabled={anyBusy} onClick={() => browsePath('source')}>{t('browse')}</Button>
          </div>
        </Field>
      </SectionCard>

      <SectionCard
        title={<h2>{t('advancedCardTitle')}</h2>}
        extra={
          <Badge tone={invalidLocalZip ? 'danger' : electron.verified ? 'success' : 'neutral'} icon={electron.verified ? <CheckCircle2 size={13} /> : undefined}>
            {electron.verified
              ? t('electronVerified', { name: electron.archiveName, size: fmtMb(electron.sizeBytes) })
              : invalidLocalZip ? t('invalidLocalElectron') : t('electronMissing', { name: electron.archiveName })}
          </Badge>
        }
      >
        <div className="agy-toggle-box">
          <Switch
            checked={status.shareGeminiConfig} disabled={anyBusy} label={t('shareGeminiLabel')}
            onChange={(e) => void runAction('share-gemini', () => bridge.saveAntigravityBridgeSettings({ shareGeminiConfig: e.target.checked }))}
          />
          <p className="agy-hint-line">{t('shareGeminiHint')}</p>
        </div>
        <div className="agy-toggle-box">
          <Switch
            checked={status.syncMcpConfig} disabled={anyBusy} label={t('syncMcpLabel')}
            onChange={(e) => void runAction('sync-mcp', () => bridge.saveAntigravityBridgeSettings({ syncMcpConfig: e.target.checked }))}
          />
          <p className="agy-hint-line">{t('syncMcpHint')}</p>
        </div>
        <p className="agy-hint-line">{t('electronDesc', { version: electron.expectedVersion })}</p>
        {electronError ? <Notice tone="error" live={false}>{electronError}</Notice> : null}
        <div className="agy-card-actions">
          {electron.localOverride ? (
            <Button variant="secondary" size="sm" disabled={anyBusy} onClick={() => void runAction('reset-electron', () => bridge.saveAntigravityBridgeSettings({ electronArchivePath: '' }))}>
              {t('automaticElectron')}
            </Button>
          ) : (
            <Button variant="secondary" size="sm" icon={<Download size={14} />} loading={busyAction === 'download-electron'} disabled={anyBusy} onClick={handleDownloadElectron}>
              {busyAction === 'download-electron' ? t('downloadingElectron') : t('downloadElectron', { version: electron.expectedVersion })}
            </Button>
          )}
          <Button variant="secondary" size="sm" disabled={anyBusy} onClick={() => browsePath('electron')}>{t('pickLocalArchive')}</Button>
        </div>
      </SectionCard>
    </>
  );
});

const DiagnosticsPanel = memo(function DiagnosticsPanel({
  diagnostics, ctx,
}: { diagnostics: AntigravityBridgeStatus['diagnostics']; ctx: PageCtx }) {
  const { t, locale, capabilities, openDir } = ctx;
  const stats = useMemo((): readonly [MsgKey, string][] => [
    ['statTotalRequests', fmtNum(locale, diagnostics.totalRequests)],
    ['statExternalRequests', fmtNum(locale, diagnostics.externalRequests)],
    ['statPromptTokens', fmtNum(locale, diagnostics.promptTokens)],
    ['statCacheHitRate', `${(diagnostics.cacheHitRate * 100).toFixed(1)}%`],
  ], [diagnostics.cacheHitRate, diagnostics.externalRequests, diagnostics.promptTokens, diagnostics.totalRequests, locale]);

  return (
    <>
      <SectionCard title={<h2><Layers size={16} aria-hidden="true" />{t('cataloguePreviewTitle')}</h2>}>
        <p className="agy-hint-line">{t('cataloguePreviewHint')}</p>
        <DataTable
          columns={CATALOGUE_COLS} emptyText={t('noCatalogueEntries')} rows={diagnostics.cataloguePreview}
          getKey={(entry) => entry.id} t={t}
          renderRow={(entry) => (
            <>
              <td className="agy-cell-strong">{entry.displayName}</td>
              <td><code>{entry.id}</code></td>
              <td><code>{entry.placeholderModel}</code></td>
              <td className="agy-cell-num">
                {`${fmtK(entry.contextTokens)} / ${fmtK(entry.maxOutputTokens)}`}
                {entry.orchestratorContextTokens !== entry.contextTokens ? (
                  <span className="agy-cell-sub">{` · ${t('badgeExecContext', { k: fmtK(entry.orchestratorContextTokens) })}`}</span>
                ) : null}
              </td>
              <td>
                <div className="agy-patch-pills">
                  {entry.orchestratorOnly ? <Badge size="sm" tone="warning">{t('badgeOrchestratorOnly')}</Badge> : null}
                  {entry.supportsThinking ? <Badge size="sm" tone="info">{`Thinking (${entry.effort})`}</Badge> : null}
                  {entry.supportsImages ? <Badge size="sm" tone="accent">{t('imagesToggle')}</Badge> : null}
                </div>
              </td>
            </>
          )}
        />
      </SectionCard>

      <SectionCard
        title={<h2><Activity size={16} aria-hidden="true" />{t('diagnosticsStatsTitle')}</h2>}
        extra={capabilities.canOpenFileManager ? (
          <Button variant="secondary" size="xs" icon={<FolderOpen size={13} />} onClick={() => openDir('diagnostics')}>{t('openDiagnosticsDir')}</Button>
        ) : null}
      >
        <div className="agy-stats-grid">
          {stats.map(([labelKey, value]) => (
            <div key={labelKey} className="agy-stat-box"><span>{t(labelKey)}</span><strong>{value}</strong></div>
          ))}
        </div>
        <h3 className="agy-subhead">{t('recentCallsTitle')}</h3>
        <DataTable
          columns={CALLS_COLS} emptyText={t('noRecentCalls')} rows={diagnostics.recentCalls}
          getKey={(call, idx) => `${call.at ?? ''}-${idx}`} t={t}
          renderRow={(call) => (
            <>
              <td className="agy-cell-num">{fmtTime(locale, call.at, TIME_FMT)}</td>
              <td>
                <div className="agy-patch-pills">
                  <code>{call.providerModel ?? call.model ?? '—'}</code>
                  {call.reasoningEffort ? <Badge size="sm" tone="info">{call.reasoningEffort}</Badge> : null}
                </div>
              </td>
              <td className="agy-cell-num">{call.userTurns ?? '—'}</td>
              <td className="agy-cell-num">
                {`${fmtNum(locale, call.promptTokens)} / ${fmtNum(locale, call.cachedTokens)} / ${fmtNum(locale, call.outputTokens)}`}
              </td>
              <td>
                <div className="agy-patch-pills">
                  {call.failed ? (
                    <Badge size="sm" tone="danger">{t('callFailed')}</Badge>
                  ) : call.cancelled ? (
                    <Badge size="sm" tone="warning">{t('callCancelled')}</Badge>
                  ) : (
                    <Badge size="sm" tone="success">{t('callOk')}</Badge>
                  )}
                  {(call.postAttempts ?? 0) > 1 ? (
                    <Badge size="sm" tone="neutral">{t('callRetries', { n: call.postAttempts ?? 0 })}</Badge>
                  ) : null}
                </div>
              </td>
            </>
          )}
        />
      </SectionCard>
    </>
  );
});

const AddModelsDialog = memo(function AddModelsDialog({
  open, status, busyAction, onClose, ctx,
}: { open: boolean; status: AntigravityBridgeStatus | null; busyAction: string | null; onClose: () => void; ctx: PageCtx }) {
  const { t, runAction, showNotice } = ctx;
  const [sourceKind, setSourceKind] = useState<ConnectionSource>('cpa');
  const [customBaseUrl, setCustomBaseUrl] = useState('');
  const [customApiKey, setCustomApiKey] = useState('');
  const [manualModelId, setManualModelId] = useState('');
  const [discovery, setDiscovery] = useState<{ items: DiscoveredModel[]; queried: boolean; loading: boolean }>({
    items: [], queried: false, loading: false,
  });
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [modelFilter, setModelFilter] = useState('');
  const fetchReqIdRef = useRef(0);

  const fetchModelsFor = useCallback(async (
    targetSource: ConnectionSource,
    opts?: { cpaApiKey?: string; baseUrl?: string; apiKey?: string },
  ) => {
    const baseUrl = opts?.baseUrl ?? customBaseUrl;
    if (targetSource === 'custom' && !baseUrl.trim()) return;
    const reqId = ++fetchReqIdRef.current;
    setDiscovery((prev) => ({ ...prev, loading: true, queried: false }));
    try {
      const items = await bridge.discoverAntigravityModels({
        source: targetSource,
        baseUrl: targetSource === 'custom' ? baseUrl : undefined,
        apiKey: targetSource === 'custom' ? (opts?.apiKey ?? customApiKey) : undefined,
        cpaApiKey: targetSource === 'cpa' ? (opts?.cpaApiKey ?? status?.cpa.selectedApiKey) : undefined,
      });
      if (reqId !== fetchReqIdRef.current) return;
      setDiscovery({ items, queried: true, loading: false });
      setSelectedIds(new Set());
    } catch (error) {
      if (reqId !== fetchReqIdRef.current) return;
      setDiscovery((prev) => ({ ...prev, loading: false }));
      showNotice(errMsg(error), 'error');
    }
  }, [customApiKey, customBaseUrl, showNotice, status?.cpa.selectedApiKey]);

  const prevOpenRef = useRef(false);
  useEffect(() => {
    const justOpened = open && !prevOpenRef.current;
    prevOpenRef.current = open;
    if (!open) {
      fetchReqIdRef.current += 1;
      setDiscovery((prev) => (prev.loading ? { ...prev, loading: false } : prev));
      return;
    }
    if (!justOpened) return;
    setSelectedIds(new Set());
    setModelFilter('');
    setManualModelId('');
    if (sourceKind === 'cpa') void fetchModelsFor('cpa');
  }, [open, sourceKind, fetchModelsFor]);

  const filtered = useMemo(() => {
    const q = modelFilter.trim().toLowerCase();
    return q ? discovery.items.filter((m) => m.id.toLowerCase().includes(q)) : discovery.items;
  }, [discovery.items, modelFilter]);

  const connectedModelIds = useMemo(() => {
    const ids = new Set<string>();
    if (!status) return ids;
    const normalizedCustom = normUrl(customBaseUrl);
    for (const conn of status.connections) {
      if (conn.source !== sourceKind) continue;
      if (sourceKind === 'custom' && normalizedCustom && normUrl(conn.baseUrl) !== normalizedCustom) continue;
      ids.add(conn.model);
    }
    return ids;
  }, [status, sourceKind, customBaseUrl]);

  const visibleSelectedCount = useMemo(
    () => filtered.reduce((n, m) => n + (selectedIds.has(m.id) ? 1 : 0), 0),
    [filtered, selectedIds],
  );
  const cpaKeyOptions = useMemo(
    () => (status?.cpa.availableKeys ?? []).map((k) => ({ value: k.key, label: k.remark ? `${k.remark} (${k.masked})` : k.masked })),
    [status?.cpa.availableKeys],
  );
  const sourceSegmentItems = useMemo(
    () => [{ value: 'cpa' as const, label: t('sourceCpa') }, { value: 'custom' as const, label: t('sourceCustom') }],
    [t],
  );

  if (!open || !status) return null;

  const anyBusy = Boolean(busyAction);
  const allVisibleSelected = filtered.length > 0 && visibleSelectedCount === filtered.length;
  const someVisibleSelected = visibleSelectedCount > 0 && !allVisibleSelected;
  const endpointArgs = sourceKind === 'custom' ? { baseUrl: customBaseUrl, apiKey: customApiKey } : {};

  const updateSelection = (ids: Iterable<string>, checked: boolean) => {
    const next = new Set(selectedIds);
    for (const id of ids) { if (checked) next.add(id); else next.delete(id); }
    setSelectedIds(next);
  };

  const addModels = (key: string, models: AddModelEntryInput[], onDone: () => void) =>
    void runAction(key, () => bridge.addAntigravityModels({ source: sourceKind, ...endpointArgs, models }), onDone);

  const handleSourceKindChange = (nextKind: ConnectionSource) => {
    if (nextKind === sourceKind) return;
    fetchReqIdRef.current += 1;
    setSourceKind(nextKind);
    setDiscovery({ items: [], queried: false, loading: false });
    setSelectedIds(new Set());
    setModelFilter('');
    if (nextKind === 'cpa') void fetchModelsFor('cpa');
  };

  const handleAddSelected = () => {
    if (anyBusy || (sourceKind === 'custom' && !customBaseUrl.trim())) return;
    const chosen = discovery.items.filter((m) => selectedIds.has(m.id));
    if (chosen.length) addModels('add-models', chosen.map(({ id, reasoningEfforts, contextTokens }) => ({ id, reasoningEfforts, contextTokens })), () => { setSelectedIds(new Set()); onClose(); });
  };

  const handleManualAdd = () => {
    if (anyBusy || (sourceKind === 'custom' && !customBaseUrl.trim())) return;
    const id = manualModelId.trim();
    if (id) addModels('manual-add', [{ id }], () => setManualModelId(''));
  };

  const handleCpaKeyChange = (key: string) => {
    if (key === status.cpa.selectedApiKey) return;
    void runAction('save-key', () => bridge.saveAntigravityBridgeSettings({ defaultCpaApiKey: key }), () => {
      if (sourceKind === 'cpa') void fetchModelsFor('cpa', { cpaApiKey: key });
    });
  };

  const outerEmptyKey: MsgKey | null = discovery.loading
    ? 'fetchingModels'
    : discovery.queried ? (discovery.items.length === 0 ? 'noDiscoveredModels' : null)
      : sourceKind === 'custom' ? 'customFetchPrompt' : null;

  return (
    <Dialog
      title={t('addModelsDialogTitle')} subtitle={t('addModelsDialogSubtitle')} size="lg" scrollable
      actionsClassName="agy-add-dialog-actions" onClose={onClose}
      actions={
        <>
          <div className="agy-picker-foot-left">
            {discovery.items.length > 0 ? <span className="agy-muted-note">{t('selectedCount', { selected: selectedIds.size, total: discovery.items.length })}</span> : null}
            {selectedIds.size > 0 ? <Button variant="link" muted onClick={() => setSelectedIds(new Set())}>{t('clearSelection')}</Button> : null}
          </div>
          <div className="agy-dialog-action-buttons">
            <Button variant="secondary" size="sm" onClick={onClose}>{t('close')}</Button>
            <Button variant="primary" size="sm" icon={<Plus size={14} />} loading={busyAction === 'add-models'} disabled={selectedIds.size === 0 || anyBusy || (sourceKind === 'custom' && !customBaseUrl.trim())} onClick={handleAddSelected}>
              {busyAction === 'add-models' ? t('addingModels') : selectedIds.size > 0 ? t('addSelectedModelsCount', { count: selectedIds.size }) : t('addSelectedModels')}
            </Button>
          </div>
        </>
      }
    >
      <div className="agy-add-dialog-body">
        <div className="agy-add-source-bar">
          <SegmentedControl className="agy-source-segmented" items={sourceSegmentItems} value={sourceKind} onChange={handleSourceKindChange} />
          <Button
            variant="secondary" size="sm" icon={<RefreshCw size={14} />} loading={discovery.loading}
            disabled={discovery.loading || anyBusy || (sourceKind === 'custom' && !customBaseUrl.trim())}
            onClick={() => void fetchModelsFor(sourceKind)}
          >
            {t(discovery.loading ? 'fetchingModels' : discovery.queried ? 'refreshModels' : 'fetchModels')}
          </Button>
        </div>

        <div className="agy-form-grid">
          {sourceKind === 'cpa' ? (
            <>
              <Field label={t('cpaEndpointLabel')}>
                <input type="text" className="agy-input agy-input-mono is-readonly" value={status.cpa.baseUrl} readOnly />
              </Field>
              <Field as="div" label={t('cpaKeyLabel')}>
                <Select className="agy-select-menu" value={status.cpa.selectedApiKey} aria-label={t('cpaKeyLabel')} disabled={anyBusy} onChange={(event) => handleCpaKeyChange(event.target.value)}>
                  {cpaKeyOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
                </Select>
              </Field>
            </>
          ) : (
            <>
              <Field label={t('customBaseUrlLabel')}>
                <input type="url" className="agy-input agy-input-mono" value={customBaseUrl} placeholder={t('customBaseUrlPlaceholder')} onChange={(e) => setCustomBaseUrl(e.target.value)} />
              </Field>
              <Field label={t('customApiKeyLabel')}>
                <input type="password" className="agy-input" autoComplete="off" value={customApiKey} placeholder={t('customApiKeyPlaceholder')} onChange={(e) => setCustomApiKey(e.target.value)} />
              </Field>
            </>
          )}
        </div>

        {outerEmptyKey ? <PickerEmpty text={t(outerEmptyKey)} /> : discovery.queried ? (
          <div className="agy-picker">
            <div className="agy-picker-head">
              <div className="agy-picker-head-left">
                <Checkbox size="sm" checked={allVisibleSelected} indeterminate={someVisibleSelected} label={t('selectAll')} onChange={(e) => updateSelection(filtered.map((m) => m.id), e.target.checked)} />
                <Badge size="sm" tone="neutral">{modelFilter.trim() ? `${filtered.length} / ${discovery.items.length}` : discovery.items.length}</Badge>
              </div>
              <SearchInput size="compact" containerClassName="agy-picker-search" value={modelFilter} placeholder={t('searchModelsPlaceholder')} aria-label={t('searchModelsPlaceholder')} onChange={setModelFilter} />
            </div>
            {filtered.length === 0 ? <PickerEmpty text={t('noMatchingModels')} /> : (
              <div className="agy-picker-list agy-picker-list-modal">
                {filtered.map((model) => {
                  const checked = selectedIds.has(model.id);
                  const alreadyConnected = connectedModelIds.has(model.id);
                  return (
                    <label key={model.id} className={`agy-picker-row${checked ? ' is-selected' : ''}${alreadyConnected ? ' is-added' : ''}`}>
                      <Checkbox size="sm" checked={checked} onChange={(e) => updateSelection([model.id], e.target.checked)} />
                      <span className="agy-picker-id" title={model.id}>{model.id}</span>
                      <span className="agy-picker-badges">
                        {alreadyConnected ? <Badge size="sm" tone="success">{t('alreadyAdded')}</Badge> : null}
                        {model.contextTokens ? <Badge size="sm" tone="neutral">{fmtK(model.contextTokens)}</Badge> : null}
                        {model.reasoningEfforts?.length ? <Badge size="sm" tone="neutral">{model.reasoningEfforts.join('/')}</Badge> : null}
                      </span>
                    </label>
                  );
                })}
              </div>
            )}
          </div>
        ) : null}

        <div className="agy-manual-section">
          <span className="agy-manual-label">{t('manualAddLabel')}</span>
          <div className="agy-manual-add">
            <input
              type="text" className="agy-input agy-input-mono" value={manualModelId} placeholder={t('manualModelPlaceholder')}
              onChange={(e) => setManualModelId(e.target.value)}
              onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); handleManualAdd(); } }}
            />
            <Button
              variant="secondary" size="sm" icon={<Plus size={14} />} loading={busyAction === 'manual-add'}
              disabled={!manualModelId.trim() || anyBusy || (sourceKind === 'custom' && !customBaseUrl.trim())}
              onClick={handleManualAdd}
            >
              {t('manualAddButton')}
            </Button>
          </div>
        </div>
      </div>
    </Dialog>
  );
});

const EditModelDialog = memo(function EditModelDialog({
  model, busyAction, onClose, ctx,
}: { model: PublicModelConnection; busyAction: string | null; onClose: () => void; ctx: PageCtx }) {
  const { t, runAction } = ctx;
  const initialHasOverride = Array.isArray(model.reasoningEffortsOverride);
  const initialEfforts = initialHasOverride
    ? model.reasoningEffortsOverride!
    : model.reasoningEfforts.length > 0
      ? model.reasoningEfforts
      : model.defaultReasoningEfforts;
  const [displayName, setDisplayName] = useState(model.displayName ?? '');
  const [contextK, setContextK] = useState(String(Math.round(model.contextTokens / 1000)));
  const [orchestratorContextK, setOrchestratorContextK] = useState(
    model.orchestratorContextTokens ? String(Math.round(model.orchestratorContextTokens / 1000)) : '',
  );
  const [orchestratorOnly, setOrchestratorOnly] = useState(model.orchestratorOnly);
  const [wireMode, setWireMode] = useState<WireMode>(model.wireMode);
  const [supportsImages, setSupportsImages] = useState(model.supportsImages);
  const [efforts, setEfforts] = useState<string[]>(initialEfforts);
  const [useAutoEfforts, setUseAutoEfforts] = useState(!initialHasOverride && model.reasoningEfforts.length === 0);
  const [error, setError] = useState<string | null>(null);
  const [orchError, setOrchError] = useState<string | null>(null);

  const wireModeOptions = useMemo(
    () => WIRE_MODES.map((value) => ({ value, label: t(WIRE_KEYS[value]) })),
    [t],
  );

  const handleSave = () => {
    const parsedK = Math.round(Number(contextK));
    if (!Number.isFinite(parsedK) || parsedK < 8 || parsedK > 10000) { setError(t('contextRangeError')); return; }
    const trimmedOrch = orchestratorContextK.trim();
    let parsedOrchK: number | undefined;
    if (trimmedOrch !== '') {
      const n = Math.round(Number(trimmedOrch));
      if (!Number.isFinite(n) || n < 8 || n > 10000) { setOrchError(t('contextRangeError')); return; }
      parsedOrchK = n;
    }
    setError(null);
    setOrchError(null);
    void runAction('save-edit', () => bridge.updateAntigravityModel({
      id: model.id,
      displayName,
      contextTokens: parsedK * 1000,
      ...(parsedOrchK !== undefined
        ? { orchestratorContextTokens: parsedOrchK * 1000 }
        : { clearOrchestratorContext: true }),
      orchestratorOnly,
      wireMode,
      supportsImages,
      ...(useAutoEfforts ? { resetReasoningEfforts: true } : { reasoningEffortsOverride: efforts }),
    }), onClose);
  };

  const toggleEffort = (effort: string) => {
    setUseAutoEfforts(false);
    setEfforts((prev) => {
      const next = prev.includes(effort) ? prev.filter((item) => item !== effort) : [...prev, effort];
      return bridge.REASONING_EFFORT_OPTIONS.filter((item) => next.includes(item));
    });
  };

  const restoreAutoEfforts = () => {
    setUseAutoEfforts(true);
    setEfforts(model.defaultReasoningEfforts);
  };

  return (
    <Dialog
      title={`${t('editModel')} · ${model.model}`} size="md" actionsClassName="agy-dialog-actions" onClose={onClose}
      actions={
        <>
          <Button variant="secondary" size="sm" onClick={onClose}>{t('cancel')}</Button>
          <Button variant="primary" size="sm" loading={busyAction === 'save-edit'} disabled={Boolean(busyAction)} onClick={handleSave}>{t('saveChanges')}</Button>
        </>
      }
    >
      <div className="agy-dialog-form">
        <Field label={t('displayNameLabel')}>
          <input type="text" className="agy-input" value={displayName} placeholder={t('displayNamePlaceholder')} onChange={(e) => setDisplayName(e.target.value)} />
        </Field>
        <div className="agy-form-grid">
          <Field label={t('contextLabel')}>
            <input
              type="number" className={`agy-input${error ? ' is-invalid' : ''}`} min={8} max={10000} step={1}
              value={contextK} aria-invalid={Boolean(error)}
              onChange={(e) => { setContextK(e.target.value); if (error) setError(null); }}
            />
            {error ? <small className="agy-field-error">{error}</small> : null}
          </Field>
          <Field as="div" label={t('wireModeLabel')}>
            <Select className="agy-select-menu" value={wireMode} aria-label={t('wireModeLabel')} onChange={(event) => setWireMode(event.target.value as WireMode)}>
              {wireModeOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
            </Select>
          </Field>
        </div>
        <Field label={t('orchestratorContextLabel')}>
          <input
            type="number" className={`agy-input${orchError ? ' is-invalid' : ''}`} min={8} max={10000} step={1}
            value={orchestratorContextK} placeholder={t('orchestratorContextPlaceholder')} aria-invalid={Boolean(orchError)}
            onChange={(e) => { setOrchestratorContextK(e.target.value); if (orchError) setOrchError(null); }}
          />
          {orchError ? <small className="agy-field-error">{orchError}</small> : <small className="agy-muted-note">{t('orchestratorContextHint')}</small>}
        </Field>
        <Field
          as="div"
          label={
            <div className="agy-field-head-row">
              <span className="agy-field-head-title"><Sliders size={13} aria-hidden="true" />{t('effortsLabel')}</span>
              {!useAutoEfforts ? (
                <Button variant="link" muted onClick={restoreAutoEfforts}>{t('effortsResetAuto')}</Button>
              ) : null}
            </div>
          }
        >
          <div className="agy-effort-pills">
            {bridge.REASONING_EFFORT_OPTIONS.map((effort) => (
              <button key={effort} type="button" className={`agy-effort-btn${efforts.includes(effort) ? ' active' : ''}`} onClick={() => toggleEffort(effort)}>
                {effort}
              </button>
            ))}
          </div>
          <small className="agy-muted-note">
            {useAutoEfforts
              ? (model.defaultReasoningEfforts.length > 0 ? t('effortsAutoHint', { efforts: model.defaultReasoningEfforts.join(', ') }) : t('effortsNone'))
              : (efforts.length === 0 ? t('effortsBareActive') : efforts.join(', '))}
          </small>
        </Field>
        <div className="agy-dialog-switches">
          <Switch checked={supportsImages} label={t('imagesToggle')} onChange={(e) => setSupportsImages(e.target.checked)} />
          <div className="agy-switch-with-hint">
            <Switch checked={orchestratorOnly} label={t('orchestratorOnlyToggle')} onChange={(e) => setOrchestratorOnly(e.target.checked)} />
            <small className="agy-muted-note">{t('orchestratorOnlyHint')}</small>
          </div>
        </div>
      </div>
    </Dialog>
  );
});

const SyncHistoryDialog = memo(function SyncHistoryDialog({
  status, busyAction, onClose, ctx,
}: { status: AntigravityBridgeStatus; busyAction: string | null; onClose: () => void; ctx: PageCtx }) {
  const { t, runAction, showNotice } = ctx;
  const isSyncBusy = busyAction === 'sync-history' || busyAction === 'merge-history';
  const { localHistory, syncConversationHistory, originalRunning, copy } = status;
  const total = localHistory.copyConversationCount;
  const mergeable = localHistory.mergeableCount;
  const mergeSummary = total === 0 ? t('mergeHistoryEmpty') : mergeable === 0 ? t('mergeHistoryAllMerged', { total }) : t('mergeHistorySummary', { total, mergeable });

  const handleToggleSync = () => {
    const nextEnabled = !syncConversationHistory;
    void runAction('sync-history', () => bridge.saveAntigravityBridgeSettings({ syncConversationHistory: nextEnabled }), (next) => {
      onClose();
      showNotice(t(next.copy.running ? 'syncHistoryRestartNotice' : nextEnabled ? 'syncHistoryEnabledNotice' : 'syncHistoryDisabledNotice'), 'success');
    });
  };

  const handleMerge = () =>
    void runAction('merge-history', async () => {
      const res = await bridge.mergeAntigravityHistoryToOriginal();
      showNotice(
        res.mergedConversations > 0
          ? t('mergeHistoryDoneNotice', { merged: res.mergedConversations, skipped: res.skippedExisting })
          : t('mergeHistoryNoneNotice', { skipped: res.skippedExisting }),
        res.mergedConversations > 0 ? 'success' : 'info',
      );
      return res.status;
    });

  return (
    <Dialog
      title={t('syncHistoryDialogTitle')} size="md" actionsClassName="agy-dialog-actions"
      onClose={() => { if (!isSyncBusy) onClose(); }}
      actions={
        <>
          <Button variant="secondary" size="sm" disabled={isSyncBusy} onClick={onClose}>{t('close')}</Button>
          <Button variant="primary" size="sm" icon={<ArrowLeftRight size={14} />} loading={busyAction === 'sync-history'} disabled={Boolean(busyAction)} onClick={handleToggleSync}>
            {t(syncConversationHistory ? 'syncHistoryDisableAction' : 'syncHistoryEnableAction')}
          </Button>
        </>
      }
    >
      <div className="agy-sync-dialog-body">
        <div className="agy-sync-section">
          <div>
            <Badge tone={syncConversationHistory ? 'success' : 'neutral'} dot>
              {t(syncConversationHistory ? 'syncHistoryStatusSynced' : 'syncHistoryStatusSeparate')}
            </Badge>
          </div>
          <p className="agy-confirm-text">{t('syncHistoryDesc')}</p>
          <p className="agy-hint-line">{t('syncHistoryBackupNote')}</p>
          {originalRunning && !syncConversationHistory ? <Notice tone="warn" live={false}>{t('syncHistoryOriginalRunningWarning')}</Notice> : null}
          {copy.running ? <Notice tone="info" live={false}>{t('syncHistoryRestartHint')}</Notice> : null}
          <Notice tone="warn" live={false}>{t('syncHistoryConcurrentWarning')}</Notice>
        </div>
        <div className="agy-sync-section agy-sync-section-divider">
          <div className="agy-sync-merge-head">
            <strong>{t('mergeHistoryTitle')}</strong>
            <Badge size="sm" tone={mergeable > 0 ? 'accent' : 'neutral'}>{mergeable} / {total}</Badge>
          </div>
          <p className="agy-confirm-text">
            {mergeSummary}{localHistory.fromBackup && total > 0 ? ` ${t('mergeHistoryFromBackupNote')}` : ''}
          </p>
          <p className="agy-hint-line">{t('mergeHistorySafetyNote')}</p>
          {(copy.running || originalRunning) && mergeable > 0 ? <Notice tone="warn" live={false}>{t('mergeHistoryCloseAppsFirst')}</Notice> : null}
          <div className="agy-sync-merge-actions">
            <Button
              variant="secondary" size="sm" icon={<Download size={14} />} loading={busyAction === 'merge-history'}
              disabled={Boolean(busyAction) || mergeable === 0 || copy.running || originalRunning} onClick={handleMerge}
            >
              {busyAction === 'merge-history' ? t('mergingHistory') : mergeable > 0 ? t('mergeHistoryAction', { count: mergeable }) : t('mergeHistoryActionEmpty')}
            </Button>
          </div>
        </div>
      </div>
    </Dialog>
  );
});

export function AntigravityManagePage() {
  const { locale } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const { notice, revision, showNotice, clearNotice } = useAppNotice();
  const t = useCallback<TFn>((key, vars) => agyManageText(key, locale, vars), [locale]);

  const [activeTab, setActiveTab] = useState<SubTab>('models');
  const [status, setStatus] = useState<AntigravityBridgeStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const busyRef = useRef<string | null>(null);

  const [addDialogOpen, setAddDialogOpen] = useState(false);
  const [editingModel, setEditingModel] = useState<PublicModelConnection | null>(null);
  const [confirmRemoveCopy, setConfirmRemoveCopy] = useState(false);
  const [syncHistoryDialogOpen, setSyncHistoryDialogOpen] = useState(false);
  const [testResults, setTestResults] = useState<Record<string, ModelTestResult>>({});
  const [testingKey, setTestingKey] = useState<string | null>(null);
  const testingRef = useRef<string | null>(null);

  const refreshStatus = useCallback(async (silent = false) => {
    if (!silent) setLoading(true);
    try { setStatus(await bridge.getAntigravityBridgeStatus()); }
    catch (error) { showNotice(errMsg(error), 'error'); }
    finally { setLoading(false); }
  }, [showNotice]);

  useEffect(() => { void refreshStatus(); }, [refreshStatus]);

  const runAction = useCallback<RunAction>(async (key, task, onSuccess) => {
    if (busyRef.current) return;
    busyRef.current = key;
    setBusyAction(key);
    try {
      const next = await task();
      setStatus(next);
      onSuccess?.(next);
    } catch (error) {
      showNotice(errMsg(error), 'error');
    } finally {
      busyRef.current = null;
      setBusyAction(null);
    }
  }, [showNotice]);

  const ctx = useMemo<PageCtx>(() => ({
    t, locale, capabilities, runAction, showNotice,
    openDir: (target) => { void bridge.openAntigravityDirectory(target).catch((e) => showNotice(errMsg(e), 'error')); },
    buildCopy: () => { void runAction('build-copy', bridge.buildAntigravityCopy, (next) => showNotice(t('copyReady', { version: next.copy.metadata?.version ?? '' }), 'success')); },
    launchCopy: () => { void runAction('launch-copy', bridge.launchAntigravityCopy); },
    browsePath: (kind) => {
      void openFileDialog({
        directory: kind === 'source', multiple: false,
        filters: kind === 'electron' ? [{ name: 'ZIP', extensions: ['zip'] }] : undefined,
      })
        .then((picked) => {
          if (!picked) return;
          void runAction(`save-${kind}`, () => bridge.saveAntigravityBridgeSettings(kind === 'source' ? { sourcePath: picked } : { electronArchivePath: picked }));
        })
        .catch((e) => showNotice(errMsg(e), 'error'));
    },
  }), [capabilities, locale, runAction, showNotice, t]);

  const dismissTestResult = useCallback((id: string) => {
    setTestResults((prev) => { if (!(id in prev)) return prev; const copy = { ...prev }; delete copy[id]; return copy; });
  }, []);

  const handleTestModel = useCallback(async (conn: PublicModelConnection, mode: ModelTestMode) => {
    if (testingRef.current) return;
    const key = `${conn.id}:${mode}`;
    testingRef.current = key;
    setTestingKey(key);
    try {
      const result = await bridge.testAntigravityModel(conn.id, mode);
      setTestResults((prev) => ({ ...prev, [conn.id]: result }));
    } catch (error) {
      setTestResults((prev) => ({
        ...prev,
        [conn.id]: { ok: false, mode, wireUsed: conn.wireMode, message: errMsg(error), latencyMs: 0 },
      }));
    } finally {
      testingRef.current = null;
      setTestingKey(null);
    }
  }, []);

  const closeAdd = useCallback(() => setAddDialogOpen(false), []);
  const closeEdit = useCallback(() => setEditingModel(null), []);
  const closeSync = useCallback(() => setSyncHistoryDialogOpen(false), []);
  const openRemove = useCallback(() => setConfirmRemoveCopy(true), []);

  const connectedCount = status?.connections.length ?? 0;
  const tabItems: TabItem<SubTab>[] = useMemo(() => TAB_DEFS.map(({ value, id, panelId, labelKey, Icon }) => ({
    value, id, panelId,
    label: (
      <span className="agy-tab-label">
        <Icon size={14} aria-hidden="true" />
        <span>{t(labelKey)}</span>
        {value === 'models' && connectedCount > 0 ? <span className="agy-tab-count">{connectedCount}</span> : null}
      </span>
    ),
  })), [connectedCount, t]);

  const anyBusy = Boolean(busyAction);
  const anyTesting = Boolean(testingKey);
  const activeTabDef = TAB_DEFS.find((d) => d.value === activeTab) ?? TAB_DEFS[0];

  return (
    <div className="agy-manage-page">
      <FloatingNotice notice={notice} revision={revision} onDismiss={clearNotice} />

      <header className="agy-header">
        <div className="agy-header-title">
          <div className="agy-title-row">
            <h1>{t('title')}</h1>
            {status ? <CopyBadge copy={status.copy} t={t} /> : null}
          </div>
          <p>{t('description')}</p>
        </div>
        <div className="agy-header-actions">
          <Button variant="secondary" size="sm" icon={<RefreshCw size={14} className={loading ? 'agy-spin' : undefined} />} disabled={loading || anyBusy} onClick={() => void refreshStatus()}>
            {t('refresh')}
          </Button>
          {capabilities.canOpenFileManager ? (
            <Button variant="secondary" size="sm" icon={<FolderOpen size={14} />} disabled={!status} onClick={() => ctx.openDir('root')}>{t('openDataDir')}</Button>
          ) : null}
          {status ? (
            <Button
              variant="secondary" size="sm" className={`agy-sync-btn${status.syncConversationHistory ? ' is-synced' : ''}`}
              icon={<ArrowLeftRight size={14} />} loading={busyAction === 'sync-history' || busyAction === 'merge-history'} disabled={anyBusy}
              onClick={() => { setSyncHistoryDialogOpen(true); void refreshStatus(true); }}
            >
              {t(status.syncConversationHistory ? 'syncHistoryActiveButton' : 'syncHistoryButton')}
            </Button>
          ) : null}
          {status?.copy.built && capabilities.canLaunchDesktopApps ? (
            <Button variant="primary" size="sm" icon={<Play size={14} />} loading={busyAction === 'launch-copy'} disabled={anyBusy} onClick={ctx.launchCopy}>{t('launchCopy')}</Button>
          ) : null}
        </div>
      </header>

      <nav className="agy-tabs-bar" aria-label={t('title')}>
        <Tabs className="agy-page-tabs secondary-page-tabs" items={tabItems} value={activeTab} onChange={setActiveTab} variant="underline" />
      </nav>

      {loading && !status ? (
        <div className="agy-loading-card surface-card">{t('loading')}</div>
      ) : status ? (
        <div id={activeTabDef.panelId} role="tabpanel" aria-labelledby={activeTabDef.id} className="agy-section-stack">
          {status.copy.archMismatch ? <Notice tone="warn" live={false}>{t('rebuildArchHint')}</Notice> : null}
          {status.runningUnderRosetta && activeTab === 'copy' ? <Notice tone="info" live={false}>{t('rosettaHint')}</Notice> : null}
          {activeTab === 'models' ? (
            <>
              {!status.copy.built && status.platformSupported ? <SetupReadinessStrip status={status} busyAction={busyAction} ctx={ctx} /> : null}
              <SectionCard
                title={
                  <div className="agy-card-head-title">
                    <h2><Sparkles size={16} aria-hidden="true" />{t('savedModelsTitle')}</h2>
                    <Badge size="sm" tone={connectedCount > 0 ? 'accent' : 'neutral'}>{connectedCount}</Badge>
                  </div>
                }
                extra={<Button variant="primary" size="sm" icon={<Plus size={14} />} disabled={anyBusy} onClick={() => setAddDialogOpen(true)}>{t('addModelsButton')}</Button>}
              >
                <p className="agy-hint-line agy-hint-with-icon"><Info size={14} aria-hidden="true" /><span>{t('savedModelsRestartHint')}</span></p>
                {connectedCount === 0 ? (
                  <EmptyState
                    variant="compact" icon={<Orbit size={26} />} title={t('noSavedModels')}
                    action={<Button variant="primary" size="sm" icon={<Plus size={14} />} onClick={() => setAddDialogOpen(true)}>{t('addModelsButton')}</Button>}
                  >
                    {t('noSavedModelsHint')}
                  </EmptyState>
                ) : (
                  <ul className="agy-model-list">
                    {status.connections.map((conn) => (
                      <ModelConnectionItem
                        key={conn.id} conn={conn} testRes={testResults[conn.id]}
                        testingMode={testingKey === `${conn.id}:chat` ? 'chat' : testingKey === `${conn.id}:tools` ? 'tools' : null}
                        anyTesting={anyTesting} anyBusy={anyBusy} isRemoving={busyAction === `remove:${conn.id}`}
                        onTest={handleTestModel} onEdit={setEditingModel} onDismissTest={dismissTestResult} ctx={ctx}
                      />
                    ))}
                  </ul>
                )}
              </SectionCard>
            </>
          ) : activeTab === 'copy' ? (
            <CopySettingsPanel status={status} busyAction={busyAction} onRequestRemove={openRemove} ctx={ctx} />
          ) : (
            <DiagnosticsPanel diagnostics={status.diagnostics} ctx={ctx} />
          )}
        </div>
      ) : null}

      <AddModelsDialog open={addDialogOpen} status={status} busyAction={busyAction} onClose={closeAdd} ctx={ctx} />
      {editingModel ? <EditModelDialog key={editingModel.id} model={editingModel} busyAction={busyAction} onClose={closeEdit} ctx={ctx} /> : null}
      {syncHistoryDialogOpen && status ? <SyncHistoryDialog status={status} busyAction={busyAction} onClose={closeSync} ctx={ctx} /> : null}
      {confirmRemoveCopy ? (
        <Dialog
          title={t('removeCopy')} tone="danger" size="sm" actionsClassName="agy-dialog-actions" onClose={() => setConfirmRemoveCopy(false)}
          actions={
            <>
              <Button variant="secondary" size="sm" onClick={() => setConfirmRemoveCopy(false)}>{t('cancel')}</Button>
              <Button variant="danger" size="sm" onClick={() => { setConfirmRemoveCopy(false); void runAction('remove-copy', bridge.removeAntigravityCopy); }}>{t('removeCopy')}</Button>
            </>
          }
        >
          <p className="agy-confirm-text">{t('confirmRemoveCopy')}</p>
        </Dialog>
      ) : null}
    </div>
  );
}
