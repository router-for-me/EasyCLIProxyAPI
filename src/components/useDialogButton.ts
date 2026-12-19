import { useRef, type PointerEvent } from 'react';

// A host can swallow click before it reaches a portaled button. Give the native
// click priority, then recover a complete primary press on the same control.
export function useDialogButton(activate?: () => void) {
  const press = useRef<{ button: HTMLButtonElement; id: number } | null>(null);
  const cancel = (event: PointerEvent<HTMLButtonElement>) => {
    if (press.current?.id === event.pointerId) press.current = null;
  };
  return {
    onPointerDownCapture(event: PointerEvent<HTMLButtonElement>) {
      const button = event.currentTarget;
      if (!event.isTrusted || !event.isPrimary || event.button !== 0 || button.disabled || !activate) return;
      press.current = { button, id: event.pointerId };
    },
    onPointerCancelCapture: cancel,
    onPointerLeave: cancel,
    onContextMenuCapture() { press.current = null; },
    onPointerUpCapture(event: PointerEvent<HTMLButtonElement>) {
      const current = press.current;
      if (!current || current.id !== event.pointerId) return;
      const { button } = current;
      const { clientX, clientY } = event;
      if (!event.isTrusted || !event.isPrimary || event.button !== 0 || button !== event.currentTarget ||
          button.disabled || !button.contains(document.elementFromPoint(clientX, clientY))) {
        press.current = null;
        return;
      }
      window.setTimeout(() => {
        if (press.current !== current) return;
        press.current = null;
        if (button.isConnected && !button.disabled && button.contains(document.elementFromPoint(clientX, clientY))) activate?.();
      }, 0);
    },
    onClickCapture() {
      press.current = null;
      activate?.();
    },
  };
}
