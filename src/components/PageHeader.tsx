import type { ReactNode } from 'react';
import './PageHeader.css';

export interface PageHeaderProps {
  title?: ReactNode;
  subtitle?: ReactNode;
  icon?: ReactNode;
  tabs?: ReactNode;
  actions?: ReactNode;
  className?: string;
  navClassName?: string;
  actionsClassName?: string;
  hideTitleVisually?: boolean;
}

export function PageHeader({
  title,
  subtitle,
  icon,
  tabs,
  actions,
  className,
  navClassName,
  actionsClassName,
  hideTitleVisually = false,
}: PageHeaderProps) {
  const classes = [
    'ui-page-header',
    tabs ? 'ui-page-header--tabs' : '',
    className ?? '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <header className={classes}>
      {tabs ? (
        <div className={['ui-page-header-nav', navClassName ?? ''].filter(Boolean).join(' ')}>
          {title ? <h1 className="sr-only">{title}</h1> : null}
          {tabs}
        </div>
      ) : title ? (
        <div className="ui-page-header-copy">
          <h1 className={hideTitleVisually ? 'sr-only' : undefined}>
            {icon}
            <span>{title}</span>
          </h1>
          {subtitle ? <p>{subtitle}</p> : null}
        </div>
      ) : null}
      {actions ? (
        <div className={['ui-page-header-actions', actionsClassName ?? ''].filter(Boolean).join(' ')}>
          {actions}
        </div>
      ) : null}
    </header>
  );
}
