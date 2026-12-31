import { useCallback, useEffect, useId, useReducer, useRef, useState, type ReactNode } from 'react';
import { NoticePortal } from './components/NoticePortal';
import { Notice } from './components/Notice';
import { useI18n } from './i18n';
import { usePrivacyMask } from './privacy';
import type { MessageKey } from './i18n/resources';
import {
  appNoticeReducer,
  initialAppNoticeState,
  type AppNotice,
  type AppNoticeAction,
  type AppNoticeState,
  type NoticeTone,
  type NoticeMessage,
} from './services/appNotice';

export type { NoticeTone, NoticeMessage, AppNotice, AppNoticeState, AppNoticeAction };

export interface UseAppNoticeReturn {
  showNotice: (message: NoticeMessage, tone?: NoticeTone) => void;
  clearNotice: () => void;
  notice: AppNotice | null;
  revision: number;
}

export function useAppNotice(source?: MessageKey): UseAppNoticeReturn {
  const [state, dispatch] = useReducer(appNoticeReducer, initialAppNoticeState);
  const owner = useId();

  const showNotice = useCallback((message: NoticeMessage, tone: NoticeTone = 'success') => {
    dispatch({ type: 'show', notice: { owner, source, message, tone } });
  }, [owner, source]);

  const clearNotice = useCallback(() => {
    dispatch({ type: 'dismiss', owner });
  }, [owner]);

  return {
    showNotice,
    clearNotice,
    notice: state.notice,
    revision: state.revision,
  };
}

export interface InlineNoticeProps {
  notice?: AppNotice | null;
  revision?: number;
  duration?: number;
  action?: ReactNode;
  onDismiss?: () => void;
  className?: string;
}

export function InlineNotice({
  notice,
  action,
  onDismiss,
  className = '',
}: InlineNoticeProps) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();

  // Notices often echo credential names or backend errors that contain them.
  const message = privacy.text(notice
    ? typeof notice.message === 'string' ? notice.message : t(notice.message.key, notice.message.variables)
    : '');

  if (!notice || !message.trim()) {
    return null;
  }

  return (
    <Notice
      tone={notice.tone}
      className={('action-feedback inline-notice ' + notice.tone + (className ? ' ' + className : '')).trim()}
      bodyClassName="action-feedback-text"
      bodyTabIndex={0}
      dismissClassName="action-feedback-dismiss"
      action={action}
      onDismiss={onDismiss}
    >
      {notice.source ? <strong className="action-feedback-source">{t(notice.source)}: </strong> : null}
      <span className="action-feedback-message">{message}</span>
    </Notice>
  );
}

type FloatingNoticeProps = InlineNoticeProps & { onDismissStart?: () => void };

export function FloatingNotice(props: FloatingNoticeProps) {
  const { t } = useI18n();
  const { notice, revision } = props;
  if (!notice) return null;
  const message = typeof notice.message === 'string' ? notice.message : t(notice.message.key, notice.message.variables);
  if (!message.trim()) return null;
  const instanceKey = revision !== undefined ? `${notice.tone}:${message}:${revision}` : `${notice.tone}:${message}`;
  return <FloatingNoticeInstance key={instanceKey} {...props} notice={notice} />;
}

