import { useEffect, useId, useRef, type ChangeEventHandler, type InputHTMLAttributes, type ReactNode } from 'react';

export type CheckboxProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'role' | 'size' | 'defaultChecked' | 'checked' | 'onChange'> & {
  checked: boolean;
  onChange: ChangeEventHandler<HTMLInputElement>;
  label?: ReactNode;
  indeterminate?: boolean;
  invalid?: boolean;
  size?: 'sm' | 'md';
  inputClassName?: string;
};

export function Checkbox({
  checked,
  onChange,
  label,
  indeterminate = false,
  invalid,
  size = 'md',
  className,
  inputClassName,
  id,
  ...props
}: CheckboxProps) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = indeterminate;
  }, [indeterminate]);
  const resolvedInputClass = [
    size === 'sm' ? 'checkbox-control-sm' : '',
    label == null ? className : '',
    inputClassName,
  ].filter(Boolean).join(' ') || undefined;
  const control = <input {...props} ref={ref} id={inputId} type="checkbox" className={resolvedInputClass} checked={checked}
    aria-invalid={invalid || props['aria-invalid']} onChange={event => {
      onChange(event);
      event.currentTarget.indeterminate = indeterminate;
    }} />;
  return label == null ? control : (
    <label className={['binary-control-label', size === 'sm' ? 'binary-control-label-sm' : '', className].filter(Boolean).join(' ')} htmlFor={inputId}>
      {control}
      <span>{label}</span>
    </label>
  );
}
