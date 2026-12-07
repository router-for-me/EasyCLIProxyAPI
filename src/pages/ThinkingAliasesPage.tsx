import { type KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowRight, BrainCircuit, Check, GitFork, LoaderCircle, Pencil, Plus, Search, Trash2, X, Zap } from 'lucide-react';
import { EmptyState } from '../components/EmptyState';
import { useConfirmation } from '../components/ConfirmationDialog';
import { SettingsHelp } from '../components/SettingsHelp';
import { Dialog } from '../components/Dialog';
import { MessageNotice } from '../appNotice';
import { getCurrentLocale, translate, useI18n } from '../i18n';
import { usableModelAlias } from '../services/modelService';
import {
  createSpeedAlias,
  createThinkingAlias,
  deleteSpeedAlias,
  deleteThinkingAlias,
  getModelAliasEditSource,
  getModelAliasSources,
  getSpeedAliases,
  getSpeedAliasSources,
  getThinkingAliases,
  getThinkingAliasSources,
  type AliasListEntry,
  type SpeedAliasEntry,
  type ThinkingAliasEntry,
  type ThinkingAliasSource,
} from '../services/modelAliases';

type PresetThinkingEffort = 'low' | 'medium' | 'high' | 'xhigh' | 'max';
type ServiceTier = 'priority' | 'ultrafast';
type ModelAliasSource = ThinkingAliasSource & { supportsReasoning: boolean; supportsFast: boolean };

const EFFORT_PRESETS: Record<PresetThinkingEffort, { label: string; hintKey: string }> = {
  low: { label: 'Low', hintKey: 'aliases.effort.low' },
  medium: { label: 'Medium', hintKey: 'aliases.effort.medium' },
  high: { label: 'High', hintKey: 'aliases.effort.high' },
  xhigh: { label: 'XHigh', hintKey: 'aliases.effort.xhigh' },
  max: { label: 'Max', hintKey: 'aliases.effort.max' },
};

const SOURCE_KIND_LABELS: Record<string, string> = {
  'codex-oauth': 'Codex OAuth',
  'antigravity-oauth': 'Antigravity OAuth',
  'claude-oauth': 'Claude OAuth',
  'aistudio-oauth': 'AI Studio OAuth',
  'vertex-oauth': 'Vertex OAuth',
  'kimi-oauth': 'Kimi OAuth',
  'xai-oauth': 'xAI OAuth',
  'devin-oauth': 'Devin OAuth',
  'codex-api': 'Codex API',
  'claude-api': 'Claude API',
  'gemini-api': 'Gemini API',
};

const FAST_KINDS = new Set(['codex-oauth', 'codex-api', 'openai-compatible']);

const aliasEntryKey = (entry: Pick<AliasListEntry, 'position' | 'oauthChannel'>) =>
  `${entry.position.section}\0${entry.position.providerIndex ?? ''}\0${entry.oauthChannel ?? ''}\0${entry.position.modelIndex}`;

export const combineModelAliasEntries = (
  thinkingEntries: ThinkingAliasEntry[],
  speedEntries: SpeedAliasEntry[],
): AliasListEntry[] => {
  const entries = new Map<string, AliasListEntry>();
  for (const entry of thinkingEntries) entries.set(aliasEntryKey(entry), { ...entry, serviceTier: null });
  for (const entry of speedEntries) {
    const key = aliasEntryKey(entry);
    const current = entries.get(key);
    entries.set(key, current ? { ...current, serviceTier: entry.serviceTier } : { ...entry, effort: null });
  }
  return [...entries.values()].sort((a, b) => a.provider.localeCompare(b.provider) || a.alias.localeCompare(b.alias));
};

export const combineModelAliasSources = (
  baseSources: ThinkingAliasSource[],
  thinkingSources: ThinkingAliasSource[],
  speedSources: ThinkingAliasSource[],
): ModelAliasSource[] => {
  const reasoningIds = new Set(thinkingSources.map((s) => s.id));
  const speedIds = new Set(speedSources.map((s) => s.id));
  const sources = new Map<string, ModelAliasSource>();
  for (const source of [...baseSources, ...speedSources, ...thinkingSources]) {
    sources.set(source.id, { ...source, supportsReasoning: reasoningIds.has(source.id), supportsFast: speedIds.has(source.id) });
  }
  return [...sources.values()];
};

