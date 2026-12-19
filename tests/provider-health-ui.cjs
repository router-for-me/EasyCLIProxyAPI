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
    // Four configured models, grouped keys, and a discovery endpoint that never replies.
    await page.evaluate(() => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      const group = {
        name: 'cpa', 'base-url': 'https://compatible.example.test/v1',
        keys: [{ 'api-key': 'mock-a' }, { 'api-key': 'mock-b' }],
        models: ['gpt-6-luna', 'gpt-6.2-astra', 'gpt-6.2-sol', 'gpt-6.3-astra'].map(name => ({ name })),
      };
      window.probes = [];
      window.discovery = [];
      window.__TAURI_INTERNALS__.invoke = async (command, args, options) => {
        if (command === 'management_request' && args.request.path === '/config/api-keys/openai-compatibility') return [group];
        if (command === 'management_request' && args.request.path === '/requests/api-call') {
          return new Promise(resolve => window.discovery.push(resolve));
        }
        if (command === 'provider_health_probe') {
          window.probes.push(args.request);
          return new Promise(() => {});
        }
        return invoke(command, args, options);
      };
    });
    await page.locator('.provider-category-panel button').filter({ hasText: 'OpenAI' }).click();
    await page.getByRole('button', { name: 'Refresh', exact: true }).click();
    await page.locator('.provider-health-button').click();
    await rows.nth(3).waitFor();
    await page.waitForFunction(() => window.discovery.length === 1);
    assert.equal(await all.isEnabled(), true, 'Configured models must be usable during discovery');
    await all.click();
    await page.waitForFunction(() => window.probes.length === 4);
    assert.equal(await health.locator('.provider-health-pill.checking').count(), 4);
    await health.locator('select').selectOption('1');
    await page.waitForFunction(() => window.discovery.length === 2 && window.cancelledGroup === window.probes[0].probeGroup);
    await health.locator('.provider-health-pill.checking').first().waitFor({ state: 'detached' });
    await page.evaluate(() => window.discovery[0]({ status_code: 401, body: 'stale discovery' }));
    assert.equal(await page.evaluate(() => window.discovery.length), 2, 'A stale key must not start another discovery request');
    assert.equal(await health.locator('.provider-health-pill.checking').count(), 0);
    await rows.first().locator('button').click();
    await page.waitForFunction(() => window.probes.length === 5);
    assert.equal(await page.evaluate(() => window.probes[4].header.Authorization), 'Bearer mock-b');
    await health.locator('.provider-health-actions .secondary-button').click();
    await health.waitFor({ state: 'detached' });
    await page.waitForFunction(() => window.cancelledGroup === window.probes[4].probeGroup);

    // Simulate a native listener consuming bubbling clicks before the portal receives them.
    for (const close of ['header', 'footer']) {
      const previous = await page.evaluate(() => window.discovery.length);
      await page.locator('.provider-health-button').click();
      await rows.nth(3).waitFor();
      await page.waitForFunction(count => window.discovery.length > count, previous);
      await page.evaluate(() => window.discovery.at(-1)({ status_code: 200, body: { data: [] } }));
      await health.locator('.provider-health-overview small').waitFor({ state: 'detached' });
      await health.evaluate(dialog => dialog.addEventListener('click', event => event.stopPropagation()));
      await all.click();
      assert.equal(await health.locator('.provider-health-pill.checking').count(), 4);
      await health.locator(close === 'footer' ? '.provider-health-actions .secondary-button' : '.model-discovery-header button').click();
      await health.waitFor({ state: 'detached' });
    }
    await page.locator('.provider-health-button').click();
    await health.locator('.provider-health-overview small').waitFor();
    await page.clock.fastForward(21000);
    await health.getByText(/Could not refresh the model list: .*timed out/).waitFor();
    await rows.first().locator('button').press('Enter');
    await rows.first().locator('.provider-health-pill.checking').waitFor();
    await page.clock.fastForward(21000);
    await rows.first().locator('.provider-health-pill.error').waitFor();
    assert.equal(await all.isEnabled(), true, 'A timeout must allow another check');
    await page.keyboard.press('Escape');
    await health.waitFor({ state: 'detached' });
    // A completed Gemini run must remain dismissible even if a host consumes delegated clicks.
    await page.evaluate(() => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      const models = ['gemini-3.1-flash-lite', 'gemini-3.5-flash-lite', 'gemini-flash-lite-latest', 'gemma-4-26b-a4b-it', 'gemma-4-31b-it'];
      window.__TAURI_INTERNALS__.invoke = async (command, args, options) => {
        if (command === 'management_request' && args.request.path === '/config/api-keys/gemini') {
          return [{ keys: [{ 'api-key': 'mock-key' }], models: models.map(name => ({ name })) }];
        }
        if (command === 'management_request' && args.request.path === '/requests/api-call') {
          return { status_code: 200, body: { models: models.map(name => ({ name: 'models/' + name })) } };
        }
        if (command === 'provider_health_probe') {
          if (args.request.model === models[3]) throw new Error('Upstream returned HTTP 503: unavailable');
          if (args.request.model === models[4]) throw new Error('Request timed out');
          return { firstTokenLatencyMs: 576, responseLatencyMs: 600 };
        }
        return invoke(command, args, options);
      };
    });
    await page.locator('.provider-category-panel button').filter({ hasText: 'Gemini' }).first().click();
    await page.getByRole('button', { name: 'Refresh', exact: true }).click();
    for (const close of ['footer', 'header', 'escape', 'backdrop', 'keyboard', 'blocked-footer', 'blocked-header']) {
      const opener = page.locator('.provider-health-button');
      // WebKit does not focus buttons on mouse click. Test focus restoration
      // from a keyboard opening with an explicit focus target.
      if (close === 'keyboard') await opener.press('Enter');
      else await opener.click();
      await health.locator('.provider-health-overview small').waitFor({ state: 'detached' });
      await all.click();
      await health.locator('.provider-health-pill.error').nth(1).waitFor();
      assert.equal(await rows.count(), 5);
      assert.equal(await health.locator('.provider-health-pill.success').count(), 3);
      if (close === 'footer') {
        await health.locator('.provider-health-actions .secondary-button').hover();
        await page.mouse.down();
        await search.hover();
        await page.mouse.up();
        assert.equal(await health.isVisible(), true, 'Dragging off the button must not close the dialog');
      }
      if (close.startsWith('blocked')) {
        await page.evaluate(() => {
          window.blockedClose = false;
          document.addEventListener('click', e => {
            window.blockedClose = true;
            e.preventDefault();
            e.stopPropagation();
          }, { capture: true, once: true });
        });
      }
      if (close === 'escape') await page.keyboard.press('Escape');
      else if (close === 'keyboard') await health.locator('.provider-health-actions .secondary-button').press('Enter');
      else if (close === 'backdrop') await page.mouse.click(4, 4);
      else await health.locator(close.endsWith('footer') ? '.provider-health-actions .secondary-button' : '.model-discovery-header button').click();
      await health.waitFor({ state: 'detached', timeout: 2000 });
      if (close.startsWith('blocked')) assert.equal(await page.evaluate(() => window.blockedClose), true);
      assert.equal(await page.locator('.model-discovery-backdrop').count(), 0);
      await page.waitForFunction(() => document.body.style.overflow === '');
      if (close === 'keyboard') assert.equal(await opener.evaluate(button => document.activeElement === button), true);
    }
    assert.deepEqual(errors, []);
    console.log('PASS: Gemini batch, OpenAI key changes, slow discovery, timeouts, retry, close and cancellation.');
  } finally {
    if (browser) await browser.close();
    await server.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
