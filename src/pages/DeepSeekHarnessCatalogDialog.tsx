import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { LoaderCircle, RefreshCw, RotateCcw, Settings2 } from 'lucide-react';
import { Checkbox } from '../components/Checkbox';
import { SearchInput } from '../components/SearchInput';
import { Select } from '../components/Select';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import {
  getDeepSeekHarnessModelCatalogEditor, harnessContextDefault, harnessDraft, harnessReasoningLevels, harnessSchema,
  isHarnessRecord, parseHarnessDraft, sameHarnessDraft, saveDeepSeekHarnessModelCatalogEditor, updateHarnessDraft,
  type HarnessContextDefault, type HarnessDraft, type HarnessEditorSnapshot, type HarnessProfile,
} from '../services/deepSeekHarnessCatalog';
import { CatalogDialogShell, useCatalogDiscardGuard, useDialogStatus } from './CodexCatalogShared';

const HINT_FIELDS = new Set(['input', 'defaultInput', 'maxTokens', 'defaultMaxTokens', 'api', 'headers']);
const MODALITY_OPTIONS: ReadonlyArray<[string, MessageKey]> = [['["text"]', 'agents.harness.textOnly'], ['["text","image"]', 'agents.harness.textImage'], ['["image"]', 'agents.catalog.image']];

const HarnessContextWindowInput = memo(function HarnessContextWindowInput({
  label, value, inherited, onChange,
}: { label: string; value?: string; inherited: HarnessContextDefault; onChange: (value: string) => void }) {
  const { t } = useI18n();
  const [editing, setEditing] = useState<string | null>(null);
  return (
    <div className="harness-context-window">
      <label><span>{label}{value !== undefined ? <small className="harness-override">{t('agents.catalog.customized')}</small> : null}</span>
        <input aria-label={label} type="number" min={1} step={1} value={editing ?? value ?? String(inherited.value)} onFocus={(e) => setEditing(e.currentTarget.value)} onChange={(e) => { setEditing(e.currentTarget.value); onChange(e.currentTarget.value); }} onBlur={() => setEditing(null)} />
      </label>
      <div className="harness-context-source">
        <small>{t(`agents.harness.contextSource.${value !== undefined ? 'custom' : inherited.source}`)}</small>
        {value !== undefined ? <button type="button" className="secondary-button small-button" onClick={() => { setEditing(null); onChange(''); }}>{t('agents.harness.resetContext')}</button> : null}
      </div>
    </div>
  );
});

