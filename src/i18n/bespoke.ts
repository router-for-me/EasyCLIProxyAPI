import { getCurrentLocale, turkishText, type AppLocale } from './index';
import { toTraditional } from './traditional';

export type MessageVars = Record<string, string | number>;
export type BespokeEntry = readonly [zh: string, en: string, ja: string, ru?: string, ptBR?: string];

export function interpolateText(template: string, variables?: MessageVars): string {
  if (!variables) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(variables, name) ? String(variables[name]) : match,
  );
}

/**
 * Shared engine for auxiliary feature-scoped dictionaries.
 * Keeps `ptBR` as a live mutable object (required by auxiliary fallback tests)
 * and lazily caches `zh-TW` conversions once per key instead of re-converting per render.
 */
export function createBespokeI18n<T extends Record<string, BespokeEntry>>(
  entries: T,
  zhTWOverrides?: Partial<Record<keyof T, string>>,
) {
  type Key = keyof T & string;
  const ptBR: Partial<Record<Key, string>> = {};
  for (const key of Object.keys(entries) as Key[]) {
    const pt = entries[key][4];
    if (pt !== undefined) ptBR[key] = pt;
  }
  const zhTWCache = new Map<Key, string>();

  function text(key: Key, locale: AppLocale = getCurrentLocale(), variables?: MessageVars): string {
    const item = entries[key];
    if (!item) return key;
    let value: string;
    if (locale === 'tr') {
      value = turkishText(item[1]);
    } else if (locale === 'pt-BR') {
      value = ptBR[key] ?? item[1];
    } else if (locale === 'zh-TW') {
      let cached = zhTWCache.get(key);
      if (cached === undefined) {
        cached = zhTWOverrides?.[key] ?? toTraditional(item[0]);
        zhTWCache.set(key, cached);
      }
      value = cached;
    } else if (locale === 'ru') {
      value = item[3] ?? item[1];
    } else if (locale === 'ja') {
      value = item[2] ?? item[1];
    } else if (locale === 'en') {
      value = item[1];
    } else {
      value = item[0];
    }
    return interpolateText(value, variables);
  }

  return { ptBR, text };
}
