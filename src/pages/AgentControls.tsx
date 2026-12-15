import { memo, type ReactNode } from 'react';
import { AppWindow, FolderOpen, LoaderCircle, Play, RefreshCw, Square, Terminal, Trash2 } from 'lucide-react';
import { Notice } from '../components/Notice';
import { MessageNotice } from '../appNotice';
import { AgentEnvironmentDirectory } from './AgentEnvironmentDirectory';
import { useI18n } from '../i18n';
import type { AgentClientId } from '../services/agents';
import { isTransientConnectBlockReason, type AgentConnectBlockReason } from '../services/agentConnectBlock';

type LaunchTarget = { id: 'app' | 'cli'; label: string; detail: string };
type ConnectBlockText = (key: string, vars?: Record<string, string | number>) => string;

const CONNECT_BLOCK_KEYS: Partial<Record<AgentConnectBlockReason, string>> = {
  unsupportedPlatform: 'agents.connectBlock.unsupportedPlatform',
  clientUnavailable: 'agents.executablePath.notDetected',
  configInvalid: 'agents.modify.invalid',
  noModels: 'agents.model.none',
  noModelSelected: 'agents.model.select',
  modelSelectionGone: 'agents.error.selectionGone',
  mappingIncomplete: 'agents.connectBlock.mappingIncomplete',
  claudeCodeRuntimeInvalid: 'agents.error.claudeCodeRuntimeSettingsInvalid',
  noPendingChanges: 'agents.connectBlock.noPendingChanges',
};

export const connectBlockNoticeText = (reason: AgentConnectBlockReason, t: ConnectBlockText): string =>
  CONNECT_BLOCK_KEYS[reason] ? t(CONNECT_BLOCK_KEYS[reason]!) : '';

export const AgentRunControls = memo(function AgentRunControls({
  name, dualTargets, desktop, cliService, cliServiceRestarting, targets, enabled, busyAction, harness,
  onLaunch, onRestart, onRestartCli, onStop, onRestartWeb, error, onErrorDismiss,
}: {
  name: string; dualTargets: boolean; desktop: boolean; cliService: boolean; cliServiceRestarting: boolean;
  targets: LaunchTarget[]; enabled: boolean; busyAction: string | null;
  harness: { running: boolean; pid: number | null; mode: string | null } | null;
  onLaunch: (target: LaunchTarget | null) => void; onRestart: () => void; onRestartCli: () => void;
  onStop: () => void; onRestartWeb: () => void; error: string; onErrorDismiss?: () => void;
}) {
  const { t } = useI18n();
  const busy = busyAction !== null;
  const cli = targets.find((target) => target.id === 'cli') ?? null;
  const app = targets.find((target) => target.id === 'app') ?? null;
  const launchButton = (target: LaunchTarget | null, kind?: 'cli' | 'app') => {
    const starting = busyAction === (dualTargets ? `launch-${kind}` : 'launch');
    return (
      <button type="button" className="secondary-button agent-launch-button"
        disabled={busy || !enabled || !target || (cliServiceRestarting && target.id === 'cli')}
        onClick={() => onLaunch(target)} title={target?.detail ?? t('agents.launch.unavailable')}>
        {starting ? <LoaderCircle size={16} className="spin" />
          : target?.id === 'cli' ? <Terminal size={16} />
          : target?.id === 'app' ? <AppWindow size={16} /> : <Play size={16} />}
        {starting ? t('agents.launch.starting')
          : kind ? t(kind === 'cli' ? 'agents.launch.startCli' : 'agents.launch.startApp')
          : t('agents.launch.start', { target: target?.label ?? name })}
      </button>
    );
  };
  return (
    <section className="agent-run-controls" aria-label={t('agents.run.title')}>
      <div className="agent-section-heading"><div><strong>{t('agents.run.title')}</strong></div></div>
      <div className="agent-launch-actions">
        {cliService ? (
          <button type="button" className="secondary-button agent-launch-button" onClick={onRestartCli}
            disabled={busy || cliServiceRestarting || !enabled || !cli}
            title={cliServiceRestarting ? t('agents.launch.restartingCliDetail') : cli?.detail ?? t('agents.launch.unavailable')}>
            {cliServiceRestarting ? <LoaderCircle size={16} className="spin" /> : <RefreshCw size={16} />}
            {t(cliServiceRestarting ? 'agents.launch.restartingCli' : 'agents.launch.restartCli')}
          </button>
        ) : null}
        {harness?.running ? (
          <button type="button" className="danger-button agent-launch-button" disabled={busy} onClick={onStop}
            title={t('agents.deepseekLaunch.runningDetail', { pid: harness.pid ?? '—', mode: harness.mode ?? '—' })}>
            {busyAction === 'stop-deepseek' ? <LoaderCircle size={16} className="spin" /> : <Square size={16} />}
            {t(busyAction === 'stop-deepseek' ? 'agents.deepseekLaunch.stopping' : 'agents.deepseekLaunch.stop')}
          </button>
        ) : dualTargets ? launchButton(cli, 'cli') : launchButton(targets[0] ?? null)}
        {dualTargets ? launchButton(app, 'app') : null}
        {desktop ? (
          <button type="button" className="secondary-button agent-launch-button" onClick={onRestart}
            disabled={busy || !enabled || !app} title={app?.detail ?? t('agents.launch.unavailable')}>
            {busyAction === 'restart-app' ? <LoaderCircle size={16} className="spin" /> : <RefreshCw size={16} />}
            {t(busyAction === 'restart-app' ? 'agents.launch.restartingApp' : 'agents.launch.restartApp')}
          </button>
        ) : null}
        {harness?.running && harness.mode === 'web' ? (
          <button type="button" className="secondary-button agent-launch-button" onClick={onRestartWeb} disabled={busy}>
            {busyAction === 'restart-deepseek' ? <LoaderCircle size={16} className="spin" /> : <RefreshCw size={16} />}
            {t(busyAction === 'restart-deepseek' ? 'agents.deepseekLaunch.restarting' : 'agents.deepseekLaunch.restart')}
          </button>
        ) : null}
      </div>
      {error ? <MessageNotice message={error} onDismiss={onErrorDismiss} /> : null}
    </section>
  );
});

