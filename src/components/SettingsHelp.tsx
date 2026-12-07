import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { CircleHelp } from 'lucide-react';
import { useI18n } from '../i18n';
import { clampCoord, registerOverlay, useFloatingLayout, useOutsideDismiss } from './overlayStack';

export function SettingsHelp({ label, children }: { label: string; children: ReactNode }) {
  const { t } = useI18n();
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const popover = useRef<HTMLSpanElement>(null);
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);

  const place = useCallback(() => {
    if (!trigger.current || !popover.current) return;
    const anchor = trigger.current.getBoundingClientRect();
    if (!anchor.width || !anchor.height) { setOpen(false); return; }
    const bounds = popover.current.getBoundingClientRect();
    const below = anchor.bottom + 8;
    setPosition({
      left: clampCoord(anchor.left, bounds.width, window.innerWidth, 12),
      top: Math.max(12, below + bounds.height <= window.innerHeight - 12 ? below : anchor.top - bounds.height - 8),
    });
  }, []);

  useFloatingLayout(open, place, { observe: () => [trigger.current], onReset: () => setPosition(null) });
  useOutsideDismiss(open, () => [trigger.current, popover.current], () => setOpen(false), { eventName: 'pointerdown' });

  useEffect(() => {
    if (!open) return;
    return registerOverlay({
      kind: 'popover',
      element: () => popover.current,
      onEscape: () => { setOpen(false); trigger.current?.focus({ preventScroll: true }); },
    });
  }, [open]);

  return (
    <span className="settings-help">
      <button ref={trigger} type="button" className="icon-button quiet ghost tiny-button settings-help-trigger"
        aria-label={`${label} · ${t('ui.help.label')}`} aria-expanded={open} aria-controls={id}
        aria-describedby={open ? id : undefined} onClick={() => { setPosition(null); setOpen((v) => !v); }}>
        <CircleHelp size={14} aria-hidden="true" />
      </button>
      {open ? createPortal(
        <span ref={popover} id={id} role="tooltip" data-theme-surface="overlay" className="settings-help-popover"
          style={{ left: position?.left ?? 0, top: position?.top ?? 0, visibility: position ? 'visible' : 'hidden' }}>
          {children}
        </span>,
        document.body,
      ) : null}
    </span>
  );
}
