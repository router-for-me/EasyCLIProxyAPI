import { useCallback, useEffect, useMemo, useState } from 'react';
import { LoaderCircle, RefreshCw, RotateCcw, X } from 'lucide-react';
import { Dialog } from '../components/Dialog';
import { SystemPromptField } from './SystemPromptField';
import { Checkbox } from '../components/Checkbox';
import { Select } from '../components/Select';
import { Switch } from '../components/Switch';
import { MessageNotice } from '../appNotice';
import { useConfirmation } from '../components/ConfirmationDialog';
import { useI18n } from '../i18n';
import type { AgentClientId } from '../services/agents';
import {
  getAgentSystemPromptEditor,
  saveAgentSystemPromptEditor,
  type AgentSystemPromptEditorModel,
  type AgentSystemPromptEditorSnapshot,
  type PromptRewriteMode,
} from '../services/agentSystemPrompts';

const DEFAULT_TARGET_ID = '';
const modelTarget = (id: string) => `model:${id}`;
const REWRITE_MODES: readonly PromptRewriteMode[] = ['replace', 'prepend', 'append'];

type DraftState = {
  overridesEnabled: boolean | null;
  defaultCustomized: boolean;
  defaultPrompt: string;
  defaultMode: PromptRewriteMode;
  defaultPreserveDynamicContext: boolean;
  models: AgentSystemPromptEditorModel[];
};

const supportsOverrideSwitch = (client: AgentClientId) => client === 'claude-code' || client === 'claude-desktop';
const hasUncapturedClaudePrompt = (s: AgentSystemPromptEditorSnapshot) =>
  s.defaultSource === 'template' && supportsOverrideSwitch(s.client);
const resetPrompt = (s: AgentSystemPromptEditorSnapshot) => (hasUncapturedClaudePrompt(s) ? '' : s.builtinDefaultPrompt);

function snapshotToDraft(s: AgentSystemPromptEditorSnapshot): DraftState {
  const uncaptured = hasUncapturedClaudePrompt(s);
  const defaultPrompt = uncaptured && !s.defaultCustomized ? '' : s.defaultPrompt;
  return {
    overridesEnabled: s.overridesEnabled ?? null,
    defaultCustomized: s.defaultCustomized,
    defaultPrompt,
    defaultMode: s.defaultMode,
    defaultPreserveDynamicContext: s.defaultPreserveDynamicContext,
    models: s.models.map((item) => uncaptured ? { ...item, prompt: item.customized ? item.prompt : defaultPrompt, defaultPrompt } : { ...item }),
  };
}

const draftKeepsOverrides = (draft: DraftState | null) =>
  Boolean(draft && draft.overridesEnabled !== false && (
    (draft.defaultCustomized && draft.defaultPrompt.trim())
    || draft.models.some((m) => m.customized && m.prompt.trim())
  ));

const sameRule = (
  a: { customized: boolean; prompt: string; mode: PromptRewriteMode; preserveDynamicContext: boolean },
  b: { customized: boolean; prompt: string; mode: PromptRewriteMode; preserveDynamicContext: boolean },
) => a.customized === b.customized && (!a.customized || (
  a.prompt === b.prompt && a.mode === b.mode && a.preserveDynamicContext === b.preserveDynamicContext
));

function sameDraftAndSnapshot(draft: DraftState | null, snapshot: AgentSystemPromptEditorSnapshot | null): boolean {
  if (!draft || !snapshot) return true;
  if (draft.overridesEnabled !== (snapshot.overridesEnabled ?? null)) return false;
  if (!sameRule(
    { customized: draft.defaultCustomized, prompt: draft.defaultPrompt, mode: draft.defaultMode, preserveDynamicContext: draft.defaultPreserveDynamicContext },
    { customized: snapshot.defaultCustomized, prompt: snapshot.defaultPrompt, mode: snapshot.defaultMode, preserveDynamicContext: snapshot.defaultPreserveDynamicContext },
  )) return false;
  if (draft.models.length !== snapshot.models.length) return false;
  const byId = new Map(snapshot.models.map((m) => [m.id, m]));
  return draft.models.every((m) => { const s = byId.get(m.id); return Boolean(s && sameRule(m, s)); });
}