export function AgentConfigurationFeedback({ pending, description, status = '' }: {
  pending: boolean; description: string; status?: string;
}) {
  const { t } = useI18n();
  const state = pending ? t('agents.modify.pending') : status;
  if (!state && !description) return null;
  return (
    <div className="agent-save-feedback agent-shared-feedback" aria-live="polite">
      {state ? <span className="agent-write-state">{state}</span> : null}
      {description ? <small>{description}</small> : null}
    </div>
  );
}

export const AgentConnectBlockNotice = memo(function AgentConnectBlockNotice({
  id, reason, models, onOpenManagement, onTemplate, canTemplate, onRefreshModels, onNavigateToSource,
}: {
  id?: string; reason: AgentConnectBlockReason | null; models: string[];
  onOpenManagement?: () => void; onTemplate?: () => void; canTemplate?: boolean;
  onRefreshModels?: () => void; onNavigateToSource?: (pageId: 'home' | 'oauth' | 'api') => void;
}) {
  const { t } = useI18n();
  if (!reason || isTransientConnectBlockReason(reason)) return null;
  const showModels = (reason === 'noModels' || reason === 'modelSelectionGone' || reason === 'mappingIncomplete') && models.length > 0;
  const shownModels = showModels ? models.slice(0, 5) : [];
  const extraModels = showModels ? models.length - shownModels.length : 0;
  const actionSpecs: Array<[string, boolean, string, () => void]> = [
    ['template', reason === 'configInvalid' && Boolean(canTemplate && onTemplate), 'agents.modify.default', onTemplate!],
    ['management', (reason === 'configInvalid' || reason === 'clientUnavailable') && Boolean(onOpenManagement), 'agents.executablePath.openManagement', onOpenManagement!],
    ['refresh', (reason === 'noModels' || reason === 'modelSelectionGone') && Boolean(onRefreshModels), 'agents.model.refresh', onRefreshModels!],
    ['oauth', reason === 'noModels' && Boolean(onNavigateToSource), 'ui.ux.homeQuickStartOAuth', () => onNavigateToSource!('oauth')],
    ['api', reason === 'noModels' && Boolean(onNavigateToSource), 'ui.ux.homeQuickStartApi', () => onNavigateToSource!('api')],
  ];
  const actions = actionSpecs.filter(([, visible]) => visible).map(([key, , label, onClick]) => (
    <button key={key} type="button" className="secondary-button compact-button" onClick={onClick}>{t(label)}</button>
  ));
  return (
    <Notice id={id} tone="warn" variant="box" className="agent-connect-block"
      action={actions.length ? <div className="agent-connect-block-actions">{actions}</div> : undefined}>
      <span className="agent-connect-block-message">{connectBlockNoticeText(reason, t)}</span>
      {showModels ? (
        <div className="agent-connect-block-models">
          <span className="agent-connect-block-model-count">{t('agents.model.count', { count: models.length })}</span>
          {shownModels.map((model) => (
            <code key={model} className="agent-connect-block-model-chip" title={model}>{model}</code>
          ))}
          {extraModels > 0 ? (
            <span className="agent-connect-block-model-more">{t('agents.connectBlock.moreModels', { count: extraModels })}</span>
          ) : null}
        </div>
      ) : null}
    </Notice>
  );
});

