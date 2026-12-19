const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

async function checkGeminiDialogs(page) {
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    let groups = [];
    window.__TAURI_INTERNALS__.invoke = async (cmd, args, options) => {
      const req = args?.request;
      if (cmd === 'management_request' && req.path === '/config/api-keys/gemini') {
        if (req.method === 'GET') return structuredClone(groups);
        if (req.method === 'PUT') {
          groups = structuredClone(req.body);
          return { status: 'ok' };
        }
      }
      if (cmd === 'management_request' && req.path === '/requests/api-call') {
        return { status_code: 200, body: { models: [{ name: 'models/gemini-3.5-flash-lite' }] } };
      }
      if (cmd === 'provider_health_probe') return { firstTokenLatencyMs: 100 };
      if (cmd === 'cancel_health_probes') return;
      return invoke(cmd, args, options);
    };
  });
  await page.locator('.provider-category-panel button').filter({ hasText: 'Gemini' }).first().click();
  const form = page.locator('.api-provider-dialog');
  const row = name => page.locator('.real-provider-row').filter({ hasText: name });
  const names = ['Main account', 'Second account'];
  for (const name of names) {
    await page.locator('.api-access-heading-tools').getByRole('button', { name: 'Add API Key', exact: true }).click();
    await form.getByLabel('API Key', { exact: true }).fill('mock-' + name.replace(' ', '-'));
    await form.getByLabel('Remark', { exact: true }).fill(name);
    await form.locator('.model-config-heading button').click();
    await page.locator('.model-transfer-panel').last().getByText('gemini-3.5-flash-lite', { exact: true }).waitFor();
    await page.locator('.model-transfer-actions .primary-button').click();
    await form.getByRole('button', { name: 'Save', exact: true }).click();
    await form.waitFor({ state: 'detached' });
    await row(name).waitFor();
  }

  // The second opening of each dialog coincides with the second save notice.
  const closed = async () => {
    await page.locator('.config-dialog-backdrop').waitFor({ state: 'detached', timeout: 2000 });
    await page.waitForFunction(() => !document.body.style.overflow && !document.querySelector('.workspace').style.overflowY);
  };
  const health = page.locator('.provider-health-dialog');
  for (const name of names) {
    await row(name).locator('.provider-health-button').click();
    await health.getByText(name, { exact: true }).waitFor();
    await health.locator('.provider-health-actions .primary-button').click();
    await health.locator('.provider-health-pill.success').waitFor();
    await health.locator('.provider-health-actions .secondary-button').click();
    await closed();
  }
  const remove = row(names[1]).getByRole('button', { name: 'Delete', exact: true });
  const confirmation = page.getByRole('alertdialog');
  for (const action of ['Cancel', 'Delete']) {
    await remove.click();
    await confirmation.getByRole('button', { name: action, exact: true }).click();
    await closed();
  }
  await row(names[1]).waitFor({ state: 'detached' });
  await row(names[0]).waitFor();
  assert.equal(await page.locator('.real-provider-row').count(), 1);
  for (const action of ['Close', 'Escape']) {
    await row(names[0]).getByRole('button', { name: 'Delete', exact: true }).click();
    await confirmation.waitFor();
    if (action === 'Escape') await page.keyboard.press('Escape');
    else await confirmation.getByRole('button', { name: action, exact: true }).click();
    await closed();
  }
}

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const server = await createServer({ configFile: false, root: path.resolve(__dirname, '..'), plugins: [react()],
    optimizeDeps: { entries: ['tests/fixtures/provider-duplicates.html'] }, logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, watch: null } });
  let browser;
  try {
    await server.listen();
    const base = `http://127.0.0.1:${server.httpServer.address().port}`;
    const channel = process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined);
    browser = await chromium.launch({ channel, headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1280, height: 1000 } });
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    page.on('console', (message) => { if (message.type() === 'error') errors.push(message.text()); });
    await page.route('**/*', (route) => route.request().url().startsWith(`${base}/`) ? route.continue() : route.abort());
    await page.route('**/api/v1/sponsors', route => route.fulfill({ json: { enabled: false, items: [] } }));
    await page.goto(`${base}/tests/fixtures/provider-duplicates.html`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.locator('.provider-category-panel button').filter({ hasText: 'Claude' }).click();
    const rows = page.locator('.real-provider-row');
    const records = () => page.evaluate(() => window.providerFixture.records);
    const form = page.locator('.api-provider-dialog');
    const waitForSave = () => form.waitFor({ state: 'detached' });

    await page.getByRole('button', { name: 'Add API Key', exact: true }).click();
    assert.equal(await form.getByLabel('Group Name', { exact: true }).count(), 0);
    await form.getByLabel('API Key', { exact: true }).fill('shared-test-key');
    await form.getByLabel('Base URL', { exact: true }).fill('https://claude.example.test');
    await form.locator('.provider-advanced-settings > summary').click();
    await form.getByLabel('Priority', { exact: true }).fill('1');
    await form.getByLabel('Remark', { exact: true }).fill('Second route');
    await form.getByRole('button', { name: 'Add Custom Model', exact: true }).click();
    await form.locator('.model-config-entry input').nth(0).fill('upstream-b');
    await form.locator('.model-config-entry input').nth(1).fill('claude-b');
    await form.getByRole('button', { name: 'Save', exact: true }).click();
    await waitForSave();
    assert.equal((await records()).length, 2, 'A shared key and URL can have a second model/priority route');
    await rows.filter({ hasText: 'Second route' }).waitFor();
    assert.equal(await rows.count(), 2);

    await rows.filter({ hasText: 'Second route' }).getByRole('button', { name: 'Edit', exact: true }).click();
    await form.locator('.provider-advanced-settings > summary').click();
    await form.getByLabel('Priority', { exact: true }).fill('2');
    await form.locator('.model-config-entry input').nth(1).fill('claude-b-edited');
    await page.evaluate(() => window.providerFixture.records.reverse());
    await form.getByRole('button', { name: 'Save', exact: true }).click();
    await waitForSave();
    let saved = await records();
    assert.equal(saved[0].keys[0].priority, 2);
    assert.equal(saved[0].keys[0].models[0].alias, 'claude-b-edited');
    assert.equal(saved[1].priority, 10);
    assert.equal(saved[1].models[0].alias, 'claude-a');

    await rows.filter({ hasText: 'Second route' }).getByRole('switch').uncheck();
    await page.waitForFunction(() => window.providerFixture.records[0].keys[0]['excluded-models']?.includes('*'));
    assert.equal((await records())[1]['excluded-models'], undefined);
    await rows.filter({ hasText: 'Second route' }).waitFor();

    const handle = rows.filter({ hasText: 'Second route' }).locator('.provider-drag-handle');
    await page.waitForFunction(() => [...document.querySelectorAll('.provider-drag-handle')].every((button) => !button.disabled));
    await handle.focus();
    await page.keyboard.press('Space');
    await page.waitForTimeout(100);
    await page.keyboard.press('ArrowDown');
    await page.waitForTimeout(250);
    await page.keyboard.press('Space');
    await page.waitForFunction(() => window.providerFixture.records[1].keys[0].priority === 2);
    assert.equal((await records())[0].priority, 10);

    await rows.filter({ hasText: 'Second route' }).getByRole('button', { name: 'Delete', exact: true }).click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Delete', exact: true }).click();
    await page.waitForFunction(() => window.providerFixture.records.length === 1);
    saved = await records();
    assert.equal(saved[0].models[0].alias, 'claude-a', 'Deleting the second route preserves the first');
    assert.ok((await page.evaluate(() => window.providerFixture.writes)).every((write) => write.method === 'PUT'));
    await checkGeminiDialogs(page);
    assert.deepEqual(errors, []);
    console.log('PASS: #276 shared-credential sibling routes and Gemini health and delete dialogs after consecutive saves.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
