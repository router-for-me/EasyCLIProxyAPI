import { memo, useId } from 'react';
import { Checkbox } from '../../../../components/Checkbox';
import { useTranslation } from '../../translation';
import { Button, FieldLabel, Select } from '../../primitives';
import { makeClientId, type PluginStoreAuthApplyTo, type PluginStoreAuthRule, type PluginStoreAuthType } from '../../visualConfig';
import { ExpandableInput } from './ExpandableInput';
import styles from './Blocks.module.scss';

const S = (k: string) => `config_management.visual.sections.system.${k}`;

const AUTH_TYPES: readonly [PluginStoreAuthType, string][] = [
  ['bearer', S('store_auth_type_bearer')],
  ['github-token', S('store_auth_type_github_token')],
  ['basic', S('store_auth_type_basic')],
  ['header', S('store_auth_type_header')],
  ['none', S('store_auth_type_none')],
];
const APPLY_TO: readonly [PluginStoreAuthApplyTo, string][] = [
  ['registry', S('store_auth_apply_registry')],
  ['metadata', S('store_auth_apply_metadata')],
  ['artifact', S('store_auth_apply_artifact')],
];

const createRule = (): PluginStoreAuthRule => ({
  id: makeClientId(), match: '', applyTo: [], type: 'bearer',
  tokenEnv: '', usernameEnv: '', passwordEnv: '', headerName: '', headerValueEnv: '', allowInsecure: false,
});

export const PluginStoreAuthEditor = memo(function PluginStoreAuthEditor({
  value, disabled, onChange,
}: { value: PluginStoreAuthRule[]; disabled?: boolean; onChange: (next: PluginStoreAuthRule[]) => void }) {
  const { t } = useTranslation();
  const uid = useId();
  const update = (id: string, patch: Partial<PluginStoreAuthRule>) =>
    onChange(value.map((r) => (r.id === id ? { ...r, ...patch } : r)));

  return (
    <div className={styles.storeAuthEditor}>
      {value.length === 0 ? <p className={styles.storeAuthEmpty}>{t(S('store_auth_empty'))}</p> : null}
      {value.map((rule) => {
        const textField = (field: 'tokenEnv' | 'usernameEnv' | 'passwordEnv' | 'headerName' | 'headerValueEnv', labelKey: string, placeholder?: string) => (
          <label className={styles.storeAuthField}>
            <span>{t(S(labelKey))}</span>
            <input className="input" value={rule[field]} placeholder={placeholder} disabled={disabled} onChange={(e) => update(rule.id, { [field]: e.target.value })} />
          </label>
        );
        return (
          <div key={rule.id} className={styles.storeAuthRule}>
            <div className={styles.storeAuthRuleHeader}>
              <strong>{rule.match || t(S('store_auth_rule'))}</strong>
              <Button variant="ghost" size="sm" onClick={() => onChange(value.filter((r) => r.id !== rule.id))} disabled={disabled}>
                {t('config_management.visual.common.delete')}
              </Button>
            </div>
            <div className={styles.storeAuthGrid}>
              <label className={styles.storeAuthField}>
                <span>{t(S('store_auth_match'))}</span>
                <ExpandableInput value={rule.match} placeholder="https://api.github.com/repos/owner/repo/releases/" disabled={disabled} onChange={(match) => update(rule.id, { match })} />
              </label>
              <label className={styles.storeAuthField}>
                <span>{t(S('store_auth_type'))}</span>
                <Select value={rule.type} options={AUTH_TYPES.map(([v, k]) => ({ value: v, label: t(k) }))} disabled={disabled} onChange={(type) => update(rule.id, { type: type as PluginStoreAuthType })} />
              </label>
            </div>
            <div className={styles.storeAuthApplyTo} role="group" aria-labelledby={`${uid}-${rule.id}-apply-to`} aria-describedby={`${uid}-${rule.id}-apply-to-hint`}>
              <FieldLabel id={`${uid}-${rule.id}-apply-to`} label={t(S('store_auth_apply_to'))} hint={t(S('store_auth_apply_to_hint'))} hintId={`${uid}-${rule.id}-apply-to-hint`} className={styles.storeAuthApplyToLabel} />
              <div className={styles.storeAuthCheckboxes}>
                {APPLY_TO.map(([kind, labelKey]) => (
                  <label key={kind} className={styles.storeAuthCheckbox}>
                    <Checkbox
                      checked={rule.applyTo.includes(kind)}
                      disabled={disabled}
                      onChange={() => update(rule.id, { applyTo: rule.applyTo.includes(kind) ? rule.applyTo.filter((x) => x !== kind) : [...rule.applyTo, kind] })}
                    />
                    <span>{t(labelKey)}</span>
                  </label>
                ))}
              </div>
            </div>
            {(rule.type === 'bearer' || rule.type === 'github-token') && textField('tokenEnv', 'store_auth_token_env', 'CLIPROXY_PLUGIN_STORE_TOKEN')}
            {rule.type === 'basic' && <div className={styles.storeAuthGrid}>{textField('usernameEnv', 'store_auth_username_env')}{textField('passwordEnv', 'store_auth_password_env')}</div>}
            {rule.type === 'header' && <div className={styles.storeAuthGrid}>{textField('headerName', 'store_auth_header_name', 'X-Plugin-Token')}{textField('headerValueEnv', 'store_auth_header_value_env')}</div>}
            <label className={styles.storeAuthCheckbox}>
              <Checkbox checked={rule.allowInsecure} disabled={disabled} onChange={(e) => update(rule.id, { allowInsecure: e.target.checked })} />
              <span>{t(S('store_auth_allow_insecure'))}</span>
            </label>
          </div>
        );
      })}
      <div className={styles.actionRow}>
        <Button variant="secondary" size="sm" onClick={() => onChange([...value, createRule()])} disabled={disabled}>{t(S('store_auth_add'))}</Button>
      </div>
    </div>
  );
});
