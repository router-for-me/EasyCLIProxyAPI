import type { MessageKey } from './resources';
import type { AppLocale } from './index';

export type LocaleDictionary = Partial<Record<MessageKey, string>>;

const cache: Partial<Record<AppLocale, LocaleDictionary>> = {};
const inflight: Partial<Record<AppLocale, Promise<LocaleDictionary>>> = {};

const loaders: Record<AppLocale, () => Promise<{ default: LocaleDictionary }>> = {
  'zh-CN': () => import('virtual:i18n-locale/zh-CN'),
  'zh-TW': () => import('virtual:i18n-locale/zh-TW'),
  en: () => import('virtual:i18n-locale/en'),
  ja: () => import('virtual:i18n-locale/ja'),
  ru: () => import('virtual:i18n-locale/ru'),
  'pt-BR': () => import('virtual:i18n-locale/pt-BR'),
};

export function getSyncLocaleDictionary(locale: AppLocale): LocaleDictionary | undefined {
  return cache[locale];
}

export async function loadLocaleDictionary(locale: AppLocale): Promise<LocaleDictionary> {
  const cached = cache[locale];
  if (cached) return cached;
  return (inflight[locale] ??= loaders[locale]()
    .then((mod) => {
      cache[locale] = mod.default;
      return mod.default;
    })
    .finally(() => {
      delete inflight[locale];
    }));
}
