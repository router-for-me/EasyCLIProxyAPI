// Run with the Vite dev server at QUOTA_TEST_BASE (default: http://127.0.0.1:1421).
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const base = process.env.QUOTA_TEST_BASE || 'http://127.0.0.1:1421';

(async () => {
  const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--no-proxy-server'] });
  try {
    const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
    await page.route('**/*', route => route.request().url().startsWith(`${base}/`) ? route.continue() : route.abort());
    await page.goto(`${base}/tests/fixtures/quota-provider-tabs.html`);
    const strip = page.locator('.quota-page .provider-pill-strip');
    await strip.waitFor();
    const tabs = await strip.locator('.provider-pill').evaluateAll(nodes => nodes.map(node => ({
      label: node.querySelector('span:not(.provider-pill-count)')?.textContent ?? '',
      count: node.querySelector('.provider-pill-count')?.textContent ?? '',
      pressed: node.getAttribute('aria-pressed'),
    })));
    assert.deepEqual(tabs.map((tab) => [tab.label, tab.count]), [
      ['All', '6'], ['Aws-quickwork', '2'], ['Codex', '1'], ['Doubao', '1'], ['Step2api', '1'], ['Zcode', '1'],
    ], 'every plugin keeps its own tab with the credential count');

    // The old rounded segmented track is gone, so the tabs sit on the page itself.
    assert.equal(await page.locator('.quota-view-bar .segmented-control').count(), 0);
    const alignment = await page.evaluate(() => {
      const stripNode = document.querySelector('.quota-page .provider-pill-strip');
      const toolbar = document.querySelector('.quota-page .oauth-page-toolbar');
      const pill = stripNode?.querySelector('.provider-pill');
      const style = pill ? getComputedStyle(pill) : null;
      return {
        stripLeft: stripNode?.getBoundingClientRect().left ?? 0,
        toolbarLeft: toolbar?.getBoundingClientRect().left ?? 0,
        radius: style?.borderTopLeftRadius ?? '',
      };
    });
    assert.ok(Math.abs(alignment.stripLeft - alignment.toolbarLeft) <= 2, 'the filter tabs align with the page toolbar');
    assert.ok(parseFloat(alignment.radius) >= 14, `provider tabs keep fully rounded corners (${alignment.radius})`);

    const cardNames = async () => page.locator('.real-quota-card strong[title]').evaluateAll(nodes => nodes.map(node => node.getAttribute('title')));
    assert.deepEqual(await cardNames(), [
      'codex-team.json', 'aws-quickwork-1.json', 'aws-quickwork-2.json', 'doubao-1.json', 'step2api-1.json', 'zcode-1.json',
    ]);

    const awsTab = strip.locator('.provider-pill', { hasText: 'Aws-quickwork' });
    await awsTab.click();
    assert.equal(await awsTab.getAttribute('aria-pressed'), 'true');
    assert.deepEqual(await cardNames(), ['aws-quickwork-1.json', 'aws-quickwork-2.json'], 'a plugin tab filters to its own credentials');

    await awsTab.click();
    assert.equal((await cardNames()).length, 6, 'selecting the active plugin tab again returns to every credential');
    const screenshotDir = path.resolve('bin-work/quota-provider-tabs');
    fs.mkdirSync(screenshotDir, { recursive: true });
    await page.screenshot({ path: path.join(screenshotDir, 'quota-provider-tabs.png'), fullPage: false });
    console.log('Quota provider tabs: per-plugin filtering and tab alignment passed');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
