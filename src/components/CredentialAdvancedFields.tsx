import { useState } from 'react';
import { ChevronDown, Plus, Undo2, X } from 'lucide-react';
import { Switch } from './Switch';
import { AgentModelPicker } from './AgentModelPicker';
import { Select } from './Select';
import { StructuredConfigEditor } from './StructuredConfigEditor';
import type { ModelOption } from '../services/modelService';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { isRecord } from '../services/managementApi';
import { normalizeOAuthProvider } from '../services/authFiles';
import { credentialAdvancedShape } from '../services/credentialAdvancedSettings';

type Advanced = Record<string, unknown>;
type AliasRow = Record<string, unknown>;
const claudeKeys = ['cloak_mode', 'cloak_strict_mode', 'cloak_cache_user_id', 'cloak_sensitive_words', 'fingerprint_profile'] as const;

export function credentialProviderKey(name: string, provider = ''): string {
  const explicit = normalizeOAuthProvider(provider);
  if (explicit) return explicit;
  return normalizeOAuthProvider(name.trim().toLowerCase().replace(/\.json$/i, '').split('-')[0] ?? '');
}

export const showsClaudeCredentialSettings = (provider: string, advanced: Advanced): boolean =>
  provider === 'claude' || claudeKeys.some((key) => advanced[key] !== undefined);

function withoutKey(advanced: Advanced, key: string, value: unknown): Advanced {
  const next = { ...advanced };
  if (value === undefined) delete next[key]; else next[key] = value;
  return next;
}
const textValue = (value: unknown) => (typeof value === 'string' ? value : '');
const wordsValue = (value: unknown) =>
  Array.isArray(value) ? value.filter((w): w is string => typeof w === 'string').join(', ') : textValue(value);

