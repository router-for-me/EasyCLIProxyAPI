import type { ModelPrice, UsageAnalysis, UsageOverview, UsagePriceRow, UsagePricing, UsageQuery, UsageRecord } from '../services/usage';

const normalizeModelKey = (model: string) => model.trim().toLowerCase();

export function filterMockUsage(events: UsageRecord[], query: UsageQuery): UsageRecord[] {
  const modelFilter = query.model?.trim().toLowerCase();
  return events.filter((e) => {
    if (modelFilter && e.model.trim().toLowerCase() !== modelFilter && e.alias.trim().toLowerCase() !== modelFilter) return false;
    for (const k of ['provider', 'source', 'api_key_hash'] as const) if (query[k] && e[k] !== query[k]) return false;
    for (const k of ['failed', 'canceled'] as const) if (typeof query[k] === 'boolean' && e[k] !== query[k]) return false;
    if (query.upstream && query.upstream !== `auth:${e.auth_index}`) return false;
    const completion = query.quota_completion_window && query.upstream?.startsWith('auth:');
    const ts = Date.parse(e.timestamp) + (completion ? e.latency_ms : 0);
    return (!query.start || ts >= Date.parse(query.start)) && (!query.end || (completion ? ts < Date.parse(query.end) : ts <= Date.parse(query.end)));
  });
}

function resolveMockPricingCatalog(prices: ModelPrice[], bundledPrices?: ModelPrice[]) {
  const bundled = new Map<string, ModelPrice>();
  const auto = new Map<string, ModelPrice>();
  const manual = new Map<string, ModelPrice>();
  const catalog = new Map<string, ModelPrice>();

  const registerBundled = (price: ModelPrice) => {
    const key = normalizeModelKey(price.model);
    if (!key) return;
    bundled.set(key, price);
    catalog.set(key, price);
  };

  if (bundledPrices) {
    for (const price of bundledPrices) registerBundled(price);
  }
  for (const price of prices) {
    const key = normalizeModelKey(price.model);
    if (!key) continue;
    if (price.source === 'builtin') {
      registerBundled(price);
    } else if (price.source === 'manual') {
      manual.set(key, price);
      catalog.set(key, price);
    } else {
      auto.set(key, price);
      catalog.set(key, price);
    }
  }

  // Match backend precedence: synced/auto > bundled > manual (model then alias).
  const resolveEffective = (model: string, alias = ''): ModelPrice | null => {
    const modelKey = normalizeModelKey(model);
    if (modelKey) {
      const autoHit = auto.get(modelKey);
      if (autoHit) return autoHit;
      const bundledHit = bundled.get(modelKey);
      if (bundledHit) return bundledHit;
      const manualHit = manual.get(modelKey);
      if (manualHit) return manualHit;
    }
    const aliasKey = normalizeModelKey(alias);
    if (aliasKey) {
      const aliasManual = manual.get(aliasKey);
      if (aliasManual) return aliasManual;
    }
    return null;
  };

  return { manual, catalog, resolveEffective };
}

export function mockUsagePricing(
  events: UsageRecord[],
  prices: ModelPrice[],
  query?: UsageQuery,
  bundledPrices?: ModelPrice[],
): UsagePricing {
  const { manual, catalog, resolveEffective } = resolveMockPricingCatalog(prices, bundledPrices);
  const rows = new Map<string, UsagePriceRow>();
  let pricedRequests = 0;

  for (const { model, alias, tokens: t } of events) {
    const price = resolveEffective(model, alias);
    const row = rows.get(model) ?? {
      model, pricedRequests: 0, requests: 0, inputTokens: 0, outputTokens: 0,
      cacheReadTokens: 0, cacheCreationTokens: 0, totalTokens: 0, estimatedCost: 0, price: null,
    };
    row.requests += 1;
    row.inputTokens += t.input_tokens;
    row.outputTokens += t.output_tokens;
    row.cacheReadTokens += t.cache_read_tokens;
    row.cacheCreationTokens += t.cache_creation_tokens;
    row.totalTokens += t.total_tokens;
    if (price) {
      pricedRequests += 1;
      row.pricedRequests = (row.pricedRequests ?? 0) + 1;
      row.price = price;
      const input = Math.max(0, t.input_tokens - t.cache_read_tokens - t.cache_creation_tokens);
      row.estimatedCost += (
        input * price.prompt
        + t.output_tokens * price.completion
        + t.cache_read_tokens * price.cacheRead
        + t.cache_creation_tokens * price.cacheCreation
      ) / 1_000_000;
    }
    rows.set(model, row);
  }

  const modelFilter = query?.model?.trim().toLowerCase() ?? '';
  for (const entry of catalog.values()) {
    if (modelFilter && entry.model.trim().toLowerCase() !== modelFilter && !rows.has(entry.model)) continue;
    let row = rows.get(entry.model);
    if (!row) {
      const effective = resolveEffective(entry.model) ?? entry;
      row = {
        model: entry.model, pricedRequests: 0, price: effective, requests: 0,
        inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0,
        totalTokens: 0, estimatedCost: 0,
      };
      rows.set(entry.model, row);
    }
    const manualEntry = manual.get(normalizeModelKey(entry.model));
    if (manualEntry && !(row.price && row.price.source === 'manual' && row.price.model === manualEntry.model)) {
      row.manualPrice = manualEntry;
    }
  }

  const list = [...rows.values()].sort((l, r) =>
    Number(Boolean(l.price)) - Number(Boolean(r.price))
    || r.requests - l.requests
    || (l.model < r.model ? -1 : l.model > r.model ? 1 : 0),
  );
  return {
    rows: list,
    totalCost: list.reduce((s, r) => s + r.estimatedCost, 0),
    totalRequests: events.length,
    pricedRequests,
    savedPrices: catalog.size,
  };
}

