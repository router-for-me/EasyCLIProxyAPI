import { useCallback, useEffect, useId, useMemo, useRef, useState, type ComponentType, type ReactNode } from 'react';
import {
  AlertTriangle, BadgeCheck, Bot, Check, ChevronDown, FileText, Link2Off,
  LoaderCircle, MessageSquareText, SlidersHorizontal, Trash2, Users, X,
} from 'lucide-react';
import { AgyTerminalNote } from './AgyTerminalNote';
import { readAgentConfigDirectories, writeAgentConfigDirectories } from '../services/agentConfigDirectories';
import { hasDeepSeekArgumentConflict, parseAgentLaunchArguments } from '../services/agentLaunchArguments';
import { pollWhileActive } from '../services/windowActivity';
import { isTransientConnectBlockReason, resolveAgentConnectBlockReason } from '../services/agentConnectBlock';
import { getCoreConfigSettings, type CoreApiKey } from '../services/coreSettings';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { maskSecret } from '../services/managementApi';
import { onConfigFilesChanged } from '../services/events';
import { readJsonStorage, readStorage, writeJsonStorage, writeStorage } from '../services/storage';
import * as agentApi from '../services/agents';
import type {
  AgentClientId, AgentConfigStatus, AgentExecutablePaths, AgentLaunchTarget,
  ClaudeModelMappings, DeepSeekHarnessProcessStatus, PiProviderUpdateStatus,
} from '../services/agents';
import { checkCodexOAuthLogin } from '../services/oauth';
import { open, useRuntimeCapabilities } from '../services/platform';
import { CLAUDE_CODE_DEFAULT_MAX_CONTEXT_TOKENS, followClaudeCodeContextWindow } from '../services/claudeCodeModels';
import { filterAgentModelsByAlias, findAgentModel, resolveAgentModelForAliasMode, resolveAgentModelSelection } from '../services/agentModelPicker';
import { resolveAgentModelMappingsDraftSourceForClient, sameAgentModel, sameAgentModelMappings } from '../services/agentConfigurationDraft';
import { parseAgentLaunchDirectoryHistory, rememberAgentLaunchDirectory, type AgentLaunchDirectoryHistory } from '../services/agentLaunchDirectoryHistory';
import {
  buildDeepSeekHarnessLaunchOptions, DEFAULT_DEEPSEEK_HARNESS_LAUNCH_DRAFT,
  type DeepSeekHarnessLaunchDraft, type DeepSeekHarnessLaunchMode, type DeepSeekHarnessLaunchOptions,
} from '../services/deepSeekHarnessLaunch';
import type { ModelOption } from '../services/modelService';
import * as desktopModels from '../services/claudeDesktopModels';
import type { ClaudeDesktopModelMapping } from '../services/claudeDesktopModels';
import { getCurrentLocale, translate, useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { requestAppNavigation } from '../navigation';
import { MessageNotice } from '../appNotice';
import { Notice } from '../components/Notice';
import { Tabs } from '../components/Tabs';
import { SegmentedControl } from '../components/SegmentedControl';
import { Switch } from '../components/Switch';
import { Select } from '../components/Select';
import { Dialog } from '../components/Dialog';
import { useConfirmation } from '../components/ConfirmationDialog';
import { AgentModelPicker } from '../components/AgentModelPicker';
import { CopilotPluginStatus } from '../components/copilot/CopilotPluginStatus';
import { ClaudeCodeRoleRows } from '../components/claude-code/ClaudeCodeRoleRows';
import { ClaudeCodeModelInputs } from '../components/claude-code/ClaudeCodeModelInputs';
import { ClaudeResponseLanguage } from './ClaudeResponseLanguage';
import { CodexSessionsPanel } from './CodexSessionsPanel';
import { CodexApprovalModelControl } from './CodexApprovalModelControl';
import { CodexRemoteCompactionSwitch } from './CodexRemoteCompactionSwitch';
import { CodexProviderSwitch } from './CodexProviderSwitch';
import { CodexModelCatalogDialog } from './CodexModelCatalogDialog';
import { CodexSubagentConfigDialog } from './CodexSubagentConfigDialog';
import { ZCodeModelCatalogDialog } from './ZCodeModelCatalogDialog';
import { ZCodeSubagentConfigDialog } from './ZCodeSubagentConfigDialog';
import { DeepSeekHarnessCatalogDialog } from './DeepSeekHarnessCatalogDialog';
import { AgentSystemPromptDialog } from './AgentSystemPromptDialog';
import { AgentConfigBackupDialog } from './AgentConfigBackupDialog';
import { AgentClientList } from './AgentClientList';
import '../styles/agents-page.css';
import '../styles/responsive-agents.css';
import '../styles/agent-system-prompt.css';
import '../styles/providers-shared.css';
import {
  AgentConfigManagementPanel, AgentConfigurationFeedback, AgentConnectBlockNotice,
  AgentRunControls, connectBlockNoticeText,
} from './AgentControls';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import deepseekIcon from '../assets/icons/deepseek.svg';
import hermesIcon from '../assets/icons/hermes.png';
import grokIcon from '../assets/icons/grok.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import openclawIcon from '../assets/icons/openclaw.svg';
import opencodeIcon from '../assets/icons/opencode.svg';
import piIcon from '../assets/icons/pi-logo-on-light.svg';
import zcodeIcon from '../assets/icons/zcode.png';
import stepcodeIcon from '../assets/icons/stepcode.png';
import workbuddyIcon from '../assets/icons/workbuddy.png';
import antigravityIcon from '../assets/icons/antigravity.svg';

const COPILOT_SETUP_ERRORS: Record<string, MessageKey> = {
  COPILOT_SETUP_REQUIRED: 'agents.copilotSetup.required', COPILOT_SETUP_NOT_INSTALLED: 'agents.copilotSetup.notInstalled',
  COPILOT_SETUP_LAUNCH_FAILED: 'agents.copilotSetup.launchFailed', COPILOT_SETUP_DISABLED: 'agents.copilotSetup.disabled',
  COPILOT_SETUP_DIRTY: 'agents.copilotSetup.dirty', COPILOT_SETUP_UNSUPPORTED: 'agents.copilotSetup.unsupported',
  COPILOT_SETUP_PROFILE: 'agents.copilotSetup.profile', COPILOT_SETUP_FAILED: 'agents.copilotSetup.failed',
  COPILOT_SETUP_TIMEOUT: 'agents.copilotSetup.timeout',
};
const copilotSetupErrorKey = (error: string): MessageKey | undefined =>
  COPILOT_SETUP_ERRORS[error.match(/\bCOPILOT_SETUP_[A-Z_]+\b/)?.[0] ?? ''];

type ClaudeModelMappingClientId = 'claude-code' | 'claude-desktop';
type OAuthLoginRequiredAction = 'enable' | 'apply' | 'launch';
type AgentSubpageId = 'core' | 'management' | 'sessions';
type BusyAction =
  | 'backup' | 'apply' | 'close-config' | 'default' | 'clear' | 'install-pi' | 'update-pi' | 'repair-pi' | 'uninstall-pi'
  | 'oauth-check' | 'remote-compaction' | 'approval-model' | 'native-oauth' | 'directory'
  | 'launch' | 'launch-cli' | 'launch-app' | 'restart-app' | 'stop-deepseek' | 'restart-deepseek' | null;
type OpenDialogId =
  | 'backups' | 'default' | 'clear' | 'codex-catalog' | 'codex-subagent' | 'zcode-catalog'
  | 'zcode-subagent' | 'harness-catalog' | 'system-prompt' | 'desktop-help' | 'launch-directory' | null;
type AgentFormValues = { model: string; oauthConfiguration: boolean; mappings: ClaudeModelMappings | null; apiKey?: string | null };
type AgentViewState = { subpage: AgentSubpageId; connectionHelpOpen: boolean; configurationError: string; configurationNotice: string; clearNotice: string; launchError: string };
type AgentDefinition = {
  id: AgentClientId; name: string; icon?: string; monochromeIcon?: boolean;
  Icon?: ComponentType<{ size?: number; 'aria-hidden'?: boolean }>;
  descriptionKey: MessageKey;
};

const CODEX_OAUTH_LOGIN_REQUIRED_ERROR = 'CODEX_OAUTH_LOGIN_REQUIRED';
const DEFAULT_CLAUDE_AUTO_COMPACT_PCT = 90;
const DEFAULT_AGENT_SUBPAGE: AgentSubpageId = 'core';
const DEFAULT_AGENT_VIEW_STATE: AgentViewState = {
  subpage: DEFAULT_AGENT_SUBPAGE, connectionHelpOpen: false, configurationError: '', configurationNotice: '', clearNotice: '', launchError: '',
};
const DESKTOP_RESTART_CLIENTS = new Set<AgentClientId>(['codex', 'opencode', 'deepseek-harness', 'claude-desktop', 'zcode', 'workbuddy', 'stepcode']);
const DUAL_TARGET_CLIENTS = new Set<AgentClientId>(['codex', 'opencode', 'deepseek-harness']);
const CLIENT_MODIFY_HINT_KEYS: Partial<Record<AgentClientId, string>> = {
  'copilot-cli': 'agents.modify.copilotCliHint', 'vscode-copilot': 'agents.modify.vscodeCopilotHint',
  stepcode: 'agents.modify.stepcodeRestart',
  workbuddy: 'agents.modify.workbuddyHint', zcode: 'agents.modify.zcodeRestart',
};
const HARNESS_MODES: readonly [DeepSeekHarnessLaunchMode, string][] = [
  ['web', 'web'], ['headless', 'headless'], ['acp', 'acp'], ['sdk', 'sdk'], ['sdk-minimal', 'sdkMinimal'], ['custom', 'custom'],
];

const createClaudeModelMappings = (): ClaudeModelMappings => ({
  opus: '', sonnet: '', haiku: '', fable: '', fable1m: false, opus1m: false, sonnet1m: false, haiku1m: false,
  maxContextTokens: CLAUDE_CODE_DEFAULT_MAX_CONTEXT_TOKENS, autoCompactPct: DEFAULT_CLAUDE_AUTO_COMPACT_PCT,
  disableAutoCompact: false, manageDefaultModel: true, manageSubagentModel: false, startupModel: 'opus', subagentModel: '',
});
const createClaudeModelMappingsByClient = (): Record<ClaudeModelMappingClientId, ClaudeModelMappings> => ({
  'claude-code': createClaudeModelMappings(),
  'claude-desktop': { ...createClaudeModelMappings(), desktopModels: desktopModels.createDefaultDesktopModels() },
});
const createClaudeBooleanByClient = (): Record<ClaudeModelMappingClientId, boolean> => ({ 'claude-code': false, 'claude-desktop': false });
const claudeMappingRoles = [
  { key: 'fable', contextKey: 'fable1m' }, { key: 'opus', contextKey: 'opus1m' },
  { key: 'sonnet', contextKey: 'sonnet1m' }, { key: 'haiku', contextKey: 'haiku1m' },
] as const;

const sameAgentFormValues = (l: AgentFormValues, r: AgentFormValues) =>
  sameAgentModel(l.model, r.model) && l.oauthConfiguration === r.oauthConfiguration
  && (l.apiKey ?? '') === (r.apiKey ?? '')
  && (l.mappings && r.mappings ? sameAgentModelMappings(l.mappings, r.mappings) : l.mappings === r.mappings);

export const agentDefinitions: AgentDefinition[] = [
  { id: 'claude-code', name: 'Claude Code', icon: claudeIcon, descriptionKey: 'agents.description.claudeCode' },
  { id: 'claude-desktop', name: 'Claude Desktop', icon: claudeIcon, descriptionKey: 'agents.description.claudeDesktop' },
  { id: 'codex', name: 'Codex', icon: codexIcon, descriptionKey: 'agents.description.codex' },
  { id: 'deepseek-harness', name: 'DeepSeek Harness', icon: deepseekIcon, descriptionKey: 'agents.description.deepseekHarness' },
  { id: 'opencode', name: 'OpenCode', icon: opencodeIcon, descriptionKey: 'agents.description.opencode' },
  { id: 'omp', name: 'Oh My Pi', icon: piIcon, monochromeIcon: true, descriptionKey: 'agents.description.omp' },
  { id: 'pi', name: 'Pi', icon: piIcon, monochromeIcon: true, descriptionKey: 'agents.description.pi' },
  { id: 'grok-build', name: 'Grok Build', icon: grokIcon, monochromeIcon: true, descriptionKey: 'agents.description.grokBuild' },
  { id: 'copilot-cli', name: 'Copilot CLI', Icon: Bot, descriptionKey: 'agents.description.copilotCli' },
  { id: 'vscode-copilot', name: 'VSCode Copilot', icon: copilotIcon, monochromeIcon: true, descriptionKey: 'agents.description.vscodeCopilot' },
  { id: 'stepcode', name: 'StepCode', icon: stepcodeIcon, descriptionKey: 'agents.description.stepcode' },
  { id: 'antigravity-cli', name: 'Antigravity CLI', icon: antigravityIcon, descriptionKey: 'agents.description.antigravityCli' },
  { id: 'workbuddy', name: 'WorkBuddy', icon: workbuddyIcon, descriptionKey: 'agents.description.workbuddy' },
  { id: 'zcode', name: 'ZCode', icon: zcodeIcon, descriptionKey: 'agents.description.zcode' },
  { id: 'kimi-code', name: 'Kimi Code', icon: kimiIcon, monochromeIcon: true, descriptionKey: 'agents.description.kimiCode' },
  { id: 'openclaw', name: 'OpenClaw', icon: openclawIcon, descriptionKey: 'agents.description.openclaw' },
  { id: 'hermes', name: 'Hermes Agent', icon: hermesIcon, descriptionKey: 'agents.description.hermes' },
];
const agentIds = agentDefinitions.map((a) => a.id);
const agentSubpages: readonly { id: AgentSubpageId; labelKey: 'agents.tabs.core' | 'agents.tabs.management' | 'agents.tabs.sessions'; clients?: readonly AgentClientId[] }[] = [
  { id: 'core', labelKey: 'agents.tabs.core' },
  { id: 'management', labelKey: 'agents.tabs.management' },
  { id: 'sessions', labelKey: 'agents.tabs.sessions', clients: ['codex'] },
];

function newAgentDrafts() {
  return {
    claudeModelMappingsDraftCache: createClaudeModelMappingsByClient(),
    claudeCustomMappingCache: createClaudeBooleanByClient(),
    claudeModelMappingsDirtyCache: createClaudeBooleanByClient(),
    codexOauthConfigurationDraftCache: null as boolean | null,
    agentFormEditBaselineCache: {} as Partial<Record<AgentClientId, AgentFormValues>>,
    agentViewStateCache: { full: {}, embedded: {} } as Record<'full' | 'embedded', Partial<Record<AgentClientId, AgentViewState>>>,
  };
}
const draftsByInstance = new Map<string, ReturnType<typeof newAgentDrafts>>();
function agentDrafts(scope: string) {
  let drafts = draftsByInstance.get(scope);
  if (!drafts) { drafts = newAgentDrafts(); draftsByInstance.set(scope, drafts); }
  return drafts;
}

let codexCliServiceRestart: Promise<void> | null = null;
const KEYS = {
  models: 'cpa-gui.agent-model-selections.v1',
  apiKeys: 'agent-api-key-selections',
  selected: 'cpa-gui.agent-selected-client.v1',
  history: 'cpa-gui.agent-launch-directory-history.v1',
  execPaths: 'cpa-gui.agent-executable-paths.v1',
} as const;
const scopedKey = (key: string, scope: string) => (scope ? `${key}:${scope}` : key);

function readAgentStringMap<K extends string>(storageKey: string, allowedKeys: readonly K[]): Partial<Record<K, string>> {
  const parsed = readJsonStorage<unknown>(storageKey, null);
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
  const record = parsed as Record<string, unknown>;
  const result: Partial<Record<K, string>> = {};
  for (const key of allowedKeys) {
    const value = record[key];
    if (typeof value === 'string' && value.trim()) result[key] = value.trim();
  }
  return result;
}
const execPathKeys = agentIds.flatMap((id) => [id, `${id}:app`] as const);
const readAgentExecutablePaths = (): AgentExecutablePaths => readAgentStringMap(KEYS.execPaths, execPathKeys);
const readSelectedAgentClient = (): AgentClientId => {
  const saved = readStorage(KEYS.selected);
  return agentIds.includes(saved as AgentClientId) ? (saved as AgentClientId) : agentDefinitions[0].id;
};
const readAgentLaunchDirectoryHistory = (): AgentLaunchDirectoryHistory =>
  parseAgentLaunchDirectoryHistory(readStorage(KEYS.history), agentIds);

export function AgentMark({ definition, size = 26 }: { definition: AgentDefinition; size?: number }) {
  if (definition.icon) {
    return <img src={definition.icon} data-monochrome={definition.monochromeIcon ? 'true' : undefined} alt="" className="provider-logo" />;
  }
  const Icon = definition.Icon ?? Bot;
  return <Icon size={size} aria-hidden />;
}

const listStatusText = (status: AgentConfigStatus | undefined) => {
  const locale = getCurrentLocale();
  if (!status) return translate(locale, 'agents.list.detecting');
  if (!status.supportedPlatform) return translate(locale, 'agents.list.unsupported');
  if (!status.installed) return translate(locale, 'agents.list.notInstalled');
  if (status.id === 'pi') return translate(locale, status.pluginInstalled ? 'agents.list.piInstalled' : 'agents.list.pluginNotInstalled');
  if (status.modificationState === 'invalid') return translate(locale, 'agents.status.invalid');
  if (status.id === 'codex' && status.codexNativeOauth) return translate(locale, 'agents.nativeOAuth.status');
  if (status.connectionState === 'needs-update') return translate(locale, 'agents.connectionState.needsRepair');
  if (status.modificationState === 'applied') return translate(locale, 'agents.list.modified', { model: status.appliedModel ?? '—' });
  return status.version ? translate(locale, 'agents.list.installedVersion', { version: status.version }) : translate(locale, 'agents.list.installed');
};

function ClaudeDesktopHelpDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const titleId = useId();
  return (
    <Dialog className="config-dialog agent-desktop-help-dialog" labelledBy={titleId} onClose={onClose} dismissOnBackdrop>
      <div className="config-dialog-heading">
        <h2 id={titleId}>{t('agents.claudeDesktopMapping.help')}</h2>
        <button type="button" className="icon-button quiet" onClick={onClose} aria-label={t('common.close')}><X size={18} /></button>
      </div>
      <ol className="agent-desktop-help-list">
        <li>{t('agents.claudeDesktopMapping.description')}</li>
        <li>{t('agents.claudeDesktopMapping.collisionHint')}</li>
        <li>{t('agents.claudeDesktopMapping.idHint')}</li>
      </ol>
      <div className="agent-desktop-help-actions">
        <button type="button" className="primary-button" onClick={onClose}>{t('common.close')}</button>
      </div>
    </Dialog>
  );
}

