import { describe, expect, test } from 'bun:test';
import { createBrowserMockRuntime } from '../src/mocks/browserMockRuntime';
import type { ModelPrice, UsagePriceRow, UsagePricing } from '../src/services/usage';
import { UsagePreferences } from '../src/services/usagePreferences';
import {
  canAddHiddenModels,
  createDefaultPriceView,
  createPriceDraft,
  DEFAULT_PRICE_VIEW,
  estimateBaseCost,
  isPriceDraftDirty,
  loadPriceView,
  manualPriceFor,
  PRICE_SORTS,
  PRICE_STATUS_FILTERS,
  PRICE_USAGE_FILTERS,
  PRICE_VIEW_STORAGE_KEY,
  resolveRowPricingMeta,
  savePriceView,
  sortPriceRows,
  summarizePriceList,
  validatePriceDraft,
  type PinnedRowReason,
  type PriceDraftInput,
  type PriceView,
} from '../src/services/usagePricingList';

const makePrice = (model: string, source: string, overrides: Partial<ModelPrice> = {}): ModelPrice => ({
  model,
  prompt: 1,
  completion: 2,
  cacheRead: 0.1,
  cacheCreation: 0,
  promptConfigured: true,
  completionConfigured: true,
  cacheReadConfigured: true,
  cacheCreationConfigured: false,
  source,
  sourceModelId: source === 'manual' ? '' : model,
  updatedAtMs: 0,
  ...overrides,
});

const makeRow = (
  model: string,
  requests: number,
  source?: string | null,
  overrides: Partial<UsagePriceRow> = {},
): UsagePriceRow => ({
  model,
  requests,
  pricedRequests: source ? requests : 0,
  price: source ? makePrice(model, source) : null,
  inputTokens: requests * 1_000,
  outputTokens: requests * 200,
  cacheReadTokens: 0,
  cacheCreationTokens: 0,
  totalTokens: requests * 1_200,
  estimatedCost: source ? requests * 0.01 : 0,
  ...overrides,
});

const withView = (patch: Partial<PriceView> = {}): PriceView => ({
  ...createDefaultPriceView(),
  ...patch,
  hidden: new Set(patch.hidden ?? []),
});

describe('usagePricingList metadata & classification', () => {
  test('classifies unpriced, partial, builtin, synced, direct manual, alias-manual, and shadowed manual rows', () => {
    const unpriced = makeRow('raw-unpriced', 4, null);
    expect(resolveRowPricingMeta(unpriced)).toMatchObject({
      effectiveKind: 'unpriced',
      manualEntry: null,
      syncedEntry: null,
      inheritedFromAlias: null,
      hasShadowedManual: false,
      pricedRequests: 0,
      unpricedRequests: 4,
      isUnusedBuiltin: false,
    });

    const partial = makeRow('partial-alias', 5, null, {
      pricedRequests: 2,
      price: makePrice('team-alias', 'manual'),
    });
    expect(resolveRowPricingMeta(partial)).toMatchObject({
      effectiveKind: 'partial',
      manualEntry: null,
      inheritedFromAlias: 'team-alias',
      hasShadowedManual: false,
      pricedRequests: 2,
      unpricedRequests: 3,
      isUnusedBuiltin: false,
    });

    const aliasManual = makeRow('full-alias', 3, null, {
      pricedRequests: 3,
      price: makePrice('team-alias', 'manual'),
    });
    expect(manualPriceFor(aliasManual)).toBeNull();
    expect(resolveRowPricingMeta(aliasManual)).toMatchObject({
      effectiveKind: 'alias-manual',
      manualEntry: null,
      inheritedFromAlias: 'team-alias',
      pricedRequests: 3,
      unpricedRequests: 0,
    });

    const directManual = makeRow('custom-direct', 0, 'manual');
    expect(manualPriceFor(directManual)).toEqual(directManual.price);
    expect(resolveRowPricingMeta(directManual)).toMatchObject({
      effectiveKind: 'manual',
      manualEntry: directManual.price,
      inheritedFromAlias: null,
      hasShadowedManual: false,
      isUnusedBuiltin: false,
    });

    const synced = makeRow('synced-model', 2, 'models.dev');
    expect(resolveRowPricingMeta(synced)).toMatchObject({
      effectiveKind: 'synced',
      manualEntry: null,
      syncedEntry: synced.price,
      hasShadowedManual: false,
      isUnusedBuiltin: false,
    });

    const unusedBuiltin = makeRow('unused-builtin', 0, 'builtin');
    expect(resolveRowPricingMeta(unusedBuiltin)).toMatchObject({
      effectiveKind: 'builtin',
      isUnusedBuiltin: true,
      hasShadowedManual: false,
    });

    const usedBuiltin = makeRow('used-builtin', 2, 'builtin');
    expect(resolveRowPricingMeta(usedBuiltin)).toMatchObject({
      effectiveKind: 'builtin',
      isUnusedBuiltin: false,
    });

    const shadowedUnused = makeRow('shadowed-builtin', 0, 'builtin', {
      manualPrice: makePrice('shadowed-builtin', 'manual', { prompt: 9 }),
    });
    expect(manualPriceFor(shadowedUnused)).toEqual(shadowedUnused.manualPrice);
    expect(resolveRowPricingMeta(shadowedUnused)).toMatchObject({
      effectiveKind: 'builtin',
      manualEntry: shadowedUnused.manualPrice,
      hasShadowedManual: true,
      isUnusedBuiltin: false,
    });

    // Missing pricedRequests falls back cleanly to price presence
    const legacyRow = { ...makeRow('legacy-row', 3, 'builtin'), pricedRequests: undefined };
    expect(resolveRowPricingMeta(legacyRow)).toMatchObject({
      effectiveKind: 'builtin',
      pricedRequests: 3,
      unpricedRequests: 0,
    });
  });
});

