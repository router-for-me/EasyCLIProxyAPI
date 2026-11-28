import type { HTMLAttributes, ReactNode } from 'react';
import './Badge.css';

export type BadgeTone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info';

export type BadgeProps = HTMLAttributes<HTMLSpanElement> & {
  tone?: BadgeTone;
  size?: 'sm' | 'md';
  shape?: 'pill' | 'rect';
  dot?: boolean;
  icon?: ReactNode;
};

export function Badge({
  tone = 'neutral',
  size = 'md',
  shape = 'pill',
  dot = false,
  icon,
  className,
  children,
  ...props
}: BadgeProps) {
  const classes = [
    'ui-badge',
    tone !== 'neutral' ? `ui-badge-${tone}` : '',
    size === 'sm' ? 'ui-badge-sm' : '',
    shape === 'rect' ? 'ui-badge-rect' : '',
    className,
  ].filter(Boolean).join(' ');

  return (
    <span {...props} className={classes}>
      {dot ? <i className="ui-badge-dot" aria-hidden="true" /> : null}
      {icon}
      {children}
    </span>
  );
}
