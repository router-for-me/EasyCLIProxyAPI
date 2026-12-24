import type { ReactNode } from 'react';
import { Check, Eye, EyeOff } from 'lucide-react';
import { Switch } from '../../components/Switch';
import type { AppLocale } from '../../i18n';

export function NativeSkeleton({ rows = 3 }: { rows?: number }) {
  return (
    <div className="config-native-skeleton" aria-busy="true">
      {Array.from({ length: rows }, (_, index) => (
        <div className="config-key-row skeleton" key={index} aria-hidden="true">
          <span />
          <span />
        </div>
      ))}
    </div>
  );
}

export function DirtyActions({
  disabled,
  saving,
  discardLabel,
  saveLabel,
  savingLabel,
  onDiscard,
  onSave,
  submit = false,
}: {
  disabled: boolean;
  saving: boolean;
  discardLabel: string;
  saveLabel: string;
  savingLabel: string;
  onDiscard: () => void;
  onSave?: () => void;
  submit?: boolean;
}) {
  return (
    <div className="config-inline-dirty-actions">
      <button type="button" className="secondary-button compact-button" disabled={disabled} onClick={onDiscard}>
        {discardLabel}
      </button>
      <button
        type={submit ? 'submit' : 'button'}
        className="primary-button compact-button"
        disabled={disabled}
        onClick={submit ? undefined : onSave}
      >
        <Check size={15} aria-hidden="true" />
        {saving ? savingLabel : saveLabel}
      </button>
    </div>
  );
}

export function SecretInput({
  id,
  value,
  revealed,
  onToggleReveal,
  onChange,
  disabled,
  invalid,
  placeholder,
  autoComplete,
  autoFocus,
  maxLength,
  showLabel,
  hideLabel,
  iconSize = 16,
}: {
  id: string;
  value: string;
  revealed: boolean;
  onToggleReveal: () => void;
  onChange: (value: string) => void;
  disabled?: boolean;
  invalid?: boolean;
  placeholder?: string;
  autoComplete?: string;
  autoFocus?: boolean;
  maxLength?: number;
  showLabel: string;
  hideLabel: string;
  iconSize?: number;
}) {
  return (
    <div className="config-secret-input">
      <input
        id={id}
        autoFocus={autoFocus}
        type={revealed ? 'text' : 'password'}
        autoComplete={autoComplete}
        maxLength={maxLength}
        value={value}
        disabled={disabled}
        aria-invalid={invalid}
        placeholder={placeholder}
        onChange={(event) => onChange(event.currentTarget.value)}
      />
      <button
        type="button"
        className={`icon-button quiet config-secret-toggle${revealed ? ' is-revealed' : ''}`}
        disabled={disabled}
        aria-pressed={revealed}
        onClick={onToggleReveal}
        title={revealed ? hideLabel : showLabel}
        aria-label={revealed ? hideLabel : showLabel}
      >
        {revealed ? (
          <Eye size={iconSize} strokeWidth={1.75} aria-hidden="true" />
        ) : (
          <EyeOff size={iconSize} strokeWidth={1.75} aria-hidden="true" />
        )}
      </button>
    </div>
  );
}

export function SettingToggleRow({
  id,
  rowClass,
  copyClass,
  iconClass,
  icon,
  title,
  description,
  checked,
  disabled,
  onChange,
}: {
  id: string;
  rowClass: string;
  copyClass: string;
  iconClass: string;
  icon: ReactNode;
  title: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <div className={`${rowClass}${disabled ? ' is-disabled' : ''}`}>
      <label className={copyClass} htmlFor={id}>
        <span className={iconClass} aria-hidden="true">{icon}</span>
        <div>
          <strong>{title}</strong>
          <small>{description}</small>
        </div>
      </label>
      <Switch
        id={id}
        title={title}
        aria-label={title}
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.currentTarget.checked)}
      />
    </div>
  );
}

export function maskApiKey(apiKey: string): string {
  const value = apiKey.trim();
  if (!value) return '';
  const visible = value.length < 4 ? 1 : 2;
  return `${value.slice(0, visible)}${'•'.repeat(Math.max(6, 10 - visible * 2))}${value.slice(-visible)}`;
}

export const formatStickySummary = (count: number, locale: AppLocale): string => {
  if (locale === 'en') return `${count} unsaved ${count === 1 ? 'section' : 'sections'}`;
  if (locale === 'tr') return `${count} bölümde kaydedilmemiş değişiklik var`;
  if (locale === 'pt-BR') return `${count} ${count === 1 ? 'seção não salva' : 'seções não salvas'}`;
  if (locale === 'ja') return `${count} 件の未保存変更`;
  return `${count} 项分组有未保存修改`;
};

export const STICKY_MULTI_LABELS: Record<string, { discardAll: string; saveAll: string }> = {
  en: { discardAll: 'Discard all', saveAll: 'Save all changes' },
  tr: { discardAll: 'Tümünü geri al', saveAll: 'Tüm değişiklikleri kaydet' },
  'pt-BR': { discardAll: 'Descartar tudo', saveAll: 'Salvar tudo' },
  ja: { discardAll: 'すべて破棄', saveAll: 'すべて保存' },
  default: { discardAll: '全部放弃', saveAll: '一键全部保存' },
};