function FloatingNoticeInstance({ notice, duration, action, onDismissStart, onDismiss, className }: FloatingNoticeProps & { notice: AppNotice }) {
  const [dismissed, setDismissed] = useState(false);
  const [closing, setClosing] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const entryRef = useRef<HTMLDivElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const dismissRef = useRef(onDismiss);
  useEffect(() => { dismissRef.current = onDismiss; }, [onDismiss]);
  const finishDismiss = useCallback(() => {
    const entry = entryRef.current;
    if (entry?.contains(document.activeElement)) {
      const dialog = entry.closest('dialog, [role="dialog"], [role="alertdialog"]');
      const previous = returnFocusRef.current;
      const target = previous?.isConnected && !previous.matches(':disabled')
        && !previous.closest('.app-notice-stack') && (!dialog || dialog.contains(previous))
        ? previous
        : Array.from(dialog?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), [tabindex="0"]') ?? [])
          .find(control => !control.closest('.app-notice-stack') && control.getClientRects().length > 0);
      target?.focus();
    }
    setDismissed(true);
    dismissRef.current?.();
  }, []);
  const dismiss = useCallback(() => {
    onDismissStart?.();
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) finishDismiss();
    else setClosing(true);
  }, [finishDismiss, onDismissStart]);
  useEffect(() => {
    if (!closing) return;
    const timer = window.setTimeout(finishDismiss, 160);
    return () => window.clearTimeout(timer);
  }, [closing, finishDismiss]);
  const autoDismissMs = duration ?? (notice.tone === 'success' ? 6_000 : notice.tone === 'info' ? 5_000 : 0);
  useEffect(() => {
    if (dismissed || closing || hovered || focused || autoDismissMs <= 0) return;
    const timer = window.setTimeout(dismiss, autoDismissMs);
    return () => window.clearTimeout(timer);
  }, [dismissed, closing, hovered, focused, autoDismissMs, notice, dismiss]);
  if (dismissed) return null;
  return <NoticePortal>
    <div ref={entryRef} className="app-notice-entry" data-closing={closing || undefined}
      onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}
      onFocusCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) {
          returnFocusRef.current = event.relatedTarget instanceof HTMLElement ? event.relatedTarget : null;
        }
        setFocused(true);
      }}
      onBlurCapture={(event) => { if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false); }}
      onKeyDown={(event) => { if (event.key !== 'Tab') event.stopPropagation(); }}
      onClick={(event) => event.stopPropagation()} onMouseDown={(event) => event.stopPropagation()}>
      <InlineNotice notice={notice} action={action} onDismiss={dismiss} className={className} />
    </div>
  </NoticePortal>;
}

type GlobalNoticeItem = {
  id: number;
  notice: AppNotice;
  duration?: number;
};

let nextGlobalNoticeId = 1;
let globalNotices: GlobalNoticeItem[] = [];
const globalNoticeListeners = new Set<() => void>();

function notifyGlobalNoticeListeners() {
  for (const listener of globalNoticeListeners) listener();
}

export function publishGlobalNotice(
  message: NoticeMessage,
  tone: NoticeTone = 'info',
  options?: { source?: MessageKey; duration?: number },
) {
  if (typeof message === 'string' && !message.trim()) return;
  const id = nextGlobalNoticeId++;
  globalNotices = [
    ...globalNotices.slice(-3),
    {
      id,
      notice: {
        owner: `global-${id}`,
        source: options?.source,
        message,
        tone,
      },
      duration: options?.duration,
    },
  ];
  notifyGlobalNoticeListeners();
}

export function dismissGlobalNotice(id: number) {
  const next = globalNotices.filter((item) => item.id !== id);
  if (next.length === globalNotices.length) return;
  globalNotices = next;
  notifyGlobalNoticeListeners();
}

export function GlobalNoticeViewport() {
  const [, setVersion] = useState(0);
  useEffect(() => {
    const listener = () => setVersion((value) => value + 1);
    globalNoticeListeners.add(listener);
    return () => {
      globalNoticeListeners.delete(listener);
    };
  }, []);
  if (!globalNotices.length) return null;
  return (
    <>
      {globalNotices.map((item) => (
        <FloatingNotice
          key={item.id}
          revision={item.id}
          notice={item.notice}
          duration={item.duration}
          onDismiss={() => dismissGlobalNotice(item.id)}
        />
      ))}
    </>
  );
}

export function MessageNotice({ message, tone = 'error', onDismiss, source }: {
  message?: NoticeMessage | null;
  tone?: NoticeTone;
  onDismiss?: () => void;
  source?: MessageKey;
}) {
  const owner = useId();
  return <FloatingNotice notice={message ? { owner, message, tone, source } : null} onDismiss={onDismiss} />;
}

export const ActionFeedback = FloatingNotice;
