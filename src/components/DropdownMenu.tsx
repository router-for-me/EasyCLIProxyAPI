import { Fragment, useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { Check } from 'lucide-react';
import { computeAnchoredCoords, registerOverlay, useFloatingLayout, useOutsideDismiss } from './overlayStack';
import './DropdownMenu.css';

export type DropdownMenuItem = {
  key: string;
  label: ReactNode;
  icon?: ReactNode;
  role?: 'menuitem' | 'menuitemradio';
  checked?: boolean;
  tone?: 'danger';
  disabled?: boolean;
  title?: string;
  className?: string;
  dataAction?: string;
  separatorBefore?: boolean;
  onSelect: () => void;
};

export type DropdownMenuProps = {
  open: boolean;
  onClose: (restoreFocus?: boolean) => void;
  triggerRef: RefObject<HTMLElement | null>;
  containerRef?: RefObject<HTMLElement | null>;
  items: readonly DropdownMenuItem[];
  id?: string;
  ariaLabel: string;
  className?: string;
  itemClassName?: string;
  portal?: boolean;
  align?: 'start' | 'end';
  upward?: boolean;
  focusLast?: boolean;
  restoreFocusOnSelect?: boolean;
  onTabOut?: (shiftKey: boolean) => void;
};

export function DropdownMenu({
  open, onClose, triggerRef, containerRef, items, id, ariaLabel, className, itemClassName,
  portal = false, align = 'end', upward, focusLast = false, restoreFocusOnSelect = true, onTabOut,
}: DropdownMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const [coords, setCoords] = useState<{ top: number; left: number } | null>(null);

  const getEnabledButtons = useCallback(
    () => Array.from(menuRef.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? []),
    [],
  );

  const placePortal = useCallback(() => {
    const anchor = triggerRef.current;
    const menu = menuRef.current;
    if (!anchor || !menu) return;
    const { top, left } = computeAnchoredCoords(anchor.getBoundingClientRect(), menu.getBoundingClientRect(), { align, upward });
    setCoords((prev) => (prev && prev.top === top && prev.left === left ? prev : { top, left }));
  }, [triggerRef, align, upward]);

  useFloatingLayout(open && portal, placePortal, { onReset: () => setCoords(null), throttle: true });
  useOutsideDismiss(
    open,
    () => [menuRef.current, triggerRef.current, containerRef?.current],
    () => onCloseRef.current(false),
    { eventName: 'pointerdown', focusOutside: true },
  );

  useEffect(() => {
    if (!open) return undefined;
    const frame = window.requestAnimationFrame(() => {
      const enabled = getEnabledButtons();
      (focusLast ? enabled[enabled.length - 1] : enabled[0])?.focus();
    });
    const unregister = registerOverlay({
      kind: 'menu',
      element: () => menuRef.current,
      onEscape: () => {
        onCloseRef.current(true);
        triggerRef.current?.focus({ preventScroll: true });
      },
    });
    return () => { window.cancelAnimationFrame(frame); unregister(); };
  }, [open, focusLast, getEnabledButtons, triggerRef]);

  if (!open) return null;

  const handleMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const enabled = getEnabledButtons();
    if (!enabled.length) return;
    const index = enabled.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0
      : event.key === 'End' ? enabled.length - 1
      : event.key === 'ArrowDown' ? (index + 1) % enabled.length
      : event.key === 'ArrowUp' ? (index <= 0 ? enabled.length : index) - 1
      : -1;
    if (next >= 0 && enabled[next]) {
      event.preventDefault();
      enabled[next].focus();
      return;
    }
    if (event.key === 'Tab') {
      if (onTabOut) { event.preventDefault(); onTabOut(event.shiftKey); }
      else { onCloseRef.current(true); triggerRef.current?.focus({ preventScroll: true }); }
    }
  };

  const content = (
    <div
      ref={menuRef}
      id={id}
      role="menu"
      aria-label={ariaLabel}
      data-theme-surface="overlay"
      data-align={align}
      data-upward={upward}
      className={['app-dropdown-menu', portal ? 'app-dropdown-menu-portal' : '', className].filter(Boolean).join(' ')}
      style={portal ? (coords ?? { top: 0, left: 0, visibility: 'hidden' }) : undefined}
      onKeyDown={handleMenuKeyDown}
    >
      {items.map((item) => (
        <Fragment key={item.key}>
          {item.separatorBefore ? <div className="dropdown-menu-separator" role="separator" /> : null}
          <button
            type="button"
            role={item.role ?? 'menuitem'}
            aria-checked={item.role === 'menuitemradio' ? Boolean(item.checked) : undefined}
            tabIndex={-1}
            disabled={item.disabled}
            title={item.title}
            data-tone={item.tone}
            data-action={item.dataAction}
            className={['dropdown-menu-item', itemClassName, item.className].filter(Boolean).join(' ')}
            onClick={() => {
              onCloseRef.current(restoreFocusOnSelect);
              if (restoreFocusOnSelect) triggerRef.current?.focus({ preventScroll: true });
              item.onSelect();
            }}
          >
            {item.icon}
            <span className="dropdown-menu-item-label">{item.label}</span>
            {item.checked ? <Check size={14} className="dropdown-menu-item-check" aria-hidden="true" /> : null}
          </button>
        </Fragment>
      ))}
    </div>
  );

  return portal && typeof document !== 'undefined' ? createPortal(content, document.body) : content;
}