describe('usagePricingList orthogonal filtering, counts & empty states', () => {
  const sampleRows: UsagePriceRow[] = [
    makeRow('used-builtin', 10, 'builtin', { estimatedCost: 0.5, totalTokens: 50_000 }),
    makeRow('unused-builtin-1', 0, 'builtin'),
    makeRow('unused-builtin-2', 0, 'builtin'),
    makeRow('used-unpriced', 4, null, { totalTokens: 12_000 }),
    makeRow('used-partial', 6, null, {
      pricedRequests: 2,
      price: makePrice('alias-rate', 'manual'),
      estimatedCost: 0.08,
      totalTokens: 20_000,
    }),
    makeRow('used-manual', 3, 'manual', { estimatedCost: 0.3, totalTokens: 9_000 }),
    makeRow('unused-manual', 0, 'manual'),
    makeRow('used-synced', 8, 'models.dev', { estimatedCost: 0.4, totalTokens: 40_000 }),
    makeRow('unused-synced', 0, 'litellm-sync'),
    makeRow('shadowed-used', 2, 'builtin', {
      manualPrice: makePrice('shadowed-used', 'manual', { prompt: 7 }),
      estimatedCost: 0.12,
    }),
  ];

  test('supports full usage × status orthogonal matrix and unused built-in folding rules', () => {
    expect(PRICE_USAGE_FILTERS).toEqual(['all', 'used', 'unused']);
    expect(PRICE_STATUS_FILTERS).toEqual(['all', 'unpriced', 'priced', 'manual', 'synced', 'builtin']);
    expect(PRICE_SORTS).toEqual(['smart', 'cost', 'requests', 'tokens', 'name']);
    expect(DEFAULT_PRICE_VIEW.showUnusedBuiltin).toBe(false);

    // Default view: keeps used built-in models visible, suppresses only unused built-ins
    const def = summarizePriceList(sampleRows, createDefaultPriceView());
    const defNames = def.visibleRows.map((d) => d.row.model);
    expect(defNames).toContain('used-builtin');
    expect(defNames).toContain('shadowed-used');
    expect(defNames).not.toContain('unused-builtin-1');
    expect(defNames).not.toContain('unused-builtin-2');
    expect(def.unusedBuiltinTotalCount).toBe(2);
    expect(def.unusedBuiltinSuppressedCount).toBe(2);
    expect(def.canToggleUnusedBuiltin).toBe(true);
    expect(def.hasActiveFilters).toBe(false);
    expect(def.globalUnpricedUsedCount).toBe(2);
    expect(def.hiddenUnpricedUsedCount).toBe(0);
    expect(def.manualCount).toBe(3);
    expect(def.syncedCount).toBe(2);
    expect(def.builtinCount).toBe(4);

    // Cross-faceted counts: statusCounts.builtin ignores showUnusedBuiltin suppression
    expect(def.statusCounts).toEqual({
      all: 8,
      unpriced: 2,
      priced: 6,
      manual: 3,
      synced: 2,
      builtin: 4,
    });
    expect(def.usageCounts).toEqual({ all: 8, used: 6, unused: 2 });

    // Orthogonal combinations
    const usedUnpriced = summarizePriceList(sampleRows, withView({ usage: 'used', status: 'unpriced' }));
    expect(usedUnpriced.visibleRows.map((d) => d.row.model)).toEqual(['used-unpriced', 'used-partial']);
    expect(usedUnpriced.canToggleUnusedBuiltin).toBe(false);
    expect(usedUnpriced.hasActiveFilters).toBe(true);

    const usedManual = summarizePriceList(sampleRows, withView({ usage: 'used', status: 'manual' }));
    expect(usedManual.visibleRows.map((d) => d.row.model)).toEqual(['used-manual', 'shadowed-used']);

    const unusedManual = summarizePriceList(sampleRows, withView({ usage: 'unused', status: 'manual' }));
    expect(unusedManual.visibleRows.map((d) => d.row.model)).toEqual(['unused-manual']);

    const usedBuiltin = summarizePriceList(sampleRows, withView({ usage: 'used', status: 'builtin' }));
    expect(usedBuiltin.visibleRows.map((d) => d.row.model)).toEqual(['used-builtin', 'shadowed-used']);

    // status: 'builtin' bypasses showUnusedBuiltin suppression
    const allBuiltin = summarizePriceList(sampleRows, withView({ usage: 'all', status: 'builtin', showUnusedBuiltin: false }));
    expect(allBuiltin.visibleRows.map((d) => d.row.model)).toEqual([
      'used-builtin', 'shadowed-used', 'unused-builtin-1', 'unused-builtin-2',
    ]);
    expect(allBuiltin.unusedBuiltinSuppressedCount).toBe(0);
    expect(allBuiltin.canToggleUnusedBuiltin).toBe(false);
    expect(allBuiltin.usageCounts).toEqual({ all: 4, used: 2, unused: 2 });

    // status: 'synced' isolates synced rows
    const allSynced = summarizePriceList(sampleRows, withView({ status: 'synced' }));
    expect(allSynced.visibleRows.map((d) => d.row.model)).toEqual(['used-synced', 'unused-synced']);

    // showUnusedBuiltin: true reveals folded built-ins and keeps toggle available for re-folding
    const expanded = summarizePriceList(sampleRows, withView({ showUnusedBuiltin: true }));
    expect(expanded.visibleRows).toHaveLength(sampleRows.length);
    expect(expanded.unusedBuiltinSuppressedCount).toBe(0);
    expect(expanded.canToggleUnusedBuiltin).toBe(true);
    expect(expanded.usageCounts).toEqual({ all: 10, used: 6, unused: 4 });
    expect(expanded.statusCounts.all).toBe(10);
    expect(expanded.statusCounts.priced).toBe(8);
  });

  test('tracks hidden models, orphan hidden entries, and global unpriced warning across hidden/filtered views', () => {
    const view = withView({
      usage: 'used',
      status: 'priced',
      hidden: new Set(['used-unpriced', 'unused-manual', 'deleted-orphan-model']),
    });
    const active = summarizePriceList(sampleRows, view);
    expect(active.totalActiveRows).toBe(sampleRows.length - 2);
    expect(active.hiddenInRowsCount).toBe(2);
    expect(active.hiddenTotalCount).toBe(3);
    expect(active.hiddenOrphanCount).toBe(1);
    expect(active.globalUnpricedUsedCount).toBe(2);
    expect(active.hiddenUnpricedUsedCount).toBe(1);
    expect(active.visibleRows.some((d) => d.row.model === 'used-unpriced')).toBe(false);

    // Hidden mode bypasses usage/status/unused-builtin filters and only applies search
    const hiddenView = summarizePriceList(sampleRows, view, { showHidden: true });
    expect(hiddenView.visibleRows.map((d) => d.row.model)).toEqual(['used-unpriced', 'unused-manual']);
    expect(hiddenView.canToggleUnusedBuiltin).toBe(false);

    const hiddenSearch = summarizePriceList(sampleRows, view, { showHidden: true, search: 'MANUAL' });
    expect(hiddenSearch.visibleRows.map((d) => d.row.model)).toEqual(['unused-manual']);
  });

  test('produces exact PriceEmptyReason for every empty branch', () => {
    // 1. no-data
    expect(summarizePriceList([], createDefaultPriceView()).emptyReason).toEqual({ kind: 'no-data' });

    // 2. no-hidden (with orphanHiddenCount)
    expect(
      summarizePriceList(
        [makeRow('a', 1, 'builtin')],
        withView({ hidden: new Set(['ghost-1', 'ghost-2']) }),
        { showHidden: true },
      ).emptyReason,
    ).toEqual({ kind: 'no-hidden', orphanHiddenCount: 2 });

    // 3. hidden-search-no-match
    expect(
      summarizePriceList(
        [makeRow('hidden-alpha', 1, 'builtin')],
        withView({ hidden: new Set(['hidden-alpha']) }),
        { showHidden: true, search: '  beta  ' },
      ).emptyReason,
    ).toEqual({ kind: 'hidden-search-no-match', hiddenInRowsCount: 1, keyword: 'beta' });

    // 4. matches-in-unused-builtin (default folded catalog)
    expect(
      summarizePriceList(
        [makeRow('gpt-catalog-1', 0, 'builtin'), makeRow('gpt-catalog-2', 0, 'builtin')],
        createDefaultPriceView(),
      ).emptyReason,
    ).toEqual({ kind: 'matches-in-unused-builtin', count: 2 });

    // matches-in-unused-builtin when searching an unused built-in under usage: 'used'
    expect(
      summarizePriceList(
        [makeRow('used-alpha', 2, 'builtin'), makeRow('claude-unused', 0, 'builtin')],
        withView({ usage: 'used' }),
        { search: 'claude' },
      ).emptyReason,
    ).toEqual({ kind: 'matches-in-unused-builtin', count: 1 });

    // 5. matches-in-hidden (by search & by hidden unpriced under status: 'unpriced')
    expect(
      summarizePriceList(
        [makeRow('used-alpha', 2, 'builtin'), makeRow('secret-model', 1, 'manual')],
        withView({ hidden: new Set(['secret-model']) }),
        { search: 'secret' },
      ).emptyReason,
    ).toEqual({ kind: 'matches-in-hidden', count: 1 });

    expect(
      summarizePriceList(
        [makeRow('priced-a', 2, 'builtin'), makeRow('hidden-unpriced', 3, null)],
        withView({ status: 'unpriced', hidden: new Set(['hidden-unpriced']) }),
      ).emptyReason,
    ).toEqual({ kind: 'matches-in-hidden', count: 1 });

    // 6. all-priced (when no unpriced rows exist anywhere)
    expect(
      summarizePriceList(
        [makeRow('priced-a', 2, 'builtin'), makeRow('priced-b', 0, 'manual')],
        withView({ status: 'unpriced' }),
      ).emptyReason,
    ).toEqual({ kind: 'all-priced' });

    // 7. no-manual (when no manual rows exist anywhere)
    expect(
      summarizePriceList(
        [makeRow('priced-a', 2, 'builtin'), makeRow('synced-b', 1, 'models.dev')],
        withView({ status: 'manual' }),
      ).emptyReason,
    ).toEqual({ kind: 'no-manual' });

    // 8. matches-in-other-filters (e.g., unused manual exists while viewing used + manual)
    expect(
      summarizePriceList(
        [makeRow('priced-a', 2, 'builtin'), makeRow('unused-m', 0, 'manual')],
        withView({ usage: 'used', status: 'manual' }),
      ).emptyReason,
    ).toEqual({ kind: 'matches-in-other-filters', count: 1 });

    // 9. no-search-match
    expect(
      summarizePriceList(
        [makeRow('priced-a', 2, 'builtin')],
        createDefaultPriceView(),
        { search: '  nonexistent  ' },
      ).emptyReason,
    ).toEqual({ kind: 'no-search-match', keyword: 'nonexistent' });

    // 10. no-filter-match (no synced rows and only unused built-ins exist)
    expect(
      summarizePriceList(
        [makeRow('catalog-only', 0, 'builtin')],
        withView({ status: 'synced' }),
      ).emptyReason,
    ).toEqual({ kind: 'no-filter-match' });
  });
});

