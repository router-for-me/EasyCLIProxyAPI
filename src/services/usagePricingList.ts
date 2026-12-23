import type { ModelPrice, UsagePriceRow } from './usage';
import { usagePreferences, type UsagePreferences } from './usagePreferences';

export const PRICE_VIEW_STORAGE_KEY = 'cpa-gui.usage-pricing-list.v1';

const PRICE_VIEW_MAX_BYTES = 16_384;
const PRICE_VIEW_METADATA_RESERVE_BYTES = 1_024;
const PRICE_VIEW_HIDDEN_ADD_CAP_BYTES = PRICE_VIEW_MAX_BYTES - PRICE_VIEW_METADATA_RESERVE_BYTES;

export const PRICE_USAGE_FILTERS = ['all', 'used', 'unused'] as const;
export type PriceUsageFilter = typeof PRICE_USAGE_FILTERS[number];

export const PRICE_STATUS_FILTERS = ['all', 'unpriced', 'priced', 'manual', 'synced', 'builtin'] as const;
export type PriceStatusFilter = typeof PRICE_STATUS_FILTERS[number];

export const PRICE_SORTS = ['smart', 'cost', 'requests', 'tokens', 'name'] as const;
export type PriceSort = typeof PRICE_SORTS[number];

export type PriceView = {
  usage: PriceUsageFilter;
  status: PriceStatusFilter;
  showUnusedBuiltin: boolean;
  sort: PriceSort;
  hidden: Set<string>;
};

export const DEFAULT_PRICE_VIEW: PriceView = {
  usage: 'all',
  status: 'all',
  showUnusedBuiltin: false,
  sort: 'smart',
  hidden: new Set<string>(),
};

export type PriceEffectiveKind = 'unpriced' | 'partial' | 'builtin' | 'synced' | 'manual' | 'alias-manual';

export type RowPricingMeta = {
  effectiveKind: PriceEffectiveKind;
  manualEntry: ModelPrice | null;
  syncedEntry: ModelPrice | null;
  inheritedFromAlias: string | null;
  hasShadowedManual: boolean;
  pricedRequests: number;
  unpricedRequests: number;
  isUnusedBuiltin: boolean;
};

export type PinnedRowReason = 'saved' | 'deleted' | 'created';

export type DisplayedPriceRow = {
  row: UsagePriceRow;
  meta: RowPricingMeta;
  outOfFilter: boolean;
  pinnedReason: PinnedRowReason | null;
};

export type PriceEmptyReason =
  | { kind: 'no-data' }
  | { kind: 'no-hidden'; orphanHiddenCount: number }
  | { kind: 'hidden-search-no-match'; hiddenInRowsCount: number; keyword: string }
  | { kind: 'matches-in-hidden'; count: number }
  | { kind: 'matches-in-unused-builtin'; count: number }
  | { kind: 'matches-in-other-filters'; count: number }
  | { kind: 'all-priced' }
  | { kind: 'no-manual' }
  | { kind: 'no-search-match'; keyword: string }
  | { kind: 'no-filter-match' };

export type PriceListSummary = {
  visibleRows: DisplayedPriceRow[];
  usageCounts: Record<PriceUsageFilter, number>;
  statusCounts: Record<PriceStatusFilter, number>;
  totalActiveRows: number;
  unusedBuiltinSuppressedCount: number;
  unusedBuiltinTotalCount: number;
  canToggleUnusedBuiltin: boolean;
  hiddenInRowsCount: number;
  hiddenTotalCount: number;
  hiddenOrphanCount: number;
  globalUnpricedUsedCount: number;
  hiddenUnpricedUsedCount: number;
  manualCount: number;
  syncedCount: number;
  builtinCount: number;
  hasActiveFilters: boolean;
  emptyReason: PriceEmptyReason | null;
};

export type SummarizePriceListOptions = {
  search?: string;
  showHidden?: boolean;
  pinnedModels?: ReadonlyMap<string, PinnedRowReason>;
};

export type SavePriceViewOptions = {
  expandingHidden?: boolean;
};

