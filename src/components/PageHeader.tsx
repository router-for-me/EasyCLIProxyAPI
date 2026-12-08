import { useEffect, useRef, type ReactNode } from 'react';
import './PageHeader.css';

export interface PageHeaderProps {
  title?: ReactNode; subtitle?: ReactNode; icon?: ReactNode; tabs?: ReactNode; actions?: ReactNode;
  className?: string; navClassName?: string; actionsClassName?: string; hideTitleVisually?: boolean;
}

export function PageHeader({
  title, subtitle, icon, tabs, actions, className, navClassName, actionsClassName, hideTitleVisually = false,
}: PageHeaderProps) {
  const headerRef = useRef<HTMLElement | null>(null);
  const actionsWidthRef = useRef(0);
  const hasTabs = Boolean(tabs);
  const hasActions = Boolean(actions);

  useEffect(() => {
    const header = headerRef.current;
    if (!header) return;
    if (!hasTabs || !hasActions) {
      header.removeAttribute('data-wrapped');
      actionsWidthRef.current = 0;
      return;
    }

    const nav = header.querySelector<HTMLElement>(':scope > .ui-page-header-nav');
    const act = header.querySelector<HTMLElement>(':scope > .ui-page-header-actions');
    if (!nav || !act) return;

    const update = () => {
      const style = getComputedStyle(header);
      const padX = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
      const colGap = parseFloat(style.columnGap) || 12;
      const innerWidth = header.clientWidth - padX;
      if (innerWidth <= 0) return;

      const tablist = nav.querySelector<HTMLElement>('[role="tablist"]');
      const tabsNeed = tablist ? tablist.scrollWidth : nav.scrollWidth;
      const isWrapped = header.dataset.wrapped === 'true';

      if (!isWrapped) {
        const measured = Math.ceil(Math.max(act.scrollWidth, act.getBoundingClientRect().width));
        if (measured > 0) actionsWidthRef.current = measured;
      }

      const actionsNeed = actionsWidthRef.current || Math.ceil(act.scrollWidth);
      const shouldWrap = tabsNeed + actionsNeed + colGap > innerWidth + 1;
      if (shouldWrap) header.dataset.wrapped = 'true';
      else header.removeAttribute('data-wrapped');
    };

    update();
    const observer = new ResizeObserver(update);
    observer.observe(header);
    const tablist = nav.querySelector<HTMLElement>('[role="tablist"]');
    if (tablist) observer.observe(tablist);
    observer.observe(act);
    return () => observer.disconnect();
  }, [hasTabs, hasActions]);

  return (
    <header ref={headerRef} className={['ui-page-header', tabs ? 'ui-page-header--tabs' : '', className ?? ''].filter(Boolean).join(' ')}>
      {tabs ? (
        <div className={['ui-page-header-nav', navClassName ?? ''].filter(Boolean).join(' ')}>
          {title ? <h1 className="sr-only">{title}</h1> : null}
          {tabs}
        </div>
      ) : title ? (
        <div className="ui-page-header-copy">
          <h1 className={hideTitleVisually ? 'sr-only' : undefined}>{icon}<span>{title}</span></h1>
          {subtitle ? <p>{subtitle}</p> : null}
        </div>
      ) : null}
      {actions ? <div className={['ui-page-header-actions', actionsClassName ?? ''].filter(Boolean).join(' ')}>{actions}</div> : null}
    </header>
  );
}
