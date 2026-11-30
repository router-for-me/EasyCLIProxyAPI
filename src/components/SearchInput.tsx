import { useRef, type CSSProperties, type InputHTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from 'react';
import { Search, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { IconButton } from './Button';

export type SearchInputProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'size' | 'value' | 'onChange' | 'type' | 'style'> & {
  value: string;
  onChange: (value: string) => void;
  size?: 'default' | 'compact';
  clearable?: boolean;
  clearLabel?: string;
  clearButtonClassName?: string;
  onClear?: () => void;
  trailing?: ReactNode;
  containerClassName?: string;
  containerStyle?: CSSProperties;
  inputClassName?: string;
  ref?: Ref<HTMLInputElement>;
};

export function SearchInput({
  value,
  onChange,
  size = 'default',
  clearable = true,
  clearLabel,
  clearButtonClassName,
  onClear,
  trailing,
  containerClassName,
  containerStyle,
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
    <div
      className={['search-control', containerClassName].filter(Boolean).join(' ')}
      data-size={size}
      style={containerStyle}
    >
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
        <IconButton
          variant="ghost"
          size="xs"
          quiet
          className={clearButtonClassName}
          onClick={handleClear}
          aria-label={resolvedClearLabel}
          title={resolvedClearLabel}
        >
          <X size={13} aria-hidden="true" />
        </IconButton>
      ) : null}
      {trailing}
    </div>
  );
}