const HarnessFields = memo(function HarnessFields({
  group, draft, defaults = {}, prefix = '', api, contextDefault, onChange,
}: { group: string; draft: HarnessDraft; defaults?: HarnessProfile; prefix?: string; api: string; contextDefault?: HarnessContextDefault; onChange: (next: HarnessDraft) => void }) {
  const { t } = useI18n();
  const label = (name: string) => t(`agents.harness.field.${name}` as MessageKey);
  return <div className="codex-catalog-form harness-catalog-form">{harnessSchema[group].map((field) => {
    const key = `${prefix}${field.name}`;
    const value = draft[key] ?? '';
    const supplied = defaults[field.name] ?? field.default;
    const auto = `${t('agents.harness.auto')}${supplied === undefined ? '' : ` (${typeof supplied === 'string' ? supplied : JSON.stringify(supplied)})`}`;
    const set = (next: string) => onChange(updateHarnessDraft(draft, key, next));
    if (field.name === 'contextWindow' || field.name === 'defaultContextWindow') return <HarnessContextWindowInput key={key} label={label(field.name)} value={draft[key]} inherited={contextDefault ?? harnessContextDefault({}, {})} onChange={set} />;
    if (field.apis && !field.apis.includes(api) && !value) return null;
    if (field.group) {
      const custom = Object.keys(draft).some((k) => k.startsWith(`${key}.`));
      return <details className="harness-catalog-group" key={key}>
        <summary>{label(field.name)}{custom ? ` · ${t('agents.catalog.customized')}` : ''}</summary>
        <p className="codex-catalog-hint">{t(`agents.harness.hint.${field.name}` as MessageKey)}</p>
        <HarnessFields group={field.group} draft={draft} defaults={isHarnessRecord(supplied) ? supplied : {}} prefix={`${key}.`} api={api} onChange={onChange} />
        {custom ? <button type="button" className="secondary-button" onClick={() => onChange(Object.fromEntries(Object.entries(draft).filter(([k]) => !k.startsWith(`${key}.`))))}>{t('agents.harness.resetGroup')}</button> : null}
      </details>;
    }
    if (field.kind === 'reasoning') {
      let map: HarnessProfile = {};
      try { const p: unknown = JSON.parse(value || '{}'); if (isHarnessRecord(p)) map = p; } catch {}
      return <div className="harness-reasoning wide" key={key}>
        <label><span>{label(field.name)}</span>
          <Select aria-label={label(field.name)} value={!value ? '' : value === 'false' ? 'false' : 'custom'} onChange={(e) => set(e.currentTarget.value === 'custom' ? JSON.stringify({ off: null, low: 'low', medium: 'medium', high: 'high' }) : e.currentTarget.value)}>
            <option value="">{auto}</option><option value="false">{t('agents.harness.reasoningDisabled')}</option><option value="custom">{t('agents.harness.reasoningCustom')}</option>
          </Select>
        </label>
        {value && value !== 'false' ? <div className="harness-reasoning-levels">{harnessReasoningLevels.map((lvl) => {
          const on = Object.prototype.hasOwnProperty.call(map, lvl);
          return <div key={lvl}>
            <label><Checkbox checked={on} onChange={(e) => { const n = { ...map }; if (e.currentTarget.checked) n[lvl] = lvl === 'off' ? null : lvl; else delete n[lvl]; set(JSON.stringify(n)); }} />{lvl}</label>
            {on ? <input aria-label={`${lvl} reasoning_effort`} value={String(map[lvl] ?? '')} placeholder={lvl === 'off' ? t('agents.harness.noWireValue') : lvl} onChange={(e) => set(JSON.stringify({ ...map, [lvl]: lvl === 'off' && !e.currentTarget.value ? null : e.currentTarget.value }))} /> : null}
          </div>;
        })}</div> : null}
        <small>{t('agents.harness.hint.reasoningEfforts')}</small>
      </div>;
    }
    const jsonField = ['headers', 'kwargs', 'strings'].includes(field.kind);
    return <label key={key} className={jsonField ? 'wide' : undefined}>
      <span title={field.name}>{label(field.name)}{Object.prototype.hasOwnProperty.call(draft, key) ? <small className="harness-override">{t('agents.catalog.customized')}</small> : null}</span>
      {['enum', 'boolean', 'modalities'].includes(field.kind) ? <Select aria-label={label(field.name)} value={value} onChange={(e) => set(e.currentTarget.value)}>
        <option value="">{auto}</option>
        {field.kind === 'boolean' ? <><option value="true">{t('agents.harness.yes')}</option><option value="false">{t('agents.harness.no')}</option></> : null}
        {field.kind === 'enum' ? field.values!.map((v) => <option key={v} value={v}>{v}</option>) : null}
        {field.kind === 'modalities' ? <>{field.name === 'input' ? <option value="[]">{t('agents.harness.providerInput')}</option> : null}{MODALITY_OPTIONS.map(([v, k]) => <option key={v} value={v}>{t(k)}</option>)}</> : null}
      </Select> : jsonField ? <textarea aria-label={label(field.name)} rows={4} spellCheck={false} value={value} placeholder={JSON.stringify(supplied ?? field.example, null, 2) ?? auto} onChange={(e) => set(e.currentTarget.value)} />
        : <input aria-label={label(field.name)} type={['integer', 'number'].includes(field.kind) ? 'number' : 'text'} min={field.min ?? field.exclusiveMin} max={field.max} step={field.kind === 'integer' ? 1 : 'any'} value={value} placeholder={auto} onChange={(e) => set(e.currentTarget.value)} />}
      {HINT_FIELDS.has(field.name) ? <small>{t(`agents.harness.hint.${field.name}` as MessageKey)}</small> : null}
    </label>;
  })}</div>;
});

