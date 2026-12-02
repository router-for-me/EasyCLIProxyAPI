import { describe, expect, it } from 'bun:test';
import { createRefreshScheduler } from '../src/services/refreshScheduler';
import { startCredentialTrafficRefresh } from '../src/services/useCredentialTrafficRefresh';

const INTERVAL_MS = 25;
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const flush = async () => { for (let i = 0; i < 5; i += 1) await Promise.resolve(); };
const deferred = <T>() => {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};
const waitFor = async (condition: () => boolean) => {
  const deadline = Date.now() + 1_000;
  while (!condition()) {
    if (Date.now() > deadline) throw new Error('Timed out waiting for refresh');
    await sleep(5);
  }
};

function fixture(initiallyActive = true) {
  let active = initiallyActive;
  const activityListeners = new Set<() => void>();
  const usageListeners = new Set<() => void>();
  return {
    activity: {
      active: () => active,
      subscribe: (listener: () => void) => {
        activityListeners.add(listener);
        return () => { activityListeners.delete(listener); };
      },
    },
    subscribeUsage: async (listener: () => void) => {
      usageListeners.add(listener);
      return () => { usageListeners.delete(listener); };
    },
    emit: () => usageListeners.forEach((listener) => listener()),
    setActive: (value: boolean) => {
      active = value;
      activityListeners.forEach((listener) => listener());
    },
    listeners: () => [activityListeners.size, usageListeners.size],
  };
}

