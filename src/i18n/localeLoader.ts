import { en, ja, ptBR, ru, tr, zhCN, zhTW, type MessageKey } from './resources';
import type { AppLocale } from './index';
export { turkishText } from './turkishText';

export type LocaleDictionary = Partial<Record<MessageKey, string>>;

const syncResources: Record<AppLocale, LocaleDictionary> = {
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  ja,
  en,
  ru,
  tr,
  'pt-BR': ptBR,
};

export function getSyncLocaleDictionary(locale: AppLocale): LocaleDictionary | undefined {
  return syncResources[locale];
}

export async function loadLocaleDictionary(locale: AppLocale): Promise<LocaleDictionary> {
  return syncResources[locale];
}
