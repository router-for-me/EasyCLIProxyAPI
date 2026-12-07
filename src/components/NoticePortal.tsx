import { useLayoutEffect, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

type NoticeHost = { element: HTMLDivElement; users: number; dispose: () => void };
const hosts = new WeakMap<Document, NoticeHost>();
const DIALOG_SELECTOR = '[role="dialog"], [role="alertdialog"]';

function acquireHost(doc: Document) {
  let host = hosts.get(doc);
  if (!host) {
    const element = doc.createElement('div');
    element.className = 'app-notice-stack';
    let observedDialog: Element | undefined;
    let frame = 0;
    const mayAffectDialog = (node: Node) =>
      node instanceof Element && (node.matches(DIALOG_SELECTOR) || node.querySelector(DIALOG_SELECTOR) !== null);
    const placeHost = () => {
      frame = 0;
      const dialogs = Array.from(doc.querySelectorAll(DIALOG_SELECTOR)).filter((d) => d.getBoundingClientRect().height > 0);
      const dialog = dialogs[dialogs.length - 1];
      const parent = dialog ?? doc.body;
      if (element.parentElement !== parent) parent.appendChild(element);
      if (dialog !== observedDialog) {
        if (observedDialog) resizeObserver.unobserve(observedDialog);
        if (dialog) resizeObserver.observe(dialog);
        observedDialog = dialog;
      }
      let bottom = 24;
      const vh = doc.documentElement.clientHeight;
      const bounds = element.getBoundingClientRect();
      const idealTop = vh - 24 - Math.min(element.scrollHeight, vh - 48);
      const buttons = dialog
        ? Array.from(dialog.querySelectorAll('button')).filter((b) => !element.contains(b))
            .map((b) => b.getBoundingClientRect()).filter((r) => r.width > 0 && r.height > 0)
        : [];
      const lastBottom = Math.max(0, ...buttons.map((r) => r.bottom));
      const footer = buttons.filter((r) => r.bottom >= lastBottom - 8);
      if (footer.some((r) => r.right > bounds.left && r.left < bounds.right && r.bottom > idealTop && r.top < vh - 24)) {
        bottom = Math.max(24, vh - Math.min(...footer.map((r) => r.top)) + 12);
      }
      const value = `${bottom}px`;
      if (element.style.getPropertyValue('--notice-bottom') !== value) element.style.setProperty('--notice-bottom', value);
    };
    const schedulePlace = () => {
      if (!frame) frame = doc.defaultView?.requestAnimationFrame(placeHost) ?? 0;
      if (!frame) placeHost();
    };
    const resizeObserver = new ResizeObserver(schedulePlace);
    const onDialogAnimationEnd = (e: AnimationEvent) => { if (e.target === observedDialog) schedulePlace(); };
    const observer = new MutationObserver((records) => {
      if (observedDialog || records.some((r) => (r.type === 'attributes' ? mayAffectDialog(r.target)
        : [...r.addedNodes, ...r.removedNodes].some(mayAffectDialog)))) schedulePlace();
    });
    placeHost();
    observer.observe(doc.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['open', 'hidden', 'role'] });
    resizeObserver.observe(element);
    doc.defaultView?.addEventListener('resize', schedulePlace);
    doc.addEventListener('animationend', onDialogAnimationEnd, true);
    host = {
      element, users: 0,
      dispose() {
        if (frame) doc.defaultView?.cancelAnimationFrame(frame);
        observer.disconnect(); resizeObserver.disconnect();
        doc.defaultView?.removeEventListener('resize', schedulePlace);
        doc.removeEventListener('animationend', onDialogAnimationEnd, true);
        element.remove();
      },
    };
    hosts.set(doc, host);
  }
  host.users += 1;
  const acquired = host;
  return {
    element: acquired.element,
    release() { if (--acquired.users === 0) { acquired.dispose(); hosts.delete(doc); } },
  };
}

export function NoticePortal({ children }: { children: ReactNode }) {
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const acquired = acquireHost(document);
    setHost(acquired.element);
    return acquired.release;
  }, []);
  useLayoutEffect(() => { if (host) host.scrollTop = host.scrollHeight; }, [host]);
  return host ? createPortal(children, host) : null;
}