function ManagementRow({ className = '', title, description, extra, actions }: {
  className?: string; title: string; description: string; extra?: ReactNode; actions?: ReactNode;
}) {
  return (
    <section className={`agent-management-row${className ? ` ${className}` : ''}`}>
      <div><h3>{title}</h3><p>{description}</p>{extra}</div>
      {actions ? <div className="agent-management-actions">{actions}</div> : null}
    </section>
  );
}

export const AgentConfigManagementPanel = memo(function AgentConfigManagementPanel({
  codexProviderControl, codexRemoteCompactionControl, codexApprovalModelControl,
  pi, codex, busyAction, canTemplate, canUpdatePi, canUninstallPi, pluginInstalled, pluginVersion, updateLabel,
  executablePath, onChooseExecutablePath, onClearExecutablePath, onBackup, onRestore, onTemplate, onClear, onUpdatePi, onUninstallPi,
  canClearIntegration, onClearIntegration, canDisconnect, onDisconnect,
  dualTargets, desktopExecutablePath, onChooseDesktopExecutablePath, onClearDesktopExecutablePath,
  client, configDirectory, onSaveConfigDirectory, onChooseConfigDirectory,
}: {
  codexProviderControl?: ReactNode; codexRemoteCompactionControl?: ReactNode; codexApprovalModelControl?: ReactNode;
  pi: boolean; codex: boolean; busyAction: string | null; canTemplate: boolean;
  canUpdatePi: boolean; canUninstallPi: boolean; pluginInstalled: boolean; pluginVersion: string | null; updateLabel: string;
  executablePath: string; onChooseExecutablePath: () => void; onClearExecutablePath: () => void;
  dualTargets: boolean; desktopExecutablePath: string; onChooseDesktopExecutablePath: () => void; onClearDesktopExecutablePath: () => void;
  onBackup: () => void; onRestore: () => void; onTemplate: () => void; onClear: () => void;
  onUpdatePi: () => void; onUninstallPi: () => void;
  canClearIntegration: boolean; onClearIntegration: () => void;
  canDisconnect?: boolean; onDisconnect?: () => void;
  client: AgentClientId; configDirectory: string; onSaveConfigDirectory: (directory: string) => void; onChooseConfigDirectory: () => void;
}) {
  const { t } = useI18n();
  const busy = busyAction !== null;
  const pathRows = [
    { key: 'cli', title: t(dualTargets ? 'agents.executablePath.cliTitle' : 'agents.executablePath.title'), path: executablePath, onChoose: onChooseExecutablePath, onClear: onClearExecutablePath },
    ...(dualTargets ? [{ key: 'desktop', title: t('agents.executablePath.desktopTitle'), path: desktopExecutablePath, onChoose: onChooseDesktopExecutablePath, onClear: onClearDesktopExecutablePath }] : []),
  ];
  const codexControls = codex ? [codexApprovalModelControl, codexRemoteCompactionControl, codexProviderControl].filter(Boolean) : [];

  return (
    <div className="agent-management-sections">
      <AgentEnvironmentDirectory client={client} directory={configDirectory} busy={busy} onSave={onSaveConfigDirectory} onBrowse={onChooseConfigDirectory} />
      {pathRows.map((row) => (
        <ManagementRow key={row.key} title={row.title} description={t('agents.executablePath.description')}
          extra={row.path ? <small className="agent-path-value" title={row.path}>{row.path}</small> : null}
          actions={<>
            <button type="button" className="secondary-button" onClick={row.onChoose} disabled={busy}><FolderOpen size={16} />{t('agents.executablePath.choose')}</button>
            {row.path ? <button type="button" className="secondary-button ghost" onClick={row.onClear} disabled={busy}>{t('agents.executablePath.clear')}</button> : null}
          </>} />
      ))}
      {!pi ? <>
        <ManagementRow title={t('agents.management.backups')} description={t('agents.management.backupsDescription')} actions={<>
          <button type="button" className="secondary-button" onClick={onBackup} disabled={busy}>
            {busyAction === 'backup' ? <LoaderCircle size={16} className="spin" /> : null}{t('agents.backup.create')}
          </button>
          <button type="button" className="secondary-button" onClick={onRestore} disabled={busy}>{t('agents.backup.button')}</button>
        </>} />
        <ManagementRow className="agent-management-template" title={t('agents.management.template')} description={t('agents.management.templateDescription')}
          actions={<button type="button" className="secondary-button" onClick={onTemplate} disabled={busy || !canTemplate}>{t('agents.modify.default')}</button>} />
      </> : null}
      {codexControls.map((control, index) => (
        <section key={index} className="agent-management-row agent-management-provider"><div>{control}</div></section>
      ))}
      {codex && onDisconnect ? (
        <ManagementRow className="agent-management-disconnect" title={t('agents.modify.close')} description={t('agents.modify.closeHint')}
          actions={<button type="button" className="secondary-button" onClick={onDisconnect} disabled={busy || !canDisconnect}>
            {busyAction === 'close-config' ? <LoaderCircle size={16} className="spin" /> : null}{t('agents.modify.close')}
          </button>} />
      ) : null}
      {codex ? (
        <ManagementRow className="agent-management-clear-integration" title={t('agents.nativeOAuth.restoreTitle')} description={t('agents.nativeOAuth.restoreHint')}
          actions={<button type="button" id="agent-clear-integration" className="secondary-button agent-clear-integration"
            onClick={onClearIntegration} disabled={busy || !canClearIntegration}>
            {busyAction === 'native-oauth' ? <LoaderCircle size={16} className="spin" /> : null}{t('agents.nativeOAuth.restore')}
          </button>} />
      ) : null}
      {!pi ? (
        <ManagementRow title={t(codex ? 'agents.modify.clear' : 'agents.clearIntegration.button')}
          description={t(codex ? 'agents.management.clearDescription' : 'agents.clearIntegration.description')}
          actions={<button type="button" className="danger-button" onClick={onClear} disabled={busy || (!codex && !canClearIntegration)}>
            <Trash2 size={16} />{t(codex ? 'agents.modify.clear' : 'agents.clearIntegration.button')}
          </button>} />
      ) : (
        <ManagementRow title={t('agents.management.plugin')}
          description={pluginInstalled ? t('agents.management.pluginVersion', { version: pluginVersion ?? t('agents.notFetched') }) : t('agents.management.pluginMissing')}
          extra={updateLabel ? <Notice tone="info" variant="text" live={false}>{updateLabel}</Notice> : null}
          actions={pluginInstalled ? <>
            <button type="button" className="secondary-button" onClick={onUpdatePi} disabled={busy || !canUpdatePi}>
              {busyAction === 'update-pi' ? <LoaderCircle size={16} className="spin" /> : <RefreshCw size={16} />}
              {t(busyAction === 'update-pi' ? 'agents.pi.updating' : 'agents.pi.update')}
            </button>
            <button type="button" className="danger-button" onClick={onUninstallPi} disabled={busy || !canUninstallPi}>
              {busyAction === 'uninstall-pi' ? <LoaderCircle size={16} className="spin" /> : <Trash2 size={16} />}
              {t(busyAction === 'uninstall-pi' ? 'agents.pi.uninstalling' : 'agents.pi.uninstall')}
            </button>
          </> : undefined} />
      )}
    </div>
  );
});
