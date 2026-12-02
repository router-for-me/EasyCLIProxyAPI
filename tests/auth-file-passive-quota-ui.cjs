// Exercises the production page using only a local Vite server and mock Tauri IPC.
const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const server = await createServer({ configFile: false, root: path.resolve(__dirname, '..'), plugins: [react()],
    logLevel: 'error', server: { host: '127.0.0.1', port: 0 } });
  let browser;
  try {
    await server.listen();
    const origin = `http://127.0.0.1:${server.httpServer.address().port}`;
    browser = await chromium.launch({ channel: process.env.PLAYWRIGHT_CHANNEL, headless: true });
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    await page.route('**/*', route => route.request().url().startsWith(`${origin}/`) ? route.continue() : route.abort());
    const fixture = `${origin}/tests/fixtures/auth-file-requests.html?traffic&locale=en`;
    await page.goto(fixture);
    const card = page.getByRole('listitem', { name: 'demo@example.com', exact: true });
    const rows = card.getByRole('progressbar');
    const time = card.locator('.credential-quota-updated time:visible');
    await time.waitFor();
    const percents = () => rows.evaluateAll(nodes => nodes.map(n => n.getAttribute('aria-valuenow')));
    assert.deepEqual(await percents(), ['75', '20']);
    assert.equal(await time.getAttribute('datetime'), '2026-01-01T01:02:03.000Z');
    assert.equal(await page.locator('.auth-file-card .credential-quota-updated time').count(), 1);

    const send = async (snapshot) => {
      const before = await page.evaluate(async snapshot => {
        const state = window.quotaFixture;
        const before = state.reads;
        state.snapshot = snapshot;
        await window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'usage-records-updated', payload: Date.now() });
        return before;
      }, snapshot);
      await page.waitForFunction(previous => window.quotaFixture.reads > previous, before);
    };
    await send({ observed_at: '2026-01-01T02:03:04Z', signals: { 'X-Codex-Primary-Used-Percent': '37' } });
    await card.locator('[aria-valuenow="63"]').waitFor();
    assert.deepEqual(await percents(), ['63', '20']);
    const latest = '2026-01-01T02:03:04.000Z';
    assert.equal(await time.getAttribute('datetime'), latest);
    await send({ observed_at: '2026-01-02T00:00:00Z', signals: { 'X-Codex-Credits-Balance': '7' } });
    assert.deepEqual(await percents(), ['63', '20']);
    assert.equal(await time.getAttribute('datetime'), latest);

    await rows.first().click();
    const drawer = page.getByRole('dialog');
    await drawer.locator('.credential-quota-updated time').waitFor();
    assert.equal(await drawer.locator('.credential-quota-updated time').getAttribute('datetime'), latest);
    await page.keyboard.press('Escape');
    await page.getByRole('radio', { name: 'Compact', exact: true }).click();
    assert.equal(await time.getAttribute('datetime'), latest, 'timestamp visible on the collapsed card');
    assert.match(await card.locator('.auth-card-glance-line').innerText(), /20%/);
    assert.equal(await page.evaluate(() => window.quotaFixture.cache()['codex-demo.json::demo'].status), 'idle');
    assert.equal(await page.evaluate(() => window.quotaFixture.upstreamCalls), 0);

    await page.goto(`${fixture}&quotaPage`);
    await page.waitForFunction(() => window.quotaFixture?.reads > 0);
    assert.equal(await page.locator('.credential-quota-updated').count(), 0);
    assert.equal(await page.evaluate(() => window.quotaFixture.upstreamCalls), 0);
    assert.deepEqual(errors, []);
    console.log('Passed: passive Codex quota, partial/missing signals, drawer, compact layout, and shared-cache isolation.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
