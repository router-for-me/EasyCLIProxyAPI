import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { ChevronDown, ChevronUp, LoaderCircle, RefreshCw } from 'lucide-react';
import { Checkbox } from '../components/Checkbox';
import { SearchInput } from '../components/SearchInput';
import { Select } from '../components/Select';
import { Switch } from '../components/Switch';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import {
  cloneCodexModelConfiguration, codexContextSourceHint, codexMultiAgentVersionOptions, codexReasoningEfforts,
  getCodexModelCatalogEditor, hasCodexModelOrderChanged, moveCodexModel, orderCodexModelsBySlugs,
  sameCodexModelConfiguration, saveCodexModelCatalogEditor, setCodexModelsVisibility, toggleCodexReasoningLevel,
  validateCodexModelConfiguration,
  type CodexCatalogEditorModel, type CodexCatalogEditorSnapshot, type CodexModelConfiguration, type CodexReasoningEffort,
} from '../services/codexModelCatalog';
import { CatalogChoiceChips, CatalogDialogShell, useCatalogDiscardGuard, useDialogStatus } from './CodexCatalogShared';

type CodexModelCatalogDialogProps = { onClose: () => void; onSaved: () => void | Promise<void> };
const cloneModels = (s: CodexCatalogEditorSnapshot): CodexCatalogEditorModel[] =>
  s.models.map((m) => ({ ...m, configuration: cloneCodexModelConfiguration(m.configuration), defaults: cloneCodexModelConfiguration(m.defaults) }));
const NUMBER_FIELDS: ReadonlyArray<[key: 'context_window' | 'max_context_window' | 'effective_context_window_percent' | 'auto_compact_token_limit', label: MessageKey, max?: number, nullable?: boolean]> = [
  ['context_window', 'agents.catalog.context'], ['max_context_window', 'agents.catalog.maximum'],
  ['effective_context_window_percent', 'agents.catalog.percent', 100], ['auto_compact_token_limit', 'agents.catalog.compact', undefined, true],
];
const BOOL_OPTIONS: ReadonlyArray<['supports_parallel_tool_calls' | 'supports_search_tool', MessageKey]> = [
  ['supports_parallel_tool_calls', 'agents.catalog.parallel'], ['supports_search_tool', 'agents.catalog.toolSearch'],
];

const CodexCatalogRow = memo(function CodexCatalogRow({
  model, selected, index, total, reorderable, disabled, onSelect, onToggleVisible, onReorder,
}: {
  model: CodexCatalogEditorModel; selected: boolean; index: number; total: number; reorderable: boolean; disabled: boolean;
  onSelect: (slug: string) => void; onToggleVisible: (slug: string, visible: boolean) => void; onReorder: (slug: string, offset: number) => void;
}) {
  const { t } = useI18n();
  const visible = model.configuration.visibility === 'list';
  const customized = !sameCodexModelConfiguration(model.configuration, model.defaults);
  return (
    <div className="codex-catalog-row">
      <button type="button" role="option" aria-selected={selected} className={`${selected ? 'active' : ''}${visible ? '' : ' is-hidden'}`.trim()} onClick={() => onSelect(model.slug)}>
        <div className="codex-catalog-model-row-top">
          <strong>{model.configuration.display_name}</strong>
          <span className="codex-catalog-model-toggle" onClick={(e) => e.stopPropagation()}>
            <Switch size="sm" checked={visible} aria-label={`${model.configuration.display_name}: ${t('agents.catalog.visible')}`} onChange={(e) => onToggleVisible(model.slug, e.currentTarget.checked)} />
          </span>
        </div>
        <span>{model.slug}</span>
        <small>{t(model.hasOfficialTemplate ? 'agents.catalog.official' : 'agents.catalog.fallback')}{customized ? ` · ${t('agents.catalog.customized')}` : ''}{!visible ? ` · ${t('agents.catalog.hidden')}` : ''}</small>
      </button>
      {reorderable ? (
        <div className="codex-catalog-order">
          {([[-1, 'agents.catalog.moveUp', ChevronUp, index <= 0], [1, 'agents.catalog.moveDown', ChevronDown, index < 0 || index >= total - 1]] as const).map(([offset, key, Icon, blocked]) => (
            <button key={offset} type="button" aria-label={t(key)} title={t(key)} disabled={disabled || blocked} onClick={() => onReorder(model.slug, offset)}><Icon size={13} aria-hidden="true" /></button>
          ))}
        </div>
      ) : null}
    </div>
  );
});

