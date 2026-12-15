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
    optimizeDeps: { entries: ['tests/fixtures/provider-duplicates.html'] },
    logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    const base = `http://127.0.0.1:${server.httpServer.address().port}`;
    const channel = process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined);
    browser = await chromium.launch({ channel, headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    await page.route('**/*', (route) => route.request().url().startsWith(`${base}/`) ? route.continue() : route.abort());
    await page.goto(`${base}/tests/fixtures/provider-duplicates.html`, { waitUntil: 'domcontentloaded' });
    // #780: a large Gemini batch with mostly upstream errors must leave the dialog interactive.
    await page.evaluate(() => {
      const models = Array.from({ length: 70 }, (_, i) => ({ name: 'gemini-test-' + i }));
      const group = { keys: [{ 'api-key': 'mock-key' }], models, 'excluded-models': models.map(m => m.name) };
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.probes = [];
      window.__TAURI_INTERNALS__.invoke = async (command, args, options) => {
        const request = args?.request;
        if (command === 'management_request' && request.path === '/config/api-keys/gemini') return [group];
        if (command === 'provider_health_probe') {
          const index = window.probes.push(request) - 1;
          if (index >= 71) return new Promise(() => {});
          await new Promise(resolve => setTimeout(resolve, 20));
          if (index < 62) throw new Error('Upstream returned HTTP 429: ' + 'quota exceeded '.repeat(50));
          return { budgetExhausted: index < 65, responseLatencyMs: 100 };
        }
        if (command === 'cancel_health_probes') { window.cancelledGroup = args.probeGroup; return; }
        return invoke(command, args, options);
      };
    });
    await page.locator('.provider-category-panel button').filter({ hasText: 'Gemini' }).first().click();
    await page.getByRole('button', { name: 'Refresh', exact: true }).click();
    await page.locator('.provider-health-button').click();
    const health = page.locator('.provider-health-dialog');
    const rows = health.locator('.provider-health-model-row');
    const all = health.locator('.provider-health-actions .primary-button');
    const search = health.locator('input[type=search]');
    await rows.nth(69).waitFor();
    // Hold the clock between waves so we can verify that quick responses share a repaint.
    const start = Date.now();
    await page.clock.install({ time: start });
    await page.clock.pauseAt(start + 1000);
    await all.click();
    await page.clock.runFor(40);
    assert.equal(await page.evaluate(() => window.probes.length), 12);
    assert.equal(await health.locator('.provider-health-pill.error').count(), 0);
    await page.clock.runFor(40);
    await health.locator('.provider-health-pill.error').first().waitFor();
    await page.clock.resume();
    await health.locator('.provider-health-pill.success').nth(4).waitFor();
    assert.equal(await health.locator('.provider-health-pill.error').count(), 62);
    assert.equal(await health.locator('.provider-health-pill.warning').count(), 3);
    await search.fill('gemini-test-29');
    assert.equal(await rows.count(), 1);
    await rows.locator('.provider-health-single-button').click();
    await rows.locator('.provider-health-pill.success').waitFor();
    assert.equal(await page.evaluate(() => window.probes[70].model), 'gemini-test-29');
    await health.locator('.provider-health-actions .secondary-button').click();
    await health.waitFor({ state: 'detached' });
    await page.locator('.provider-health-button').click();
    await all.click();
    await page.waitForFunction(() => window.probes.length >= 75);
    await search.fill('gemini-test-29');
    assert.equal(await rows.count(), 1);
    await health.locator('.model-discovery-header button').click();
    await health.waitFor({ state: 'detached' });
    await page.waitForFunction(() => window.cancelledGroup && window.cancelledGroup === window.probes[71].probeGroup);
    assert.equal(await page.evaluate(() => window.probes.length), 75);
    await page.locator('.provider-health-button').click();
    await rows.nth(69).waitFor();
    assert.equal(await health.locator('.provider-health-pill.checking').count(), 0);
    await health.locator('.provider-health-actions .secondary-button').click();
    await health.waitFor({ state: 'detached' });
    // A failed refresh must still allow checking configured models and closing the dialog.
    await page.evaluate(() => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = async (command, args, options) => {
        if (command === 'management_request' && args.request.path === '/requests/api-call') {
          throw new Error('Management API error (502): request failed');
        }
        if (command === 'provider_health_probe') throw new Error('Health check request failed');
        return invoke(command, args, options);
      };
    });
    // Offscreen rows in a long list must not cause the error notice to cover the footer.
    await page.setViewportSize({ width: 520, height: 650 });
    await page.locator('.provider-health-button').click();
    await health.getByText(/Management API error .*502/).waitFor();
    await health.locator('.provider-health-actions .secondary-button').click();
    await health.waitFor({ state: 'detached' });

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.locator('.provider-category-panel button').filter({ hasText: 'Claude' }).first().click();
    for (const close of ['footer', 'header', 'escape']) {
      await page.locator('.provider-health-button').click();
      await health.getByText(/Management API error .*502/).waitFor();
      await all.click();
      await health.locator('.provider-health-pill.error').waitFor();
      assert.equal(await rows.count(), 1);
      if (close === 'escape') await page.keyboard.press('Escape');
      else await health.locator(close === 'footer' ? '.provider-health-actions .secondary-button' : '.model-discovery-header button').click();
      await health.waitFor({ state: 'detached' });
      assert.equal(await page.getByText(/Management API error .*502/).count(), 0);
    }
    assert.deepEqual(errors, []);
    console.log('PASS: #780 Gemini batch search, retry, close and cancellation.');
  } finally {
    if (browser) await browser.close();
    await server.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