export type PriceDraftInput = {
  model: string;
  prompt: string;
  completion: string;
  cacheRead: string;
  cacheCreation: string;
  isNew: boolean;
};

export type PriceDraftField = 'model' | 'prompt' | 'completion' | 'cacheRead' | 'cacheCreation';
export type PriceDraftFieldError = 'required' | 'invalid' | 'duplicate';
export type PriceDraftErrors = Partial<Record<PriceDraftField, PriceDraftFieldError>>;

export type ParsedPriceDraft = {
  model: string;
  prompt: number;
  completion: number;
  cacheRead: number | null;
  cacheCreation: number | null;
};

export type PriceDraftValidation = {
  valid: boolean;
  errors: PriceDraftErrors;
  duplicateModel?: string;
  parsed?: ParsedPriceDraft;
};

const utf8Encoder = new TextEncoder();
const nameCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

const isPriceUsageFilter = (value: unknown): value is PriceUsageFilter =>
  typeof value === 'string' && (PRICE_USAGE_FILTERS as readonly string[]).includes(value);

const isPriceStatusFilter = (value: unknown): value is PriceStatusFilter =>
  typeof value === 'string' && (PRICE_STATUS_FILTERS as readonly string[]).includes(value);

const isPriceSort = (value: unknown): value is PriceSort =>
  typeof value === 'string' && (PRICE_SORTS as readonly string[]).includes(value);

const compareModelNames = (a: string, b: string) =>
  nameCollator.compare(a, b) || (a < b ? -1 : a > b ? 1 : 0);

const utf8ByteLength = (value: string) => utf8Encoder.encode(value).length;

export function createDefaultPriceView(): PriceView {
  return {
    usage: DEFAULT_PRICE_VIEW.usage,
    status: DEFAULT_PRICE_VIEW.status,
    showUnusedBuiltin: DEFAULT_PRICE_VIEW.showUnusedBuiltin,
    sort: DEFAULT_PRICE_VIEW.sort,
    hidden: new Set<string>(),
  };
}

function serializePriceView(view: PriceView): string {
  return JSON.stringify({
    v: 2,
    usage: view.usage,
    status: view.status,
    showUnusedBuiltin: view.showUnusedBuiltin,
    sort: view.sort,
    hidden: [...view.hidden],
  });
}

function migrateLegacyFilter(filter: unknown): { usage: PriceUsageFilter; status: PriceStatusFilter } {
  switch (filter) {
    case 'used': return { usage: 'used', status: 'all' };
    case 'unused': return { usage: 'unused', status: 'all' };
    case 'priced': return { usage: 'all', status: 'priced' };
    case 'unpriced': return { usage: 'all', status: 'unpriced' };
    case 'manual': return { usage: 'all', status: 'manual' };
    case 'all':
    default:
      return { usage: 'all', status: 'all' };
  }
}

export function loadPriceView(preferences: Pick<UsagePreferences, 'getItem'> = usagePreferences): PriceView {
  try {
    const raw = preferences.getItem(PRICE_VIEW_STORAGE_KEY);
    if (!raw) return createDefaultPriceView();
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return createDefaultPriceView();
    const data = parsed as Record<string, unknown>;
    const hidden = new Set(
      Array.isArray(data.hidden) ? data.hidden.filter((model: unknown): model is string => typeof model === 'string') : [],
    );

    if (
      data.v === 2
      || 'usage' in data
      || 'status' in data
      || 'showUnusedBuiltin' in data
      || 'sort' in data
    ) {
      return {
        usage: isPriceUsageFilter(data.usage) ? data.usage : 'all',
        status: isPriceStatusFilter(data.status) ? data.status : 'all',
        showUnusedBuiltin: data.showUnusedBuiltin === true,
        sort: isPriceSort(data.sort) ? data.sort : 'smart',
        hidden,
      };
    }

    if ('filter' in data || 'showBuiltin' in data) {
      const migrated = migrateLegacyFilter(data.filter);
      return {
        usage: migrated.usage,
        status: migrated.status,
        showUnusedBuiltin: typeof data.showBuiltin === 'boolean' ? data.showBuiltin : false,
        sort: 'smart',
        hidden,
      };
    }

    return { ...createDefaultPriceView(), hidden };
  } catch {
    return createDefaultPriceView();
  }
}

