import type { HTMLAttributes, ReactNode, Ref } from 'react';
import { useEffect, useRef } from 'react';
import { useChoiceNavigation } from './useChoiceNavigation';

export type TabItem<T extends string> = {
  value: T; id: string; panelId?: string; label: ReactNode; title?: string; ariaLabel?: string;
  disabled?: boolean; dataAttrs?: Record<`data-${string}`, string | undefined>;
};

type TabsProps<T extends string> = Omit<HTMLAttributes<HTMLDivElement>, 'onChange'> & {
  items: readonly TabItem<T>[]; value: T; onChange: (value: T) => void; disabled?: boolean;
  activation?: 'automatic' | 'manual'; orientation?: 'horizontal' | 'vertical'; variant?: 'underline' | 'segmented' | 'sidebar';
  buttonClassName?: string; selectedClassName?: string; trailing?: ReactNode; ref?: Ref<HTMLDivElement>;
};

export function Tabs<T extends string>({
  items, value, onChange, disabled, activation = 'automatic', orientation = 'horizontal',
  variant = 'underline', buttonClassName = '', selectedClassName = 'active', trailing, className, ref, ...props
}: TabsProps<T>) {
  const available = items.filter((item) => !disabled && !item.disabled).map((item) => item.value);
  const stop = available.includes(value) ? value : available[0];
  const navigation = useChoiceNavigation(value, available, onChange, orientation === 'vertical', activation);
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const element = rootRef.current;
    if (!element) return;
    const update = () => {
      const overflowing = element.scrollWidth - element.clientWidth > 1;
      element.dataset.overflowing = String(overflowing);
      element.dataset.atStart = String(!overflowing || element.scrollLeft <= 1);
      element.dataset.atEnd = String(!overflowing || element.scrollWidth - element.clientWidth - element.scrollLeft <= 1);
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    for (const child of element.children) observer.observe(child);
    element.addEventListener('scroll', update, { passive: true });
    return () => { observer.disconnect(); element.removeEventListener('scroll', update); };
  }, [items]);

  return (
    <div
      {...props}
      ref={(el) => { rootRef.current = el; if (typeof ref === 'function') ref(el); else if (ref) ref.current = el; }}
      className={['tabs-control', className].filter(Boolean).join(' ')}
      data-variant={variant} role="tablist" aria-orientation={orientation}
    >
      {items.map((item) => (
        <button
          key={item.value} {...item.dataAttrs} type="button" id={item.id} role="tab"
          aria-selected={value === item.value} aria-label={item.ariaLabel} title={item.title} aria-controls={item.panelId}
          tabIndex={stop === item.value ? 0 : -1} disabled={disabled || item.disabled}
          className={[buttonClassName, value === item.value ? selectedClassName : ''].filter(Boolean).join(' ')}
          ref={(el) => { if (el) navigation.buttons.current.set(item.value, el); else navigation.buttons.current.delete(item.value); }}
          onClick={() => navigation.choose(item.value)} onKeyDown={(e) => navigation.onKeyDown(e, item.value)}
        >
          {item.label}
        </button>
      ))}
      {trailing}
    </div>
  );
}
