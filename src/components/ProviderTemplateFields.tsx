import type { ReactNode } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Checkbox } from './Checkbox';
import { Select } from './Select';
import { useI18n } from '../i18n';
import { providerText, type ProviderTemplateMessage } from '../i18n/providerTemplate';
import { isRecord, readString } from '../services/managementApi';
import '../styles/provider-template.css';

type Value = Record<string, unknown>;
type Change = (value: Value) => void;
type FieldKind = 'boolean' | 'text' | 'number' | 'lines' | 'select';
type FieldSpec = { field: string; label: ProviderTemplateMessage; kind?: FieldKind; hint?: ProviderTemplateMessage };

const changed = (value: Value, field: string, next: unknown): Value => {
  const result = { ...value };
  if (next === undefined) delete result[field]; else result[field] = next;
  return result;
};
const lines = (value: unknown) => (Array.isArray(value) ? value.map(String).join('\n') : '');
const ERROR_ACTIONS = ['stop', 'stop-and-cooldown', 'continue', 'continue-and-cooldown'] as const;

const THINKING_SPECS: readonly FieldSpec[] = [
  { field: 'levels', label: 'levels', kind: 'lines', hint: 'linesHint' },
  { field: 'min', label: 'min', kind: 'number' },
  { field: 'max', label: 'max', kind: 'number' },
  { field: 'zero-allowed', label: 'zero' },
  { field: 'dynamic-allowed', label: 'dynamic' },
];
const OPENAI_MODEL_SPECS: readonly FieldSpec[] = [
  { field: 'image', label: 'image', hint: 'imageHint' },
  { field: 'input-modalities', label: 'input', kind: 'lines', hint: 'linesHint' },
  { field: 'output-modalities', label: 'output', kind: 'lines', hint: 'linesHint' },
  { field: 'use-max-completion-tokens', label: 'completion' },
];

export function ProviderField({ value, onChange, field, label, kind = 'boolean', initial, hint, choices }: {
  value: Value; onChange: Change; field: string; label: ProviderTemplateMessage;
  kind?: FieldKind; initial?: unknown; hint?: ProviderTemplateMessage; choices?: { value: string; label: string }[];
}) {
  const { locale } = useI18n();
  const p = (key: ProviderTemplateMessage) => providerText(key, locale);
  const current = value[field];
  const enabled = current != null;
  const set = (next: unknown) => onChange(changed(value, field, next));
  return (
    <div className="provider-template-field">
      {kind === 'boolean' ? (
        <label>
          <span>{p(label)}</span>
          <Select aria-label={p(label)} value={enabled ? String(current) : ''} onChange={(e) => set(e.currentTarget.value === '' ? undefined : e.currentTarget.value === 'true')}>
            <option value="">{p('inherit')}</option><option value="true">{p('enabled')}</option><option value="false">{p('disabled')}</option>
          </Select>
        </label>
      ) : (
        <>
          <label className="provider-template-toggle">
            <Checkbox checked={enabled} onChange={(e) => set(e.currentTarget.checked ? structuredClone(initial ?? (kind === 'number' ? 0 : kind === 'lines' ? [] : '')) : undefined)} />
            <span>{p(label)}</span>
          </label>
          {enabled ? (kind === 'lines' ? (
            <textarea aria-label={p(label)} rows={3} value={lines(current)}
              onChange={(e) => set(e.currentTarget.value.split(/\r?\n/))}
              onBlur={(e) => set(e.currentTarget.value.split(/\r?\n/).map((l) => l.trim()).filter(Boolean))} />
          ) : kind === 'select' ? (
            <Select aria-label={p(label)} value={String(current)} onChange={(e) => set(e.currentTarget.value)}>
              {!choices?.some((c) => c.value === current) ? <option value={String(current)}>{String(current)}</option> : null}
              {choices?.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}
            </Select>
          ) : (
            <input aria-label={p(label)} type={kind} step={kind === 'number' ? '1' : undefined} value={String(current)}
              onChange={(e) => set(kind === 'number' && e.currentTarget.value !== '' ? Number(e.currentTarget.value) : e.currentTarget.value)} />
          )) : null}
        </>
      )}
      {hint ? <small>{p(hint)}</small> : null}
    </div>
  );
}