const syncInheritedModels = (models: AgentSystemPromptEditorModel[], defaultPrompt: string) =>
  models.map((item) => item.customized ? { ...item, defaultPrompt } : { ...item, prompt: defaultPrompt, defaultPrompt });

export function AgentSystemPromptDialog({ client, clientName, onClose, onSaved }: {
  client: AgentClientId; clientName: string; onClose: () => void; onSaved: () => void | Promise<void>;
}) {
  const { t } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [snapshot, setSnapshot] = useState<AgentSystemPromptEditorSnapshot | null>(null);
  const [draft, setDraft] = useState<DraftState | null>(null);
  const [selectedTarget, setSelectedTarget] = useState(DEFAULT_TARGET_ID);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');

  const clearFeedback = () => { setError(''); setNotice(''); };

  const load = useCallback(async () => {
    setLoading(true);
    clearFeedback();
    try {
      const next = await getAgentSystemPromptEditor(client);
      setSnapshot(next);
      setDraft(snapshotToDraft(next));
      setSelectedTarget((cur) => (cur === DEFAULT_TARGET_ID || next.models.some((m) => modelTarget(m.id) === cur) ? cur : DEFAULT_TARGET_ID));
    } catch (requestError) {
      setSnapshot(null);
      setDraft(null);
      setError(String(requestError));
    } finally {
      setLoading(false);
    }
  }, [client]);

  useEffect(() => { void load(); }, [load]);

  const dirty = useMemo(() => !sameDraftAndSnapshot(draft, snapshot), [draft, snapshot]);
  const isDefaultSelected = selectedTarget === DEFAULT_TARGET_ID;
  const activeModel = useMemo(
    () => (isDefaultSelected || !draft ? null : draft.models.find((m) => modelTarget(m.id) === selectedTarget) ?? null),
    [draft, isDefaultSelected, selectedTarget],
  );
  const uncapturedClaude = snapshot !== null && hasUncapturedClaudePrompt(snapshot);
  const supportsSwitch = supportsOverrideSwitch(client);

  const updateDefault = (patch: Partial<Pick<DraftState, 'defaultPrompt' | 'defaultMode' | 'defaultPreserveDynamicContext'>>) => {
    if (!snapshot) return;
    setDraft((prev) => {
      if (!prev) return prev;
      const changingPrompt = patch.defaultPrompt !== undefined;
      if (!changingPrompt && uncapturedClaude && !prev.defaultPrompt.trim()) return prev;
      const defaultPrompt = patch.defaultPrompt ?? prev.defaultPrompt;
      const defaultMode = patch.defaultMode ?? prev.defaultMode;
      const defaultPreserveDynamicContext = patch.defaultPreserveDynamicContext ?? prev.defaultPreserveDynamicContext;
      const customized = uncapturedClaude
        ? (changingPrompt ? defaultPrompt !== '' || snapshot.defaultCustomized : true)
        : defaultPrompt !== snapshot.builtinDefaultPrompt || defaultMode !== 'replace' || !defaultPreserveDynamicContext;
      return {
        ...prev,
        defaultCustomized: customized,
        defaultPrompt,
        defaultMode: changingPrompt && !customized ? 'replace' : defaultMode,
        defaultPreserveDynamicContext: changingPrompt && !customized ? true : defaultPreserveDynamicContext,
        models: changingPrompt ? syncInheritedModels(prev.models, defaultPrompt) : prev.models,
      };
    });
    clearFeedback();
  };

  const updateActiveModel = (updater: (current: AgentSystemPromptEditorModel) => AgentSystemPromptEditorModel) => {
    setDraft((prev) => prev && { ...prev, models: prev.models.map((item) => (modelTarget(item.id) === selectedTarget ? updater(item) : item)) });
    clearFeedback();
  };

  const resetTargets = (all: boolean) => {
    if (!snapshot || !draft) return;
    const restored = resetPrompt(snapshot);
    if (all || isDefaultSelected) {
      setDraft((prev) => prev && {
        ...prev,
        defaultCustomized: false,
        defaultPrompt: restored,
        defaultMode: 'replace',
        defaultPreserveDynamicContext: true,
        models: all
          ? prev.models.map((item) => ({ ...item, customized: false, prompt: restored, defaultPrompt: restored, mode: 'replace', preserveDynamicContext: true }))
          : syncInheritedModels(prev.models, restored),
      });
    } else if (activeModel) {
      updateActiveModel((item) => ({
        ...item, customized: false, prompt: draft.defaultPrompt, defaultPrompt: draft.defaultPrompt, mode: 'replace', preserveDynamicContext: true,
      }));
    }
    setError('');
    setNotice(t('agents.catalog.restored'));
  };

  const requestClose = async () => {
    if (saving) return;
    if (dirty) {
      const confirmed = await askConfirmation({
        title: t('agents.catalog.unsaved'),
        message: t('agents.systemPrompt.discardHint'),
        confirmText: t('agents.catalog.discard'),
        cancelText: t('agents.catalog.keepEditing'),
        variant: 'danger',
      });
      if (!confirmed) return;
    }
    onClose();
  };

  const save = async () => {
    if (!draft || !snapshot || saving) return;
    const invalidTarget = draft.defaultCustomized && !draft.defaultPrompt.trim()
      ? DEFAULT_TARGET_ID
      : (() => { const m = draft.models.find((item) => item.customized && !item.prompt.trim()); return m ? modelTarget(m.id) : null; })();
    if (invalidTarget !== null) {
      setNotice('');
      setError(t('agents.systemPrompt.emptyError'));
      setSelectedTarget(invalidTarget);
      return;
    }
    setSaving(true);
    clearFeedback();
    try {
      const next = await saveAgentSystemPromptEditor({
        client,
        ...(supportsSwitch && { overridesEnabled: draft.overridesEnabled }),
        defaultCustomized: draft.defaultCustomized,
        defaultPrompt: draft.defaultPrompt,
        defaultMode: draft.defaultMode,
        defaultPreserveDynamicContext: draft.defaultPreserveDynamicContext,
        models: draft.models.map(({ id, customized, prompt, mode, preserveDynamicContext }) => ({ id, customized, prompt, mode, preserveDynamicContext })),
      });
      setSnapshot(next);
      setDraft(snapshotToDraft(next));
      setNotice(t('agents.systemPrompt.saved'));
      await onSaved();
    } catch (requestError) {
      setError(String(requestError));
    } finally {
      setSaving(false);
    }
  };

  const sourceLabelKey = snapshot?.defaultSource === 'installed' ? 'agents.systemPrompt.source.installed'
    : snapshot?.defaultSource === 'observed' ? 'agents.systemPrompt.source.observed'
    : uncapturedClaude ? 'agents.systemPrompt.source.uncaptured' : 'agents.systemPrompt.source.template';
  const currentCustomized = isDefaultSelected ? Boolean(draft?.defaultCustomized) : Boolean(activeModel?.customized);
  const hasClaudeDefaultOverride = supportsSwitch && Boolean(draft?.defaultCustomized && draft.defaultPrompt.trim());
  const inheritsClaudeOverride = hasClaudeDefaultOverride && !isDefaultSelected && !currentCustomized;
  const currentMode: PromptRewriteMode = isDefaultSelected || inheritsClaudeOverride ? (draft?.defaultMode ?? 'replace') : (activeModel?.mode ?? 'replace');
  const currentPreserveDynamic = isDefaultSelected || inheritsClaudeOverride ? (draft?.defaultPreserveDynamicContext ?? true) : (activeModel?.preserveDynamicContext ?? true);
  const currentPromptValue = isDefaultSelected ? (draft?.defaultPrompt ?? '') : (activeModel?.prompt ?? '');
  const hasSavedModelOverride = Boolean(snapshot?.models.find((item) => modelTarget(item.id) === selectedTarget)?.customized);
  const hasSavedRules = Boolean(snapshot?.defaultCustomized || snapshot?.models.some((item) => item.customized));
  const savedSwitchOn = snapshot?.overridesEnabled ?? hasSavedRules;
  const switchOn = draft?.overridesEnabled ?? draftKeepsOverrides(draft);
  const hasSavedOverride = Boolean(snapshot?.defaultCustomized || hasSavedModelOverride);
  const showRewriteOptions = !uncapturedClaude || Boolean(currentPromptValue.trim());
  const showBlankHint = uncapturedClaude && !currentCustomized && !inheritsClaudeOverride;
  const hasAnyCustomization = Boolean(draft?.defaultCustomized || draft?.models.some((item) => item.customized));
  const scopeHint = t(isDefaultSelected ? 'agents.systemPrompt.defaultScopeHint'
    : currentCustomized ? 'agents.systemPrompt.modelScopeHint'
    : hasClaudeDefaultOverride ? 'agents.systemPrompt.inheritedOverride' : 'agents.systemPrompt.inherited');
  const invalid = error === t('agents.systemPrompt.emptyError') && !currentPromptValue.trim();

  const updateCurrentPrompt = (value: string) => {
    if (!draft) return;
    if (isDefaultSelected) { updateDefault({ defaultPrompt: value }); return; }
    if (!activeModel) return;
    updateActiveModel((item) => {
      const customized = uncapturedClaude && value === '' && draft.defaultPrompt === ''
        ? hasSavedModelOverride
        : value !== draft.defaultPrompt || item.mode !== 'replace' || !item.preserveDynamicContext;
      return {
        ...item, customized, prompt: value,
        mode: supportsSwitch ? (customized ? currentMode : 'replace') : item.mode,
        preserveDynamicContext: supportsSwitch ? (customized ? currentPreserveDynamic : true) : item.preserveDynamicContext,
      };
    });
  };

  const footerNoteKey = snapshot?.coreTlsEnabled
    ? (supportsSwitch ? 'agents.systemPrompt.claudeTlsNotice' : 'agents.systemPrompt.tlsBlockedNotice')
    : snapshot?.proxyActive ? 'agents.systemPrompt.proxyActiveNotice'
    : supportsSwitch && snapshot ? (!savedSwitchOn && hasSavedRules ? 'agents.systemPrompt.overridesPaused' : 'agents.systemPrompt.proxyInactiveNotice')
    : null;

  return (
    <Dialog className="config-dialog agent-prompt-dialog" backdropClassName="codex-catalog-backdrop"
      labelledBy="agent-system-prompt-title" onClose={() => void requestClose()} closeDisabled={saving} dismissOnBackdrop>
      <header className="config-dialog-heading agent-prompt-heading">
        <div>
          <h2 id="agent-system-prompt-title">{t('agents.systemPrompt.title', { name: clientName })}</h2>
          {uncapturedClaude ? <p>{t('agents.systemPrompt.subtitle.uncaptured', { name: clientName })}</p> : null}
        </div>
        <button type="button" className="icon-button quiet" onClick={() => void requestClose()} disabled={saving} aria-label={t('common.close')}>
          <X size={18} aria-hidden="true" />
        </button>
      </header>

      <div className="agent-prompt-body">
        {loading ? (
          <div className="codex-catalog-state" role="status">
            <LoaderCircle size={18} className="spin" aria-hidden="true" />{t('agents.catalog.loading')}
          </div>
        ) : draft && snapshot ? (
          <>
            <div className="agent-prompt-scope surface-section">
              <div className="agent-prompt-select">
                <label htmlFor="agent-prompt-scope">{t('agents.systemPrompt.scope')}</label>
                <Select id="agent-prompt-scope" value={selectedTarget} disabled={saving} aria-describedby="agent-prompt-scope-hint"
                  onChange={(e) => { setSelectedTarget(e.currentTarget.value); if (error === t('agents.systemPrompt.emptyError')) setError(''); }}>
                  <option value={DEFAULT_TARGET_ID}>{t('agents.systemPrompt.defaultTarget')}</option>
                  {draft.models.length ? (
                    <optgroup label={t('agents.systemPrompt.modelsHeader')}>
                      {draft.models.map((m) => (
                        <option key={m.id} value={modelTarget(m.id)}>{m.id}{m.customized ? ` · ${t('agents.catalog.customized')}` : ''}</option>
                      ))}
                    </optgroup>
                  ) : null}
                </Select>
              </div>
              {supportsSwitch ? (
                <Switch label={t('agents.systemPrompt.overridesEnabled')} checked={switchOn} disabled={saving}
                  aria-describedby="agent-prompt-switch-hint" onChange={(e) => {
                    const overridesEnabled = e.currentTarget.checked;
                    setDraft((prev) => prev && { ...prev, overridesEnabled });
                    clearFeedback();
                  }} />
              ) : null}
              <small id="agent-prompt-scope-hint">
                <span>{scopeHint}</span>
                {isDefaultSelected && !currentCustomized ? ` · ${t(sourceLabelKey)}` : ''}
                {uncapturedClaude && !hasSavedOverride ? <span className="agent-prompt-inline-status">{t('agents.systemPrompt.overrideInactive')}</span> : null}
              </small>
              {supportsSwitch ? <small id="agent-prompt-switch-hint">{t('agents.systemPrompt.overridesEnabledHint')}</small> : null}
            </div>

            <SystemPromptField value={currentPromptValue} disabled={saving} invalid={invalid}
              hint={t(showBlankHint ? 'agents.systemPrompt.fieldHintUncaptured' : 'agents.systemPrompt.resetHint')}
              onChange={updateCurrentPrompt} />

            {showRewriteOptions ? (
              <div className="agent-prompt-options surface-section">
                <div className="agent-prompt-select">
                  <label htmlFor="agent-prompt-mode">{t('agents.systemPrompt.mode')}</label>
                  <Select id="agent-prompt-mode" value={currentMode} disabled={saving} onChange={(e) => {
                    const mode = e.currentTarget.value as PromptRewriteMode;
                    if (isDefaultSelected) updateDefault({ defaultMode: mode });
                    else if (activeModel) updateActiveModel((item) => ({ ...item, customized: true, mode, preserveDynamicContext: currentPreserveDynamic }));
                  }}>
                    {REWRITE_MODES.map((m) => <option key={m} value={m}>{t(`agents.systemPrompt.mode.${m}`)}</option>)}
                  </Select>
                </div>
                {currentMode === 'replace' ? (
                  <label className="agent-prompt-context">
                    <Checkbox checked={currentPreserveDynamic} disabled={saving} onChange={(e) => {
                      const preserveDynamicContext = e.currentTarget.checked;
                      if (isDefaultSelected) updateDefault({ defaultPreserveDynamicContext: preserveDynamicContext });
                      else if (activeModel) updateActiveModel((item) => ({ ...item, customized: true, mode: currentMode, preserveDynamicContext }));
                    }} />
                    <span>{t('agents.systemPrompt.preserveDynamic')}</span>
                  </label>
                ) : null}
              </div>
            ) : null}

            <div className="agent-prompt-tools">
              <button type="button" className="secondary-button" onClick={() => resetTargets(false)} disabled={saving || !currentCustomized}>
                <RotateCcw size={14} aria-hidden="true" />
                {t(isDefaultSelected ? 'agents.systemPrompt.resetDefault' : 'agents.systemPrompt.resetModel')}
              </button>
              <button type="button" className="secondary-button" onClick={() => resetTargets(true)} disabled={saving || !hasAnyCustomization}>
                {t('agents.systemPrompt.resetAll')}
              </button>
            </div>
          </>
        ) : null}
      </div>

      <footer className="agent-prompt-footer">
        <div className="agent-prompt-status">
          {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
          <MessageNotice tone="success" message={!error ? notice : null} onDismiss={() => setNotice('')} />
          {footerNoteKey ? <div role="note">{t(footerNoteKey)}</div> : null}
          {supportsSwitch && savedSwitchOn !== switchOn ? (
            <div role="status">{t(savedSwitchOn ? 'agents.systemPrompt.pendingPause' : 'agents.systemPrompt.pendingEnable')}</div>
          ) : null}
          {dirty ? <div role="status">{t('agents.catalog.unsaved')}</div> : null}
        </div>
        <div className="agent-prompt-footer-row">
          <div className="agent-prompt-tools">
            <button type="button" className="secondary-button" onClick={() => void load()} disabled={loading || saving || dirty}>
              <RefreshCw size={15} aria-hidden="true" />{t('agents.catalog.reload')}
            </button>
          </div>
          <div className="agent-prompt-actions">
            <button type="button" className="secondary-button" onClick={() => void requestClose()} disabled={saving}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={() => void save()}
              disabled={!snapshot || !dirty || loading || saving || (snapshot.coreTlsEnabled && draftKeepsOverrides(draft))}>
              {saving ? <LoaderCircle size={16} className="spin" aria-hidden="true" /> : null}
              {saving ? t('common.saving') : t('common.save')}
            </button>
          </div>
        </div>
      </footer>
      {confirmationDialog}
    </Dialog>
  );
}