export function canAddHiddenModels(view: PriceView, modelsToAdd: Iterable<string>): boolean {
  const hidden = new Set(view.hidden);
  let added = false;
  for (const model of modelsToAdd) {
    if (!hidden.has(model)) {
      hidden.add(model);
      added = true;
    }
  }
  const bytes = utf8ByteLength(serializePriceView({ ...view, hidden }));
  return added ? bytes <= PRICE_VIEW_HIDDEN_ADD_CAP_BYTES : bytes <= PRICE_VIEW_MAX_BYTES;
}

export function savePriceView(
  view: PriceView,
  preferences: Pick<UsagePreferences, 'getItem' | 'setItem'> = usagePreferences,
  options?: SavePriceViewOptions,
): boolean {
  const value = serializePriceView(view);
  const bytes = utf8ByteLength(value);
  if (bytes > PRICE_VIEW_MAX_BYTES) return false;
  const previous = loadPriceView(preferences);
  const hiddenExpanded = options?.expandingHidden ?? (
    view.hidden.size > previous.hidden.size
    || [...view.hidden].some((model) => !previous.hidden.has(model))
  );
  if (hiddenExpanded && bytes > PRICE_VIEW_HIDDEN_ADD_CAP_BYTES) return false;
  preferences.setItem(PRICE_VIEW_STORAGE_KEY, value);
  return true;
}

// A request may use a rate stored under an alias. Only manage the exact saved entry.
export const manualPriceFor = (row: UsagePriceRow): ModelPrice | null =>
  row.manualPrice ?? (row.price?.source === 'manual' && row.price.model === row.model ? row.price : null);

export function resolveRowPricingMeta(row: UsagePriceRow): RowPricingMeta {
  const pricedRequests = typeof row.pricedRequests === 'number' && Number.isFinite(row.pricedRequests)
    ? Math.max(0, Math.min(row.requests, row.pricedRequests))
    : (row.price ? row.requests : 0);
  const unpricedRequests = Math.max(0, row.requests - pricedRequests);
  const manualEntry = manualPriceFor(row);
  const syncedEntry = row.price && row.price.source !== 'builtin' && row.price.source !== 'manual' ? row.price : null;
  const inheritedFromAlias = row.price?.source === 'manual' && row.price.model !== row.model ? row.price.model : null;

  let effectiveKind: PriceEffectiveKind;
  if (row.requests > 0 && pricedRequests > 0 && pricedRequests < row.requests) {
    effectiveKind = 'partial';
  } else if (!row.price) {
    effectiveKind = 'unpriced';
  } else if (row.price.source === 'builtin') {
    effectiveKind = 'builtin';
  } else if (row.price.source === 'manual') {
    effectiveKind = inheritedFromAlias ? 'alias-manual' : 'manual';
  } else {
    effectiveKind = 'synced';
  }

  const hasShadowedManual = Boolean(manualEntry && row.price && row.price.source === 'builtin');
  const isUnusedBuiltin = row.requests === 0 && row.price?.source === 'builtin' && !manualEntry;

  return {
    effectiveKind,
    manualEntry,
    syncedEntry,
    inheritedFromAlias,
    hasShadowedManual,
    pricedRequests,
    unpricedRequests,
    isUnusedBuiltin,
  };
}

type PricedItem = { row: UsagePriceRow; meta: RowPricingMeta };

function smartSortBucket({ row, meta }: PricedItem): number {
  if (row.requests > 0) {
    if (meta.effectiveKind === 'unpriced') return 0;
    if (meta.effectiveKind === 'partial') return 1;
    return 2;
  }
  if (meta.effectiveKind === 'unpriced') return 3;
  if (meta.isUnusedBuiltin) return 5;
  return 4;
}

