import { Switch } from '../components/Switch';
import { Checkbox } from '../components/Checkbox';
import {
  getCodexModelCatalogEditor,
  saveCodexModelCatalogEditor,
  cloneCodexModelConfiguration,
  codexContextSourceHint,
  codexMultiAgentVersionOptions,
  codexReasoningEfforts,
  hasCodexModelOrderChanged,
  moveCodexModel,
  orderCodexModelsBySlugs,
  sameCodexModelConfiguration,
  setCodexModelsVisibility,
  toggleCodexReasoningLevel,
  validateCodexModelConfiguration,
  type CodexCatalogEditorModel,
  type CodexCatalogEditorSnapshot,
  type CodexModelConfiguration,
  type CodexReasoningEffort,
} from '../services/codexModelCatalog';
import { MessageNotice } from '../appNotice';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { Check, ChevronDown, ChevronUp, LoaderCircle, RefreshCw, Search, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { Dialog } from '../components/Dialog';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Select } from '../components/Select';

type CodexModelCatalogDialogProps = {
  onClose: () => void;
  onSaved: () => void | Promise<void>;
};

const cloneModel = (model: CodexCatalogEditorModel): CodexCatalogEditorModel => ({
  ...model,
  configuration: cloneCodexModelConfiguration(model.configuration),
  defaults: cloneCodexModelConfiguration(model.defaults),
});

const cloneModels = (snapshot: CodexCatalogEditorSnapshot) => snapshot.models.map(cloneModel);

