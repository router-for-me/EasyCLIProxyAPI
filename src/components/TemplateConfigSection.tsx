import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState } from 'react';
import { Check, ChevronRight, ExternalLink, Eye, EyeOff, RotateCcw } from 'lucide-react';
import { Notice } from './Notice';
import { Switch } from './Switch';
import { SettingsHelp } from './SettingsHelp';
import { Select } from './Select';
import { onConfigFilesChanged } from '../services/events';
import {
  getExtendedCoreConfig, saveExtendedCoreConfig, applyTemplateChanges, draftTemplateField,
  readTemplatePath, templateFieldKey, templateFieldValidation, templateFieldSaveValue,
  type TemplateConfigChange, type TemplateConfigDraft, type TemplateConfigField,
  type TemplateConfigGroup, type TemplateText,
} from '../services/templateConfig';
import { restartCoreProcess } from '../services/coreLifecycle';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { settingsMessages } from '../services/settingsNavigation';
import { openExternalUrl } from '../services/appSettings';
import { open } from '../services/platform';
import { useI18n } from '../i18n';
import { templateMessages, templateText } from '../i18n/templateConfig';
import { useCoreRuntime } from '../coreRuntime';
import '../styles/template-config.css';

const restartHint = { zh: '需重启内核', en: 'Core restart required', ptBR: 'É necessário reiniciar o núcleo', ja: 'コアの再起動が必要' } satisfies TemplateText;
const collapseLabel = { zh: '收起', en: 'Collapse', ptBR: 'Recolher', ja: '閉じる' } satisfies TemplateText;
const emptyStructuredLabel = { zh: '未配置', en: 'Not configured', ptBR: 'Não configurado', ja: '未設定' } satisfies TemplateText;
const countStructuredItems = (v: unknown) => (Array.isArray(v) ? v.length : v && typeof v === 'object' ? Object.keys(v as Record<string, unknown>).length : 0);

export type TemplateConfigSectionHandle = { saveAllDirtyGroups: () => Promise<boolean>; discardAllDirtyGroups: () => void };

