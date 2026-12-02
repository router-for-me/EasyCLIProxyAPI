import { isRecord } from './managementApi';
import { providerForFile, quotaRowsFor, type AuthFile, type QuotaRow, type QuotaState } from './quotaService';

type CodexWindow = 'primary' | 'secondary';
type ObservationTime = { observedAtMs: number; observedAtSubMs: number };
type TimedValue = ObservationTime & { value: number };
type ObservedWindow = ObservationTime & {
  usedPercent: number;
  windowMinutes?: TimedValue;
  resetAtMs?: TimedValue;
};

/** Page-local observations, kept separately from the shared manual quota cache. */
export type CodexObservedQuota = {
  primary?: ObservedWindow;
  secondary?: ObservedWindow;
};

const windows: readonly CodexWindow[] = ['primary', 'secondary'];

// Core serializes time.Time as RFC3339Nano. Date.parse alone normalizes some
// invalid calendar dates and loses the sub-millisecond ordering of responses.
function observationTime(value: unknown): ObservationTime | undefined {
  if (typeof value !== 'string') return undefined;
  const parts = /^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?([Zz]|[+-]\d{2}:\d{2})$/.exec(value);
  if (!parts) return undefined;
  const [, yearText, monthText, dayText, hourText, minuteText, secondText, fraction = '', zone] = parts;
  const year = Number(yearText);
  const month = Number(monthText);
  const day = Number(dayText);
  const hour = Number(hourText);
  const minute = Number(minuteText);
  const second = Number(secondText);
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const monthDays = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  if (year < 1 || month < 1 || month > 12 || day < 1 || day > monthDays[month - 1]
    || hour > 23 || minute > 59 || second > 59) return undefined;
  if (zone.toUpperCase() !== 'Z' && (Number(zone.slice(1, 3)) > 23 || Number(zone.slice(4, 6)) > 59)) return undefined;
  // Feed WebKit the standard three-digit JS date format, not a Go nanosecond fraction.
  const digits = fraction.padEnd(9, '0');
  const observedAtMs = Date.parse(`${yearText}-${monthText}-${dayText}T${hourText}:${minuteText}:${secondText}.${digits.slice(0, 3)}${zone.toUpperCase()}`);
  if (!Number.isFinite(observedAtMs)) return undefined;
  return { observedAtMs, observedAtSubMs: Number(digits.slice(3)) };
}

function compareTimes(left: ObservationTime, right: ObservationTime): number {
  return left.observedAtMs - right.observedAtMs || left.observedAtSubMs - right.observedAtSubMs;
}

// Unlike Number(), do not accept booleans, arrays, hex, empty strings, etc.
function decimal(value: unknown): number | undefined {
  if (typeof value !== 'string' && typeof value !== 'number') return undefined;
  if (typeof value === 'string' && !/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(value.trim())) return undefined;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : undefined;
}

function positiveInteger(value: unknown): number | undefined {
  const parsed = decimal(value);
  return parsed !== undefined && Number.isSafeInteger(parsed) && parsed > 0 ? parsed : undefined;
}

function signalMap(value: unknown): Map<string, unknown> {
  const result = new Map<string, unknown>();
  const duplicates = new Set<string>();
  if (!isRecord(value)) return result;
  for (const [name, raw] of Object.entries(value)) {
    const key = name.toLowerCase();
    if (!/^x-codex-(primary|secondary)-(used-percent|window-minutes|reset-at|reset-after-seconds)$/.test(key)) continue;
    // Differently cased duplicates are ambiguous; do not pick one arbitrarily.
    if (result.has(key) || duplicates.has(key)) {
      result.delete(key);
      duplicates.add(key);
    } else {
      result.set(key, raw);
    }
  }
  return result;
}

function readWindow(signals: Map<string, unknown>, kind: CodexWindow, time: ObservationTime): ObservedWindow | undefined {
  const prefix = `x-codex-${kind}-`;
  const usedPercent = decimal(signals.get(`${prefix}used-percent`));
  if (usedPercent === undefined || usedPercent < 0 || usedPercent > 100) return undefined;

  const minutes = positiveInteger(signals.get(`${prefix}window-minutes`));
  const windowMinutes = minutes !== undefined && Number.isSafeInteger(minutes * 60)
    ? { value: minutes, ...time } : undefined;
  const resetSeconds = positiveInteger(signals.get(`${prefix}reset-at`));
  let reset = resetSeconds === undefined ? undefined : resetSeconds * 1_000;
  if (reset !== undefined && (!Number.isSafeInteger(reset) || !Number.isFinite(new Date(reset).getTime()))) reset = undefined;
  if (reset === undefined) {
    const after = decimal(signals.get(`${prefix}reset-after-seconds`));
    if (after !== undefined && Number.isSafeInteger(after) && after >= 0) {
      const relative = time.observedAtMs + after * 1_000;
      if (Number.isSafeInteger(relative) && Number.isFinite(new Date(relative).getTime())) reset = relative;
    }
  }
  return {
    usedPercent,
    ...time,
    ...(windowMinutes ? { windowMinutes } : {}),
    ...(reset !== undefined ? { resetAtMs: { value: reset, ...time } } : {}),
  };
}

/**
 * Merge only actual, timestamped account-level percentage observations. Core
 * replaces the header set for each response, so keep each window separately
 * and retain its previously observed duration/reset when a later response is
 * sparse. model_quotas can retain an older snapshot no longer in file.quota;
 * only its exact, un-namespaced account-level headers are considered.
 */