function comparePriceItems(a: PricedItem, b: PricedItem, sort: PriceSort): number {
  switch (sort) {
    case 'smart': {
      const bucketDiff = smartSortBucket(a) - smartSortBucket(b);
      if (bucketDiff !== 0) return bucketDiff;
      const bucket = smartSortBucket(a);
      if (bucket === 1) {
        return (
          b.meta.unpricedRequests - a.meta.unpricedRequests
          || b.row.requests - a.row.requests
          || b.row.estimatedCost - a.row.estimatedCost
          || compareModelNames(a.row.model, b.row.model)
        );
      }
      if (bucket <= 2) {
        return (
          b.row.requests - a.row.requests
          || b.row.estimatedCost - a.row.estimatedCost
          || compareModelNames(a.row.model, b.row.model)
        );
      }
      return compareModelNames(a.row.model, b.row.model);
    }
    case 'cost':
      return (
        b.row.estimatedCost - a.row.estimatedCost
        || b.row.requests - a.row.requests
        || compareModelNames(a.row.model, b.row.model)
      );
    case 'requests':
      return (
        b.row.requests - a.row.requests
        || b.row.estimatedCost - a.row.estimatedCost
        || compareModelNames(a.row.model, b.row.model)
      );
    case 'tokens':
      return (
        b.row.totalTokens - a.row.totalTokens
        || b.row.requests - a.row.requests
        || compareModelNames(a.row.model, b.row.model)
      );
    case 'name':
      return compareModelNames(a.row.model, b.row.model);
  }
}

export function sortPriceRows(rows: readonly UsagePriceRow[], sort: PriceSort): UsagePriceRow[] {
  return rows
    .map((row) => ({ row, meta: resolveRowPricingMeta(row) }))
    .sort((a, b) => comparePriceItems(a, b, sort))
    .map((item) => item.row);
}

const matchesSearch = (row: UsagePriceRow, keyword: string) =>
  !keyword || row.model.toLowerCase().includes(keyword);

const matchesUsage = (row: UsagePriceRow, usage: PriceUsageFilter) => {
  switch (usage) {
    case 'all': return true;
    case 'used': return row.requests > 0;
    case 'unused': return row.requests === 0;
  }
};

const matchesStatus = (row: UsagePriceRow, meta: RowPricingMeta, status: PriceStatusFilter) => {
  switch (status) {
    case 'all': return true;
    case 'unpriced': return meta.effectiveKind === 'unpriced' || meta.effectiveKind === 'partial';
    case 'priced': return Boolean(row.price) && meta.effectiveKind !== 'partial';
    case 'manual': return Boolean(meta.manualEntry);
    case 'synced': return meta.effectiveKind === 'synced';
    case 'builtin': return meta.effectiveKind === 'builtin';
  }
};

const isSuppressedByUnusedBuiltin = (meta: RowPricingMeta, showUnusedBuiltin: boolean, status: PriceStatusFilter) =>
  !showUnusedBuiltin && status !== 'builtin' && meta.isUnusedBuiltin;

