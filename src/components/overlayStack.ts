export type OverlayKind = 'modal' | 'popover' | 'menu' | 'listbox' | 'tooltip';

export type OverlayEntry = {
  id: symbol;
  kind: OverlayKind;
  element?: () => HTMLElement | null;
  onEscape?: () => void;
  preventEscape?: boolean;
};

const stack: OverlayEntry[] = [];
let listening = false;

function isEntryActive(entry: OverlayEntry): boolean {
  if (!entry.element) return true;
  const el = entry.element();
  if (!el || !el.isConnected) return false;
  const style = window.getComputedStyle(el);
  return style.display !== 'none' && style.visibility !== 'hidden' && el.getClientRects().length > 0;
}

function handleWindowKeyDown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || stack.length === 0) return;
  for (let index = stack.length - 1; index >= 0; index -= 1) {
    const entry = stack[index];
    if (!isEntryActive(entry)) continue;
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
  const entry: OverlayEntry = { id: Symbol('overlay'), ...config };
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
    if (isEntryActive(entry)) return entry;
  }
  return null;
}

export function hasOpenOverlay(kind?: OverlayKind): boolean {
  return getTopOverlay(kind) !== null;
}
