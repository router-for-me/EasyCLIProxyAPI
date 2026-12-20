import { beforeEach, describe, expect, it } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { PluginNavIcon } from '../src/components/PluginNavIcon';
import { resetPluginLogoCacheForTest } from '../src/components/ProviderLogo';

const render = (logo?: string, size = 16) => renderToStaticMarkup(createElement(PluginNavIcon, { logo, size, locked: false }));

describe('PluginNavIcon', () => {
  beforeEach(() => resetPluginLogoCacheForTest());

  it('renders the plugin logo image, with the generic icon in place until it loads', () => {
    const html = render('https://raw.githubusercontent.com/isinghmitesh/cpa-plugin-fairshare/main/logo.svg');
    expect(html).toContain('<img');
    expect(html).toContain('src="https://raw.githubusercontent.com/isinghmitesh/cpa-plugin-fairshare/main/logo.svg"');
    expect(html).toContain('class="nav-plugin-logo"');
    expect(html).toContain('width="16"');
    expect(html).toContain('lucide-app-window');
    expect(html).not.toContain('lucide-puzzle');
  });

  it('does not request cached remote logos while plugin navigation is locked', () => {
    for (const size of [15, 16]) {
      const html = renderToStaticMarkup(createElement(PluginNavIcon, {
        logo: 'https://example.org/logo.svg', size, locked: true,
      }));
      expect(html).not.toContain('<img');
      expect(html).toContain('lucide-app-window');
      expect(html).toContain(`width="${size}"`);
    }
  });

  it('keeps the AppWindow icon, sized as before, when the plugin has no logo', () => {
    for (const logo of [undefined, '', '   ']) {
      const html = render(logo);
      expect(html).not.toContain('<img');
      expect(html).toContain('lucide-app-window');
      expect(html).toContain('width="16"');
      expect(html).toContain('aria-hidden="true"');
      expect(html).not.toContain('lucide-puzzle');
    }
  });

  it('keeps the AppWindow icon for a logo URL that is not http or https', () => {
    for (const logo of ['javascript:alert(1)', 'data:image/svg+xml;base64,AAAA', 'file:///logo.svg']) {
      const html = render(logo, 15);
      expect(html).not.toContain('<img');
      expect(html).toContain('lucide-app-window');
      expect(html).toContain('width="15"');
    }
  });
});