describe('usagePricingList sorting & pinning', () => {
  test('supports all 5 sort modes including smart buckets and natural name ordering', () => {
    const rows: UsagePriceRow[] = [
      makeRow('gpt-10', 0, 'builtin'),
      makeRow('gpt-2', 0, 'builtin'),
      makeRow('unused-manual', 0, 'manual'),
      makeRow('unused-unpriced', 0, null),
      makeRow('priced-low', 5, 'builtin', { estimatedCost: 0.9, totalTokens: 90_000 }),
      makeRow('priced-high', 10, 'builtin', { estimatedCost: 0.4, totalTokens: 30_000 }),
      makeRow('partial-small-gap', 10, null, { pricedRequests: 8, price: makePrice('a', 'manual'), estimatedCost: 0.2, totalTokens: 60_000 }),
      makeRow('partial-big-gap', 8, null, { pricedRequests: 2, price: makePrice('a', 'manual'), estimatedCost: 0.1, totalTokens: 40_000 }),
      makeRow('unpriced-many', 7, null, { totalTokens: 10_000 }),
      makeRow('unpriced-few', 2, null, { totalTokens: 5_000 }),
    ];

    expect(sortPriceRows(rows, 'smart').map((r) => r.model)).toEqual([
      'unpriced-many',
      'unpriced-few',
      'partial-big-gap',
      'partial-small-gap',
      'priced-high',
      'priced-low',
      'unused-unpriced',
      'unused-manual',
      'gpt-2',
      'gpt-10',
    ]);

    expect(sortPriceRows(rows, 'cost').slice(0, 4).map((r) => r.model)).toEqual([
      'priced-low', 'priced-high', 'partial-small-gap', 'partial-big-gap',
    ]);

    expect(sortPriceRows(rows, 'requests').slice(0, 4).map((r) => r.model)).toEqual([
      'priced-high', 'partial-small-gap', 'partial-big-gap', 'unpriced-many',
    ]);

    expect(sortPriceRows(rows, 'tokens').slice(0, 4).map((r) => r.model)).toEqual([
      'priced-low', 'partial-small-gap', 'partial-big-gap', 'priced-high',
    ]);

    expect(sortPriceRows([makeRow('Beta', 0, 'manual'), makeRow('gpt-10', 0, 'manual'), makeRow('alpha', 0, 'manual'), makeRow('gpt-2', 0, 'manual')], 'name').map((r) => r.model)).toEqual([
      'alpha', 'Beta', 'gpt-2', 'gpt-10',
    ]);
  });

  test('keeps pinned rows visible with outOfFilter when they leave the active filter', () => {
    const rows = [
      makeRow('just-saved', 5, 'manual'),
      makeRow('still-unpriced', 2, null),
      makeRow('created-unused', 0, 'manual'),
      makeRow('hidden-pinned', 0, 'manual'),
    ];
    const pinned = new Map<string, PinnedRowReason>([
      ['just-saved', 'saved'],
      ['still-unpriced', 'deleted'],
      ['created-unused', 'created'],
      ['hidden-pinned', 'saved'],
    ]);

    const summary = summarizePriceList(
      rows,
      withView({ usage: 'used', status: 'unpriced', hidden: new Set(['hidden-pinned']) }),
      { pinnedModels: pinned },
    );

    expect(summary.emptyReason).toBeNull();
    // Counts remain honest (pinned out-of-filter rows do not inflate counts)
    expect(summary.usageCounts.used).toBe(1);
    expect(summary.statusCounts.unpriced).toBe(1);

    const byModel = new Map(summary.visibleRows.map((d) => [d.row.model, d]));
    expect(byModel.get('still-unpriced')).toMatchObject({ outOfFilter: false, pinnedReason: 'deleted' });
    expect(byModel.get('just-saved')).toMatchObject({ outOfFilter: true, pinnedReason: 'saved' });
    expect(byModel.get('created-unused')).toMatchObject({ outOfFilter: true, pinnedReason: 'created' });
    expect(byModel.has('hidden-pinned')).toBe(false);
  });
});