export function summarizePriceList(
  rows: readonly UsagePriceRow[],
  view: PriceView,
  options: SummarizePriceListOptions = {},
): PriceListSummary {
  const trimmedSearch = (options.search ?? '').trim();
  const keyword = trimmedSearch.toLowerCase();
  const showHidden = options.showHidden === true;
  const pinnedModels = options.pinnedModels;

  const items: PricedItem[] = rows.map((row) => ({ row, meta: resolveRowPricingMeta(row) }));
  const activeItems: PricedItem[] = [];
  const hiddenItems: PricedItem[] = [];

  let globalUnpricedUsedCount = 0;
  let hiddenUnpricedUsedCount = 0;
  let manualCount = 0;
  let syncedCount = 0;
  let builtinCount = 0;

  for (const item of items) {
    const isHidden = view.hidden.has(item.row.model);
    if (isHidden) hiddenItems.push(item);
    else activeItems.push(item);

    const isUnpricedUsed = item.row.requests > 0
      && (item.meta.effectiveKind === 'unpriced' || item.meta.effectiveKind === 'partial');
    if (isUnpricedUsed) {
      globalUnpricedUsedCount += 1;
      if (isHidden) hiddenUnpricedUsedCount += 1;
    }
    if (item.meta.manualEntry) manualCount += 1;
    if (item.meta.effectiveKind === 'synced') syncedCount += 1;
    if (item.meta.effectiveKind === 'builtin') builtinCount += 1;
  }

  const activeSearchItems = activeItems.filter(({ row }) => matchesSearch(row, keyword));
  const unusedBuiltinTotalCount = activeSearchItems.filter(({ meta }) => meta.isUnusedBuiltin).length;
  const unusedBuiltinSuppressedCount = !view.showUnusedBuiltin && view.status !== 'builtin'
    ? activeSearchItems.filter(
      ({ row, meta }) => meta.isUnusedBuiltin && matchesUsage(row, view.usage) && matchesStatus(row, meta, view.status),
    ).length
    : 0;

  const usageCounts: Record<PriceUsageFilter, number> = { all: 0, used: 0, unused: 0 };
  for (const { row, meta } of activeSearchItems) {
    if (!matchesStatus(row, meta, view.status)) continue;
    if (isSuppressedByUnusedBuiltin(meta, view.showUnusedBuiltin, view.status)) continue;
    usageCounts.all += 1;
    if (row.requests > 0) usageCounts.used += 1;
    else usageCounts.unused += 1;
  }

  const statusCounts: Record<PriceStatusFilter, number> = {
    all: 0, unpriced: 0, priced: 0, manual: 0, synced: 0, builtin: 0,
  };
  for (const { row, meta } of activeSearchItems) {
    if (!matchesUsage(row, view.usage)) continue;
    const suppressedForGeneral = !view.showUnusedBuiltin && meta.isUnusedBuiltin;
    if (!suppressedForGeneral) {
      statusCounts.all += 1;
      if (matchesStatus(row, meta, 'priced')) statusCounts.priced += 1;
    }
    if (matchesStatus(row, meta, 'unpriced')) statusCounts.unpriced += 1;
    if (matchesStatus(row, meta, 'manual')) statusCounts.manual += 1;
    if (matchesStatus(row, meta, 'synced')) statusCounts.synced += 1;
    if (matchesStatus(row, meta, 'builtin')) statusCounts.builtin += 1;
  }

  const visibleRows: DisplayedPriceRow[] = [];
  if (showHidden) {
    for (const { row, meta } of hiddenItems) {
      if (!matchesSearch(row, keyword)) continue;
      visibleRows.push({ row, meta, outOfFilter: false, pinnedReason: null });
    }
  } else {
    for (const { row, meta } of activeItems) {
      const passesFilters = matchesSearch(row, keyword)
        && matchesUsage(row, view.usage)
        && matchesStatus(row, meta, view.status)
        && !isSuppressedByUnusedBuiltin(meta, view.showUnusedBuiltin, view.status);
      const pinnedReason = pinnedModels?.get(row.model) ?? null;
      if (passesFilters) {
        visibleRows.push({ row, meta, outOfFilter: false, pinnedReason });
      } else if (pinnedReason !== null) {
        visibleRows.push({ row, meta, outOfFilter: true, pinnedReason });
      }
    }
  }
  visibleRows.sort((a, b) => comparePriceItems(a, b, view.sort));

  const hiddenInRowsCount = hiddenItems.length;
  const hiddenTotalCount = view.hidden.size;
  const hiddenOrphanCount = Math.max(0, hiddenTotalCount - hiddenInRowsCount);
  const canToggleUnusedBuiltin = !showHidden
    && view.usage !== 'used'
    && (view.status === 'all' || view.status === 'priced')
    && unusedBuiltinTotalCount > 0;
  const hasActiveFilters = view.usage !== 'all'
    || view.status !== 'all'
    || view.sort !== 'smart'
    || trimmedSearch.length > 0;

  let emptyReason: PriceEmptyReason | null = null;
  if (visibleRows.length === 0) {
    if (showHidden) {
      emptyReason = hiddenInRowsCount === 0
        ? { kind: 'no-hidden', orphanHiddenCount: hiddenOrphanCount }
        : { kind: 'hidden-search-no-match', hiddenInRowsCount, keyword: trimmedSearch };
    } else if (rows.length === 0) {
      emptyReason = { kind: 'no-data' };
    } else {
      const hiddenMatchingCurrent = hiddenItems.filter(
        ({ row, meta }) => matchesSearch(row, keyword) && matchesUsage(row, view.usage) && matchesStatus(row, meta, view.status),
      ).length;
      const hiddenMatchingSearch = keyword
        ? hiddenItems.filter(({ row }) => matchesSearch(row, keyword)).length
        : hiddenMatchingCurrent;
      const otherFilterMatches = (view.usage !== 'all' || view.status !== 'all')
        ? activeSearchItems.filter(({ meta }) => view.showUnusedBuiltin || !meta.isUnusedBuiltin).length
        : 0;

      if (!keyword && view.status === 'unpriced') {
        const anyActiveUnpriced = activeItems.filter(({ row, meta }) => matchesStatus(row, meta, 'unpriced')).length;
        const anyHiddenUnpriced = hiddenItems.filter(({ row, meta }) => matchesStatus(row, meta, 'unpriced')).length;
        if (hiddenMatchingCurrent > 0) {
          emptyReason = { kind: 'matches-in-hidden', count: hiddenMatchingCurrent };
        } else if (anyActiveUnpriced > 0) {
          emptyReason = { kind: 'matches-in-other-filters', count: anyActiveUnpriced };
        } else if (anyHiddenUnpriced > 0) {
          emptyReason = { kind: 'matches-in-hidden', count: anyHiddenUnpriced };
        } else {
          emptyReason = { kind: 'all-priced' };
        }
      } else if (!keyword && view.status === 'manual') {
        const anyActiveManual = activeItems.filter(({ row, meta }) => matchesStatus(row, meta, 'manual')).length;
        const anyHiddenManual = hiddenItems.filter(({ row, meta }) => matchesStatus(row, meta, 'manual')).length;
        if (hiddenMatchingCurrent > 0) {
          emptyReason = { kind: 'matches-in-hidden', count: hiddenMatchingCurrent };
        } else if (anyActiveManual > 0) {
          emptyReason = { kind: 'matches-in-other-filters', count: anyActiveManual };
        } else if (anyHiddenManual > 0) {
          emptyReason = { kind: 'matches-in-hidden', count: anyHiddenManual };
        } else {
          emptyReason = { kind: 'no-manual' };
        }
      } else if (unusedBuiltinSuppressedCount > 0) {
        emptyReason = { kind: 'matches-in-unused-builtin', count: unusedBuiltinSuppressedCount };
      } else if (hiddenMatchingSearch > 0) {
        emptyReason = { kind: 'matches-in-hidden', count: hiddenMatchingSearch };
      } else if (otherFilterMatches > 0) {
        emptyReason = { kind: 'matches-in-other-filters', count: otherFilterMatches };
      } else if (!view.showUnusedBuiltin && unusedBuiltinTotalCount > 0 && (Boolean(keyword) || view.status === 'all' || view.status === 'priced')) {
        emptyReason = { kind: 'matches-in-unused-builtin', count: unusedBuiltinTotalCount };
      } else if (keyword) {
        emptyReason = { kind: 'no-search-match', keyword: trimmedSearch };
      } else {
        emptyReason = { kind: 'no-filter-match' };
      }
    }
  }

  return {
    visibleRows,
    usageCounts,
    statusCounts,
    totalActiveRows: activeItems.length,
    unusedBuiltinSuppressedCount,
    unusedBuiltinTotalCount,
    canToggleUnusedBuiltin,
    hiddenInRowsCount,
    hiddenTotalCount,
    hiddenOrphanCount,
    globalUnpricedUsedCount,
    hiddenUnpricedUsedCount,
    manualCount,
    syncedCount,
    builtinCount,
    hasActiveFilters,
    emptyReason,
  };
}