export function DeepSeekHarnessCatalogDialog({ onClose, onSaved }: { onClose: () => void; onSaved: () => void | Promise<void> }) {
  const { t } = useI18n();
  const status = useDialogStatus();
  const { loading, saving, setLoading, setSaving, setError, setNotice, clear } = status;
  const [snapshot, setSnapshot] = useState<HarnessEditorSnapshot | null>(null);
  const [drafts, setDrafts] = useState<Record<string, HarnessDraft>>({});
  const [provider, setProvider] = useState<HarnessDraft>({});
  const [selected, setSelected] = useState<string | null>(null);
  const [search, setSearch] = useState('');

  const install = useCallback((next: HarnessEditorSnapshot) => {
    setSnapshot(next);
    setDrafts(Object.fromEntries(next.models.map((m) => [m.id, harnessDraft(m.configuration, 'model')])));
    setProvider(harnessDraft(next.provider, 'provider'));
  }, []);

  const load = useCallback(async () => {
    setLoading(true); clear();
    try {
      const next = await getDeepSeekHarnessModelCatalogEditor();
      install(next);
      setSelected((cur) => (cur && next.models.some((m) => m.id === cur) ? cur : next.defaultModel ?? next.models[0]?.id ?? null));
    } catch (e) { setError(String(e)); } finally { setLoading(false); }
  }, [clear, install, setError, setLoading]);
  useEffect(() => { void load(); }, [load]);

  const baseline = useMemo(() => (snapshot ? {
    provider: harnessDraft(snapshot.provider, 'provider'),
    models: Object.fromEntries(snapshot.models.map((m) => [m.id, harnessDraft(m.configuration, 'model')])),
  } : null), [snapshot]);
  const dirty = useMemo(() => Boolean(snapshot && baseline && (!sameHarnessDraft(provider, baseline.provider)
    || snapshot.models.some((m) => !sameHarnessDraft(drafts[m.id] ?? {}, baseline.models[m.id] ?? {})))), [baseline, drafts, provider, snapshot]);

  const { confirmDiscard, requestClose, confirmationDialog } = useCatalogDiscardGuard(dirty, saving, onClose);
  const active = useMemo(() => snapshot?.models.find((m) => m.id === selected), [selected, snapshot]);
  const api = provider.api || 'openai-completions';
  const filteredModels = useMemo(() => snapshot?.models.filter((m) => `${m.id} ${drafts[m.id]?.name ?? m.defaults.name ?? ''}`.toLowerCase().includes(search.toLowerCase())) ?? [], [drafts, search, snapshot]);

  const save = async () => {
    if (!snapshot || saving || loading) return;
    let request;
    try {
      let configuration: HarnessProfile;
      try { configuration = parseHarnessDraft(provider, 'provider', api); } catch (e) { setSelected(null); throw e; }
      request = { revision: snapshot.revision, provider: configuration, models: snapshot.models.map((m) => { try { return { ...m, configuration: parseHarnessDraft(drafts[m.id] ?? {}, 'model', api) }; } catch (e) { setSelected(m.id); throw e; } }) };
    } catch (e) { setError(t('agents.harness.invalid', { field: String(e).replace(/^Error: /, '') })); return; }
    setSaving(true); clear();
    try {
      const next = await saveDeepSeekHarnessModelCatalogEditor({ request });
      install(next); setNotice(t(next.configured ? 'agents.harness.saved' : 'agents.harness.savedDraft'));
      await onSaved();
    } catch (e) { setError(String(e).includes('DSH_MODEL_CATALOG_CHANGED') ? t('agents.harness.changed') : String(e)); }
    finally { setSaving(false); }
  };

  return (
    <CatalogDialogShell
      className="harness-catalog-dialog" titleId="harness-catalog-title" title={t('agents.harness.title')} subtitle={t('agents.harness.subtitle')}
      status={status} onRequestClose={() => void requestClose()} hint={t(dirty ? 'agents.catalog.unsaved' : 'agents.harness.saveHint')}
      saveDisabled={!dirty || loading || saving} onSave={() => void save()} confirmationDialog={confirmationDialog}
      footerExtraActions={<button type="button" className="secondary-button" disabled={loading || saving || !snapshot} onClick={() => { setDrafts(Object.fromEntries(snapshot!.models.map((m) => [m.id, {}]))); setProvider({}); clear(); }}>{t('agents.catalog.resetAll')}</button>}
      sidebar={<>
        <button type="button" className={`secondary-button harness-provider-button${selected === null ? ' active' : ''}`} onClick={() => setSelected(null)}><Settings2 size={16} />{t('agents.harness.provider')}</button>
        <SearchInput containerClassName="codex-catalog-search" size="default" value={search} onChange={setSearch} aria-label={t('agents.catalog.search')} placeholder={t('agents.catalog.search')} />
        <div className="codex-catalog-models" role="listbox" aria-label={t('agents.harness.title')}>
          {loading ? <div className="codex-catalog-state"><LoaderCircle className="spin" size={18} />{t('agents.catalog.loading')}</div>
            : filteredModels.map((m) => <button type="button" role="option" aria-selected={selected === m.id} className={selected === m.id ? 'active' : ''} key={m.id} onClick={() => setSelected(m.id)}><strong>{drafts[m.id]?.name || String(m.defaults.name ?? m.id)}</strong><span>{m.id}</span><small>{t(Object.keys(drafts[m.id] ?? {}).length ? 'agents.catalog.customized' : 'agents.harness.apiSource')}{m.id === snapshot?.defaultModel ? ` · ${t('agents.harness.defaultModel')}` : ''}</small></button>)}
          {!loading && snapshot?.models.length === 0 ? <div className="codex-catalog-state">{t('agents.catalog.empty')}</div> : null}
        </div>
        <button type="button" className="secondary-button codex-catalog-reload" disabled={loading || saving} onClick={async () => { if (await confirmDiscard()) void load(); }}><RefreshCw size={15} />{t('agents.catalog.reload')}</button>
      </>}
      editor={<fieldset disabled={loading || saving} className="harness-editor-fieldset">{snapshot && (active || selected === null) ? <>
        <div className="codex-catalog-model-heading">
          <div><h3>{active ? active.id : t('agents.harness.provider')}</h3><span>{t('agents.harness.inheritHint')}</span></div>
          <button type="button" className="secondary-button" onClick={() => { if (active) setDrafts((c) => ({ ...c, [active.id]: {} })); else setProvider({}); clear(); }}><RotateCcw size={14} />{t('agents.harness.reset')}</button>
        </div>
        {active ? <p className="codex-catalog-hint" role="note">{t('agents.harness.apiInput', { value: Array.isArray(active.defaults.input) ? active.defaults.input.join(', ') : t('agents.harness.unknown') })}</p>
          : <p className="codex-catalog-hint">{t('agents.harness.managedConnection', { url: api === 'anthropic-messages' ? snapshot.baseUrl.replace(/\/v1$/, '') : snapshot.baseUrl })}</p>}
        <HarnessFields key={active?.id ?? 'provider'} group={active ? 'model' : 'provider'} draft={active ? drafts[active.id] ?? {} : provider} defaults={active?.defaults} api={api}
          contextDefault={harnessContextDefault(active?.defaults ?? {}, active ? provider : {})}
          onChange={(next) => { if (active) setDrafts((c) => ({ ...c, [active.id]: next })); else setProvider(next); clear(); }} />
      </> : null}</fieldset>}
    />
  );
}
