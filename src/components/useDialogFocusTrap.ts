import { useEffect, useRef, type RefObject } from 'react';
import { isElementVisible, registerOverlay } from './overlayStack';

const FOCUSABLE_SELECTOR = 'button:not(:disabled),[href],input:not(:disabled),select:not(:disabled),textarea:not(:disabled),[contenteditable="true"],[tabindex]:not([tabindex="-1"])';
const MODAL_SELECTOR = 'dialog[open], [role="dialog"][aria-modal="true"], [role="alertdialog"][aria-modal="true"]';

let bodyLockCount = 0;
let savedBodyOverflow = '';
let lockedWorkspace: HTMLElement | null = null;
let savedWorkspaceX = '';
let savedWorkspaceY = '';

function lockBodyScroll() {
  if (bodyLockCount === 0) {
    savedBodyOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const workspace = document.querySelector<HTMLElement>('.workspace');
    if (workspace) {
      lockedWorkspace = workspace;
      savedWorkspaceX = workspace.style.overflowX;
      savedWorkspaceY = workspace.style.overflowY;
      workspace.style.overflowX = 'hidden';
      workspace.style.overflowY = 'hidden';
    }
  }
  bodyLockCount += 1;
  return () => {
    bodyLockCount = Math.max(0, bodyLockCount - 1);
    if (bodyLockCount > 0) return;
    document.body.style.overflow = savedBodyOverflow;
    if (lockedWorkspace) {
      lockedWorkspace.style.overflowX = savedWorkspaceX;
      lockedWorkspace.style.overflowY = savedWorkspaceY;
      lockedWorkspace = null;
    }
  };
}

const focusableElements = (container: HTMLElement) =>
  Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(isElementVisible);

const topModal = () => {
  const dialogs = Array.from(document.querySelectorAll<HTMLElement>(MODAL_SELECTOR)).filter(isElementVisible);
  return dialogs[dialogs.length - 1] ?? null;
};

type DialogFocusOptions = {
  onEscape?: () => void;
  initialFocusRef?: RefObject<HTMLElement | null>;
  preventEscape?: boolean;
};

export function useDialogFocusTrap<T extends HTMLElement>({
  onEscape, initialFocusRef, preventEscape = false,
}: DialogFocusOptions = {}) {
  const dialogRef = useRef<T>(null);
  const optsRef = useRef({ onEscape, initialFocusRef, preventEscape });
  optsRef.current = { onEscape, initialFocusRef, preventEscape };
  const previousFocusRef = useRef<HTMLElement | null>(
    typeof document !== 'undefined' && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return undefined;
    const previousFocus = previousFocusRef.current
      ?? (document.activeElement instanceof HTMLElement && !dialog.contains(document.activeElement) ? document.activeElement : null);
    const unlockBodyScroll = lockBodyScroll();
    const unregisterOverlay = registerOverlay({
      kind: 'modal',
      element: () => dialogRef.current,
      get onEscape() { return optsRef.current.onEscape; },
      get preventEscape() { return optsRef.current.preventEscape; },
    });
    const frame = window.requestAnimationFrame(() => {
      if (dialog.contains(document.activeElement) && document.activeElement !== dialog) return;
      const requested = optsRef.current.initialFocusRef?.current;
      const target = (requested && isElementVisible(requested) ? requested : null)
        ?? dialog.querySelector<HTMLElement>('[autofocus]')
        ?? focusableElements(dialog)[0]
        ?? dialog;
      if (!dialog.hasAttribute('tabindex') && target === dialog) dialog.tabIndex = -1;
      target.focus();
    });
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Tab' || topModal() !== dialog) return;
      const controls = focusableElements(dialog);
      if (controls.length === 0) { event.preventDefault(); dialog.focus(); return; }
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
