const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

const fixture = `
import { createElement as element } from 'react';
import { createRoot } from 'react-dom/client';
import { I18nProvider } from '/src/i18n';
import { AgentUsageView } from '/src/pages/AgentUsageView';
import '/src/styles/index.css';
const now = new Date();
const key = value => [value.getFullYear(), String(value.getMonth() + 1).padStart(2, '0'), String(value.getDate()).padStart(2, '0')].join('-');
const date = key(now);
const previous = key(new Date(now.getTime() - 86400000));
const counter = { inputTokens: 12000, outputTokens: 5000, cacheReadTokens: 1500, cacheCreationTokens: 500, reasoningOutputTokens: 0, totalTokens: 19000, costUSD: 0.1234, samples: 12, days: 1, speedOutputTokens: 0, speedGenerationMs: 0, estSpeedOutputTokens: 0, estSpeedDurationMs: 0 };
const zero = { ...counter, inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, totalTokens: 0, costUSD: 0, samples: 0, days: 0 };
const speedFor = source => source === 'codex'
  ? { speedOutputTokens: 4200, speedGenerationMs: 100000, estSpeedOutputTokens: 2000, estSpeedDurationMs: 80000 }
  : source === 'claude'
    ? { speedOutputTokens: 0, speedGenerationMs: 0, estSpeedOutputTokens: 2500, estSpeedDurationMs: 100000 }
    : { speedOutputTokens: 0, speedGenerationMs: 0, estSpeedOutputTokens: 0, estSpeedDurationMs: 0 };
const days = Array.from({ length: 7 }, (_, index) => key(new Date(now.getTime() - (6 - index) * 86400000)));
const active = new Set([previous, date]);
const timeline = days.map(day => ({
  bucket: day,
  ...(active.has(day)
    ? {
      ...counter,
      ...(day === date
        ? { speedOutputTokens: 4200, speedGenerationMs: 100000 }
        : { estSpeedOutputTokens: 500, estSpeedDurationMs: 1000000 }),
    }
    : zero),
}));
const model = (name, priced, speed = {}) => ({ model: name, ...counter, ...speed, priced, prompt: priced ? 3 : null, completion: priced ? 15 : null, cacheRead: priced ? 0.3 : null, cacheCreation: priced ? 3.75 : null, costUSD: priced ? 0.1234 : 0 });
const statusOf = source => source === 'codex' || source === 'claude' ? 'ok' : source === 'zcode' ? 'error' : source === 'pi' ? 'archived' : 'empty';
window.syncCount = 0;
window.queries = [];
window.backendSyncing = false;
window.callbacks = new Map();
window.listeners = new Map();
window.emitTauri = (event, payload) => window.callbacks.get(window.listeners.get(event))?.({ event, id: 0, payload });
window.__TAURI_INTERNALS__ = { transformCallback: (callback) => {
  const id = window.callbacks.size + 1;
  window.callbacks.set(id, callback);
  return id;
}, invoke: async (command, payload) => {
  if (command === 'plugin:event|listen') {
    window.listeners.set(payload.event, payload.handler);
    return payload.handler;
  }
  if (command === 'get_agent_usage') {
    const query = payload?.query || {};
    window.queries.push(query);
    await new Promise(resolve => setTimeout(resolve, query.range === '30d' ? 400 : 20));
    const selected = query.sources || [];
    const included = source => !selected.length || selected.includes(source);
    const sources = ['claude', 'codex', 'mcode', 'opencode', 'omp', 'pi', 'copilot', 'gemini', 'antigravity', 'kimi', 'zcode'].map(source => {
      const status = statusOf(source);
      const withData = status === 'ok' || status === 'archived';
      const priced = source !== 'pi';
      const speed = speedFor(source);
      return {
        source, status,
        archivedAt: status === 'archived' ? new Date(now.getTime() - 86400000 * 21).toISOString() : '',
        error: status === 'error' ? 'Cannot read local records' : '',
        totals: withData ? { ...counter, ...speed, costUSD: priced ? 0.2468 : 0, totalTokens: 38000, days: 2 } : zero,
        models: withData && included(source) ? [model(source === 'pi' ? 'deepseek-v4.1-flash' : source + '-model', priced, speed)] : [],
        series: withData && included(source) ? [previous, date].map(day => ({ bucket: day, ...counter, ...speed })) : [],
      };
    });
    const count = sources.filter(source => source.series.length).length;
    const scaled = { ...counter, totalTokens: 38000 * count, costUSD: 0.2468 * count, cacheReadTokens: 3000 * count, inputTokens: 24000 * count, cacheCreationTokens: 1000 * count, days: count ? 2 : 0 };
    return {
      schemaVersion: 2, generatedAt: now.toISOString(), lastSyncAt: now.toISOString(), syncing: window.backendSyncing,
      bucket: query.granularity || (query.range === 'all' ? 'week' : 'day'), rangeStart: days[0], rangeEnd: date,
      totals: count ? scaled : zero,
      previous: query.range === 'all' ? null : { totalTokens: count ? 19000 * count : 0, costUSD: 0.1 },
      sources,
      timeline: count ? timeline : timeline.map(row => ({ ...row, ...zero, bucket: row.bucket })),
      calendar: count ? [{ date: previous, totalTokens: 19000, costUSD: 0.1234 }, { date, totalTokens: 19000, costUSD: 0.1234 }] : [],
      hourly: count ? [{ weekday: 0, hour: 9, totalTokens: 500, samples: 2 }, { weekday: 0, hour: 10, totalTokens: 900, samples: 3 }] : [],
    };
  }
  if (command === 'sync_agent_usage') {
    window.syncCount++;
    await new Promise(resolve => setTimeout(resolve, 150));
    return { skipped: false, changedFiles: 2, scannedFiles: 835, durationMs: 118, lastSyncAt: now.toISOString() };
  }
  return null;
} };
createRoot(document.getElementById('root')).render(element(I18nProvider, null,
  element('main', { className: 'workspace usage-records-page', style: { display: 'block', containerType: 'inline-size', containerName: 'workspace', padding: '20px', maxWidth: '1400px', margin: 'auto' } },
    element('div', { className: 'usage-tab-panel' },
      element(AgentUsageView, { refreshKey: 0, onLoadingChange: () => {} })))));
`;

