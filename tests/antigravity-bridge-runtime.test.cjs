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
  'ecpa-antigravity',
  'src',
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
      userAgent: req.headers['user-agent'],
      sessionId: req.headers['x-session-id'],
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
          sessionId: 'sess-123',
          contents: [{ role: 'user', parts: [{ text: 'Say hello' }] }],
        },
      }),
    });
    assert.equal(genRes.status, 200);
    const sseText = await genRes.text();
    assert.ok(sseText.includes('Hello from CPA!'));
    assert.equal(cpaRequests.length, 1);
    assert.equal(cpaRequests[0].auth, 'Bearer cpa-test-key');
    assert.equal(cpaRequests[0].userAgent, 'ecpa-antigravity');
    assert.ok(cpaRequests[0].sessionId.startsWith('ecpa-agy-'));
    assert.equal(cpaRequests[0].body.model, 'claude-opus-4-6');
    assert.equal(cpaRequests[0].body.reasoning_effort, 'high');
    assert.deepEqual(cpaRequests[0].body.stream_options, { include_usage: true });
    // Official Google endpoint must NOT receive the external generation call
    assert.deepEqual(upstreamCalls, ['/v1internal:fetchAvailableModels']);

    // C. Removed/stale ecpa-ext-* model must stay local (400) and never leak to Google upstream
    const staleRes = await fetch(`${proxy.url}/v1internal:streamGenerateContent?alt=sse`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        model: 'ecpa-ext-deadbeefcafe-high',
        request: { contents: [{ role: 'user', parts: [{ text: 'stale' }] }] },
      }),
    });
    assert.equal(staleRes.status, 400);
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

test('messagesFor retains tool image attachments before subsequent model turns and after parallel tool calls', () => {
  const { messagesFor } = require(path.join(RUNTIME_DIR, 'provider-wire.cjs'));
  const messages = messagesFor({
    contents: [
      { role: 'user', parts: [{ text: 'Inspect screenshot' }] },
      {
        role: 'model',
        parts: [
          { functionCall: { id: 'c1', name: 'take_screenshot', args: {} } },
          { functionCall: { id: 'c2', name: 'read_status', args: {} } },
        ],
      },
      {
        role: 'model',
        parts: [
          {
            functionResponse: {
              id: 'c1',
              name: 'take_screenshot',
              response: { ok: true },
              parts: [{ inlineData: { mimeType: 'image/png', data: 'AAAA' } }],
            },
          },
        ],
      },
      {
        role: 'model',
        parts: [
          {
            functionResponse: {
              id: 'c2',
              name: 'read_status',
              response: { status: 'ready' },
            },
          },
        ],
      },
      { role: 'model', parts: [{ text: 'Looks good' }] },
    ],
  });

  assert.equal(messages.length, 6);
  assert.equal(messages[2].role, 'tool');
  assert.equal(messages[2].tool_call_id, 'c1');
  assert.equal(messages[3].role, 'tool');
  assert.equal(messages[3].tool_call_id, 'c2');
  assert.equal(messages[4].role, 'user');
  assert.deepEqual(messages[4].content, [
    { type: 'image_url', image_url: { url: 'data:image/png;base64,AAAA' } },
  ]);
  assert.equal(messages[5].role, 'assistant');
  assert.equal(messages[5].content, 'Looks good');
});

test('clientHeaders identifies client, adds session headers, and routes xAI conversations', () => {
  const { clientHeaders } = require(path.join(RUNTIME_DIR, 'provider-wire.cjs'));
  assert.deepEqual(clientHeaders({ baseUrl: 'http://127.0.0.1:8317/v1' }, undefined), {
    'user-agent': 'ecpa-antigravity',
  });
  assert.deepEqual(clientHeaders({ baseUrl: 'http://127.0.0.1:8317/v1' }, 'ecpa-agy-abc'), {
    'user-agent': 'ecpa-antigravity',
    'x-session-id': 'ecpa-agy-abc',
  });
  assert.deepEqual(clientHeaders({ baseUrl: 'https://api.x.ai/v1' }, 'ecpa-agy-abc'), {
    'user-agent': 'ecpa-antigravity',
    'x-session-id': 'ecpa-agy-abc',
    'x-grok-conv-id': 'ecpa-agy-abc',
  });
});