export function CodexModelCatalogDialog({ onClose, onSaved }: CodexModelCatalogDialogProps) {
  const { t } = useI18n();
  const status = useDialogStatus();
  const { loading, saving, setLoading, setSaving, setError, setNotice, clear } = status;
  const [snapshot, setSnapshot] = useState<CodexCatalogEditorSnapshot | null>(null);
  const [models, setModels] = useState<CodexCatalogEditorModel[]>([]);
  const [selectedSlug, setSelectedSlug] = useState('');
  const [search, setSearch] = useState('');
  const [defaultsRestored, setDefaultsRestored] = useState(false);

  const load = useCallback(async (restoreDefaults = false) => {
    setLoading(true); clear();
    try {
      const next = await getCodexModelCatalogEditor();
      setSnapshot(next);
      setModels(cloneModels(next).map((m) => (restoreDefaults ? { ...m, configuration: cloneCodexModelConfiguration(m.defaults) } : m)));
      setDefaultsRestored(restoreDefaults);
      setSelectedSlug((cur) => (next.models.some((m) => m.slug === cur) ? cur : next.models[0]?.slug ?? ''));
      return true;
    } catch (err) { setError(String(err)); return false; } finally { setLoading(false); }
  }, [clear, setError, setLoading]);
  useEffect(() => { void load(); }, [load]);

  const savedBySlug = useMemo(() => new Map(snapshot?.models.map((m) => [m.slug, m])), [snapshot]);
  const indexBySlug = useMemo(() => new Map(models.map((m, i) => [m.slug, i])), [models]);
  const dirty = useMemo(() => defaultsRestored || Boolean(snapshot && snapshot.models.length === models.length && (
    hasCodexModelOrderChanged(models, snapshot.models)
    || models.some((m) => { const s = savedBySlug.get(m.slug); return !s || !sameCodexModelConfiguration(m.configuration, s.configuration); })
  )), [defaultsRestored, models, savedBySlug, snapshot]);

  const { requestClose, confirmationDialog } = useCatalogDiscardGuard(dirty, saving, onClose);
  const filteredModels = useMemo(() => {
    const q = search.trim().toLocaleLowerCase();
    return q ? models.filter((m) => m.slug.toLocaleLowerCase().includes(q) || m.configuration.display_name.toLocaleLowerCase().includes(q)) : models;
  }, [models, search]);

  const activeModel = useMemo(() => models.find((m) => m.slug === selectedSlug) ?? null, [models, selectedSlug]);
  const activeCustomized = activeModel ? !sameCodexModelConfiguration(activeModel.configuration, activeModel.defaults) : false;
  const activeEfforts = useMemo(() => activeModel?.configuration.supported_reasoning_levels.map((l) => l.effort) ?? [], [activeModel]);

  const updateActive = useCallback((fn: (c: CodexModelConfiguration) => CodexModelConfiguration) => {
    setModels((cur) => cur.map((m) => (m.slug === selectedSlug ? { ...m, configuration: fn(m.configuration) } : m)));
    clear();
  }, [clear, selectedSlug]);
  const updateField = <K extends keyof CodexModelConfiguration>(field: K, value: CodexModelConfiguration[K]) => updateActive((c) => ({ ...c, [field]: value }));
  const applyVisibility = useCallback((slugs: string[], vis: 'list' | 'hide') => { setModels((c) => setCodexModelsVisibility(c, slugs, vis)); clear(); }, [clear]);
  const handleToggleRowVisible = useCallback((slug: string, visible: boolean) => applyVisibility([slug], visible ? 'list' : 'hide'), [applyVisibility]);
  const reorderModel = useCallback((slug: string, offset: number) => {
    setModels((c) => { const from = c.findIndex((m) => m.slug === slug); return from < 0 ? c : moveCodexModel(c, from, from + offset); });
    clear();
  }, [clear]);

  const save = async () => {
    if (!snapshot || loading || saving) return;
    for (const model of models) {
      const invalid = validateCodexModelConfiguration(model.configuration);
      if (invalid) { setSelectedSlug(model.slug); setError(t(invalid)); setNotice(''); return; }
    }
    setSaving(true); clear();
    try {
      const res = await saveCodexModelCatalogEditor({ request: { revision: snapshot.revision, models: models.map(({ slug, configuration }) => ({ slug, configuration })) } });
      setSnapshot(res.snapshot); setModels(cloneModels(res.snapshot)); setDefaultsRestored(false);
      if (res.synchronizationError) setError(t('agents.catalog.syncFailed', { error: res.synchronizationError })); else setNotice(t('agents.catalog.saved'));
      await onSaved();
    } catch (err) { const msg = String(err); setError(msg.includes('CODEX_MODEL_CATALOG_CHANGED') ? t('agents.catalog.changed') : msg); }
    finally { setSaving(false); }
  };

  const cfg = activeModel?.configuration;
  return (
    <CatalogDialogShell
      titleId="codex-catalog-title" title={t('agents.catalog.title')} subtitle={t('agents.catalog.subtitle')} status={status}
      onRequestClose={() => void requestClose()} hint={t(dirty ? 'agents.catalog.unsaved' : 'agents.catalog.saveHint')}
      footerHintClassName="codex-catalog-footer-hint" footerActionsClassName="codex-catalog-footer-actions"
      saveDisabled={!snapshot || !dirty || loading || saving} onSave={() => void save()} confirmationDialog={confirmationDialog}
      footerLeft={
        <div className="codex-catalog-footer-sidebar">
          <button type="button" className="secondary-button codex-catalog-reload" onClick={() => void load()} disabled={loading || saving || dirty}><RefreshCw size={15} className={loading ? 'spin' : ''} />{t('agents.catalog.reload')}</button>
          <button type="button" className="secondary-button codex-catalog-reset-order" onClick={() => { if (!snapshot) return; setModels((c) => orderCodexModelsBySlugs(c, snapshot.defaultOrder ?? [])); clear(); }} disabled={loading || saving || !snapshot}>{t('agents.catalog.resetOrder')}</button>
        </div>
      }
      footerExtraActions={<button type="button" className="secondary-button" onClick={async () => { if (!loading && !saving && await load(true)) setNotice(t('agents.catalog.restored')); }} disabled={loading || saving}>{t('agents.catalog.resetAll')}</button>}
      sidebar={
        <>
          <SearchInput containerClassName="codex-catalog-search" size="default" value={search} onChange={setSearch} placeholder={t('agents.catalog.search')} />
          <div className="codex-catalog-batch-actions">
            {([['list', 'agents.catalog.showAll'], ['hide', 'agents.catalog.hideAll']] as const).map(([vis, key]) => (
              <button key={vis} type="button" className="secondary-button tiny-button" disabled={loading || saving || !filteredModels.some((m) => m.configuration.visibility !== vis)}
                onClick={() => applyVisibility(filteredModels.map((m) => m.slug), vis)}>{t(key)}</button>
            ))}
          </div>
          <div className="codex-catalog-models" role="listbox" aria-label={t('agents.catalog.title')}>
            {loading ? <div className="codex-catalog-state"><LoaderCircle size={18} className="spin" />{t('agents.catalog.loading')}</div>
              : filteredModels.length ? filteredModels.map((model) => (
                <CodexCatalogRow key={model.slug} model={model} selected={model.slug === selectedSlug} index={indexBySlug.get(model.slug) ?? -1} total={models.length}
                  reorderable={!search.trim()} disabled={loading || saving} onSelect={setSelectedSlug} onToggleVisible={handleToggleRowVisible} onReorder={reorderModel} />
              )) : <div className="codex-catalog-state">{t('agents.catalog.empty')}</div>}
          </div>
        </>
      }
      editor={activeModel && cfg && !loading ? (
        <>
          <div className="codex-catalog-model-heading"><div><h3>{activeModel.slug}</h3><span className={activeCustomized ? 'customized' : ''}>{t(activeModel.hasOfficialTemplate ? 'agents.catalog.official' : 'agents.catalog.fallback')}{activeCustomized ? ` · ${t('agents.catalog.customized')}` : ''}</span></div></div>
          <div className="codex-catalog-form">
            <label><span>{t('agents.catalog.displayName')}</span><input value={cfg.display_name} onChange={(e) => updateField('display_name', e.currentTarget.value)} /></label>
            <label className="wide"><span>{t('agents.catalog.description')}</span><textarea value={cfg.description ?? ''} onChange={(e) => updateField('description', e.currentTarget.value || null)} /></label>
            {NUMBER_FIELDS.map(([key, label, max, nullable]) => {
              const raw = cfg[key];
              const value = nullable ? (raw ?? '') : (typeof raw === 'number' && Number.isFinite(raw) ? raw : '');
              return <label key={key}><span>{t(label)}</span><input type="number" min="1" max={max} placeholder={nullable ? t('agents.catalog.automatic') : undefined} value={value} onChange={(e) => updateField(key, (e.currentTarget.value ? Number(e.currentTarget.value) : (nullable ? null : Number.NaN)) as never)} /></label>;
            })}
            <CatalogChoiceChips legend={t('agents.catalog.reasoning')} options={codexReasoningEfforts.filter((effort) =>
              effort !== 'persistent' || activeEfforts.includes(effort) || activeModel.defaults.supported_reasoning_levels.some((level) => level.effort === effort))} selected={activeEfforts}
              onToggle={(effort, checked) => updateActive((cur) => toggleCodexReasoningLevel(cur, effort as CodexReasoningEffort, checked, activeModel.defaults.supported_reasoning_levels))} />
            <label><span>{t('agents.catalog.defaultReasoning')}</span><Select value={cfg.default_reasoning_level ?? ''} onChange={(e) => updateField('default_reasoning_level', (e.currentTarget.value || null) as CodexReasoningEffort | null)}><option value="">{t('agents.catalog.clientDefault')}</option>{cfg.supported_reasoning_levels.map((l) => <option key={l.effort} value={l.effort}>{l.effort}</option>)}</Select></label>
            <div className="codex-catalog-field" role="group" aria-labelledby="codex-catalog-modalities-label">
              <span id="codex-catalog-modalities-label">{t('agents.catalog.modalities')}</span>
              <div className="codex-catalog-checkboxes">
                {(['text', 'image', 'audio'] as const).filter((mod) => mod !== 'audio' || cfg.input_modalities.includes(mod) || activeModel.defaults.input_modalities.includes(mod)).map((mod) => (
                  <label key={mod}><Checkbox checked={cfg.input_modalities.includes(mod)} onChange={(e) => {
                    const checked = e.currentTarget.checked;
                    updateActive((c) => ({ ...c, input_modalities: (['text', 'image', 'audio'] as const).filter((x) => x === mod ? checked : c.input_modalities.includes(x)) }));
                  }} />{t(`agents.catalog.${mod}`)}</label>
                ))}
              </div>
            </div>
            <label className="codex-catalog-option"><Switch checked={cfg.visibility === 'list'} onChange={(e) => updateField('visibility', e.currentTarget.checked ? 'list' : 'hide')} /><span>{t('agents.catalog.visible')}</span></label>
            {BOOL_OPTIONS.map(([key, label]) => <label key={key} className="codex-catalog-option"><Checkbox checked={cfg[key]} onChange={(e) => updateField(key, e.currentTarget.checked)} /><span>{t(label)}</span></label>)}
            {cfg.multi_agent_version !== undefined ? (
              <label className="wide codex-catalog-multi-agent">
                <span>{t('agents.catalog.multiAgent')}</span>
                <Select value={cfg.multi_agent_version ?? ''} onChange={(e) => updateField('multi_agent_version', e.currentTarget.value || null)} aria-describedby="codex-catalog-multi-agent-hint">
                  <option value="">{t('agents.catalog.clientDefault')}</option>
                  {codexMultiAgentVersionOptions(cfg.multi_agent_version, savedBySlug.get(activeModel.slug)?.configuration.multi_agent_version, activeModel.defaults.multi_agent_version).map((v) => <option key={v} value={v}>{v === 'disabled' ? t('agents.catalog.multiAgentDisabled') : v}</option>)}
                </Select>
                <small id="codex-catalog-multi-agent-hint">{t('agents.catalog.multiAgentHint')}</small>
              </label>
            ) : null}
            <label className="wide"><span>{t('agents.catalog.systemPrompt')}</span><textarea className="codex-catalog-system-prompt" rows={12} spellCheck={false} value={cfg.base_instructions} onChange={(e) => updateField('base_instructions', e.currentTarget.value)} aria-describedby="codex-catalog-prompt-hint" /><small id="codex-catalog-prompt-hint">{t('agents.catalog.systemPromptHint')}</small></label>
          </div>
          <p className="codex-catalog-hint" role="note">{t(codexContextSourceHint(activeModel))}</p>
          <p className="codex-catalog-hint">{t('agents.catalog.toolSearchHint')}</p>
          <p className="codex-catalog-hint">{t('agents.catalog.capabilityHint')}</p>
        </>
      ) : !loading ? <div className="codex-catalog-state">{t('agents.catalog.empty')}</div> : null}
    />
  );
}
