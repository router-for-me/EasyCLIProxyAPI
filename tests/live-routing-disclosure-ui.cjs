const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

const html = '<!doctype html><html data-theme="dark"><div id="root"></div><script type="module" src="/live-routing-fixture.tsx"></script></html>';
const fixture = `
import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { I18nProvider } from '/src/i18n';
import { RoutingSnapshot } from '/src/components/routing/RoutingSnapshot';
import { buildLiveRouting, routingCooldowns } from '/src/services/usageRouting';
import '/src/styles/layers.css';
import '/src/styles/index.css';

const now = Date.now();
const record = (id, client, model, provider, authIndex, age, options = {}) => ({
  id,
  row_id: id,
  request_id: id,
  client_agent: client,
  timestamp: new Date(now - age).toISOString(),
  latency_ms: 220,
  provider,
  model,
  source_display: authIndex,
  auth_index: authIndex,
  tokens: {},
  failed: false,
  canceled: false,
  ...options,
});

const r1 = record('r1', 'codex', 'gpt-5.2-codex', 'openai-oauth', 'codex-main.json', 800);
const r2 = record('r2', 'claude-code', 'claude-sonnet-4-6', 'claude-oauth', 'claude-pro.json', 900, { failed: true, failure_status: 429 });
const fresh = record('r3', 'codex', 'gpt-5.2-codex', 'openai-oauth', 'codex-main.json', 200);

const cooldowns = routingCooldowns({ files: [{
  auth_index: 'codex-main.json',
  cooldowns: [{ scope: 'model', model_key: 'gpt-5.2-codex', reason: 'not_found',
    retry_at: new Date(now + 60000).toISOString(), remaining_seconds: 60 }],
}] }, now);

function Fixture() {
  const [records, setRecords] = useState([]);
  const [paused, setPaused] = useState(false);
  const [packets, setPackets] = useState([]);
  return (
    <div style={{ maxWidth: 980, margin: '24px auto' }}>
      <button onClick={() => { setRecords([r1, r2]); setPackets([]); }}>Load routes</button>
      <button onClick={() => { setRecords([r1, r2, fresh]); setPackets([fresh]); }}>Send live arrival</button>
      <RoutingSnapshot
        view={buildLiveRouting(records, cooldowns, now)}
        packets={packets}
        now={now}
        paused={paused}
        onTogglePause={() => { setPaused(v => !v); setPackets([]); }}
      />
    </div>
  );
}
createRoot(document.getElementById('root')).render(<I18nProvider><Fixture /></I18nProvider>);
`;

(async () => {
  const { createServer } = await import('vite');
  const server = await createServer({
    configFile: false,
    root: path.resolve(__dirname, '..'),
    logLevel: 'error',
    esbuild: { jsx: 'automatic' },
    server: { host: '127.0.0.1', port: 0, watch: null },
    plugins: [
      {
        name: 'live-routing-test-fixture',
        resolveId(id) {
          if (id === '/live-routing-fixture.tsx') return id;
        },
        load(id) {
          if (id === '/live-routing-fixture.tsx') return fixture;
        },
        configureServer(vite) {
          vite.middlewares.use('/live-routing-fixture.html', async (_request, response, next) => {
            try {
              response.setHeader('Content-Type', 'text/html');
              response.end(await vite.transformIndexHtml('/live-routing-fixture.html', html));
            } catch (error) {
              next(error);
            }
          });
        },
      },
    ],
  });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch({
      channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined),
      headless: true,
      args: ['--no-proxy-server'],
    });
    const base = `http://127.0.0.1:${server.httpServer.address().port}`;
    const page = await browser.newPage({ viewport: { width: 1024, height: 740 }, locale: 'en-US' });
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    await page.route('**/*', (route) => (route.request().url().startsWith(`${base}/`) ? route.continue() : route.abort()));
    await page.goto(`${base}/live-routing-fixture.html`);

    // 1. Quiet empty state preserves exact plane height (zero CLS)
    const empty = page.getByTestId('routing-empty');
    await empty.waitFor();
    const emptyHeight = await empty.evaluate((el) => Math.round(el.getBoundingClientRect().height));
    assert.equal(emptyHeight, 320, 'empty state holds the exact 320px plane height');

    // 2. Populated 3-column topology (client -> model -> credential) + S-curve docking
    await page.getByRole('button', { name: 'Load routes', exact: true }).click();
    await page.locator('[data-testid="routing-client"]').first().waitFor();
    await page.locator('[data-testid="routing-map"]').evaluate(async (map) => {
      await Promise.allSettled(
        map
          .getAnimations({ subtree: true })
          .filter((anim) => anim.effect?.getTiming().iterations !== Infinity)
          .map((anim) => anim.finished),
      );
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await page.locator('[data-testid="routing-client"]').count(), 2);
    assert.equal(await page.locator('[data-testid="routing-model"]').count(), 2);
    assert.equal(await page.locator('[data-testid="routing-target"]').count(), 2);
    assert.equal(await page.locator('[data-testid="routing-lane"]').count(), 4);

    const geometryValid = await page.locator('[data-testid="routing-map"]').evaluate((map) => {
      const plane = map.querySelector('.live-routing-plane').getBoundingClientRect();
      if (Math.round(plane.height) !== 320) return false;
      return [...map.querySelectorAll('path[data-testid="routing-lane"]')].every((wire) => {
        const from = map.querySelector(`[data-node="${CSS.escape(wire.dataset.from)}"]`)?.getBoundingClientRect();
        const to = map.querySelector(`[data-node="${CSS.escape(wire.dataset.to)}"]`)?.getBoundingClientRect();
        if (!from || !to) return false;
        const start = wire.getPointAtLength(0);
        const end = wire.getPointAtLength(wire.getTotalLength());
        return (
          Math.hypot(start.x - (from.right - plane.left), start.y - (from.top + from.height / 2 - plane.top)) < 1.5 &&
          Math.hypot(end.x - (to.left - plane.left), end.y - (to.top + to.height / 2 - plane.top)) < 1.5
        );
      });
    });
    assert.equal(geometryValid, true, 'all S-curves dock cleanly between client, model, and credential cards');

    const checkModelCooldown = async () => {
      assert.equal(await page.locator('.live-routing-node-resting').count(), 0);
      const model = page.locator('[data-node="model:gpt-5.2-codex"]');
      await model.focus();
      const tooltip = page.getByRole('tooltip');
      await tooltip.waitFor();
      const text = await tooltip.textContent();
      assert.match(text, /gpt-5.2-codex/);
      assert.match(text, /codex-main.json/);
      assert.match(text, /Resource not found, back at [0-9]{2}:[0-9]{2}/);
      await model.blur();
    };
    await checkModelCooldown();

    // 3. Travelling packet stroke replay on live arrival
    await page.getByRole('button', { name: 'Send live arrival', exact: true }).click();
    await page.locator('[data-testid="routing-packets"] .live-routing-packet').first().waitFor();

    // 4. Pause halts live packets
    await page.getByRole('button', { name: 'Pause monitor', exact: true }).click();
    assert.equal(await page.locator('[data-testid="routing-packets"] .live-routing-packet').count(), 0);

    // 5. Compact mobile layout (< 480px) renders icon-only cards with zero horizontal overflow
    await page.setViewportSize({ width: 390, height: 740 });
    await page.waitForTimeout(100);
    assert.equal(await page.locator('.live-routing-plane-compact').count(), 1);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    await checkModelCooldown();
    assert.deepEqual(errors, []);
    console.log('PASS: fixed-height empty state, 3-column topology S-curve geometry, travelling light strokes, pause control, and compact layout.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