test('compatible gateway stabilizes tool list and intercepts unoffered tool calls locally', async () => {
  const { createNativeRoute } = require(path.join(RUNTIME_DIR, 'native-route.cjs'));
  const { SlotTable } = require(path.join(RUNTIME_DIR, 'native-models.cjs'));
  const { SignatureStore } = require(path.join(RUNTIME_DIR, 'native-signatures.cjs'));
  const { PromptStability } = require(path.join(RUNTIME_DIR, 'prompt-stability.cjs'));
  const { generate } = require(path.join(RUNTIME_DIR, 'provider.cjs'));

  const seenBodies = [];
  const mockGateway = await startJsonServer(async (req, res, body) => {
    seenBodies.push(body);
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8' });
    if (seenBodies.length === 1) {
      res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: 'First turn' }, finish_reason: 'stop' }], usage: { prompt_tokens: 100, completion_tokens: 10, total_tokens: 110, prompt_cache_hit_tokens: 60 } })}\n\n`);
    } else if (seenBodies.length === 2) {
      // Model mistakenly calls the unoffered tool `edit_file`
      res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { tool_calls: [{ index: 0, id: 'call_bad', function: { name: 'edit_file', arguments: '{}' } }] }, finish_reason: 'tool_calls' }] })}\n\n`);
    } else {
      // After local error tool response, model produces final text
      res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: 'Recovered cleanly' }, finish_reason: 'stop' }], usage: { prompt_tokens: 120, completion_tokens: 8, total_tokens: 128, prompt_cache_hit_tokens: 90 } })}\n\n`);
    }
    res.write('data: [DONE]\n\n');
    res.end();
  });

  const conn = {
    id: '11111111-2222-3333-4444-555555555555',
    source: 'cpa',
    model: 'deepseek-chat',
    baseUrl: `${mockGateway.url}/v1`,
    apiKey: 'k',
    wireMode: 'chat_completions',
    reasoningEfforts: [],
  };
  const route = createNativeRoute({
    listConnections: () => [conn],
    getConnection: async () => conn,
    generate,
    slotTable: new SlotTable(null),
    signatures: new SignatureStore(null),
    stability: new PromptStability(null),
  });

  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const result = await route.handle(JSON.parse(Buffer.concat(chunks).toString('utf8')), res);
    if (!res.writableEnded) res.end();
    server.lastResult = result;
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const url = `http://127.0.0.1:${server.address().port}`;

  try {
    // Turn 1 offers read_file and edit_file
    const r1 = await fetch(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        model: 'ecpa-ext-111111112222',
        request: {
          sessionId: 's1',
          tools: [{ functionDeclarations: [{ name: 'read_file' }, { name: 'edit_file' }] }],
          contents: [{ role: 'user', parts: [{ text: 'hello' }] }],
        },
      }),
    });
    assert.equal(r1.status, 200);
    await r1.text();
    assert.equal(server.lastResult.usage.cachedContentTokenCount, 60);

    // Turn 2 only offers read_file -> stable tool list still sends both, notes edit_file unavailable,
    // and intercepts edit_file call locally with automatic continuation.
    const r2 = await fetch(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        model: 'ecpa-ext-111111112222',
        request: {
          sessionId: 's1',
          tools: [{ functionDeclarations: [{ name: 'read_file' }] }],
          contents: [{ role: 'user', parts: [{ text: 'plan only' }] }],
        },
      }),
    });
    assert.equal(r2.status, 200);
    const body2 = await r2.text();
    assert.ok(body2.includes('Recovered cleanly'));
    assert.ok(!body2.includes('call_bad'));
    assert.equal(seenBodies.length, 3);
    assert.equal(seenBodies[1].tools.length, 2);
    assert.ok(seenBodies[1].messages.at(-1).content.includes('edit_file'));
    assert.equal(server.lastResult.unofferedCalls, 1);
    assert.equal(server.lastResult.usage.cachedContentTokenCount, 90);
  } finally {
    await new Promise((r) => server.close(r));
    await mockGateway.close();
  }
});