describe('usagePricingList persistence, migration & 16 KiB reserve', () => {
  const createMemoryPreferences = () => {
    let saved: Record<string, string> = {};
    const preferences = new UsagePreferences(() => { throw new Error('No browser storage'); });
    const backend = {
      load: async () => ({ ...saved }),
      save: async (values: Record<string, string>) => { saved = { ...values }; },
    };
    return { preferences, backend, getSaved: () => saved, setSaved: (v: Record<string, string>) => { saved = v; } };
  };

  test('round-trips v2 PriceView and migrates all 6 legacy v1 payloads safely', async () => {
    const { preferences, backend, setSaved } = createMemoryPreferences();
    await preferences.initialize(backend);

    const v2: PriceView = {
      usage: 'used',
      status: 'unpriced',
      showUnusedBuiltin: true,
      sort: 'cost',
      hidden: new Set(['Alpha', 'Beta']),
    };
    expect(savePriceView(v2, preferences)).toBe(true);
    await preferences.flush();
    await preferences.initialize(backend);
    expect(loadPriceView(preferences)).toEqual(v2);

    const legacyCases: Array<[string, boolean, PriceView['usage'], PriceView['status'], boolean]> = [
      ['all', true, 'all', 'all', true],
      ['used', false, 'used', 'all', false],
      ['unused', true, 'unused', 'all', true],
      ['priced', false, 'all', 'priced', false],
      ['unpriced', true, 'all', 'unpriced', true],
      ['manual', false, 'all', 'manual', false],
    ];
    for (const [filter, showBuiltin, usage, status, showUnusedBuiltin] of legacyCases) {
      setSaved({ [PRICE_VIEW_STORAGE_KEY]: JSON.stringify({ filter, showBuiltin, hidden: ['m1', 123] }) });
      await preferences.initialize(backend);
      expect(loadPriceView(preferences)).toEqual({
        usage,
        status,
        showUnusedBuiltin,
        sort: 'smart',
        hidden: new Set(['m1']),
      });
    }

    // Corrupt payloads fall back cleanly
    for (const raw of ['not-json', '[]', '"str"', JSON.stringify({ v: 2, usage: 'bogus', status: 'nope', sort: 'bad', hidden: 'x' })]) {
      setSaved({ [PRICE_VIEW_STORAGE_KEY]: raw });
      await preferences.initialize(backend);
      expect(loadPriceView(preferences)).toEqual(createDefaultPriceView());
    }
  });

  test('reserves 1 KiB for metadata so filter/sort changes and unhides never fail near the 16 KiB cap', async () => {
    const { preferences, backend } = createMemoryPreferences();
    await preferences.initialize(backend);

    // Fill hidden to ~15,250 bytes (under 15,360 add cap)
    const names = Array.from({ length: 1_000 }, (_, i) => `model-${String(i).padStart(6, '0')}`);
    const base = withView({ hidden: new Set(names) });
    expect(savePriceView(base, preferences)).toBe(true);

    // Adding a batch that crosses the 15,360 reserve cap is rejected even though total < 16,384
    const extra = Array.from({ length: 20 }, (_, i) => `overflow-model-${String(i).padStart(4, '0')}`);
    expect(canAddHiddenModels(base, extra)).toBe(false);
    expect(savePriceView(withView({ hidden: new Set([...names, ...extra]) }), preferences)).toBe(false);

    // Hard > 16 KiB payload is also rejected
    expect(savePriceView(withView({ hidden: new Set(['模'.repeat(6_000)]) }), preferences)).toBe(false);

    // Changing usage/status/sort/showUnusedBuiltin WITHOUT expanding hidden succeeds
    const updatedFilters: PriceView = {
      usage: 'unused',
      status: 'unpriced',
      showUnusedBuiltin: true,
      sort: 'requests',
      hidden: new Set(names),
    };
    expect(savePriceView(updatedFilters, preferences)).toBe(true);

    // Unhiding from a legacy ~15,800-byte payload succeeds
    const legacyNearMax = Array.from({ length: 1_045 }, (_, i) => `model-${String(i).padStart(6, '0')}`);
    preferences.setItem(PRICE_VIEW_STORAGE_KEY, JSON.stringify({ filter: 'all', showBuiltin: true, hidden: legacyNearMax }));
    const shrunk = withView({ usage: 'used', status: 'unpriced', sort: 'requests', hidden: new Set(legacyNearMax.slice(1)) });
    expect(savePriceView(shrunk, preferences)).toBe(true);
    expect(loadPriceView(preferences).hidden.size).toBe(legacyNearMax.length - 1);
  });
});