function AgentAlertDialog({ titleId, title, onClose, closeDisabled, actionsClassName = 'two-actions', children, actions, error, onDismissError }: {
  titleId: string; title: string; onClose: () => void; closeDisabled?: boolean;
  actionsClassName?: string; children: ReactNode; actions: ReactNode; error?: string; onDismissError?: () => void;
}) {
  return (
    <Dialog alert className="config-dialog agent-restore-dialog" labelledBy={titleId} onClose={onClose} closeDisabled={closeDisabled}>
      <div className="config-dialog-heading"><div><AlertTriangle size={19} /><h2 id={titleId}>{title}</h2></div></div>
      {children}
      {error ? <MessageNotice message={error} onDismiss={onDismissError} /> : null}
      <div className={`config-dialog-actions${actionsClassName ? ` ${actionsClassName}` : ''}`}>{actions}</div>
    </Dialog>
  );
}

function StatusCell({ label, value, fallback, title, badge }: {
  label: string; value?: string | null; fallback: string; title?: string; badge?: ReactNode;
}) {
  return (
    <div>
      <span>{label}{badge}</span>
      <strong className={!value ? 'is-muted' : undefined} title={title ?? (value ?? undefined)}>{value ?? fallback}</strong>
    </div>
  );
}

export function AgentsPage({ embedded = false, onConfigurationApplied }: { embedded?: boolean; onConfigurationApplied?: () => void } = {}) {
  const { t } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const scope = selectedRemoteEndpoint() ?? '';
  const drafts = agentDrafts(scope);
  const viewMode = embedded ? 'embedded' : 'full';
  const [selected, setSelected] = useState<AgentClientId>(readSelectedAgentClient);
  const [viewStateByClient, setViewStateByClient] = useState(() => drafts.agentViewStateCache);
  const viewState = viewStateByClient[viewMode][selected] ?? DEFAULT_AGENT_VIEW_STATE;
  const activeSubpage = viewState.subpage === 'sessions' && (embedded || selected !== 'codex') ? DEFAULT_AGENT_SUBPAGE : viewState.subpage;
  const { connectionHelpOpen, configurationError, configurationNotice, clearNotice, launchError } = viewState;

  const updateViewStateForClient = useCallback((client: AgentClientId, patch: Partial<AgentViewState>) => {
    setViewStateByClient((current) => {
      const next = { ...current, [viewMode]: { ...current[viewMode], [client]: { ...(current[viewMode][client] ?? DEFAULT_AGENT_VIEW_STATE), ...patch } } };
      drafts.agentViewStateCache = next;
      return next;
    });
  }, [drafts, viewMode]);
  const updateViewState = useCallback((patch: Partial<AgentViewState>) => updateViewStateForClient(selected, patch), [selected, updateViewStateForClient]);
  const setActiveSubpage = useCallback((subpage: AgentSubpageId) => {
    if (subpage !== activeSubpage) requestAppNavigation(() => updateViewState({ subpage }));
  }, [activeSubpage, updateViewState]);
  const setConfigurationError = (configurationError: string) => updateViewState({ configurationError });
  const setConfigurationNotice = (configurationNotice: string) => updateViewState({ configurationNotice });
  const setClearNotice = (clearNotice: string) => updateViewState({ clearNotice });
  const setLaunchError = (launchError: string) => updateViewState({ launchError });

  const agentModelsCache = useRef<Partial<Record<AgentClientId, ModelOption[]>>>({}).current;
  const [statuses, setStatuses] = useState<AgentConfigStatus[]>([]);
  const [executablePaths, setExecutablePaths] = useState(readAgentExecutablePaths);
  const [configDirectories, setConfigDirectories] = useState(readAgentConfigDirectories);
  const [modelData, setModelData] = useState(() => ({ client: selected, models: agentModelsCache[selected] ?? [] }));
  const models = modelData.client === selected ? modelData.models : agentModelsCache[selected] ?? [];
  const [modelByClient, setModelByClient] = useState<Partial<Record<AgentClientId, string>>>(() => readAgentStringMap(scopedKey(KEYS.models, scope), agentIds));
  const [coreApiKeys, setCoreApiKeys] = useState<CoreApiKey[]>([]);
  const [apiKeyByClient, setApiKeyByClient] = useState<Partial<Record<AgentClientId, string>>>(() => readAgentStringMap(scopedKey(KEYS.apiKeys, scope), agentIds));
  const [formEditBaselineByClient, setFormEditBaselineByClient] = useState(() => ({ ...drafts.agentFormEditBaselineCache }));
  const [claudeModelMappingsDraftByClient, setClaudeModelMappingsDraftByClientState] = useState(() => ({
    'claude-code': { ...drafts.claudeModelMappingsDraftCache['claude-code'] },
    'claude-desktop': { ...drafts.claudeModelMappingsDraftCache['claude-desktop'] },
  }));
  const [claudeCustomMappingByClient, setClaudeCustomMappingByClientState] = useState(() => ({ ...drafts.claudeCustomMappingCache }));
  const [loading, setLoading] = useState(true);
  const [modelLoading, setModelLoading] = useState(false);
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const busy = busyAction !== null;
  const [cliServiceRestarting, setCliServiceRestarting] = useState(() => codexCliServiceRestart !== null);
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [detectionError, setDetectionError] = useState('');
  const [modelError, setModelError] = useState('');
  const [modelSelectionError, setModelSelectionError] = useState('');
  const [openDialog, setOpenDialog] = useState<OpenDialogId>(null);
  const [dialogError, setDialogError] = useState('');
  const [templatePreview, setTemplatePreview] = useState<{ revision: string; files: string[] } | null>(null);
  const [customArgumentDrafts, setCustomArgumentDrafts] = useState<Partial<Record<AgentClientId, string>>>({});
  const [launchDirectory, setLaunchDirectory] = useState('');
  const [launchDirectoryTarget, setLaunchDirectoryTarget] = useState<AgentLaunchTarget | null>(null);
  const [deepSeekHarnessLaunchDraft, setDeepSeekHarnessLaunchDraft] = useState<DeepSeekHarnessLaunchDraft>(() => ({ ...DEFAULT_DEEPSEEK_HARNESS_LAUNCH_DRAFT }));
  const [deepSeekHarnessProcessStatus, setDeepSeekHarnessProcessStatus] = useState<DeepSeekHarnessProcessStatus>({ running: false, pid: null, mode: null });
  const [launchDirectoryHistory, setLaunchDirectoryHistory] = useState(readAgentLaunchDirectoryHistory);
  const [oauthLoginRequiredAction, setOauthLoginRequiredAction] = useState<OAuthLoginRequiredAction | null>(null);
  const [oauthConfigurationDraft, setOauthConfigurationDraftState] = useState<boolean | null>(() => drafts.codexOauthConfigurationDraftCache);
  const [piProviderUpdateStatus, setPiProviderUpdateStatus] = useState<PiProviderUpdateStatus | null>(null);
  const modelRequestRef = useRef(0);
  const statusRequestRef = useRef(0);
  const piUpdateRequestRef = useRef(0);
  const claudeModelMappingsDirtyRef = useRef(drafts.claudeModelMappingsDirtyCache);
  const closeDialog = () => { setDialogError(''); setOpenDialog(null); setLaunchDirectoryTarget(null); };

  const customArguments = customArgumentDrafts[selected] ?? '';
  const parsedCustomArguments = useMemo(() => parseAgentLaunchArguments(customArguments), [customArguments]);
  const customArgumentConflict = selected === 'deepseek-harness' && parsedCustomArguments !== null && hasDeepSeekArgumentConflict(parsedCustomArguments);
  const customArgumentsInvalid = parsedCustomArguments === null || customArgumentConflict;

  const setClaudeModelMappingsDraftByClient = useCallback((update: (c: Record<ClaudeModelMappingClientId, ClaudeModelMappings>) => Record<ClaudeModelMappingClientId, ClaudeModelMappings>) => {
    setClaudeModelMappingsDraftByClientState((cur) => { const next = update(cur); drafts.claudeModelMappingsDraftCache = next; return next; });
  }, [drafts]);
  const setClaudeCustomMappingByClient = useCallback((update: (c: Record<ClaudeModelMappingClientId, boolean>) => Record<ClaudeModelMappingClientId, boolean>) => {
    setClaudeCustomMappingByClientState((cur) => { const next = update(cur); drafts.claudeCustomMappingCache = next; return next; });
  }, [drafts]);
  const setOauthConfigurationDraft = useCallback((value: boolean | null) => {
    drafts.codexOauthConfigurationDraftCache = value;
    setOauthConfigurationDraftState(value);
  }, [drafts]);

  const statusById = useMemo(() => new Map(statuses.map((s) => [s.id, s])), [statuses]);
  const activeDefinition = useMemo(() => agentDefinitions.find((a) => a.id === selected) ?? agentDefinitions[0], [selected]);
  const activeStatus = statusById.get(selected) ?? null;

  const candidateKey = activeStatus?.currentApiKey ?? null;
  const configuredApiKey = !selectedRemoteEndpoint() || coreApiKeys.some((e) => e.apiKey === candidateKey) ? candidateKey : null;
  const savedApiKey = apiKeyByClient[selected];
  const effectiveSelectedApiKey = useMemo(() => {
    if (savedApiKey !== undefined && (coreApiKeys.some((k) => k.apiKey === savedApiKey) || savedApiKey === configuredApiKey)) return savedApiKey;
    if (configuredApiKey && (coreApiKeys.some((k) => k.apiKey === configuredApiKey) || coreApiKeys.length === 0)) return configuredApiKey;
    return coreApiKeys[0]?.apiKey ?? '';
  }, [savedApiKey, configuredApiKey, coreApiKeys]);

  const antigravityKey = selected === 'antigravity-cli' ? effectiveSelectedApiKey : undefined;
  const loadStatuses = useCallback(async (forceRefresh = false) => {
    const requestId = ++statusRequestRef.current;
    const next = await (forceRefresh ? agentApi.refreshAgentConfigStatuses : agentApi.getAgentConfigStatuses)({ executableOverrides: executablePaths });
    if (requestId === statusRequestRef.current) setStatuses(next);
  }, [executablePaths]);

  const loadDeepSeekHarnessProcessStatus = useCallback(async () => {
    setDeepSeekHarnessProcessStatus(await agentApi.getDeepSeekHarnessProcessStatus());
  }, []);

  const loadModels = useCallback(async (client: AgentClientId, preferredModel = '', background = false) => {
    const requestId = ++modelRequestRef.current;
    setModelLoading(!background || agentModelsCache[client] === undefined);
    setModelError('');
    try {
      const nextModels = await agentApi.getAgentModels({ client, ...(client === 'antigravity-cli' && antigravityKey ? { apiKey: antigravityKey } : {}) });
      if (modelRequestRef.current !== requestId) return;
      agentModelsCache[client] = nextModels;
      setModelData({ client, models: nextModels });
      setModelSelectionError('');
      setModelByClient((cur) => {
        const next = { ...cur, [client]: resolveAgentModelSelection(nextModels, cur[client] || preferredModel) };
        writeJsonStorage(scopedKey(KEYS.models, scope), next);
        return next;
      });
    } catch (err) {
      if (modelRequestRef.current === requestId) setModelError(String(err));
    } finally {
      if (modelRequestRef.current === requestId) setModelLoading(false);
    }
  }, [agentModelsCache, antigravityKey, scope]);

  const refresh = useCallback(async () => {
    setLoading(true); setDetectionError('');
    try { await loadStatuses(true); }
    catch (err) { setDetectionError(String(err)); }
    finally { setLoading(false); }
  }, [loadStatuses]);

  const loadPiProviderUpdateStatus = useCallback(async () => {
    const requestId = ++piUpdateRequestRef.current;
    try {
      const next = await agentApi.checkPiProviderUpdate();
      if (piUpdateRequestRef.current === requestId) setPiProviderUpdateStatus(next);
    } catch {
      if (piUpdateRequestRef.current === requestId) setPiProviderUpdateStatus(null);
    }
  }, []);

  useEffect(() => () => { modelRequestRef.current += 1; statusRequestRef.current += 1; }, []);

  useEffect(() => {
    setLoading(true); setDetectionError('');
    void loadStatuses().catch((err) => setDetectionError(String(err))).finally(() => setLoading(false));
  }, [loadStatuses]);

  useEffect(() => {
    if (!loading) void loadModels(selected, statusById.get(selected)?.currentModel ?? '', true);
  }, [loadModels, loading, selected]);

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | null = null;
    const loadCore = () => {
      void getCoreConfigSettings().then((s) => {
        if (!disposed) setCoreApiKeys(s.apiKeys.filter((item) => item.apiKey.trim().length > 0));
      }).catch(() => undefined);
    };
    loadCore();
    void onConfigFilesChanged(() => {
      if (disposed) return;
      loadCore();
      setDetectionError('');
      void loadStatuses().catch((err) => { if (!disposed) setDetectionError(String(err)); });
      void loadModels(selected, '', true);
    }).then((unlisten) => { if (disposed) unlisten(); else stop = unlisten; });
    return () => { disposed = true; stop?.(); };
  }, [loadModels, loadStatuses, selected]);

  useEffect(() => {
    if (selected !== 'deepseek-harness') return undefined;
    let disposed = false;
    const stopPolling = pollWhileActive(() => {
      void loadDeepSeekHarnessProcessStatus().catch((err) => { if (!disposed) setLaunchError(String(err)); });
    }, 2000);
    return () => { disposed = true; stopPolling(); };
  }, [loadDeepSeekHarnessProcessStatus, selected]);

  useEffect(() => { writeStorage(KEYS.selected, selected); }, [selected]);

  useEffect(() => {
    setModelSelectionError(''); setOauthLoginRequiredAction(null); closeDialog();
  }, [selected]);

  useEffect(() => {
    const pending = codexCliServiceRestart;
    if (!pending) { setCliServiceRestarting(false); return; }
    let active = true;
    pending.then(
      () => { if (active) updateViewStateForClient('codex', { configurationNotice: t('agents.launch.cliServiceRestarted') }); },
      (err) => { if (active) updateViewStateForClient('codex', { launchError: String(err) }); },
    ).finally(() => { if (active) setCliServiceRestarting(false); });
    return () => { active = false; };
  }, []);

  const isPiClient = selected === 'pi';
  const isDeepSeekHarnessClient = selected === 'deepseek-harness';
  const useDefaultModelLabel = isDeepSeekHarnessClient || selected === 'antigravity-cli';
  const hasIndependentCliAndApp = DUAL_TARGET_CLIENTS.has(selected);
  const isClaudeModelMappingClient = selected === 'claude-code' || selected === 'claude-desktop';
  const nativeOauth = selected === 'codex' && Boolean(activeStatus?.codexNativeOauth);
  const oauthConfiguration = oauthConfigurationDraft ?? activeStatus?.oauthConfiguration ?? false;

  useEffect(() => {
    if (!isPiClient || !activeStatus?.pluginInstalled || !activeStatus.pluginVersion) {
      piUpdateRequestRef.current += 1; setPiProviderUpdateStatus(null); return;
    }
    void loadPiProviderUpdateStatus();
  }, [activeStatus?.pluginInstalled, activeStatus?.pluginVersion, isPiClient, loadPiProviderUpdateStatus]);

  const savedSelectedModel = modelByClient[selected] ?? '';
  const selectedModelOption = findAgentModel(models, savedSelectedModel);
  const selectedModel = selectedModelOption?.name ?? '';
  const missingModelHint = !modelLoading && savedSelectedModel && !selectedModelOption ? t('agents.error.selectionGone') : '';
  const claudeModelMappingsDraft = isClaudeModelMappingClient ? claudeModelMappingsDraftByClient[selected] : createClaudeModelMappings();
  const claudeCustomMapping = isClaudeModelMappingClient ? claudeCustomMappingByClient[selected] : false;
  const claudeMappingModels = useMemo(() => filterAgentModelsByAlias(models, claudeCustomMapping), [claudeCustomMapping, models]);
  const fallbackApplied = useMemo(() => models.filter((m) => m.isAlias && m.alias).map((m) => ({ model: m.alias!, alias: m.name, context1m: false })), [models]);
  const desktopEntries = claudeModelMappingsDraft.desktopModels ?? desktopModels.desktopModelEntries(claudeModelMappingsDraft);
  const appliedDesktopEntries = useMemo(
    () => (activeStatus?.claudeDesktopModelMappings ? desktopModels.desktopModelEntries(activeStatus.claudeDesktopModelMappings) : fallbackApplied),
    [activeStatus?.claudeDesktopModelMappings, fallbackApplied],
  );
  const resolvedDesktopEntries = useMemo(() => desktopModels.suffixCollidingDesktopAliases(desktopEntries, models, appliedDesktopEntries), [desktopEntries, models, appliedDesktopEntries]);
  const desktopValidation = useMemo(() => desktopModels.desktopModelValidation(resolvedDesktopEntries, models, appliedDesktopEntries), [resolvedDesktopEntries, models, appliedDesktopEntries]);

  const piPluginUpdateAvailable = Boolean(
    piProviderUpdateStatus?.updateAvailable && piProviderUpdateStatus.installedVersion === activeStatus?.pluginVersion && piProviderUpdateStatus.latestVersion,
  );
  const piPluginUpdateTitle = piPluginUpdateAvailable
    ? t('agents.pi.updateAvailable', { version: piProviderUpdateStatus?.latestVersion ?? '' })
    : activeStatus?.pluginVersion ?? undefined;

  useEffect(() => {
    if (!isClaudeModelMappingClient) return;
    const appliedMappings = selected === 'claude-code' ? activeStatus?.claudeCodeModelMappings : activeStatus?.claudeDesktopModelMappings;
    const dirty = claudeModelMappingsDirtyRef.current[selected];
    if (!dirty && models.length > 0) {
      if (selected === 'claude-code') {
        const appliedModels = appliedMappings
          ? claudeMappingRoles.map((r) => findAgentModel(models, appliedMappings[r.key])).filter((m): m is ModelOption => m !== null)
          : [];
        setClaudeCustomMappingByClient((cur) => ({ ...cur, [selected]: appliedModels.length === claudeMappingRoles.length && appliedModels.every((m) => Boolean(m.isAlias)) }));
      } else if (appliedMappings) {
        const entries = desktopModels.desktopModelEntries(appliedMappings).filter((e) => e.model.trim());
        const appliedModels = entries.map((e) => findAgentModel(models, e.model)).filter((m): m is ModelOption => m !== null);
        if (appliedModels.length > 0 && appliedModels.length === entries.length) {
          setClaudeCustomMappingByClient((cur) => ({ ...cur, [selected]: appliedModels.every((m) => Boolean(m.isAlias)) }));
        }
      }
    }
    setClaudeModelMappingsDraftByClient((current) => {
      const source = resolveAgentModelMappingsDraftSourceForClient(current, selected, appliedMappings, createClaudeModelMappings(), dirty);
      const next: ClaudeModelMappings = {
        ...(selected === 'claude-desktop' ? { desktopModels: dirty && source.desktopModels ? source.desktopModels : appliedMappings ? desktopModels.desktopModelEntries(source) : desktopModels.createDefaultDesktopModels() } : {}),
        opus: findAgentModel(models, source.opus)?.name ?? '',
        sonnet: findAgentModel(models, source.sonnet)?.name ?? '',
        haiku: findAgentModel(models, source.haiku)?.name ?? '',
        fable: findAgentModel(models, source.fable)?.name ?? '',
        opus1m: Boolean(source.opus1m), sonnet1m: Boolean(source.sonnet1m), haiku1m: Boolean(source.haiku1m), fable1m: Boolean(source.fable1m),
        maxContextTokens: source.maxContextTokens ?? CLAUDE_CODE_DEFAULT_MAX_CONTEXT_TOKENS,
        autoCompactPct: source.autoCompactPct ?? DEFAULT_CLAUDE_AUTO_COMPACT_PCT,
        disableAutoCompact: Boolean(source.disableAutoCompact),
        manageDefaultModel: source.manageDefaultModel !== false,
        manageSubagentModel: source.manageSubagentModel !== false,
        startupModel: source.startupModel?.trim() || 'opus',
        subagentModel: source.subagentModel ?? '',
        responseLanguage: source.responseLanguage ?? null,
      };
      return sameAgentModelMappings(current[selected], next) ? current : { ...current, [selected]: next };
    });
  }, [activeStatus?.claudeCodeModelMappings, activeStatus?.claudeDesktopModelMappings, isClaudeModelMappingClient, models, selected, setClaudeCustomMappingByClient, setClaudeModelMappingsDraftByClient]);

  const connectionState = activeStatus?.connectionState ?? 'invalid';
  const appliedModel = activeStatus?.currentModel ?? activeStatus?.appliedModel ?? '';
  const configurationActionLabel = t(nativeOauth ? 'agents.modify.update'
    : connectionState === 'not-configured' ? (selected === 'codex' ? 'agents.modify.apply' : 'agents.modify.connect')
    : connectionState === 'needs-update' ? 'agents.modify.repair' : 'agents.modify.update');
  const configurationWriteBlocked = loading || !activeStatus || connectionState === 'invalid';
  const closeConfigurationDisabled = busy || configurationWriteBlocked || !activeStatus?.supportedPlatform;
  const formValues: AgentFormValues = {
    model: isClaudeModelMappingClient ? '' : selectedModel,
    oauthConfiguration: selected === 'codex' && oauthConfiguration,
    mappings: isClaudeModelMappingClient ? claudeModelMappingsDraft : null,
    apiKey: effectiveSelectedApiKey,
  };
  const hasPendingChanges = Boolean(formEditBaselineByClient[selected]);

  const trackFormEdit = (nextValues: AgentFormValues) => {
    setConfigurationNotice(''); setClearNotice('');
    setFormEditBaselineByClient((cur) => {
      const baseline = cur[selected] ?? formValues;
      const next = { ...cur };
      if (sameAgentFormValues(baseline, nextValues)) delete next[selected];
      else next[selected] = baseline;
      drafts.agentFormEditBaselineCache = next;
      return next;
    });
  };
  const clearPendingChanges = () => {
    setFormEditBaselineByClient((cur) => {
      const next = { ...cur }; delete next[selected]; drafts.agentFormEditBaselineCache = next; return next;
    });
  };

  const claudeMappingsReady = !isClaudeModelMappingClient || (selected === 'claude-desktop'
    ? !desktopValidation
    : claudeMappingRoles.every((r) => Boolean(findAgentModel(models, claudeModelMappingsDraft[r.key]))));
  const claudeCodeRuntimeSettingsReady = selected !== 'claude-code' || (
    claudeModelMappingsDraft.maxContextTokens >= 100_000 && claudeModelMappingsDraft.maxContextTokens <= 1_000_000
    && claudeModelMappingsDraft.autoCompactPct >= 1 && claudeModelMappingsDraft.autoCompactPct <= 100
  );
  const canConfigureActiveClient = Boolean(activeStatus?.supportedPlatform && (activeStatus.installed || activeStatus.configExists));
  const canEnable = Boolean(canConfigureActiveClient && !modelLoading && (isClaudeModelMappingClient ? claudeMappingsReady && claudeCodeRuntimeSettingsReady : selectedModelOption));
  const connectBlockInput = {
    busy, loading, hasStatus: Boolean(activeStatus), supportedPlatform: Boolean(activeStatus?.supportedPlatform),
    installed: Boolean(activeStatus?.installed), configExists: Boolean(activeStatus?.configExists),
    connectionInvalid: connectionState === 'invalid', modelLoading, modelCount: models.length,
    hasSavedModelSelection: Boolean(savedSelectedModel),
    hasSelectedModel: Boolean(savedSelectedModel && (selectedModelOption || isClaudeModelMappingClient)),
    claudeMappingClient: isClaudeModelMappingClient, claudeMappingsReady, claudeRuntimeSettingsReady: claudeCodeRuntimeSettingsReady,
  };
  const connectBlockReason = resolveAgentConnectBlockReason(connectBlockInput);
  const connectDisabled = connectBlockReason !== null;
  const connectApplyBlockReason = resolveAgentConnectBlockReason({ ...connectBlockInput, requirePendingChanges: true, hasPendingChanges });
  const connectApplyDisabled = connectApplyBlockReason !== null;
  const activeLaunchTargets = activeStatus?.launchTargets ?? [];
  const launchEnabled = Boolean(activeStatus?.supportedPlatform && activeStatus.installed);
  const activeLaunchDirectoryHistory = launchDirectoryHistory[selected] ?? [];
  const activeHarnessModeKey = HARNESS_MODES.find(([v]) => v === deepSeekHarnessLaunchDraft.mode)?.[1] ?? 'web';

  const modelHint = modelLoading ? t('agents.model.readingAvailable')
    : models.length === 0 ? ''
    : activeStatus?.modificationState === 'applied' ? t('agents.model.current', { model: appliedModel || '—' })
    : t('agents.model.firstSelection', { count: models.length });
  const modificationDescription = activeStatus?.modificationState === 'invalid' ? t('agents.modify.invalid')
    : nativeOauth ? t('agents.nativeOAuth.activeHint')
    : CLIENT_MODIFY_HINT_KEYS[selected] ? t(CLIENT_MODIFY_HINT_KEYS[selected]!) : '';

  const refreshModels = useCallback(() => { void loadModels(selected); }, [loadModels, selected]);
  const reloadStatusesAfterAction = async () => {
    setDetectionError('');
    try { await loadStatuses(true); } catch (err) { setDetectionError(String(err)); }
  };
  const handleOAuthLoginError = (err: unknown, action: OAuthLoginRequiredAction) => {
    if (String(err).includes(CODEX_OAUTH_LOGIN_REQUIRED_ERROR)) { setOauthLoginRequiredAction(action); return true; }
    return false;
  };
  const runBusy = async (
    action: Exclude<BusyAction, null>,
    task: () => Promise<void>,
    opts?: { onError?: (err: unknown) => void; clearFeedback?: boolean; clearError?: 'config' | 'launch' },
  ) => {
    setBusyAction(action);
    if (opts?.clearError === 'launch') setLaunchError('');
    else if (opts?.clearError !== undefined || opts?.clearFeedback !== false) setConfigurationError('');
    if (opts?.clearFeedback) { setConfigurationNotice(''); setClearNotice(''); }
    try { await task(); }
    catch (err) {
      if (opts?.onError) opts.onError(err);
      else if (opts?.clearError === 'launch') setLaunchError(String(err));
      else setConfigurationError(String(err));
    } finally { setBusyAction(null); }
  };

  const selectApiKey = (value: string) => {
    trackFormEdit({ ...formValues, apiKey: value });
    setApiKeyByClient((cur) => { const next = { ...cur, [selected]: value }; writeJsonStorage(scopedKey(KEYS.apiKeys, scope), next); return next; });
  };
  const selectModel = (value: string) => {
    setConfigurationNotice(''); setClearNotice('');
    const model = findAgentModel(models, value);
    if (!model) return;
    if (!isClaudeModelMappingClient) trackFormEdit({ ...formValues, model: model.name });
    setModelSelectionError('');
    setModelByClient((cur) => { const next = { ...cur, [selected]: model.name }; writeJsonStorage(scopedKey(KEYS.models, scope), next); return next; });
  };
  const editClaudeModelMappings = (update: (current: ClaudeModelMappings) => ClaudeModelMappings) => {
    if (!isClaudeModelMappingClient) return;
    const next = update(claudeModelMappingsDraft);
    trackFormEdit({ ...formValues, mappings: next });
    if (!sameAgentModelMappings(claudeModelMappingsDraft, next)) claudeModelMappingsDirtyRef.current[selected] = true;
    setClaudeModelMappingsDraftByClient((cur) => ({ ...cur, [selected]: next }));
  };
  const selectEmbeddedModel = (value: string) => {
    const model = findAgentModel(models, value);
    if (!model) return;
    if (isClaudeModelMappingClient) editClaudeModelMappings((cur) => ({ ...cur, sonnet: model.name }));
    selectModel(model.name);
  };
  const selectClaudeModelMapping = (role: 'opus' | 'sonnet' | 'haiku' | 'fable', value: string) => {
    const model = findAgentModel(models, value);
    if (!model || !isClaudeModelMappingClient) return;
    setModelSelectionError('');
    editClaudeModelMappings((cur) => followClaudeCodeContextWindow({ ...cur, [role]: model.name }, cur.maxContextTokens, selected === 'claude-code'));
  };
  const changeClaude1mPreference = (pref: 'opus1m' | 'sonnet1m' | 'haiku1m' | 'fable1m', enabled: boolean) => {
    if (isClaudeModelMappingClient) editClaudeModelMappings((cur) => followClaudeCodeContextWindow({ ...cur, [pref]: enabled }, cur.maxContextTokens, selected === 'claude-code'));
  };
  const changeClaudeCustomMapping = (enabled: boolean) => {
    if (!isClaudeModelMappingClient) return;
    setClaudeCustomMappingByClient((cur) => ({ ...cur, [selected]: enabled }));
    setModelSelectionError('');
    if (selected === 'claude-code') {
      editClaudeModelMappings((cur) => ({
        ...cur,
        fable: resolveAgentModelForAliasMode(models, cur.fable, enabled),
        opus: resolveAgentModelForAliasMode(models, cur.opus, enabled),
        sonnet: resolveAgentModelForAliasMode(models, cur.sonnet, enabled),
        haiku: resolveAgentModelForAliasMode(models, cur.haiku, enabled),
      }));
    }
  };

  const requireSelectedModel = () => {
    if (modelLoading) { setModelSelectionError(t('agents.error.modelsLoading')); return null; }
    if (!models.length) { setModelSelectionError(modelError || t('agents.error.noModels')); return null; }
    const model = findAgentModel(models, selectedModel);
    if (!model) { setModelSelectionError(t('agents.error.selectionGone')); return null; }
    setModelSelectionError('');
    return model.name;
  };
  const requireClaudeModelMappings = (): ClaudeModelMappings | null => {
    if (!isClaudeModelMappingClient) return null;
    if (selected === 'claude-desktop') {
      if (desktopValidation) { setModelSelectionError(t(`agents.claudeDesktopMapping.error.${desktopValidation}`)); return null; }
      const entries = desktopModels.selectedDesktopModelEntries(resolvedDesktopEntries);
      return { ...createClaudeModelMappings(), sonnet: entries[0].model.trim(), desktopModels: entries.map((e) => ({ ...e, model: e.model.trim(), alias: e.alias.trim() })) };
    }
    const resolved = {} as ClaudeModelMappings;
    for (const role of claudeMappingRoles) {
      const model = findAgentModel(models, claudeModelMappingsDraft[role.key]);
      if (!model) { setModelSelectionError(t('agents.error.mappingSelectionGone')); return null; }
      resolved[role.key] = model.name;
      resolved[role.contextKey] = claudeModelMappingsDraft[role.contextKey];
    }
    if (selected === 'claude-code' && !claudeCodeRuntimeSettingsReady) {
      setModelSelectionError(t('agents.error.claudeCodeRuntimeSettingsInvalid')); return null;
    }
    const d = claudeModelMappingsDraft;
    const startupModel = d.startupModel.trim() || 'opus';
    const subagentModel = d.subagentModel.trim();
    return Object.assign(resolved, {
      maxContextTokens: d.maxContextTokens, autoCompactPct: d.autoCompactPct, disableAutoCompact: d.disableAutoCompact,
      startupModel, subagentModel, responseLanguage: d.responseLanguage ?? null,
      manageDefaultModel: startupModel.length > 0, manageSubagentModel: subagentModel.length > 0,
    });
  };
  const resolveWriteArgs = () => {
    const mappings = requireClaudeModelMappings();
    if (isClaudeModelMappingClient && !mappings) return null;
    const model = isClaudeModelMappingClient ? mappings?.sonnet ?? null : requireSelectedModel();
    if (!model) return null;
    return {
      client: selected, model, oauthConfiguration, apiKey: effectiveSelectedApiKey,
      claudeCodeModelMappings: selected === 'claude-code' ? mappings : null,
      claudeDesktopModelMappings: selected === 'claude-desktop' ? mappings : null,
    };
  };

  const clearDraftDirty = () => {
    clearPendingChanges();
    if (isClaudeModelMappingClient) claudeModelMappingsDirtyRef.current[selected] = false;
  };
  const removeSelectedConfiguration = () => selected === 'codex'
    ? agentApi.closeCodexConfigModification()
    : agentApi.setAgentConfigEnabled({
      client: selected, model: '', enabled: false, forceRestore: false,
      claudeCodeModelMappings: null, claudeDesktopModelMappings: null, executableOverrides: executablePaths,
    });

  const syncRefreshedStatusesAndModel = async () => {
    const refreshed = await agentApi.refreshAgentConfigStatuses({ executableOverrides: executablePaths });
    setStatuses(refreshed);
    const current = refreshed.find((s) => s.id === selected)?.currentModel;
    setModelByClient((vals) => { const next = { ...vals, [selected]: current ?? '' }; writeJsonStorage(scopedKey(KEYS.models, scope), next); return next; });
  };

  const clearCodexIntegration = () => runBusy('native-oauth', async () => {
    await agentApi.restoreCodexOfficialConfig();
    setModelError(''); setModelSelectionError('');
    setStatuses((cur) => cur.map((s) => (s.id === 'codex' ? { ...s, codexNativeOauth: true } : s)));
    await reloadStatusesAfterAction();
    setConfigurationNotice(t('agents.nativeOAuth.restored'));
  }, { clearFeedback: true });

  const closeConfigurationChanges = () => runBusy('close-config', async () => {
    const result = await removeSelectedConfiguration();
    clearDraftDirty();
    await reloadStatusesAfterAction();
    setModelSelectionError(''); setModelError('');
    setConfigurationNotice(result.outcome === 'unchanged' ? t('agents.modify.alreadyDisconnected')
      : selected === 'codex' ? t('agents.modify.closed') : t('agents.clearIntegration.success', { name: activeDefinition.name }));
  }, { clearFeedback: true });

  const changeOauthConfiguration = async (enabled: boolean) => {
    setConfigurationNotice(''); setClearNotice('');
    if (!enabled) { trackFormEdit({ ...formValues, oauthConfiguration: false }); setOauthConfigurationDraft(false); return; }
    await runBusy('oauth-check', async () => {
      await checkCodexOAuthLogin();
      trackFormEdit({ ...formValues, oauthConfiguration: true });
      setOauthConfigurationDraft(true);
    }, { clearFeedback: false, onError: (err) => { if (!handleOAuthLoginError(err, 'enable')) setConfigurationError(String(err)); } });
  };

  const applyConfigurationChanges = async () => {
    setConfigurationError('');
    const args = resolveWriteArgs();
    if (!args) return;
    setConfigurationNotice('');
    await runBusy('apply', async () => {
      const result = await agentApi.updateAgentConfig({ ...args, executableOverrides: executablePaths });
      clearDraftDirty();
      try { setDetectionError(''); await loadStatuses(true); }
      catch (refreshError) {
        setOauthConfigurationDraft(null); onConfigurationApplied?.();
        setConfigurationError(t('agents.backup.refreshFailed', { error: String(refreshError) }));
        return;
      }
      if (isDeepSeekHarnessClient) await loadModels('deepseek-harness');
      setOauthConfigurationDraft(null);
      setConfigurationNotice(t(result.outcome === 'unchanged' ? 'agents.backup.unchanged' : 'agents.backup.updated'));
      onConfigurationApplied?.();
    }, { clearFeedback: false, onError: (err) => { if (!handleOAuthLoginError(err, 'apply')) setConfigurationError(String(err)); } });
  };

  const runPiAction = async (mode: 'install' | 'update' | 'repair' | 'uninstall') => {
    const model = mode === 'uninstall' ? '' : requireSelectedModel();
    if (mode !== 'uninstall' && !model) return;
    if (mode === 'update' || mode === 'uninstall') setPiProviderUpdateStatus(null);
    await runBusy(`${mode}-pi` as Exclude<BusyAction, null>, async () => {
      const result = mode === 'install' ? await agentApi.installPiProvider({ model: model!, executableOverrides: executablePaths, apiKey: effectiveSelectedApiKey })
        : mode === 'update' ? await agentApi.updatePiProvider({ model: model!, executableOverrides: executablePaths, apiKey: effectiveSelectedApiKey })
        : mode === 'repair' ? await agentApi.repairPiProvider({ model: model!, apiKey: effectiveSelectedApiKey })
        : await agentApi.uninstallPiProvider({ executableOverrides: executablePaths });
      clearPendingChanges();
      await reloadStatusesAfterAction();
      setConfigurationNotice(t(
        mode === 'install' ? 'agents.management.pluginInstalled'
        : mode === 'update' ? 'agents.management.pluginUpdated'
        : mode === 'uninstall' ? 'agents.management.pluginUninstalled'
        : result.outcome === 'unchanged' ? 'agents.backup.unchanged' : 'agents.backup.updated',
      ));
      if (mode === 'install' || mode === 'repair') onConfigurationApplied?.();
      if (mode === 'update') await loadPiProviderUpdateStatus();
    }, { clearFeedback: mode !== 'repair' });
  };

  const applySelectedConfiguration = () => {
    void (isPiClient ? runPiAction(activeStatus?.pluginInstalled ? 'repair' : 'install') : applyConfigurationChanges());
  };

  const resetConfigurationToDefault = async () => {
    if (!templatePreview) return;
    const args = resolveWriteArgs();
    if (!args) return;
    setDialogError('');
    await runBusy('default', async () => {
      await agentApi.applyAgentConfigTemplate({ ...args, revision: templatePreview.revision });
      clearDraftDirty();
      setOpenDialog(null);
      await syncRefreshedStatusesAndModel();
      setConfigurationNotice(t('agents.backup.updated'));
      onConfigurationApplied?.();
      setOauthConfigurationDraft(null);
    }, {
      clearFeedback: false,
      onError: (err) => {
        if (!handleOAuthLoginError(err, 'apply')) {
          const text = String(err);
          const setupKey = selected === 'vscode-copilot' ? copilotSetupErrorKey(text) : undefined;
          setDialogError(setupKey ? t(setupKey) : text);
          setTemplatePreview(null);
        }
      },
    });
  };

  const clearConfiguration = () => {
    setDialogError('');
    return runBusy('clear', async () => {
      if (selected === 'codex') await agentApi.clearCodexConfig(); else await removeSelectedConfiguration();
      clearDraftDirty();
      setOpenDialog(null);
      setModelSelectionError(''); setModelError('');
      setClearNotice(selected === 'codex' ? t('agents.clear.success') : t('agents.clearIntegration.success', { name: activeDefinition.name }));
      await reloadStatusesAfterAction();
      setOauthConfigurationDraft(null);
    }, { clearFeedback: true, onError: (err) => setDialogError(String(err)) });
  };

  const saveConfigDirectory = async (directory: string) => {
    const previous = configDirectories;
    const next = { ...previous };
    if (directory.trim()) next[selected] = directory.trim(); else delete next[selected];
    await runBusy('directory', async () => {
      writeAgentConfigDirectories(next);
      ++statusRequestRef.current;
      setStatuses(await agentApi.refreshAgentConfigStatuses({ executableOverrides: executablePaths }));
      setConfigDirectories(next);
      setConfigurationNotice(t('agents.configDirectory.saved'));
    }, {
      clearFeedback: false,
      onError: (err) => { try { writeAgentConfigDirectories(previous); } catch { /* ignore */ } setConfigurationError(String(err)); },
    });
  };

  const chooseConfigDirectory = async () => {
    try {
      const dir = await open({ directory: true, multiple: false, title: t('agents.configDirectory.title') });
      if (typeof dir === 'string') await saveConfigDirectory(dir);
    } catch (err) { setConfigurationError(String(err)); }
  };

  const chooseExecutablePath = async (desktop = false) => {
    try {
      const picked = await open({ directory: false, multiple: false, title: t('agents.executablePath.dialogTitle') });
      if (typeof picked !== 'string' || !picked.trim()) return;
      const next = { ...executablePaths, [desktop ? `${selected}:app` : selected]: picked.trim() };
      const reqId = ++statusRequestRef.current;
      setExecutablePaths(next);
      writeJsonStorage(KEYS.execPaths, next);
      const nextStatuses = await agentApi.refreshAgentConfigStatuses({ executableOverrides: next });
      if (reqId === statusRequestRef.current) setStatuses(nextStatuses);
      setConfigurationNotice(t('agents.executablePath.saved'));
    } catch (err) { setConfigurationError(String(err)); }
  };
  const clearExecutablePath = (desktop = false) => {
    const next = { ...executablePaths };
    delete next[desktop ? `${selected}:app` as const : selected];
    const reqId = ++statusRequestRef.current;
    setExecutablePaths(next);
    writeJsonStorage(KEYS.execPaths, next);
    void agentApi.refreshAgentConfigStatuses({ executableOverrides: next })
      .then((nextStatuses) => { if (reqId === statusRequestRef.current) setStatuses(nextStatuses); })
      .catch((err) => setConfigurationError(String(err)));
  };

  const chooseLaunchDirectory = () => {
    setDialogError('');
    return runBusy('directory', async () => {
      const dir = await open({ directory: true, multiple: false, defaultPath: launchDirectory || undefined, title: t('agents.launchDirectory.dialogTitle', { client: activeDefinition.name }) });
      if (typeof dir === 'string') setLaunchDirectory(dir);
    }, { clearFeedback: false, onError: (err) => setDialogError(String(err)) });
  };

  const invokeAgentLaunch = (target: AgentLaunchTarget, workingDirectory: string | null = null, deepSeekHarnessOptions: DeepSeekHarnessLaunchOptions | null = null) =>
    runBusy(hasIndependentCliAndApp ? (target.id === 'cli' ? 'launch-cli' : 'launch-app') : 'launch', async () => {
      await agentApi.launchAgent({
        apiKey: effectiveSelectedApiKey, client: selected, target: target.id,
        executablePath: executablePaths[selected] ?? null, desktopExecutablePath: executablePaths[`${selected}:app`] ?? null,
        workingDirectory, deepseekHarnessOptions: deepSeekHarnessOptions,
        ...(target.id === 'cli' && customArguments ? { customArguments } : {}),
      });
      if (isDeepSeekHarnessClient) await loadDeepSeekHarnessProcessStatus();
      if (workingDirectory) {
        setLaunchDirectoryHistory((cur) => { const next = rememberAgentLaunchDirectory(cur, selected, workingDirectory); writeJsonStorage(KEYS.history, next); return next; });
        closeDialog();
      }
    }, {
      clearError: 'launch',
      onError: (err) => {
        if (workingDirectory) setDialogError(String(err));
        else if (!handleOAuthLoginError(err, 'launch')) setLaunchError(String(err));
      },
    });

  const launchAgent = async (target: AgentLaunchTarget | null) => {
    if (!target) return;
    if (hasPendingChanges && !embedded) {
      const proceed = await askConfirmation({
        title: t('ui.ux.agentLaunchStaleTitle'), message: t('ui.ux.agentLaunchStaleDesc'),
        confirmText: t('ui.ux.agentLaunchAnyway'), cancelText: t('common.cancel'),
      });
      if (!proceed) return;
    }
    if (target.id === 'cli' || selected === 'vscode-copilot') {
      setLaunchDirectory(activeLaunchDirectoryHistory[0] ?? '');
      setLaunchDirectoryTarget(target);
      setDialogError('');
      setOpenDialog('launch-directory');
      return;
    }
    await invokeAgentLaunch(target);
  };

  const stopDeepSeekHarness = () => runBusy('stop-deepseek', async () => {
    setDeepSeekHarnessProcessStatus(await agentApi.stopDeepSeekHarnessProcess());
  }, { clearError: 'launch' });

  const restartDesktopApp = () => {
    if (!DESKTOP_RESTART_CLIENTS.has(selected)) return;
    return runBusy('restart-app', () => agentApi.restartAgentApp({
      client: selected, executablePath: executablePaths[hasIndependentCliAndApp ? `${selected}:app` as const : selected] ?? null,
    }), { clearError: 'launch', onError: (err) => { if (!handleOAuthLoginError(err, 'launch')) setLaunchError(String(err)); } });
  };

  const restartCodexCliService = async () => {
    if (selected !== 'codex' || cliServiceRestarting || codexCliServiceRestart) return;
    const executablePath = executablePaths[selected] ?? null;
    setCliServiceRestarting(true); setLaunchError(''); setConfigurationNotice('');
    try {
      if (!await agentApi.getCodexCliDaemonRunning({ executablePath })) { setConfigurationNotice(t('agents.launch.cliServiceNotRunning')); return; }
      const confirmed = await askConfirmation({
        title: t('agents.launch.restartCliTitle'),
        message: `${t('agents.launch.restartCliMessage')} ${t('agents.launch.restartCliWarning')}`,
        confirmText: t('agents.launch.restartCliConfirm'),
        variant: 'danger',
      });
      if (!confirmed) return;
      const restart = agentApi.restartCodexCliDaemon({ executablePath }).finally(() => { codexCliServiceRestart = null; });
      codexCliServiceRestart = restart;
      await restart;
      setConfigurationNotice(t('agents.launch.cliServiceRestarted'));
    } catch (err) { setLaunchError(String(err)); }
    finally { setCliServiceRestarting(false); }
  };

  const restartDeepSeekHarness = () => runBusy('restart-deepseek', async () => {
    setDeepSeekHarnessProcessStatus(await agentApi.restartDeepSeekHarnessProcess());
  }, { clearError: 'launch', onError: (err) => { setLaunchError(String(err)); void loadDeepSeekHarnessProcessStatus().catch(() => undefined); } });

  const launchFromDirectoryDialog = async () => {
    if (!launchDirectoryTarget || (launchDirectoryTarget.id === 'cli' && customArgumentsInvalid)) return;
    const workingDirectory = launchDirectory.trim();
    if (!workingDirectory) { setDialogError(t('agents.launchDirectory.directoryRequired')); return; }
    let deepSeekHarnessOptions: DeepSeekHarnessLaunchOptions | null = null;
    if (isDeepSeekHarnessClient) {
      const result = buildDeepSeekHarnessLaunchOptions(deepSeekHarnessLaunchDraft);
      if (result.error) { setDialogError(t(`agents.deepseekLaunch.error.${result.error}`)); return; }
      deepSeekHarnessOptions = result.options;
    }
    setDialogError('');
    await invokeAgentLaunch(launchDirectoryTarget, workingDirectory, deepSeekHarnessOptions);
  };

  const createManualBackup = () => runBusy('backup', async () => {
    await agentApi.createAgentConfigBackup({ client: selected });
    setConfigurationNotice(t('agents.backup.created'));
  }, { clearFeedback: true });

  const openDefaultConfirmation = async () => {
    const args = resolveWriteArgs();
    if (!args) return;
    setDialogError(''); setTemplatePreview(null);
    await runBusy('default', async () => {
      setTemplatePreview(await agentApi.previewAgentConfigTemplate(args));
      setOpenDialog('default');
    }, { clearFeedback: false });
  };

  const updateDeepSeekHarnessLaunchDraft = (update: Partial<DeepSeekHarnessLaunchDraft>) => {
    setDeepSeekHarnessLaunchDraft((cur) => ({ ...cur, ...update }));
    setDialogError('');
  };

  const availableSubpages = useMemo(
    () => agentSubpages.filter((sp) => (!sp.clients || sp.clients.includes(selected)) && (!embedded || sp.id !== 'sessions')),
    [embedded, selected],
  );
  const clientListItems = useMemo(() => agentDefinitions.map((agent) => {
    const status = statusById.get(agent.id);
    return {
      id: agent.id, name: agent.name, icon: <AgentMark definition={agent} />, summary: listStatusText(status),
      installed: Boolean(status?.installed),
      detected: Boolean(status && (status.installed || status.configExists || status.configured || (agent.id === 'pi' && status.pluginInstalled))),
    };
  }), [statusById]);
  const onSelectClient = useCallback((client: AgentClientId) => {
    if (client !== selected) requestAppNavigation(() => setSelected(client));
  }, [selected]);
  const onDismissDetectionError = useCallback(() => setDetectionError(''), []);

  const toolButtons = (selected === 'codex'
    ? [
      { id: 'codex-catalog' as const, icon: <SlidersHorizontal size={16} />, labelKey: 'agents.catalog.button', disabled: busy },
      { id: 'codex-subagent' as const, icon: <Users size={16} />, labelKey: 'agents.subagents.button', disabled: busy },
    ] : selected === 'zcode' ? [
      { id: 'zcode-catalog' as const, icon: <SlidersHorizontal size={16} />, labelKey: 'agents.catalog.button', disabled: busy },
      { id: 'zcode-subagent' as const, icon: <Users size={16} />, labelKey: 'agents.subagents.button', disabled: busy },
    ] : isDeepSeekHarnessClient ? [
      { id: 'harness-catalog' as const, icon: <SlidersHorizontal size={16} />, labelKey: 'agents.harness.button', disabled: busy || configurationWriteBlocked },
    ] : []).map((btn) => (
    <button key={btn.id} type="button" className="secondary-button agent-codex-catalog-button" onClick={() => setOpenDialog(btn.id)} disabled={btn.disabled}>
      {btn.icon}{t(btn.labelKey)}
    </button>
  ));

  const agyNote = selected === 'antigravity-cli' ? (
    <AgyTerminalNote directory={configDirectories[selected]} apiKey={activeStatus?.currentApiKey}
      baseUrl={activeStatus?.currentBaseUrl} />
  ) : null;

  const systemPromptSetting = selected !== 'codex' ? (
    <section className="agent-system-prompt-setting surface-section" aria-labelledby="agent-system-prompt-setting-title">
      <div className="agent-system-prompt-lead">
        <span className="agent-system-prompt-icon" aria-hidden="true"><MessageSquareText size={16} /></span>
        <div className="agent-system-prompt-copy">
          <h3 id="agent-system-prompt-setting-title">{t('agents.systemPrompt.button')}</h3>
          <p>{t('agents.systemPrompt.subtitle')}</p>
        </div>
      </div>
      <button type="button" className="secondary-button" aria-haspopup="dialog" disabled={busy} onClick={() => setOpenDialog('system-prompt')}>
        <FileText size={15} aria-hidden="true" />{t('agents.systemPrompt.edit')}
      </button>
    </section>
  ) : null;

  const connectionStatusMeta = loading || !activeStatus
    ? { modifier: 'is-disconnected', label: t('agents.status.detecting'), muted: true, icon: <Link2Off size={14} className="agent-status-icon" aria-hidden="true" /> }
    : ({
      configured: { modifier: 'is-connected', label: t('agents.connectionState.connected'), muted: false, icon: <BadgeCheck size={14} className="agent-status-icon" aria-hidden="true" /> },
      'needs-update': { modifier: 'is-needs-repair', label: t('agents.connectionState.needsRepair'), muted: false, icon: <AlertTriangle size={14} className="agent-status-icon" aria-hidden="true" /> },
      invalid: { modifier: 'is-invalid', label: t('agents.connectionState.invalid'), muted: false, icon: <AlertTriangle size={14} className="agent-status-icon" aria-hidden="true" /> },
      'not-configured': { modifier: 'is-disconnected', label: t('agents.connectionState.disconnected'), muted: true, icon: <Link2Off size={14} className="agent-status-icon" aria-hidden="true" /> },
    })[connectionState];
  const hasQuadStatusGrid = !isPiClient && (hasIndependentCliAndApp || selected === 'vscode-copilot');

  const configurationFeedback = <AgentConfigurationFeedback pending={hasPendingChanges}
    status={modelLoading || !activeStatus ? t('agents.modify.checking') : activeStatus.modificationState === 'invalid' ? t('agents.modify.invalidState') : ''}
    description={connectBlockReason === 'configInvalid' ? '' : modificationDescription} />;
  const setupErrorKey = selected === 'vscode-copilot' ? copilotSetupErrorKey(configurationError) : undefined;
  const configurationErrorMessage = (setupErrorKey ? t(setupErrorKey) : configurationError) || (!nativeOauth ? modelSelectionError || (selected === 'claude-code' ? '' : modelError) : '');
  const connectBlockNoticeId = useId();
  const modelNames = useMemo(() => models.map((m) => m.name), [models]);
  const shownBlockReason = activeSubpage === 'management' && connectApplyBlockReason === 'noPendingChanges' && connectBlockReason === null
    ? connectApplyBlockReason : connectBlockReason;
  const shownBlockVisible = shownBlockReason !== null && !isTransientConnectBlockReason(shownBlockReason);
  const shownBlockReasonText = shownBlockVisible && shownBlockReason ? connectBlockNoticeText(shownBlockReason, t) : '';
  const connectBlockNotice = shownBlockVisible ? (
    <AgentConnectBlockNotice id={connectBlockNoticeId} reason={shownBlockReason} models={modelNames}
      canTemplate={canEnable && !nativeOauth} onTemplate={() => void openDefaultConfirmation()}
      onOpenManagement={() => setActiveSubpage('management')} onRefreshModels={refreshModels}
      onNavigateToSource={!embedded ? (pageId) => requestAppNavigation(() => { window.dispatchEvent(new CustomEvent('app:navigate', { detail: pageId })); }) : undefined} />
  ) : null;

  const saveBar = (
    <div className="agent-save-bar">
      {configurationFeedback}
      <div className={`agent-save-actions${!isPiClient ? ' agent-codex-save-actions' : ''}`}>
        {!embedded && selected === 'codex' && !configDirectories.codex && (
          <button type="button" className="secondary-button" disabled={busy}
            onClick={() => setActiveSubpage('sessions')}>
            {t('agents.sessions.repairTitle')}
          </button>
        )}
        {!isPiClient ? (
          <button type="button" className="secondary-button agent-close-configuration"
            title={connectionState === 'invalid' ? t('agents.modify.invalid') : t(selected === 'codex' ? 'agents.modify.closeHint' : 'agents.clearIntegration.description')}
            disabled={closeConfigurationDisabled} onClick={() => void closeConfigurationChanges()}>
            {busyAction === 'close-config' ? <LoaderCircle size={16} className="spin" /> : null}
            {t('agents.modify.close')}
          </button>
        ) : null}
        <button type="button" className="primary-button" onClick={applySelectedConfiguration} disabled={connectDisabled}
          title={connectDisabled && shownBlockReasonText ? shownBlockReasonText : undefined}
          aria-describedby={connectBlockNotice ? connectBlockNoticeId : undefined}>
          {['apply', 'install-pi', 'repair-pi'].includes(busyAction ?? '') ? <LoaderCircle size={16} className="spin" /> : null}
          {isPiClient && !activeStatus?.pluginInstalled ? t('agents.pi.install') : configurationActionLabel}
        </button>
      </div>
    </div>
  );

  const statusAlerts = (
    <>
      <MessageNotice message={activeStatus?.error || activeStatus?.warnings.join('；')} tone={activeStatus?.error ? 'error' : 'info'} />
      {activeStatus && !activeStatus.installed ? (
        <Notice tone="warn" variant="text" className="agent-detection-help"
          action={<button type="button" className="link-button" onClick={() => setActiveSubpage('management')}>{t('agents.executablePath.openManagement')}</button>}>
          {t('agents.executablePath.notDetected')}
        </Notice>
      ) : null}
    </>
  );

  const editDesktopEntries = (entries: ClaudeDesktopModelMapping[]) => {
    setModelSelectionError('');
    editClaudeModelMappings((cur) => ({ ...cur, desktopModels: entries }));
  };
  const updateDesktopEntry = (index: number, changes: Partial<ClaudeDesktopModelMapping>) =>
    editDesktopEntries(desktopEntries.map((entry, i) => (i === index ? { ...entry, ...changes } : entry)));

  const desktopModelEditor = selected === 'claude-desktop' ? (
    <section className="agent-core-setting-section agent-desktop-models surface-section">
      <div className="agent-section-heading">
        <strong>{t('agents.claudeDesktopMapping.title')}</strong>
        <div className="agent-section-heading-actions">
          <label className="agent-claude-desktop-mapping-filter" title={t('agents.claudeDesktopMapping.customMappingHint')}>
            <span>{t('agents.claudeDesktopMapping.customMapping')}</span>
            <Switch checked={claudeCustomMapping} onChange={(e) => changeClaudeCustomMapping(e.currentTarget.checked)} disabled={busy || loading || modelLoading} />
          </label>
          <button type="button" className="secondary-button compact-button" onClick={() => setOpenDialog('desktop-help')}>{t('agents.claudeDesktopMapping.help')}</button>
          <button type="button" className="primary-button compact-button" disabled={busy || loading}
            onClick={() => editDesktopEntries([...desktopEntries, { model: '', alias: '', context1m: false }])}>{t('agents.claudeDesktopMapping.add')}</button>
        </div>
      </div>
      {!desktopEntries.length ? <p className="agent-model-hint">{t('agents.claudeDesktopMapping.empty')}</p> : null}
      <div className="agent-desktop-model-list">
        {resolvedDesktopEntries.map((entry, index) => {
          const entryError = entry.model.trim() ? desktopModels.desktopEntryValidation(entry) : null;
          const aliasNotice = desktopModels.desktopAliasNotice(entry, resolvedDesktopEntries, models, appliedDesktopEntries);
          const aliasSuffixed = desktopEntries[index].alias.trim().toLowerCase() !== entry.alias.trim().toLowerCase();
          const isClaude = desktopModels.isClaudeDesktopModel(entry.model);
          const rowNotice = aliasSuffixed ? { tone: 'info' as const, text: t('agents.claudeDesktopMapping.aliasSuffixed', { alias: entry.alias.trim() }) }
            : entryError && hasPendingChanges && !modelLoading ? { tone: 'warn' as const, text: t(`agents.claudeDesktopMapping.error.${entryError}`) }
            : aliasNotice === 'aliasExists' ? {
              tone: 'warn' as const,
              text: t(desktopModels.claudeDesktopDefaultAliases.includes(entry.alias.trim().toLowerCase()) ? 'agents.claudeDesktopMapping.defaultAliasExists' : 'agents.claudeDesktopMapping.error.aliasExists', { alias: entry.alias.trim() }),
            }
            : aliasNotice === 'sameModel' ? { tone: 'info' as const, text: t('agents.claudeDesktopMapping.sameModel') }
            : isClaude ? { tone: 'info' as const, text: t('agents.claudeDesktopMapping.claudeDefault') } : null;
          return (
            <div className="surface-section agent-claude-desktop-mapping-row agent-desktop-model-row" key={index}>
              <div className="agent-desktop-model-fields">
                <div className="agent-desktop-model-field">
                  <span>{t('agents.claudeDesktopMapping.model')}</span>
                  <AgentModelPicker models={claudeMappingModels} value={entry.model} loading={modelLoading} error={modelError}
                    allowCustomValue disabled={busy || loading || !canConfigureActiveClient} onRefresh={refreshModels}
                    onChange={(model) => updateDesktopEntry(index, { model, ...(desktopModels.isClaudeDesktopModel(model) && !entry.alias.trim() ? { alias: '' } : {}) })} />
                </div>
                <div className="agent-desktop-model-field">
                  <span>{t('agents.claudeDesktopMapping.alias')}</span>
                  <AgentModelPicker
                    models={desktopModels.claudeDesktopAliasSuggestions.filter((alias) => !resolvedDesktopEntries.some((o, i) => i !== index && o.model.trim() && desktopModels.desktopModelId(o).toLowerCase() === alias))
                      .map((name) => ({ name, alias: t('agents.claudeDesktopMapping.suggestedAlias') }))}
                    value={desktopEntries[index].alias} loading={false} error="" disabled={busy || loading}
                    editable={{ label: t('agents.claudeDesktopMapping.alias'), placeholder: t(isClaude ? 'agents.claudeDesktopMapping.claudeDefault' : 'agents.claudeDesktopMapping.noRename'), maxLength: 128 }}
                    onChange={(alias) => updateDesktopEntry(index, { alias })} />
                </div>
                <div className="agent-section-heading-actions agent-desktop-model-actions">
                  <label className="agent-claude-context-toggle" title={t('agents.claudeMapping.context1mHint')}>
                    <span>{t('agents.claudeMapping.context1m')}</span>
                    <Switch checked={entry.context1m} onChange={(e) => updateDesktopEntry(index, { context1m: e.currentTarget.checked })} disabled={busy || loading} />
                  </label>
                  <button type="button" className="icon-button quiet" aria-label={t('agents.claudeDesktopMapping.remove')} title={t('agents.claudeDesktopMapping.remove')}
                    disabled={busy || loading} onClick={() => editDesktopEntries(desktopEntries.filter((_, i) => i !== index))}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>
              {rowNotice ? <Notice tone={rowNotice.tone} variant="text">{rowNotice.text}</Notice> : null}
            </div>
          );
        })}
      </div>
      {desktopValidation === 'duplicate' && !modelLoading && hasPendingChanges
        ? <Notice tone="warn" variant="text">{t(`agents.claudeDesktopMapping.error.${desktopValidation}`)}</Notice> : null}
    </section>
  ) : null;

  const oauthLoginRequiredDescription = oauthLoginRequiredAction === 'enable' ? (
    <>
      {t('agents.oauthLoginRequired.enableDescription')}<strong>{t('agents.tabs.management')}</strong>
      {t('agents.oauthLoginRequired.enableManagementConnector')}<strong>{t('agents.oauthLoginRequired.enableClearConfiguration')}</strong>
      {t('agents.oauthLoginRequired.enableDescriptionSuffix')}
    </>
  ) : oauthLoginRequiredAction ? t(`agents.oauthLoginRequired.${oauthLoginRequiredAction}Description`) : '';

  const codexFieldUpdater = (field: 'codexRemoteCompaction' | 'codexOpenaiProvider') => async (enabled: boolean) => {
    setStatuses((cur) => cur.map((s) => (s.id === 'codex' ? { ...s, [field]: enabled } : s)));
    await reloadStatusesAfterAction();
  };

  return (
    <section className={`page management-page agents-page${embedded ? ' agents-page-embedded' : ''}`}>
      {embedded ? (
        <header className="management-header">
          <div className="agent-embedded-header-copy"><h1>{t('agents.embedded.title')}</h1><p>{t('agents.embedded.subtitle')}</p></div>
        </header>
      ) : null}

      <div className="agent-workbench">
        <AgentClientList clients={clientListItems} selected={selected} onSelect={onSelectClient}
          onRefresh={() => void refresh()} loading={loading} busy={busy} error={detectionError} onDismissError={onDismissDetectionError} />

        <section className="panel surface-panel agent-config-panel">
          {availableSubpages.length > 1 ? (
            <Tabs className="agent-subpage-tabs secondary-page-tabs" aria-label={t('agents.tabs.label')} value={activeSubpage} onChange={setActiveSubpage} disabled={busy}
              items={availableSubpages.map((sp) => ({ value: sp.id, id: `agent-subpage-tab-${sp.id}`, panelId: `agent-subpage-panel-${sp.id}`, label: t(sp.labelKey) }))} />
          ) : null}
          {activeSubpage !== 'sessions' ? connectBlockNotice : null}
          <div className="agent-config-scroll-region">
            {embedded && selected === 'vscode-copilot' && activeSubpage === 'core' && activeStatus ? (
              <CopilotPluginStatus installed={activeStatus.pluginInstalled} version={activeStatus.pluginVersion} />
            ) : null}

            {embedded && activeSubpage === 'core' ? (
              <div className="agent-minimal-config" id="agent-subpage-panel-core" role="tabpanel" aria-labelledby="agent-subpage-tab-core">
                <div className="agent-minimal-client-summary">
                  <span className="agent-minimal-client-icon"><AgentMark definition={activeDefinition} size={24} /></span>
                  <div>
                    <strong>{activeDefinition.name}</strong>
                    <span>{activeStatus?.installed ? t('agents.clientDetected') : t('agents.clientNotDetected')}{!isPiClient && activeStatus ? ` · ${connectionStatusMeta.label}` : ''}</span>
                  </div>
                  <span className="agent-minimal-version" title={activeStatus?.version ?? undefined}>
                    {activeStatus?.version ?? activeStatus?.appVersion ?? activeStatus?.cliVersion ?? t('agents.notFetched')}
                  </span>
                </div>
                {statusAlerts}
                {systemPromptSetting}
                {selected === 'claude-desktop' ? desktopModelEditor : (
                  <div className="agent-minimal-field">
                    <label htmlFor="embedded-agent-model">{t(useDefaultModelLabel ? 'agents.harness.defaultModel' : 'agents.useModel')}</label>
                    <AgentModelPicker models={isClaudeModelMappingClient ? claudeMappingModels : models}
                      value={isClaudeModelMappingClient ? claudeModelMappingsDraft.sonnet : savedSelectedModel}
                      preserveValue={!isClaudeModelMappingClient} loading={modelLoading} error={modelError}
                      disabled={busy || !canConfigureActiveClient} onChange={selectEmbeddedModel} onRefresh={refreshModels} />
                    {toolButtons}
                    {agyNote}
                    {!isClaudeModelMappingClient && missingModelHint ? <span className="agent-model-hint" role="status">{missingModelHint}</span> : null}
                  </div>
                )}
                {isDeepSeekHarnessClient ? <p className="agent-model-hint">{t('agents.harness.defaultHint')}</p> : null}
                {saveBar}
              </div>
            ) : null}

            {!embedded && activeSubpage === 'core' ? (
              <div className="agent-core-config" id="agent-subpage-panel-core" role="tabpanel" aria-labelledby="agent-subpage-tab-core">
                <div className={`agent-status-grid ${hasQuadStatusGrid ? 'quad-status-grid' : 'triple-status-grid'} ${hasIndependentCliAndApp ? 'dual-install-status-grid' : isPiClient || selected === 'vscode-copilot' ? 'pi-status-grid' : ''}`}>
                  <div className={`agent-status-install ${activeStatus?.installed ? 'is-detected' : 'is-missing'}`}>
                    <span>
                      {activeStatus?.installed ? <BadgeCheck size={14} className="agent-status-icon" aria-hidden="true" /> : <AlertTriangle size={14} className="agent-status-icon" aria-hidden="true" />}
                      {t('agents.installStatus')}
                    </span>
                    <strong>{activeStatus?.installed ? t('agents.clientDetected') : t('agents.clientNotDetected')}</strong>
                  </div>
                  {!isPiClient ? (
                    <div className={`agent-status-connection ${connectionStatusMeta.modifier}`}>
                      <span>{connectionStatusMeta.icon}{t('agents.connectionStatus')}</span>
                      <strong className={connectionStatusMeta.muted ? 'is-muted' : undefined} title={connectionStatusMeta.label}>{connectionStatusMeta.label}</strong>
                    </div>
                  ) : null}
                  {hasIndependentCliAndApp ? (
                    <>
                      <StatusCell label={t('agents.cliVersion')} value={activeStatus?.cliVersion} fallback={t('agents.notFetched')} />
                      <StatusCell label={t('agents.appVersion')} value={activeStatus?.appVersion} fallback={t('agents.notFetched')} />
                    </>
                  ) : isPiClient ? (
                    <>
                      <StatusCell label={t('agents.clientVersion')} value={activeStatus?.version} fallback={t('agents.notFetched')} />
                      <StatusCell label={t('agents.pluginVersion')} value={activeStatus?.pluginVersion} fallback={t('agents.notFetched')} title={piPluginUpdateTitle}
                        badge={piPluginUpdateAvailable ? <span className="agent-version-update-label" role="status" aria-label={piPluginUpdateTitle} title={piPluginUpdateTitle}>{t('agents.pi.updateAvailableShort')}</span> : null} />
                    </>
                  ) : <StatusCell label={t('agents.clientVersion')} value={activeStatus?.version} fallback={t('agents.notFetched')} />}
                  {selected === 'vscode-copilot' ? <CopilotPluginStatus standalone={false} installed={Boolean(activeStatus?.pluginInstalled)} version={activeStatus?.pluginVersion ?? null} /> : null}
                </div>

                {statusAlerts}
                {systemPromptSetting}

                {!isClaudeModelMappingClient ? (
                  <section className="agent-core-setting-section agent-model-section surface-section">
                    <div className="agent-section-heading"><div><strong>{t(useDefaultModelLabel ? 'agents.harness.defaultModel' : 'agents.useModel')}</strong></div></div>
                    <AgentModelPicker models={models} value={savedSelectedModel} preserveValue loading={modelLoading} error={modelError}
                      disabled={busy || !canConfigureActiveClient} onChange={selectModel} onRefresh={refreshModels} />
                    {modelHint ? <span className="agent-model-hint agent-model-status" title={modelHint} aria-live="polite">{modelHint}</span> : null}
                    {missingModelHint ? <span className="agent-model-hint" role="status">{missingModelHint}</span> : null}
                    {isDeepSeekHarnessClient ? <p className="agent-model-hint">{t('agents.harness.defaultHint')}</p> : null}
                    {agyNote}
                    {isDeepSeekHarnessClient ? <div className="agent-codex-options"><div className="agent-codex-tool-buttons">{toolButtons}</div></div> : null}
                    {selected === 'codex' ? (
                      <div className="agent-codex-options">
                        <div className="agent-auth-method">
                          <div className="agent-signin-label">
                            <span id="agent-connection-method-label" className="agent-signin-label-title">{t('agents.modify.authMethod')}</span>
                            <button type="button" className="link-button muted agent-signin-help-toggle" aria-expanded={connectionHelpOpen} aria-controls="agent-signin-hint"
                              onClick={() => updateViewState({ connectionHelpOpen: !connectionHelpOpen })}>
                              {t(connectionHelpOpen ? 'agents.modify.authHelpHide' : 'agents.modify.authHelpShow')}<ChevronDown size={14} aria-hidden="true" />
                            </button>
                          </div>
                          <SegmentedControl id="agent-connection-method" className="agent-auth-segmented" aria-labelledby="agent-connection-method-label"
                            aria-describedby={connectionHelpOpen ? 'agent-signin-hint' : undefined} value={oauthConfiguration ? 'oauth' : 'apikey'}
                            disabled={busy || loading || modelLoading} buttonClassName="agent-auth-segmented-button"
                            onChange={(value) => { if ((value === 'oauth') !== Boolean(oauthConfiguration)) void changeOauthConfiguration(value === 'oauth'); }}
                            items={[
                              { value: 'apikey', label: t('agents.modify.authApiKey') },
                              { value: 'oauth', label: <>{busyAction === 'oauth-check' ? <LoaderCircle size={14} className="spin" /> : null}{t('agents.modify.authOAuth')}</> },
                            ]} />
                        </div>
                        <div className="agent-codex-tool-buttons">{toolButtons}</div>
                        <div id="agent-signin-hint" className="agent-signin-explanation" hidden={!connectionHelpOpen}>
                          <dl>
                            <div><dt>{t('agents.modify.authApiKey')}</dt><dd>{t('agents.modify.authApiKeyHint')}</dd></div>
                            <div><dt>{t('agents.modify.authOAuth')}</dt><dd>{t('agents.modify.authOAuthHint')}</dd></div>
                          </dl>
                        </div>
                      </div>
                    ) : null}
                    {selected === 'zcode' ? (
                      <div className="agent-codex-options"><div className="agent-codex-tool-buttons agent-codex-tool-buttons-row">{toolButtons}</div></div>
                    ) : null}
                  </section>
                ) : null}

                {desktopModelEditor}

                {selected === 'claude-code' ? (
                  <section className="agent-core-setting-section agent-claude-desktop-mapping surface-section">
                    <div className="agent-section-heading">
                      <div><strong>{t('agents.claudeCodeMapping.title')}</strong></div>
                      <div className="agent-section-heading-actions">
                        <label className="agent-claude-desktop-mapping-filter" title={t('agents.claudeDesktopMapping.customMappingHint')}>
                          <span>{t('agents.claudeDesktopMapping.customMapping')}</span>
                          <Switch checked={claudeCustomMapping} onChange={(e) => changeClaudeCustomMapping(e.currentTarget.checked)} disabled={busy || loading || modelLoading} />
                        </label>
                      </div>
                    </div>
                    <ClaudeResponseLanguage value={claudeModelMappingsDraft.responseLanguage} disabled={busy || loading}
                      onChange={(responseLanguage) => editClaudeModelMappings((cur) => ({ ...cur, responseLanguage }))} />
                    <ClaudeCodeModelInputs routes={claudeModelMappingsDraft} models={models} loading={modelLoading}
                      startupModel={claudeModelMappingsDraft.startupModel} subagentModel={claudeModelMappingsDraft.subagentModel} disabled={busy || loading}
                      onChange={(field, value) => editClaudeModelMappings((cur) => followClaudeCodeContextWindow(
                        { ...cur, [field]: value, [field === 'startupModel' ? 'manageDefaultModel' : 'manageSubagentModel']: value.trim().length > 0 },
                        cur.maxContextTokens, true,
                      ))} />
                    {modelError ? (
                      <Notice tone="error" icon={false} className="claude-code-model-error" title={t('agents.model.loadFailed')}
                        action={<button type="button" className="secondary-button" onClick={refreshModels} disabled={modelLoading}>{t('agents.model.refresh')}</button>}>
                        {t('agents.claudeCodeRuntime.connectionHint')}
                      </Notice>
                    ) : null}
                    <ClaudeCodeRoleRows routes={claudeModelMappingsDraft} models={claudeMappingModels} loading={modelLoading} error={modelError}
                      disabled={busy || !activeStatus?.installed || !activeStatus.supportedPlatform}
                      onModelChange={selectClaudeModelMapping} onContextChange={changeClaude1mPreference} onRefresh={refreshModels} />
                    <details className="claude-code-context-settings">
                      <summary>{t('agents.claudeCodeRuntime.advancedContext')}</summary>
                      <div className="surface-section surface-muted agent-claude-code-runtime-settings">
                        <div className="agent-claude-code-number-field">
                          <span>{t('agents.claudeCodeRuntime.maxContextTokens')}</span>
                          <input type="number" min={100_000} max={1_000_000} step={1_000} value={claudeModelMappingsDraft.maxContextTokens}
                            onChange={(e) => { const maxContextTokens = Math.trunc(e.currentTarget.valueAsNumber || 0); editClaudeModelMappings((cur) => ({ ...cur, maxContextTokens })); }}
                            disabled={busy || loading || modelLoading} aria-label={t('agents.claudeCodeRuntime.maxContextTokens')} aria-describedby="claude-code-max-context-hint" />
                          <small id="claude-code-max-context-hint">{t('agents.claudeCodeRuntime.maxContextTokensHint')}</small>
                        </div>
                        <label className="agent-claude-code-number-field">
                          <span>{t('agents.claudeCodeRuntime.autoCompactPct')}</span>
                          <div className="agent-claude-code-percent-input">
                            <input type="number" min={1} max={100} step={1} value={claudeModelMappingsDraft.autoCompactPct}
                              onChange={(e) => { const autoCompactPct = Math.trunc(e.currentTarget.valueAsNumber || 0); editClaudeModelMappings((cur) => ({ ...cur, autoCompactPct })); }}
                              disabled={busy || loading || modelLoading || claudeModelMappingsDraft.disableAutoCompact} aria-describedby="claude-code-auto-compact-hint" />
                            <span>%</span>
                          </div>
                          <small id="claude-code-auto-compact-hint">{t('agents.claudeCodeRuntime.autoCompactPctHint')}</small>
                        </label>
                        <label className="agent-claude-code-disable-compact" title={t('agents.claudeCodeRuntime.disableAutoCompactHint')}>
                          <span><strong>{t('agents.claudeCodeRuntime.disableAutoCompact')}</strong><small>{t('agents.claudeCodeRuntime.disableAutoCompactHint')}</small></span>
                          <Switch checked={claudeModelMappingsDraft.disableAutoCompact} disabled={busy || loading || modelLoading}
                            onChange={(e) => { const disableAutoCompact = e.currentTarget.checked; editClaudeModelMappings((cur) => ({ ...cur, disableAutoCompact })); }} />
                        </label>
                      </div>
                    </details>
                  </section>
                ) : null}

                {saveBar}
              </div>
            ) : null}

            {!embedded && selected === 'codex' && activeSubpage === 'sessions' ? (
              <div className="agent-sessions-page" id="agent-subpage-panel-sessions" role="tabpanel" aria-labelledby="agent-subpage-tab-sessions">
                <CodexSessionsPanel />
              </div>
            ) : null}

            {activeSubpage === 'management' ? (
              <div id="agent-subpage-panel-management" role="tabpanel" aria-labelledby="agent-subpage-tab-management">
                <div className="agent-management-sections agent-management-api-key-section">
                  <section className="agent-management-row">
                    <div>
                      <h3>{t('agents.apiKey.title')}</h3>
                      <p>{coreApiKeys.length > 1 ? t('agents.apiKey.hintMultiple', { count: coreApiKeys.length }) : t('agents.apiKey.hint')}</p>
                    </div>
                    <div className="agent-management-actions agent-management-api-key-actions">
                      <div className="agent-management-api-key-select">
                        <Select value={effectiveSelectedApiKey} disabled={busy || !canConfigureActiveClient} onChange={(e) => selectApiKey(e.currentTarget.value)}>
                          {coreApiKeys.map((entry, i) => {
                            const suffix = i === 0 ? ` · ${t('agents.apiKey.default')}` : '';
                            return <option key={entry.apiKey} value={entry.apiKey}>{entry.remark ? `${entry.remark} (${maskSecret(entry.apiKey)})${suffix}` : `${maskSecret(entry.apiKey)}${suffix}`}</option>;
                          })}
                          {configuredApiKey && !coreApiKeys.some((k) => k.apiKey === configuredApiKey) ? (
                            <option value={configuredApiKey}>{maskSecret(configuredApiKey)} ({t('agents.apiKey.externalKey')})</option>
                          ) : null}
                          {coreApiKeys.length === 0 && !configuredApiKey ? <option value="">{t('agents.apiKey.defaultUnset')}</option> : null}
                        </Select>
                      </div>
                      <button type="button" className="primary-button compact-button" onClick={applySelectedConfiguration} disabled={connectApplyDisabled}
                        title={connectApplyDisabled ? shownBlockReasonText || undefined : undefined}
                        aria-describedby={shownBlockVisible ? connectBlockNoticeId : undefined}>
                        {['apply', 'install-pi', 'repair-pi'].includes(busyAction ?? '') ? <LoaderCircle size={15} className="spin" /> : null}{configurationActionLabel}
                      </button>
                    </div>
                  </section>
                </div>
                {selected === 'codex' && hasPendingChanges ? (
                  <Notice tone="info" variant="text" className="agent-pending-lock-notice">{t('ui.ux.agentPendingLockHint')}</Notice>
                ) : null}
                <AgentConfigManagementPanel
                  key={selected} client={selected} pi={isPiClient} codex={selected === 'codex'} busyAction={busyAction}
                  codexApprovalModelControl={selected === 'codex' ? <CodexApprovalModelControl disabled={busy || loading || hasPendingChanges || Boolean(activeStatus?.codexNativeOauth)} onBusyChange={(v) => setBusyAction(v ? 'approval-model' : null)} /> : null}
                  codexRemoteCompactionControl={selected === 'codex' ? <CodexRemoteCompactionSwitch enabled={Boolean(activeStatus?.codexRemoteCompaction)} builtinProvider={Boolean(activeStatus?.codexOpenaiProvider)} disabled={busy || loading || hasPendingChanges || !activeStatus?.configured || Boolean(activeStatus?.codexNativeOauth)} onBusyChange={(v) => setBusyAction(v ? 'remote-compaction' : null)} onChanged={codexFieldUpdater('codexRemoteCompaction')} /> : null}
                  codexProviderControl={selected === 'codex' && oauthConfiguration ? <CodexProviderSwitch enabled={Boolean(activeStatus?.codexOpenaiProvider)} disabled={busy || loading || hasPendingChanges || (!activeStatus?.configured && !activeStatus?.codexOpenaiProvider)} onBusyChange={(v) => setBusyAction(v ? 'native-oauth' : null)} onChanged={codexFieldUpdater('codexOpenaiProvider')} /> : null}
                  configDirectory={configDirectories[selected] ?? ''} onSaveConfigDirectory={(dir) => void saveConfigDirectory(dir)} onChooseConfigDirectory={() => void chooseConfigDirectory()}
                  executablePath={executablePaths[selected] ?? ''} onChooseExecutablePath={() => void chooseExecutablePath()} onClearExecutablePath={() => clearExecutablePath()}
                  dualTargets={hasIndependentCliAndApp} desktopExecutablePath={executablePaths[`${selected}:app`] ?? ''} onChooseDesktopExecutablePath={() => void chooseExecutablePath(true)} onClearDesktopExecutablePath={() => clearExecutablePath(true)}
                  canTemplate={canEnable && !nativeOauth} canUpdatePi={canEnable && !configurationWriteBlocked && Boolean(activeStatus?.pluginInstalled)}
                  canUninstallPi={launchEnabled && Boolean(activeStatus?.pluginInstalled)} pluginInstalled={Boolean(activeStatus?.pluginInstalled)}
                  pluginVersion={activeStatus?.pluginVersion ?? null} updateLabel={piPluginUpdateAvailable ? piPluginUpdateTitle ?? '' : ''}
                  onBackup={() => void createManualBackup()} onRestore={() => setOpenDialog('backups')}
                  onTemplate={() => void openDefaultConfirmation()} onClear={() => { setDialogError(''); setOpenDialog('clear'); }}
                  canClearIntegration={!loading && Boolean(activeStatus?.configValid && activeStatus.supportedPlatform)} onClearIntegration={() => void clearCodexIntegration()}
                  canDisconnect={!closeConfigurationDisabled} onDisconnect={() => void closeConfigurationChanges()}
                  onUpdatePi={() => void runPiAction('update')} onUninstallPi={() => void runPiAction('uninstall')} />
              </div>
            ) : null}

            {activeSubpage !== 'core' ? configurationFeedback : null}
            {selected === 'vscode-copilot' && activeSubpage === 'core' && busyAction === 'apply' ? <p className="agent-model-hint" role="status">{t('agents.copilotSetup.pending')}</p> : null}
            <MessageNotice message={configurationErrorMessage} onDismiss={() => { setConfigurationError(''); setModelSelectionError(''); setModelError(''); }} />
            <MessageNotice tone="success" message={!configurationErrorMessage ? configurationNotice || clearNotice : null} onDismiss={() => { setConfigurationNotice(''); setClearNotice(''); }} />
            {activeSubpage === 'core' && (capabilities.canLaunchDesktopApps || isDeepSeekHarnessClient) ? (
              <AgentRunControls name={activeDefinition.name} dualTargets={hasIndependentCliAndApp}
                desktop={capabilities.canLaunchDesktopApps && DESKTOP_RESTART_CLIENTS.has(selected)}
                cliService={selected === 'codex'} cliServiceRestarting={selected === 'codex' && cliServiceRestarting}
                targets={activeLaunchTargets} enabled={launchEnabled} busyAction={busyAction}
                harness={isDeepSeekHarnessClient ? deepSeekHarnessProcessStatus : null}
                onLaunch={(target) => void launchAgent(target)} onRestart={() => void restartDesktopApp()}
                onRestartCli={() => void restartCodexCliService()} onStop={() => void stopDeepSeekHarness()}
                onRestartWeb={() => void restartDeepSeekHarness()} error={launchError} onErrorDismiss={() => setLaunchError('')} />
            ) : null}
          </div>
        </section>
      </div>

      {openDialog === 'desktop-help' ? <ClaudeDesktopHelpDialog onClose={() => setOpenDialog(null)} /> : null}
      {openDialog === 'backups' ? (
        <AgentConfigBackupDialog client={selected} onClose={closeDialog} onRestored={async () => {
          clearDraftDirty(); setOauthConfigurationDraft(null);
          await syncRefreshedStatusesAndModel();
          setConfigurationNotice(t('agents.backup.restored'));
        }} />
      ) : null}
      {openDialog === 'harness-catalog' ? (
        <DeepSeekHarnessCatalogDialog onClose={closeDialog} onSaved={async () => { await loadModels('deepseek-harness', selectedModel); await loadStatuses(true); }} />
      ) : null}
      {openDialog === 'codex-catalog' ? <CodexModelCatalogDialog onClose={closeDialog} onSaved={() => loadModels('codex', selectedModel)} /> : null}
      {openDialog === 'codex-subagent' ? <CodexSubagentConfigDialog onClose={closeDialog} onSaved={() => undefined} /> : null}
      {openDialog === 'zcode-catalog' ? (
        <ZCodeModelCatalogDialog onClose={closeDialog} onSaved={async () => { await loadModels('zcode', selectedModel); await loadStatuses(true); }} />
      ) : null}
      {openDialog === 'zcode-subagent' ? <ZCodeSubagentConfigDialog onClose={closeDialog} onSaved={() => undefined} /> : null}
      {openDialog === 'system-prompt' && selected !== 'codex' ? (
        <AgentSystemPromptDialog key={selected} client={selected} clientName={activeDefinition.name} onClose={closeDialog} onSaved={async () => { await loadStatuses(true); }} />
      ) : null}

      {openDialog === 'launch-directory' ? (
        <Dialog className="config-dialog agent-launch-directory-dialog" labelledBy="agent-launch-directory-title" onClose={closeDialog} closeDisabled={busy} dismissOnBackdrop>
          <div className="config-dialog-heading">
            <div><h2 id="agent-launch-directory-title">{isDeepSeekHarnessClient ? t('agents.deepseekLaunch.dialogTitle') : t('agents.launchDirectory.dialogTitle', { client: activeDefinition.name })}</h2></div>
          </div>
          <p>{isDeepSeekHarnessClient ? t('agents.deepseekLaunch.dialogDescription') : t('agents.launchDirectory.dialogDescription', { client: activeDefinition.name })}</p>
          {isDeepSeekHarnessClient ? (
            <div className="deepseek-harness-launch-options surface-section surface-muted">
              <label className="config-dialog-field deepseek-harness-launch-field">
                <span>{t('agents.deepseekLaunch.mode.label')}</span>
                <Select className="config-dialog-text-input" value={deepSeekHarnessLaunchDraft.mode} disabled={busy}
                  onChange={(e) => updateDeepSeekHarnessLaunchDraft({ mode: e.currentTarget.value as DeepSeekHarnessLaunchMode })}>
                  {HARNESS_MODES.map(([v, k]) => <option key={v} value={v}>{t(`agents.deepseekLaunch.mode.${k}`)}</option>)}
                </Select>
              </label>
              <p className="deepseek-harness-launch-mode-description">{t(`agents.deepseekLaunch.mode.${activeHarnessModeKey}Description`)}</p>
              {deepSeekHarnessLaunchDraft.mode === 'web' ? (
                <>
                  <div className="deepseek-harness-launch-grid">
                    {([['webHost', 'host', undefined], ['webPort', 'port', 'numeric']] as const).map(([key, k, inputMode]) => (
                      <label key={key} className="config-dialog-field deepseek-harness-launch-field">
                        <span>{t(`agents.deepseekLaunch.web.${k}`)}</span>
                        <input className="config-dialog-text-input" type="text" inputMode={inputMode} value={deepSeekHarnessLaunchDraft[key]}
                          onChange={(e) => updateDeepSeekHarnessLaunchDraft({ [key]: e.currentTarget.value })} placeholder={t(`agents.deepseekLaunch.web.${k}Placeholder`)} disabled={busy} />
                      </label>
                    ))}
                  </div>
                  <label className="deepseek-harness-launch-checkbox">
                    <Switch checked={deepSeekHarnessLaunchDraft.openBrowser} onChange={(e) => updateDeepSeekHarnessLaunchDraft({ openBrowser: e.currentTarget.checked })} disabled={busy} />
                    <span><strong>{t('agents.deepseekLaunch.web.openBrowser')}</strong><small>{t('agents.deepseekLaunch.web.openBrowserDescription')}</small></span>
                  </label>
                  <label className="config-dialog-field deepseek-harness-launch-field multiline">
                    <span>{t('agents.deepseekLaunch.web.trustedHosts')}</span>
                    <textarea className="config-dialog-text-input" value={deepSeekHarnessLaunchDraft.trustedHosts} disabled={busy}
                      onChange={(e) => updateDeepSeekHarnessLaunchDraft({ trustedHosts: e.currentTarget.value })} placeholder={t('agents.deepseekLaunch.web.trustedHostsPlaceholder')} />
                  </label>
                </>
              ) : null}
              {deepSeekHarnessLaunchDraft.mode === 'headless' || deepSeekHarnessLaunchDraft.mode === 'custom' ? (() => {
                const isHeadless = deepSeekHarnessLaunchDraft.mode === 'headless';
                const key = isHeadless ? 'task' : 'profile';
                const base = isHeadless ? 'agents.deepseekLaunch.headless.task' : 'agents.deepseekLaunch.custom.profile';
                return (
                  <label className="config-dialog-field deepseek-harness-launch-field">
                    <span>{t(base)}</span>
                    <input className="config-dialog-text-input" type="text" value={deepSeekHarnessLaunchDraft[key]} disabled={busy}
                      onChange={(e) => updateDeepSeekHarnessLaunchDraft({ [key]: e.currentTarget.value })} placeholder={t(`${base}Placeholder`)} />
                  </label>
                );
              })() : null}
              <label className="config-dialog-field deepseek-harness-launch-field multiline">
                <span>{t('agents.deepseekLaunch.patches')}</span>
                <textarea className="config-dialog-text-input" value={deepSeekHarnessLaunchDraft.patches} disabled={busy}
                  onChange={(e) => updateDeepSeekHarnessLaunchDraft({ patches: e.currentTarget.value })} placeholder={t('agents.deepseekLaunch.patchesPlaceholder')} />
              </label>
            </div>
          ) : null}
          <div className="config-dialog-field">
            <span>{t('agents.launchDirectory.workingDirectory')}</span>
            <button type="button" className="agent-launch-directory-picker" onClick={() => void chooseLaunchDirectory()} disabled={busy} autoFocus>
              <span>
                <small>{t(launchDirectory ? 'agents.launchDirectory.selectedDirectory' : 'agents.launchDirectory.noDirectory')}</small>
                <strong title={launchDirectory || undefined}>{launchDirectory || t('agents.launchDirectory.chooseDirectory')}</strong>
              </span>
              <b>{t(busyAction === 'directory' ? 'agents.launchDirectory.choosing' : 'agents.launchDirectory.browse')}</b>
            </button>
          </div>
          {activeLaunchDirectoryHistory.length ? (
            <div className="agent-launch-directory-history">
              <strong>{t('agents.launchDirectory.historyTitle')}</strong>
              <div className="agent-launch-directory-history-list">
                {activeLaunchDirectoryHistory.map((dir, i) => {
                  const active = dir === launchDirectory;
                  return (
                    <button type="button" className={active ? 'active' : ''} key={dir} disabled={busy} title={dir}
                      onClick={() => { setLaunchDirectory(dir); setDialogError(''); }}>
                      <span><strong>{dir}</strong><small>{t(i === 0 ? 'agents.launchDirectory.lastUsed' : 'agents.launchDirectory.recentItem')}</small></span>
                      <b>{active ? <Check size={15} aria-hidden /> : null}{t(active ? 'agents.launchDirectory.historySelected' : 'agents.launchDirectory.historyUse')}</b>
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}
          {launchDirectoryTarget?.id === 'cli' ? (
            <div className="agent-custom-arguments surface-section surface-muted">
              <label className="config-dialog-field" htmlFor="agent-custom-arguments">
                <span>{t('agents.customArguments.label')}</span>
                <textarea id="agent-custom-arguments" className="config-dialog-text-input" rows={3} value={customArguments} disabled={busy}
                  spellCheck={false} autoComplete="off" aria-invalid={customArgumentsInvalid}
                  aria-describedby={`agent-custom-arguments-help${customArgumentsInvalid ? ' agent-custom-arguments-error' : ''}`}
                  onChange={(e) => { const v = e.currentTarget.value; setCustomArgumentDrafts((cur) => ({ ...cur, [selected]: v })); }} />
              </label>
              <p id="agent-custom-arguments-help">{t('agents.customArguments.summary')}</p>
              <details><summary>{t('agents.customArguments.details')}</summary><p>{t('agents.customArguments.help')}</p></details>
              {isDeepSeekHarnessClient ? <p>{t('agents.customArguments.deepseek')}</p> : null}
              {customArgumentsInvalid ? <p id="agent-custom-arguments-error" role="alert">{t(customArgumentConflict ? 'agents.customArguments.conflict' : 'agents.customArguments.error')}</p> : null}
            </div>
          ) : null}
          {dialogError ? <MessageNotice message={dialogError} onDismiss={() => setDialogError('')} /> : null}
          <div className="config-dialog-actions two-actions">
            <button type="button" className="secondary-button" onClick={closeDialog} disabled={busy}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={() => void launchFromDirectoryDialog()}
              disabled={busy || !launchDirectory.trim() || !launchDirectoryTarget || (launchDirectoryTarget.id === 'cli' && customArgumentsInvalid)}>
              {busyAction === 'launch' || busyAction === 'launch-cli' ? <LoaderCircle size={16} className="spin" /> : null}
              {isDeepSeekHarnessClient ? t('agents.deepseekLaunch.launch', { mode: t(`agents.deepseekLaunch.mode.${activeHarnessModeKey}`) }) : t('agents.launchDirectory.launch', { client: activeDefinition.name })}
            </button>
          </div>
        </Dialog>
      ) : null}

      {openDialog === 'default' || openDialog === 'clear' ? (
        <AgentAlertDialog
          titleId={openDialog === 'default' ? 'agent-default-title' : 'agent-clear-title'}
          title={openDialog === 'default' ? t('agents.default.title') : selected === 'codex' ? t('agents.clear.title') : t('agents.clearIntegration.title', { name: activeDefinition.name })}
          closeDisabled={busy} onClose={closeDialog} error={dialogError} onDismissError={() => setDialogError('')}
          actions={<>
            <button type="button" className="secondary-button" onClick={closeDialog} disabled={busy}>{t('common.cancel')}</button>
            <button type="button" className="danger-button"
              onClick={() => void (openDialog === 'default' ? resetConfigurationToDefault() : clearConfiguration())}
              disabled={busy || (openDialog === 'default' && !templatePreview)}>
              {busyAction === openDialog ? <LoaderCircle size={16} className="spin" /> : openDialog === 'clear' ? <Trash2 size={16} /> : null}
              {t(openDialog === 'default' ? 'agents.default.confirm' : selected === 'codex' ? 'agents.clear.confirm' : 'agents.clearIntegration.confirm')}
            </button>
          </>}>
          <p>{openDialog === 'default' ? t('agents.default.description', { name: activeDefinition.name }) : t(selected === 'codex' ? 'agents.clear.description' : 'agents.clearIntegration.description')}</p>
          {openDialog === 'default' && templatePreview ? <ul className="agent-template-files">{templatePreview.files.map((f) => <li key={f}><code>{f}</code></li>)}</ul> : null}
        </AgentAlertDialog>
      ) : null}

      {oauthLoginRequiredAction ? (
        <AgentAlertDialog titleId="agent-oauth-login-required-title" title={t('agents.oauthLoginRequired.title')}
          onClose={() => setOauthLoginRequiredAction(null)} actionsClassName={oauthLoginRequiredAction === 'launch' ? 'single-action' : ''}
          actions={<>
            <button type="button" className={oauthLoginRequiredAction === 'launch' ? 'primary-button' : 'secondary-button'}
              onClick={() => setOauthLoginRequiredAction(null)}>{t('agents.oauthLoginRequired.confirm')}</button>
            {oauthLoginRequiredAction !== 'launch' ? (
              <button type="button" className="primary-button" onClick={() => {
                setOauthLoginRequiredAction(null);
                setActiveSubpage('management');
                requestAnimationFrame(() => document.getElementById('agent-clear-integration')?.focus());
              }}>{t('agents.oauthLoginRequired.openManagement')}</button>
            ) : null}
          </>}>
          <p>{oauthLoginRequiredDescription}</p>
        </AgentAlertDialog>
      ) : null}
      {confirmationDialog}
    </section>
  );
}
