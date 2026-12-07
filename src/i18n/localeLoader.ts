import { en, ja, ptBR, ru, zhCN, zhTW, type MessageKey } from './resources';
import type { AppLocale } from './index';

export type LocaleDictionary = Partial<Record<MessageKey, string>>;

const syncResources: Record<AppLocale, LocaleDictionary> = {
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  ja,
  en,
  ru,
  'pt-BR': ptBR,
};

export function getSyncLocaleDictionary(locale: AppLocale): LocaleDictionary | undefined {
  return syncResources[locale];
}

export async function loadLocaleDictionary(locale: AppLocale): Promise<LocaleDictionary> {
  return syncResources[locale];
}