(async () => {
  let browser;
  let server;
  try {
    const { createServer } = await import('vite');
    server = await createServer({
      configFile: false, root: path.resolve(__dirname, '..'), logLevel: 'error',
      plugins: [{
        name: 'usage-dashboard-fixture',
        resolveId(id) { if (id === '/__usage.js') return id; },
        load(id) { if (id === '/__usage.js') return fixture; },
        configureServer(vite) {
          vite.middlewares.use('/__usage.html', async (_request, response, next) => {
            try {
              const html = await vite.transformIndexHtml('/__usage.html', '<html lang="en"><head></head><body><div id="root"></div><script type="module" src="/__usage.js"></script></body></html>');
              response.setHeader('Content-Type', 'text/html');
              response.end(html);
            } catch (error) { next(error); }
          });
        },
      }],
      server: { host: '127.0.0.1', port: 0 },
    });
    await server.listen();
    browser = await chromium.launch({ headless: true, args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1440, height: 1100 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/__usage.html`);
    const active = page.locator('.agent-usage-chip[data-source="codex"]');
    await active.waitFor();
    await page.waitForTimeout(50);
    assert.equal(await page.evaluate(() => window.syncCount), 0);
    assert.equal(await page.locator('.agent-usage-kpi').count(), 3);
    assert.match(await page.locator('.agent-usage-kpi[data-kpi="tokens"]').textContent(), /114K.*\+100% vs previous period/);
    assert.equal(await page.locator('.agent-usage-kpi[data-kpi="tokens"] strong').getAttribute('title'), '114,000');
    assert.equal(await page.locator('.agent-usage-kpi .agent-usage-sparkline polyline').count(), 2);
    assert.match(await page.locator('.agent-usage-kpi[data-kpi="cost"]').textContent(), /2 active days · \$0\.\d+\/day/);
    assert.match(await page.locator('.agent-usage-kpi[data-kpi="cache"]').textContent(), /\d+(\.\d+)?%.*read · .* written/);
    assert.deepEqual(await page.locator('.agent-usage-chip').evaluateAll(nodes => nodes.map(node => node.dataset.source || 'all')), ['all', 'claude', 'codex', 'pi']);
    assert.match(await page.locator('.agent-usage-chip[data-source="pi"]').getAttribute('title'), /Uninstalled/);
    assert.equal(await page.locator('.agent-usage-chart svg g[data-bucket]').count(), 7);
    assert.deepEqual(await page.locator('.agent-usage-axis text').allTextContents(), ['0', '20K', '40K', '60K']);
    assert.deepEqual(await page.locator('.agent-usage-bar-value').allTextContents(), ['57K', '57K']);

    const plot = await page.locator('.agent-usage-chart svg').boundingBox();
    await page.mouse.move(plot.x + plot.width - 20, plot.y + plot.height / 2);
    await page.locator('.agent-usage-tooltip').waitFor();
    assert.match(await page.locator('.agent-usage-tooltip').textContent(), /^\d{4}-\d{2}-\d{2}57K.*Claude Code19K/);
    assert.equal(await page.locator('.agent-usage-highlight').count(), 1);
    await page.mouse.move(plot.x + 5, plot.y - 40);
    await page.waitForFunction(() => !document.querySelector('.agent-usage-tooltip'));

    assert.deepEqual(await page.locator('.agent-usage-view-tabs [data-value]').evaluateAll(nodes => nodes.map(node => node.dataset.value)), ['trend', 'structure']);
    for (const view of ['structure', 'trend']) {
      await page.locator('.agent-usage-view-tabs [data-value="' + view + '"]').click();
      assert.equal(await page.locator('.agent-usage-chart svg').count(), 1, view);
      assert.equal(await page.locator('.agent-usage-group-tabs').count(), view === 'trend' ? 1 : 0, view);
    }
    const chartHeights = [];
    for (const width of [1440, 900]) {
      await page.setViewportSize({ width, height: 1100 });
      await page.waitForTimeout(50);
      chartHeights.push((await page.locator('.agent-usage-chart svg').boundingBox()).height);
    }
    assert.ok(chartHeights[0] > chartHeights[1], `trend height follows width: ${chartHeights}`);

    const activity = page.locator('.agent-usage-activity');
    for (const view of ['calendar', 'hours']) {
      const block = activity.locator(`[data-view="${view}"]`);
      const cells = await block.locator('rect.agent-usage-heat').evaluateAll(nodes => nodes.map(node => [node.getAttribute('width'), node.getAttribute('height')]));
      assert.ok(cells.length >= (view === 'hours' ? 168 : 7), view);
      assert.ok(cells.every(([width, height]) => width === '13' && height === '13'), `${view} cells are uniform squares`);
      await block.locator('rect.agent-usage-heat.level-4').first().hover();
      await block.locator('.agent-usage-tooltip').waitFor();
      assert.match(await block.locator('.agent-usage-tooltip').textContent(), view === 'hours' ? /10:00900/ : /19K\$0\.1234$/);
    }
    assert.equal(await activity.locator('.agent-usage-heat-legend i').count(), 5);
    const calendarScroll = await activity.locator('[data-view="calendar"] .agent-usage-scroll').evaluate(node => node.scrollWidth - node.clientWidth - node.scrollLeft);
    assert.ok(calendarScroll <= 1, 'calendar opens at the latest week');
    const calendarFit = await activity.locator('[data-view="calendar"] .agent-usage-scroll').evaluate(node => ({
      overflow: node.scrollWidth - node.clientWidth,
      spare: node.clientWidth - node.querySelector('svg').getBoundingClientRect().width,
      today: !!node.querySelector(`rect[data-date="${new Date().toLocaleDateString('sv-SE')}"]`),
    }));
    assert.ok(calendarFit.overflow <= 0, `short history fits without a horizontal scrollbar: ${JSON.stringify(calendarFit)}`);
    assert.ok(calendarFit.spare >= 0 && calendarFit.spare < 16, `short history fills the calendar width: ${JSON.stringify(calendarFit)}`);
    assert.equal(calendarFit.today, true, 'calendar ends at today');
    await page.setViewportSize({ width: 1440, height: 1100 });
    await page.locator('.agent-usage-view-tabs [data-value="trend"]').click();
    await page.locator('.agent-usage-group-tabs [data-value="model"]').click();
    await page.locator('.agent-usage-metric-tabs [data-value="costUSD"]').click();
    assert.equal(await page.locator('.agent-usage-metric-tabs [data-value="costUSD"]').getAttribute('aria-checked'), 'true');
    assert.ok((await page.locator('.agent-usage-axis text').allTextContents()).every(text => text.startsWith('$')));
    await page.locator('.agent-usage-metric-tabs [data-value="totalTokens"]').click();
    await page.locator('.agent-usage-group-tabs [data-value="source"]').click();

    assert.equal(await page.locator('.agent-usage-ranking-tabs').evaluate(node => !node.classList.contains('usage-analysis-metric') && getComputedStyle(node).borderTopWidth !== '0px'), true, 'ranking tabs render inside a bordered segmented container');
    assert.deepEqual(
      await page.locator('.agent-usage-ranking-tabs [data-value]').evaluateAll(nodes => nodes.map(node => ({
        value: node.dataset.value,
        label: node.querySelector('.agent-usage-tab-label > span:first-child')?.textContent,
        count: node.querySelector('.agent-usage-tab-count')?.textContent,
      }))),
      [
        { value: 'models', label: 'By model', count: '3' },
        { value: 'sources', label: 'By agent source', count: '3' },
        { value: 'details', label: 'By time details', count: '2' },
      ],
    );
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] thead th').count(), 5);
    assert.match(await page.locator('.agent-usage-table[data-table="models"] thead th.speed').getAttribute('title'), /Weighted average/);
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tbody tr').count(), 3);
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="codex-model"] td.speed').textContent(), '42tok/s');
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="codex-model"] td.speed').getAttribute('data-tps-kind'), 'exact');
    assert.match(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="codex-model"] td.speed').getAttribute('title'), /Generation speed: 4,200 output tokens \/ 100\.0s/);
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="claude-model"] td.speed').textContent(), '≈ 25tok/s');
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="claude-model"] td.speed').getAttribute('data-tps-kind'), 'estimated');
    assert.match(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="claude-model"] td.speed').getAttribute('title'), /Estimated speed: 2,500 output tokens \/ ~100\.0s/);
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="deepseek-v4.1-flash"] td.speed').textContent(), '—');
    assert.equal(await page.locator('.agent-usage-table[data-table="models"] tr[data-model="deepseek-v4.1-flash"] td.unpriced').textContent(), '$0.00');

    await active.click();
    await page.locator('.agent-usage-chip[data-source="pi"]').click();
    assert.equal(await active.getAttribute('aria-pressed'), 'true');
    assert.equal(await page.locator('.agent-usage-chip:not([data-source])').getAttribute('aria-pressed'), 'false');
    await page.waitForFunction(() => JSON.stringify(window.queries.at(-1).sources) === JSON.stringify(['codex', 'pi']));
    await page.waitForFunction(() => document.querySelectorAll('.agent-usage-table[data-table="models"] tbody tr').length === 2);
    assert.equal(await page.locator('.agent-usage-ranking-tabs [data-value="models"] .agent-usage-tab-count').textContent(), '2');
    await page.locator('.agent-usage-ranking-tabs [data-value="sources"]').click();
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] thead th').count(), 6);
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] tbody tr').count(), 3);
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] tr[data-source="codex"] td.speed').textContent(), '42tok/s');
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] tr[data-source="claude"] td.speed').textContent(), '≈ 25tok/s');
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] tr[data-source="pi"] td.speed').textContent(), '—');
    assert.equal(await page.locator('.agent-usage-table[data-table="sources"] tr[data-source="claude"]').evaluate(node => node.classList.contains('dimmed')), true);
    await page.locator('.agent-usage-chip:not([data-source])').click();
    await page.waitForFunction(() => window.queries.at(-1).sources.length === 0);

    await page.locator('.agent-usage-range [data-value="all"]').click();
    assert.equal(await page.locator('.agent-usage-granularity [data-value="hour"]').isDisabled(), true);
    await page.locator('.agent-usage-granularity [data-value="day"]').click();
    await page.waitForFunction(() => window.queries.at(-1).range === 'all' && window.queries.at(-1).granularity === 'day');
    const pick = async (range, granularity) => {
      await page.locator(`.agent-usage-range [data-value="${range}"]`).click();
      await page.waitForFunction(([r, g]) => window.queries.at(-1).range === r && window.queries.at(-1).granularity === g, [range, granularity]);
      await page.waitForFunction(g => document.querySelector(`.agent-usage-granularity [data-value="${g}"]`)?.getAttribute('aria-checked') === 'true', granularity);
    };
    await pick('7d', 'day');
    assert.equal(await page.locator('.agent-usage-granularity [data-value="hour"]').isDisabled(), false);
    await page.locator('.agent-usage-granularity [data-value="hour"]').click();
    await page.waitForFunction(() => window.queries.at(-1).range === '7d' && window.queries.at(-1).granularity === 'hour');
    await pick('today', 'hour');
    await pick('30d', 'hour');
    await pick('all', 'day');
    await page.locator('.agent-usage-granularity [data-value="week"]').click();
    await page.waitForFunction(() => window.queries.at(-1).range === 'all' && window.queries.at(-1).granularity === 'week');
    await pick('today', 'week');
    await pick('all', 'week');

    assert.equal(await page.locator('.agent-usage-range [data-value="24h"]').count(), 0, 'the 24-hour range is gone');
    const customButton = page.locator('.agent-usage-range [data-value="custom"]');
    const rangeDialog = page.locator('.agent-usage-range-popover');
    await customButton.click();
    await rangeDialog.waitFor();
    assert.equal(await rangeDialog.locator('[data-preset]').count(), 8);
    assert.equal(await page.locator('.config-dialog-backdrop').count(), 0, 'the custom range opens as a popover, not a modal');
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.waitForTimeout(50);
      const placement = await page.evaluate(() => {
        const trigger = document.querySelector('.agent-usage-range [data-value="custom"]').getBoundingClientRect();
        const popover = document.querySelector('.agent-usage-range-popover').getBoundingClientRect();
        return { gap: popover.top - trigger.bottom, left: popover.left, right: innerWidth - popover.right, width: popover.width };
      });
      assert.ok(placement.gap >= 0 && placement.gap <= 12 && placement.left >= 0 && placement.right >= 0 && placement.width <= 360,
        `range popover sits below its trigger inside the viewport at ${width}px: ${JSON.stringify(placement)}`);
      const parts = await rangeDialog.evaluate(dialog => ['.agent-usage-range-presets', '.agent-usage-range-fields', '.agent-usage-range-actions']
        .map(selector => {
          const boxes = [...dialog.querySelector(selector).querySelectorAll('*')].map(node => node.getBoundingClientRect()).filter(box => box.height > 0);
          return { top: Math.min(...boxes.map(box => box.top)), bottom: Math.max(...boxes.map(box => box.bottom)) };
        }));
      assert.ok(parts.every((part, index) => index === 0 || part.top >= parts[index - 1].bottom), `range popover sections overlap at ${width}px: ${JSON.stringify(parts)}`);
    }
    await page.setViewportSize({ width: 1440, height: 300 });
    await rangeDialog.locator('input[type="date"]').first().fill('2026-12-31');
    await rangeDialog.locator('input[type="date"]').last().fill('2026-01-01');
    await rangeDialog.locator('.agent-usage-range-error').waitFor();
    await page.waitForTimeout(50);
    const lowViewport = await rangeDialog.evaluate(node => { const box = node.getBoundingClientRect(); return { top: box.top, bottom: box.bottom, height: innerHeight }; });
    assert.ok(lowViewport.top >= 0 && lowViewport.bottom <= lowViewport.height, `range popover stays inside a short viewport: ${JSON.stringify(lowViewport)}`);
    await page.setViewportSize({ width: 1440, height: 600 });
    await page.evaluate(() => { document.querySelector('main.workspace').scrollTop = 400; });
    await page.waitForTimeout(50);
    const scrolled = await rangeDialog.evaluate(node => ({
      trigger: document.querySelector('.agent-usage-range [data-value="custom"]').getBoundingClientRect().bottom,
      top: node.getBoundingClientRect().top,
    }));
    assert.ok(scrolled.trigger < 0 && scrolled.top >= 0, `range popover stays on screen after its trigger scrolls away: ${JSON.stringify(scrolled)}`);
    await page.evaluate(() => { document.querySelector('main.workspace').scrollTop = 0; });
    await page.setViewportSize({ width: 1440, height: 1100 });
    await page.keyboard.press('Escape');
    await rangeDialog.waitFor({ state: 'detached' });
    assert.equal(await page.locator('.agent-usage-range [data-value="all"]').getAttribute('aria-checked'), 'true', 'cancelling keeps the previous range');
    await customButton.click();
    await rangeDialog.waitFor();
    await page.locator('.agent-usage-title-row h2').click();
    await rangeDialog.waitFor({ state: 'detached' });
    await customButton.click();
    await rangeDialog.waitFor();
    await customButton.click();
    await rangeDialog.waitFor({ state: 'detached' });
    assert.equal(await page.locator('.agent-usage-range [data-value="all"]').getAttribute('aria-checked'), 'true', 'closing the popover keeps the previous range');
    await customButton.click();
    await rangeDialog.locator('[data-preset="lastMonth"]').click();
    await rangeDialog.waitFor({ state: 'detached' });
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.value), 'custom', 'applying a quick pick returns focus to the Custom button');
    const lastMonth = await page.evaluate(() => {
      const now = new Date();
      const day = value => [value.getFullYear(), String(value.getMonth() + 1).padStart(2, '0'), String(value.getDate()).padStart(2, '0')].join('-');
      return { start: day(new Date(now.getFullYear(), now.getMonth() - 1, 1)), end: day(new Date(now.getFullYear(), now.getMonth(), 0)) };
    });
    await page.waitForFunction(expected => {
      const query = window.queries.at(-1);
      return query.range === 'custom' && query.start === expected.start && query.end === expected.end && query.granularity === 'week';
    }, lastMonth);
    assert.equal(await customButton.textContent(), 'Last month');
    assert.equal(await customButton.getAttribute('aria-checked'), 'true');
    assert.equal(await customButton.getAttribute('title'), `${lastMonth.start} ~ ${lastMonth.end}`);

    const recent = await page.evaluate(() => {
      const now = new Date();
      const day = offset => {
        const value = new Date(now.getFullYear(), now.getMonth(), now.getDate() - offset);
        return [value.getFullYear(), String(value.getMonth() + 1).padStart(2, '0'), String(value.getDate()).padStart(2, '0')].join('-');
      };
      return { start: day(5), end: day(2) };
    });
    await customButton.click();
    await rangeDialog.waitFor();
    assert.equal(await rangeDialog.locator('input[type="date"]').first().inputValue(), lastMonth.start, 'the popover reopens with the current range');
    await rangeDialog.locator('input[type="date"]').first().fill(recent.end);
    await rangeDialog.locator('input[type="date"]').last().fill(recent.start);
    await rangeDialog.locator('.agent-usage-range-error').waitFor();
    assert.equal(await rangeDialog.locator('button[type="submit"]').isDisabled(), true);
    await rangeDialog.locator('input[type="date"]').first().fill(recent.start);
    await rangeDialog.locator('input[type="date"]').last().fill(recent.end);
    await rangeDialog.locator('input[type="date"]').last().press('Enter');
    await rangeDialog.waitFor({ state: 'detached' });
    assert.equal(await page.evaluate(() => document.activeElement?.dataset.value), 'custom', 'submitting dates returns focus to the Custom button');
    await page.waitForFunction(expected => window.queries.at(-1).start === expected.start && window.queries.at(-1).end === expected.end, recent);
    assert.equal(await customButton.textContent(), `${recent.start} ~ ${recent.end}`);
    assert.equal(await page.locator('.agent-usage-granularity [data-value="hour"]').isDisabled(), false, 'recent custom ranges keep hourly buckets');
    await page.locator('.agent-usage-granularity [data-value="hour"]').click();
    await page.waitForFunction(() => window.queries.at(-1).granularity === 'hour');
    await customButton.click();
    await rangeDialog.locator('[data-preset="lastYear"]').click();
    await page.waitForFunction(() => window.queries.at(-1).range === 'custom' && window.queries.at(-1).granularity === 'day');
    assert.equal(await page.locator('.agent-usage-granularity [data-value="hour"]').isDisabled(), true, 'ranges older than the hourly history disable hours');
    await pick('all', 'day');

    await page.locator('.agent-usage-range [data-value="30d"]').click();
    await page.locator('.agent-usage-range [data-value="all"]').click();
    await page.waitForTimeout(700);
    assert.doesNotMatch(await page.locator('.agent-usage-kpi[data-kpi="tokens"]').textContent(), /previous period/, 'a late 30-day response must not replace the all-time report');
    assert.equal(await page.locator('.agent-usage-range [data-value="all"]').getAttribute('aria-checked'), 'true');

    await page.evaluate(() => {
      window.backendSyncing = true;
      window.emitTauri('agent-usage-sync-progress', { source: 'claude', scanned: 1, total: 10, finished: false });
    });
    await page.waitForFunction(() => document.querySelector('.agent-usage-sync').disabled);
    await page.evaluate(() => { window.backendSyncing = false; });
    await page.locator('.agent-usage-range [data-value="7d"]').click();
    await page.waitForFunction(() => !document.querySelector('.agent-usage-sync').disabled, null, { timeout: 2000 });
    await page.evaluate(() => {
      window.backendSyncing = true;
      window.emitTauri('agent-usage-sync-progress', { source: 'claude', scanned: 2, total: 10, finished: false });
    });
    await page.waitForFunction(() => document.querySelector('.agent-usage-sync').disabled);
    await page.evaluate(() => {
      window.backendSyncing = false;
      window.emitTauri('agent-usage-synced', null);
    });
    await page.waitForFunction(() => !document.querySelector('.agent-usage-sync').disabled, null, { timeout: 2000 });

    await page.locator('.agent-usage-ranking-tabs [data-value="details"]').click();
    assert.equal(await page.locator('.agent-usage-table[data-table="details"] tbody tr').count(), 2);
    assert.equal(await page.locator('.agent-usage-table[data-table="details"] thead th').count(), 8);
    assert.deepEqual(
      await page.locator('.agent-usage-table[data-table="details"] tbody td.speed').allTextContents(),
      ['42tok/s', '≈ 0.5tok/s'],
    );
    await page.locator('.agent-usage-ranking-tabs [data-value="models"]').click();

    const before = await page.evaluate(() => window.syncCount);
    await page.locator('.agent-usage-sync').click();
    assert.equal(await page.locator('.agent-usage-sync').isDisabled(), true);
    assert.equal(await page.locator('.agent-usage-spin').count(), 1);
    await page.waitForFunction(() => !document.querySelector('.agent-usage-sync').disabled);
    assert.equal(await page.evaluate(() => window.syncCount), before + 1);
    for (const theme of ['light', 'dark']) {
      await page.evaluate(value => { document.documentElement.dataset.theme = value; }, theme);
      await page.setViewportSize({ width: 1280, height: 800 });
      if (process.env.USAGE_SCREENSHOTS) await page.screenshot({ path: path.join(process.env.USAGE_SCREENSHOTS, `usage-${theme}-1280.png`), fullPage: true, animations: 'disabled' });
      const singleKpiRow = await page.evaluate(() => {
        const kpis = [...document.querySelectorAll('.agent-usage-kpi')].map(node => node.getBoundingClientRect());
        return kpis.every(kpi => kpi.top === kpis[0].top && kpi.height === kpis[0].height);
      });
      assert.equal(singleKpiRow, true, `${theme} KPI row`);
      for (const width of [1440, 768, 390]) {
        await page.setViewportSize({ width, height: 1100 });
        await page.waitForFunction(expected => {
          const top = view => document.querySelector(`.agent-usage-activity-block[data-view="${view}"]`).getBoundingClientRect().top;
          return (top('calendar') === top('hours')) === expected;
        }, width >= 768, { timeout: 2000 }).catch(() => assert.fail(`${theme} at ${width}px: hours heatmap ${width >= 768 ? 'must stay beside' : 'must wrap below'} a short calendar`));
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${theme} at ${width}px overflows`);
        assert.equal(await page.evaluate(() => [...document.querySelectorAll('.agent-usage-sparkline')].every(line => {
          const card = line.closest('.agent-usage-kpi').getBoundingClientRect();
          const box = line.getBoundingClientRect();
          return box.left >= card.left && box.right <= card.right;
        })), true, `${theme} sparklines stay inside their cards at ${width}px`);
        await page.waitForFunction(() => {
          const node = document.querySelector('.agent-usage-calendar .agent-usage-scroll');
          return node.scrollWidth - node.clientWidth - node.scrollLeft <= 1;
        }, null, { timeout: 2000 });
        if (process.env.USAGE_SCREENSHOTS) await page.screenshot({ path: path.join(process.env.USAGE_SCREENSHOTS, `usage-${theme}-${width}.png`), fullPage: true, animations: 'disabled' });
      }
    }
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await active.hover();
    assert.equal(await active.evaluate(node => getComputedStyle(node).transitionDuration), '0s');
    for (const [locale, today] of [['zh-CN', '2027-01-04'], ['ja', '2027-01-01'], ['en', '2027-01-03'], ['zh-CN', '2027-01-01']]) {
      const yearPage = await browser.newPage({ viewport: { width: 1440, height: 1100 }, locale });
      yearPage.on('pageerror', error => errors.push(error.message));
      await yearPage.clock.setFixedTime(new Date(`${today}T10:00:00`));
      await yearPage.addInitScript(language => localStorage.setItem('easy-cli-proxy-api.locale', language), locale);
      await yearPage.goto(`http://127.0.0.1:${server.httpServer.address().port}/__usage.html`);
      await yearPage.locator(`.agent-usage-calendar rect[data-date="${today}"]`).waitFor();
      const yearEdge = await yearPage.locator('.agent-usage-calendar .agent-usage-scroll').evaluate(node => {
        const svg = node.querySelector('svg').getBoundingClientRect();
        const label = [...node.querySelectorAll('text')].find(text => text.textContent.includes('2027'));
        return { overflow: node.scrollWidth - node.clientWidth, label: label?.textContent, right: label ? svg.right - label.getBoundingClientRect().right : null };
      });
      assert.ok(yearEdge.label, `${locale} January label shows the year: ${JSON.stringify(yearEdge)}`);
      assert.ok(yearEdge.right >= 0, `${locale} year label stays inside the calendar: ${JSON.stringify(yearEdge)}`);
      assert.ok(yearEdge.overflow <= 0, `${locale} year label adds no horizontal scrollbar: ${JSON.stringify(yearEdge)}`);
      await yearPage.close();
    }
    assert.deepEqual(errors, []);
    console.log('Usage dashboard passed: compact KPIs, source chips, chart tooltips and sizing, range and granularity, ranking tabs, sync, light/dark, responsive layout, reduced motion.');
  } finally {
    await browser?.close();
    await server?.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