test('compatible Responses API omits OpenAI-only params, uses user role for systemUpdate, and handles plain reasoning', async () => {
  const { generateResponses, requestFor } = require(path.join(RUNTIME_DIR, 'responses.cjs'));
  const compatReq = requestFor(
    { baseUrl: 'http://127.0.0.1:8317/v1', model: 'demo-resp', wireMode: 'responses' },
    { contents: [{ role: 'user', parts: [{ text: 'hi' }] }] },
    'high',
    { key: 'ecpa-agy-k', systemUpdate: 'Tool X is unavailable' },
  );
  assert.equal(compatReq.include, undefined);
  assert.equal(compatReq.prompt_cache_key, undefined);
  assert.deepEqual(compatReq.input.at(-1), { role: 'user', content: 'Tool X is unavailable' });

  const officialReq = requestFor(
    { baseUrl: 'https://api.openai.com/v1', model: 'gpt-5.4', wireMode: 'auto' },
    { contents: [{ role: 'user', parts: [{ text: 'hi' }] }] },
    'high',
    { key: 'ecpa-agy-k', systemUpdate: 'Updated system prompt' },
  );
  assert.deepEqual(officialReq.include, ['reasoning.encrypted_content']);
  assert.equal(officialReq.prompt_cache_key, 'ecpa-agy-k');
  assert.deepEqual(officialReq.input.at(-1), { role: 'developer', content: 'Updated system prompt' });

  const mockResp = await startJsonServer(async (_req, res) => {
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8' });
    res.write(`data: ${JSON.stringify({ type: 'response.reasoning_text.delta', delta: 'thinking...' })}\n\n`);
    res.write(`data: ${JSON.stringify({
      type: 'response.completed',
      response: {
        status: 'completed',
        output: [
          { type: 'reasoning', summary: [] },
          { type: 'custom_vendor_item' },
          { type: 'function_call', call_id: 'fc_1', name: 'read_file', arguments: '{"path":"a.txt"}' },
        ],
      },
    })}\n\n`);
    res.end();
  });

  try {
    const chunks = [];
    await generateResponses({
      connection: { baseUrl: `${mockResp.url}/v1`, model: 'demo-resp', wireMode: 'responses' },
      request: { contents: [{ role: 'user', parts: [{ text: 'go' }] }] },
      onChunk: async (c) => chunks.push(c),
    });
    assert.ok(chunks.some((c) => c.candidates?.[0]?.content?.parts?.[0]?.thought === true));
    const finalParts = chunks.find((c) => c.candidates?.[0]?.finishReason === 'STOP').candidates[0].content.parts;
    assert.equal(finalParts[0].functionCall.name, 'read_file');
  } finally {
    await mockResp.close();
  }
});

