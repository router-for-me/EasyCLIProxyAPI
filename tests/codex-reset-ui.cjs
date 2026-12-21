const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const base = process.env.QUOTA_TEST_BASE || 'http://127.0.0.1:1421';

(async () => {
  const browser = await chromium.launch({ headless: true });
  try {
    for (const width of [1280, 375]) {
      const page = await browser.newPage({ locale: 'zh-CN', viewport: { width, height: 800 } });
      await page.goto(base + '/tests/fixtures/auth-file-requests.html?cards&quotaPage');
      const card = page.locator('.real-quota-card').filter({ hasText: 'codex-demo.json' });
      await card.locator('.quota-card-message button').click();
      const reset = card.locator('.quota-reset-footer');
      const dialog = page.locator('.app-confirm-dialog');
      const choices = dialog.getByRole('radio');
      await reset.click();
      assert.equal(await choices.count(), 2);
      assert.ok(await choices.first().isChecked());
      assert.match(await dialog.locator('label').first().innerText(), /2030/);
      assert.ok(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth));
      await choices.last().check();
      await dialog.getByText('取消', { exact: true }).click();
      assert.equal(await page.locator('#fixture-reset-count').innerText(), '0');
      await reset.click();
      assert.ok(await choices.first().isChecked());
      await choices.last().check();
      await dialog.getByText('确认重置', { exact: true }).click();
      await page.locator('#fixture-reset-count').filter({ hasText: '1' }).waitFor();
      await reset.click();
      assert.equal(await choices.count(), 1);
      assert.match(await dialog.locator('label').innerText(), /2030/);
      await page.close();
      console.log('Codex reset passed', width);
    }
  } finally {
    await browser.close();
  }
})();