export function mergeCodexObservations(
  previous: CodexObservedQuota | undefined,
  file: AuthFile,
): CodexObservedQuota | undefined {
  if (providerForFile(file) !== 'codex') return undefined;
  const snapshots: Array<{ time: ObservationTime; signals: Map<string, unknown> }> = [];
  const addSnapshot = (value: unknown) => {
    if (!isRecord(value)) return;
    const time = observationTime(value.observed_at);
    if (time) snapshots.push({ time, signals: signalMap(value.signals) });
  };
  addSnapshot(file.quota);
  if (isRecord(file.model_quotas)) Object.values(file.model_quotas).forEach(addSnapshot);
  // Process old-to-new so a model snapshot can supply metadata before the
  // latest credential snapshot supplies a newer, sparse percentage.
  snapshots.sort((left, right) => compareTimes(left.time, right.time));
  let next = previous;
  for (const snapshot of snapshots) {
    for (const kind of windows) {
      const candidate = readWindow(snapshot.signals, kind, snapshot.time);
      if (!candidate) continue;
      const old = next?.[kind];
      const order = old ? compareTimes(candidate, old) : 1;
      if (old && order <= 0) {
        // An older sparse snapshot can still fill metadata, independently
        // timed, without changing the newest percentage. Equal timestamps
        // cannot arbitrate conflicting percentages.
        if (order === 0 && candidate.usedPercent !== old.usedPercent) continue;
        const duration = candidate.windowMinutes;
        const reset = candidate.resetAtMs;
        const windowMinutes = duration && (!old.windowMinutes || compareTimes(duration, old.windowMinutes) > 0)
          ? duration : old.windowMinutes;
        const resetAtMs = reset && (!old.resetAtMs || compareTimes(reset, old.resetAtMs) > 0)
          ? reset : old.resetAtMs;
        if (windowMinutes === old.windowMinutes && resetAtMs === old.resetAtMs) continue;
        next = { ...next, [kind]: { ...old, windowMinutes, resetAtMs } };
        continue;
      }
      next = {
        ...next,
        [kind]: {
          ...candidate,
          windowMinutes: candidate.windowMinutes ?? old?.windowMinutes,
          resetAtMs: candidate.resetAtMs ?? old?.resetAtMs,
        },
      };
    }
  }
  return next;
}

const finiteTimestamp = (value: unknown): number | undefined =>
  typeof value === 'number' && Number.isFinite(value) ? value : undefined;

/**
 * Overlay observations on a quota snapshot for display only. The caller must
 * pass the observation for the current Codex file, never store the result in
 * the shared quota cache. Manual snapshots win ties; an explicit failure with
 * unknown or newer timing and any in-flight loading state are left intact.
 */
export function applyCodexObservations(
  quota: QuotaState,
  observed: CodexObservedQuota | undefined,
): QuotaState {
  if (!observed || quota.status === 'loading') return quota;
  const available = windows.map((kind) => observed[kind]).filter((window): window is ObservedWindow => Boolean(window));
  if (!available.length) return quota;
  if (quota.status === 'error') {
    const failedAt = finiteTimestamp(quota.failedAtMs);
    if (failedAt === undefined || !available.some((window) => window.observedAtMs > failedAt)) return quota;
  }

  const manualAt = finiteTimestamp(quota.fetchedAt);
  const candidates = windows.filter((kind) => {
    const window = observed[kind];
    return window && (manualAt === undefined || window.observedAtMs > manualAt);
  });
  if (!candidates.length) return quota;

  const isNewerMetadata = (field: TimedValue | undefined) =>
    field !== undefined && (manualAt === undefined || field.observedAtMs > manualAt);
  const payload: Record<string, unknown> = {};
  for (const kind of windows) {
    const window = observed[kind];
    // Include existing main rows in the ordering even if there is no update.
    if (!window && !quota.rows.some((row) => row.codexWindow === kind)) continue;
    const duration = window?.windowMinutes;
    const reset = window?.resetAtMs;
    payload[`${kind}_window`] = {
      used_percent: window?.usedPercent ?? 0,
      ...(isNewerMetadata(duration) ? { limit_window_seconds: duration!.value * 60 } : {}),
      ...(isNewerMetadata(reset) ? { reset_at: reset!.value / 1_000 } : {}),
    };
  }
  const generated = quotaRowsFor('codex', { rate_limit: payload });
  const rows = [...quota.rows];
  let freshest = manualAt ?? -Infinity;
  for (const row of generated) {
    const kind = row.codexWindow;
    if (!kind || !candidates.includes(kind)) continue;
    const window = observed[kind]!;
    const index = rows.findIndex((item) => item.codexWindow === kind);
    const existing = rows[index];
    const updated: QuotaRow = existing ? {
      ...existing,
      remainingPercent: row.remainingPercent,
      ...(isNewerMetadata(window.windowMinutes) ? { label: row.label } : {}),
      ...(isNewerMetadata(window.resetAtMs) ? { reset: row.reset, resetAtMs: row.resetAtMs } : {}),
    } : row;
    if (index >= 0) {
      rows[index] = updated;
    } else {
      const order = generated.findIndex((item) => item.codexWindow === kind);
      const nextMain = rows.findIndex((item) => item.codexWindow
        && generated.findIndex((other) => other.codexWindow === item.codexWindow) > order);
      const firstExtra = rows.findIndex((item) => !item.codexWindow);
      const insertion = nextMain >= 0 ? nextMain : firstExtra >= 0 ? firstExtra : rows.length;
      rows.splice(insertion, 0, updated);
    }
    freshest = Math.max(freshest, window.observedAtMs);
  }
  return {
    ...quota,
    status: 'success',
    rows,
    fetchedAt: freshest,
    ...(quota.status === 'error' ? { error: undefined, errorStatus: undefined, failedAtMs: undefined } : {}),
  };
}
