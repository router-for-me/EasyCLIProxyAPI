import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FormEvent,
  type ReactNode,
  type RefObject,
} from 'react';
import { createPortal } from 'react-dom';
import { registerOverlay } from './overlayStack';
import './Popover.css';

export type PopoverProps = {
  open: boolean;
  onClose: () => void;
  anchor: HTMLElement | null | RefObject<HTMLElement | null>;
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

function resolveAnchor(anchor: PopoverProps['anchor']): HTMLElement | null {
  if (!anchor) return null;
  if ('current' in anchor) return anchor.current;
  return anchor;
}

export function Popover({
  open,
  onClose,
  anchor,
  children,
  id,
  className,
  as = 'div',
  onSubmit,
  role = 'dialog',
  ariaLabel,
  ariaLabelledBy,
  align = 'end',
  side = 'bottom',
  gap = 6,
  edgeGap = 12,
  width = 'auto',
  maxWidth,
  maxHeight,
  autoFocus = false,
  restoreFocus = true,
  dismissOnFocusOutside = false,
  style,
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
    if (rect.width === 0 && rect.height === 0) {
      onCloseRef.current();
      return;
    }
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const panelRect = panelEl.getBoundingClientRect();
    const resolvedWidth = width === 'anchor'
      ? rect.width
      : typeof width === 'number'
        ? Math.min(width, Math.max(120, vw - edgeGap * 2))
        : undefined;
    const effectiveWidth = resolvedWidth ?? Math.min(maxWidth ?? vw - edgeGap * 2, panelRect.width || 280);
    const preferredLeft = align === 'end' ? rect.right - effectiveWidth : rect.left;
    const left = Math.max(edgeGap, Math.min(preferredLeft, Math.max(edgeGap, vw - edgeGap - effectiveWidth)));

    const spaceBelow = Math.max(0, vh - edgeGap - rect.bottom - gap);
    const spaceAbove = Math.max(0, rect.top - gap - edgeGap);
    const desiredHeight = Math.min(panelRect.height || 200, maxHeight ?? vh - edgeGap * 2);
    const openUp = side === 'top'
      ? spaceAbove >= desiredHeight || spaceAbove > spaceBelow
      : spaceBelow < desiredHeight && spaceAbove > spaceBelow;
    const available = openUp ? spaceAbove : spaceBelow;
    const clampedMaxHeight = maxHeight ? Math.max(120, Math.min(maxHeight, available)) : undefined;
    const renderHeight = clampedMaxHeight ? Math.min(desiredHeight, clampedMaxHeight) : desiredHeight;
    const desiredTop = openUp ? rect.top - gap - renderHeight : rect.bottom + gap;
    const top = Math.max(edgeGap, Math.min(desiredTop, Math.max(edgeGap, vh - edgeGap - renderHeight)));

    setCoords((prev) =>
      prev && prev.top === top && prev.left === left && prev.width === resolvedWidth && prev.maxHeight === clampedMaxHeight
        ? prev
        : { top, left, width: resolvedWidth, maxHeight: clampedMaxHeight },
    );
  }, [anchor, align, side, gap, edgeGap, width, maxWidth, maxHeight]);

  useLayoutEffect(() => {
    if (!open) {
      setCoords(null);
      return undefined;
    }
    updatePosition();
    let frame = 0;
    const schedule = () => {
      if (frame) return;
      frame = window.requestAnimationFrame(() => {
        frame = 0;
        updatePosition();
      });
    };
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(schedule) : null;
    if (observer && popoverRef.current) observer.observe(popoverRef.current);
    const anchorEl = resolveAnchor(anchor);
    if (observer && anchorEl) observer.observe(anchorEl);
    window.addEventListener('resize', schedule);
    window.addEventListener('scroll', schedule, true);
    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      observer?.disconnect();
      window.removeEventListener('resize', schedule);
      window.removeEventListener('scroll', schedule, true);
    };
  }, [open, anchor, updatePosition]);

  const placed = coords !== null;
  useEffect(() => {
    if (!open || !placed || !autoFocus) return;
    popoverRef.current?.focus({ preventScroll: true });
  }, [open, placed, autoFocus]);

  useEffect(() => {
    if (!open) return undefined;
    const unregister = registerOverlay({
      kind: 'popover',
      element: () => popoverRef.current,
      onEscape: () => {
        if (restoreFocus) resolveAnchor(anchor)?.focus({ preventScroll: true });
        onCloseRef.current();
      },
    });
    const handleOutside = (event: Event) => {
      const target = event.target as Node | null;
      if (!target) return;
      const anchorEl = resolveAnchor(anchor);
      if (popoverRef.current?.contains(target) || anchorEl?.contains(target)) return;
      onCloseRef.current();
    };
    document.addEventListener('mousedown', handleOutside);
    if (dismissOnFocusOutside) document.addEventListener('focusin', handleOutside);
    return () => {
      unregister();
      document.removeEventListener('mousedown', handleOutside);
      if (dismissOnFocusOutside) document.removeEventListener('focusin', handleOutside);
    };
  }, [open, anchor, restoreFocus, dismissOnFocusOutside]);

  if (!open) return null;

  const computedStyle: CSSProperties = {
    ...style,
    top: coords?.top ?? 0,
    left: coords?.left ?? 0,
    ...(coords?.width !== undefined ? { width: coords.width } : {}),
    ...(coords?.maxHeight !== undefined ? { maxHeight: coords.maxHeight } : {}),
    ...(coords ? {} : { visibility: 'hidden' }),
  };

  const classes = ['app-popover', className].filter(Boolean).join(' ');
  const node = as === 'form' ? (
    <form
      ref={(el) => { popoverRef.current = el; }}
      id={id}
      className={classes}
      role={role}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      data-theme-surface="overlay"
      tabIndex={autoFocus ? -1 : undefined}
      style={computedStyle}
      onSubmit={onSubmit}
    >
      {children}
    </form>
  ) : (
    <div
      ref={(el) => { popoverRef.current = el; }}
      id={id}
      className={classes}
      role={role}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      data-theme-surface="overlay"
      tabIndex={autoFocus ? -1 : undefined}
      style={computedStyle}
    >
      {children}
    </div>
  );

  return typeof document === 'undefined' ? node : createPortal(node, document.body);
}
