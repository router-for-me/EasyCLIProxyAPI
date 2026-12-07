import { useEffect, useRef, useState } from 'react';

export type PresencePhase = 'entering' | 'present' | 'exiting';
export interface PresenceEntry<T> { key: string; item: T; phase: PresencePhase }

export function reconcilePresence<T>(previous: readonly PresenceEntry<T>[], next: readonly T[], keyOf: (item: T) => string): PresenceEntry<T>[] {
  const wanted = new Set(next.map(keyOf));
  const prevKeys = new Set(previous.map((e) => e.key));
  const result: PresenceEntry<T>[] = next.map((item) => {
    const key = keyOf(item);
    return { key, item, phase: prevKeys.has(key) ? 'present' : 'entering' };
  });
  previous.forEach((entry, index) => {
    if (wanted.has(entry.key)) return;
    let pos = 0;
    for (let cursor = index - 1; cursor >= 0; cursor -= 1) {
      const found = result.findIndex((o) => o.key === previous[cursor].key);
      if (found >= 0) { pos = found + 1; break; }
    }
    result.splice(pos, 0, { key: entry.key, item: entry.item, phase: 'exiting' });
  });
  return result;
}

export function usePresence<T>(items: readonly T[], keyOf: (item: T) => string, exitMs = 180): PresenceEntry<T>[] {
  const [entries, setEntries] = useState<PresenceEntry<T>[]>(() => items.map((item) => ({ key: keyOf(item), item, phase: 'present' })));
  const timersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  useEffect(() => {
    for (const key of new Set(items.map(keyOf))) {
      const timer = timersRef.current.get(key);
      if (timer !== undefined) { clearTimeout(timer); timersRef.current.delete(key); }
    }
    setEntries((prev) => reconcilePresence(prev, items, keyOf));
  }, [items, keyOf]);

  useEffect(() => {
    for (const entry of entries) {
      if (entry.phase !== 'exiting' || timersRef.current.has(entry.key)) continue;
      if (exitMs <= 0) {
        setEntries((prev) => prev.filter((item) => item.key !== entry.key || item.phase !== 'exiting'));
        continue;
      }
      const key = entry.key;
      timersRef.current.set(key, setTimeout(() => {
        timersRef.current.delete(key);
        setEntries((prev) => prev.filter((item) => item.key !== key || item.phase !== 'exiting'));
      }, exitMs));
    }
  }, [entries, exitMs]);

  useEffect(() => () => { timersRef.current.forEach(clearTimeout); timersRef.current.clear(); }, []);
  return entries;
}
