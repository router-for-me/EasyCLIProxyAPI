import { useEffect, useRef } from 'react';
import { onUsageRecordsUpdated } from './events';
import { createRefreshScheduler } from './refreshScheduler';
import { windowActivity } from './windowActivity';

const REFRESH_INTERVAL_MS = 2_000;
type Scheduler = ReturnType<typeof createRefreshScheduler>;
type Activity = typeof windowActivity;

/** @internal The effect's subscription and scheduling lifecycle. */
export function startCredentialTrafficRefresh(
  refresh: () => Promise<void>,
  scheduler: Scheduler,
  activity: Activity = windowActivity,
  subscribeUsage = onUsageRecordsUpdated,
): () => void {
  let disposed = false;
  let queued = false;
  let unlisten: (() => void) | undefined;

  const requestRefresh = () => {
    if (disposed || queued || !activity.active()) return;
    queued = true;
    void scheduler.schedule(async () => {
      queued = false;
      if (!disposed && activity.active()) await refresh();
    }).catch(() => {});
  };

  const stopActivity = activity.subscribe(() => {
    if (disposed) return;
    if (activity.active()) {
      // Native usage events may be suppressed while the window is hidden.
      requestRefresh();
    } else {
      scheduler.cancelPending();
      queued = false;
    }
  });

  void subscribeUsage(requestRefresh).then((stop) => {
    if (disposed) stop();
    else unlisten = stop;
  }).catch(() => {});

  return () => {
    disposed = true;
    stopActivity();
    unlisten?.();
    scheduler.cancelPending();
  };
}

export function useCredentialTrafficRefresh(enabled: boolean, refresh: () => Promise<void>): void {
  const refreshRef = useRef(refresh);
  const schedulerRef = useRef<Scheduler | null>(null);
  if (!schedulerRef.current) schedulerRef.current = createRefreshScheduler(REFRESH_INTERVAL_MS);

  useEffect(() => { refreshRef.current = refresh; }, [refresh]);
  useEffect(() => {
    if (!enabled) return;
    return startCredentialTrafficRefresh(() => refreshRef.current(), schedulerRef.current!);
  }, [enabled]);
}
