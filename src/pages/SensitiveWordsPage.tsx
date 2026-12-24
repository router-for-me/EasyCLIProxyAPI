import { forwardRef, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from 'react';
import { invalidSensitiveRule, type SensitivePattern } from '../services/sensitivePatterns';
import { PatternReplacementEditor } from './configManagement/SensitiveReplacementEditor';
import { useTranslation } from './configManagement/translation';
import { Check, Download, Plus, RefreshCw, ShieldAlert } from 'lucide-react';
import { Dialog } from '../components/Dialog';
import { SettingsHelp } from '../components/SettingsHelp';
import { useConfirmation } from '../components/ConfirmationDialog';
import { useI18n } from '../i18n';
import { sensitiveWordsMessages } from '../i18n/sensitiveWords';
import { templateText } from '../i18n/templateConfig';
import { getCoreSensitiveWordsSettings, saveCoreSensitiveWordsSettings, type SensitiveWordsSettings } from '../services/coreSettings';
import { deepEqual } from '../services/providerGroups';
import { addCloudRules, createWordEntryId, duplicateWordGroups, fetchLatestSensitiveWordRules, mergeDuplicateWords, validateWordEntries, type SensitiveRule, type WordEntry } from '../services/sensitiveWords';
import '../styles/config-page.css';
import '../styles/responsive-settings.css';

const PROVIDERS = ['antigravity', 'devin'] as const;
const KINDS = ['replace', 'obfuscate'] as const;
const EMPTY_HINT: Record<string, string> = { zh: '暂未配置规则', en: 'No rules added yet', tr: 'Henüz kural eklenmedi', 'pt-BR': 'Nenhuma regra adicionada', ja: 'ルール未設定' };

const toEntries = (settings: SensitiveWordsSettings): WordEntry[] =>
  PROVIDERS.flatMap((provider) => [
    ...settings[`${provider}SensitiveWords`].map((target) => ({ id: createWordEntryId(), provider, kind: 'obfuscate' as const, target, replacement: '' })),
    ...Object.entries(settings[`${provider}SensitiveWordsReplace`]).map(([target, replacement]) => ({ id: createWordEntryId(), provider, kind: 'replace' as const, target, replacement })),
  ]).filter((row) => row.target.trim());

type Patterns = Record<typeof PROVIDERS[number], SensitivePattern[]>;
const toSettings = (rows: WordEntry[], patterns: Patterns): SensitiveWordsSettings => {
  const settings: SensitiveWordsSettings = {
    antigravitySensitivePatternsReplace: patterns.antigravity, devinSensitivePatternsReplace: patterns.devin,
    antigravitySensitiveWords: [], devinSensitiveWords: [], antigravitySensitiveWordsReplace: {}, devinSensitiveWordsReplace: {},
  };
  for (const row of rows) {
    const target = row.target.trim();
    if (!target) continue;
    if (row.kind === 'replace') Object.defineProperty(settings[`${row.provider}SensitiveWordsReplace`], target, { value: row.replacement, enumerable: true, configurable: true, writable: true });
    else settings[`${row.provider}SensitiveWords`].push(target);
  }
  return settings;
};

export type SensitiveWordsPageHandle = { save: () => Promise<boolean>; discardImmediate: () => Promise<void> };

export const SensitiveWordsPage = forwardRef<SensitiveWordsPageHandle, { active?: boolean; onDirtyChange?: (dirty: boolean) => void }>(function SensitiveWordsPage({ active = true, onDirtyChange } = {}, ref) {
  const { t, locale } = useI18n();
  const st = (key: keyof typeof sensitiveWordsMessages) => templateText(sensitiveWordsMessages[key], locale);
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [saved, setSaved] = useState<SensitiveWordsSettings | null>(null);
  const { t: configText } = useTranslation();
  const [patterns, setPatterns] = useState<Patterns>({ antigravity: [], devin: [] });
  const [rows, setRows] = useState<WordEntry[]>([]);
  const [busy, setBusy] = useState<'load' | 'save' | 'cloud' | null>('load');
  const [error, setError] = useState('');
  const [savedNotice, setSavedNotice] = useState(false);
  const [undo, setUndo] = useState<WordEntry[] | null>(null);
  const session = useRef(0);

  const invalid = useMemo(() => validateWordEntries(rows), [rows]);
  const duplicates = useMemo(() => duplicateWordGroups(rows), [rows]);
  const duplicateIds = useMemo(() => new Set(duplicates.flatMap((g) => g.entries.map((e) => e.id))), [duplicates]);
  const invalidPattern = useMemo(() => PROVIDERS.some(provider => invalidSensitiveRule(patterns[provider]) !== null), [patterns]);
  const settings = useMemo(() => toSettings(rows, patterns), [rows, patterns]);
  const dirty = useMemo(() => saved !== null && !deepEqual(settings, saved), [saved, settings]);

  const grouped = useMemo(() => {
    const bucket = () => ({ count: 0, replace: [] as WordEntry[], obfuscate: [] as WordEntry[], dupes: { replace: [] as typeof duplicates, obfuscate: [] as typeof duplicates } });
    const map = { antigravity: bucket(), devin: bucket() };
    for (const provider of PROVIDERS) map[provider].count = patterns[provider].length;
    let total = map.antigravity.count + map.devin.count;
    for (const row of rows) {
      map[row.provider][row.kind].push(row);
      if (row.target.trim()) { map[row.provider].count += 1; total += 1; }
    }
    for (const item of duplicates) {
      const first = item.entries[0];
      if (first) map[first.provider].dupes[first.kind].push(item);
    }
    return { map, total };
  }, [rows, duplicates, patterns]);

  useEffect(() => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);
  useEffect(() => { if (!active) setRows((current) => current.filter((row) => row.target.trim())); }, [active]);

  const applySaved = (result: SensitiveWordsSettings, notice: boolean) => {
    const entries = toEntries(result);
    const next = { antigravity: result.antigravitySensitivePatternsReplace ?? [], devin: result.devinSensitivePatternsReplace ?? [] };
    setPatterns(next);
    setSaved(toSettings(entries, next));
    setRows(entries);
    setUndo(null);
    setSavedNotice(notice);
  };

  const runBusy = useCallback(async <T,>(mode: 'load' | 'save' | 'cloud', task: (token: number) => Promise<T>, fallback: T, opts?: { bump?: boolean; clearNotice?: boolean }): Promise<T> => {
    const token = opts?.bump ? ++session.current : session.current;
    setBusy(mode);
    setError('');
    if (opts?.clearNotice) setSavedNotice(false);
    try { return await task(token); }
    catch (cause) { if (token === session.current) setError(String(cause)); return fallback; }
    finally { if (token === session.current) setBusy(null); }
  }, []);

  const load = useCallback(() => runBusy('load', async (token) => {
    const result = await getCoreSensitiveWordsSettings();
    if (token === session.current) applySaved(result, false);
  }, undefined, { bump: true, clearNotice: true }), [runBusy]);

  useEffect(() => { void load(); return () => { ++session.current; }; }, [load]);

  const changed = () => { setSavedNotice(false); setError(''); };
  const changeRule = (row: WordEntry, field: 'target' | 'replacement', value: string) => {
    setRows((current) => current.map((entry) => (entry.id === row.id ? { ...entry, [field]: value } : entry)));
    changed();
  };

  const add = (provider: SensitiveRule['provider'], kind: SensitiveRule['kind']) => {
    const rule = { id: createWordEntryId(), provider, kind, target: '', replacement: '' };
    setRows((current) => [...current, rule]);
    changed();
    requestAnimationFrame(() =>
      Array.from(document.querySelectorAll<HTMLElement>('.sw-inline-row')).find((el) => el.dataset.ruleId === rule.id)?.querySelector<HTMLTextAreaElement>('textarea')?.focus(),
    );
  };

  const remove = (row: WordEntry) => {
    if (row.target.trim()) setUndo(rows.filter((entry) => entry.target.trim()));
    setRows((current) => current.filter((entry) => entry.id !== row.id));
    changed();
  };

  const save = useCallback(async (): Promise<boolean> => {
    if (!dirty) return true;
    if (invalidPattern || invalid || busy !== null) return false;
    return runBusy('save', async (token) => {
      const result = await saveCoreSensitiveWordsSettings({ expected: saved, settings });
      if (token === session.current) applySaved(result, true);
      return true;
    }, false);
  }, [busy, dirty, invalid, invalidPattern, runBusy, saved, settings]);

  useImperativeHandle(ref, () => ({ save, discardImmediate: load }), [load, save]);

  const addLatest = async () => {
    if (busy !== null) return;
    await runBusy('cloud', async (token) => {
      const catalog = await fetchLatestSensitiveWordRules();
      if (token !== session.current) return;
      const merged = addCloudRules(rows, catalog.rules);
      setRows(merged);
      if (invalidPattern || validateWordEntries(merged)) { setError(st('cloudNotSaved')); return; }
      const result = await saveCoreSensitiveWordsSettings({ expected: saved, settings: toSettings(merged, patterns) });
      if (token === session.current) applySaved(result, true);
    }, undefined, { clearNotice: true });
  };

  const discard = async () => {
    if (dirty && !(await askConfirmation({ title: t('config.sensitiveWords.discardTitle'), message: t('config.sensitiveWords.discardMessage'), confirmText: t('common.refresh') }))) return;
    await load();
  };

  return (
    <section className="panel surface-bare config-sensitive-words-panel sw-library">
      {confirmationDialog}
      {error ? <Dialog alert size="sm" title={st('title')} onClose={() => setError('')}><p>{error}</p></Dialog> : null}
      <div className="config-panel-heading">
        <div className="config-heading-title">
          <ShieldAlert size={16} aria-hidden="true" />
          <h2 className="sr-only">{st('title')}</h2>
          <span className="sw-summary-count">{`${st('title')} · ${grouped.total}`}</span>
        </div>
        <div className="config-heading-actions">
          {undo ? (
            <button type="button" className="secondary-button compact-button ghost" disabled={busy !== null}
              onClick={() => { setRows(undo.filter((row) => row.target.trim())); setUndo(null); changed(); }}>{st('undo')}</button>
          ) : null}
          {!dirty && savedNotice ? <span className="state-pill success">{t('config.network.saved')}</span> : null}
          <button type="button" className="secondary-button compact-button sw-cloud-add" disabled={busy !== null || saved === null} onClick={() => void addLatest()}>
            <Download size={15} />{busy === 'cloud' ? st('syncing') : st('addLatest')}
          </button>
          <button type="button" className="secondary-button compact-button" disabled={busy !== null} onClick={() => void discard()}>
            <RefreshCw size={15} />{t('common.refresh')}
          </button>
          {dirty ? (
            <button type="button" className="primary-button compact-button sw-save" disabled={busy !== null || invalid !== null || invalidPattern} onClick={() => void save()}>
              <Check size={15} aria-hidden="true" />{busy === 'save' ? t('common.saving') : t('common.save')}
            </button>
          ) : null}
        </div>
      </div>

      {saved !== null ? (
        <div className="sw-provider-grid">
          {PROVIDERS.map((provider) => {
            const providerLabel = provider === 'antigravity' ? 'Antigravity' : 'Devin';
            const bucket = grouped.map[provider];
            return (
              <details className="sw-provider-section" key={provider} open>
                <summary>{providerLabel}<span className="sw-section-count">{bucket.count}</span></summary>
                <div className="sw-provider-body">
                  {KINDS.map((kind) => {
                    const group = bucket[kind];
                    const groupDuplicates = bucket.dupes[kind];
                    const duplicateHintId = `sw-duplicates-${provider}-${kind}`;
                    const label = st(kind === 'replace' ? 'replace' : provider === 'devin' ? 'systemWords' : 'obfuscate');
                    return (
                      <section className="sw-field-group" key={kind} aria-label={`${provider} ${label}`}>
                        <div className="sw-field-heading">
                          <h3>{label}</h3>
                          <SettingsHelp label={`${providerLabel} ${label}`}>{st(kind === 'replace' ? 'replacementHelp' : provider === 'devin' ? 'systemWordsHelp' : 'obfuscationHelp')}</SettingsHelp>
                        </div>
                        {groupDuplicates.length ? (
                          <div id={duplicateHintId} className="sw-duplicate-notices" aria-live="polite">
                            {groupDuplicates.map((duplicate) => (
                              <div className="sw-duplicate-notice" key={duplicate.entries[0].id}>
                                <span>
                                  <strong>{st('duplicateWord')}：{duplicate.entries[0].target.trim()}</strong>
                                  <span className="sw-duplicate-detail">×{duplicate.entries.length} · {st('caseInsensitive')}{!duplicate.canMerge ? ` · ${st('differentReplacements')}` : ''}</span>
                                </span>
                                {duplicate.canMerge ? (
                                  <button type="button" className="secondary-button compact-button" disabled={busy !== null}
                                    onClick={() => { setUndo(rows); setRows((current) => mergeDuplicateWords(current, duplicate)); changed(); }}>{st('mergeDuplicates')}</button>
                                ) : null}
                              </div>
                            ))}
                          </div>
                        ) : null}
                        {group.length ? (
                          <div className="sw-inline-list">
                            {kind === 'replace' ? (
                              <div className="sw-column-labels">
                                <span>{t('config.sensitiveWords.target')}</span>
                                <span>{t('config.sensitiveWords.replacement')}<span className="sw-field-hint">{st('emptyDeletes')}</span></span>
                              </div>
                            ) : null}
                            {group.map((row) => {
                              const isDup = duplicateIds.has(row.id);
                              return (
                                <div className={`sw-inline-row ${kind === 'replace' ? 'sw-inline-pair' : ''}`} key={row.id} data-rule-id={row.id}
                                  onBlur={(event) => { if (!row.target.trim() && !event.currentTarget.contains(event.relatedTarget)) setRows((current) => current.filter((entry) => entry.id !== row.id)); }}>
                                  <textarea className="config-network-input" rows={1} aria-label={`${provider} ${label} ${t('config.sensitiveWords.target')}`} disabled={busy !== null}
                                    aria-invalid={isDup || undefined} aria-describedby={isDup ? duplicateHintId : undefined} value={row.target} onChange={(event) => changeRule(row, 'target', event.target.value)} />
                                  {kind === 'replace' ? (
                                    <textarea className="config-network-input" rows={1} aria-label={`${provider} ${label} ${t('config.sensitiveWords.replacement')}`}
                                      placeholder={st('emptyDeletes')} disabled={busy !== null} value={row.replacement} onChange={(event) => changeRule(row, 'replacement', event.target.value)} />
                                  ) : null}
                                  <button type="button" className="secondary-button compact-button ghost" disabled={busy !== null}
                                    aria-label={`${t('common.delete')} ${row.target}`} onClick={() => remove(row)}>{t('common.delete')}</button>
                                </div>
                              );
                            })}
                          </div>
                        ) : null}
                        <div className="sw-group-footer">
                          {group.length === 0 ? <span className="sw-empty-hint">{EMPTY_HINT[locale] ?? EMPTY_HINT.zh}</span> : null}
                          <button type="button" className="secondary-button compact-button sw-add" disabled={busy !== null} onClick={() => add(provider, kind)}>
                            <Plus size={14} />{t('common.add')}
                          </button>
                        </div>
                      </section>
                    );
                  })}
                  <section className="sw-field-group" aria-label={providerLabel + ' ' + configText('sensitive_replacements.pattern_title')}>
                    <div className="sw-field-heading">
                      <h3>{configText('sensitive_replacements.pattern_title')}</h3>
                      <SettingsHelp label={providerLabel + ' RE2'}>{configText('sensitive_replacements.pattern_hint')}</SettingsHelp>
                    </div>
                    <PatternReplacementEditor value={patterns[provider]} disabled={busy !== null}
                      inputClassName="config-network-input" addButtonClassName="secondary-button compact-button sw-add" addButtonIcon
                      onChange={rules => { setPatterns(current => ({ ...current, [provider]: rules })); changed(); }} />
                  </section>
                </div>
              </details>
            );
          })}
        </div>
      ) : null}
    </section>
  );
});
