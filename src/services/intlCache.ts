const MAX_CACHE_ENTRIES = 256;

type FormatterCache<T> = {
  byKey: Map<string, T>;
  byRef: WeakMap<object, Map<string, T>>;
};

function createCache<T>(): FormatterCache<T> {
  return { byKey: new Map(), byRef: new WeakMap() };
}

const numberCache = createCache<Intl.NumberFormat>();
const dateTimeCache = createCache<Intl.DateTimeFormat>();
const relativeTimeCache = createCache<Intl.RelativeTimeFormat>();

function optionsKey(locale: string, options?: object): string {
  if (!options) return locale;
  const record = options as Record<string, unknown>;
  let key = locale;
  for (const prop in record) {
    if (Object.prototype.hasOwnProperty.call(record, prop)) {
      const value = record[prop];
      if (value !== undefined) key += `|${prop}=${String(value)}`;
    }
  }
  return key;
}

function getCached<T>(
  cache: FormatterCache<T>,
  locale: string | undefined,
  options: object | undefined,
  create: () => T,
): T {
  const loc = locale ?? '';
  if (options) {
    let byLocale = cache.byRef.get(options);
    const refHit = byLocale?.get(loc);
    if (refHit !== undefined) return refHit;
    const key = optionsKey(loc, options);
    let formatter = cache.byKey.get(key);
    if (formatter === undefined) {
      if (cache.byKey.size >= MAX_CACHE_ENTRIES) {
        const oldest = cache.byKey.keys().next().value;
        if (oldest !== undefined) cache.byKey.delete(oldest);
      }
      formatter = create();
      cache.byKey.set(key, formatter);
    }
    if (!byLocale) {
      byLocale = new Map();
      cache.byRef.set(options, byLocale);
    }
    byLocale.set(loc, formatter);
    return formatter;
  }
  let formatter = cache.byKey.get(loc);
  if (formatter !== undefined) return formatter;
  if (cache.byKey.size >= MAX_CACHE_ENTRIES) {
    const oldest = cache.byKey.keys().next().value;
    if (oldest !== undefined) cache.byKey.delete(oldest);
  }
  formatter = create();
  cache.byKey.set(loc, formatter);
  return formatter;
}

export function getNumberFormat(
  locale?: string,
  options?: Intl.NumberFormatOptions,
): Intl.NumberFormat {
  return getCached(numberCache, locale, options, () => new Intl.NumberFormat(locale, options));
}

export function getDateTimeFormat(
  locale?: string,
  options?: Intl.DateTimeFormatOptions,
): Intl.DateTimeFormat {
  return getCached(dateTimeCache, locale, options, () => new Intl.DateTimeFormat(locale, options));
}

export function getRelativeTimeFormat(
  locale?: string,
  options?: Intl.RelativeTimeFormatOptions,
): Intl.RelativeTimeFormat {
  return getCached(relativeTimeCache, locale, options, () => new Intl.RelativeTimeFormat(locale, options));
}

export function formatCachedNumber(
  locale: string | undefined,
  value: number,
  options?: Intl.NumberFormatOptions,
): string {
  return getNumberFormat(locale, options).format(value);
}

export function formatCachedDate(
  locale: string | undefined,
  value: Date | number | string,
  options?: Intl.DateTimeFormatOptions,
): string {
  const date = value instanceof Date ? value : new Date(value);
  return getDateTimeFormat(locale, options).format(date);
}

export function formatCachedRelativeTime(
  locale: string | undefined,
  value: number,
  unit: Intl.RelativeTimeFormatUnit,
  options?: Intl.RelativeTimeFormatOptions,
): string {
  return getRelativeTimeFormat(locale, options).format(value, unit);
}
