'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const http = require('node:http');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const RUNTIME_DIR = path.join(
  __dirname,
  '..',
  'src-tauri',
  'crates',
  'ecpa-core',
  'src',
  'antigravity_bridge',
  'bridge_runtime',
);

function startJsonServer(handler) {
  return new Promise((resolve, reject) => {
    const server = http.createServer(async (req, res) => {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const bodyText = Buffer.concat(chunks).toString('utf8');
      let json;
      try {
        json = bodyText ? JSON.parse(bodyText) : undefined;
      } catch {
        json = undefined;
      }
      await handler(req, res, json);
    });
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      resolve({
        url: `http://127.0.0.1:${server.address().port}`,
        close: () => new Promise((done) => server.close(done)),
      });
    });
  });
}

test('embedded bridge_runtime injects CPA models into fetchAvailableModels and proxies streamGenerateContent', async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecpa-antigravity-node-'));
  const bridgeConfigPath = path.join(tmpDir, 'bridge-config.json');
  const diagnosticsDir = path.join(tmpDir, 'diagnostics');
  fs.mkdirSync(diagnosticsDir, { recursive: true });

  // 1. Mock CPA OpenAI-compatible server
  const cpaRequests = [];
  const mockCpa = await startJsonServer(async (req, res, body) => {
    cpaRequests.push({
      url: req.url,
      auth: req.headers.authorization,
      body,
    });
    if (req.url === '/v1/chat/completions') {
      res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8' });
      res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: 'Hello from CPA!' } }] })}\n\n`);
      res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: 'stop' }], usage: { prompt_tokens: 12, completion_tokens: 4, total_tokens: 16 } })}\n\n`);
      res.write('data: [DONE]\n\n');
      res.end();
      return;
    }
    res.writeHead(404);
    res.end();
  });

  // 2. Mock official Cloud Code upstream
  const upstreamCalls = [];
  const mockCloud = await startJsonServer(async (req, res) => {
    upstreamCalls.push(req.url);
    if (req.url === '/v1internal:fetchAvailableModels') {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(
        JSON.stringify({
          models: {
            'gemini-official': {
              displayName: 'Gemini Official',
              model: 'MODEL_PLACEHOLDER_M10',
            },
          },
          groupedModels: {},
          agentModelSorts: [{ groups: [{ modelIds: ['gemini-official'] }] }],
        }),
      );
      return;
    }
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ ok: true }));
  });

  // 3. Write EasyCLIProxyAPI bridge-config.json pointing at mock CPA
  const connId = '11111111-2222-3333-4444-555555555555';
  fs.writeFileSync(
    bridgeConfigPath,
    JSON.stringify({
      shareGeminiConfig: false,
      diagnosticsDir,
      connections: [
        {
          id: connId,
          source: 'cpa',
          model: 'claude-opus-4-6',
          baseUrl: `${mockCpa.url}/v1`,
          apiKey: 'cpa-test-key',
          wireMode: 'chat_completions',
          contextTokens: 512000,
          reasoningEfforts: ['low', 'high'],
          supportsImages: true,
          enabled: true,
        },
      ],
    }),
  );

  process.env.ECPA_AGY_BRIDGE_CONFIG = bridgeConfigPath;
  process.env.ECPA_AGY_DIAGNOSTICS_DIR = diagnosticsDir;

  const bridge = require(path.join(RUNTIME_DIR, 'bridge-config.cjs'));
  const { startCloudProxy } = require(path.join(RUNTIME_DIR, 'cloud-proxy.cjs'));
  const { createNativeRoute } = require(path.join(RUNTIME_DIR, 'native-route.cjs'));
  const { SlotTable } = require(path.join(RUNTIME_DIR, 'native-models.cjs'));
  const { SignatureStore } = require(path.join(RUNTIME_DIR, 'native-signatures.cjs'));
  const { PromptStability } = require(path.join(RUNTIME_DIR, 'prompt-stability.cjs'));
  const { generate } = require(path.join(RUNTIME_DIR, 'provider.cjs'));

  const external = createNativeRoute({
    listConnections: bridge.listConnections,
    getConnection: bridge.resolveConnection,
    generate,
    slotTable: new SlotTable(path.join(tmpDir, 'slots.json')),
    signatures: new SignatureStore(path.join(tmpDir, 'sigs.json')),
    stability: new PromptStability(path.join(tmpDir, 'tools.json')),
  });

  const proxy = await startCloudProxy({
    upstream: mockCloud.url,
    inventoryFile: path.join(diagnosticsDir, 'cloud-request-inventory.json'),
    external,
  });

  try {
    // A. Fetch catalogue via proxy -> verify CPA model variants injected
    const catRes = await fetch(`${proxy.url}/v1internal:fetchAvailableModels`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({}),
    });
    assert.equal(catRes.status, 200);
    const catalogue = await catRes.json();
    assert.ok(catalogue.models['gemini-official']);
    assert.ok(catalogue.models['ecpa-ext-111111112222-low']);
    assert.ok(catalogue.models['ecpa-ext-111111112222-high']);
    assert.equal(
      catalogue.models['ecpa-ext-111111112222-low'].displayName,
      'claude-opus-4-6 · CPA (Low)',
    );
    assert.equal(catalogue.models['ecpa-ext-111111112222-low'].supportsImages, true);
    assert.ok(
      catalogue.agentModelSorts[0].groups[0].modelIds.includes('ecpa-ext-111111112222-high'),
    );

    // B. Stream generation for injected CPA model -> must hit mock CPA and NOT mock Cloud Code!
    const genRes = await fetch(`${proxy.url}/v1internal:streamGenerateContent?alt=sse`, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        authorization: 'Bearer google-secret-should-not-leak',
      },
      body: JSON.stringify({
        model: 'ecpa-ext-111111112222-high',
        project: 'google-project-should-not-leak',
        request: {
          contents: [{ role: 'user', parts: [{ text: 'Say hello' }] }],
        },
      }),
    });
    assert.equal(genRes.status, 200);
    const sseText = await genRes.text();
    assert.ok(sseText.includes('Hello from CPA!'));
    assert.equal(cpaRequests.length, 1);
    assert.equal(cpaRequests[0].auth, 'Bearer cpa-test-key');
    assert.equal(cpaRequests[0].body.model, 'claude-opus-4-6');
    assert.equal(cpaRequests[0].body.reasoning_effort, 'high');
    // Official Google endpoint must NOT receive the external generation call
    assert.deepEqual(upstreamCalls, ['/v1internal:fetchAvailableModels']);
  } finally {
    await proxy.close();
    await mockCloud.close();
    await mockCpa.close();
    delete process.env.ECPA_AGY_BRIDGE_CONFIG;
    delete process.env.ECPA_AGY_DIAGNOSTICS_DIR;
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('bridge_runtime defaults supportsImages to true when omitted while respecting explicit false', () => {
  const { injectCatalogue, SlotTable } = require(path.join(RUNTIME_DIR, 'native-models.cjs'));
  const { catalogue } = injectCatalogue(
    { models: {}, groupedModels: {}, agentModelSorts: [{ groups: [{ modelIds: [] }] }] },
    [
      {
        id: 'aaaa1111-2222-3333-4444-555555555555',
        source: 'cpa',
        model: 'demo-default',
        baseUrl: 'http://127.0.0.1:8317/v1',
        reasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      },
      {
        id: 'bbbb1111-2222-3333-4444-555555555555',
        source: 'cpa',
        model: 'demo-no-images',
        baseUrl: 'http://127.0.0.1:8317/v1',
        reasoningEfforts: ['low'],
        supportsImages: false,
      },
    ],
    new SlotTable(null),
  );
  for (const effort of ['low', 'medium', 'high', 'xhigh', 'max']) {
    const entry = catalogue.models[`ecpa-ext-aaaa11112222-${effort}`];
    assert.ok(entry, `missing variant for ${effort}`);
    assert.equal(entry.supportsImages, true);
  }
  assert.equal(catalogue.models['ecpa-ext-bbbb11112222-low'].supportsImages, false);
});
