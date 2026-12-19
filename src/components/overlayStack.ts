import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react';

export type OverlayKind = 'modal' | 'popover' | 'menu' | 'listbox' | 'tooltip';
export type AnchorTarget = HTMLElement | null | RefObject<HTMLElement | null>;

export type OverlayEntry = {
  id: symbol;
  kind: OverlayKind;
  element?: () => HTMLElement | null;
  onEscape?: () => void;
  preventEscape?: boolean;
};

const stack: OverlayEntry[] = [];
let listening = false;

export function isElementVisible(el: Element | null): boolean {
  if (!el || !el.isConnected || el.getClientRects().length === 0) return false;
  const style = window.getComputedStyle(el);
  return style.display !== 'none' && style.visibility !== 'hidden';
}

export function resolveAnchor(anchor: AnchorTarget | undefined): HTMLElement | null {
  if (!anchor) return null;
  return 'current' in anchor ? anchor.current : anchor;
}

export function clampCoord(value: number, size: number, viewport: number, edgeGap: number): number {
  return Math.max(edgeGap, Math.min(value, Math.max(edgeGap, viewport - edgeGap - size)));
}

export function computeAnchoredCoords(
  anchorRect: DOMRect,
  panelRect: DOMRect,
  options: {
    align?: 'start' | 'end';
    side?: 'bottom' | 'top';
    upward?: boolean;
    gap?: number;
    edgeGap?: number;
    width?: number | 'auto' | 'anchor';
    maxWidth?: number;
    maxHeight?: number;
  } = {},
): { top: number; left: number; width?: number; maxHeight?: number } {
  const { align = 'end', side = 'bottom', upward, gap = 6, edgeGap = 12, width = 'auto', maxWidth, maxHeight } = options;
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const resolvedWidth = width === 'anchor'
    ? anchorRect.width
    : typeof width === 'number'
      ? Math.min(width, Math.max(120, vw - edgeGap * 2))
      : undefined;
  const effectiveWidth = resolvedWidth ?? Math.min(maxWidth ?? vw - edgeGap * 2, panelRect.width || 280);
  const preferredLeft = align === 'end' ? anchorRect.right - effectiveWidth : anchorRect.left;
  const left = clampCoord(preferredLeft, effectiveWidth, vw, edgeGap);

  const spaceBelow = Math.max(0, vh - edgeGap - anchorRect.bottom - gap);
  const spaceAbove = Math.max(0, anchorRect.top - gap - edgeGap);
  const desiredHeight = maxHeight ? Math.min(panelRect.height || 200, maxHeight, vh - edgeGap * 2) : (panelRect.height || 200);
  const openUp = upward !== undefined
    ? upward
    : side === 'top'
      ? spaceAbove >= desiredHeight || spaceAbove > spaceBelow
      : spaceBelow < desiredHeight && spaceAbove > spaceBelow;
  const available = openUp ? spaceAbove : spaceBelow;
  const clampedMaxHeight = maxHeight ? Math.max(120, Math.min(maxHeight, available)) : undefined;
  const renderHeight = clampedMaxHeight ? Math.min(desiredHeight, clampedMaxHeight) : desiredHeight;
  const desiredTop = openUp ? anchorRect.top - gap - renderHeight : anchorRect.bottom + gap;
  const top = clampCoord(desiredTop, renderHeight, vh, edgeGap);

  return { top, left, width: resolvedWidth, maxHeight: clampedMaxHeight };
}

export function useFloatingLayout(
  open: boolean,
  place: () => void,
  options: { observe?: () => Array<HTMLElement | null>; onReset?: () => void; onMove?: (event: Event) => void; throttle?: boolean } = {},
) {
  const placeRef = useRef(place);
  placeRef.current = place;
  const optsRef = useRef(options);
  optsRef.current = options;

  useLayoutEffect(() => {
    if (!open) {
      optsRef.current.onReset?.();
      return undefined;
    }
    placeRef.current();
    let frame = 0;
    const run = (event?: Event) => {
      if (event && optsRef.current.onMove) {
        optsRef.current.onMove(event);
        return;
      }
      if (!optsRef.current.throttle) {
        placeRef.current();
        return;
      }
      if (frame) return;
      frame = window.requestAnimationFrame(() => {
        frame = 0;
        placeRef.current();
      });
    };
    const observer = optsRef.current.observe && typeof ResizeObserver !== 'undefined'
      ? new ResizeObserver(() => run())
      : null;
    if (observer) {
      for (const el of optsRef.current.observe?.() ?? []) {
        if (el) observer.observe(el);
      }
    }
    window.addEventListener('resize', run);
    window.addEventListener('scroll', run, true);
    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      observer?.disconnect();
      window.removeEventListener('resize', run);
      window.removeEventListener('scroll', run, true);
    };
  }, [open, place]);
}

export function useOutsideDismiss(
  open: boolean,
  getTargets: () => Array<HTMLElement | null | undefined>,
  onDismiss: () => void,
  options: { eventName?: 'mousedown' | 'pointerdown'; focusOutside?: boolean } = {},
) {
  const { eventName = 'mousedown', focusOutside = false } = options;
  const targetsRef = useRef(getTargets);
  targetsRef.current = getTargets;
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (!open) return undefined;
    const handle = (event: Event) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (targetsRef.current().some((el) => el?.contains(target))) return;
      dismissRef.current();
    };
    document.addEventListener(eventName, handle);
    if (focusOutside) document.addEventListener('focusin', handle);
    return () => {
      document.removeEventListener(eventName, handle);
      if (focusOutside) document.removeEventListener('focusin', handle);
    };
  }, [open, eventName, focusOutside]);
}

function handleWindowKeyDown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229 || stack.length === 0) return;
  for (let index = stack.length - 1; index >= 0; index -= 1) {
    const entry = stack[index];
    if (entry.element && !isElementVisible(entry.element())) continue;
    if (!entry.onEscape && !entry.preventEscape) return;
    event.preventDefault();
    event.stopPropagation();
    entry.onEscape?.();
    return;
  }
}

function syncListener() {
  if (typeof window === 'undefined') return;
  if (stack.length > 0 && !listening) {
    window.addEventListener('keydown', handleWindowKeyDown, true);
    listening = true;
  } else if (stack.length === 0 && listening) {
    window.removeEventListener('keydown', handleWindowKeyDown, true);
    listening = false;
  }
}

export function registerOverlay(config: Omit<OverlayEntry, 'id'>): () => void {
  // Dialogs can become busy or change their close handler while still on the stack.
  const entry: OverlayEntry = {
    id: Symbol('overlay'), kind: config.kind, element: config.element,
    get onEscape() { return config.onEscape; },
    get preventEscape() { return config.preventEscape; },
  };
  stack.push(entry);
  syncListener();
  return () => {
    const index = stack.indexOf(entry);
    if (index >= 0) stack.splice(index, 1);
    syncListener();
  };
}

export function getTopOverlay(kind?: OverlayKind): OverlayEntry | null {
  for (let index = stack.length - 1; index >= 0; index -= 1) {
    const entry = stack[index];
    if (kind && entry.kind !== kind) continue;
    if (!entry.element || isElementVisible(entry.element())) return entry;
  }
  return null;
}

export function hasOpenOverlay(kind?: OverlayKind): boolean {
  return getTopOverlay(kind) !== null;
}