describe('usagePricingList editor draft, validation & base cost preview', () => {
  test('createPriceDraft preserves unconfigured zero cache fields as blank and prefers manualPrice', () => {
    expect(createPriceDraft()).toEqual({
      model: '', prompt: '', completion: '', cacheRead: '', cacheCreation: '', isNew: true,
    });

    const unpricedRow = makeRow('new-used', 3, null);
    expect(createPriceDraft(unpricedRow)).toEqual({
      model: 'new-used', prompt: '', completion: '', cacheRead: '', cacheCreation: '', isNew: false,
    });

    const unconfiguredCache = makeRow('gpt-5', 2, 'builtin', {
      price: makePrice('gpt-5', 'builtin', {
        prompt: 1.25,
        completion: 10,
        cacheRead: 0,
        cacheReadConfigured: false,
        cacheCreation: 0,
        cacheCreationConfigured: true,
      }),
    });
    expect(createPriceDraft(unconfiguredCache)).toEqual({
      model: 'gpt-5', prompt: '1.25', completion: '10', cacheRead: '', cacheCreation: '0', isNew: false,
    });

    const shadowed = makeRow('gpt-5', 2, 'builtin', {
      manualPrice: makePrice('gpt-5', 'manual', {
        prompt: 4, completion: 12, cacheRead: 0.4, cacheReadConfigured: true, cacheCreation: 0, cacheCreationConfigured: false,
      }),
    });
    expect(createPriceDraft(shadowed)).toEqual({
      model: 'gpt-5', prompt: '4', completion: '12', cacheRead: '0.4', cacheCreation: '', isNew: false,
    });
  });

  test('isPriceDraftDirty and validatePriceDraft enforce required/numeric/duplicate rules', () => {
    const initial: PriceDraftInput = {
      model: 'gpt-5', prompt: '1.25', completion: '10', cacheRead: '', cacheCreation: '', isNew: false,
    };
    expect(isPriceDraftDirty({ ...initial, prompt: ' 1.25 ' }, initial)).toBe(false);
    expect(isPriceDraftDirty({ ...initial, prompt: '2.5' }, initial)).toBe(true);
    expect(isPriceDraftDirty({ ...initial, cacheRead: '0' }, initial)).toBe(true);

    const blankNew = validatePriceDraft(createPriceDraft(), ['gpt-5']);
    expect(blankNew.valid).toBe(false);
    expect(blankNew.errors).toEqual({ model: 'required', prompt: 'required', completion: 'required' });

    const duplicate = validatePriceDraft(
      { model: '  GPT-5  ', prompt: '1', completion: '2', cacheRead: '', cacheCreation: '', isNew: true },
      ['gpt-5'],
    );
    expect(duplicate).toEqual({
      valid: false,
      errors: { model: 'duplicate' },
      duplicateModel: 'gpt-5',
    });

    // Editing an existing model allows its own name
    const editOwn = validatePriceDraft(
      { model: 'gpt-5', prompt: '0', completion: '0', cacheRead: '', cacheCreation: '0.5', isNew: false },
      ['gpt-5'],
    );
    expect(editOwn).toEqual({
      valid: true,
      errors: {},
      parsed: { model: 'gpt-5', prompt: 0, completion: 0, cacheRead: null, cacheCreation: 0.5 },
    });

    const badNums = validatePriceDraft(
      { model: 'custom', prompt: '-1', completion: 'Infinity', cacheRead: 'NaN', cacheCreation: '-0.01', isNew: true },
      [],
    );
    expect(badNums.valid).toBe(false);
    expect(badNums.errors).toEqual({
      prompt: 'invalid',
      completion: 'invalid',
      cacheRead: 'invalid',
      cacheCreation: 'invalid',
    });
  });

  test('estimateBaseCost matches backend base formula subtracting cached input tokens', () => {
    const cost = estimateBaseCost(
      { inputTokens: 1_000_000, outputTokens: 500_000, cacheReadTokens: 200_000, cacheCreationTokens: 100_000 },
      { prompt: 2, completion: 10, cacheRead: 0.2, cacheCreation: 2.5 },
    );
    // (700k * 2 + 500k * 10 + 200k * 0.2 + 100k * 2.5) / 1e6 = 1.4 + 5 + 0.04 + 0.25 = 6.69
    expect(cost).toBeCloseTo(6.69, 9);

    // Clamps uncached input at 0 if cache counts exceed inputTokens
    expect(
      estimateBaseCost(
        { inputTokens: 100, outputTokens: 0, cacheReadTokens: 150, cacheCreationTokens: 0 },
        { prompt: 10, completion: 0, cacheRead: 1, cacheCreation: 0 },
      ),
    ).toBeCloseTo(0.00015, 9);
  });
});