describe('credential traffic refresh', () => {
  it('coalesces bursts into one trailing request without overlapping or polling while idle', async () => {
    const source = fixture();
    const first = deferred<void>();
    let requests = 0;
    let inFlight = 0;
    let maxInFlight = 0;
    const stop = startCredentialTrafficRefresh(async () => {
      requests += 1;
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      if (requests === 1) await first.promise;
      inFlight -= 1;
    }, createRefreshScheduler(INTERVAL_MS), source.activity, source.subscribeUsage);
    try {
      await flush();
      source.emit();
      for (let i = 0; i < 1_000; i += 1) source.emit();
      await sleep(INTERVAL_MS * 2);
      expect(requests).toBe(1);
      first.resolve();
      await waitFor(() => requests === 2);
      await sleep(INTERVAL_MS * 3);
      expect(requests).toBe(2);
      expect(maxInFlight).toBe(1);
    } finally {
      first.resolve();
      stop();
    }
    expect(source.listeners()).toEqual([0, 0]);
  });

  it('continues refreshing under constant traffic rather than debouncing indefinitely', async () => {
    const source = fixture();
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => { requests += 1; },
      createRefreshScheduler(INTERVAL_MS), source.activity, source.subscribeUsage);
    const events = setInterval(source.emit, 4);
    try {
      await sleep(175);
      expect(requests).toBeGreaterThanOrEqual(3);
      clearInterval(events);
      await sleep(INTERVAL_MS * 3);
      const afterTrailing = requests;
      await sleep(INTERVAL_MS * 3);
      expect(requests).toBe(afterTrailing);
    } finally {
      clearInterval(events);
      stop();
    }
  });

  it('cancels queued work while hidden and catches up on every resume', async () => {
    const source = fixture();
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => { requests += 1; },
      createRefreshScheduler(INTERVAL_MS), source.activity, source.subscribeUsage);
    try {
      await flush();
      source.emit();
      await flush();
      expect(requests).toBe(1);
      source.emit();
      source.setActive(false);
      source.emit();
      await sleep(INTERVAL_MS * 3);
      expect(requests).toBe(1);
      source.setActive(true);
      await waitFor(() => requests === 2);
      // Events can be suppressed by the native backend, so resume must catch up
      // even when no event was delivered during the hidden period.
      source.setActive(false);
      await sleep(INTERVAL_MS * 2);
      source.setActive(true);
      await waitFor(() => requests === 3);
    } finally {
      stop();
    }
  });

  it('keeps one request in flight across disable and re-enable', async () => {
    const source = fixture();
    const scheduler = createRefreshScheduler(0);
    const first = deferred<void>();
    let requests = 0;
    let current = 0;
    let maximum = 0;
    const refresh = async () => {
      requests += 1;
      current += 1;
      maximum = Math.max(maximum, current);
      if (requests === 1) await first.promise;
      current -= 1;
    };
    const stopFirst = startCredentialTrafficRefresh(refresh, scheduler, source.activity, source.subscribeUsage);
    await flush();
    source.emit();
    stopFirst();
    const stopSecond = startCredentialTrafficRefresh(refresh, scheduler, source.activity, source.subscribeUsage);
    try {
      await flush();
      source.emit();
      expect(requests).toBe(1);
      first.resolve();
      await waitFor(() => requests === 2);
      expect(maximum).toBe(1);
    } finally {
      first.resolve();
      stopSecond();
    }
  });

  it('defers a catch-up until an in-flight request finishes after hide and resume', async () => {
    const source = fixture();
    const first = deferred<void>();
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => {
      requests += 1;
      if (requests === 1) await first.promise;
    }, createRefreshScheduler(0), source.activity, source.subscribeUsage);
    try {
      await flush();
      source.emit();
      source.emit(); // queued before hide, must be replaced by the resume catch-up
      source.setActive(false);
      source.setActive(true);
      expect(requests).toBe(1);
      first.resolve();
      await waitFor(() => requests === 2);
      await sleep(INTERVAL_MS * 2);
      expect(requests).toBe(2);
    } finally {
      first.resolve();
      stop();
    }
  });

  it('cancels a queued request when disabled', async () => {
    const source = fixture();
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => { requests += 1; },
      createRefreshScheduler(INTERVAL_MS), source.activity, source.subscribeUsage);
    await flush();
    source.emit();
    await flush();
    source.emit();
    expect(requests).toBe(1);
    stop();
    await sleep(INTERVAL_MS * 3);
    expect(requests).toBe(1);
    expect(source.listeners()).toEqual([0, 0]);
  });

  it('cleans up a late subscription and ignores stale events after disposal', async () => {
    const source = fixture();
    const registration = deferred<() => void>();
    let listener: (() => void) | undefined;
    let unlistens = 0;
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => { requests += 1; },
      createRefreshScheduler(INTERVAL_MS), source.activity, (handler) => {
        listener = handler;
        return registration.promise;
      });
    listener!();
    await flush();
    expect(requests).toBe(1);
    listener!(); // queued while the first request's throttle interval is active
    stop();
    registration.resolve(() => { unlistens += 1; });
    listener!(); // a callback already queued by the transport
    source.setActive(false);
    source.setActive(true);
    await sleep(INTERVAL_MS * 3);
    expect(requests).toBe(1);
    expect(unlistens).toBe(1);
    expect(source.listeners()).toEqual([0, 0]);
  });

  it('handles rejected refreshes and continues with the trailing request', async () => {
    const source = fixture();
    const first = deferred<void>();
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => {
      requests += 1;
      if (requests === 1) await first.promise;
    }, createRefreshScheduler(0), source.activity, source.subscribeUsage);
    try {
      await flush();
      source.emit();
      source.emit();
      first.reject(new Error('request failed'));
      await waitFor(() => requests === 2);
      source.emit();
      await waitFor(() => requests === 3);
    } finally {
      stop();
    }
  });

  it('handles a rejected usage subscription and still catches up on resume', async () => {
    const source = fixture(false);
    let requests = 0;
    const stop = startCredentialTrafficRefresh(async () => { requests += 1; },
      createRefreshScheduler(0), source.activity, () => Promise.reject(new Error('listen failed')));
    try {
      await flush();
      source.setActive(true);
      await waitFor(() => requests === 1);
    } finally {
      stop();
    }
  });
});