test('SignatureStore isolates signatures by connection, session, and history position', () => {
  const { SignatureStore, PLACEHOLDER_SIGNATURE } = require(path.join(RUNTIME_DIR, 'native-signatures.cjs'));
  const store = new SignatureStore(null);

  const history1 = [{ role: 'user', parts: [{ text: 'step 1' }] }];
  const ctx1 = store.track({ connectionId: 'conn-a', sessionId: 'sess-1' }, history1);
  const out1 = [{ functionCall: { id: 'c1', name: 'run', args: { b: 2, a: 1 } }, thoughtSignature: 'sig-alpha' }];
  ctx1.conceal(out1);
  assert.equal(out1[0].thoughtSignature, PLACEHOLDER_SIGNATURE);

  // Same connection + session + canonical args (even with id stripped and keys reordered) restores sig-alpha
  const replaySame = [
    { role: 'user', parts: [{ text: 'step 1' }] },
    { role: 'model', parts: [{ functionCall: { name: 'run', args: { a: 1, b: 2 } }, thoughtSignature: PLACEHOLDER_SIGNATURE }] },
  ];
  store.track({ connectionId: 'conn-a', sessionId: 'sess-1' }, replaySame);
  assert.equal(replaySame[1].parts[0].thoughtSignature, 'sig-alpha');

  // Different session must NOT receive sig-alpha
  const replayOtherSession = [
    { role: 'user', parts: [{ text: 'step 1' }] },
    { role: 'model', parts: [{ functionCall: { name: 'run', args: { a: 1, b: 2 } }, thoughtSignature: PLACEHOLDER_SIGNATURE }] },
  ];
  store.track({ connectionId: 'conn-a', sessionId: 'sess-2' }, replayOtherSession);
  assert.equal(replayOtherSession[1].parts[0].thoughtSignature, undefined);

  // Regenerated reply at identical history position with a different signature invalidates ambiguity
  const ctxRegen = store.track({ connectionId: 'conn-a', sessionId: 'sess-1' }, history1);
  ctxRegen.conceal([{ functionCall: { name: 'run', args: { a: 1, b: 2 } }, thoughtSignature: 'sig-beta' }]);
  const replayAmbiguous = [
    { role: 'user', parts: [{ text: 'step 1' }] },
    { role: 'model', parts: [{ functionCall: { name: 'run', args: { a: 1, b: 2 } }, thoughtSignature: PLACEHOLDER_SIGNATURE }] },
  ];
  store.track({ connectionId: 'conn-a', sessionId: 'sess-1' }, replayAmbiguous);
  assert.equal(replayAmbiguous[1].parts[0].thoughtSignature, undefined);
});

