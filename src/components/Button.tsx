import { LoaderCircle } from 'lucide-react';
import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react';

export type ButtonVariant = 'primary' | 'secondary' | 'danger' | 'ghost' | 'link';
export type ButtonSize = 'xs' | 'sm' | 'compact' | 'md';

export type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
  icon?: ReactNode;
  muted?: boolean;
  ref?: Ref<HTMLButtonElement>;
};

const variantClass: Record<ButtonVariant, string> = {
  primary: 'primary-button',
  secondary: 'secondary-button',
  danger: 'danger-button',
  ghost: 'secondary-button ghost',
  link: 'link-button',
};

const sizeClass: Record<ButtonSize, string> = {
  xs: 'tiny-button',
  sm: 'small-button',
  compact: 'compact-button',
  md: '',
};

export function Button({
  variant = 'secondary',
  size = 'md',
  loading = false,
  icon,
  muted = false,
  type = 'button',
  disabled,
  className,
  children,
  ref,
  ...props
}: ButtonProps) {
  const classes = [
    variantClass[variant],
    variant !== 'link' ? sizeClass[size] : '',
    variant === 'link' && muted ? 'muted' : '',
    className,
  ].filter(Boolean).join(' ');

  return (
    <button
      {...props}
      ref={ref}
      type={type}
      className={classes}
      disabled={disabled || loading}
      aria-busy={loading || props['aria-busy']}
    >
      {loading ? <LoaderCircle size={size === 'xs' ? 12 : size === 'compact' ? 15 : 14} className="spin" aria-hidden="true" /> : icon}
      {children}
    </button>
  );
}

export type IconButtonProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'aria-label'> & {
  'aria-label': string;
  variant?: 'default' | 'primary' | 'danger' | 'ghost';
  size?: ButtonSize;
  quiet?: boolean;
  loading?: boolean;
  ref?: Ref<HTMLButtonElement>;
};

export function IconButton({
  variant = 'default',
  size = 'md',
  quiet = true,
  loading = false,
  type = 'button',
  disabled,
  className,
  children,
  ref,
  ...props
}: IconButtonProps) {
  const classes = [
    'icon-button',
    quiet ? 'quiet' : '',
    variant === 'ghost' ? 'ghost' : '',
    variant === 'danger' ? 'danger' : '',
    variant === 'primary' ? 'primary-button' : '',
    sizeClass[size],
    className,
  ].filter(Boolean).join(' ');

  return (
    <button
      {...props}
      ref={ref}
      type={type}
      className={classes}
      disabled={disabled || loading}
      aria-busy={loading || props['aria-busy']}
    >
      {loading ? <LoaderCircle size={size === 'xs' ? 12 : 14} className="spin" aria-hidden="true" /> : children}
    </button>
  );
}
