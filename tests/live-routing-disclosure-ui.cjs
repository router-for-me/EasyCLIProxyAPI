const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

const html = '<!doctype html><html data-theme="dark"><div id="root"></div><script type="module" src="/live-routing-fixture.tsx"></script></html>';
const fixture = `
import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { I18nProvider } from '/src/i18n';
import { RoutingSnapshot } from '/src/components/routing/RoutingSnapshot';
import { buildLiveRouting } from '/src/services/usageRouting';
import '/src/styles/layers.css';
import '/src/styles/index.css';

const now = Date.now();
const record = (id, model, provider, authIndex, age, options = {}) => ({
  id,
  row_id: id,
  request_id: id,
  client_agent: 'codex',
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

const r1 = record('r1', 'gpt-5.2-codex', 'openai-oauth', 'codex-main.json', 800);
const r2 = record('r2', 'claude-sonnet-4-6', 'claude-oauth', 'claude-pro.json', 900, { failed: true, failure_status: 429 });
const fresh = record('r3', 'gpt-5.2-codex', 'openai-oauth', 'codex-main.json', 200);

function Fixture() {
  const [records, setRecords] = useState([]);
  const [paused, setPaused] = useState(false);
  const [packets, setPackets] = useState([]);
  return (
    <div style={{ maxWidth: 980, margin: '24px auto' }}>
      <button onClick={() => { setRecords([r1, r2]); setPackets([]); }}>Load routes</button>
      <button onClick={() => { setRecords([r1, r2, fresh]); setPackets([fresh]); }}>Send live arrival</button>
      <RoutingSnapshot
        view={buildLiveRouting(records, [], now)}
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

    // 1. Standby ghost topology
    await page.getByTestId('routing-empty').waitFor();
    await page.getByTestId('routing-gateway').waitFor();
    assert.equal(await page.locator('.live-routing-edge-ghost').count(), 2, 'idle map shows inbound and outbound ghost lanes');

    // 2. Populated model & target tiles + accurate S-curve endpoints
    await page.getByRole('button', { name: 'Load routes', exact: true }).click();
    await page.locator('[data-testid="routing-model"]').first().waitFor();
    await page.locator('.live-routing-edge-ghost').first().waitFor({ state: 'detached' });
    await page.locator('[data-testid="routing-map"]').evaluate(async (map) => {
      await Promise.allSettled(
        map
          .getAnimations({ subtree: true })
          .filter((anim) => anim.effect?.getTiming().iterations !== Infinity)
          .map((anim) => anim.finished),
      );
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    assert.equal(await page.locator('[data-testid="routing-model"]').count(), 2);
    assert.equal(await page.locator('[data-testid="routing-target"]').count(), 2);

    const geometryValid = await page.locator('[data-testid="routing-map"]').evaluate((map) => {
      const box = map.getBoundingClientRect();
      const hub = map.querySelector('[data-route-hub]').getBoundingClientRect();
      const hubLeft = hub.left - box.left;
      const hubRight = hub.right - box.left;
      const hubMidY = hub.top + hub.height / 2 - box.top;

      const modelWireOk = [...map.querySelectorAll('path[data-model]')].every((wire) => {
        const tile = map.querySelector(`[data-route-model="${CSS.escape(wire.dataset.model)}"]`);
        if (!tile) return false;
        const tRect = tile.getBoundingClientRect();
        const start = wire.getPointAtLength(0);
        const end = wire.getPointAtLength(wire.getTotalLength());
        return (
          Math.hypot(start.x - (tRect.right - box.left), start.y - (tRect.top + tRect.height / 2 - box.top)) < 1 &&
          Math.hypot(end.x - hubLeft, end.y - hubMidY) < 1
        );
      });

      const targetWireOk = [...map.querySelectorAll('path[data-target]')].every((wire) => {
        const tile = map.querySelector(`[data-route-target="${CSS.escape(wire.dataset.target)}"]`);
        if (!tile) return false;
        const tRect = tile.getBoundingClientRect();
        const start = wire.getPointAtLength(0);
        const end = wire.getPointAtLength(wire.getTotalLength());
        return (
          Math.hypot(start.x - hubRight, start.y - hubMidY) < 1 &&
          Math.hypot(end.x - (tRect.left - box.left), end.y - (tRect.top + tRect.height / 2 - box.top)) < 1
        );
      });

      return modelWireOk && targetWireOk;
    });
    assert.equal(geometryValid, true, 'all S-curves dock cleanly between tiles and gateway hub');

    // 3. Travelling packet stroke replay on live arrival
    await page.getByRole('button', { name: 'Send live arrival', exact: true }).click();
    await page.locator('[data-testid="routing-packets"] .live-routing-packet').first().waitFor();
    assert.equal(await page.locator('.live-routing-hub.live-routing-hub-busy').count(), 1);

    // 4. Pause halts live packets
    await page.getByRole('button', { name: 'Pause monitor', exact: true }).click();
    assert.equal(await page.locator('[data-testid="routing-packets"] .live-routing-packet').count(), 0);

    // 5. Narrow spine layout (< 620px) keeps zero horizontal overflow
    await page.setViewportSize({ width: 390, height: 740 });
    await page.waitForTimeout(100);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    assert.deepEqual(errors, []);
    console.log('PASS: ghost standby topology, tile-to-hub S-curve geometry, travelling light strokes, pause control, and narrow spine layout.');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
