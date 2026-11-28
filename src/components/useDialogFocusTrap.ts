import { useEffect, useRef, type RefObject } from 'react';
import { registerOverlay } from './overlayStack';

const FOCUSABLE_SELECTOR = [
  'button:not(:disabled)',
  '[href]',
  'input:not(:disabled)',
  'select:not(:disabled)',
  'textarea:not(:disabled)',
  '[contenteditable="true"]',
  '[tabindex]:not([tabindex="-1"])',
].join(',');

let bodyLockCount = 0;
let bodyOverflowBeforeLock = '';
let lockedWorkspace: HTMLElement | null = null;
let workspaceOverflowXBeforeLock = '';
let workspaceOverflowYBeforeLock = '';

function lockBodyScroll() {
  if (bodyLockCount === 0) {
    bodyOverflowBeforeLock = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const workspace = document.querySelector<HTMLElement>('.workspace');
    if (workspace) {
      lockedWorkspace = workspace;
      workspaceOverflowXBeforeLock = workspace.style.overflowX;
      workspaceOverflowYBeforeLock = workspace.style.overflowY;
      workspace.style.overflowX = 'hidden';
      workspace.style.overflowY = 'hidden';
    }
  }
  bodyLockCount += 1;
  return () => {
    bodyLockCount = Math.max(0, bodyLockCount - 1);
    if (bodyLockCount === 0) {
      document.body.style.overflow = bodyOverflowBeforeLock;
      if (lockedWorkspace) {
        lockedWorkspace.style.overflowX = workspaceOverflowXBeforeLock;
        lockedWorkspace.style.overflowY = workspaceOverflowYBeforeLock;
        lockedWorkspace = null;
      }
    }
  };
}

function visible(element: HTMLElement) {
  const style = window.getComputedStyle(element);
  return style.display !== 'none' && style.visibility !== 'hidden' && element.getClientRects().length > 0;
}

function focusableElements(container: HTMLElement) {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(visible);
}

function topModal() {
  const dialogs = Array.from(document.querySelectorAll<HTMLElement>(
    'dialog[open], [role="dialog"][aria-modal="true"], [role="alertdialog"][aria-modal="true"]',
  )).filter(visible);
  return dialogs[dialogs.length - 1] ?? null;
}

type DialogFocusOptions = {
  onEscape?: () => void;
  initialFocusRef?: RefObject<HTMLElement | null>;
  preventEscape?: boolean;
};

export function useDialogFocusTrap<T extends HTMLElement>({
  onEscape,
  initialFocusRef,
  preventEscape = false,
}: DialogFocusOptions = {}) {
  const dialogRef = useRef<T>(null);
  const escapeRef = useRef(onEscape);
  const initialFocus = useRef(initialFocusRef);
  const preventEscapeRef = useRef(preventEscape);
  const previousFocusRef = useRef<HTMLElement | null>(
    typeof document !== 'undefined' && document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null,
  );

  escapeRef.current = onEscape;
  initialFocus.current = initialFocusRef;
  preventEscapeRef.current = preventEscape;

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return undefined;

    const previousFocus = previousFocusRef.current
      ?? (document.activeElement instanceof HTMLElement && !dialog.contains(document.activeElement)
        ? document.activeElement
        : null);
    const unlockBodyScroll = lockBodyScroll();
    const unregisterOverlay = registerOverlay({
      kind: 'modal',
      element: () => dialogRef.current,
      get onEscape() {
        return escapeRef.current;
      },
      get preventEscape() {
        return preventEscapeRef.current;
      },
    });
    const frame = window.requestAnimationFrame(() => {
      if (dialog.contains(document.activeElement) && document.activeElement !== dialog) return;
      const requested = initialFocus.current?.current;
      const autoFocus = dialog.querySelector<HTMLElement>('[autofocus]');
      const first = focusableElements(dialog)[0];
      const target = requested && visible(requested) ? requested : autoFocus ?? first ?? dialog;
      if (!dialog.hasAttribute('tabindex') && target === dialog) dialog.tabIndex = -1;
      target.focus();
    });

    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (topModal() !== dialog) return;
      if (event.key !== 'Tab') return;

      const controls = focusableElements(dialog);
      if (controls.length === 0) {
        event.preventDefault();
        dialog.focus();
        return;
      }
      const first = controls[0];
      const last = controls[controls.length - 1];
      const focusInside = dialog.contains(document.activeElement);
      if (event.shiftKey && (!focusInside || document.activeElement === first)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (!focusInside || document.activeElement === last)) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.cancelAnimationFrame(frame);
      document.removeEventListener('keydown', handleKeyDown, true);
      unregisterOverlay();
      unlockBodyScroll();
      if (!dialog.isConnected) {
        if (previousFocus?.isConnected && !dialog.contains(previousFocus)) previousFocus.focus();
        previousFocusRef.current = null;
      }
    };
  }, []);

  return dialogRef;
}