export function CredentialAdvancedFields({
  name, provider = '', advanced, models = [], modelsLoading = false, modelsError = '', onChange, disabled = false,
}: {
  name: string; provider?: string; advanced: Advanced; models?: ModelOption[];
  modelsLoading?: boolean; modelsError?: string; onChange: (advanced: Advanced) => void; disabled?: boolean;
}) {
  const { t } = useI18n();
  const resolvedProvider = credentialProviderKey(name, provider);
  const showClaude = showsClaudeCredentialSettings(resolvedProvider, advanced);
  const aliases: AliasRow[] = Array.isArray(advanced.model_aliases) ? advanced.model_aliases.filter(isRecord) : [];
  const aliasesSet = Array.isArray(advanced.model_aliases);
  const [wordsDraft, setWordsDraft] = useState<string | null>(null);
  const [expandedAlias, setExpandedAlias] = useState<number | null>(null);
  const setField = (key: string, value: unknown) => onChange(withoutKey(advanced, key, value));

  const choice = (label: MessageKey, key: string, options: ReadonlyArray<{ value: string; label: MessageKey }>) => {
    const current = textValue(advanced[key]);
    return (
      <label className="credential-settings-field">
        <span>{t(label)}</span>
        <Select value={options.some((o) => o.value === current) ? current : ''} disabled={disabled} onChange={(e) => setField(key, e.currentTarget.value || undefined)}>
          <option value="">{t('authFiles.settings.inherit')}</option>
          {options.map((o) => <option key={o.value} value={o.value}>{t(o.label)}</option>)}
        </Select>
      </label>
    );
  };
  const boolChoice = (label: MessageKey, key: 'cloak_strict_mode' | 'cloak_cache_user_id') => (
    <label className="credential-settings-field">
      <span>{t(label)}</span>
      <Select value={advanced[key] === true ? 'true' : advanced[key] === false ? 'false' : ''} disabled={disabled}
        onChange={(e) => setField(key, e.currentTarget.value === '' ? undefined : e.currentTarget.value === 'true')}>
        <option value="">{t('authFiles.settings.inherit')}</option>
        <option value="true">{t('common.enable')}</option>
        <option value="false">{t('common.disable')}</option>
      </Select>
    </label>
  );
  const updateAlias = (index: number, patch: AliasRow) => {
    setField('model_aliases', aliases.map((row, rowIndex) => {
      if (rowIndex !== index) return row;
      const merged = { ...row, ...patch };
      Object.entries(patch).forEach(([k, v]) => { if (v === undefined) delete merged[k]; });
      return merged;
    }));
  };

  return (
    <>
      <details className="credential-settings-section credential-settings-disclosure">
        <summary><ChevronDown size={15} className="credential-settings-disclosure-chevron" aria-hidden="true" /><span>{t('authFiles.policy.title')}</span></summary>
        <p className="credential-settings-lead">{t('authFiles.policy.hint')}</p>
        <StructuredConfigEditor
          shape={{
            type: 'object',
            fields: Object.fromEntries(['request_retry', 'request_scoped_errors', ...(resolvedProvider === 'xai' ? ['using_api'] : [])]
              .map((key) => [key, credentialAdvancedShape.fields![key]])),
          }}
          value={advanced} disabled={disabled} onChange={(value) => { if (isRecord(value)) onChange(value); }}
        />
      </details>
      <section className="credential-settings-section">
        <h3>{t('authFiles.settings.aliases')}</h3>
        <p className="credential-settings-lead">{t('authFiles.settings.aliasesHint')}</p>
        {aliases.length ? (
          <div className="credential-alias-list">
            {aliases.map((row, index) => {
              const expanded = expandedAlias === index;
              return (
                <div className="credential-alias-card" key={index}>
                  <div className="credential-alias-row">
                    <AgentModelPicker models={models} value={textValue(row.name)} loading={modelsLoading} error={modelsError} disabled={disabled}
                      editable={{ label: t('authFiles.settings.aliasUpstream'), placeholder: t('authFiles.settings.aliasModelPlaceholder'), maxLength: 240 }}
                      menuClassName="credential-model-menu" onChange={(v) => updateAlias(index, { name: v })} />
                    <input aria-label={t('authFiles.settings.aliasClient')} placeholder={t('authFiles.settings.aliasClient')} value={textValue(row.alias)}
                      disabled={disabled} autoComplete="off" spellCheck={false} maxLength={240} onChange={(e) => updateAlias(index, { alias: e.currentTarget.value })} />
                    <div className="credential-alias-row-actions">
                      <button type="button" className="icon-button quiet" disabled={disabled} aria-expanded={expanded}
                        aria-label={expanded ? t('appUpdate.notes.collapse') : t('appUpdate.notes.expand')}
                        onClick={() => setExpandedAlias(expanded ? null : index)}>
                        <ChevronDown size={15} className={expanded ? 'is-expanded' : ''} />
                      </button>
                      <button type="button" className="icon-button quiet" disabled={disabled} aria-label={t('authFiles.settings.aliasRemove', { index: index + 1 })}
                        onClick={() => { setExpandedAlias((c) => (c === index ? null : c !== null && c > index ? c - 1 : c)); setField('model_aliases', aliases.filter((_, i) => i !== index)); }}>
                        <X size={15} />
                      </button>
                    </div>
                  </div>
                  {expanded ? (
                    <div className="credential-alias-details surface-sunken">
                      <label className="credential-settings-field">
                        <span>{t('authFiles.settings.aliasDisplay')}</span>
                        <input value={textValue(row['display-name'])} disabled={disabled} autoComplete="off" spellCheck={false}
                          onChange={(e) => updateAlias(index, { 'display-name': e.currentTarget.value.trim() ? e.currentTarget.value : undefined })} />
                      </label>
                      <div className="credential-alias-checks">
                        <label><Switch checked={row.fork === true} disabled={disabled} onChange={(e) => updateAlias(index, { fork: e.currentTarget.checked })} />{t('authFiles.settings.aliasFork')}</label>
                        <label><Switch checked={row['force-mapping'] === true} disabled={disabled} onChange={(e) => updateAlias(index, { 'force-mapping': e.currentTarget.checked })} />{t('authFiles.settings.aliasForce')}</label>
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        ) : aliasesSet ? <p className="credential-settings-lead">{t('authFiles.settings.aliasCleared')}</p> : null}
        <div className="credential-settings-inline-actions">
          <button type="button" className="secondary-button compact-button" disabled={disabled} onClick={(e) => {
            const scroller = e.currentTarget.closest('.credential-settings-body');
            const top = scroller?.scrollTop ?? 0;
            setField('model_aliases', [...aliases, { name: '', alias: '' }]);
            requestAnimationFrame(() => { if (scroller) scroller.scrollTop = top; });
          }}><Plus size={14} />{t('authFiles.settings.aliasAdd')}</button>
          {aliasesSet ? <button type="button" className="secondary-button compact-button" disabled={disabled} onClick={() => setField('model_aliases', undefined)}><Undo2 size={14} />{t('authFiles.settings.aliasInherit')}</button> : null}
        </div>
      </section>
      {showClaude ? (
        <section className="credential-settings-section">
          <h3>{t('authFiles.settings.claude')}</h3>
          <p className="credential-settings-lead">{t('authFiles.settings.claudeHint')}</p>
          <div className="credential-settings-grid">
            {choice('authFiles.settings.cloak_mode', 'cloak_mode', [
              { value: 'auto', label: 'authFiles.settings.cloak_mode.auto' },
              { value: 'always', label: 'authFiles.settings.cloak_mode.always' },
              { value: 'never', label: 'authFiles.settings.cloak_mode.never' },
            ])}
            {boolChoice('authFiles.settings.cloak_strict_mode', 'cloak_strict_mode')}
            {boolChoice('authFiles.settings.cloak_cache_user_id', 'cloak_cache_user_id')}
            {choice('authFiles.settings.fingerprint_profile', 'fingerprint_profile', [
              { value: 'claude-code-cli', label: 'authFiles.settings.fingerprint_profile.claude-code-cli' },
              { value: 'oauth-cli', label: 'authFiles.settings.fingerprint_profile.oauth-cli' },
            ])}
            <label className="credential-settings-field credential-settings-span">
              <span>{t('authFiles.settings.cloak_sensitive_words')}</span>
              <input value={wordsDraft ?? wordsValue(advanced.cloak_sensitive_words)} disabled={disabled} autoComplete="off" spellCheck={false}
                placeholder={t('authFiles.settings.cloakWordsPlaceholder')} onBlur={() => setWordsDraft(null)}
                onChange={(e) => {
                  const text = e.currentTarget.value;
                  setWordsDraft(text);
                  const words = text.split(',').map((w) => w.trim()).filter(Boolean);
                  setField('cloak_sensitive_words', words.length ? words : undefined);
                }} />
              <small>{t('authFiles.settings.cloakWordsHint')}</small>
            </label>
          </div>
        </section>
      ) : null}
      <section className="credential-settings-section">
        <div className="credential-settings-grid">
          <label className="credential-settings-field">
            <span>{t('authFiles.settings.timezone')}</span>
            <input value={textValue(advanced.timezone)} disabled={disabled} autoComplete="off" spellCheck={false} placeholder={t('authFiles.settings.timezoneHint')}
              onChange={(e) => setField('timezone', e.currentTarget.value)} onBlur={(e) => setField('timezone', e.currentTarget.value.trim() || undefined)} />
            <small>{t('authFiles.settings.timezoneHint')}</small>
          </label>
        </div>
      </section>
    </>
  );
}

export function headerEntries(value: string): Array<{ name: string; value: string }> | null {
  let parsed: unknown;
  try { parsed = JSON.parse(value.trim() || '{}'); } catch { return null; }
  if (!isRecord(parsed) || Object.values(parsed).some((item) => typeof item !== 'string')) return null;
  return Object.entries(parsed).map(([name, item]) => ({ name, value: String(item) }));
}

export function CredentialHeadersEditor({ value, onChange, disabled = false }: { value: string; onChange: (value: string) => void; disabled?: boolean }) {
  const { t } = useI18n();
  const parsed = headerEntries(value);
  const [rows, setRows] = useState<Array<{ name: string; value: string }> | null>(null);
  const visible = rows ?? parsed ?? [];
  const write = (next: Array<{ name: string; value: string }>) => {
    setRows(next);
    const headers: Record<string, string> = {};
    for (const row of next) if (row.name.trim() || row.value.trim()) headers[row.name] = row.value;
    onChange(JSON.stringify(headers, null, 2));
  };
  if (parsed === null) {
    return (
      <label className="credential-settings-field">
        <span>{t('authFiles.settings.headers')} <code>headers</code></span>
        <textarea className="credential-settings-json" rows={5} value={value} disabled={disabled} spellCheck={false} autoComplete="off" onChange={(e) => onChange(e.currentTarget.value)} />
        <small>{t('authFiles.settings.headersHint')}</small>
      </label>
    );
  }
  return (
    <div className="credential-settings-field">
      <span>{t('authFiles.settings.headers')}</span>
      {visible.length ? (
        <div className="credential-header-list">
          {visible.map((row, index) => (
            <div className="credential-header-row" key={index}>
              <input aria-label={t('authFiles.settings.headerName')} value={row.name} disabled={disabled} autoComplete="off" spellCheck={false} placeholder={t('authFiles.settings.headerName')}
                onChange={(e) => write(visible.map((item, i) => (i === index ? { ...item, name: e.currentTarget.value } : item)))} />
              <input aria-label={t('authFiles.settings.headerValue')} value={row.value} disabled={disabled} autoComplete="off" spellCheck={false} placeholder={t('authFiles.settings.headerValue')}
                onChange={(e) => write(visible.map((item, i) => (i === index ? { ...item, value: e.currentTarget.value } : item)))} />
              <button type="button" className="icon-button quiet" disabled={disabled} aria-label={t('authFiles.settings.headerRemove', { name: row.name || String(index + 1) })}
                onClick={() => write(visible.filter((_, i) => i !== index))}><X size={15} /></button>
            </div>
          ))}
        </div>
      ) : <p className="credential-settings-lead">{t('authFiles.settings.headersEmpty')}</p>}
      <div className="credential-settings-inline-actions">
        <button type="button" className="secondary-button compact-button" disabled={disabled} onClick={() => write([...visible, { name: '', value: '' }])}><Plus size={14} />{t('authFiles.settings.headerAdd')}</button>
      </div>
      <small>{t('authFiles.settings.headersRowHint')}</small>
    </div>
  );
}