export function CodexModelCatalogDialog({ onClose, onSaved }: CodexModelCatalogDialogProps) {
  const { t } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [snapshot, setSnapshot] = useState<CodexCatalogEditorSnapshot | null>(null);
  const [models, setModels] = useState<CodexCatalogEditorModel[]>([]);
  const [selectedSlug, setSelectedSlug] = useState('');
  const [search, setSearch] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [defaultsRestored, setDefaultsRestored] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');

  const load = useCallback(async (restoreDefaults = false) => {
    setLoading(true);
    setError('');
    setNotice('');
    try {
      const next = await getCodexModelCatalogEditor();
      setSnapshot(next);
      setModels(cloneModels(next).map((model) => restoreDefaults
        ? { ...model, configuration: cloneCodexModelConfiguration(model.defaults) }
        : model));
      setDefaultsRestored(restoreDefaults);
      setSelectedSlug((current) => next.models.some((model) => model.slug === current)
        ? current
        : next.models[0]?.slug ?? '');
      return true;
    } catch (requestError) {
      setError(String(requestError));
      return false;
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const dirty = useMemo(() => {
    if (defaultsRestored) return true;
    if (!snapshot || snapshot.models.length !== models.length) return false;
    if (hasCodexModelOrderChanged(models, snapshot.models)) return true;
    return models.some((model) => {
      const saved = snapshot.models.find((candidate) => candidate.slug === model.slug);
      return !saved || !sameCodexModelConfiguration(model.configuration, saved.configuration);
    });
  }, [defaultsRestored, models, snapshot]);

  const filteredModels = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    if (!query) return models;
    return models.filter((model) => model.slug.toLocaleLowerCase().includes(query)
      || model.configuration.display_name.toLocaleLowerCase().includes(query));
  }, [models, search]);

  const activeModel = models.find((model) => model.slug === selectedSlug) ?? null;
  const activeCustomized = activeModel
    ? !sameCodexModelConfiguration(activeModel.configuration, activeModel.defaults)
    : false;

  const updateActive = (update: (configuration: CodexModelConfiguration) => CodexModelConfiguration) => {
    setModels((current) => current.map((model) => model.slug === selectedSlug
      ? { ...model, configuration: update(model.configuration) }
      : model));
    setError('');
    setNotice('');
  };

  const updateField = <Key extends keyof CodexModelConfiguration,>(
    field: Key,
    value: CodexModelConfiguration[Key],
  ) => updateActive((current) => ({ ...current, [field]: value }));

  const applyVisibility = (slugs: string[], visibility: 'list' | 'hide') => {
    setModels((current) => setCodexModelsVisibility(current, slugs, visibility));
    setError('');
    setNotice('');
  };

  const reorderModel = (slug: string, offset: number) => {
    const from = models.findIndex((model) => model.slug === slug);
    if (from < 0) return;
    const to = from + offset;
    if (to < 0 || to >= models.length) return;
    setModels((current) => moveCodexModel(current, from, to));
    setError('');
    setNotice('');
  };

  const canShowFiltered = filteredModels.some((model) => model.configuration.visibility !== 'list');
  const canHideFiltered = filteredModels.some((model) => model.configuration.visibility !== 'hide');

  const resetOrder = () => {
    if (!snapshot) return;
    setModels((current) => orderCodexModelsBySlugs(current, snapshot.defaultOrder ?? []));
    setError('');
    setNotice('');
  };

  const toggleReasoning = (
    effort: CodexReasoningEffort,
    enabled: boolean,
    defaults: CodexModelConfiguration['supported_reasoning_levels'],
  ) => updateActive((current) => toggleCodexReasoningLevel(current, effort, enabled, defaults));

  const toggleModality = (modality: 'text' | 'image', enabled: boolean) => updateActive((current) => ({
    ...current,
    input_modalities: (['text', 'image'] as const).filter((candidate) => candidate === modality
      ? enabled
      : current.input_modalities.includes(candidate)),
  }));

  const requestClose = async () => {
    if (saving) return;
    if (dirty && !await askConfirmation({
      title: t('agents.catalog.unsaved'),
      message: t('agents.catalog.discardHint'),
      confirmText: t('agents.catalog.discard'),
      cancelText: t('agents.catalog.keepEditing'),
      variant: 'danger',
    })) return;
    onClose();
  };

  const restoreAll = async () => {
    if (loading || saving) return;
    if (await load(true)) setNotice(t('agents.catalog.restored'));
  };

  const save = async () => {
    if (!snapshot || loading || saving) return;
    for (const model of models) {
      const validationKey = validateCodexModelConfiguration(model.configuration);
      if (validationKey) {
        setSelectedSlug(model.slug);
        setError(t(validationKey));
        setNotice('');
        return;
      }
    }
    setSaving(true);
    setError('');
    setNotice('');
    try {
      const result = await saveCodexModelCatalogEditor({
        request: {
          revision: snapshot.revision,
          models: models.map((model) => ({
            slug: model.slug,
            configuration: model.configuration,
          })),
        },
      });
      setSnapshot(result.snapshot);
      setModels(cloneModels(result.snapshot));
      setDefaultsRestored(false);
      if (result.synchronizationError) {
        setError(t('agents.catalog.syncFailed', { error: result.synchronizationError }));
      } else {
        setNotice(t('agents.catalog.saved'));
      }
      await onSaved();
    } catch (requestError) {
      const message = String(requestError);
      setError(message.includes('CODEX_MODEL_CATALOG_CHANGED')
        ? t('agents.catalog.changed')
        : message);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog className="config-dialog codex-catalog-dialog" backdropClassName="codex-catalog-backdrop" labelledBy="codex-catalog-title"
      onClose={() => void requestClose()} closeDisabled={saving} dismissOnBackdrop>
      <header className="config-dialog-heading codex-catalog-heading">
        <div>
          <h2 id="codex-catalog-title">{t('agents.catalog.title')}</h2>
          <p>{t('agents.catalog.subtitle')}</p>
        </div>
        <button type="button" className="icon-button quiet" onClick={() => void requestClose()} disabled={saving} aria-label={t('common.close')}>
          <X size={18} aria-hidden="true" />
        </button>
      </header>

      <div className="surface-section codex-catalog-body">
        <aside className="codex-catalog-sidebar">
          <div className="codex-catalog-search search-control" data-size="default">
            <Search size={15} aria-hidden />
            <input value={search} onChange={(event) => setSearch(event.currentTarget.value)} placeholder={t('agents.catalog.search')} />
          </div>
          <div className="codex-catalog-batch-actions">
            <button
              type="button"
              className="secondary-button tiny-button"
              onClick={() => applyVisibility(filteredModels.map((model) => model.slug), 'list')}
              disabled={loading || saving || !canShowFiltered}
            >
              {t('agents.catalog.showAll')}
            </button>
            <button
              type="button"
              className="secondary-button tiny-button"
              onClick={() => applyVisibility(filteredModels.map((model) => model.slug), 'hide')}
              disabled={loading || saving || !canHideFiltered}
            >
              {t('agents.catalog.hideAll')}
            </button>
          </div>
          <div className="codex-catalog-models" role="listbox" aria-label={t('agents.catalog.title')}>
            {loading ? (
              <div className="codex-catalog-state"><LoaderCircle size={18} className="spin" />{t('agents.catalog.loading')}</div>
            ) : filteredModels.length ? filteredModels.map((model) => {
              const customized = !sameCodexModelConfiguration(model.configuration, model.defaults);
              const index = models.findIndex((candidate) => candidate.slug === model.slug);
              const reorderable = !search.trim();
              const visible = model.configuration.visibility === 'list';
              return (
                <div className="codex-catalog-row" key={model.slug}>
                  <button
                    type="button"
                    role="option"
                    aria-selected={model.slug === selectedSlug}
                    className={`${model.slug === selectedSlug ? 'active' : ''}${visible ? '' : ' is-hidden'}`.trim()}
                    onClick={() => setSelectedSlug(model.slug)}
                  >
                    <div className="codex-catalog-model-row-top">
                      <strong>{model.configuration.display_name}</strong>
                      <span className="codex-catalog-model-toggle" onClick={(event) => event.stopPropagation()}>
                        <Switch
                          size="sm"
                          checked={visible}
                          aria-label={`${model.configuration.display_name}: ${t('agents.catalog.visible')}`}
                          onChange={(event) => applyVisibility([model.slug], event.currentTarget.checked ? 'list' : 'hide')}
                        />
                      </span>
                    </div>
                    <span>{model.slug}</span>
                    <small>
                      {model.hasOfficialTemplate ? t('agents.catalog.official') : t('agents.catalog.fallback')}
                      {customized ? ` · ${t('agents.catalog.customized')}` : ''}
                      {!visible ? ` · ${t('agents.catalog.hidden')}` : ''}
                    </small>
                  </button>
                  {reorderable ? (
                    <div className="codex-catalog-order">
                      <button
                        type="button"
                        aria-label={t('agents.catalog.moveUp')}
                        title={t('agents.catalog.moveUp')}
                        disabled={loading || saving || index <= 0}
                        onClick={() => reorderModel(model.slug, -1)}
                      >
                        <ChevronUp size={13} aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        aria-label={t('agents.catalog.moveDown')}
                        title={t('agents.catalog.moveDown')}
                        disabled={loading || saving || index < 0 || index >= models.length - 1}
                        onClick={() => reorderModel(model.slug, 1)}
                      >
                        <ChevronDown size={13} aria-hidden="true" />
                      </button>
                    </div>
                  ) : null}
                </div>
              );
            }) : <div className="codex-catalog-state">{t('agents.catalog.empty')}</div>}
          </div>
        </aside>

        <main className="codex-catalog-editor">
          {activeModel && !loading ? (
            <>
              <div className="codex-catalog-model-heading">
                <div>
                  <h3>{activeModel.slug}</h3>
                  <span className={activeCustomized ? 'customized' : ''}>
                    {activeModel.hasOfficialTemplate ? t('agents.catalog.official') : t('agents.catalog.fallback')}
                    {activeCustomized ? ` · ${t('agents.catalog.customized')}` : ''}
                  </span>
                </div>
              </div>

              <div className="codex-catalog-form">
                <label><span>{t('agents.catalog.displayName')}</span><input value={activeModel.configuration.display_name} onChange={(event) => updateField('display_name', event.currentTarget.value)} /></label>
                <label className="wide"><span>{t('agents.catalog.description')}</span><textarea value={activeModel.configuration.description ?? ''} onChange={(event) => updateField('description', event.currentTarget.value || null)} /></label>
                <label><span>{t('agents.catalog.context')}</span><input type="number" min="1" value={Number.isFinite(activeModel.configuration.context_window) ? activeModel.configuration.context_window : ''} onChange={(event) => updateField('context_window', event.currentTarget.value ? Number(event.currentTarget.value) : Number.NaN)} /></label>
                <label><span>{t('agents.catalog.maximum')}</span><input type="number" min="1" value={Number.isFinite(activeModel.configuration.max_context_window) ? activeModel.configuration.max_context_window : ''} onChange={(event) => updateField('max_context_window', event.currentTarget.value ? Number(event.currentTarget.value) : Number.NaN)} /></label>
                <label><span>{t('agents.catalog.percent')}</span><input type="number" min="1" max="100" value={Number.isFinite(activeModel.configuration.effective_context_window_percent) ? activeModel.configuration.effective_context_window_percent : ''} onChange={(event) => updateField('effective_context_window_percent', event.currentTarget.value ? Number(event.currentTarget.value) : Number.NaN)} /></label>
                <label><span>{t('agents.catalog.compact')}</span><input type="number" min="1" placeholder={t('agents.catalog.automatic')} value={activeModel.configuration.auto_compact_token_limit ?? ''} onChange={(event) => updateField('auto_compact_token_limit', event.currentTarget.value ? Number(event.currentTarget.value) : null)} /></label>

                <fieldset className="wide codex-catalog-choice-group surface-frame">
                  <legend>{t('agents.catalog.reasoning')}</legend>
                  <div className="codex-catalog-chips">
                    {codexReasoningEfforts.map((effort) => {
                      const checked = activeModel.configuration.supported_reasoning_levels.some((level) => level.effort === effort);
                      return <label key={effort} className={checked ? 'selected' : ''}><Checkbox checked={checked} onChange={(event) => toggleReasoning(effort, event.currentTarget.checked, activeModel.defaults.supported_reasoning_levels)} /><span>{checked ? <Check size={13} /> : null}{effort}</span></label>;
                    })}
                  </div>
                </fieldset>

                <label><span>{t('agents.catalog.defaultReasoning')}</span><Select value={activeModel.configuration.default_reasoning_level ?? ''} onChange={(event) => updateField('default_reasoning_level', (event.currentTarget.value || null) as CodexReasoningEffort | null)}><option value="">{t('agents.catalog.clientDefault')}</option>{activeModel.configuration.supported_reasoning_levels.map((level) => <option key={level.effort} value={level.effort}>{level.effort}</option>)}</Select></label>

                <div className="codex-catalog-field" role="group" aria-labelledby="codex-catalog-modalities-label">
                  <span id="codex-catalog-modalities-label">{t('agents.catalog.modalities')}</span>
                  <div className="codex-catalog-checkboxes">
                    {(['text', 'image'] as const).map((modality) => <label key={modality}><Checkbox checked={activeModel.configuration.input_modalities.includes(modality)} onChange={(event) => toggleModality(modality, event.currentTarget.checked)} />{t(`agents.catalog.${modality}`)}</label>)}
                  </div>
                </div>

                <label className="codex-catalog-option"><Switch checked={activeModel.configuration.visibility === 'list'} onChange={(event) => updateField('visibility', event.currentTarget.checked ? 'list' : 'hide')} /><span>{t('agents.catalog.visible')}</span></label>
                <label className="codex-catalog-option"><Checkbox checked={activeModel.configuration.supports_parallel_tool_calls} onChange={(event) => updateField('supports_parallel_tool_calls', event.currentTarget.checked)} /><span>{t('agents.catalog.parallel')}</span></label>
                <label className="codex-catalog-option"><Checkbox checked={activeModel.configuration.supports_search_tool} onChange={(event) => updateField('supports_search_tool', event.currentTarget.checked)} /><span>{t('agents.catalog.toolSearch')}</span></label>

                {activeModel.configuration.multi_agent_version !== undefined ? (
                  <label className="wide codex-catalog-multi-agent">
                    <span>{t('agents.catalog.multiAgent')}</span>
                    <Select value={activeModel.configuration.multi_agent_version ?? ''} onChange={(event) => updateField('multi_agent_version', event.currentTarget.value || null)} aria-describedby="codex-catalog-multi-agent-hint">
                      <option value="">{t('agents.catalog.clientDefault')}</option>
                      {codexMultiAgentVersionOptions(activeModel.configuration.multi_agent_version, snapshot?.models.find((model) => model.slug === activeModel.slug)?.configuration.multi_agent_version, activeModel.defaults.multi_agent_version).map((version) => <option key={version} value={version}>{version === 'disabled' ? t('agents.catalog.multiAgentDisabled') : version}</option>)}
                    </Select>
                    <small id="codex-catalog-multi-agent-hint">{t('agents.catalog.multiAgentHint')}</small>
                  </label>
                ) : null}

                <label className="wide"><span>{t('agents.catalog.systemPrompt')}</span><textarea className="codex-catalog-system-prompt" rows={12} spellCheck={false} value={activeModel.configuration.base_instructions} onChange={(event) => updateField('base_instructions', event.currentTarget.value)} aria-describedby="codex-catalog-prompt-hint" /><small id="codex-catalog-prompt-hint">{t('agents.catalog.systemPromptHint')}</small></label>
              </div>
              <p className="codex-catalog-hint" role="note">{t(codexContextSourceHint(activeModel))}</p>
              <p className="codex-catalog-hint">{t('agents.catalog.toolSearchHint')}</p>
              <p className="codex-catalog-hint">{t('agents.catalog.capabilityHint')}</p>
            </>
          ) : !loading ? <div className="codex-catalog-state">{t('agents.catalog.empty')}</div> : null}
        </main>
      </div>

      <footer className="codex-catalog-footer">
        <div className="codex-catalog-footer-sidebar">
          <button type="button" className="secondary-button codex-catalog-reload" onClick={() => void load()} disabled={loading || saving || dirty}>
            <RefreshCw size={15} className={loading ? 'spin' : ''} />
            {t('agents.catalog.reload')}
          </button>
          <button type="button" className="secondary-button codex-catalog-reset-order" onClick={resetOrder} disabled={loading || saving || !snapshot}>
            {t('agents.catalog.resetOrder')}
          </button>
        </div>
        <div className="codex-catalog-footer-hint">
          {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
          <MessageNotice tone="success" message={!error ? notice : null} onDismiss={() => setNotice('')} />
          <span>{dirty ? t('agents.catalog.unsaved') : t('agents.catalog.saveHint')}</span>
        </div>
        <div className="codex-catalog-footer-actions">
          <button type="button" className="secondary-button" onClick={() => void restoreAll()} disabled={loading || saving}>
            {t('agents.catalog.resetAll')}
          </button>
          <button type="button" className="secondary-button" onClick={() => void requestClose()} disabled={saving}>{t('common.cancel')}</button>
          <button type="button" className="primary-button" onClick={() => void save()} disabled={!snapshot || !dirty || loading || saving}>
            {saving ? <LoaderCircle size={16} className="spin" /> : null}{saving ? t('common.saving') : t('common.save')}
          </button>
        </div>
      </footer>

      {confirmationDialog}
    </Dialog>
  );
}
