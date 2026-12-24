const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const base = process.env.USAGE_TEST_URL || 'http://127.0.0.1:1427';

(async () => {
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    page.setDefaultTimeout(5000);
    const open = async () => {
      await page.goto(`${base}/tests/fixtures/usage-layout.html?tab=events&locale=en`);
      await page.locator('.usage-refresh-btn:not(:disabled)').waitFor();
    };
    const key = page.locator('.usage-filter-item').nth(3).getByRole('combobox');
    const refresh = page.locator('.usage-refresh-btn');
    await open();
    await page.evaluate(() => { window.usageKeyFixture.pauseNextOptions = true; });
    await refresh.click();
    await page.waitForFunction(() => Boolean(window.usageKeyFixture.releaseOptions));
    await page.evaluate(() => { window.usageKeyFixture.apiKeys[0].label = 'Updated key'; });
    await key.click();
    await page.getByRole('option', { name: 'Test key', exact: true }).click();
    await page.waitForFunction(() => window.usageKeyFixture.lastEventKey === 'test-key');
    await page.locator('.usage-refresh-btn:not(:disabled)').waitFor();
    assert.equal(await key.textContent(), 'Updated key', 'the replacement request must fetch fresh options');
    await page.evaluate(() => window.usageKeyFixture.releaseOptions());
    await page.waitForFunction(() => !window.usageKeyFixture.releaseOptions);
    assert.equal(await key.textContent(), 'Updated key', 'a late response must not restore old options');

    for (const action of ['Save limit', 'Clean up now', 'Scan and repair']) {
      await open();
      await page.evaluate(() => {
        const fixture = window.usageKeyFixture;
        fixture.apiKeys.push({ ...fixture.apiKeys[0], key: 'obsolete', label: 'Obsolete key' });
        fixture.deletedRecords = 1;
      });
      await refresh.click();
      await key.click();
      const obsolete = page.getByRole('option', { name: 'Obsolete key', exact: true });
      await obsolete.waitFor();
      await page.keyboard.press('Escape');
      await page.locator('#usage-tab-data-management').click();
      if (action !== 'Scan and repair') {
        await page.locator('.usage-storage-limit-editor input').nth(action === 'Save limit' ? 0 : 1).fill('1');
      }
      await page.getByRole('button', { name: action, exact: true }).click();
      if (action !== 'Save limit') await page.locator('.app-confirm-dialog .primary-button').click();
      await page.waitForFunction(() => window.usageKeyFixture.apiKeys.length === 1);
      await page.locator('#usage-tab-events').click();
      await page.locator('.usage-refresh-btn:not(:disabled)').waitFor();
      await key.click();
      await page.getByRole('option', { name: 'Test key', exact: true }).waitFor();
      assert.equal(await obsolete.count(), 0, action + ' should remove obsolete options immediately');
    }
    assert.deepEqual(errors, []);
    console.log('PASS: superseded refresh, storage limit cleanup, database shrink and repair invalidate usage options.');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
