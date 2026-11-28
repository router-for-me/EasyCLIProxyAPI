import { useLayoutEffect, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

type NoticeHost = { element: HTMLDivElement; users: number; dispose: () => void };
const hosts = new WeakMap<Document, NoticeHost>();

function acquireHost(doc: Document) {
  let host = hosts.get(doc);
  if (!host) {
    const element = doc.createElement('div');
    element.className = 'app-notice-stack';
    let observedDialog: Element | undefined;
    let frame = 0;
    const dialogSelector = '[role="dialog"], [role="alertdialog"]';
    const mayAffectDialog = (node: Node) =>
      node instanceof Element && (node.matches(dialogSelector) || node.querySelector(dialogSelector) !== null);
    const placeHost = () => {
      frame = 0;
      const dialogs = Array.from(doc.querySelectorAll(dialogSelector))
        .filter(dialog => dialog.getBoundingClientRect().height > 0);
      const dialog = dialogs[dialogs.length - 1];
      const parent = dialog ?? doc.body;
      if (element.parentElement !== parent) parent.appendChild(element);
      if (dialog !== observedDialog) {
        if (observedDialog) resizeObserver.unobserve(observedDialog);
        if (dialog) resizeObserver.observe(dialog);
        observedDialog = dialog;
      }
      let bottom = 24;
      const viewportHeight = doc.documentElement.clientHeight;
      const bounds = element.getBoundingClientRect();
      const idealTop = viewportHeight - 24 - Math.min(element.scrollHeight, viewportHeight - 48);
      const buttons = dialog ? Array.from(dialog.querySelectorAll('button'))
        .filter(button => !element.contains(button))
        .map(button => button.getBoundingClientRect()).filter(rect => rect.width > 0 && rect.height > 0) : [];
      const lastBottom = Math.max(0, ...buttons.map(rect => rect.bottom));
      const footer = buttons.filter(rect => rect.bottom >= lastBottom - 8);
      if (footer.some(rect => rect.right > bounds.left && rect.left < bounds.right
        && rect.bottom > idealTop && rect.top < viewportHeight - 24)) {
        bottom = Math.max(24, viewportHeight - Math.min(...footer.map(rect => rect.top)) + 12);
      }
      const value = bottom + 'px';
      if (element.style.getPropertyValue('--notice-bottom') !== value) {
        element.style.setProperty('--notice-bottom', value);
      }
    };
    const schedulePlace = () => {
      if (!frame) frame = doc.defaultView?.requestAnimationFrame(placeHost) ?? 0;
      if (!frame) placeHost();
    };
    const resizeObserver = new ResizeObserver(schedulePlace);
    const onDialogAnimationEnd = (event: AnimationEvent) => {
      if (event.target === observedDialog) schedulePlace();
    };
    const observer = new MutationObserver((records) => {
      if (observedDialog) {
        schedulePlace();
        return;
      }
      for (const record of records) {
        if (record.type === 'attributes') {
          if (mayAffectDialog(record.target)) { schedulePlace(); return; }
          continue;
        }
        for (const node of record.addedNodes) {
          if (mayAffectDialog(node)) { schedulePlace(); return; }
        }
        for (const node of record.removedNodes) {
          if (mayAffectDialog(node)) { schedulePlace(); return; }
        }
      }
    });
    placeHost();
    observer.observe(doc.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['open', 'hidden', 'role'] });
    resizeObserver.observe(element);
    doc.defaultView?.addEventListener('resize', schedulePlace);
    doc.addEventListener('animationend', onDialogAnimationEnd, true);
    host = { element, users: 0, dispose() {
      if (frame) doc.defaultView?.cancelAnimationFrame(frame);
      observer.disconnect();
      resizeObserver.disconnect();
      doc.defaultView?.removeEventListener('resize', schedulePlace);
      doc.removeEventListener('animationend', onDialogAnimationEnd, true);
      element.remove();
    } };
    hosts.set(doc, host);
  }
  host.users += 1;
  const acquired = host;
  return {
    element: acquired.element,
    release() {
      acquired.users -= 1;
      if (acquired.users === 0) {
        acquired.dispose();
        hosts.delete(doc);
      }
    },
  };
}

export function NoticePortal({ children }: { children: ReactNode }) {
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const acquired = acquireHost(document);
    setHost(acquired.element);
    return acquired.release;
  }, []);
  useLayoutEffect(() => {
    if (host) host.scrollTop = host.scrollHeight;
  }, [host]);
  return host ? createPortal(children, host) : null;
}