describe('browser mock runtime pricing parity', () => {
  test('batch deletion leaves synced prices and all requests intact and rolls back on a stale selection', async () => {
    const runtime = createBrowserMockRuntime('running');
    const pricing = () => runtime.invoke('get_usage_pricing') as Promise<UsagePricing>;
    const before = await pricing();
    for (const model of ['custom-a', 'custom-b']) await runtime.invoke('save_usage_model_price', { price: { model } });
    await runtime.invoke('apply_usage_model_prices', { prices: [{ model: 'synced', source: 'models.dev' }] });
    await expect(runtime.invoke('delete_usage_manual_prices', { models: ['custom-a', 'synced'] })).rejects.toThrow();
    expect((await pricing()).rows.filter(manualPriceFor)).toHaveLength(2);
    await runtime.invoke('delete_usage_manual_prices', { models: ['custom-a', 'custom-b'] });
    const after = await pricing();
    expect(after.rows.filter(manualPriceFor)).toHaveLength(0);
    expect(after.rows.find((r) => r.model === 'synced')?.price?.source).toBe('models.dev');
    expect(after.totalRequests).toBe(before.totalRequests);
    expect(after.totalCost).toBe(before.totalCost);
  });

  test('respects query.model, bundled > manual precedence without flip-flop, *Configured flags, and deterministic sort', async () => {
    const runtime = createBrowserMockRuntime('running');

    // Includes both an unpriced used model (sorted first!) and unused built-in catalog models
    const initial = await runtime.invoke('get_usage_pricing') as UsagePricing;
    expect(initial.rows[0].price).toBeNull();
    expect(initial.rows[0].requests).toBeGreaterThan(0);
    expect(initial.rows[0].pricedRequests).toBe(0);
    expect(initial.rows.some((r) => resolveRowPricingMeta(r).isUnusedBuiltin)).toBe(true);

    // Filtering by query.model does not flood with unrelated catalog models
    const single = await runtime.invoke('get_usage_pricing', { query: { model: 'CLAUDE-OPUS-4-6' } }) as UsagePricing;
    expect(single.rows).toHaveLength(1);
    expect(single.rows[0].model).toBe('claude-opus-4-6');
    expect(single.rows[0].requests).toBe(0);

    // Saving a manual price for a built-in model keeps builtin active + manualPrice attached (both used and unused!)
    await runtime.invoke('save_usage_model_price', {
      price: {
        model: 'claude-opus-4-6',
        prompt: 9,
        completion: 29,
        cacheRead: 0,
        cacheCreation: 0,
        promptConfigured: true,
        completionConfigured: true,
        cacheReadConfigured: false,
        cacheCreationConfigured: false,
      },
    });
    const unusedShadowed = (await runtime.invoke('get_usage_pricing', { query: { model: 'claude-opus-4-6' } }) as UsagePricing).rows[0];
    expect(unusedShadowed.price?.source).toBe('builtin');
    expect(unusedShadowed.manualPrice?.source).toBe('manual');
    expect(unusedShadowed.manualPrice?.prompt).toBe(9);
    expect(unusedShadowed.manualPrice?.cacheReadConfigured).toBe(false);
    expect(unusedShadowed.manualPrice?.cacheCreationConfigured).toBe(false);

    // Case-insensitive upsert replaces cleanly without creating duplicate rows
    await runtime.invoke('save_usage_model_price', { price: { model: 'My-Custom', prompt: 1, completion: 2 } });
    await runtime.invoke('save_usage_model_price', { price: { model: 'MY-CUSTOM', prompt: 3, completion: 4 } });
    const afterUpsert = await runtime.invoke('get_usage_pricing') as UsagePricing;
    const customMatches = afterUpsert.rows.filter((r) => r.model.toLowerCase() === 'my-custom');
    expect(customMatches).toHaveLength(1);
    expect(customMatches[0].model).toBe('MY-CUSTOM');
    expect(customMatches[0].price?.prompt).toBe(3);
  });
});
