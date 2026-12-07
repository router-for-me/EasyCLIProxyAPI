import {
  cloneElement, isValidElement, useCallback, useEffect, useId, useRef, useState,
  type FocusEvent, type MouseEvent, type ReactElement, type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { clampCoord, registerOverlay, useFloatingLayout } from './overlayStack';
import './Tooltip.css';

export type TooltipPlacement = 'top' | 'bottom' | 'right' | 'left';

export type TooltipProps = {
  content: ReactNode;
  meta?: ReactNode;
  placement?: TooltipPlacement;
  delay?: number;
  disabled?: boolean;
  className?: string;
  children: ReactElement<{
    onMouseEnter?: (event: MouseEvent<HTMLElement>) => void;
    onMouseLeave?: (event: MouseEvent<HTMLElement>) => void;
    onFocus?: (event: FocusEvent<HTMLElement>) => void;
    onBlur?: (event: FocusEvent<HTMLElement>) => void;
    'aria-describedby'?: string;
  }>;
};

export function Tooltip({ content, meta, placement = 'top', delay = 180, disabled = false, className, children }: TooltipProps) {
  const tooltipId = useId();
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number } | null>(null);
  const anchorRef = useRef<HTMLElement | null>(null);
  const tipRef = useRef<HTMLDivElement>(null);
  const timerRef = useRef(0);

  const clearTimer = useCallback(() => {
    if (timerRef.current) { window.clearTimeout(timerRef.current); timerRef.current = 0; }
  }, []);

  const hide = useCallback(() => { clearTimer(); setOpen(false); }, [clearTimer]);

  const show = useCallback((el: HTMLElement, immediate = false) => {
    if (disabled || content == null || content === false || content === '') return;
    anchorRef.current = el;
    clearTimer();
    if (immediate || delay <= 0) setOpen(true);
    else timerRef.current = window.setTimeout(() => { timerRef.current = 0; setOpen(true); }, delay);
  }, [clearTimer, content, delay, disabled]);

  useEffect(() => {
    if (disabled) hide();
    return clearTimer;
  }, [disabled, hide, clearTimer]);

  const place = useCallback(() => {
    const anchor = anchorRef.current;
    const tip = tipRef.current;
    if (!anchor || !tip) return;
    const rect = anchor.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) { setOpen(false); return; }
    const bounds = tip.getBoundingClientRect();
    const gap = 8;
    const edge = 12;
    let top = 0;
    let left = 0;
    if (placement === 'right' || placement === 'left') {
      const rightFit = rect.right + gap + bounds.width <= window.innerWidth - edge;
      const leftFit = rect.left - gap - bounds.width >= edge;
      const useRight = placement === 'right' ? (rightFit || !leftFit) : !leftFit;
      left = useRight ? rect.right + gap : rect.left - gap - bounds.width;
      top = rect.top + (rect.height - bounds.height) / 2;
    } else {
      const topFit = rect.top - gap - bounds.height >= edge;
      const bottomFit = rect.bottom + gap + bounds.height <= window.innerHeight - edge;
      const useTop = placement === 'top' ? (topFit || !bottomFit) : !bottomFit;
      top = useTop ? rect.top - gap - bounds.height : rect.bottom + gap;
      left = rect.left + (rect.width - bounds.width) / 2;
    }
    setCoords({
      top: clampCoord(top, bounds.height, window.innerHeight, edge),
      left: clampCoord(left, bounds.width, window.innerWidth, edge),
    });
  }, [placement]);

  useFloatingLayout(open, place, { onReset: () => setCoords(null), onMove: () => hide() });

  useEffect(() => {
    if (!open) return undefined;
    return registerOverlay({ kind: 'tooltip', element: () => tipRef.current, onEscape: hide });
  }, [open, hide]);

  if (!isValidElement(children)) return children;

  const existing = children.props['aria-describedby'];
  const trigger = cloneElement(children, {
    'aria-describedby': open ? [existing, tooltipId].filter(Boolean).join(' ') : existing,
    onMouseEnter: (e) => { children.props.onMouseEnter?.(e); show(e.currentTarget, false); },
    onMouseLeave: (e) => { children.props.onMouseLeave?.(e); hide(); },
    onFocus: (e) => { children.props.onFocus?.(e); show(e.currentTarget, true); },
    onBlur: (e) => { children.props.onBlur?.(e); hide(); },
  });

  return (
    <>
      {trigger}
      {open && typeof document !== 'undefined' ? createPortal(
        <div ref={tipRef} id={tooltipId} role="tooltip" className={['app-tooltip', className].filter(Boolean).join(' ')} style={coords ?? { top: 0, left: 0, visibility: 'hidden' }}>
          <span className="app-tooltip-label">{content}</span>
          {meta ? <span className="app-tooltip-meta">{meta}</span> : null}
        </div>,
        document.body,
      ) : null}
    </>
  );
}