export function createPriceDraft(row?: UsagePriceRow): PriceDraftInput {
  if (!row) {
    return { model: '', prompt: '', completion: '', cacheRead: '', cacheCreation: '', isNew: true };
  }
  const price = manualPriceFor(row) ?? row.price;
  if (!price) {
    return { model: row.model, prompt: '', completion: '', cacheRead: '', cacheCreation: '', isNew: false };
  }
  return {
    model: row.model,
    prompt: String(price.prompt),
    completion: String(price.completion),
    cacheRead: !price.cacheReadConfigured && price.cacheRead === 0 ? '' : String(price.cacheRead),
    cacheCreation: !price.cacheCreationConfigured && price.cacheCreation === 0 ? '' : String(price.cacheCreation),
    isNew: false,
  };
}

export function isPriceDraftDirty(draft: PriceDraftInput, initial: PriceDraftInput): boolean {
  return (
    draft.model.trim() !== initial.model.trim()
    || draft.prompt.trim() !== initial.prompt.trim()
    || draft.completion.trim() !== initial.completion.trim()
    || draft.cacheRead.trim() !== initial.cacheRead.trim()
    || draft.cacheCreation.trim() !== initial.cacheCreation.trim()
  );
}

const normalizeZero = (value: number) => (value === 0 ? 0 : value);

