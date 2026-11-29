import { useEffect, useRef, useState } from 'react';

export type PresencePhase = 'entering' | 'present' | 'exiting';

export interface PresenceEntry<T> {
  key: string;
  item: T;
  phase: PresencePhase;
}

/**
 * Reconciles rendered items with the next target list so removed rows stay in their
 * visual slot while fading out before neighbors close the gap.
 */
export function reconcilePresence<T>(
  previous: readonly PresenceEntry<T>[],
  next: readonly T[],
  keyOf: (item: T) => string,
): PresenceEntry<T>[] {
  const wanted = new Set(next.map(keyOf));
  const previousKeys = new Set(previous.map((entry) => entry.key));
  const result: PresenceEntry<T>[] = next.map((item) => {
    const key = keyOf(item);
    return { key, item, phase: previousKeys.has(key) ? 'present' : 'entering' };
  });

  previous.forEach((entry, index) => {
    if (wanted.has(entry.key)) return;
    let position = 0;
    for (let cursor = index - 1; cursor >= 0; cursor -= 1) {
      const found = result.findIndex((other) => other.key === previous[cursor].key);
      if (found >= 0) {
        position = found + 1;
        break;
      }
    }
    result.splice(position, 0, { key: entry.key, item: entry.item, phase: 'exiting' });
  });

  return result;
}

export function usePresence<T>(
  items: readonly T[],
  keyOf: (item: T) => string,
  exitMs = 180,
): PresenceEntry<T>[] {
  const [entries, setEntries] = useState<PresenceEntry<T>[]>(() =>
    items.map((item) => ({ key: keyOf(item), item, phase: 'present' })),
  );
  const timersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  useEffect(() => {
    const wanted = new Set(items.map(keyOf));
    for (const key of wanted) {
      const timer = timersRef.current.get(key);
      if (timer !== undefined) {
        clearTimeout(timer);
        timersRef.current.delete(key);
      }
    }
    setEntries((previous) => reconcilePresence(previous, items, keyOf));
  }, [items, keyOf]);

  useEffect(() => {
    for (const entry of entries) {
      if (entry.phase !== 'exiting' || timersRef.current.has(entry.key)) continue;
      if (exitMs <= 0) {
        setEntries((previous) => previous.filter((item) => item.key !== entry.key || item.phase !== 'exiting'));
        continue;
      }
      const key = entry.key;
      const timer = setTimeout(() => {
        timersRef.current.delete(key);
        setEntries((previous) => previous.filter((item) => item.key !== key || item.phase !== 'exiting'));
      }, exitMs);
      timersRef.current.set(key, timer);
    }
  }, [entries, exitMs]);

  useEffect(
    () => () => {
      timersRef.current.forEach(clearTimeout);
      timersRef.current.clear();
    },
    [],
  );

  return entries;
}