export const TemplateConfigSection = forwardRef<TemplateConfigSectionHandle, {
  groups: readonly TemplateConfigGroup[]; visibleGroups?: readonly string[]; onDirtyGroupsChange?: (groupIds: readonly string[]) => void;
}>(function TemplateConfigSection({ groups, visibleGroups, onDirtyGroupsChange }, ref) {
  const { locale, t } = useI18n();
  const external = Boolean(selectedRemoteEndpoint());
  const { status, publishStatus, refreshStatus } = useCoreRuntime();
  const [config, setConfig] = useState<Record<string, unknown> | null>(null);
  const [drafts, setDrafts] = useState<Record<string, TemplateConfigDraft>>({});
  const [loadError, setLoadError] = useState('');
  const [groupErrors, setGroupErrors] = useState<Record<string, string>>({});
  const [saved, setSaved] = useState<Record<string, boolean>>({});
  const [restartNeeded, setRestartNeeded] = useState(false);
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  const [openDetails, setOpenDetails] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const mounted = useRef(true);
  const revision = useRef(0);
  const reportedDirtyGroups = useRef<string | null>(null);
  const tr = (message: keyof typeof templateMessages) => templateText(templateMessages[message], locale);

  useEffect(() => {
    if (!onDirtyGroupsChange) return;
    const dirtyGroups = groups.filter((g) => g.fields.some((f) => drafts[templateFieldKey(f.path)])).map((g) => g.id);
    const sig = dirtyGroups.join('\0');
    if (reportedDirtyGroups.current === sig) return;
    reportedDirtyGroups.current = sig;
    onDirtyGroupsChange(dirtyGroups);
  }, [drafts, groups, onDirtyGroupsChange]);

  const reload = useCallback(async () => {
    const request = ++revision.current;
    try {
      const value = await getExtendedCoreConfig();
      if (mounted.current && request === revision.current) { setConfig(value); setLoadError(''); }
    } catch (error) {
      if (mounted.current && request === revision.current) setLoadError(String(error));
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    let disposed = false;
    let stop: (() => void) | undefined;
    void reload();
    void onConfigFilesChanged(() => { if (!disposed) void reload(); })
      .then((unlisten) => { if (!disposed) stop = unlisten; else unlisten(); })
      .catch((error) => { if (!disposed) setLoadError(String(error)); });
    return () => { disposed = true; mounted.current = false; ++revision.current; stop?.(); };
  }, [reload]);

  const changeField = (group: TemplateConfigGroup, field: TemplateConfigField, value: unknown, remove = false) => {
    if (!config) return;
    const key = templateFieldKey(field.path);
    setDrafts((prev) => {
      const next = { ...prev };
      const draft = draftTemplateField(field, config, prev[key], value, remove);
      if (draft) next[key] = draft; else delete next[key];
      return next;
    });
    setGroupErrors((prev) => ({ ...prev, [group.id]: '' }));
    setSaved((prev) => ({ ...prev, [group.id]: false }));
  };

  const discardGroup = (group: TemplateConfigGroup) => {
    setDrafts((prev) => { const next = { ...prev }; for (const f of group.fields) delete next[templateFieldKey(f.path)]; return next; });
    setGroupErrors((prev) => ({ ...prev, [group.id]: '' }));
    setSaved((prev) => ({ ...prev, [group.id]: false }));
  };

  const discardAllDirtyGroups = useCallback(() => { setDrafts({}); setGroupErrors({}); setSaved({}); }, []);

  const saveGroups = useCallback(async (targetGroups: readonly TemplateConfigGroup[], busyKey: string): Promise<boolean> => {
    if (!config || busy) return false;
    const activeGroups = targetGroups.filter((g) => g.fields.some((f) => drafts[templateFieldKey(f.path)]));
    if (!activeGroups.length) return true;
    const changes: TemplateConfigChange[] = [];
    const nextErrors: Record<string, string> = {};
    for (const group of activeGroups) {
      const groupChanges: TemplateConfigChange[] = [];
      for (const field of group.fields) {
        const draft = drafts[templateFieldKey(field.path)];
        if (!draft) continue;
        const error = !draft.remove && templateFieldValidation(field, draft.value);
        if (error) { nextErrors[group.id] = `${templateText(field.label, locale)}: ${templateText(error, locale)}`; break; }
        groupChanges.push({ ...draft, path: [...field.path], value: draft.remove ? null : templateFieldSaveValue(field, draft.value) });
      }
      if (!nextErrors[group.id] && groupChanges.length) {
        const groupError = group.validate?.(applyTemplateChanges(config, [...changes, ...groupChanges]));
        if (groupError) nextErrors[group.id] = templateText(groupError, locale);
        else changes.push(...groupChanges);
      }
    }
    if (Object.keys(nextErrors).length > 0) { setGroupErrors((prev) => ({ ...prev, ...nextErrors })); return false; }
    if (!changes.length) return true;
    setBusy(busyKey);
    setGroupErrors(busyKey === 'all' ? {} : (prev) => ({ ...prev, [busyKey]: '' }));
    try {
      const result = await saveExtendedCoreConfig({ changes });
      ++revision.current;
      setConfig(result.config); setLoadError('');
      setDrafts((prev) => { const next = { ...prev }; for (const c of changes) delete next[templateFieldKey(c.path)]; return next; });
      setSaved((prev) => { const next = { ...prev }; for (const g of activeGroups) next[g.id] = true; return next; });
      if (result.restartRequired) setRestartNeeded(true);
      return true;
    } catch (error) {
      const errId = busyKey === 'all' ? activeGroups[0]?.id : busyKey;
      if (errId) setGroupErrors((prev) => ({ ...prev, [errId]: String(error) }));
      await reload();
      return false;
    } finally { if (mounted.current) setBusy(null); }
  }, [busy, config, drafts, locale, reload]);

  const saveAllDirtyGroups = useCallback(() => saveGroups(groups, 'all'), [groups, saveGroups]);
  useImperativeHandle(ref, () => ({ saveAllDirtyGroups, discardAllDirtyGroups }), [saveAllDirtyGroups, discardAllDirtyGroups]);

  const restart = async () => {
    setBusy('restart');
    try { publishStatus(await restartCoreProcess()); setRestartNeeded(false); setLoadError(''); }
    catch (error) { setLoadError(String(error)); await refreshStatus(); }
    finally { setBusy(null); }
  };

  const chooseDirectory = async (group: TemplateConfigGroup, field: TemplateConfigField) => {
    setBusy('directory');
    try {
      const selected = await open({ directory: true, multiple: false, title: templateText(field.label, locale) });
      if (mounted.current && typeof selected === 'string') changeField(group, field, selected);
    } catch (error) {
      if (mounted.current) setGroupErrors((prev) => ({ ...prev, [group.id]: String(error) }));
    } finally { if (mounted.current) setBusy(null); }
  };

  const control = (group: TemplateConfigGroup, field: TemplateConfigField, value: unknown, id: string, invalid: boolean) => {
    const disabled = busy !== null || config === null;
    const onChange = (next: unknown) => changeField(group, field, next);
    const common = { id, disabled, 'aria-invalid': invalid || undefined, 'aria-describedby': invalid ? `${id}-error` : undefined };
    if (field.type === 'custom' && field.render) return field.render({ value, onChange, disabled, id });
    if (field.type === 'boolean') return <Switch {...common} checked={value === true} onChange={(e) => onChange(e.currentTarget.checked)} />;
    if (field.type === 'select') {
      const selected = field.options?.findIndex((o) => Object.is(o.value, value)) ?? -1;
      return (
        <Select {...common} className="config-network-input" value={String(selected)} onChange={(e) => onChange(field.options?.[Number(e.currentTarget.value)]?.value)}>
          {selected < 0 ? <option value="-1">{String(value ?? '')}</option> : null}
          {field.options?.map((o, i) => <option key={i} value={String(i)}>{templateText(o.label, locale)}</option>)}
        </Select>
      );
    }
    if (field.type === 'string-list' || field.type === 'json') {
      return (
        <textarea {...common} className="config-network-input template-config-textarea" rows={field.rows ?? (field.type === 'json' ? 6 : 3)}
          value={field.type === 'string-list' ? (Array.isArray(value) ? value.join('\n') : '') : (typeof value === 'string' ? value : JSON.stringify(value ?? {}, null, 2))}
          placeholder={field.placeholder}
          onChange={(e) => onChange(field.type === 'string-list' ? e.currentTarget.value.split('\n') : e.currentTarget.value)}
          onBlur={() => {
            if (field.type === 'string-list' && Array.isArray(value)) {
              const clean = value.map(String).map((item) => item.trim()).filter(Boolean);
              if (JSON.stringify(clean) !== JSON.stringify(value)) onChange(clean);
            }
          }} />
      );
    }
    const input = (
      <input {...common} className="config-network-input" type={field.type === 'number' ? 'number' : field.sensitive && !revealed[id] ? 'password' : 'text'}
        autoComplete={field.sensitive ? 'new-password' : undefined} min={field.min} max={field.max} step={field.step ?? 1}
        placeholder={field.placeholder} value={typeof value === 'string' || typeof value === 'number' ? value : ''}
        onChange={(e) => onChange(field.type === 'number' && e.currentTarget.value !== '' ? Number(e.currentTarget.value) : e.currentTarget.value)} />
    );
    const secret = field.sensitive ? (
      <div className="config-secret-input template-config-secret">
        {input}
        <button type="button" className={`icon-button quiet config-secret-toggle${revealed[id] ? ' is-revealed' : ''}`} disabled={disabled}
          aria-pressed={Boolean(revealed[id])} onClick={() => setRevealed((p) => ({ ...p, [id]: !p[id] }))}
          title={t(revealed[id] ? 'config.keys.hide' : 'config.keys.show')} aria-label={t(revealed[id] ? 'config.keys.hide' : 'config.keys.show')}>
          {revealed[id] ? <Eye size={16} strokeWidth={1.75} aria-hidden="true" /> : <EyeOff size={16} strokeWidth={1.75} aria-hidden="true" />}
        </button>
      </div>
    ) : input;
    if (field.link) {
      const link = field.link;
      return (
        <div className="template-config-directory">
          {secret}
          <button type="button" className="secondary-button compact-button" onClick={() => void openExternalUrl({ url: link.url }).catch((e) => setGroupErrors((p) => ({ ...p, [group.id]: String(e) })))}>
            <ExternalLink size={15} aria-hidden="true" />{templateText(link.label, locale)}
          </button>
        </div>
      );
    }
    return field.directory ? (
      <div className="template-config-directory">
        {secret}
        <button type="button" className="secondary-button compact-button" disabled={disabled || external}
          title={external ? t('remote.serverFilePath') : undefined} onClick={() => void chooseDirectory(group, field)}
          aria-label={`${tr('chooseDirectory')}: ${templateText(field.label, locale)}`}>{tr('chooseDirectory')}</button>
      </div>
    ) : secret;
  };

  const formatCount = (n: number) => n <= 0 ? templateText(emptyStructuredLabel, locale)
    : locale === 'tr' ? `${n} öğe yapılandırıldı`
    : locale === 'en' ? `${n} configured` : locale === 'pt-BR' ? (n === 1 ? '1 configurado' : `${n} configurados`)
    : locale === 'ja' ? `${n} 件設定済み` : `已配置 ${n} 项`;

  const visible = groups.filter((g) => !visibleGroups || visibleGroups.includes(g.id));
  return (
    <div className="template-config-section" hidden={visible.length === 0}>
      {loadError ? <Notice tone="error" icon={false} className="template-config-notice" action={<button type="button" className="secondary-button compact-button" disabled={busy !== null} onClick={() => void reload()}>{tr('reload')}</button>}>{loadError}</Notice> : null}
      {!config && !loadError ? <p role="status">{tr('loading')}</p> : null}
      {restartNeeded ? <Notice tone="info" icon={false} className="template-config-notice" action={!external && status?.running ? <button type="button" className="secondary-button compact-button" disabled={busy !== null} onClick={() => void restart()}>{tr('restartNow')}</button> : undefined}>{external ? templateText(settingsMessages.externalRestart, locale) : tr('restart')}</Notice> : null}
      {groups.map((group) => {
        const dirty = group.fields.some((f) => drafts[templateFieldKey(f.path)]);
        const needsRestart = group.fields.some((f) => f.restart);
        const isSaving = busy === group.id || (busy === 'all' && dirty);
        return (
          <section key={group.id} id={`config-group-${group.id}`} tabIndex={-1}
            className={`config-card template-config-card${group.fields.some((f) => ['custom', 'json', 'string-list'].includes(f.type)) ? ' config-settings-wide' : ''}${dirty ? ' template-config-card-dirty' : ''}`}
            hidden={!visible.includes(group)} aria-labelledby={`template-group-${group.id}`}>
            <div className="template-config-heading">
              <div className="template-config-heading-main">
                <h3 id={`template-group-${group.id}`}>{templateText(group.title, locale)}</h3>
                {group.description ? <SettingsHelp label={templateText(group.title, locale)}>{templateText(group.description, locale)}</SettingsHelp> : null}
              </div>
              <div className="template-config-heading-actions">
                {needsRestart ? <span className="template-config-restart-hint"><RotateCcw size={12} aria-hidden="true" />{templateText(restartHint, locale)}</span> : null}
                {dirty ? (
                  <div className="template-config-inline-actions">
                    <button type="button" className="secondary-button compact-button" disabled={busy !== null} onClick={() => discardGroup(group)}>{tr('discard')}</button>
                    <button type="button" className="primary-button compact-button" disabled={busy !== null || !config} onClick={() => void saveGroups([group], group.id)}>
                      <Check size={15} aria-hidden="true" />{isSaving ? tr('saving') : t('common.save')}
                    </button>
                  </div>
                ) : saved[group.id] ? <span className="state-pill success" role="status">{tr('saved')}</span> : null}
              </div>
            </div>
            <div className="template-config-fields">
              {group.fields.map((field, index) => {
                const key = templateFieldKey(field.path);
                const original = readTemplatePath(config, field.path);
                const draft = drafts[key];
                const exists = draft ? !draft.remove : original.exists;
                const value = draft && !draft.remove ? draft.value : draft?.remove || !original.exists ? field.defaultValue : original.value;
                const validation = draft && !draft.remove ? templateFieldValidation(field, value) : null;
                const id = `template-${group.id}-${index}`;
                const fieldLabel = templateText(field.label, locale);
                const description = [templateText(field.description, locale), field.type === 'string-list' ? tr('list') : ''].filter(Boolean).join(' ');
                const resetLabel = `${tr('default')}: ${fieldLabel}`;
                const tools = (
                  <>
                    {description ? <SettingsHelp label={fieldLabel}>{description}</SettingsHelp> : null}
                    {exists ? <button type="button" className="icon-button quiet ghost tiny-button template-config-reset" disabled={busy !== null || !config} title={resetLabel} aria-label={resetLabel} onClick={() => changeField(group, field, null, true)}><RotateCcw size={14} aria-hidden="true" /></button> : null}
                  </>
                );
                const isCustom = field.type === 'custom';
                const isWide = isCustom || field.type === 'json' || field.type === 'string-list';
                const isOpen = Boolean(openDetails[id]);
                const itemCount = isCustom ? countStructuredItems(value) : 0;
                return (
                  <div key={key} id={`template-field-${group.id}-${index}`} data-field-type={field.type} tabIndex={-1}
                    className={`template-config-field${isWide ? ' template-config-field-wide' : ''}${field.type === 'boolean' ? ' template-config-toggle' : ''}${draft ? ' template-config-field-dirty' : ''}`}>
                    {isCustom ? (
                      <details className="surface-section template-config-custom" open={isOpen}
                        onToggle={(e) => { const next = e.currentTarget.open; setOpenDetails((p) => (p[id] === next ? p : { ...p, [id]: next })); }}>
                        <summary className="template-config-custom-summary" aria-labelledby={`${id}-label ${id}-edit`} aria-describedby={validation ? `${id}-error` : undefined}>
                          <span className="template-config-custom-title-wrap">
                            <ChevronRight size={15} className="template-config-custom-chevron" aria-hidden="true" />
                            <span id={`${id}-label`} className="template-config-custom-title">{fieldLabel}</span>
                            <span className={`template-config-custom-badge${itemCount > 0 ? ' is-active' : ''}`}>{formatCount(itemCount)}</span>
                          </span>
                          <span className="template-config-custom-meta">
                            {description || exists ? (
                              <span className="template-config-custom-tools" onClick={(e) => e.stopPropagation()}
                                onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') e.stopPropagation(); }}>{tools}</span>
                            ) : null}
                            <span id={`${id}-edit`} className="template-config-custom-action">{isOpen ? templateText(collapseLabel, locale) : tr('editDetails')}</span>
                          </span>
                        </summary>
                        <div className="template-config-control" role="group" aria-labelledby={`${id}-label`}>{control(group, field, value, id, Boolean(validation))}</div>
                      </details>
                    ) : (
                      <>
                        <div className="template-config-label"><label htmlFor={id}>{fieldLabel}</label><div className="template-config-label-tools">{tools}</div></div>
                        <div className="template-config-control">{control(group, field, value, id, Boolean(validation))}</div>
                        {field.link?.hint ? <small className="template-config-link-hint">{templateText(field.link.hint, locale)}</small> : null}
                      </>
                    )}
                    {validation ? <small id={`${id}-error`} className="template-config-error" role="alert">{templateText(validation, locale)}</small> : null}
                  </div>
                );
              })}
            </div>
            {groupErrors[group.id] ? <Notice tone="error" variant="text">{groupErrors[group.id]}</Notice> : null}
          </section>
        );
      })}
    </div>
  );
});