export function validatePriceDraft(
  draft: PriceDraftInput,
  existingModels: readonly string[],
): PriceDraftValidation {
  const errors: PriceDraftErrors = {};
  const model = draft.model.trim();
  let duplicateModel: string | undefined;

  if (!model) {
    errors.model = 'required';
  } else if (draft.isNew) {
    const normalized = model.toLowerCase();
    const duplicate = existingModels.find((entry) => entry.trim().toLowerCase() === normalized);
    if (duplicate !== undefined) {
      errors.model = 'duplicate';
      duplicateModel = duplicate;
    }
  }

  let prompt = 0;
  const promptRaw = draft.prompt.trim();
  if (!promptRaw) {
    errors.prompt = 'required';
  } else {
    const value = Number(promptRaw);
    if (!Number.isFinite(value) || value < 0) errors.prompt = 'invalid';
    else prompt = normalizeZero(value);
  }

  let completion = 0;
  const completionRaw = draft.completion.trim();
  if (!completionRaw) {
    errors.completion = 'required';
  } else {
    const value = Number(completionRaw);
    if (!Number.isFinite(value) || value < 0) errors.completion = 'invalid';
    else completion = normalizeZero(value);
  }

  let cacheRead: number | null = null;
  const cacheReadRaw = draft.cacheRead.trim();
  if (cacheReadRaw) {
    const value = Number(cacheReadRaw);
    if (!Number.isFinite(value) || value < 0) errors.cacheRead = 'invalid';
    else cacheRead = normalizeZero(value);
  }

  let cacheCreation: number | null = null;
  const cacheCreationRaw = draft.cacheCreation.trim();
  if (cacheCreationRaw) {
    const value = Number(cacheCreationRaw);
    if (!Number.isFinite(value) || value < 0) errors.cacheCreation = 'invalid';
    else cacheCreation = normalizeZero(value);
  }

  const valid = Object.keys(errors).length === 0;
  if (!valid) {
    return duplicateModel !== undefined ? { valid: false, errors, duplicateModel } : { valid: false, errors };
  }
  return {
    valid: true,
    errors,
    parsed: { model, prompt, completion, cacheRead, cacheCreation },
  };
}

export function estimateBaseCost(
  row: Pick<UsagePriceRow, 'inputTokens' | 'outputTokens' | 'cacheReadTokens' | 'cacheCreationTokens'>,
  rates: { prompt: number; completion: number; cacheRead: number; cacheCreation: number },
): number {
  const promptTokens = Math.max(0, row.inputTokens - row.cacheReadTokens - row.cacheCreationTokens);
  return (
    promptTokens * rates.prompt
    + row.outputTokens * rates.completion
    + row.cacheReadTokens * rates.cacheRead
    + row.cacheCreationTokens * rates.cacheCreation
  ) / 1_000_000;
}
