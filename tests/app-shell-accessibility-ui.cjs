const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const { openNav } = require('./support/sidebarNav.cjs');

(async () => {
  let server;
  let base = 'http://127.0.0.1:1420/';
  try {
    const response = await fetch(base);
    if (!response.ok) throw new Error(String(response.status));
  } catch {
    const { createServer } = await import('vite');
    const react = (await import('@vitejs/plugin-react')).default;
    const root = path.resolve(__dirname, '..');
    server = await createServer({ configFile: false, root, plugins: [react()], logLevel: 'error', server: { host: '127.0.0.1', port: 1421, strictPort: false } });
    await server.listen();
    const address = server.httpServer.address();
    base = `http://127.0.0.1:${typeof address === 'object' && address ? address.port : 1421}/`;
  }
  let browser;
  try {
    const channel = process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined);
    browser = await chromium.launch(channel ? { channel, headless: true, args: ['--no-proxy-server'] } : { headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    await page.goto(`${base}?mock=running`, { waitUntil: 'commit' });
    await page.locator('.app-shell').waitFor();

    assert.equal(await page.getByRole('heading', { level: 1, name: '首页' }).count(), 0);

    await openNav(page, '使用记录');
    const tabs = page.getByRole('tab');
    assert.equal(await tabs.count(), 6);
    assert.deepEqual(await tabs.evaluateAll((elements) => elements
      .map((element) => element.getAttribute('aria-controls'))
      .filter((id) => !id || !document.getElementById(id))), []);
    await tabs.first().focus();
    await page.keyboard.press('ArrowRight');
    assert.equal(await tabs.nth(1).getAttribute('aria-selected'), 'true');
    await page.getByRole('tab', { name: /请求明细/ }).click();
    await page.locator('.usage-events-table tbody tr').first().waitFor();
    const usageSurfaces = await page.locator('.usage-records-page .usage-events-table tbody tr').first().evaluate(row => {
      const cell = row.querySelector('td');
      const page = row.closest('.usage-records-page');
      const status = page?.querySelector('.usage-collector-state');
      return { row: cell ? getComputedStyle(cell).backgroundColor : '', status: status ? getComputedStyle(status).backgroundColor : '' };
    });
    assert.equal(usageSurfaces.row, 'rgb(255, 255, 255)', 'light usage rows stay pure white');
    assert.equal(usageSurfaces.status, 'rgb(255, 255, 255)', 'light usage status stays pure white');
    const shellSurfaces = await page.evaluate(() => {
      const shell = document.querySelector('.app-shell');
      const content = document.querySelector('.content');
      return {
        shell: shell ? getComputedStyle(shell).backgroundColor : '',
        content: content ? getComputedStyle(content).backgroundColor : '',
      };
    });
    assert.equal(shellSurfaces.shell, 'rgb(255, 255, 255)', 'light app shell stays pure white');
    assert.equal(shellSurfaces.content, 'rgb(255, 255, 255)', 'light content stays pure white');
    await page.getByRole('tab', { name: /数据管理/ }).click();
    assert.equal(await page.locator('.usage-filter-panel').count(), 0);

    await openNav(page, '快捷配置');
    assert.equal(await page.locator('.config-page').getAttribute('aria-label'), '高级设置');
    const configTabs = page.locator('.config-subpage-tabs').getByRole('tab');
    assert.equal(await page.locator('.config-subpage-tabs').getAttribute('aria-orientation'), 'horizontal');
    assert.equal(await page.locator('.config-settings-sidebar').count(), 0);
    assert.equal(await page.locator('.config-settings-header p, .config-nav-save-hint, .config-category-heading, .config-section-index').count(), 0);
    assert.deepEqual(await configTabs.evaluateAll(elements => elements.map(element => element.id)), [
      'config-subpage-tab-general', 'config-subpage-tab-proxy', 'config-subpage-tab-aliases', 'config-subpage-tab-routing', 'config-subpage-tab-requests',
      'config-subpage-tab-sensitiveWords', 'config-subpage-tab-oauth', 'config-subpage-tab-diagnostics',
      'config-subpage-tab-software',
    ]);
    assert.equal(await page.locator('.config-page [role="tabpanel"]').count(), 1);
    assert.deepEqual(await configTabs.evaluateAll((elements) => elements
      .map((element) => element.getAttribute('aria-controls'))
      .filter((id) => !id || !document.getElementById(id))), []);
    assert.equal(await configTabs.evaluateAll(elements => elements.every(element =>
      element.getAttribute('aria-controls') === 'config-subpage-panel')), true);
    await configTabs.first().focus();
    await page.keyboard.press('ArrowRight');
    assert.equal(await page.locator('#config-subpage-tab-proxy').getAttribute('aria-selected'), 'true');
    await page.waitForFunction(() => document.activeElement?.id === 'config-subpage-tab-proxy');
    await page.keyboard.press('ArrowLeft');
    assert.equal(await configTabs.first().getAttribute('aria-selected'), 'true');
    await page.keyboard.press('End');
    assert.equal(await page.locator('#config-subpage-tab-software').getAttribute('aria-selected'), 'true');
    await page.waitForFunction(() => document.activeElement?.id === 'config-subpage-tab-software');
    await page.keyboard.press('Home');
    assert.equal(await configTabs.first().getAttribute('aria-selected'), 'true');
    await page.waitForFunction(() => document.activeElement?.id === 'config-subpage-tab-general');
    for (const key of ['ArrowDown', 'ArrowUp']) {
      assert.equal(await configTabs.first().evaluate((element, pressedKey) => {
        const event = new KeyboardEvent('keydown', { key: pressedKey, bubbles: true, cancelable: true });
        element.dispatchEvent(event);
        return event.defaultPrevented;
      }, key), false, `${key} must remain available for normal page scrolling`);
      assert.equal(await configTabs.first().getAttribute('aria-selected'), 'true');
    }
    assert.equal(await page.getByLabel('搜索设置', { exact: true }).count(), 1);
    assert.equal(await page.locator('.config-settings-views').count(), 0);
    const fieldHelp = page.locator('#config-native-management .settings-help-trigger').first();
    assert.equal(await fieldHelp.getAttribute('aria-expanded'), 'false');
    assert.ok(await fieldHelp.getAttribute('aria-controls'));
    assert.ok(await fieldHelp.getAttribute('aria-label'), 'Help icons need a meaningful accessible name');
    await fieldHelp.focus();
    await page.keyboard.press('Enter');
    assert.equal(await fieldHelp.getAttribute('aria-expanded'), 'true');
    await page.keyboard.press('Escape');
    assert.equal(await fieldHelp.getAttribute('aria-expanded'), 'false');
    await page.locator('#config-subpage-tab-aliases').click();
    const createAlias = page.getByRole('button', { name: '创建别名' }).first();
    await createAlias.waitFor();
    await page.waitForFunction(() => !document.querySelector('[aria-label="创建别名"]')?.disabled);
    await createAlias.focus();
    await createAlias.click();
    const dialog = page.getByRole('dialog');
    await dialog.waitFor();
    for (let index = 0; index < 8; index += 1) {
      await page.keyboard.press('Tab');
      assert.equal(await page.evaluate(() => Boolean(document.activeElement?.closest('[role="dialog"]'))), true);
    }
    if (await dialog.locator('[role="listbox"]').count()) await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === '创建别名');
    assert.equal(await createAlias.evaluate((element) => document.activeElement === element), true);

    await page.setViewportSize({ width: 640, height: 600 });
    await openNav(page, '首页');
    const topbarHeight = await page.locator('.mobile-topbar').evaluate((element) => element.getBoundingClientRect().height);
    assert.ok(topbarHeight > 0 && topbarHeight <= 60, `mobile topbar is too tall: ${topbarHeight}px`);
    await page.locator('.sidebar-drawer-trigger').click();
    await page.locator('.app-shell.app-shell-drawer-open').waitFor();
    const drawerBounds = await page.locator('.sidebar').evaluate((element) => element.getBoundingClientRect());
    assert.ok(drawerBounds.left <= 1 && drawerBounds.width >= 200 && drawerBounds.width <= 320, `left drawer bounds invalid: ${JSON.stringify(drawerBounds)}`);

    await page.locator('.sidebar-easy-entry').click();
    const steps = page.locator('.simple-mode-step-status-item');
    await steps.first().waitFor();
    assert.equal(await steps.count(), 2);
    assert.equal(await steps.first().evaluate((element) => element.tagName), 'BUTTON');

    console.log('PASS: page hierarchy, tabs, contextual filters, modal focus and compact shell.');
  } finally {
    if (browser) await browser.close();
    if (server) await server.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
