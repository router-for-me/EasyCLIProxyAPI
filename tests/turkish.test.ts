import { describe, expect, it } from 'bun:test';
import { normalizeLocale, translate } from '../src/i18n';
import { en, tr, type MessageKey } from '../src/i18n/resources';
import { mcpSkillsText } from '../src/i18n/mcpSkills';
import { templateMessages, templateText } from '../src/i18n/templateConfig';
import { configDocumentMessages } from '../src/pages/configManagement/configDocumentMessages';
import { preloadConfigTranslations } from '../src/pages/configManagement/translation';

function checkTranslations(source: Record<string, string>, translated: Record<string, string>) {
  const variables = (text: string) => text.match(/\{\{?\w+\}\}?/g)?.sort() ?? [];
  expect(Object.keys(translated).sort()).toEqual(Object.keys(source).sort());
  for (const [key, value] of Object.entries(source)) {
    expect(translated[key].trim(), key).not.toBe('');
    expect(variables(translated[key]), key).toEqual(variables(value));
  }
}

describe('Turkish locale', () => {
  it('recognizes Turkish language tags without matching unrelated preferences', () => {
    for (const tag of ['tr', 'tr-TR', ' TR_tr ', 'tr-CY']) expect(normalizeLocale(tag)).toBe('tr');
    expect(normalizeLocale('true')).toBe('en');
  });

  it('covers the main dictionary and preserves variables and technical values', () => {
    checkTranslations(en, tr);
    expect(translate('tr', 'app.nav.home')).toBe('Ana Sayfa');
    expect(translate('tr', 'common.save')).toBe('Kaydet');
    expect(translate('tr', 'easyMode.steps.current', { current: 1, total: 3 })).toBe('Adım 1 / 3');
    for (const key of Object.keys(en) as MessageKey[]) {
      for (const term of en[key].match(/\b\w+:\/\/|\b[A-Z]+_[A-Z_]+\b|\b\d{5,}\b/g) ?? []) {
        expect(tr[key], key).toContain(term);
      }
    }
  });

  it('localizes configuration and feature-specific messages', async () => {
    checkTranslations(await preloadConfigTranslations('en'), await preloadConfigTranslations('tr'));
    checkTranslations(configDocumentMessages('en'), configDocumentMessages('tr'));
    expect(configDocumentMessages('tr').start).toBe('Çekirdeği başlat');
    expect(mcpSkillsText('title', 'tr')).toBe('MCP ve beceriler');
    expect(templateText(templateMessages.save, 'tr')).toBe('Ayarları kaydet');
    expect(templateText({ zh: '示例', en: 'Untranslated example' }, 'tr')).toBe('Untranslated example');
  });
});
