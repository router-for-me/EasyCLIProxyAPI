import { useCallback, useEffect, useRef, useState, type CSSProperties, type FormEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import {
  computeAnchoredCoords, registerOverlay, resolveAnchor, useFloatingLayout, useOutsideDismiss, type AnchorTarget,
} from './overlayStack';
import './Popover.css';

export type PopoverProps = {
  open: boolean;
  onClose: () => void;
  anchor: AnchorTarget;
  children: ReactNode;
  id?: string;
  className?: string;
  as?: 'div' | 'form';
  onSubmit?: (event: FormEvent<HTMLFormElement>) => void;
  role?: 'dialog' | 'region';
  ariaLabel?: string;
  ariaLabelledBy?: string;
  align?: 'start' | 'end';
  side?: 'bottom' | 'top';
  gap?: number;
  edgeGap?: number;
  width?: number | 'auto' | 'anchor';
  maxWidth?: number;
  maxHeight?: number;
  autoFocus?: boolean;
  restoreFocus?: boolean;
  dismissOnFocusOutside?: boolean;
  style?: CSSProperties;
};

export function Popover({
  open, onClose, anchor, children, id, className, as = 'div', onSubmit, role = 'dialog',
  ariaLabel, ariaLabelledBy, align = 'end', side = 'bottom', gap = 6, edgeGap = 12,
  width = 'auto', maxWidth, maxHeight, autoFocus = false, restoreFocus = true,
  dismissOnFocusOutside = false, style,
}: PopoverProps) {
  const popoverRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const [coords, setCoords] = useState<{ top: number; left: number; width?: number; maxHeight?: number } | null>(null);

  const updatePosition = useCallback(() => {
    const anchorEl = resolveAnchor(anchor);
    const panelEl = popoverRef.current;
    if (!anchorEl || !panelEl) return;
    const rect = anchorEl.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) { onCloseRef.current(); return; }
    const next = computeAnchoredCoords(rect, panelEl.getBoundingClientRect(), {
      align, side, gap, edgeGap, width, maxWidth, maxHeight,
    });
    setCoords((prev) =>
      prev && prev.top === next.top && prev.left === next.left && prev.width === next.width && prev.maxHeight === next.maxHeight
        ? prev
        : next,
    );
  }, [anchor, align, side, gap, edgeGap, width, maxWidth, maxHeight]);

  useFloatingLayout(open, updatePosition, {
    observe: () => [popoverRef.current, resolveAnchor(anchor)],
    onReset: () => setCoords(null),
    throttle: true,
  });

  useOutsideDismiss(
    open,
    () => [popoverRef.current, resolveAnchor(anchor)],
    () => onCloseRef.current(),
    { eventName: 'mousedown', focusOutside: dismissOnFocusOutside },
  );

  const placed = coords !== null;
  useEffect(() => {
    if (open && placed && autoFocus) popoverRef.current?.focus({ preventScroll: true });
  }, [open, placed, autoFocus]);

  useEffect(() => {
    if (!open) return undefined;
    return registerOverlay({
      kind: 'popover',
      element: () => popoverRef.current,
      onEscape: () => {
        if (restoreFocus) resolveAnchor(anchor)?.focus({ preventScroll: true });
        onCloseRef.current();
      },
    });
  }, [open, anchor, restoreFocus]);

  if (!open) return null;

  const sharedProps = {
    ref: (el: HTMLElement | null) => { popoverRef.current = el; },
    id,
    className: ['app-popover', className].filter(Boolean).join(' '),
    role,
    'aria-label': ariaLabel,
    'aria-labelledby': ariaLabelledBy,
    'data-theme-surface': 'overlay',
    tabIndex: autoFocus ? -1 : undefined,
    style: {
      ...style,
      top: coords?.top ?? 0,
      left: coords?.left ?? 0,
      ...(coords?.width !== undefined ? { width: coords.width } : {}),
      ...(coords?.maxHeight !== undefined ? { maxHeight: coords.maxHeight } : {}),
      ...(coords ? {} : { visibility: 'hidden' }),
    } as CSSProperties,
  };

  const node = as === 'form'
    ? <form {...sharedProps} onSubmit={onSubmit}>{children}</form>
    : <div {...sharedProps}>{children}</div>;

  return typeof document === 'undefined' ? node : createPortal(node, document.body);
}
