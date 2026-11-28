import { useRef, type InputHTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from 'react';
import { Search, X } from 'lucide-react';
import { useI18n } from '../i18n';

export type SearchInputProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'size' | 'value' | 'onChange' | 'type'> & {
  value: string;
  onChange: (value: string) => void;
  size?: 'default' | 'compact';
  clearable?: boolean;
  clearLabel?: string;
  onClear?: () => void;
  trailing?: ReactNode;
  containerClassName?: string;
  inputClassName?: string;
  ref?: Ref<HTMLInputElement>;
};

export function SearchInput({
  value,
  onChange,
  size = 'default',
  clearable = true,
  clearLabel,
  onClear,
  trailing,
  containerClassName,
  inputClassName,
  disabled,
  onKeyDown,
  ref,
  ...props
}: SearchInputProps) {
  const { t } = useI18n();
  const localRef = useRef<HTMLInputElement | null>(null);
  const resolvedClearLabel = clearLabel ?? t('ui.search.clear');

  const assignRef = (node: HTMLInputElement | null) => {
    localRef.current = node;
    if (typeof ref === 'function') ref(node);
    else if (ref) ref.current = node;
  };

  const handleClear = () => {
    onChange('');
    onClear?.();
    localRef.current?.focus();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    onKeyDown?.(event);
    if (event.defaultPrevented) return;
    if (event.key === 'Escape' && clearable && value && !disabled) {
      event.preventDefault();
      event.stopPropagation();
      handleClear();
    }
  };

  return (
    <label className={['search-control', containerClassName].filter(Boolean).join(' ')} data-size={size}>
      <Search size={size === 'compact' ? 14 : 15} aria-hidden="true" />
      <input
        {...props}
        ref={assignRef}
        type="search"
        className={inputClassName}
        value={value}
        disabled={disabled}
        onChange={(event) => onChange(event.currentTarget.value)}
        onKeyDown={handleKeyDown}
      />
      {clearable && value && !disabled ? (
        <button
          type="button"
          className="icon-button quiet ghost tiny-button"
          onClick={handleClear}
          aria-label={resolvedClearLabel}
          title={resolvedClearLabel}
        >
          <X size={13} aria-hidden="true" />
        </button>
      ) : null}
      {trailing}
    </label>
  );
}
