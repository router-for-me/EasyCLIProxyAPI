const assert = require('node:assert/strict');
const path = require('node:path');
const { createServer: createPortProbe } = require('node:net');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { openNav } = require('./support/sidebarNav.cjs');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const probe = createPortProbe();
  await new Promise((resolve, reject) => { probe.once('error', reject); probe.listen(0, '127.0.0.1', resolve); });
  const port = probe.address().port;
  await new Promise(resolve => probe.close(resolve));
  const base = `http://127.0.0.1:${port}`;
  const server = await createServer({ configFile: false, root: path.resolve(__dirname, '..'), plugins: [react()],
    cacheDir: 'node_modules/.vite-sensitive-words-test', logLevel: 'error', server: { host: '127.0.0.1', port, strictPort: true, watch: null } });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch({ channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined), args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 640, height: 900 } });
    await page.route('**/*', route => route.request().url().startsWith(`${base}/`) ? route.continue() : route.abort());
    await page.addInitScript(() => localStorage.setItem('easy-cli-proxy-api.locale', 'en'));
    await page.goto(`${base}/?mock=running`);
    await page.addStyleTag({ content: '#browser-mock-toolbar { display: none; }' });
    await openNav(page, 'Quick Configuration');
    await page.getByText('Sensitive words', { exact: true }).first().click();
    const library = page.locator('.sw-library');
    const group = library.locator('.sw-provider-section').first();
    const addPattern = group.getByRole('button', { name: 'Add regex rule' });
    await addPattern.click();
    const first = group.getByLabel('Regex pattern, row 1');
    await first.fill('(?=test)');
    await group.locator('[aria-invalid=true]').first().waitFor();
    assert.equal(await library.locator('.sw-save').isDisabled(), true);
    await first.fill('(?m)^alpha');
    await addPattern.click();
    await group.getByLabel('Regex pattern, row 2').fill('beta');
    await group.getByLabel('Move regex row 2 up').click();
    assert.equal(await first.inputValue(), 'beta');
    await library.locator('.sw-save').click();
    await library.locator('.sw-save').waitFor({ state: 'hidden' });
    const stored = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('get_core_sensitive_words_settings'));
    assert.deepEqual(stored.antigravitySensitivePatternsReplace, [
      { pattern: 'beta', replacement: '' }, { pattern: '(?m)^alpha', replacement: '' },
    ]);
    console.log('PASS: quick settings validates, reorders and saves regex rules.');
    await openNav(page, 'Advanced Settings');
    const config = page.locator('[data-config-management]');
    await config.locator('#mock-config-tab-advanced').click();
    const addRules = config.getByRole('button', { name: 'Add latest cloud rules' });
    await addRules.click();
    await config.getByText(/Cloud rules added to the draft/).waitFor();
    await addRules.click();
    await config.getByText('No new cloud rules to add.').waitFor();
    const readSaved = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke('read_cpa_config_document', { revision: 0 }));
    assert.doesNotMatch((await readSaved()).yaml, /cloud-word/);
    await config.getByRole('button', { name: 'Save changes', exact: true }).click();
    const review = page.getByRole('dialog', { name: 'Review Changes' });
    assert.match(await review.getByLabel('YAML diff').innerText(), /cloud-word/);
    assert.match(await review.getByLabel('YAML diff').innerText(), /Devin Assistant/);
    await review.getByRole('button', { name: 'Confirm Save', exact: true }).click();
    await config.getByRole('button', { name: 'Save changes', exact: true }).waitFor({ state: 'hidden' });
    assert.match((await readSaved()).yaml, /cloud-word/);
    await config.locator('#mock-config-tab-advanced').click();
    await config.locator('summary').filter({ hasText: /^Antigravity$/ }).click();
    await config.getByRole('button', { name: 'Add regex rule' }).first().click();
    await config.getByLabel('Regex pattern, row 1').first().fill('(?=invalid)');
    await config.getByRole('button', { name: 'Save changes', exact: true }).click();
    await config.getByRole('alert').filter({ hasText: 'RE2' }).first().waitFor();
    assert.equal(await review.count(), 0);
    assert.doesNotMatch((await readSaved()).yaml, /\(\?=invalid\)/);
    await page.close();
    console.log('PASS: cloud rules are deduplicated, staged in the configuration draft, reviewed, and saved.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
