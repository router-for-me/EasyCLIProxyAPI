import { ChevronRight } from 'lucide-react';
import type { ReactNode, SyntheticEvent } from 'react';
import './Disclosure.css';

export type DisclosureProps = {
  summary: ReactNode;
  meta?: ReactNode;
  open?: boolean;
  defaultOpen?: boolean;
  onToggle?: (open: boolean, event: SyntheticEvent<HTMLDetailsElement>) => void;
  className?: string;
  bodyClassName?: string;
  children: ReactNode;
};

export function Disclosure({
  summary,
  meta,
  open,
  defaultOpen,
  onToggle,
  className,
  bodyClassName,
  children,
}: DisclosureProps) {
  return (
    <details
      className={['ui-disclosure', className].filter(Boolean).join(' ')}
      open={open ?? (defaultOpen ? true : undefined)}
      onToggle={(event) => onToggle?.(event.currentTarget.open, event)}
    >
      <summary className="ui-disclosure-summary">
        <ChevronRight size={15} className="ui-disclosure-chevron" aria-hidden="true" />
        <span className="ui-disclosure-title">{summary}</span>
        {meta ? <span className="ui-disclosure-meta">{meta}</span> : null}
      </summary>
      <div className={['ui-disclosure-body', bodyClassName].filter(Boolean).join(' ')}>
        {children}
      </div>
    </details>
  );
}