test('SlotTable preserves surviving bindings, keeps retired slots reserved, and avoids officialSlots', () => {
  const { SlotTable, injectCatalogue } = require(path.join(RUNTIME_DIR, 'native-models.cjs'));
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecpa-slots-'));
  const slotsFile = path.join(tmpDir, 'slots.json');
  try {
    const table = new SlotTable(slotsFile);
    const first = table.assign(['ecpa-ext-a', 'ecpa-ext-b'], [1200]);
    assert.deepEqual(first, { 'ecpa-ext-a': 1201, 'ecpa-ext-b': 1202 });

    // Remove a, add c -> b keeps 1202, a stays reserved at 1201, c allocates 1203 (never silently remaps a's slot!)
    const second = table.assign(['ecpa-ext-c', 'ecpa-ext-b'], [1200]);
    assert.deepEqual(second, { 'ecpa-ext-b': 1202, 'ecpa-ext-c': 1203 });
    const persisted = JSON.parse(fs.readFileSync(slotsFile, 'utf8'));
    assert.equal(persisted['ecpa-ext-a'], 1201);
    assert.equal(persisted['ecpa-ext-b'], 1202);
    assert.equal(persisted['ecpa-ext-c'], 1203);
    assert.deepEqual(persisted.officialSlots, [1200]);

    // Re-adding a restores its original slot 1201
    const third = table.assign(['ecpa-ext-a', 'ecpa-ext-b'], [1200]);
    assert.equal(third['ecpa-ext-a'], 1201);

    // Clearing all connections still preserves retired reservations
    injectCatalogue({ models: {} }, [], table);
    const afterClear = JSON.parse(fs.readFileSync(slotsFile, 'utf8'));
    assert.equal(afterClear['ecpa-ext-a'], 1201);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('Inventory and prefixShape redact conversation content, tool response keys, and custom headings', () => {
  const { Inventory } = require(path.join(RUNTIME_DIR, 'cloud-inventory.cjs'));
  const { prefixShape } = require(path.join(RUNTIME_DIR, 'prefix-shape.cjs'));

  const inv = new Inventory(null);
  inv.sampleRequest('POST', '/v1internal:streamGenerateContent', {
    model: 'gemini-pro',
    request: {
      contents: [
        { role: 'user', parts: [{ text: 'SECRET_UPPER_TOKEN mentions claude-3-5-sonnet' }] },
        {
          role: 'model',
          parts: [
            { functionCall: { name: 'read_file', args: { path: '/Users/alice/secret.env' } } },
            { functionResponse: { name: 'read_file', response: { '/Users/alice/secret.env': 'TOP_SECRET' } } },
          ],
        },
      ],
    },
  });
  const snap = JSON.stringify(inv.snapshot());
  assert.ok(snap.includes('gemini-pro'));
  assert.ok(snap.includes('read_file'));
  assert.ok(!snap.includes('SECRET_UPPER_TOKEN'));
  assert.ok(!snap.includes('claude-3-5-sonnet'));
  assert.ok(!snap.includes('/Users/alice/secret.env'));
  assert.ok(!snap.includes('TOP_SECRET'));

  const shape = prefixShape({
    systemInstruction: {
      parts: [{ text: '<identity>\nhello\n\n# Task Context\nctx\n\n# Secret User Rule\nfoo\n\n<custom_tag>\nbar' }],
    },
  });
  assert.deepEqual(
    shape.systemSections.map((s) => s.label),
    ['<identity>', '# Task Context', undefined, undefined],
  );
});

test('history-sync atomically links and restores conversation directories and rolls back conflicts', () => {
  const { HISTORY, applyHistoryMode, originalRunning } = require(path.join(RUNTIME_DIR, 'history-sync.cjs'));
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecpa-history-node-'));
  const copyDir = path.join(tmpDir, 'copy', 'ecpa-antigravity');
  const origDir = path.join(tmpDir, 'orig', 'antigravity');
  const silentLog = { info() {}, error() {} };

  try {
    fs.mkdirSync(path.join(copyDir, 'conversations'), { recursive: true });
    fs.writeFileSync(path.join(copyDir, 'conversations', 'local.pb'), 'local');
    fs.mkdirSync(path.join(origDir, 'conversations'), { recursive: true });
    fs.writeFileSync(path.join(origDir, 'conversations', 'orig.pb'), 'orig');

    // Switch to shared mode
    applyHistoryMode(copyDir, origDir, 'shared', { log: silentLog });
    for (const rel of HISTORY) {
      assert.ok(fs.lstatSync(path.join(copyDir, rel)).isSymbolicLink(), `expected ${rel} linked`);
    }
    assert.equal(fs.readFileSync(path.join(copyDir, 'conversations', 'orig.pb'), 'utf8'), 'orig');
    assert.equal(fs.readFileSync(path.join(copyDir, 'conversations.ecpa-local', 'local.pb'), 'utf8'), 'local');

    // Switch back to separate mode
    applyHistoryMode(copyDir, origDir, 'separate', { log: silentLog });
    assert.ok(!fs.lstatSync(path.join(copyDir, 'conversations')).isSymbolicLink());
    assert.equal(fs.readFileSync(path.join(copyDir, 'conversations', 'local.pb'), 'utf8'), 'local');
    assert.ok(!fs.existsSync(path.join(copyDir, 'conversations.ecpa-local')));
    assert.equal(fs.readFileSync(path.join(origDir, 'conversations', 'orig.pb'), 'utf8'), 'orig');

    // Conflict rollback: pre-existing backup on brain prevents partial switch
    fs.mkdirSync(path.join(copyDir, 'brain'), { recursive: true });
    fs.mkdirSync(path.join(copyDir, 'brain.ecpa-local'), { recursive: true });
    assert.throws(
      () => applyHistoryMode(copyDir, origDir, 'shared', { log: silentLog }),
      /已存在/,
    );
    assert.ok(!fs.lstatSync(path.join(copyDir, 'conversations')).isSymbolicLink());

    // Process detection
    assert.equal(
      originalRunning('win32', () => ({ status: 0, stdout: '"Antigravity.exe","1234","Console","1","50,000 K"\r\n' })),
      true,
    );
    assert.equal(
      originalRunning('win32', () => ({ status: 0, stdout: '"Antigravity CPA.exe","1234","Console","1","50,000 K"\r\n' })),
      false,
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('orchestrator-roles disables AICode routing experiments and injects external & native role models', async () => {
  const { allowExternalRoles } = require(path.join(RUNTIME_DIR, 'orchestrator-roles.cjs'));
  const document = {
    flags: [
      { name: 'use-aicode-mendel', boolValue: true },
      { name: 'enable-inference-traffic-migration', boolValue: true },
      { name: 'enable-orchestrator-model-selection', boolValue: true },
      {
        name: 'orchestrator-model-roles',
        stringValue: JSON.stringify({ orchestrators: ['gemini-pro-orchestrator'], executors: ['gemini-pro'] }),
      },
    ],
  };
  const connections = [
    {
      id: '11111111-aaaa-bbbb-cccc-000000000001',
      source: 'cpa',
      model: 'gpt-5.4',
      baseUrl: 'http://127.0.0.1:8317/v1',
      effortOverride: ['high'],
    },
  ];
  const patched = await allowExternalRoles(document, connections, async () => ({
    agentModelSorts: [{ groups: [{ modelIds: ['claude-sonnet-4-high'] }] }],
    models: {
      'claude-sonnet-4-high': { model: 'MODEL_CLAUDE_SONNET_4', modelProvider: 'MODEL_PROVIDER_ANTHROPIC' },
    },
  }));
  const byName = Object.fromEntries(patched.flags.map((f) => [f.name, f]));
  assert.equal(byName['use-aicode-mendel'].boolValue, false);
  assert.equal(byName['enable-inference-traffic-migration'].boolValue, false);
  const roles = JSON.parse(byName['orchestrator-model-roles'].stringValue);
  assert.ok(roles.orchestrators.includes('ecpa-ext-11111111aaaa'));
  assert.ok(roles.executors.includes('ecpa-ext-11111111aaaa-high'));
  assert.ok(roles.orchestrators.includes('claude-sonnet-4'));
});

test('native-models supports orchestratorOnly, orchestratorContextTokens companions, and bare effortOverride', () => {
  const { SlotTable, injectCatalogue } = require(path.join(RUNTIME_DIR, 'native-models.cjs'));
  const table = new SlotTable(null);
  const catalogue = { models: {}, agentModelSorts: [{ displayName: 'Default', groups: [{ modelIds: [] }] }] };
  const result = injectCatalogue(
    catalogue,
    [
      {
        id: '11111111-aaaa-bbbb-cccc-000000000001',
        source: 'cpa',
        model: 'gpt-5.4',
        baseUrl: 'http://127.0.0.1:8317/v1',
        contextTokens: 512000,
        orchestratorContextTokens: 256000,
        orchestratorOnly: true,
        effortOverride: [],
        supportsImages: true,
      },
    ],
    table,
  );
  // Single bare variant + 1 orchestrator exec companion because 256K != 512K
  assert.equal(result.variants.size, 2);
  const mainEntry = result.variants.get('ecpa-ext-11111111aaaa');
  const execEntry = result.variants.get('ecpa-ext--exec-11111111aaaa');
  assert.ok(mainEntry);
  assert.ok(execEntry);
  assert.equal(mainEntry.effort, undefined);
  assert.equal(execEntry.contextTokens, 256000);
  // orchestratorOnly models must stay out of primary chat modelIds (placed in hidden trailing group)
  assert.deepEqual(result.catalogue.agentModelSorts[0].groups[0].modelIds, []);
  assert.deepEqual(
    result.catalogue.agentModelSorts[0].groups[1].modelIds,
    ['ecpa-ext-11111111aaaa', 'ecpa-ext--exec-11111111aaaa'],
  );
});

test('provider-wire accepts HTTPS, loopback, and LAN HTTP endpoints while rejecting public HTTP', () => {
  const { normalizeBaseUrl } = require(path.join(RUNTIME_DIR, 'provider-wire.cjs'));
  assert.equal(normalizeBaseUrl('https://api.openai.com/v1/'), 'https://api.openai.com/v1');
  assert.equal(normalizeBaseUrl('http://127.0.0.1:8317/v1/'), 'http://127.0.0.1:8317/v1');
  assert.equal(normalizeBaseUrl('http://192.168.100.230:8317/v1/'), 'http://192.168.100.230:8317/v1');
  assert.equal(normalizeBaseUrl('http://10.0.0.12:11434/v1'), 'http://10.0.0.12:11434/v1');
  assert.equal(normalizeBaseUrl('http://ollama:11434/v1'), 'http://ollama:11434/v1');
  assert.throws(() => normalizeBaseUrl('http://example.com/v1'));
});

test('mcp-sync parses JSONC, syncs one-way with backup, protects local edits, and restores in separate mode', () => {
  const { parseMcpConfig } = require(path.join(RUNTIME_DIR, 'mcp-json.cjs'));
  const { applyMcpMode } = require(path.join(RUNTIME_DIR, 'mcp-sync.cjs'));
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecpa-mcp-sync-'));
  const userData = path.join(tmpDir, 'profile');
  const origGemini = path.join(tmpDir, 'orig-gemini');
  const silentLog = { info() {}, warn() {}, error() {} };

  try {
    const parsed = parseMcpConfig('{\n  // comment\n  "mcpServers": { "a": { "command": "node", }, },\n}');
    assert.equal(parsed.mcpServers.a.command, 'node');

    fs.mkdirSync(path.join(origGemini, 'config'), { recursive: true });
    fs.writeFileSync(
      path.join(origGemini, 'config', 'mcp_config.json'),
      '{\n  /* global */\n  "mcpServers": { "globalTool": { "command": "npx", } }\n}\n',
    );
    fs.mkdirSync(path.join(userData, 'gemini', 'config'), { recursive: true });
    const targetFile = path.join(userData, 'gemini', 'config', 'mcp_config.json');
    fs.writeFileSync(targetFile, '{"mcpServers":{"localOnly":{"command":"python"}}}\n');

    // Sync backs up pre-existing local file and writes normalized global config
    const r1 = applyMcpMode(userData, origGemini, 'shared', { log: silentLog });
    assert.equal(r1.status, 'synced');
    assert.ok(fs.existsSync(`${targetFile}.ecpa-local`));
    assert.equal(JSON.parse(fs.readFileSync(targetFile, 'utf8')).mcpServers.globalTool.command, 'npx');

    // Local edit after sync protects file from being overwritten
    fs.writeFileSync(targetFile, '{"mcpServers":{"userEdited":{"command":"ruby"}}}\n');
    const r2 = applyMcpMode(userData, origGemini, 'shared', { log: silentLog });
    assert.equal(r2.status, 'skipped-local-edits');
    assert.equal(JSON.parse(fs.readFileSync(targetFile, 'utf8')).mcpServers.userEdited.command, 'ruby');

    // Switching to separate keeps local edits without clobbering
    const r3 = applyMcpMode(userData, origGemini, 'separate', { log: silentLog });
    assert.equal(r3.status, 'kept-local-edits');
    assert.equal(JSON.parse(fs.readFileSync(targetFile, 'utf8')).mcpServers.userEdited.command, 'ruby');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('history-projects merges missing projects with deduplicated display names', () => {
  const { mergeProjectsIntoOriginal } = require(path.join(RUNTIME_DIR, 'history-projects.cjs'));
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ecpa-projects-'));
  const copyProjects = path.join(tmpDir, 'copy');
  const origProjects = path.join(tmpDir, 'orig');
  try {
    fs.mkdirSync(copyProjects, { recursive: true });
    fs.mkdirSync(origProjects, { recursive: true });
    fs.writeFileSync(path.join(origProjects, 'p1.json'), JSON.stringify({ name: 'Main' }));
    fs.writeFileSync(path.join(copyProjects, 'p2.json'), JSON.stringify({ name: 'Main' }));

    const added = mergeProjectsIntoOriginal(copyProjects, origProjects);
    assert.equal(added.length, 1);
    const merged = JSON.parse(fs.readFileSync(path.join(origProjects, 'p2.json'), 'utf8'));
    assert.equal(merged.name, 'Main (2)');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