export const defaultModelAlias = (
  model: string | null | undefined,
  effort: string,
  fast: boolean,
  serviceTier: ServiceTier = 'priority',
) => {
  const base = model?.trim() ?? '';
  if (!base) return '';
  const eff = effort.trim().toLowerCase();
  if (!eff && !fast) return `${base}-alias`;
  return `${base}${eff ? `-${eff}` : ''}${fast ? (serviceTier === 'ultrafast' ? '-ultrafast' : '-fast') : ''}`;
};

export const uniqueModelAlias = (alias: string, existingModelNames: string[]) => {
  const normalized = alias.trim();
  if (!normalized) return '';
  const existing = new Set<string>();
  for (const name of existingModelNames) {
    const clean = name.trim().toLowerCase();
    if (clean) existing.add(clean);
  }
  if (!existing.has(normalized.toLowerCase())) return normalized;
  let suffix = 2;
  let candidate = `${normalized}-${suffix}`;
  while (existing.has(candidate.toLowerCase())) candidate = `${normalized}-${++suffix}`;
  return candidate;
};

export const thinkingAliasSourceKindLabel = (kind: string) =>
  SOURCE_KIND_LABELS[kind] ?? translate(getCurrentLocale(), kind === 'openai-compatible' ? 'aliases.source.openAiCompatible' : 'aliases.source.other');

const providerDetail = (kind: string, provider: string) =>
  provider === thinkingAliasSourceKindLabel(kind) ? translate(getCurrentLocale(), 'aliases.source.available') : provider;

type EditorState = {
  open: boolean;
  editingEntry: AliasListEntry | null;
  editingSource: ThinkingAliasSource | null;
  selectedSourceId: string;
  effort: string;
  fastEnabled: boolean;
  serviceTier: ServiceTier;
  alias: string;
  search: string;
  pickerOpen: boolean;
  activeIndex: number;
};

const EMPTY_EDITOR: EditorState = {
  open: false,
  editingEntry: null,
  editingSource: null,
  selectedSourceId: '',
  effort: '',
  fastEnabled: false,
  serviceTier: 'priority',
  alias: '',
  search: '',
  pickerOpen: false,
  activeIndex: 0,
};

