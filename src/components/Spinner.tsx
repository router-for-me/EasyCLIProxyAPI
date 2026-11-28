import { LoaderCircle } from 'lucide-react';
import type { ReactNode } from 'react';
import './Spinner.css';

export type SpinnerProps = {
  size?: number;
  label?: ReactNode;
  className?: string;
};

export function Spinner({ size = 16, label, className }: SpinnerProps) {
  const icon = <LoaderCircle size={size} className={['ui-spinner spin', label ? '' : className].filter(Boolean).join(' ')} aria-hidden="true" />;
  if (label == null || label === false) return icon;
  return (
    <span className={['ui-spinner-inline', className].filter(Boolean).join(' ')} aria-busy="true">
      {icon}
      <span>{label}</span>
    </span>
  );
}
