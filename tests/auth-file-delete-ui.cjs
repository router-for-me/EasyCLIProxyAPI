const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const host = process.env.ECPA_WEB_HOST || '127.0.0.1';
  const server = await createServer({
    configFile: false, root: path.resolve(__dirname, '..'), plugins: [react()],
    cacheDir: 'node_modules/.vite-auth-file-delete',
    optimizeDeps: { entries: ['tests/fixtures/auth-file-list.html'] },
    logLevel: 'error', server: { host, port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    const base = `http://${host}:${server.httpServer.address().port}`;
    browser = await chromium.launch({ headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1600, height: 950 }, deviceScaleFactor: 1.25 });
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    await page.route('**/*', route => route.request().url().startsWith(base + '/') ? route.continue() : route.abort());
    await page.goto(base + '/tests/fixtures/auth-file-list.html?small&locale=zh-CN');
    const card = page.locator('.auth-file-card').filter({ has: page.locator('[title="01-account.json"]') });
    const open = card.locator('.auth-action-delete');
    const dialog = page.getByRole('alertdialog', { name: '删除' });
    const confirm = dialog.getByRole('button', { name: '删除' });
    const closed = async () => {
      await page.locator('.app-confirm-backdrop').waitFor({ state: 'detached' });
      await page.waitForFunction(() => !document.body.style.overflow && !document.querySelector('.workspace').style.overflowY);
    };
    await open.waitFor();
    await page.evaluate(() => {
      window.blocked = 0;
      window.intercept = true;
      window.deletes = [];
      document.addEventListener('click', event => {
        if (!window.intercept || !event.target.closest('.app-confirm-dialog button')) return;
        window.blocked++;
        event.preventDefault();
        event.stopPropagation();
      }, true);
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = async (cmd, args, options) => {
        const req = args?.request;
        if (cmd === 'management_request' && req.method === 'DELETE' && req.path === '/credentials') {
          window.deletes.push(req.query.name);
          if (window.intercept) await new Promise(resolve => { window.finishDelete = resolve; });
          if (window.deletes.length === 1) throw new Error('Fixture delete failed');
        }
        return invoke(cmd, args, options);
      };
    });
    for (const name of ['取消', '关闭']) {
      await open.click();
      await dialog.getByRole('button', { name, exact: true }).click();
      await closed();
    }
    await open.click();
    await confirm.hover();
    await page.mouse.down();
    await dialog.locator('p').hover();
    await page.mouse.up();
    await confirm.click({ button: 'right' });
    assert.equal(await dialog.isVisible(), true);
    await page.keyboard.press('Escape');
    await closed();
    assert.deepEqual(await page.evaluate(() => window.deletes), []);
    for (const attempt of [1, 2]) {
      await open.click();
      await confirm.click();
      await closed();
      await page.waitForFunction(n => window.deletes.length === n, attempt);
      assert.equal(await open.isDisabled(), true, 'The pending request keeps the card disabled');
      await page.evaluate(() => window.finishDelete());
      if (attempt === 1) await page.getByText(/Fixture delete failed/).waitFor();
      else await card.waitFor({ state: 'detached' });
    }
    assert.deepEqual(await page.evaluate(() => window.deletes), ['01-account.json', '01-account.json']);
    assert.equal(await page.evaluate(() => window.blocked), 4, 'All four button clicks were intercepted');
    assert.equal(await page.locator('.auth-file-card').count(), 2);
    await page.getByRole('button', { name: '批量管理', exact: true }).click();
    const batch = page.locator('.auth-batch-dialog');
    await batch.locator('.auth-batch-row').first().click();
    await batch.getByRole('button', { name: '删除', exact: true }).click();
    await page.getByRole('alertdialog').getByRole('button', { name: '取消' }).click();
    await page.getByRole('alertdialog').waitFor({ state: 'detached' });
    assert.equal(await batch.isVisible(), true, 'Cancel dismisses only the nested confirmation');
    assert.equal(await page.evaluate(() => document.body.style.overflow), 'hidden');
    await page.keyboard.press('Escape');
    await closed();
    await page.evaluate(() => { window.intercept = false; });
    const second = page.locator('.auth-file-card').filter({ has: page.locator('[title="02-account.json"]') });
    await second.locator('.auth-action-delete').press('Enter');
    await confirm.press('Enter');
    await closed();
    await second.waitFor({ state: 'detached' });
    await page.locator('.auth-action-delete').click();
    await confirm.evaluate(button => { button.click(); button.click(); });
    await closed();
    await page.locator('.auth-file-card').waitFor({ state: 'detached' });
    assert.deepEqual(await page.evaluate(() => window.deletes),
      ['01-account.json', '01-account.json', '02-account.json', '03-account.json']);
    assert.deepEqual(errors, []);
    console.log('PASS: intercepted delete, cancel and close, drag off, right click, Escape, pending, retry, nested cancel, keyboard and duplicate clicks');
  } finally { await browser?.close(); await server.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