export function ThinkingAliasesPage({ embedded = false }: { embedded?: boolean } = {}) {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { t } = useI18n();
  const [data, setData] = useState<{
    thinkingEntries: ThinkingAliasEntry[];
    speedEntries: SpeedAliasEntry[];
    baseSources: ThinkingAliasSource[];
    thinkingSources: ThinkingAliasSource[];
    speedSources: ThinkingAliasSource[];
  }>({ thinkingEntries: [], speedEntries: [], baseSources: [], thinkingSources: [], speedSources: [] });
  const [ed, setEd] = useState<EditorState>(EMPTY_EDITOR);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<{ alias: string; action: 'create' | 'edit' | 'delete' | '' }>({ alias: '', action: '' });
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const modelSearchRef = useRef<HTMLInputElement>(null);
  const modelPickerRef = useRef<HTMLDivElement>(null);
  const generatedAliasRef = useRef('');

  const patchEd = (patch: Partial<EditorState>) => setEd((prev) => ({ ...prev, ...patch }));

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [thinkingEntries, baseSources, thinkingSources, speedEntries, speedSources] = await Promise.all([
        getThinkingAliases(), getModelAliasSources(), getThinkingAliasSources(), getSpeedAliases(), getSpeedAliasSources(),
      ]);
      setData({ thinkingEntries, speedEntries, baseSources, thinkingSources, speedSources });
      setEd((prev) => (baseSources.some((s) => s.id === prev.selectedSourceId) ? prev : { ...prev, selectedSourceId: '' }));
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void load(); }, [load]);

  useEffect(() => {
    if (!ed.pickerOpen) return undefined;
    const onOutside = (event: PointerEvent) => {
      if (!modelPickerRef.current?.contains(event.target as Node)) patchEd({ pickerOpen: false, search: '' });
    };
    document.addEventListener('pointerdown', onOutside);
    return () => document.removeEventListener('pointerdown', onOutside);
  }, [ed.pickerOpen]);

  const sources = useMemo(() => {
    const choices = combineModelAliasSources(data.baseSources, data.thinkingSources, data.speedSources);
    if (!ed.editingSource) return choices;
    return [{
      ...ed.editingSource,
      supportsReasoning: ed.editingSource.reasoningLevels.length > 0,
      supportsFast: FAST_KINDS.has(ed.editingSource.kind),
    }, ...choices];
  }, [data.baseSources, data.speedSources, data.thinkingSources, ed.editingSource]);

  const entries = useMemo(() => combineModelAliasEntries(data.thinkingEntries, data.speedEntries), [data.thinkingEntries, data.speedEntries]);
  const sourceModelNames = useMemo(() => sources.map((s) => s.model), [sources]);

  useEffect(() => {
    setEd((prev) => (sources.some((s) => s.id === prev.selectedSourceId) ? prev : { ...prev, selectedSourceId: '' }));
  }, [sources]);

  const selectedSource = useMemo(() => sources.find((s) => s.id === ed.selectedSourceId) ?? null, [ed.selectedSourceId, sources]);
  const fastAvailable = Boolean(selectedSource?.supportsFast);

  useEffect(() => {
    if (!fastAvailable && ed.fastEnabled) patchEd({ fastEnabled: false });
  }, [fastAvailable, ed.fastEnabled]);

  const filteredSources = useMemo(() => {
    const query = ed.search.trim().toLowerCase();
    if (!query) return sources;
    const ranked: { source: ModelAliasSource; index: number; score: number }[] = [];
    for (let index = 0; index < sources.length; index++) {
      const source = sources[index];
      const model = source.model.toLowerCase();
      const displayName = (source.displayName ?? '').toLowerCase();
      let score = 5;
      if (model === query) score = 0;
      else if (displayName === query) score = 1;
      else if (model.startsWith(query)) score = 2;
      else if (displayName.startsWith(query)) score = 3;
      else if (`${model} ${displayName} ${source.provider} ${thinkingAliasSourceKindLabel(source.kind)}`.toLowerCase().includes(query)) score = 4;
      if (score < 5) ranked.push({ source, index, score });
    }
    return ranked.sort((a, b) => a.score - b.score || a.index - b.index).map((item) => item.source);
  }, [sources, ed.search]);

  useEffect(() => { setEd((prev) => (prev.activeIndex === 0 ? prev : { ...prev, activeIndex: 0 })); }, [ed.search, sources]);

  const normalizedEffort = ed.effort.trim().toLowerCase();
  const uniqueDefaultAlias = useMemo(
    () => uniqueModelAlias(defaultModelAlias(selectedSource?.model, normalizedEffort, ed.fastEnabled, ed.serviceTier), sourceModelNames),
    [selectedSource?.model, normalizedEffort, ed.fastEnabled, ed.serviceTier, sourceModelNames],
  );

  useEffect(() => {
    if (ed.editingEntry) return;
    setEd((prev) => {
      const cur = prev.alias.trim();
      if (cur && cur !== generatedAliasRef.current) return prev;
      generatedAliasRef.current = uniqueDefaultAlias;
      return prev.alias === uniqueDefaultAlias ? prev : { ...prev, alias: uniqueDefaultAlias };
    });
  }, [uniqueDefaultAlias, ed.editingEntry]);

  const effortChoices = useMemo(() => [
    { value: '', label: t('aliases.effort.none'), title: t('aliases.effort.noneHint'), isNone: true },
    ...(selectedSource?.reasoningLevels ?? []).map((value) => {
      const preset = EFFORT_PRESETS[value as PresetThinkingEffort];
      return preset ? { value, label: preset.label, title: t(preset.hintKey), isNone: false } : { value, label: value, title: value, isNone: false };
    }),
  ], [selectedSource?.reasoningLevels, t]);

  const speedChoices = useMemo(() => [
    { tier: '' as const, label: t('aliases.effort.none') },
    { tier: 'priority' as const, label: t('speedAliases.fast.title') },
    { tier: 'ultrafast' as const, label: t('aliases.ultrafast.title') },
  ], [t]);

  const chooseSource = (source: ModelAliasSource) => {
    generatedAliasRef.current = '';
    setEd((prev) => ({
      ...prev,
      selectedSourceId: source.id,
      effort: '',
      fastEnabled: prev.fastEnabled && source.supportsFast,
      alias: prev.editingEntry ? prev.alias : '',
      pickerOpen: false,
      search: '',
    }));
  };

  const handleModelSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape' && ed.pickerOpen) {
      event.preventDefault();
      event.stopPropagation();
      patchEd({ pickerOpen: false, search: '' });
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (!ed.pickerOpen) { patchEd({ pickerOpen: true }); return; }
      if (!filteredSources.length) return;
      const dir = event.key === 'ArrowDown' ? 1 : -1;
      setEd((prev) => ({ ...prev, activeIndex: (prev.activeIndex + dir + filteredSources.length) % filteredSources.length }));
    } else if (event.key === 'Enter' && ed.pickerOpen && filteredSources[ed.activeIndex]) {
      event.preventDefault();
      chooseSource(filteredSources[ed.activeIndex]);
    }
  };

  const resetEditor = () => { generatedAliasRef.current = ''; setEd(EMPTY_EDITOR); };
  const closeEditor = () => { if (!busy.alias) resetEditor(); };
  const addAlias = () => { generatedAliasRef.current = ''; setError(''); setNotice(''); setEd({ ...EMPTY_EDITOR, open: true }); };

  const createAlias = async () => {
    if (!selectedSource) { setError(t('aliases.error.selectModel')); return; }
    const normalizedAlias = ed.alias.trim();
    if (!normalizedAlias) { setError(t('aliases.error.emptyAlias')); return; }
    const keeping = Boolean(ed.editingEntry && ed.editingEntry.alias.trim().toLowerCase() === normalizedAlias.toLowerCase());
    if (!keeping && !usableModelAlias(normalizedAlias)) { setError(t('aliases.error.invalidAlias')); return; }
    if (ed.fastEnabled && !selectedSource.supportsFast) { setError(t('aliases.error.unsupportedFast')); return; }
    if (normalizedEffort && !selectedSource.supportsReasoning) { setError(t('aliases.error.unsupportedEffort')); return; }

    setBusy({ alias: normalizedAlias, action: 'create' });
    setError('');
    setNotice('');
    try {
      const serviceTier = ed.fastEnabled ? ed.serviceTier : undefined;
      if (ed.editingEntry) {
        await createThinkingAlias({
          sourceId: selectedSource.id, alias: normalizedAlias, effort: normalizedEffort,
          fast: ed.fastEnabled, serviceTier, originalAlias: ed.editingEntry.alias, originalEntry: ed.editingEntry,
        });
        setNotice(t('aliases.updated', { alias: normalizedAlias }));
      } else if (normalizedEffort) {
        await createThinkingAlias({ sourceId: selectedSource.id, alias: normalizedAlias, effort: normalizedEffort, fast: ed.fastEnabled, serviceTier });
        const key = ed.fastEnabled ? (ed.serviceTier === 'ultrafast' ? 'aliases.ultrafast.createdCombined' : 'aliases.createdCombined') : 'aliases.created';
        setNotice(t(key, { alias: normalizedAlias, effort: normalizedEffort }));
      } else if (ed.fastEnabled) {
        await createSpeedAlias({ sourceId: selectedSource.id, alias: normalizedAlias, serviceTier: ed.serviceTier });
        setNotice(t(ed.serviceTier === 'ultrafast' ? 'aliases.ultrafast.created' : 'speedAliases.created', { alias: normalizedAlias }));
      } else {
        await createThinkingAlias({ sourceId: selectedSource.id, alias: normalizedAlias, effort: '', fast: false });
        setNotice(t('aliases.createdPlain', { alias: normalizedAlias }));
      }
      await load();
      resetEditor();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy({ alias: '', action: '' });
    }
  };

  const editAlias = async (entry: AliasListEntry) => {
    setBusy({ alias: entry.alias, action: 'edit' });
    setError('');
    setNotice('');
    try {
      const ctx = await getModelAliasEditSource({ alias: entry.alias, entry });
      generatedAliasRef.current = '';
      setEd({
        ...EMPTY_EDITOR,
        open: true,
        editingEntry: entry,
        editingSource: ctx.source,
        selectedSourceId: ctx.source.id,
        effort: ctx.effort ?? '',
        fastEnabled: ctx.fast || ctx.serviceTier === 'ultrafast',
        serviceTier: ctx.serviceTier === 'ultrafast' ? 'ultrafast' : 'priority',
        alias: entry.alias,
      });
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy({ alias: '', action: '' });
    }
  };

  const deleteAlias = async (entry: AliasListEntry) => {
    if (!await askConfirmation({ title: t('common.delete'), message: t('aliases.deleteConfirm', { alias: entry.alias }), confirmText: t('common.delete'), variant: 'danger' })) return;
    setBusy({ alias: entry.alias, action: 'delete' });
    setError('');
    setNotice('');
    try {
      const payload = { alias: entry.alias, oauthChannel: entry.oauthChannel, entry };
      if (entry.effort || !entry.serviceTier) await deleteThinkingAlias(payload);
      else await deleteSpeedAlias(payload);
      setNotice(t('aliases.deleted', { alias: entry.alias }));
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy({ alias: '', action: '' });
    }
  };

  const isBusy = Boolean(busy.alias);
  const selectedDetail = selectedSource ? providerDetail(selectedSource.kind, selectedSource.provider) : '';

  return (
    <section className="page management-page thinking-alias-page">
      {confirmationDialog}
      <MessageNotice message={error} onDismiss={() => setError('')} />
      <MessageNotice tone="success" message={!error ? notice : null} onDismiss={() => setNotice('')} />

      <header className="management-header">
        <div>
          {embedded ? (
            <>
              <h2 className="sr-only">{t('app.nav.thinkingAliases')}</h2>
              <span className="thinking-alias-embedded-summary">{`${t('app.nav.thinkingAliases')} · ${entries.length}`}</span>
            </>
          ) : <h1>{t('app.nav.thinkingAliases')}</h1>}
        </div>
        <div className="management-heading-actions">
          {!embedded ? <span className="muted-summary">{entries.length}</span> : null}
          <button type="button" className="primary-button compact-button" onClick={addAlias} disabled={loading || isBusy}
            title={t('aliases.create')} aria-label={t('aliases.create')}>
            <Plus size={16} aria-hidden="true" />
            {embedded ? <span>{t('aliases.create')}</span> : null}
          </button>
        </div>
      </header>

      {ed.open ? (
        <Dialog
          className="panel management-dialog thinking-alias-editor-panel thinking-alias-dialog"
          labelledBy="thinking-alias-editor-title"
          initialFocusRef={modelSearchRef}
          onClose={() => { if (ed.pickerOpen) patchEd({ pickerOpen: false }); else closeEditor(); }}
          closeDisabled={isBusy}
          dismissOnBackdrop
        >
          <div className="thinking-alias-panel-heading">
            <span><GitFork size={18} /></span>
            <div><h2 id="thinking-alias-editor-title">{t(ed.editingEntry ? 'common.edit' : 'aliases.create.title')}</h2></div>
            <button type="button" className="icon-button quiet" onClick={closeEditor} disabled={isBusy} title={t('common.close')} aria-label={t('common.close')}>
              <X size={18} />
            </button>
          </div>

          <div className="thinking-alias-dialog-body">
            <div className="thinking-alias-field thinking-model-field">
              <div className="config-field-label">
                <label htmlFor="thinking-model-search">{t('aliases.originalModel')}</label>
                <SettingsHelp label={t('aliases.originalModel')}>{t('aliases.sourceHint')}</SettingsHelp>
              </div>
              <div className="thinking-model-picker" ref={modelPickerRef}>
                <div className="thinking-model-search search-control" data-size="default">
                  {loading ? <LoaderCircle size={15} className="spin" /> : <Search size={15} />}
                  <input
                    id="thinking-model-search"
                    ref={modelSearchRef}
                    role="combobox"
                    autoFocus
                    aria-autocomplete="list"
                    aria-expanded={ed.pickerOpen}
                    aria-controls="thinking-model-options"
                    aria-activedescendant={ed.pickerOpen && filteredSources[ed.activeIndex] ? `thinking-model-option-${ed.activeIndex}` : undefined}
                    value={ed.pickerOpen ? ed.search : selectedSource?.model ?? ''}
                    onFocus={(e) => { patchEd({ search: selectedSource?.model ?? '', pickerOpen: true }); e.currentTarget.select(); }}
                    onChange={(e) => {
                      const nextSearch = e.currentTarget.value;
                      const clear = selectedSource && nextSearch.trim().toLowerCase() !== selectedSource.model.trim().toLowerCase();
                      if (clear) generatedAliasRef.current = '';
                      setEd((prev) => ({
                        ...prev,
                        search: nextSearch,
                        pickerOpen: true,
                        ...(clear ? { selectedSourceId: '', effort: '', fastEnabled: false, alias: prev.editingEntry ? prev.alias : '' } : {}),
                      }));
                    }}
                    onKeyDown={handleModelSearchKeyDown}
                    placeholder={loading ? t('aliases.loadingModels') : t('aliases.searchModel')}
                    autoComplete="off"
                    spellCheck={false}
                    disabled={loading || isBusy}
                  />
                  {!ed.pickerOpen && selectedSource ? <span className="thinking-source-kind">{thinkingAliasSourceKindLabel(selectedSource.kind)}</span> : null}
                </div>
                {ed.pickerOpen ? (
                  <div className="thinking-model-list" data-theme-surface="overlay" id="thinking-model-options" role="listbox" aria-label={t('aliases.availableModels')}>
                    {filteredSources.length === 0 ? (
                      <EmptyState variant="compact" className="thinking-model-empty">
                        {sources.length ? t('aliases.noMatch') : t('aliases.noModels')}
                      </EmptyState>
                    ) : filteredSources.map((source, index) => {
                      const selected = source.id === ed.selectedSourceId;
                      const detail = providerDetail(source.kind, source.provider);
                      return (
                        <button
                          type="button"
                          role="option"
                          aria-selected={selected}
                          id={`thinking-model-option-${index}`}
                          className={`${selected ? 'selected ' : ''}${index === ed.activeIndex ? 'active' : ''}`.trim()}
                          key={source.id}
                          onMouseEnter={() => patchEd({ activeIndex: index })}
                          onClick={() => chooseSource(source)}
                          disabled={isBusy}
                        >
                          <span className="thinking-model-option-copy">
                            <span>
                              <strong title={source.model}>{source.model}</strong>
                              {source.displayName && source.displayName !== source.model ? <small>{source.displayName}</small> : null}
                            </span>
                            <span className="thinking-model-source">
                              <em>{thinkingAliasSourceKindLabel(source.kind)}</em>
                              <small title={detail}>{detail}</small>
                            </span>
                          </span>
                          {selected ? <Check size={15} /> : null}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
              {selectedSource ? (
                <div className="thinking-model-selection">
                  <span>{thinkingAliasSourceKindLabel(selectedSource.kind)}</span>
                  <strong title={selectedDetail}>{t('aliases.sourceLabel', { source: selectedDetail })}</strong>
                </div>
              ) : null}
            </div>

            <div className="thinking-alias-field">
              <div className="thinking-field-heading"><strong>{t('aliases.effort.title')}</strong></div>
              <div className="thinking-effort-options">
                {effortChoices.map((option) => (
                  <button
                    type="button"
                    key={option.value || '__none__'}
                    className={option.isNone ? (!normalizedEffort ? 'active none' : 'none') : (normalizedEffort === option.value ? 'active' : '')}
                    onClick={() => patchEd({ effort: option.value })}
                    disabled={isBusy || (!option.isNone && Boolean(selectedSource && !selectedSource.supportsReasoning))}
                    title={option.title}
                  >
                    {option.label}
                  </button>
                ))}
              </div>
              {selectedSource && !selectedSource.supportsReasoning ? <small className="thinking-model-hint">{t('aliases.effort.unsupported')}</small> : null}
            </div>

            <div className="thinking-alias-field">
              <div className="config-field-label"><strong>{t('aliases.speed.title')}</strong></div>
              <div className="thinking-effort-options thinking-speed-options" role="group" aria-label={t('aliases.speed.title')}>
                {speedChoices.map(({ tier, label }) => {
                  const active = tier === '' ? !ed.fastEnabled : ed.fastEnabled && ed.serviceTier === tier;
                  return (
                    <button
                      type="button"
                      key={tier || '__none__'}
                      className={active ? 'active' : ''}
                      aria-pressed={active}
                      onClick={() => (tier === '' ? patchEd({ fastEnabled: false }) : patchEd({ serviceTier: tier, fastEnabled: true }))}
                      disabled={isBusy || (tier !== '' && !fastAvailable)}
                    >
                      {tier ? <Zap size={14} aria-hidden="true" /> : null}
                      {label}
                    </button>
                  );
                })}
              </div>
              {selectedSource && !selectedSource.supportsFast ? <small className="thinking-model-hint">{t('aliases.fast.unsupported')}</small> : null}
            </div>

            <div className="thinking-alias-section-divider" aria-hidden="true" />

            <div className="thinking-alias-field">
              <div className="thinking-field-heading">
                <strong>{t('aliases.aliasName.title')}</strong>
                <span>{t('aliases.aliasName.autoDescription')}</span>
              </div>
              <input
                id="thinking-alias-name"
                className="thinking-alias-input"
                value={ed.alias}
                onChange={(e) => patchEd({ alias: e.currentTarget.value })}
                placeholder={selectedSource
                  ? normalizedEffort ? t('aliases.aliasName.example', { model: selectedSource.model, effort: normalizedEffort })
                    : ed.fastEnabled ? t('speedAliases.aliasName.example', { model: selectedSource.model })
                      : t('aliases.aliasName.example', { model: selectedSource.model, effort: 'alias' })
                  : t('aliases.aliasName.selectFirst')}
                disabled={isBusy}
              />
            </div>

            <div className="thinking-alias-preview">
              {ed.fastEnabled && !normalizedEffort ? <Zap size={18} /> : <BrainCircuit size={18} />}
              <div><span>{selectedSource?.model || t('aliases.notSelected')} <ArrowRight size={13} /> {ed.alias || t('aliases.enterAlias')}</span></div>
            </div>
          </div>

          <div className="thinking-alias-dialog-actions">
            <button type="button" className="secondary-button" disabled={isBusy} onClick={closeEditor}>{t('common.cancel')}</button>
            <button type="button" className="primary-button thinking-alias-create" onClick={() => void createAlias()} disabled={loading || isBusy}>
              {busy.action === 'create'
                ? <LoaderCircle size={16} className="spin" />
                : ed.fastEnabled && !normalizedEffort ? <Zap size={16} /> : <GitFork size={16} />}
              {busy.action === 'create' ? t(ed.editingEntry ? 'common.saving' : 'aliases.creating') : t(ed.editingEntry ? 'common.save' : 'aliases.create')}
            </button>
          </div>
        </Dialog>
      ) : null}

      <section className={`panel${embedded ? ' surface-bare' : ''} thinking-alias-list-panel`}>
        <div className="thinking-alias-list">
          {loading ? (
            <div className="management-loading"><LoaderCircle size={20} className="spin" />{t('aliases.loadingConfig')}</div>
          ) : entries.length === 0 ? (
            <EmptyState className="management-empty" icon={<GitFork size={25} />} title={t('aliases.empty.title')}>
              {t('aliases.empty.description')}
            </EmptyState>
          ) : entries.map((entry) => {
            const detail = providerDetail(entry.kind, entry.provider);
            return (
              <article className="thinking-alias-row" key={aliasEntryKey(entry)}>
                <div className="thinking-alias-route">
                  <div className="thinking-alias-route-source">
                    <span title={entry.sourceModel}>{entry.sourceModel}</span>
                    <small>
                      <em>{thinkingAliasSourceKindLabel(entry.kind)}</em>
                      <span title={detail}>{detail}</span>
                    </small>
                  </div>
                  <ArrowRight size={14} />
                  <strong title={entry.alias}>{entry.alias}</strong>
                </div>
                <div className="thinking-alias-badges">
                  {entry.effort ? <span className="thinking-effort-badge">{entry.effort}</span> : null}
                  {entry.serviceTier ? (
                    <span className="thinking-effort-badge fast">
                      {entry.serviceTier === 'ultrafast' ? t('aliases.ultrafast.title')
                        : entry.serviceTier === 'priority' || entry.serviceTier === 'fast' ? t('speedAliases.fast.title') : entry.serviceTier}
                    </span>
                  ) : null}
                </div>
                <div className="thinking-alias-actions">
                  <button type="button" className="icon-button quiet" disabled={loading || isBusy}
                    onClick={() => void editAlias(entry)} title={t('common.edit')} aria-label={t('common.edit')}>
                    <Pencil size={15} />
                  </button>
                  <button type="button" className="icon-button quiet danger" onClick={() => void deleteAlias(entry)}
                    disabled={isBusy} title={t('aliases.delete', { alias: entry.alias })} aria-label={t('aliases.delete', { alias: entry.alias })}>
                    {busy.action === 'delete' && busy.alias === entry.alias ? <LoaderCircle size={15} className="spin" /> : <Trash2 size={15} />}
                  </button>
                </div>
              </article>
            );
          })}
        </div>
      </section>
    </section>
  );
}
