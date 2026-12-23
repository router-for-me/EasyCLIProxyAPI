import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  CheckCircle2, Eye, EyeOff, ListChecks, Pencil, Plus, RefreshCw, RotateCcw, Search, Trash2, X,
} from 'lucide-react';
import { FloatingNotice, useAppNotice, type AppNotice } from '../appNotice';
import { Badge } from '../components/Badge';
import { Checkbox } from '../components/Checkbox';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { SearchInput } from '../components/SearchInput';
import { SegmentedControl } from '../components/SegmentedControl';
import { SelectMenu } from '../components/SelectMenu';
import { getCurrentLocale, useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { formatCachedNumber } from '../services/intlCache';
import {
  applyUsageModelPrices, deleteUsageManualPrices, deleteUsageModelPrice, previewUsageModelPrices, saveUsageModelPrice,
  type ModelPrice, type ModelPriceSyncPreview, type UsagePriceRow, type UsagePricing, type UsageQuery,
} from '../services/usage';
import { formatUsageNumber } from '../services/usageNumber';
import { usagePreferences } from '../services/usagePreferences';
import {
  canAddHiddenModels, createDefaultPriceView, createPriceDraft, estimateBaseCost, isPriceDraftDirty, loadPriceView,
  PRICE_SORTS, PRICE_STATUS_FILTERS, PRICE_USAGE_FILTERS, PRICE_VIEW_STORAGE_KEY, resolveRowPricingMeta, savePriceView,
  summarizePriceList, validatePriceDraft, type DisplayedPriceRow, type PinnedRowReason, type PriceDraftField,
  type PriceDraftInput, type PriceSort, type PriceStatusFilter, type PriceUsageFilter, type PriceView,
  type RowPricingMeta,
} from '../services/usagePricingList';

const SYNC_SOURCE_KEY = 'cpa-gui.pricing-sync-source.v1';
const UNDO_AUTO_DISMISS_MS = 8_000;

type SyncSource = 'models-dev' | 'litellm';
type RateFieldKey = 'prompt' | 'completion' | 'cacheRead' | 'cacheCreation';

type SyncPriceDraft = {
  selected: boolean;
  price: ModelPrice;
  existingPrice: ModelPrice | null;
  prompt: string;
  completion: string;
  cacheRead: string;
  cacheCreation: string;
  initialPrompt: string;
  initialCompletion: string;
  initialCacheRead: string;
  initialCacheCreation: string;
};

type UndoVisibilityState = {
  id: number;
  message: string;
  previousHidden: Set<string>;
  previousShowHidden: boolean;
};

const USD_OPTS: Record<number, Intl.NumberFormatOptions> = Object.fromEntries(
  [2, 3, 4, 6, 8].map((d) => [d, { minimumFractionDigits: 2, maximumFractionDigits: d }]),
);

const RATE_FIELDS = [
  { key: 'prompt', labelKey: 'usage.pricing.prompt', shortKey: 'usage.pricing.shortPrompt', required: true },
  { key: 'completion', labelKey: 'usage.pricing.completion', shortKey: 'usage.pricing.shortCompletion', required: true },
  { key: 'cacheRead', labelKey: 'usage.pricing.cacheRead', shortKey: 'usage.pricing.shortCacheRead', required: false },
  { key: 'cacheCreation', labelKey: 'usage.pricing.cacheCreation', shortKey: 'usage.pricing.shortCacheCreation', required: false },
] as const satisfies readonly { key: RateFieldKey; labelKey: MessageKey; shortKey: MessageKey; required: boolean }[];

const PINNED_LABEL_KEYS: Record<PinnedRowReason, MessageKey> = {
  saved: 'usage.pricing.pinnedSaved',
  deleted: 'usage.pricing.pinnedDeleted',
  created: 'usage.pricing.pinnedCreated',
};

const compactNumber = (value: number) => formatUsageNumber(value, getCurrentLocale());

const formatUsd = (amount: number) => {
  if (!Number.isFinite(amount) || amount <= 0) return '$0.00';
  const digits = amount >= 100 ? 2 : amount >= 1 ? 3 : amount >= 0.01 ? 4 : amount >= 0.0001 ? 6 : 8;
  return `$${formatCachedNumber(getCurrentLocale(), amount, USD_OPTS[digits])}`;
};

const formatRate = (value: number | undefined) => (Number.isFinite(value) ? `$${Number(value).toFixed(4)}` : '—');

const formatMicroUsd = (amount: number) => (
  !Number.isFinite(amount) ? '—' : `$${amount.toFixed(amount >= 0.01 ? 4 : amount >= 0.0001 ? 6 : 8)}`
);

const isOptionalRateUnconfigured = (price: ModelPrice, key: RateFieldKey): boolean => {
  if (key === 'cacheRead') return !price.cacheReadConfigured && price.cacheRead === 0;
  if (key === 'cacheCreation') return !price.cacheCreationConfigured && price.cacheCreation === 0;
  return false;
};

const realisedUnitPrice = (row: UsagePriceRow, meta: RowPricingMeta): string | null => {
  if (row.requests <= 0 || row.totalTokens <= 0) return null;
  if (meta.effectiveKind === 'unpriced' || meta.effectiveKind === 'partial') return null;
  if (!Number.isFinite(row.estimatedCost)) return null;
  return formatMicroUsd((row.estimatedCost / row.totalTokens) * 1000);
};

const samePriceView = (a: PriceView, b: PriceView): boolean => (
  a.usage === b.usage
  && a.status === b.status
  && a.showUnusedBuiltin === b.showUnusedBuiltin
  && a.sort === b.sort
  && a.hidden.size === b.hidden.size
  && [...a.hidden].every((model) => b.hidden.has(model))
);

const loadSyncSource = (): SyncSource => {
  try {
    return usagePreferences.getItem(SYNC_SOURCE_KEY) === 'litellm' ? 'litellm' : 'models-dev';
  } catch {
    return 'models-dev';
  }
};

const parseLiveRate = (raw: string, required: boolean): number | null => {
  const trimmed = raw.trim();
  if (!trimmed) return required ? null : 0;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
};

const syncFieldDiffers = (item: SyncPriceDraft, field: RateFieldKey): boolean => {
  const initialMap: Record<RateFieldKey, string> = {
    prompt: item.initialPrompt,
    completion: item.initialCompletion,
    cacheRead: item.initialCacheRead,
    cacheCreation: item.initialCacheCreation,
  };
  if (item[field].trim() !== initialMap[field].trim()) return true;
  if (!item.existingPrice) return false;
  const parsed = parseLiveRate(item[field], field === 'prompt' || field === 'completion');
  if (parsed === null) return true;
  if (isOptionalRateUnconfigured(item.existingPrice, field)) {
    return item[field].trim() !== '';
  }
  return Math.abs(parsed - item.existingPrice[field]) > 1e-9;
};

export function UsagePricingView({
  pricing,
  query,
  scopeKey,
  onChanged,
}: {
  pricing: UsagePricing;
  query: UsageQuery;
  scopeKey?: string;
  onChanged: () => void | Promise<void>;
}) {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { t } = useI18n();
  const { notice, revision, showNotice, clearNotice } = useAppNotice();

  const [view, setView] = useState<PriceView>(loadPriceView);
  const [search, setSearch] = useState('');
  const [showHidden, setShowHidden] = useState(false);
  const [managing, setManaging] = useState(false);
  const [selection, setSelection] = useState<Set<string>>(() => new Set());
  const [pinnedModels, setPinnedModels] = useState<Map<string, PinnedRowReason>>(() => new Map());

  const [undoState, setUndoState] = useState<UndoVisibilityState | null>(null);
  const undoIdRef = useRef(0);

  const [draft, setDraft] = useState<PriceDraftInput | null>(null);
  const [initialDraft, setInitialDraft] = useState<PriceDraftInput | null>(null);
  const [drawerSession, setDrawerSession] = useState(0);
  const [unpricedSessionActive, setUnpricedSessionActive] = useState(false);
  const [touchedFields, setTouchedFields] = useState<Set<PriceDraftField>>(() => new Set());
  const [showAllErrors, setShowAllErrors] = useState(false);
  const [saving, setSaving] = useState(false);

  const [syncing, setSyncing] = useState(false);
  const [applyingSync, setApplyingSync] = useState(false);
  const [syncSource, setSyncSource] = useState<SyncSource>(loadSyncSource);
  const [syncPreview, setSyncPreview] = useState<ModelPriceSyncPreview | null>(null);
  const [syncDrafts, setSyncDrafts] = useState<SyncPriceDraft[]>([]);
  const [syncSearch, setSyncSearch] = useState('');
  const [syncTab, setSyncTab] = useState<'matched' | 'unmatched'>('matched');
  const [syncError, setSyncError] = useState('');
  const [syncErrorRevision, setSyncErrorRevision] = useState(0);

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const syncSearchInputRef = useRef<HTMLInputElement | null>(null);
  const backToListRef = useRef<HTMLButtonElement | null>(null);
  const modelInputRef = useRef<HTMLInputElement | null>(null);
  const promptInputRef = useRef<HTMLInputElement | null>(null);
  const rowButtonRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const pendingFocusModelRef = useRef<string | '__fallback__' | null>(null);
  const drawerErrorPrefix = useId();

  const effectiveScopeKey = useMemo(
    () => scopeKey ?? JSON.stringify([
      query.model ?? '', query.upstream ?? '', query.api_key_hash ?? '',
      query.failed ?? '', query.canceled ?? '',
    ]),
    [scopeKey, query.api_key_hash, query.canceled, query.failed, query.model, query.upstream],
  );

  // Keep price view and sync source synchronized across tabs/windows.
  useEffect(() => (
    usagePreferences.subscribe((key) => {
      if (!key || key === PRICE_VIEW_STORAGE_KEY) {
        const loaded = loadPriceView();
        setView((cur) => (samePriceView(cur, loaded) ? cur : loaded));
      }
      if (!key || key === SYNC_SOURCE_KEY) {
        setSyncSource(loadSyncSource());
      }
    })
  ), []);

  // Auto-clear bulk selection whenever scope, view, search, or manage mode changes.
  useEffect(() => {
    setSelection((cur) => (cur.size > 0 ? new Set() : cur));
  }, [effectiveScopeKey, view, showHidden, search, managing]);

  // Clear pinned rows when the outer query scope changes.
  useEffect(() => {
    setPinnedModels((cur) => (cur.size > 0 ? new Map() : cur));
  }, [effectiveScopeKey]);

  const summary = useMemo(
    () => summarizePriceList(pricing.rows, view, { search, showHidden, pinnedModels }),
    [pricing.rows, view, search, showHidden, pinnedModels],
  );

  // Restore keyboard focus cleanly after single-row Hide / Unhide.
  useEffect(() => {
    const target = pendingFocusModelRef.current;
    if (!target) return;
    pendingFocusModelRef.current = null;
    if (target !== '__fallback__') {
      const btn = rowButtonRefs.current.get(target);
      if (btn?.isConnected) {
        btn.focus();
        return;
      }
    }
    if (showHidden && backToListRef.current?.isConnected) {
      backToListRef.current.focus();
    } else {
      searchInputRef.current?.focus();
    }
  }, [summary.visibleRows, showHidden]);

  const clearPinned = useCallback(() => {
    setPinnedModels((cur) => (cur.size > 0 ? new Map() : cur));
  }, []);

  const pinModel = useCallback((model: string, reason: PinnedRowReason) => {
    setPinnedModels((cur) => {
      const next = new Map(cur);
      next.set(model, reason);
      return next;
    });
  }, []);

  const commitView = useCallback((
    next: PriceView,
    options?: { expandingHidden?: boolean; preservePinned?: boolean },
  ): boolean => {
    const saved = savePriceView(next, usagePreferences, { expandingHidden: options?.expandingHidden });
    if (!saved) {
      showNotice({ key: 'usage.pricing.tooManyHidden' }, 'error');
      return false;
    }
    setView(next);
    if (!options?.preservePinned) clearPinned();
    return true;
  }, [clearPinned, showNotice]);

  const updateView = useCallback((
    patch: Partial<PriceView>,
    options?: { expandingHidden?: boolean; preservePinned?: boolean },
  ): boolean => (
    commitView({ ...view, ...patch }, options)
  ), [commitView, view]);

  const handleSearchChange = useCallback((value: string) => {
    setSearch(value);
    clearPinned();
  }, [clearPinned]);

  const resetFilters = useCallback(() => {
    setSearch('');
    setShowHidden(false);
    const defaults = createDefaultPriceView();
    commitView({
      ...defaults,
      showUnusedBuiltin: view.showUnusedBuiltin,
      hidden: new Set(view.hidden),
    });
  }, [commitView, view.hidden, view.showUnusedBuiltin]);

  const toggleSelected = useCallback((model: string) => {
    setSelection((cur) => {
      const next = new Set(cur);
      if (next.has(model)) next.delete(model);
      else next.add(model);
      return next;
    });
  }, []);

  const selectedItems = useMemo(
    () => summary.visibleRows.filter((item) => selection.has(item.row.model)),
    [summary.visibleRows, selection],
  );
  const selectedManual = useMemo(
    () => selectedItems.filter((item) => Boolean(item.meta.manualEntry)),
    [selectedItems],
  );
  const allSelected = summary.visibleRows.length > 0 && selectedItems.length === summary.visibleRows.length;

  const pushUndo = useCallback((message: string, previousHidden: Set<string>, previousShowHidden: boolean) => {
    setUndoState({
      id: ++undoIdRef.current,
      message,
      previousHidden,
      previousShowHidden,
    });
  }, []);

  const undoNotice = useMemo<AppNotice | null>(() => (
    undoState ? { owner: 'usage-pricing-undo', message: undoState.message, tone: 'info' } : null
  ), [undoState]);

  const syncErrorNotice = useMemo<AppNotice | null>(() => (
    syncPreview && syncError
      ? { owner: 'usage-pricing-sync-feedback', message: syncError, tone: 'error' }
      : null
  ), [syncError, syncPreview]);

  const reportSyncError = useCallback((message: string) => {
    setSyncError(message);
    setSyncErrorRevision((n) => n + 1);
  }, []);

  const closeSyncPreview = useCallback(() => {
    setSyncPreview(null);
    setSyncSearch('');
    setSyncTab('matched');
    setSyncError('');
  }, []);

  const handleUndo = useCallback(() => {
    if (!undoState) return;
    const restoringMore = undoState.previousHidden.size > view.hidden.size
      || [...undoState.previousHidden].some((model) => !view.hidden.has(model));
    const ok = commitView(
      { ...view, hidden: new Set(undoState.previousHidden) },
      { expandingHidden: restoringMore, preservePinned: true },
    );
    if (ok) {
      setShowHidden(undoState.previousShowHidden);
      setUndoState(null);
    }
  }, [commitView, undoState, view]);

  const applyVisibilityChange = useCallback((models: string[], hide: boolean, singleFocusModel?: string) => {
    if (!models.length) return;
    const previousHidden = new Set(view.hidden);
    const nextHidden = new Set(view.hidden);
    if (hide) {
      if (!canAddHiddenModels(view, models)) {
        showNotice({ key: 'usage.pricing.tooManyHidden' }, 'error');
        return;
      }
      for (const model of models) nextHidden.add(model);
    } else {
      for (const model of models) nextHidden.delete(model);
    }

    if (singleFocusModel) {
      const idx = summary.visibleRows.findIndex((item) => item.row.model === singleFocusModel);
      const nextTarget = idx >= 0
        ? (summary.visibleRows[idx + 1]?.row.model ?? summary.visibleRows[idx - 1]?.row.model ?? '__fallback__')
        : '__fallback__';
      pendingFocusModelRef.current = nextTarget;
    }

    const ok = commitView(
      { ...view, hidden: nextHidden },
      { expandingHidden: hide, preservePinned: true },
    );
    if (!ok) {
      pendingFocusModelRef.current = null;
      return;
    }

    const message = models.length === 1
      ? t(hide ? 'usage.pricing.hiddenNotice' : 'usage.pricing.restoredNotice', { model: models[0] })
      : t(hide ? 'usage.pricing.hiddenBatchNotice' : 'usage.pricing.restoredBatchNotice', { count: models.length });
    pushUndo(message, previousHidden, showHidden);
  }, [commitView, pushUndo, showHidden, showNotice, summary.visibleRows, t, view]);

  const unhideAll = useCallback(() => {
    const rowModels = new Set(pricing.rows.map((row) => row.model));
    const toRestore = [...view.hidden].filter((model) => rowModels.has(model));
    if (!toRestore.length) return;
    applyVisibilityChange(toRestore, false);
  }, [applyVisibilityChange, pricing.rows, view.hidden]);

  const cleanOrphanHidden = useCallback(() => {
    const rowModels = new Set(pricing.rows.map((row) => row.model));
    const previousHidden = new Set(view.hidden);
    const nextHidden = new Set([...view.hidden].filter((model) => rowModels.has(model)));
    const removedCount = previousHidden.size - nextHidden.size;
    if (removedCount <= 0) return;
    if (commitView({ ...view, hidden: nextHidden }, { expandingHidden: false, preservePinned: true })) {
      pushUndo(t('usage.pricing.restoredBatchNotice', { count: removedCount }), previousHidden, showHidden);
    }
  }, [commitView, pricing.rows, pushUndo, showHidden, t, view]);

  const deleteSelected = async () => {
    const models = selectedManual.map((item) => item.row.model);
    if (!models.length) return;
    let failed = false;
    const confirmed = await askConfirmation({
      title: t('usage.pricing.deleteManual'),
      variant: 'danger',
      confirmText: t('common.delete'),
      message: t('usage.pricing.deleteManualConfirm', { count: models.length }),
      onConfirm: async () => {
        try {
          await deleteUsageManualPrices(models);
        } catch (err) {
          failed = true;
          void onChanged();
          throw err;
        }
      },
    });
    if (confirmed) {
      setSelection(new Set());
      if (!showHidden) {
        setPinnedModels((cur) => {
          const next = new Map(cur);
          for (const model of models) next.set(model, 'deleted');
          return next;
        });
      }
      showNotice({ key: 'usage.pricing.deleted' });
      await onChanged();
    } else if (failed) {
      setSelection(new Set());
    }
  };

  // --- Editor Drawer ---
  const openEditorForNew = useCallback((prefillModel = '') => {
    const nextDraft: PriceDraftInput = { ...createPriceDraft(), model: prefillModel.trim() };
    setDraft(nextDraft);
    setInitialDraft(createPriceDraft());
    setUnpricedSessionActive(false);
    setTouchedFields(new Set());
    setShowAllErrors(false);
    setDrawerSession((n) => n + 1);
  }, []);

  const openEditorForRow = useCallback((row: UsagePriceRow, options?: { keepUnpricedSession?: boolean }) => {
    const nextDraft = createPriceDraft(row);
    setDraft(nextDraft);
    setInitialDraft(nextDraft);
    if (!options?.keepUnpricedSession) setUnpricedSessionActive(false);
    setTouchedFields(new Set());
    setShowAllErrors(false);
    setDrawerSession((n) => n + 1);
  }, []);

  const closeDrawerImmediate = useCallback(() => {
    setDraft(null);
    setInitialDraft(null);
    setUnpricedSessionActive(false);
    setTouchedFields(new Set());
    setShowAllErrors(false);
  }, []);

  const existingModels = useMemo(() => pricing.rows.map((row) => row.model), [pricing.rows]);

  const editingDisplayed = useMemo<DisplayedPriceRow | undefined>(() => {
    if (!draft || draft.isNew) return undefined;
    return summary.visibleRows.find((item) => item.row.model === draft.model);
  }, [draft, summary.visibleRows]);

  const editingRow = useMemo<UsagePriceRow | undefined>(() => {
    if (!draft || draft.isNew) return undefined;
    return editingDisplayed?.row ?? pricing.rows.find((row) => row.model === draft.model);
  }, [draft, editingDisplayed, pricing.rows]);

  const editingRowMeta = useMemo<RowPricingMeta | null>(() => {
    if (!editingRow) return null;
    return editingDisplayed?.meta ?? resolveRowPricingMeta(editingRow);
  }, [editingDisplayed, editingRow]);

  const previousPrice = editingRow ? (editingRowMeta?.manualEntry ?? editingRow.price) : null;

  const isDirty = Boolean(draft && initialDraft && isPriceDraftDirty(draft, initialDraft));

  const validation = useMemo(
    () => (draft ? validatePriceDraft(draft, existingModels) : null),
    [draft, existingModels],
  );

  const nextUnpricedRow = useMemo<UsagePriceRow | null>(() => {
    if (!draft || draft.isNew || !editingRowMeta) return null;
    if (editingRowMeta.effectiveKind !== 'unpriced' && editingRowMeta.effectiveKind !== 'partial') return null;
    const unpricedRows = summary.visibleRows.filter(
      (item) => item.meta.effectiveKind === 'unpriced' || item.meta.effectiveKind === 'partial',
    );
    if (unpricedRows.length <= 1) return null;
    const currentIndex = unpricedRows.findIndex((item) => item.row.model === draft.model);
    if (currentIndex < 0) return unpricedRows[0]?.row ?? null;
    return unpricedRows[(currentIndex + 1) % unpricedRows.length]?.row ?? null;
  }, [draft, editingRowMeta, summary.visibleRows]);

  const liveCostImpact = useMemo(() => {
    if (!draft || !editingRow || editingRow.totalTokens <= 0) return null;
    const prompt = parseLiveRate(draft.prompt, true);
    const completion = parseLiveRate(draft.completion, true);
    const cacheRead = parseLiveRate(draft.cacheRead, false);
    const cacheCreation = parseLiveRate(draft.cacheCreation, false);
    if (prompt === null || completion === null || cacheRead === null || cacheCreation === null) {
      return null;
    }
    const nextCost = estimateBaseCost(editingRow, { prompt, completion, cacheRead, cacheCreation });
    const hadEstimate = Boolean(editingRow.price) || editingRow.estimatedCost > 0;
    const unchanged = hadEstimate && Math.abs(nextCost - editingRow.estimatedCost) < 1e-9;
    return {
      hadEstimate,
      currentCost: editingRow.estimatedCost,
      nextCost,
      unchanged,
    };
  }, [draft, editingRow]);

  useLayoutEffect(() => {
    if (!draft) return;
    if (draft.isNew) modelInputRef.current?.focus();
    else promptInputRef.current?.focus();
  }, [drawerSession, draft?.isNew]);

  const requestCloseDrawer = useCallback(async () => {
    if (saving) return;
    if (isDirty) {
      const discard = await askConfirmation({
        title: t(draft?.isNew ? 'usage.pricing.editorCreate' : 'usage.pricing.editorTitle'),
        message: t('usage.pricing.discardConfirm'),
        confirmText: t('common.confirm'),
        variant: 'danger',
      });
      if (!discard) return;
    }
    closeDrawerImmediate();
  }, [askConfirmation, closeDrawerImmediate, draft?.isNew, isDirty, saving, t]);

  const updateDraftField = (field: PriceDraftField, value: string) => {
    setDraft((cur) => (cur ? { ...cur, [field]: value } : cur));
  };

  const markFieldTouched = (field: PriceDraftField) => {
    setTouchedFields((cur) => {
      if (cur.has(field)) return cur;
      const next = new Set(cur);
      next.add(field);
      return next;
    });
  };

  const fieldErrorText = (field: PriceDraftField): string | null => {
    if (!draft || !validation) return null;
    const code = validation.errors[field];
    if (!code) return null;
    const shouldShow = showAllErrors || touchedFields.has(field) || code === 'duplicate';
    if (!shouldShow) return null;
    if (field === 'model') {
      return code === 'duplicate'
        ? t('usage.pricing.duplicateModel', { model: validation.duplicateModel ?? draft.model.trim() })
        : t('usage.pricing.modelRequired');
    }
    if (field === 'prompt' || field === 'completion') {
      return t('usage.pricing.invalidRequiredRate');
    }
    return t('usage.pricing.invalidOptionalRate');
  };

  const savePrice = async (advanceToNextUnpriced: boolean) => {
    if (!draft || !validation) return;
    if (!draft.isNew && !isDirty) return;
    if (!validation.valid || !validation.parsed) {
      setShowAllErrors(true);
      if (validation.errors.model) modelInputRef.current?.focus();
      else if (validation.errors.prompt) promptInputRef.current?.focus();
      return;
    }

    const { parsed } = validation;
    const followUpRow = advanceToNextUnpriced ? nextUnpricedRow : null;
    const wasNew = draft.isNew;

    setSaving(true);
    clearNotice();
    try {
      await saveUsageModelPrice({
        price: {
          model: parsed.model,
          prompt: parsed.prompt,
          completion: parsed.completion,
          cacheRead: parsed.cacheRead ?? 0,
          cacheCreation: parsed.cacheCreation ?? 0,
          promptConfigured: true,
          completionConfigured: true,
          cacheReadConfigured: parsed.cacheRead !== null,
          cacheCreationConfigured: parsed.cacheCreation !== null,
          source: 'manual',
          sourceModelId: '',
          updatedAtMs: 0,
        },
      });

      // Automatically unhide the model if the user explicitly saved/created it while hidden.
      if (view.hidden.has(parsed.model)) {
        const nextHidden = new Set(view.hidden);
        nextHidden.delete(parsed.model);
        commitView({ ...view, hidden: nextHidden }, { expandingHidden: false, preservePinned: true });
      }
      if (wasNew && showHidden) {
        setShowHidden(false);
        pinModel(parsed.model, 'created');
      } else if (!showHidden) {
        pinModel(parsed.model, wasNew ? 'created' : 'saved');
      }

      showNotice({ key: 'usage.pricing.saved' });
      if (followUpRow) {
        setUnpricedSessionActive(true);
        openEditorForRow(followUpRow, { keepUnpricedSession: true });
      } else {
        closeDrawerImmediate();
      }
      await onChanged();
    } catch (err) {
      showNotice(String(err), 'error');
    } finally {
      setSaving(false);
    }
  };

  const deletePrice = async (row: UsagePriceRow, meta: RowPricingMeta, targetPrice: ModelPrice) => {
    const revertsToBuiltin = meta.hasShadowedManual || row.price?.source === 'builtin';
    const message = t(
      revertsToBuiltin ? 'usage.pricing.deleteRevertBuiltin' : 'usage.pricing.deleteBecomeUnpriced',
      { model: targetPrice.model },
    );
    const confirmed = await askConfirmation({
      title: t('common.delete'),
      message,
      confirmText: t('common.delete'),
      variant: 'danger',
    });
    if (!confirmed) return;

    clearNotice();
    try {
      if (targetPrice.source === 'manual') await deleteUsageManualPrices([targetPrice.model]);
      else await deleteUsageModelPrice({ model: targetPrice.model });

      if (draft?.model === targetPrice.model) closeDrawerImmediate();
      if (!showHidden) pinModel(targetPrice.model, 'deleted');
      showNotice({ key: 'usage.pricing.deleted' });
      await onChanged();
    } catch (err) {
      showNotice(String(err), 'error');
    }
  };

  // --- Sync Preview Modal ---
  const changeSyncSource = (next: SyncSource) => {
    setSyncSource(next);
    try { usagePreferences.setItem(SYNC_SOURCE_KEY, next); } catch {}
  };

  const previewPrices = async () => {
    setSyncing(true);
    setSyncError('');
    setSyncSearch('');
    setSyncTab('matched');
    clearNotice();
    try {
      const preview = await previewUsageModelPrices({ query, source: syncSource });
      const existingByModel = new Map(
        pricing.rows.map((row) => [row.model.toLowerCase(), row.manualPrice ?? row.price]),
      );
      setSyncPreview(preview);
      setSyncDrafts(preview.matches.map((price) => {
        const existingPrice = existingByModel.get(price.model.toLowerCase()) ?? null;
        const prompt = String(price.prompt);
        const completion = String(price.completion);
        const cacheRead = !price.cacheReadConfigured && price.cacheRead === 0 ? '' : String(price.cacheRead);
        const cacheCreation = !price.cacheCreationConfigured && price.cacheCreation === 0 ? '' : String(price.cacheCreation);
        return {
          selected: existingPrice?.source !== 'manual',
          price,
          existingPrice,
          prompt,
          completion,
          cacheRead,
          cacheCreation,
          initialPrompt: prompt,
          initialCompletion: completion,
          initialCacheRead: cacheRead,
          initialCacheCreation: cacheCreation,
        };
      }));
    } catch (err) {
      showNotice(String(err), 'error');
    } finally {
      setSyncing(false);
    }
  };

  const applySyncPrices = async () => {
    const selectedSync = syncDrafts.filter((item) => item.selected);
    if (!selectedSync.length) return;
    const isValidNum = (value: string) => value.trim() !== '' && Number.isFinite(Number(value)) && Number(value) >= 0;
    const hasInvalid = selectedSync.some((item) => (
      !isValidNum(item.prompt)
      || !isValidNum(item.completion)
      || (item.cacheRead.trim() !== '' && !isValidNum(item.cacheRead))
      || (item.cacheCreation.trim() !== '' && !isValidNum(item.cacheCreation))
    ));
    if (hasInvalid) {
      reportSyncError(t('usage.pricing.syncInvalid'));
      return;
    }

    setApplyingSync(true);
    setSyncError('');
    clearNotice();
    try {
      const res = await applyUsageModelPrices({
        prices: selectedSync.map((item): ModelPrice => ({
          ...item.price,
          prompt: Number(item.prompt),
          completion: Number(item.completion),
          cacheRead: item.cacheRead.trim() === '' ? 0 : Number(item.cacheRead),
          cacheCreation: item.cacheCreation.trim() === '' ? 0 : Number(item.cacheCreation),
          promptConfigured: true,
          completionConfigured: true,
          cacheReadConfigured: item.cacheRead.trim() !== '',
          cacheCreationConfigured: item.cacheCreation.trim() !== '',
        })),
      });
      closeSyncPreview();
      showNotice({ key: 'usage.pricing.syncResult', variables: { imported: res.imported } });
      await onChanged();
    } catch (err) {
      reportSyncError(String(err));
    } finally {
      setApplyingSync(false);
    }
  };

  const filteredSyncEntries = useMemo(() => {
    const needle = syncSearch.trim().toLowerCase();
    return syncDrafts
      .map((item, index) => ({ item, index }))
      .filter(({ item }) => !needle
        || item.price.model.toLowerCase().includes(needle)
        || item.price.sourceModelId.toLowerCase().includes(needle));
  }, [syncDrafts, syncSearch]);

  const filteredUnmatchedModels = useMemo(() => {
    if (!syncPreview) return [];
    const needle = syncSearch.trim().toLowerCase();
    return needle
      ? syncPreview.unmatched.filter((model) => model.toLowerCase().includes(needle))
      : syncPreview.unmatched;
  }, [syncPreview, syncSearch]);

  const selectedSyncCount = useMemo(
    () => syncDrafts.filter((item) => item.selected).length,
    [syncDrafts],
  );
  const visibleSyncSelectedCount = useMemo(
    () => filteredSyncEntries.filter(({ item }) => item.selected).length,
    [filteredSyncEntries],
  );
  const allVisibleSyncSelected = filteredSyncEntries.length > 0
    && visibleSyncSelectedCount === filteredSyncEntries.length;
  const someVisibleSyncSelected = visibleSyncSelectedCount > 0 && !allVisibleSyncSelected;

  const updateSyncDraft = (index: number, patch: Partial<SyncPriceDraft>) => {
    setSyncDrafts((cur) => cur.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
  };

  const toggleAllVisibleSyncSelected = (selected: boolean) => {
    const visibleSet = new Set(filteredSyncEntries.map(({ index }) => index));
    setSyncDrafts((cur) => cur.map((item, idx) => (visibleSet.has(idx) ? { ...item, selected } : item)));
  };

  // --- Summary Metrics & Coverage ---
  const coverageRatio = pricing.totalRequests > 0
    ? Math.min(1, Math.max(0, pricing.pricedRequests / pricing.totalRequests))
    : 0;
  const coveragePercent = Math.round(coverageRatio * 100);
  const coverageTone = coverageRatio >= 0.95 ? 'high' : coverageRatio >= 0.5 ? 'medium' : 'low';

  const summaryBreakdown = summary.syncedCount > 0
    ? t('usage.pricing.summaryCountsWithSynced', {
      manual: compactNumber(summary.manualCount),
      synced: compactNumber(summary.syncedCount),
      builtin: compactNumber(summary.builtinCount),
    })
    : t('usage.pricing.summaryCounts', {
      manual: compactNumber(summary.manualCount),
      builtin: compactNumber(summary.builtinCount),
    });

  const usageSegmentItems = useMemo(
    () => PRICE_USAGE_FILTERS.map((usageKey: PriceUsageFilter) => ({
      value: usageKey,
      label: (
        <span className="usage-price-segment-label">
          <span>{t(`usage.pricing.usage.${usageKey}`)}</span>
          <span className="usage-price-facet-count">{summary.usageCounts[usageKey]}</span>
        </span>
      ),
    })),
    [summary.usageCounts, t],
  );

  const sortOptions = useMemo(
    () => PRICE_SORTS.map((sortKey: PriceSort) => ({
      value: sortKey,
      label: t(`usage.pricing.sort.${sortKey}`),
    })),
    [t],
  );

  const syncSourceOptions = useMemo(
    () => [
      { value: 'models-dev', label: 'Models.dev' },
      { value: 'litellm', label: 'LiteLLM' },
    ],
    [],
  );

  const renderStatusBadge = (row: UsagePriceRow, meta: RowPricingMeta) => {
    switch (meta.effectiveKind) {
      case 'manual':
      case 'alias-manual':
        return <Badge size="sm" tone="accent">{t('usage.pricing.statusManual')}</Badge>;
      case 'synced':
        return <Badge size="sm" tone="success">{t('usage.pricing.statusSynced')}</Badge>;
      case 'builtin':
        return <Badge size="sm" tone="neutral">{t('usage.pricing.builtin')}</Badge>;
      case 'partial':
        return (
          <Badge size="sm" tone="warning">
            {t('usage.pricing.statusPartial', {
              priced: compactNumber(meta.pricedRequests),
              total: compactNumber(row.requests),
            })}
          </Badge>
        );
      case 'unpriced':
        return <Badge size="sm" tone="warning">{t('usage.pricing.statusUnpriced')}</Badge>;
    }
  };

  const renderEmptyState = () => {
    const reason = summary.emptyReason;
    if (!reason) return null;

    switch (reason.kind) {
      case 'no-data':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            title={t('usage.pricing.empty.noDataTitle')}
            action={(
              <>
                <button type="button" className="secondary-button compact-button" onClick={() => openEditorForNew()}>
                  <Plus size={14} aria-hidden="true" />{t('usage.pricing.add')}
                </button>
                <button type="button" className="primary-button compact-button" disabled={syncing} onClick={() => void previewPrices()}>
                  <RefreshCw size={14} aria-hidden="true" />{t('usage.pricing.syncButton')}
                </button>
              </>
            )}
          >
            {t('usage.pricing.empty.noDataDesc')}
          </EmptyState>
        );
      case 'no-hidden':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            icon={<EyeOff size={20} aria-hidden="true" />}
            title={t('usage.pricing.empty.noHiddenTitle')}
            action={(
              <>
                {reason.orphanHiddenCount > 0 ? (
                  <button type="button" className="secondary-button compact-button" onClick={cleanOrphanHidden}>
                    {t('usage.pricing.cleanOrphanHidden', { count: reason.orphanHiddenCount })}
                  </button>
                ) : null}
                <button type="button" className="secondary-button compact-button" onClick={() => { setShowHidden(false); clearPinned(); }}>
                  {t('usage.pricing.backToList')}
                </button>
              </>
            )}
          >
            {t('usage.pricing.empty.noHiddenDesc')}
          </EmptyState>
        );
      case 'hidden-search-no-match':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            icon={<Search size={20} aria-hidden="true" />}
            title={t('usage.pricing.empty.hiddenNoMatch', { count: reason.hiddenInRowsCount, keyword: reason.keyword })}
            action={(
              <>
                <button type="button" className="secondary-button compact-button" onClick={() => handleSearchChange('')}>
                  {t('usage.pricing.empty.clearSearch')}
                </button>
                <button type="button" className="secondary-button compact-button" onClick={() => { setShowHidden(false); clearPinned(); }}>
                  {t('usage.pricing.backToList')}
                </button>
              </>
            )}
          />
        );
      case 'matches-in-hidden':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            icon={<EyeOff size={20} aria-hidden="true" />}
            title={t('usage.pricing.empty.matchesInHidden', { count: reason.count })}
            action={(
              <>
                <button type="button" className="primary-button compact-button" onClick={() => { setShowHidden(true); clearPinned(); }}>
                  {t('usage.pricing.empty.viewHidden', { count: reason.count })}
                </button>
                {search.trim() ? (
                  <button type="button" className="secondary-button compact-button" onClick={() => handleSearchChange('')}>
                    {t('usage.pricing.empty.clearSearch')}
                  </button>
                ) : null}
                {summary.hasActiveFilters ? (
                  <button type="button" className="secondary-button compact-button" onClick={resetFilters}>
                    {t('usage.pricing.empty.resetFilters')}
                  </button>
                ) : null}
              </>
            )}
          />
        );
      case 'matches-in-unused-builtin':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            title={t('usage.pricing.empty.matchesInUnusedBuiltin', { count: reason.count })}
            action={(
              <>
                <button type="button" className="primary-button compact-button" onClick={() => updateView({ showUnusedBuiltin: true })}>
                  {t('usage.pricing.empty.expandBuiltin', { count: reason.count })}
                </button>
                {search.trim() ? (
                  <button type="button" className="secondary-button compact-button" onClick={() => handleSearchChange('')}>
                    {t('usage.pricing.empty.clearSearch')}
                  </button>
                ) : summary.hasActiveFilters ? (
                  <button type="button" className="secondary-button compact-button" onClick={resetFilters}>
                    {t('usage.pricing.empty.resetFilters')}
                  </button>
                ) : null}
              </>
            )}
          />
        );
      case 'matches-in-other-filters':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            title={t('usage.pricing.empty.matchesInOtherFilters', { count: reason.count })}
            action={(
              <>
                <button type="button" className="primary-button compact-button" onClick={resetFilters}>
                  {t('usage.pricing.empty.resetFilters')}
                </button>
                {search.trim() ? (
                  <button type="button" className="secondary-button compact-button" onClick={() => handleSearchChange('')}>
                    {t('usage.pricing.empty.clearSearch')}
                  </button>
                ) : null}
              </>
            )}
          />
        );
      case 'all-priced':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            icon={<CheckCircle2 size={20} aria-hidden="true" />}
            title={t('usage.pricing.empty.allPricedTitle')}
            action={(
              <button type="button" className="secondary-button compact-button" onClick={resetFilters}>
                {t('usage.pricing.empty.resetFilters')}
              </button>
            )}
          >
            {t('usage.pricing.empty.allPricedDesc')}
          </EmptyState>
        );
      case 'no-manual':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            title={t('usage.pricing.empty.noManualTitle')}
            action={(
              <>
                <button type="button" className="primary-button compact-button" onClick={() => openEditorForNew()}>
                  <Plus size={14} aria-hidden="true" />{t('usage.pricing.add')}
                </button>
                <button type="button" className="secondary-button compact-button" onClick={resetFilters}>
                  {t('usage.pricing.empty.resetFilters')}
                </button>
              </>
            )}
          >
            {t('usage.pricing.empty.noManualDesc')}
          </EmptyState>
        );
      case 'no-search-match':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            icon={<Search size={20} aria-hidden="true" />}
            title={t('usage.pricing.noMatch', { keyword: reason.keyword })}
            action={(
              <>
                <button type="button" className="secondary-button compact-button" onClick={() => handleSearchChange('')}>
                  {t('usage.pricing.empty.clearSearch')}
                </button>
                <button type="button" className="primary-button compact-button" onClick={() => openEditorForNew(reason.keyword)}>
                  <Plus size={14} aria-hidden="true" />{t('usage.pricing.add')}
                </button>
              </>
            )}
          />
        );
      case 'no-filter-match':
        return (
          <EmptyState
            variant="compact"
            className="usage-empty usage-pricing-empty-box"
            title={t('usage.pricing.emptyFilter')}
            action={(
              <button type="button" className="secondary-button compact-button" onClick={resetFilters}>
                {t('usage.pricing.empty.resetFilters')}
              </button>
            )}
          />
        );
    }
  };

  const deletableDrawerPrice = draft && !draft.isNew && editingRow && editingRowMeta
    ? (editingRowMeta.manualEntry
      ?? (editingRow.price && editingRow.price.source !== 'builtin' && editingRow.price.model === draft.model
        ? editingRow.price
        : null))
    : null;

  const foldedCount = summary.unusedBuiltinSuppressedCount || summary.unusedBuiltinTotalCount;
  const visibleCountGhost = pricing.rows.length >= 100 ? 999 : 99;
  const stripMode = managing ? 'manage' : showHidden ? 'hidden' : 'normal';
  const showSaveAndNext = Boolean(nextUnpricedRow) || unpricedSessionActive;
  const unpricedTooltip = summary.hiddenUnpricedUsedCount > 0
    ? t('usage.pricing.unpricedHintBanner', {
      count: summary.globalUnpricedUsedCount,
      hidden: summary.hiddenUnpricedUsedCount,
    })
    : t('usage.pricing.unpricedHintSimple', { count: summary.globalUnpricedUsedCount });

  return (
    <section className="panel surface-card usage-pricing-panel">
      {confirmationDialog}
      <FloatingNotice key={revision} notice={notice} onDismiss={clearNotice} />
      <FloatingNotice
        key={undoState ? `undo-${undoState.id}` : 'undo-idle'}
        revision={undoState?.id}
        notice={undoNotice}
        duration={UNDO_AUTO_DISMISS_MS}
        className="usage-pricing-undo-floating"
        action={undoState ? (
          <button type="button" className="secondary-button small-button" onClick={handleUndo}>
            <RotateCcw size={13} aria-hidden="true" />
            <span>{t('usage.pricing.undo')}</span>
          </button>
        ) : undefined}
        onDismiss={() => setUndoState(null)}
      />
      <FloatingNotice
        key={syncErrorNotice ? `sync-error-${syncErrorRevision}` : 'sync-error-idle'}
        revision={syncErrorRevision}
        notice={syncErrorNotice}
        onDismiss={() => setSyncError('')}
      />

      {/* Zone 1: Pricing Header & Unified 34px Action Strip */}
      <div className="usage-pricing-toolbar">
        <div className="usage-pricing-summary">
          <span className="usage-pricing-summary-label">{t('usage.pricing.cost')}</span>
          <strong className="usage-pricing-summary-value">{formatUsd(pricing.totalCost)}</strong>
          <div className="usage-pricing-coverage">
            <div className="usage-pricing-coverage-row">
              <div
                className="usage-pricing-coverage-track"
                role="progressbar"
                aria-label={t('usage.pricing.coverageLabel')}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={coveragePercent}
                title={t('usage.pricing.coverageValue', {
                  priced: compactNumber(pricing.pricedRequests),
                  total: compactNumber(pricing.totalRequests),
                })}
              >
                <span
                  className={`usage-pricing-coverage-fill tone-${coverageTone}`}
                  style={{ width: `${coverageRatio * 100}%` }}
                />
              </div>
              <span className={`usage-pricing-coverage-pct tone-${coverageTone}`}>
                <span className="stable-label-stack align-end">
                  <span>{coveragePercent}%</span>
                  <span className="stable-label-ghost" aria-hidden="true">100%</span>
                </span>
              </span>
              <span className="usage-pricing-coverage-requests">
                {t('usage.pricing.coverageValue', {
                  priced: compactNumber(pricing.pricedRequests),
                  total: compactNumber(pricing.totalRequests),
                })}
              </span>
            </div>
            <div className="usage-pricing-coverage-summary">
              <span className="usage-pricing-coverage-text" title={summaryBreakdown}>{summaryBreakdown}</span>
              {summary.globalUnpricedUsedCount > 0 ? (
                <>
                  <span className="usage-pricing-coverage-sep" aria-hidden="true">·</span>
                  <button
                    type="button"
                    className="link-button usage-pricing-unpriced-inline"
                    title={unpricedTooltip}
                    onClick={() => {
                      setShowHidden(false);
                      setSearch('');
                      updateView({ usage: 'used', status: 'unpriced' });
                    }}
                  >
                    <span className="usage-pricing-unpriced-dot" aria-hidden="true" />
                    <span>
                      {t('usage.pricing.status.unpriced')} {compactNumber(summary.globalUnpricedUsedCount)}
                    </span>
                  </button>
                </>
              ) : null}
            </div>
          </div>
        </div>

        <div className="usage-pricing-actions">
          <div className="usage-pricing-action-group usage-pricing-search-group">
            <SearchInput
              ref={searchInputRef}
              size="compact"
              containerClassName="usage-pricing-search"
              value={search}
              onChange={handleSearchChange}
              placeholder={t('usage.pricing.search')}
              aria-label={t('usage.pricing.search')}
            />
            <button
              type="button"
              className="secondary-button compact-button usage-pricing-add"
              onClick={() => openEditorForNew()}
            >
              <Plus size={14} aria-hidden="true" />
              <span>{t('usage.pricing.add')}</span>
            </button>
          </div>

          <div className="usage-pricing-action-group usage-pricing-sync-group">
            <SelectMenu
              className="usage-pricing-sync-select"
              value={syncSource}
              ariaLabel={t('usage.pricing.syncSource')}
              onChange={(next) => changeSyncSource(next as SyncSource)}
              options={syncSourceOptions}
            />
            <button
              type="button"
              className="primary-button compact-button usage-pricing-sync-button"
              disabled={syncing}
              title={t('usage.pricing.syncHelp')}
              onClick={() => void previewPrices()}
            >
              <RefreshCw size={14} aria-hidden="true" className={syncing ? 'usage-pricing-sync-spin' : undefined} />
              <span className="stable-label-stack">
                <span>{syncing ? t('usage.pricing.syncing') : t('usage.pricing.syncButton')}</span>
                <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.syncButton')}</span>
                <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.syncing')}</span>
              </span>
            </button>
          </div>
        </div>
      </div>

      {/* Zone 2: Orthogonal Filter Bar & Fixed-Height Context Strip */}
      <div className="usage-price-filter-bar" data-hidden-mode={showHidden || undefined}>
        <SegmentedControl
          className="compact usage-price-usage-control"
          aria-label={t('usage.pricing.usageFilter')}
          value={view.usage}
          onChange={(next) => {
            if (showHidden) setShowHidden(false);
            updateView({ usage: next });
          }}
          items={usageSegmentItems}
        />
        <span className="usage-price-filter-divider" aria-hidden="true" />
        <div className="usage-price-status-chips" role="group" aria-label={t('usage.pricing.statusFilter')}>
          {PRICE_STATUS_FILTERS.map((statusKey: PriceStatusFilter) => {
            const active = !showHidden && view.status === statusKey;
            const attention = statusKey === 'unpriced' && summary.globalUnpricedUsedCount > 0;
            return (
              <button
                key={statusKey}
                type="button"
                className={[
                  'filter-chip',
                  'usage-price-status-chip',
                  active ? 'active' : '',
                  attention ? 'is-attention' : '',
                ].filter(Boolean).join(' ')}
                aria-pressed={active}
                onClick={() => {
                  if (showHidden) setShowHidden(false);
                  updateView({ status: statusKey });
                }}
              >
                <span>{t(`usage.pricing.status.${statusKey}`)}</span>
                <span className="usage-price-facet-count">{summary.statusCounts[statusKey]}</span>
              </button>
            );
          })}
        </div>

        <div className="usage-price-filter-right">
          <SelectMenu
            className="usage-price-sort-select"
            value={view.sort}
            ariaLabel={t('usage.pricing.sortLabel')}
            onChange={(next) => updateView({ sort: next as PriceSort })}
            options={sortOptions}
          />
          <button
            type="button"
            className={`filter-chip usage-price-hidden-toggle${showHidden ? ' active' : ''}`}
            data-zero={summary.hiddenTotalCount === 0 && !showHidden ? 'true' : undefined}
            aria-pressed={showHidden}
            onClick={() => {
              setShowHidden((cur) => !cur);
              clearPinned();
            }}
          >
            <EyeOff size={13} aria-hidden="true" />
            <span className="stable-label-stack usage-price-tabular">
              <span>{t('usage.pricing.hidden', { count: summary.hiddenTotalCount })}</span>
              <span className="stable-label-ghost" aria-hidden="true">
                {t('usage.pricing.hidden', { count: 888 })}
              </span>
            </span>
          </button>
          <button
            type="button"
            className={`secondary-button small-button usage-pricing-manage-toggle${managing ? ' active' : ''}`}
            aria-pressed={managing}
            onClick={() => setManaging((cur) => !cur)}
          >
            <ListChecks size={14} aria-hidden="true" />
            <span className="stable-label-stack">
              <span>{t(managing ? 'usage.pricing.done' : 'usage.pricing.manage')}</span>
              <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.manage')}</span>
              <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.done')}</span>
            </span>
          </button>
        </div>
      </div>

      {/* Permanent Fixed-Height Context Strip (Normal / Hidden / Batch Manage) */}
      <div className="usage-price-meta-strip" data-mode={stripMode}>
        {managing ? (
          <>
            <div className="usage-price-meta-left">
              {showHidden ? (
                <span className="usage-price-meta-tag">
                  <EyeOff size={12} aria-hidden="true" />
                  <span>{t('usage.pricing.hidden', { count: summary.hiddenInRowsCount })}</span>
                </span>
              ) : null}
              <Checkbox
                size="sm"
                label={t('usage.pricing.selectAll')}
                checked={allSelected}
                indeterminate={selectedItems.length > 0 && !allSelected}
                disabled={!summary.visibleRows.length}
                onChange={() => setSelection(new Set(allSelected ? [] : summary.visibleRows.map((item) => item.row.model)))}
              />
              <button
                type="button"
                className="link-button usage-price-meta-invert"
                disabled={!summary.visibleRows.length}
                onClick={() => setSelection(new Set(
                  summary.visibleRows.filter((item) => !selection.has(item.row.model)).map((item) => item.row.model),
                ))}
              >
                {t('usage.pricing.invert')}
              </button>
              <span className="usage-price-bulk-count">
                {t('usage.pricing.selected', { count: selectedItems.length })}
              </span>
            </div>
            <div className="usage-price-meta-right">
              <button
                type="button"
                className="secondary-button tiny-button usage-price-bulk-action"
                disabled={!selectedItems.length}
                onClick={() => applyVisibilityChange(selectedItems.map((item) => item.row.model), !showHidden)}
              >
                <span className="stable-label-stack">
                  <span>{t(showHidden ? 'usage.pricing.restore' : 'usage.pricing.hide')}</span>
                  <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.restore')}</span>
                  <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.hide')}</span>
                </span>
              </button>
              <button
                type="button"
                className="danger-button tiny-button usage-price-bulk-action"
                disabled={!selectedManual.length}
                onClick={() => void deleteSelected()}
              >
                <span className="stable-label-stack usage-price-tabular">
                  <span>{t('usage.pricing.deleteManual')} ({selectedManual.length})</span>
                  <span className="stable-label-ghost" aria-hidden="true">
                    {t('usage.pricing.deleteManual')} (99)
                  </span>
                </span>
              </button>
            </div>
          </>
        ) : showHidden ? (
          <>
            <div className="usage-price-meta-left">
              <EyeOff size={13} aria-hidden="true" className="usage-price-meta-icon" />
              <span className="usage-price-meta-strong">
                {t('usage.pricing.hiddenBanner', { count: summary.hiddenInRowsCount })}
              </span>
            </div>
            <div className="usage-price-meta-right">
              {summary.hiddenOrphanCount > 0 ? (
                <button type="button" className="secondary-button tiny-button" onClick={cleanOrphanHidden}>
                  {t('usage.pricing.cleanOrphanHidden', { count: summary.hiddenOrphanCount })}
                </button>
              ) : null}
              <button
                type="button"
                className="secondary-button tiny-button"
                disabled={summary.hiddenInRowsCount === 0}
                onClick={unhideAll}
              >
                {t('usage.pricing.unhideAll')}
              </button>
              <button
                ref={backToListRef}
                type="button"
                className="secondary-button tiny-button"
                onClick={() => { setShowHidden(false); clearPinned(); }}
              >
                {t('usage.pricing.backToList')}
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="usage-price-meta-left">
              <span className="usage-price-count stable-label-stack align-start usage-price-tabular">
                <span>
                  {t('usage.pricing.visible', {
                    count: summary.visibleRows.length,
                    total: summary.totalActiveRows,
                  })}
                </span>
                <span className="stable-label-ghost" aria-hidden="true">
                  {t('usage.pricing.visible', { count: visibleCountGhost, total: visibleCountGhost })}
                </span>
              </span>
              <span
                className={`usage-price-fold-slot${summary.canToggleUnusedBuiltin ? '' : ' is-hidden'}`}
                aria-hidden={!summary.canToggleUnusedBuiltin || undefined}
              >
                <span className="usage-price-meta-dot" aria-hidden="true">·</span>
                <button
                  type="button"
                  className="link-button usage-price-fold-toggle"
                  tabIndex={summary.canToggleUnusedBuiltin ? 0 : -1}
                  onClick={() => updateView({ showUnusedBuiltin: !view.showUnusedBuiltin })}
                >
                  <span className="stable-label-stack align-start usage-price-tabular">
                    <span>
                      {view.showUnusedBuiltin
                        ? t('usage.pricing.hideUnusedBuiltin')
                        : t('usage.pricing.showUnusedBuiltin', { count: foldedCount })}
                    </span>
                    <span className="stable-label-ghost" aria-hidden="true">
                      {t('usage.pricing.showUnusedBuiltin', { count: 999 })}
                    </span>
                    <span className="stable-label-ghost" aria-hidden="true">
                      {t('usage.pricing.hideUnusedBuiltin')}
                    </span>
                  </span>
                </button>
              </span>
            </div>
            <div className="usage-price-meta-right">
              <button
                type="button"
                className={`link-button muted usage-price-reset-filters${summary.hasActiveFilters ? '' : ' is-hidden'}`}
                aria-hidden={!summary.hasActiveFilters || undefined}
                tabIndex={summary.hasActiveFilters ? 0 : -1}
                onClick={resetFilters}
              >
                <RotateCcw size={12} aria-hidden="true" />
                <span>{t('usage.pricing.empty.resetFilters')}</span>
              </button>
            </div>
          </>
        )}
      </div>

      {/* Zone 3: Column-Aligned Pricing Rows */}
      {summary.visibleRows.length > 0 ? (
        <div className="usage-pricing-list-wrap">
          <div className="usage-pricing-list-head">
            <div className="usage-pricing-head-lead">
              {managing ? (
                <Checkbox
                  size="sm"
                  checked={allSelected}
                  indeterminate={selectedItems.length > 0 && !allSelected}
                  disabled={!summary.visibleRows.length}
                  aria-label={t('usage.pricing.selectAll')}
                  onChange={() => setSelection(new Set(allSelected ? [] : summary.visibleRows.map((item) => item.row.model)))}
                />
              ) : (
                <span className="usage-pricing-head-lead-placeholder" aria-hidden="true" />
              )}
            </div>
            <span className="usage-pricing-head-unit" aria-hidden="true">{t('usage.pricing.unitPerMillion')}</span>
            <span className="usage-pricing-head-model" aria-hidden="true">{t('usage.pricing.model')}</span>
            <span className="usage-pricing-head-rate" aria-hidden="true">{t('usage.pricing.shortPrompt')}</span>
            <span className="usage-pricing-head-rate" aria-hidden="true">{t('usage.pricing.shortCompletion')}</span>
            <span className="usage-pricing-head-rate" aria-hidden="true">{t('usage.pricing.shortCacheRead')}</span>
            <span className="usage-pricing-head-rate" aria-hidden="true">{t('usage.pricing.shortCacheCreation')}</span>
            <span className="usage-pricing-head-cost" aria-hidden="true">{t('usage.pricing.estimated')}</span>
            <span className="usage-pricing-head-actions" aria-hidden="true">{t('usage.pricing.actions')}</span>
          </div>

          <ul className="usage-pricing-list" aria-label={t('usage.tab.pricing')}>
            {summary.visibleRows.map(({ row, meta, outOfFilter, pinnedReason }) => {
              const isSelected = selection.has(row.model);
              const visibilityLabel = t(showHidden ? 'usage.pricing.restore' : 'usage.pricing.hide');
              const unitRate = realisedUnitPrice(row, meta);
              const metaSummaryParts = [
                `${t('usage.pricing.requests')} ${compactNumber(row.requests)}`,
                `${compactNumber(row.totalTokens)} ${t('usage.unit.tokens')}`,
                unitRate ? t('usage.pricing.realisedRate', { rate: unitRate }) : '',
                meta.inheritedFromAlias ? t('usage.pricing.viaAlias', { alias: meta.inheritedFromAlias }) : '',
                meta.effectiveKind === 'synced' && row.price
                  ? t('usage.pricing.syncedFrom', { source: row.price.sourceModelId || row.price.source })
                  : '',
              ].filter(Boolean);
              const metaTitle = metaSummaryParts.join(' · ');
              return (
                <li
                  key={row.model}
                  className={[
                    'usage-pricing-card',
                    isSelected ? 'is-selected' : '',
                    outOfFilter ? 'is-pinned' : '',
                  ].filter(Boolean).join(' ')}
                  data-status={meta.effectiveKind}
                >
                  <div className="usage-pricing-identity-cell">
                    <div className="usage-pricing-lead-slot">
                      {managing ? (
                        <Checkbox
                          size="sm"
                          checked={isSelected}
                          aria-label={row.model}
                          onChange={() => toggleSelected(row.model)}
                        />
                      ) : (
                        <span
                          className="usage-pricing-status-dot"
                          data-status={meta.effectiveKind}
                          aria-hidden="true"
                        />
                      )}
                    </div>
                    <button
                      ref={(el) => {
                        if (el) rowButtonRefs.current.set(row.model, el);
                        else rowButtonRefs.current.delete(row.model);
                      }}
                      type="button"
                      className="link-button usage-pricing-row-main"
                      onClick={() => (managing ? toggleSelected(row.model) : openEditorForRow(row))}
                    >
                      <span className="usage-pricing-identity">
                        <strong className="usage-pricing-model" title={row.model}>{row.model}</strong>
                        {renderStatusBadge(row, meta)}
                        {meta.hasShadowedManual ? (
                          <Badge size="sm" tone="neutral" className="usage-pricing-shadowed-badge">
                            {t('usage.pricing.shadowedManual')}
                          </Badge>
                        ) : null}
                        {outOfFilter && pinnedReason ? (
                          <Badge size="sm" tone="info" className="usage-pricing-pinned-badge">
                            {t(PINNED_LABEL_KEYS[pinnedReason])}
                          </Badge>
                        ) : null}
                      </span>
                      <span className="usage-pricing-identity-meta" title={metaTitle}>
                        <span className="usage-pricing-meta-core">
                          {t('usage.pricing.requests')} <b>{compactNumber(row.requests)}</b>
                        </span>
                        <span className="usage-pricing-meta-core">
                          {compactNumber(row.totalTokens)} {t('usage.unit.tokens')}
                        </span>
                        {unitRate ? (
                          <span className="usage-pricing-unit-price" title={t('usage.pricing.realisedRate', { rate: unitRate })}>
                            {t('usage.pricing.realisedRate', { rate: unitRate })}
                          </span>
                        ) : null}
                        {meta.inheritedFromAlias ? (
                          <span className="usage-pricing-alias" title={t('usage.pricing.viaAlias', { alias: meta.inheritedFromAlias })}>
                            {t('usage.pricing.viaAlias', { alias: meta.inheritedFromAlias })}
                          </span>
                        ) : null}
                        {meta.effectiveKind === 'synced' && row.price ? (
                          <span className="usage-pricing-source" title={row.price.sourceModelId || row.price.source}>
                            {t('usage.pricing.syncedFrom', { source: row.price.sourceModelId || row.price.source })}
                          </span>
                        ) : null}
                      </span>
                    </button>
                  </div>

                  {row.price ? (
                    <dl className="usage-pricing-rates">
                      {RATE_FIELDS.map(({ key, labelKey, shortKey }) => {
                        const unconfigured = isOptionalRateUnconfigured(row.price!, key);
                        return (
                          <div
                            key={key}
                            className="usage-pricing-rate"
                            data-empty={unconfigured || row.price![key] <= 0}
                            data-unconfigured={unconfigured || undefined}
                          >
                            <dt title={t(labelKey)}>
                              <span className="usage-pricing-rate-label">{t(shortKey)}</span>
                              <small>{t('usage.pricing.perMillion')}</small>
                            </dt>
                            <dd title={unconfigured ? t('usage.pricing.notConfigured') : undefined}>
                              {unconfigured ? '—' : formatRate(row.price![key])}
                            </dd>
                          </div>
                        );
                      })}
                    </dl>
                  ) : (
                    <div className="usage-pricing-unpriced-slot">
                      {!managing ? (
                        <button
                          type="button"
                          className="secondary-button small-button usage-pricing-set-price"
                          onClick={() => openEditorForRow(row)}
                        >
                          {t('usage.pricing.setPrice')}
                        </button>
                      ) : (
                        <span className="usage-pricing-unpriced-dash" aria-hidden="true">—</span>
                      )}
                    </div>
                  )}

                  <div className="usage-pricing-cost" data-empty={!row.price && row.estimatedCost <= 0}>
                    <span className="usage-pricing-cost-label">{t('usage.pricing.estimated')}</span>
                    <strong>
                      {row.price || row.estimatedCost > 0
                        ? formatUsd(row.estimatedCost)
                        : t('usage.pricing.statusUnpriced')}
                    </strong>
                  </div>

                  <div
                    className={`usage-price-row-actions${managing ? ' is-hidden' : ''}`}
                    aria-hidden={managing || undefined}
                  >
                    {row.price ? (
                      <button
                        type="button"
                        className="icon-button quiet tiny-button"
                        title={t('common.edit')}
                        aria-label={`${t('common.edit')}: ${row.model}`}
                        tabIndex={managing ? -1 : 0}
                        onClick={() => openEditorForRow(row)}
                      >
                        <Pencil size={13} aria-hidden="true" />
                      </button>
                    ) : <span aria-hidden="true" />}
                    {meta.manualEntry ? (
                      <button
                        type="button"
                        className="icon-button danger tiny-button"
                        title={t('common.delete')}
                        aria-label={`${t('common.delete')}: ${row.model}`}
                        tabIndex={managing ? -1 : 0}
                        onClick={() => void deletePrice(row, meta, meta.manualEntry!)}
                      >
                        <Trash2 size={13} aria-hidden="true" />
                      </button>
                    ) : <span aria-hidden="true" />}
                    <button
                      type="button"
                      className="icon-button quiet tiny-button"
                      title={visibilityLabel}
                      aria-label={`${visibilityLabel}: ${row.model}`}
                      tabIndex={managing ? -1 : 0}
                      onClick={() => applyVisibilityChange([row.model], !showHidden, row.model)}
                    >
                      {showHidden ? <Eye size={13} aria-hidden="true" /> : <EyeOff size={13} aria-hidden="true" />}
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      ) : renderEmptyState()}

      {/* Zone 4a: Editor Drawer */}
      {draft ? (
        <Dialog
          as="form"
          className="usage-price-drawer-dialog"
          backdropClassName="usage-price-drawer-backdrop"
          labelledBy="usage-price-drawer-title"
          dismissOnBackdrop
          initialFocusRef={draft.isNew ? modelInputRef : promptInputRef}
          onClose={() => void requestCloseDrawer()}
          closeDisabled={saving}
          onSubmit={(event) => {
            event.preventDefault();
            void savePrice(false);
          }}
        >
          <header className="usage-price-drawer-header">
            <div className="usage-price-drawer-heading">
              <div className="usage-price-drawer-title-row">
                <h2 id="usage-price-drawer-title">
                  {t(draft.isNew ? 'usage.pricing.editorCreate' : 'usage.pricing.editorTitle')}
                </h2>
                {editingRow && editingRowMeta ? renderStatusBadge(editingRow, editingRowMeta) : null}
              </div>
              <p>{t('usage.pricing.editorSubtitle')}</p>
              {editingRow ? (
                <div className="usage-price-drawer-usage-meta">
                  <span>{t('usage.pricing.requests')} <b>{compactNumber(editingRow.requests)}</b></span>
                  <span>·</span>
                  <span>{compactNumber(editingRow.totalTokens)} {t('usage.unit.tokens')}</span>
                  <span>·</span>
                  <span>
                    {editingRow.price || editingRow.estimatedCost > 0
                      ? formatUsd(editingRow.estimatedCost)
                      : t('usage.pricing.statusUnpriced')}
                  </span>
                </div>
              ) : null}
            </div>
            <button
              type="button"
              className="icon-button quiet"
              disabled={saving}
              title={t('usage.pricing.closeDrawer')}
              aria-label={t('usage.pricing.closeDrawer')}
              onClick={() => void requestCloseDrawer()}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </header>

          <div className="usage-price-drawer-body">
            {!draft.isNew && editingRowMeta && (editingRowMeta.effectiveKind === 'builtin' || editingRowMeta.hasShadowedManual) ? (
              <Notice tone="warn" variant="box" live={false} className="usage-price-drawer-notice">
                <span>{t('usage.pricing.shadowedManualWarning')}</span>
              </Notice>
            ) : null}

            {(() => {
              const modelErr = fieldErrorText('model');
              return (
                <label className="usage-price-field">
                  <span>{t('usage.pricing.editorModel')}</span>
                  <input
                    ref={modelInputRef}
                    value={draft.model}
                    readOnly={!draft.isNew}
                    aria-invalid={Boolean(modelErr) || undefined}
                    aria-describedby={modelErr ? `${drawerErrorPrefix}-model` : undefined}
                    onChange={(e) => updateDraftField('model', e.currentTarget.value)}
                    onBlur={() => markFieldTouched('model')}
                    placeholder={t('usage.pricing.editorModelPlaceholder')}
                  />
                  <small
                    id={modelErr ? `${drawerErrorPrefix}-model` : undefined}
                    className={`usage-price-field-hint ${modelErr ? 'usage-price-field-error' : 'is-placeholder'}`}
                    title={modelErr ?? undefined}
                    aria-hidden={!modelErr || undefined}
                  >
                    {modelErr ?? '\u00a0'}
                  </small>
                </label>
              );
            })()}

            <div className="usage-price-drawer-grid">
              {RATE_FIELDS.map((field) => {
                const errText = fieldErrorText(field.key);
                const prevUnconfigured = previousPrice ? isOptionalRateUnconfigured(previousPrice, field.key) : false;
                const prevText = previousPrice
                  ? t('usage.pricing.previous', {
                    value: prevUnconfigured ? t('usage.pricing.notConfigured') : formatRate(previousPrice[field.key]),
                  })
                  : null;
                return (
                  <label key={field.key} className="usage-price-field">
                    <span>{t(field.labelKey)}</span>
                    <input
                      ref={field.key === 'prompt' ? promptInputRef : undefined}
                      type="text"
                      inputMode="decimal"
                      autoComplete="off"
                      spellCheck={false}
                      value={draft[field.key]}
                      aria-invalid={Boolean(errText) || undefined}
                      aria-describedby={errText ? `${drawerErrorPrefix}-${field.key}` : undefined}
                      onChange={(e) => updateDraftField(field.key, e.currentTarget.value)}
                      onBlur={() => markFieldTouched(field.key)}
                      placeholder={field.required ? '0.0000' : t('usage.pricing.optional')}
                    />
                    {errText ? (
                      <small
                        id={`${drawerErrorPrefix}-${field.key}`}
                        className="usage-price-field-hint usage-price-field-error"
                        title={errText}
                      >
                        {errText}
                      </small>
                    ) : prevText ? (
                      <small className="usage-price-field-hint usage-price-previous" title={prevText}>
                        {prevText}
                      </small>
                    ) : (
                      <small className="usage-price-field-hint is-placeholder" aria-hidden="true">
                        {'\u00a0'}
                      </small>
                    )}
                  </label>
                );
              })}
            </div>

            {editingRow && editingRow.totalTokens > 0 ? (
              <div className="surface-sunken usage-price-cost-impact">
                <div className="usage-price-cost-impact-head">
                  <span>{t('usage.pricing.costDeltaLabel')}</span>
                  {liveCostImpact ? (
                    <strong className="usage-price-cost-impact-value">
                      {liveCostImpact.unchanged ? (
                        <>
                          <span>{formatUsd(liveCostImpact.nextCost)}</span>
                          <small>{t('usage.pricing.costDeltaUnchanged')}</small>
                        </>
                      ) : (
                        <>
                          <span className="usage-price-cost-old">
                            {liveCostImpact.hadEstimate ? formatUsd(liveCostImpact.currentCost) : t('usage.pricing.statusUnpriced')}
                          </span>
                          <span className="usage-price-cost-arrow" aria-hidden="true">→</span>
                          <span className="usage-price-cost-new">{formatUsd(liveCostImpact.nextCost)}</span>
                        </>
                      )}
                    </strong>
                  ) : (
                    <strong className="usage-price-cost-impact-value">—</strong>
                  )}
                </div>
                <p className="usage-price-cost-impact-note">{t('usage.pricing.costDeltaNote')}</p>
                <p className="usage-price-tier-note">{t('usage.pricing.tierNote')}</p>
              </div>
            ) : (
              <div className="usage-price-notes">
                <p className="usage-price-cost-preview">{t('usage.pricing.rateNote')}</p>
                <p className="usage-price-tier-note">{t('usage.pricing.tierNote')}</p>
              </div>
            )}
          </div>

          <footer className="usage-price-drawer-footer">
            {deletableDrawerPrice && editingRow && editingRowMeta ? (
              <button
                type="button"
                className="danger-button compact-button usage-price-drawer-delete"
                disabled={saving}
                onClick={() => void deletePrice(editingRow, editingRowMeta, deletableDrawerPrice)}
              >
                <Trash2 size={14} aria-hidden="true" />
                <span>{t('usage.pricing.deleteAction')}</span>
              </button>
            ) : <span />}
            <div className="usage-price-drawer-actions">
              <button
                type="button"
                className="secondary-button compact-button"
                disabled={saving}
                onClick={() => void requestCloseDrawer()}
              >
                {t('common.cancel')}
              </button>
              {showSaveAndNext ? (
                <button
                  type="button"
                  className="secondary-button compact-button"
                  disabled={saving || !isDirty || !nextUnpricedRow}
                  onClick={() => void savePrice(true)}
                >
                  {t('usage.pricing.saveAndNext')}
                </button>
              ) : null}
              <button
                type="submit"
                className="primary-button compact-button"
                disabled={saving || (!draft.isNew && !isDirty)}
              >
                <span className="stable-label-stack">
                  <span>{saving ? t('usage.pricing.saving') : t('common.save')}</span>
                  <span className="stable-label-ghost" aria-hidden="true">{t('common.save')}</span>
                  <span className="stable-label-ghost" aria-hidden="true">{t('usage.pricing.saving')}</span>
                </span>
              </button>
            </div>
          </footer>
        </Dialog>
      ) : null}

      {/* Zone 4b: Sync Preview Modal */}
      {syncPreview ? (
        <Dialog
          className="usage-price-sync-dialog"
          labelledBy="usage-price-sync-title"
          initialFocusRef={syncSearchInputRef}
          onClose={closeSyncPreview}
          closeDisabled={applyingSync}
        >
          <header className="usage-price-sync-header">
            <div className="usage-price-sync-heading">
              <h2 id="usage-price-sync-title">{t('usage.pricing.syncPreview')}</h2>
              <a href={syncPreview.sourceUrl} target="_blank" rel="noreferrer">{syncPreview.source}</a>
            </div>
            <div className="usage-price-sync-header-right">
              <div className="usage-price-sync-counts" role="group" aria-label={t('usage.pricing.syncPreview')}>
                <button
                  type="button"
                  className={`filter-chip usage-price-sync-count is-matched${syncTab === 'matched' ? ' active' : ''}`}
                  aria-pressed={syncTab === 'matched'}
                  onClick={() => setSyncTab('matched')}
                >
                  <b>{syncDrafts.length}</b>
                  <span>{t('usage.pricing.matchedLabel')}</span>
                </button>
                <button
                  type="button"
                  className={`filter-chip usage-price-sync-count is-unmatched${syncTab === 'unmatched' ? ' active' : ''}`}
                  aria-pressed={syncTab === 'unmatched'}
                  disabled={syncPreview.unmatched.length === 0}
                  onClick={() => setSyncTab((cur) => (cur === 'unmatched' ? 'matched' : 'unmatched'))}
                >
                  <b>{syncPreview.unmatched.length}</b>
                  <span>{t('usage.pricing.unmatchedLabel')}</span>
                </button>
              </div>
              <button
                type="button"
                className="icon-button quiet"
                aria-label={t('common.close')}
                disabled={applyingSync}
                onClick={closeSyncPreview}
              >
                <X size={16} aria-hidden="true" />
              </button>
            </div>
          </header>

          <p className="usage-price-sync-note">{t('usage.pricing.syncNote')}</p>

          <div className="usage-price-sync-controls">
            <Checkbox
              size="sm"
              label={t('usage.pricing.selectAll')}
              checked={allVisibleSyncSelected}
              indeterminate={someVisibleSyncSelected}
              disabled={applyingSync || syncTab === 'unmatched' || !filteredSyncEntries.length}
              onChange={(e) => toggleAllVisibleSyncSelected(e.currentTarget.checked)}
            />
            <SearchInput
              ref={syncSearchInputRef}
              size="compact"
              containerClassName="usage-price-sync-search"
              value={syncSearch}
              onChange={setSyncSearch}
              disabled={applyingSync}
              placeholder={t('usage.pricing.syncSearchPlaceholder')}
              aria-label={t('usage.pricing.syncSearchPlaceholder')}
            />
            <span className="usage-price-sync-selected">
              <span className="stable-label-stack align-end usage-price-tabular">
                <span>
                  {t('usage.pricing.bulkSelected', { selected: selectedSyncCount, matched: syncDrafts.length })}
                </span>
                <span className="stable-label-ghost" aria-hidden="true">
                  {t('usage.pricing.bulkSelected', {
                    selected: Math.max(88, syncDrafts.length),
                    matched: Math.max(88, syncDrafts.length),
                  })}
                </span>
              </span>
            </span>
          </div>

          <div className="usage-price-sync-list">
            {syncTab === 'unmatched' ? (
              filteredUnmatchedModels.length > 0 ? (
                <ul className="usage-price-sync-unmatched-list" aria-label={t('usage.pricing.unmatchedLabel')}>
                  {filteredUnmatchedModels.map((model) => (
                    <li key={model} className="usage-price-sync-unmatched-item" title={model}>
                      <code>{model}</code>
                    </li>
                  ))}
                </ul>
              ) : (
                <EmptyState variant="compact" className="usage-empty">
                  {t('usage.pricing.noMatch', { keyword: syncSearch.trim() })}
                </EmptyState>
              )
            ) : (
              <>
                {filteredSyncEntries.map(({ item, index }) => (
                  <div className="usage-price-sync-row" key={item.price.model} data-selected={item.selected}>
                    <label className="usage-price-sync-identity">
                      <Checkbox
                        size="sm"
                        checked={item.selected}
                        disabled={applyingSync}
                        onChange={(e) => updateSyncDraft(index, { selected: e.currentTarget.checked })}
                      />
                      <span>
                        <strong title={item.price.model}>{item.price.model}</strong>
                        <small title={item.price.sourceModelId}>{item.price.sourceModelId}</small>
                      </span>
                    </label>
                    {RATE_FIELDS.map((field) => {
                      const showCurrent = Boolean(item.existingPrice) && syncFieldDiffers(item, field.key);
                      const existingValue = item.existingPrice
                        ? (isOptionalRateUnconfigured(item.existingPrice, field.key)
                          ? '—'
                          : formatRate(item.existingPrice[field.key]))
                        : '';
                      const currentText = showCurrent ? t('usage.pricing.previous', { value: existingValue }) : '';
                      return (
                        <label key={field.key} className="usage-price-sync-field">
                          <span>{t(field.labelKey)}</span>
                          <input
                            type="number"
                            min="0"
                            step="any"
                            value={item[field.key]}
                            disabled={applyingSync}
                            onChange={(e) => updateSyncDraft(index, { [field.key]: e.currentTarget.value })}
                          />
                          <small
                            className={`usage-price-sync-current${showCurrent ? '' : ' is-hidden'}`}
                            title={showCurrent ? currentText : undefined}
                            aria-hidden={!showCurrent || undefined}
                          >
                            {showCurrent ? currentText : '\u00a0'}
                          </small>
                        </label>
                      );
                    })}
                  </div>
                ))}
                {!syncDrafts.length ? (
                  <EmptyState variant="compact" className="usage-empty">
                    {t('usage.pricing.syncNoMatches')}
                  </EmptyState>
                ) : !filteredSyncEntries.length ? (
                  <EmptyState variant="compact" className="usage-empty">
                    {t('usage.pricing.noMatch', { keyword: syncSearch.trim() })}
                  </EmptyState>
                ) : null}
              </>
            )}
          </div>

          <footer className="usage-price-sync-footer">
            <button
              type="button"
              className="secondary-button"
              disabled={applyingSync}
              onClick={closeSyncPreview}
            >
              {t('common.cancel')}
            </button>
            <button
              type="button"
              className="primary-button"
              disabled={applyingSync || !selectedSyncCount}
              onClick={() => void applySyncPrices()}
            >
              <span className="stable-label-stack usage-price-tabular">
                <span>
                  {applyingSync
                    ? t('usage.pricing.saving')
                    : t('usage.pricing.applySelected', { count: selectedSyncCount })}
                </span>
                <span className="stable-label-ghost" aria-hidden="true">
                  {t('usage.pricing.applySelected', { count: 999 })}
                </span>
                <span className="stable-label-ghost" aria-hidden="true">
                  {t('usage.pricing.saving')}
                </span>
              </span>
            </button>
          </footer>
        </Dialog>
      ) : null}
    </section>
  );
}
