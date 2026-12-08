const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const server = await createServer({
    configFile: false,
    root: path.resolve(__dirname, '..'),
    plugins: [react()],
    logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    const base = `http://127.0.0.1:${server.httpServer.address().port}`;
    const channel = process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined);
    browser = await chromium.launch(
      channel
        ? { channel, headless: true, args: ['--no-proxy-server'] }
        : { headless: true, args: ['--no-proxy-server'] },
    );

    const context = await browser.newContext({ viewport: { width: 1366, height: 860 }, locale: 'zh-CN' });
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    await page.addInitScript(() => {
      localStorage.setItem('easy-cli-proxy-api.locale', 'zh-CN');
    });

    const hubToggle = (id) => page.locator(`.nav-section button.nav-hub-toggle[data-nav-hub="${id}"]`);
    const hubChildren = (id) => page.locator(`.nav-section [data-nav-hub-children="${id}"]`);
    const pluginToggle = () => page.locator('.nav-section button.nav-plugin-toggle');
    const pluginChildren = () => page.locator('.nav-section #nav-plugin-children button.nav-plugin-entry');

    await page.goto(`${base}/?mock=running`, { waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();
    await pluginToggle().waitFor();

    // Fresh state starts collapsed.
    assert.equal(await page.locator('.nav-hub-children').count(), 0);
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'false');
    assert.equal(await pluginChildren().count(), 0);

    // Expand multiple hubs and plugin submenu simultaneously.
    await hubToggle('access').click();
    await hubToggle('agents').click();
    await hubToggle('usage').click();
    await pluginToggle().click();
    await pluginChildren().first().waitFor();

    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('usage').getAttribute('aria-expanded'), 'true');
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'true');
    assert.equal(await pluginChildren().count(), 2);

    // Reload and verify all expanded hubs and plugin submenu persist.
    await page.reload({ waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();
    await pluginChildren().first().waitFor();

    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubChildren('access').count(), 1);
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubChildren('agents').count(), 1);
    assert.equal(await hubToggle('usage').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubChildren('usage').count(), 1);
    assert.equal(await hubToggle('credentials').getAttribute('aria-expanded'), 'false');
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'true');
    assert.equal(await pluginChildren().count(), 2);

    // Collapse one hub and plugin submenu, then reload to confirm updates persist.
    await hubToggle('usage').click();
    await pluginToggle().click();
    assert.equal(await hubToggle('usage').getAttribute('aria-expanded'), 'false');
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'false');

    await page.reload({ waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();
    await pluginToggle().waitFor();

    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('usage').getAttribute('aria-expanded'), 'false');
    assert.equal(await hubChildren('usage').count(), 0);
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'false');
    assert.equal(await pluginChildren().count(), 0);

    // Core stopped: locked hub stays cleanly collapsed visually without losing its persisted preference.
    await page.goto(`${base}/?mock=stopped`, { waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();

    assert.equal(await hubToggle('access').isDisabled(), true);
    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'false');
    assert.equal(await hubChildren('access').count(), 0);
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubChildren('agents').count(), 1);

    const storedWhileStopped = await page.evaluate(() =>
      JSON.parse(localStorage.getItem('cpa-gui.sidebar-expanded-hubs.v1') || '[]'),
    );
    assert.deepEqual(storedWhileStopped, ['access', 'agents']);

    // Core running again: previously persisted locked hub automatically restores.
    await page.goto(`${base}/?mock=running`, { waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();
    await hubChildren('access').waitFor();

    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');

    // Collapsing the sidebar hides inline submenus, serves flyout navigation, and restores expanded groups on expand.
    await pluginToggle().click();
    await pluginChildren().first().waitFor();
    const railToggle = page.locator('.sidebar-rail-toggle.sidebar-toggle-floating');
    await railToggle.click();
    assert.equal(await page.locator('.nav-hub-children').count(), 0);
    assert.equal(await page.locator('.nav-plugin-children').count(), 0);

    await hubToggle('agents').hover();
    const agentsFlyout = page.locator('#nav-rail-flyout[data-rail-flyout="agents"]');
    await agentsFlyout.waitFor();
    assert.equal(await agentsFlyout.locator('.nav-rail-flyout-item').count(), 3);
    await agentsFlyout.locator('.nav-rail-flyout-item').nth(1).click();
    await agentsFlyout.waitFor({ state: 'detached' });
    assert.equal(await hubToggle('agents').evaluate((el) => el.classList.contains('active')), true);

    // Reload while collapsed: collapsed rail state itself must persist across reloads.
    await page.reload({ waitUntil: 'domcontentloaded' });
    await page.locator('.app-shell').waitFor();
    assert.equal(await railToggle.getAttribute('aria-pressed'), 'true');
    const persistedCollapsedWidth = await page.locator('.sidebar').evaluate((el) => el.getBoundingClientRect().width);
    assert.ok(persistedCollapsedWidth <= 64, `Collapsed sidebar should persist after reload, got ${persistedCollapsedWidth}`);
    assert.equal(await page.locator('.nav-hub-children').count(), 0);
    assert.equal(await page.locator('.nav-plugin-children').count(), 0);

    await railToggle.click();
    await hubChildren('access').waitFor();
    await pluginChildren().first().waitFor();
    assert.equal(await railToggle.getAttribute('aria-pressed'), 'false');
    assert.equal(await hubToggle('access').getAttribute('aria-expanded'), 'true');
    assert.equal(await hubToggle('agents').getAttribute('aria-expanded'), 'true');
    assert.equal(await pluginToggle().getAttribute('aria-expanded'), 'true');

    assert.deepEqual(errors, []);
    console.log('PASS: sidebar multi-hub and plugin submenu expansion persists across reloads and core stop/start.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