export function mockUsageAnalysis(events: UsageRecord[]): UsageAnalysis {
  const group = (key: (e: UsageRecord) => string, label: (e: UsageRecord) => string) => {
    const map = new Map<string, { key: string; label: string; requests: number; failures: number; tokens: number; provider: string }>();
    for (const e of events) {
      const id = key(e);
      const row = map.get(id) ?? { key: id, label: label(e), requests: 0, failures: 0, tokens: 0, provider: e.provider };
      row.requests++;
      row.failures += Number(e.failed && !e.canceled);
      row.tokens += e.tokens.total_tokens;
      map.set(id, row);
    }
    return [...map.values()];
  };
  return {
    models: group((e) => e.model, (e) => e.model),
    providers: group((e) => e.provider, (e) => e.provider),
    sources: group((e) => e.source, (e) => e.source_display),
    apiKeys: group((e) => e.api_key_hash, (e) => e.api_key_remark || e.api_key_display),
    upstreams: group((e) => `auth:${e.auth_index}`, (e) => e.source_display),
  };
}

export function mockUsageOverview(
  events: UsageRecord[],
  prices: ModelPrice[],
  speedMode?: unknown,
  bundledPrices?: ModelPrice[],
): UsageOverview {
  const sum = (read: (e: UsageRecord) => number) => events.reduce((t, e) => t + read(e), 0);
  const successCount = events.filter((e) => !e.failed && !e.canceled).length;
  const completedCount = events.filter((e) => !e.canceled).length;
  const inputTokens = sum((e) => e.tokens.input_tokens);
  const cacheReadTokens = sum((e) => e.tokens.cache_read_tokens);
  const pad = (n: number) => String(n).padStart(2, '0');
  const timeline = new Map<string, UsageOverview['timeline'][number]>();
  for (const e of events) {
    const d = new Date(e.timestamp);
    const hour = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}-${pad(d.getHours())}`;
    const pt = timeline.get(hour) ?? { hour, requests: 0, success: 0, failure: 0, canceled: 0, tokens: 0, models: [] };
    pt.requests++;
    pt.success += Number(!e.failed && !e.canceled);
    pt.failure += Number(e.failed && !e.canceled);
    pt.canceled += Number(e.canceled);
    pt.tokens += e.tokens.total_tokens;
    const m = pt.models!.find((x) => x.key === e.model);
    if (m) { m.tokens += e.tokens.total_tokens; m.requests = (m.requests ?? 0) + 1; }
    else pt.models!.push({ key: e.model, label: e.model, tokens: e.tokens.total_tokens, requests: 1 });
    timeline.set(hour, pt);
  }
  const samples = events.filter((e) => !e.failed && !e.canceled && e.tokens.output_tokens > 0 && e.latency_ms > (speedMode === 'ttft' ? e.ttft_ms ?? e.latency_ms : 0));
  const seconds = samples.reduce((t, e) => t + (e.latency_ms - (speedMode === 'ttft' ? e.ttft_ms ?? 0 : 0)) / 1000, 0);
  const recent = events.filter((e) => Date.parse(e.timestamp) >= Date.now() - 60_000);
  const pricing = mockUsagePricing(events, prices, undefined, bundledPrices);
  return {
    totalRequests: events.length, successCount, failureCount: events.filter((e) => e.failed && !e.canceled).length,
    canceledCount: events.filter((e) => e.canceled).length, successRate: completedCount ? (successCount / completedCount) * 100 : 0,
    inputTokens, outputTokens: sum((e) => e.tokens.output_tokens), reasoningTokens: sum((e) => e.tokens.reasoning_tokens),
    cacheReadTokens, cacheCreationTokens: sum((e) => e.tokens.cache_creation_tokens), totalTokens: sum((e) => e.tokens.total_tokens),
    rpm: recent.length, tpm: recent.reduce((t, e) => t + e.tokens.total_tokens, 0),
    tps: seconds ? samples.reduce((t, e) => t + e.tokens.output_tokens, 0) / seconds : 0, tpsSampleCount: samples.length,
    averageLatencyMs: events.length ? sum((e) => e.latency_ms) / events.length : 0,
    cacheHitRate: inputTokens ? cacheReadTokens / inputTokens : 0, estimatedCost: pricing.totalCost, pricedRequests: pricing.pricedRequests,
    timeline: [...timeline.values()].sort((a, b) => a.hour.localeCompare(b.hour)),
  };
}
