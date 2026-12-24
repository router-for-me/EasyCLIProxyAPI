import { setAppLocale } from '../services/appSettings';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { MessageKey, MessageVariables } from './resources';
import { getSyncLocaleDictionary, loadLocaleDictionary } from './localeLoader';

export { turkishText } from './localeLoader';

export type AppLocale = 'zh-CN' | 'zh-TW' | 'ja' | 'en' | 'ru' | 'pt-BR' | 'tr';

export const languageOptions: ReadonlyArray<{
  value: AppLocale;
  nativeLabel: string;
}> = [
  { value: 'zh-CN', nativeLabel: '简体中文' },
  { value: 'zh-TW', nativeLabel: '繁體中文' },
  { value: 'ja', nativeLabel: '日本語' },
  { value: 'en', nativeLabel: 'English' },
  { value: 'ru', nativeLabel: 'Русский' },
  { value: 'pt-BR', nativeLabel: 'Português (Brasil)' },
  { value: 'tr', nativeLabel: 'Türkçe' },
];

const STORAGE_KEY = 'easy-cli-proxy-api.locale';
let currentLocale: AppLocale = 'en';

export const supportedLocales: readonly AppLocale[] = ['zh-CN', 'zh-TW', 'ja', 'en', 'ru', 'pt-BR', 'tr'];

export function getCurrentLocale(): AppLocale {
  return currentLocale;
}

export function setCurrentLocale(locale: AppLocale): void {
  currentLocale = normalizeLocale(locale);
}

export function normalizeLocale(value: string | null | undefined): AppLocale {
  const normalized = value?.trim().toLowerCase() ?? '';
  if (normalized.startsWith('ja')) return 'ja';
  if (normalized.startsWith('ru')) return 'ru';
  if (/^tr(?:[-_]|$)/.test(normalized)) return 'tr';
  if (normalized === 'pt' || normalized === 'pt-br' || normalized === 'pt_br') return 'pt-BR';
  if (
    normalized === 'zh-tw'
    || normalized === 'zh-hk'
    || normalized === 'zh-mo'
    || normalized.startsWith('zh-hant')
  ) return 'zh-TW';
  if (normalized.startsWith('zh')) return 'zh-CN';
  return 'en';
}

export function detectInitialLocale(): AppLocale {
  if (typeof window === 'undefined') return 'en';
  try {
    const saved = window.localStorage.getItem(STORAGE_KEY);
    if (saved) return normalizeLocale(saved);
  } catch {
  }
  return normalizeLocale(window.navigator.languages?.[0] ?? window.navigator.language);
}

export async function ensureLocaleLoaded(locale: AppLocale): Promise<void> {
  const normalized = normalizeLocale(locale);
  const needsDevEnglishFallback =
    import.meta.env?.DEV
    && normalized !== 'en'
    && normalized !== 'zh-CN'
    && normalized !== 'zh-TW';
  if (needsDevEnglishFallback) {
    await Promise.all([loadLocaleDictionary(normalized), loadLocaleDictionary('en')]);
  } else {
    await loadLocaleDictionary(normalized);
  }
}

function interpolate(template: string, variables?: MessageVariables): string {
  if (!variables) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(variables, name) ? String(variables[name]) : match,
  );
}

export function translate(locale: AppLocale, key: MessageKey, variables?: MessageVariables): string {
  const primary = getSyncLocaleDictionary(locale)?.[key];
  const resolved = primary ?? getSyncLocaleDictionary('en')?.[key] ?? key;
  return interpolate(resolved, variables);
}

type I18nContextValue = {
  locale: AppLocale;
  setLocale: (locale: AppLocale) => void;
  t: (key: MessageKey, variables?: MessageVariables) => string;
  formatNumber: (value: number, options?: Intl.NumberFormatOptions) => string;
  formatDate: (value: Date | number | string, options?: Intl.DateTimeFormatOptions) => string;
};

const I18nContext = createContext<I18nContextValue | null>(null);

export function I18nProvider({ children, syncNativeLocale = true }: { children: ReactNode; syncNativeLocale?: boolean }) {
  const [locale, updateLocale] = useState<AppLocale>(detectInitialLocale);
  const [readyLocale, setReadyLocale] = useState<AppLocale | null>(() =>
    getSyncLocaleDictionary(locale) ? locale : null,
  );
  const mountedRef = useRef(true);
  const localeReqRef = useRef(0);
  setCurrentLocale(locale);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; localeReqRef.current += 1; };
  }, []);

  useEffect(() => {
    if (getSyncLocaleDictionary(locale)) {
      setReadyLocale((cur) => (cur === locale ? cur : locale));
      return;
    }
    const reqId = ++localeReqRef.current;
    void ensureLocaleLoaded(locale)
      .then(() => {
        if (mountedRef.current && reqId === localeReqRef.current) setReadyLocale(locale);
      })
      .catch((error) => {
        console.warn('Failed to load locale dictionary', locale, error);
        if (mountedRef.current && reqId === localeReqRef.current) setReadyLocale((cur) => cur ?? locale);
      });
    return () => {
      if (localeReqRef.current === reqId) localeReqRef.current += 1;
    };
  }, [locale]);

  const setLocale = useCallback((nextLocale: AppLocale) => {
    const normalized = normalizeLocale(nextLocale);
    const reqId = ++localeReqRef.current;
    if (getSyncLocaleDictionary(normalized)) {
      updateLocale(normalized);
      setReadyLocale(normalized);
      return;
    }
    void ensureLocaleLoaded(normalized)
      .then(() => {
        if (!mountedRef.current || reqId !== localeReqRef.current) return;
        updateLocale(normalized);
        setReadyLocale(normalized);
      })
      .catch((error) => {
        console.warn('Failed to switch locale dictionary', normalized, error);
      });
  }, []);

  useEffect(() => {
    document.documentElement.lang = locale;
    document.documentElement.dir = 'ltr';
    try {
      window.localStorage.setItem(STORAGE_KEY, locale);
    } catch {
    }
    if (syncNativeLocale) void setAppLocale({ locale }).catch((error) => {
      console.warn('Failed to synchronize the app locale with the native shell', error);
    });
  }, [locale, syncNativeLocale]);

  const activeLocale = readyLocale ?? locale;
  const t = useCallback(
    (key: MessageKey, variables?: MessageVariables) => translate(activeLocale, key, variables),
    [activeLocale],
  );
  const formatNumber = useCallback(
    (value: number, options?: Intl.NumberFormatOptions) => formatCachedNumber(activeLocale, value, options),
    [activeLocale],
  );
  const formatDate = useCallback(
    (value: Date | number | string, options?: Intl.DateTimeFormatOptions) => formatCachedDate(activeLocale, value, options),
    [activeLocale],
  );

  const context = useMemo<I18nContextValue>(
    () => ({ locale: activeLocale, setLocale, t, formatNumber, formatDate }),
    [activeLocale, formatDate, formatNumber, setLocale, t],
  );

  if (readyLocale === null) return null;

  return <I18nContext.Provider value={context}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const context = useContext(I18nContext);
  if (!context) throw new Error('useI18n must be used inside I18nProvider');
  return context;
}
