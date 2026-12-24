import { useCallback, useEffect, useState } from 'react';
import { useI18n, type AppLocale } from '../../i18n';

type MessageTree = { [key: string]: string | MessageTree };
type FlatMessages = Record<string, string>;

const loaders: Record<AppLocale, () => Promise<{ default: MessageTree }>> = {
  en: () => import('./en.json'),
  ja: () => import('./en.json'),
  ru: () => import('./ru.json'),
  'zh-CN': () => import('./zh-CN.json'),
  'zh-TW': () => import('./zh-TW.json'),
  tr: () => import('./tr.json'),
  'pt-BR': () => import('./pt-BR.json'),
};

const flatCache = new Map<AppLocale, FlatMessages>();
const inflight = new Map<AppLocale, Promise<FlatMessages>>();
const listeners = new Set<() => void>();

function flattenTree(tree: MessageTree, prefix = '', out: FlatMessages = {}): FlatMessages {
  for (const [key, value] of Object.entries(tree)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (typeof value === 'string') out[path] = value;
    else if (value && typeof value === 'object') flattenTree(value, path, out);
  }
  return out;
}

export function preloadConfigTranslations(locale: AppLocale): Promise<FlatMessages> {
  const key = locale === 'ja' ? 'en' : locale;
  const cached = flatCache.get(key);
  if (cached) return Promise.resolve(cached);
  const existing = inflight.get(key);
  if (existing) return existing;
  const promise = loaders[key]()
    .then((mod) => {
      const flat = flattenTree(mod.default);
      flatCache.set(key, flat);
      if (key === 'en') flatCache.set('ja', flat);
      listeners.forEach((fn) => fn());
      return flat;
    })
    .finally(() => {
      inflight.delete(key);
    });
  inflight.set(key, promise);
  return promise;
}

export function useTranslation() {
  const { locale } = useI18n();
  const key = locale === 'ja' ? 'en' : locale;
  const [, setTick] = useState(0);

  useEffect(() => {
    const bump = () => setTick((n) => n + 1);
    listeners.add(bump);
    if (!flatCache.has(key)) void preloadConfigTranslations(key);
    if (key !== 'en' && !flatCache.has('en')) void preloadConfigTranslations('en');
    return () => {
      listeners.delete(bump);
    };
  }, [key]);

  const active = flatCache.get(key);
  const fallback = flatCache.get('en');

  const t = useCallback(
    (msgKey: string, variables?: Record<string, string | number>) => {
      const template = active?.[msgKey] ?? fallback?.[msgKey] ?? String(variables?.defaultValue ?? msgKey);
      if (!variables) return template;
      return template.replace(/\{\{\s*(\w+)\s*\}\}/g, (match, name: string) =>
        Object.prototype.hasOwnProperty.call(variables, name) ? String(variables[name]) : match,
      );
    },
    [active, fallback],
  );
  return { t };
}
