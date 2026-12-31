const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const host = process.env.ECPA_WEB_HOST || '192.168.100.230';
  const server = await createServer({
    configFile: false, root: path.resolve(__dirname, '..'), plugins: [react()],
    optimizeDeps: { entries: ['tests/fixtures/provider-groups.html'] }, logLevel: 'error',
    server: { host, port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    const base = `http://${host}:${server.httpServer.address().port}`;
    browser = await chromium.launch({ headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    page.setDefaultTimeout(6000);
    await page.route('**/*', route => route.request().url().startsWith(base + '/') ? route.continue() : route.abort());
    await page.goto(base + '/tests/fixtures/provider-groups.html?scenario=zai');
    const notice = page.locator('.app-notice-entry').filter({ hasText: 'z.ai Coding Plan now uses the Codex API.' });
    const state = () => page.evaluate(() => window.groupFixture);
    const toggle = page.getByRole('button', { name: 'Toggle API Access' });
    await toggle.waitFor();
    assert.equal((await state()).compatibilityReads, 0);
    assert.equal(await notice.count(), 0);
    await toggle.click();
    await notice.waitFor();
    assert.equal((await state()).compatibilityReads, 1);
    await toggle.click();
    await notice.waitFor({ state: 'detached' });
    await toggle.click();
    await notice.waitFor();
    assert.equal((await state()).compatibilityReads, 2);
    const box = await notice.boundingBox();
    assert.ok(box.x > 640 && box.y > 400);
    await notice.getByRole('button').click();
    assert.equal(await page.evaluate(() => localStorage.getItem('ecpa.zai-responses-notice.v1:local')), 'dismissed');
    await toggle.click();
    await page.evaluate(async () => {
      const { useConnectionTarget } = await import('/src/services/remoteCpa.ts');
      useConnectionTarget({ remoteActive: true, remoteSelected: true, endpoint: 'https://test.invalid', revision: 1, needsRepair: false });
    });
    await toggle.click();
    await notice.waitFor();
    await page.locator('.provider-category-panel button').filter({ hasText: 'z.ai Coding Plan' }).click();
    const legacy = page.locator('.real-provider-row').filter({ hasText: 'Chat Completions' });
    const enabled = legacy.getByRole('switch');
    await enabled.click();
    await notice.waitFor({ state: 'detached' });
    assert.equal((await state()).openaiGroups[0].disabled, true);
    await enabled.click();
    await notice.waitFor();
    await page.reload();
    await toggle.click();
    await page.locator('.provider-category-panel button').filter({ hasText: 'z.ai Coding Plan' }).click();
    await legacy.waitFor();
    assert.equal(await notice.count(), 0);
    const before = await state();
    assert.equal(before.writes.length, 0);
    const dialog = page.locator('.api-provider-dialog');
    const save = async () => {
      await dialog.getByRole('button', { name: 'Save', exact: true }).click();
      await dialog.waitFor({ state: 'detached' });
    };
    await page.getByRole('button', { name: 'Add API Key', exact: true }).click();
    assert.equal(await dialog.getByLabel('Base URL').inputValue(), 'https://api.z.ai/api/v1');
    await dialog.getByLabel('API Key', { exact: true }).fill('responses-key');
    await dialog.getByRole('button', { name: 'Fetch Models' }).click();
    await page.locator('.model-discovery-dialog').getByRole('button', { name: /Apply Selection \(1\)/ }).click();
    await dialog.getByRole('button', { name: 'Add Custom Model' }).click();
    await dialog.locator('.model-config-entry input').nth(2).fill('GLM-5.3-Flash');
    await save();
    const current = await state();
    assert.equal(current.probes[0].url, 'https://api.z.ai/api/v1/models');
    assert.deepEqual(current.openaiGroups, before.openaiGroups);
    assert.deepEqual(current.groups.slice(0, -1), before.groups);
    const added = current.groups.at(-1);
    assert.equal(added['base-url'], 'https://api.z.ai/api/v1');
    assert.deepEqual(added.keys[0].models.map(m => m.name), ['glm-5.4', 'GLM-5.3-Flash']);
    for (const m of added.keys[0].models) {
      assert.deepEqual(m.thinking.levels, ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']);
    }
    const responses = page.locator('.real-provider-row').filter({ hasText: 'Responses' });
    await responses.getByRole('button', { name: 'Edit', exact: true }).click();
    await dialog.getByLabel('Base URL').fill('https://open.bigmodel.cn/api/v1');
    const options = dialog.locator('.provider-model-options').first();
    await options.locator('summary').click();
    const field = options.locator('textarea[aria-label="Supported reasoning levels"]');
    assert.equal(await field.inputValue(), 'none\nminimal\nlow\nmedium\nhigh\nxhigh\nmax');
    await field.fill('low\nmax');
    await dialog.locator('.model-config-entry input').nth(2).fill('glm-5.1');
    await save();
    const edited = await state();
    assert.deepEqual(edited.groups.at(-1).keys[0].models[0].thinking.levels, ['low', 'max']);
    assert.deepEqual(edited.groups.at(-1).keys[0].models[1], { name: 'glm-5.1' });
    assert.equal(edited.groups.at(-1)['base-url'], 'https://open.bigmodel.cn/api/v1');
    await legacy.getByRole('button', { name: 'Edit', exact: true }).click();
    await dialog.waitFor();
    assert.equal(await dialog.locator('.provider-group-key').count(), 2);
    await dialog.getByLabel('Base URL').fill('https://api.z.ai/api/v1');
    await dialog.getByRole('button', { name: 'Save', exact: true }).click();
    await page.getByText('This connection uses Chat Completions.', { exact: false }).waitFor();
    assert.equal((await state()).writes.length, edited.writes.length);
    await dialog.getByLabel('Base URL').fill(before.openaiGroups[0]['base-url']);
    await save();
    const after = await state();
    assert.deepEqual(after.openaiGroups, before.openaiGroups);
    assert.deepEqual(after.groups, edited.groups);
    await page.goto(base + '/tests/fixtures/provider-groups.html?scenario=zai&failRemarkSave');
    await page.evaluate(() => localStorage.removeItem('ecpa.zai-responses-notice.v1:local'));
    await toggle.click();
    await notice.waitFor();
    await enabled.click();
    await page.getByText('Mock remark save failed', { exact: false }).waitFor();
    await notice.waitFor({ state: 'detached' });
    assert.equal(await enabled.isChecked(), false);
    assert.deepEqual(errors, []);
    console.log('z.ai Coding Plan UI passed');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
