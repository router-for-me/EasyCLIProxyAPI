import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, supportedLocales, translate } from '../src/i18n';
import { pluginOAuthText } from '../src/i18n/pluginOAuth';
import { OAuthLoginPage } from '../src/pages/ManagementPages';
import { OAuthAccountPreview } from '../src/pages/OAuthAccountPreview';
import { OAuthLoginDialog } from '../src/pages/OAuthLoginDialog';
import { PluginsPage } from '../src/pages/PluginsPage';
import type { OAuthAccountSummary } from '../src/services/authFiles';

describe('OAuth intro banner, card layout polish, and login dialog', () => {
  it('localizes the updated OAuth intro copy, plugin card, and dialog keys in every locale', () => {
    const featuredNames: Record<(typeof supportedLocales)[number], string> = {
      'zh-CN': 'ECPA 精选插件',
      'zh-TW': 'ECPA 精選插件',
      en: 'ECPA Featured Plugins',
      ja: 'ECPA 厳選プラグイン',
      ru: 'Избранные плагины ECPA',
      'pt-BR': 'Plugins em destaque do ECPA',
    };

    for (const locale of supportedLocales) {
      const title = translate(locale, 'oauth.intro.title');
      const body = translate(locale, 'oauth.intro.body');
      const openPlugins = translate(locale, 'oauth.intro.openPlugins');
      const viewFiles = translate(locale, 'oauth.intro.viewFiles');
      const moreTitle = translate(locale, 'oauth.morePlugins.title');
      const moreSubtitle = translate(locale, 'oauth.morePlugins.subtitle');
      const moreAction = translate(locale, 'oauth.morePlugins.action');
      const vertexAction = translate(locale, 'oauth.vertex.cardAction');
      const refreshLink = translate(locale, 'oauth.refreshLink');
      const pluginRefresh = pluginOAuthText('refresh', locale);

      for (const value of [
        title,
        body,
        openPlugins,
        viewFiles,
        moreTitle,
        moreSubtitle,
        moreAction,
        vertexAction,
        refreshLink,
        pluginRefresh,
        translate(locale, 'oauth.callbackLabel'),
        translate(locale, 'oauth.dialog.starting'),
        translate(locale, 'oauth.dialog.regenerated'),
        translate(locale, 'oauth.dialog.headlessHint'),
      ]) {
        expect(value.trim()).not.toBe('');
      }
      expect(title).toContain(featuredNames[locale]);
      expect(openPlugins.toLowerCase()).toContain(featuredNames[locale].toLowerCase());
      expect(moreSubtitle).toContain(featuredNames[locale]);
    }
  });

  it('renders intro buttons, compact Vertex action, and dashed ECPA featured plugins card', () => {
    const html = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <OAuthLoginPage
          onOpenFeaturedPlugins={() => {}}
          onOpenAuthFiles={() => {}}
        />
      </I18nProvider>,
    );

    expect(html).toContain('oauth-intro-actions');
    expect(html).toContain(translate('en', 'oauth.intro.title'));
    expect(html).toContain(translate('en', 'oauth.intro.openPlugins'));
    expect(html).toContain(translate('en', 'oauth.intro.viewFiles'));
    expect(html).toContain(translate('en', 'oauth.vertex.cardAction'));
    expect(html).toContain('surface-dashed oauth-more-plugins-card');
    expect(html).toContain(translate('en', 'oauth.morePlugins.title'));
    expect(html).toContain(translate('en', 'oauth.morePlugins.action'));
  });

  it('caps OAuth account preview to two single-row pills with an overflow chip', () => {
    const accounts: OAuthAccountSummary[] = [
      { name: 'a.json', provider: 'codex', label: 'first@example.test', disabled: false, identities: [] },
      { name: 'b.json', provider: 'codex', label: 'second@example.test', disabled: false, identities: [] },
      { name: 'c.json', provider: 'codex', label: 'third@example.test', disabled: false, identities: [] },
      { name: 'd.json', provider: 'codex', label: 'fourth@example.test', disabled: false, identities: [] },
    ];
    const html = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <OAuthAccountPreview accounts={accounts} providerName="Codex OAuth" onOpenAuthFiles={() => {}} />
      </I18nProvider>,
    );

    expect(html).toContain('first@example.test');
    expect(html).toContain('second@example.test');
    expect(html).not.toContain('>third@example.test<');
    expect(html).toContain('oauth-account-label');
    expect(html).toContain('oauth-account-more-button');
    expect(html).toContain(translate('en', 'oauth.accounts.more', { count: 2 }));
  });

  it('renders OAuthLoginDialog with link regeneration while waiting and after failure', () => {
    const provider = { id: 'codex', name: 'Codex OAuth', icon: '/codex.svg' };
    const waitingHtml = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <OAuthLoginDialog
          provider={provider}
          state={{
            status: 'waiting',
            polling: true,
            url: 'https://auth.example.test/authorize?state=abc',
            callbackUrl: '',
          }}
          canPickLocalBrowser
          canSubmitCallback
          onClose={() => {}}
          onRefresh={() => {}}
          onOpenUrl={() => {}}
          onCopyUrl={() => {}}
          onCopyDeviceCode={() => {}}
          onCallbackChange={() => {}}
          onSubmitCallback={() => {}}
        />
      </I18nProvider>,
    );

    expect(waitingHtml).toContain('oauth-login-dialog');
    expect(waitingHtml).toContain('oauth-auth-url-box surface-sunken');
    expect(waitingHtml).toContain(translate('en', 'oauth.openLink'));
    expect(waitingHtml).toContain(translate('en', 'oauth.copyLink'));
    expect(waitingHtml).toContain(translate('en', 'oauth.refreshLink'));
    expect(waitingHtml).toContain(translate('en', 'oauth.submitCallback'));

    const errorHtml = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <OAuthLoginDialog
          provider={provider}
          state={{ status: 'error', error: 'timeout' }}
          canPickLocalBrowser
          canSubmitCallback
          onClose={() => {}}
          onRefresh={() => {}}
          onOpenUrl={() => {}}
          onCopyUrl={() => {}}
          onCopyDeviceCode={() => {}}
          onCallbackChange={() => {}}
          onSubmitCallback={() => {}}
        />
      </I18nProvider>,
    );

    expect(errorHtml).toContain('timeout');
    expect(errorHtml).toContain(translate('en', 'oauth.refreshLink'));
  });

  it('renders the ECPA featured tab and header immediately when PluginsPage opens on initialTab="ecpa"', () => {
    const html = renderToStaticMarkup(
      <I18nProvider syncNativeLocale={false}>
        <PluginsPage initialTab="ecpa" />
      </I18nProvider>,
    );

    expect(html).toContain('plugin-topbar');
    expect(html).toContain('id="plugin-tab-ecpa"');
    expect(html).toContain('aria-labelledby="plugin-tab-ecpa"');
    expect(html).toContain('ecpa-plugins-page');
  });
});
