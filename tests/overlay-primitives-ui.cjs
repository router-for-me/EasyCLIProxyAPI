const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const root = path.resolve(__dirname, '..');
  const server = await createServer({
    configFile: false,
    root,
    cacheDir: 'node_modules/.vite-overlay-primitives-ui',
    optimizeDeps: {
      noDiscovery: true,
      include: ['react', 'react-dom/client', 'react/jsx-runtime', 'lucide-react'],
    },
    plugins: [react()],
    logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, strictPort: false, watch: null },
  });
  await server.listen();
  const address = server.httpServer.address();
  const base = `http://127.0.0.1:${typeof address === 'object' && address ? address.port : 1421}/`;
  let browser;
  try {
    const channel = process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined);
    browser = await chromium.launch(
      channel
        ? { channel, headless: true, args: ['--no-proxy-server'] }
        : { headless: true, args: ['--no-proxy-server'] },
    );
    const errors = [];
    const newPage = async () => {
      const context = await browser.newContext({ viewport: { width: 1280, height: 860 }, locale: 'en-US' });
      const page = await context.newPage();
      page.setDefaultTimeout(10000);
      page.on('pageerror', (error) => {
        console.error('[pageerror]', error);
        errors.push(error.message);
      });
      page.on('console', (msg) => {
        if (msg.type() === 'error') console.error('[console.error]', msg.text());
      });
      return page;
    };

    // 1. Nested Escape stack, focus restoration, and .workspace scroll lock
    {
      const page = await newPage();
      await page.goto(`${base}tests/fixtures/overlay-primitives.html?locale=en&mode=interactive`, {
        waitUntil: 'domcontentloaded',
      });
      const openDialogBtn = page.getByTestId('open-dialog');
      await openDialogBtn.waitFor();

      const beforeOverflow = await page.evaluate(() => ({
        body: document.body.style.overflow,
        workspace: document.querySelector('.workspace').style.overflowY,
      }));
      assert.equal(beforeOverflow.workspace, 'auto');

      await openDialogBtn.click();
      const dialog = page.getByRole('dialog', { name: 'Nested Overlay Dialog' });
      await dialog.waitFor();

      const lockedOverflow = await page.evaluate(() => ({
        body: document.body.style.overflow,
        workspace: document.querySelector('.workspace').style.overflowY,
      }));
      assert.equal(lockedOverflow.body, 'hidden', 'dialog locks body overflow');
      assert.equal(lockedOverflow.workspace, 'hidden', 'dialog locks .workspace overflow');

      // 1a. SelectMenu inside Dialog: Escape closes only SelectMenu
      const innerSelectTrigger = dialog.getByRole('combobox', { name: 'Inner select' });
      await innerSelectTrigger.click();
      await page.locator('.select-menu-dropdown').waitFor();
      await page.keyboard.press('Escape');
      assert.equal(await page.locator('.select-menu-dropdown').count(), 0, 'first Escape closes SelectMenu');
      assert.equal(await dialog.count(), 1, 'Dialog remains open after SelectMenu Escape');
      assert.equal(
        await innerSelectTrigger.evaluate((el) => el === document.activeElement),
        true,
        'focus returns to SelectMenu trigger',
      );

      // 1b. Popover inside Dialog: Escape closes only Popover
      const popoverTrigger = page.getByTestId('inner-popover-trigger');
      await popoverTrigger.click();
      await page.getByTestId('inner-popover-body').waitFor();
      await page.keyboard.press('Escape');
      assert.equal(await page.getByTestId('inner-popover-body').count(), 0, 'first Escape closes Popover');
      assert.equal(await dialog.count(), 1, 'Dialog remains open after Popover Escape');
      assert.equal(
        await popoverTrigger.evaluate((el) => el === document.activeElement),
        true,
        'focus returns to Popover trigger',
      );

      // 1c. DropdownMenu inside Dialog: stays out of flow, ArrowDown skips disabled item, Escape closes only DropdownMenu
      const menuTrigger = page.getByTestId('inner-menu-trigger');
      const menuTriggerBefore = await menuTrigger.boundingBox();
      await menuTrigger.click();
      const menu = page.getByRole('menu', { name: 'Inner actions' });
      await menu.waitFor();
      await page.waitForFunction(() => document.activeElement?.textContent?.trim() === 'First Action');
      const menuTriggerAfter = await menuTrigger.boundingBox();
      const menuBox = await menu.boundingBox();
      assert.ok(
        Math.abs(menuTriggerBefore.y - menuTriggerAfter.y) < 1
        && Math.abs(menuTriggerBefore.x - menuTriggerAfter.x) < 1,
        'opening DropdownMenu does not shift its trigger button',
      );
      assert.ok(
        menuBox.y >= menuTriggerAfter.y + menuTriggerAfter.height,
        'default DropdownMenu renders out-of-flow below its trigger',
      );
      await page.keyboard.press('ArrowDown');
      assert.equal(
        await page.evaluate(() => document.activeElement?.textContent?.trim()),
        'Third Action',
        'DropdownMenu ArrowDown skips disabled item',
      );
      await page.keyboard.press('Escape');
      assert.equal(await menu.count(), 0, 'first Escape closes DropdownMenu');
      assert.equal(await dialog.count(), 1, 'Dialog remains open after DropdownMenu Escape');
      assert.equal(
        await menuTrigger.evaluate((el) => el === document.activeElement),
        true,
        'focus returns to DropdownMenu trigger',
      );

      // 1d. Final Escape closes Dialog and restores focus & .workspace scroll
      await page.keyboard.press('Escape');
      assert.equal(await dialog.count(), 0, 'second Escape closes Dialog');
      assert.equal(
        await openDialogBtn.evaluate((el) => el === document.activeElement),
        true,
        'focus returns to dialog trigger button',
      );
      const restoredOverflow = await page.evaluate(() => ({
        body: document.body.style.overflow,
        workspace: document.querySelector('.workspace').style.overflowY,
      }));
      assert.equal(restoredOverflow.body, '', 'body overflow restored');
      assert.equal(restoredOverflow.workspace, 'auto', '.workspace overflow restored');
      console.log('PASS: nested Escape stack, focus restoration, and .workspace scroll lock');

      // 2. SelectMenu placeholder, disabled-first skip, Home/End/typeahead, Tab close, empty state
      const outerTrigger = page.getByRole('combobox', { name: 'Outer model picker' });
      assert.equal((await outerTrigger.textContent()).trim(), 'Pick a model', 'shows placeholder when empty');
      assert.equal(await outerTrigger.getAttribute('aria-controls'), null, 'no aria-controls while closed');

      await outerTrigger.focus();
      await page.keyboard.press('ArrowDown');
      await page.locator('.select-menu-dropdown').waitFor();
      assert.ok(await outerTrigger.getAttribute('aria-controls'), 'aria-controls set while open');
      const activeIdAfterOpen = await outerTrigger.getAttribute('aria-activedescendant');
      assert.equal(
        await page.locator(`#${activeIdAfterOpen}`).textContent(),
        'Alpha Model',
        'skips disabled first option on open',
      );

      await page.keyboard.press('End');
      const activeIdEnd = await outerTrigger.getAttribute('aria-activedescendant');
      assert.equal(await page.locator(`#${activeIdEnd}`).textContent(), 'Delta Model', 'End jumps to last enabled');

      await page.keyboard.press('Home');
      const activeIdHome = await outerTrigger.getAttribute('aria-activedescendant');
      assert.equal(await page.locator(`#${activeIdHome}`).textContent(), 'Alpha Model', 'Home jumps to first enabled');

      await page.keyboard.type('g');
      const activeIdType = await outerTrigger.getAttribute('aria-activedescendant');
      assert.equal(await page.locator(`#${activeIdType}`).textContent(), 'Gamma Model', 'typeahead jumps to Gamma');

      await page.keyboard.press('Enter');
      assert.equal(await page.locator('.select-menu-dropdown').count(), 0, 'Enter selects and closes');
      assert.equal(await page.getByTestId('outer-select-value').textContent(), 'gamma');

      // Tab closes open SelectMenu without trapping focus in options
      await outerTrigger.click();
      await page.locator('.select-menu-dropdown').waitFor();
      await page.keyboard.press('Tab');
      assert.equal(await page.locator('.select-menu-dropdown').count(), 0, 'Tab closes SelectMenu');
      assert.equal(await page.evaluate(() => document.activeElement?.id), 'after-select', 'Tab moves to next focusable');

      // Empty SelectMenu renders localized empty text
      const emptyTrigger = page.getByRole('combobox', { name: 'Empty picker' });
      await emptyTrigger.click();
      const emptyRow = page.locator('.select-menu-no-options');
      await emptyRow.waitFor();
      assert.equal((await emptyRow.textContent()).trim(), 'No options available');
      await page.keyboard.press('Escape');
      console.log('PASS: SelectMenu placeholder, disabled skip, Home/End/typeahead, Tab, and empty state');

      // 3. FloatingNotice revision resets auto-dismiss timer for identical text
      const triggerNotice = page.getByTestId('trigger-notice');
      await triggerNotice.click();
      const toast = page.locator('.app-notice-entry');
      await toast.waitFor();
      await page.waitForTimeout(240);
      await triggerNotice.click(); // Same text, incremented revision resets 400ms timer
      await page.waitForTimeout(240); // 480ms since first click (> 400ms), 240ms since second click (< 400ms)
      assert.equal(await toast.count(), 1, 'notice remains visible after revision timer reset');
      await page.waitForTimeout(450); // > 400ms + 160ms closing animation since second click
      assert.equal(await toast.count(), 0, 'notice auto-dismisses after reset duration');
      console.log('PASS: FloatingNotice revision resets auto-dismiss timer');

      // 4. Async ConfirmationProvider: inline error keeps dialog open; success closes cleanly
      await page.getByTestId('confirm-fail').click();
      const failDialog = page.getByRole('alertdialog', { name: 'Async Confirm Fail' });
      await failDialog.waitFor();
      const busyEscape = await failDialog.getByRole('button', { name: 'Run' }).evaluate(async button => {
        button.click();
        await Promise.resolve();
        const escape = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
        button.dispatchEvent(escape);
        return button.disabled && escape.defaultPrevented;
      });
      assert.equal(busyEscape, true, 'Escape is consumed while the confirmation is submitting');
      await failDialog.getByRole('alert').waitFor();
      assert.ok((await failDialog.getByRole('alert').textContent()).includes('Remote server rejected'));
      assert.equal(await failDialog.count(), 1, 'dialog stays open on async error');
      await page.keyboard.press('Escape');
      assert.equal(await failDialog.count(), 0);
      assert.equal(await page.getByTestId('confirm-result').textContent(), 'cancelled');

      await page.getByTestId('confirm-ok').click();
      const okDialog = page.getByRole('alertdialog', { name: 'Async Confirm Success' });
      await okDialog.waitFor();
      await okDialog.getByRole('button', { name: 'Run' }).click();
      await okDialog.waitFor({ state: 'detached' });
      assert.equal(await page.getByTestId('confirm-result').textContent(), 'ok');
      console.log('PASS: ConfirmationProvider async busy/error/resolve lifecycle');

      await page.close();
    }

    // 5. All locales render localized strings for SettingsHelp, SelectMenu empty, WebLoginScreen, ServerPathPickerModal
    const expectedLocales = {
      'zh-CN': {
        help: '说明',
        empty: '暂无可选项',
        webSubtitle: '无头 WebUI 控制台',
        webSignIn: '登录',
        pathTitle: '选择服务器目录',
      },
      'zh-TW': {
        help: '說明',
        empty: '暫無可選項',
        webSubtitle: '無頭 WebUI 控制台',
        webSignIn: '登入',
        pathTitle: '選擇伺服器目錄',
      },
      ja: {
        help: '説明',
        empty: '選択できる項目がありません',
        webSubtitle: 'ヘッドレス WebUI コンソール',
        webSignIn: 'ログイン',
        pathTitle: 'サーバーディレクトリを選択',
      },
      en: {
        help: 'Help',
        empty: 'No options available',
        webSubtitle: 'Headless WebUI Console',
        webSignIn: 'Sign In',
        pathTitle: 'Select Server Directory',
      },
      ru: {
        help: 'Справка',
        empty: 'Нет доступных вариантов',
        webSubtitle: 'Консоль WebUI без графической оболочки',
        webSignIn: 'Войти',
        pathTitle: 'Выбор каталога сервера',
      },
      tr: {
        help: 'Yardım',
        empty: 'Mevcut seçenek yok',
        webSubtitle: 'WebUI yönetim konsolu',
        webSignIn: 'Oturum aç',
        pathTitle: 'Sunucu dizini seç',
      },
      'pt-BR': {
        help: 'Ajuda',
        empty: 'Nenhuma opção disponível',
        webSubtitle: 'Console WebUI sem interface gráfica',
        webSignIn: 'Entrar',
        pathTitle: 'Selecionar diretório do servidor',
      },
    };

    for (const [locale, expected] of Object.entries(expectedLocales)) {
      const page = await newPage();
      await page.goto(`${base}tests/fixtures/overlay-primitives.html?locale=${encodeURIComponent(locale)}&mode=locale`, {
        waitUntil: 'domcontentloaded',
      });
      const helpBtn = page.locator('.settings-help-trigger');
      await helpBtn.waitFor();
      assert.equal(
        await helpBtn.getAttribute('aria-label'),
        `Locale setting · ${expected.help}`,
        `${locale}: SettingsHelp aria-label localized`,
      );
      assert.ok(
        (await page.locator('.web-login-subtitle').textContent()).includes(expected.webSubtitle),
        `${locale}: WebLoginScreen subtitle localized`,
      );
      assert.equal(
        (await page.locator('.web-login-submit').textContent()).trim(),
        expected.webSignIn,
        `${locale}: WebLoginScreen submit localized`,
      );

      await page.getByRole('combobox', { name: 'Locale empty select' }).click();
      assert.equal(
        (await page.locator('.select-menu-no-options').textContent()).trim(),
        expected.empty,
        `${locale}: SelectMenu empty text localized`,
      );
      await page.keyboard.press('Escape');

      await page.getByTestId('open-path-picker').click();
      const pickerDialog = page.getByRole('dialog');
      await pickerDialog.waitFor();
      assert.equal(
        (await pickerDialog.locator('h2').textContent()).trim(),
        expected.pathTitle,
        `${locale}: ServerPathPickerModal title localized`,
      );
      await page.keyboard.press('Escape');
      await page.close();
    }
    console.log('PASS: all 6 locales localized for SettingsHelp, SelectMenu, WebLoginScreen, ServerPathPickerModal');

    assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
    console.log('ALL OVERLAY PRIMITIVES CHECKS PASSED');
  } finally {
    if (browser) await browser.close();
    await server.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