export function ProviderErrorRules({ value, onChange, inherited }: { value: Value; onChange: Change; inherited?: unknown }) {
  const { locale } = useI18n();
  const p = (key: ProviderTemplateMessage) => providerText(key, locale);
  const field = 'request-scoped-errors';
  const rules = Array.isArray(value[field]) ? value[field] as unknown[] : [];
  const set = (next: unknown) => onChange(changed(value, field, next));
  return (
    <details className="provider-template-section surface-frame">
      <summary>{p('errors')}{value[field] != null ? ` · ${rules.length}` : ''}</summary>
      <p className="provider-group-hint">{p('errorsHint')}</p>
      <label className="provider-template-toggle">
        <Checkbox checked={value[field] != null} onChange={(e) => set(e.currentTarget.checked ? structuredClone(inherited ?? []) : undefined)} />
        <span>{p('configure')}</span>
      </label>
      {value[field] != null ? (
        <div className="provider-template-rules">
          {rules.map((raw, index) => {
            const rule = isRecord(raw) ? raw : {};
            const update = (next: Value) => set(rules.map((item, i) => (i === index ? next : item)));
            const actionVal = readString(rule, 'action');
            return (
              <fieldset key={index} className="provider-template-rule surface-frame">
                <legend>{index + 1}</legend>
                <div className="provider-template-grid">
                  <label><span>{p('status')}</span><input aria-label={p('status')} type="number" min="100" max="599" step="1" value={String(rule.status ?? '')} onChange={(e) => update({ ...rule, status: e.currentTarget.value === '' ? '' : Number(e.currentTarget.value) })} /></label>
                  <label><span>{p('action')}</span><Select aria-label={p('action')} value={actionVal} onChange={(e) => update({ ...rule, action: e.currentTarget.value })}>
                    {!ERROR_ACTIONS.some((a) => a === rule.action) ? <option value={actionVal}>{actionVal}</option> : null}
                    {ERROR_ACTIONS.map((a) => <option key={a} value={a}>{p(a)}</option>)}
                  </Select></label>
                  <ProviderField value={rule} onChange={update} field="match" label="match" kind="lines" />
                  <ProviderField value={rule} onChange={update} field="match-regexr" label="regex" kind="lines" />
                </div>
                <button type="button" className="secondary-button compact-button" onClick={() => set(rules.filter((_, i) => i !== index))}><Trash2 size={14} />{p('remove')}</button>
              </fieldset>
            );
          })}
          <button type="button" className="secondary-button compact-button" onClick={() => set([...rules, { status: 400, action: 'stop' }])}><Plus size={14} />{p('addRule')}</button>
        </div>
      ) : null}
    </details>
  );
}

export function ProviderGroupTemplateFields({ value, onChange, section, includeErrors = true }: { value: Value; onChange: Change; section: string; includeErrors?: boolean }) {
  return (
    <div className="provider-template-fields">
      <ProviderField value={value} onChange={onChange} field="request-retry" label="retry" kind="number" initial={0} hint="retryHint" />
      {section === 'openai-compatibility' ? <ProviderField value={value} onChange={onChange} field="support-prompt-cache-key" label="promptCache" /> : null}
      {includeErrors && section !== 'vertex-api-key' ? <ProviderErrorRules value={value} onChange={onChange} /> : null}
    </div>
  );
}

export function ProviderKeyTemplateFields({ value, onChange, section, inherited }: { value: Value; onChange: Change; section: string; inherited: Value }) {
  const { locale } = useI18n();
  return (
    <div className="provider-template-fields">
      {!['vertex-api-key', 'openai-compatibility'].includes(section) ? <ProviderErrorRules value={value} onChange={onChange} inherited={inherited['request-scoped-errors']} /> : null}
      {section === 'codex-api-key' ? (
        <div className="provider-template-grid">
          <ProviderField value={value} onChange={onChange} field="disable-codex-cloaking" label="noCloak" />
          <ProviderField value={value} onChange={onChange} field="alpha-search" label="alpha" />
        </div>
      ) : null}
      {section === 'claude-api-key' ? (
        <div className="provider-template-grid">
          <ProviderField value={value} onChange={onChange} field="rebuild-mid-system-message" label="rebuild" />
          <ProviderField value={value} onChange={onChange} field="fingerprint-profile" label="fingerprint" kind="select" choices={[{ value: '', label: providerText('caller', locale) }, { value: 'claude-code-cli', label: 'Claude Code CLI' }]} />
          <ProviderField value={value} onChange={onChange} field="experimental-cch-signing" label="cch" hint="deprecated" />
        </div>
      ) : null}
    </div>
  );
}

export function ProviderModelFields({ value, onChange, section, children }: { value: Value; onChange: Change; section: string; children?: ReactNode }) {
  const { locale } = useI18n();
  const thinking = isRecord(value.thinking) ? value.thinking : {};
  const setThinking = (next: Value) => onChange({ ...value, thinking: next });
  const specs: FieldSpec[] = [
    { field: 'display-name', label: 'display', kind: 'text' },
    ...(section !== 'vertex-api-key' ? [{ field: 'max-context-length', label: 'context' as const, kind: 'number' as const }, { field: 'is-compat', label: 'compat' as const }] : []),
    { field: 'force-mapping', label: 'force' },
    ...(['codex-api-key', 'xai-api-key', 'meta-api-key'].includes(section) ? [{ field: 'support-configuration-update', label: 'configuration' as const }] : []),
    ...(section === 'openai-compatibility' ? OPENAI_MODEL_SPECS : []),
  ];
  return (
    <details className="provider-template-section provider-model-options surface-frame">
      <summary>{providerText('options', locale)}</summary>
      <p className="provider-group-hint">{providerText('modelHint', locale)}</p>
      <div className="provider-template-grid">
        {specs.map((spec) => <ProviderField key={spec.field} value={value} onChange={onChange} {...spec} />)}
      </div>
      <label className="provider-template-toggle">
        <Checkbox checked={value.thinking != null} onChange={(e) => onChange(changed(value, 'thinking', e.currentTarget.checked ? {} : undefined))} />
        <span>{providerText('thinking', locale)}</span>
      </label>
      {value.thinking != null ? (
        <div className="provider-template-grid">
          {THINKING_SPECS.map((spec) => <ProviderField key={spec.field} value={thinking} onChange={setThinking} {...spec} />)}
        </div>
      ) : null}
      {children}
    </details>
  );
}
