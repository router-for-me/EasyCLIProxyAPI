import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  ArrowDown, ArrowUp, Check, CheckCircle2, ChevronDown, ChevronRight, Download, Edit3,
  FolderMinus, FolderOpen, FolderPlus, Gauge, KeyRound, LayoutDashboard, LayoutGrid, List,
  LoaderCircle, Plus, RefreshCw, RotateCw, Rows3, Search, ShieldAlert, Sliders, Trash2, Unplug, Upload, X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import type { AccountSwitchCategoryFilter } from '../navigation';
import { Checkbox } from '../components/Checkbox';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { registerOverlay } from '../components/overlayStack';
import { Select } from '../components/Select';
import { Tabs, type TabItem } from '../components/Tabs';
import { copyTextToClipboard } from '../services/clipboard';
import { readStorage, writeStorage } from '../services/storage';
import {
  accountSwitchApi, PLATFORM_VISUAL_META, type AccountGroup, type AccountSummary,
  type AccountSwitchCatalog, type PlatformRuntimeStatus, type SwitchAccountOptions, type SwitchPlatformId,
} from '../services/accountSwitch';
import {
  AddAccountDialog, AssignGroupDialog, DeleteConfirmDialog, EditAccountMetaDialog,
  ExportJsonDialog, ManageGroupsDialog, SwitchAccountDialog,
} from './accountSwitch/AccountSwitchDialogs';
import { AccountSwitchOverview } from './accountSwitch/AccountSwitchOverview';
import {
  SwitchQuickSettingsPopover, getPlatformSwitchPreferences, loadQuickSettingsMap, resolveSwitchOptions,
  saveQuickSettingsMap, type PlatformSwitchPreferences, type QuickSettingsMap,
} from './accountSwitch/SwitchQuickSettingsPopover';
import {
  cx, errorText, formatRelativeTime, isProxyMode, normalizeTimestampMs,
  sortAccountSummaries, toggleListValue, toggleSetValue, type AccountSortBy, type AccountSortDir,
} from './accountSwitch/AccountSwitchHelpers';
import {
  AccountExpiryPill, AccountExpiryStack, CompactQuotaPills, CopyMiniButton,
  PlatformBrandSlot, QuotaMeterGrid, SwitchCtaButton, TierPill,
} from './accountSwitch/AccountSwitchParts';
import './accountSwitch/shell.css';
import './accountSwitch/overview.css';
import './accountSwitch/accounts.css';
import './accountSwitch/dialogs.css';

type ActiveView = 'overview' | SwitchPlatformId;
type LayoutMode = 'compact' | 'list' | 'cards';
type ModalState =
  | null
  | { kind: 'add'; platform: SwitchPlatformId; tab: 'local' | 'oauth' | 'cpa' | 'json'; allowPlatformSelect?: boolean }
  | { kind: 'switch'; platform: SwitchPlatformId; account: AccountSummary }
  | { kind: 'edit'; account: AccountSummary }
  | { kind: 'groups' }
  | { kind: 'delete'; platform: SwitchPlatformId; accounts: AccountSummary[] }
  | { kind: 'assignGroup' }
  | { kind: 'export'; platformName: string; filePrefix: string; jsonContent: string };

const VIEW_MODE_KEY = 'cpa-gui.account-switch.layout-mode.v3';

const SORT_OPTIONS: ReadonlyArray<readonly [AccountSortBy, string]> = [
  ['default', 'accountSwitch.sort.default'],
  ['quota', 'accountSwitch.sort.quota'],
  ['expires_at', 'accountSwitch.sort.expiresAt'],
  ['last_used', 'accountSwitch.sort.lastUsed'],
  ['label', 'accountSwitch.sort.label'],
];

const VIEW_MODES: ReadonlyArray<readonly [LayoutMode, string, ReactNode]> = [
  ['cards', 'accountSwitch.view.cards', <LayoutGrid size={14} aria-hidden="true" />],
  ['list', 'accountSwitch.view.list', <List size={14} aria-hidden="true" />],
  ['compact', 'accountSwitch.view.compact', <Rows3 size={14} aria-hidden="true" />],
];

const TABLE_COLUMNS: ReadonlyArray<readonly [string, React.CSSProperties?]> = [
  ['accountSwitch.table.account'],
  ['accountSwitch.table.plan', { width: 86 }],
  ['accountSwitch.table.quota', { minWidth: 210 }],
  ['accountSwitch.table.expires', { minWidth: 138 }],
  ['accountSwitch.table.lastUsed', { width: 88 }],
  ['accountSwitch.table.actions', { minWidth: 220, textAlign: 'right' }],
];

const InlineAlert = ({
  tone, role, title, icon, heading, subtext, action, onDismiss, closeLabel,
}: {
  tone: 'warning' | 'info'; role?: 'alert' | 'status'; title?: string; icon: ReactNode;
  heading: string; subtext?: string; action?: ReactNode; onDismiss?: () => void; closeLabel?: string;
}) => (
  <div className={`fd-inline-alert is-${tone}`} role={role} title={title}>
    {icon}
    <span className="fd-inline-alert-copy"><strong>{heading}</strong>{subtext ? <small>{subtext}</small> : null}</span>
    {action}
    {onDismiss ? <button type="button" className="fd-card-icon" aria-label={closeLabel} onClick={onDismiss}><X size={13} aria-hidden="true" /></button> : null}
  </div>
);

export function AccountSwitchPage({ remoteCpaActive = false }: { remoteCpaActive?: boolean }) {
  const { locale, t } = useI18n();
  const mask = usePrivacyMask();

  const [catalog, setCatalog] = useState<AccountSwitchCatalog | null>(null);
  const [accountsByPlatform, setAccountsByPlatform] = useState<Partial<Record<SwitchPlatformId, AccountSummary[]>>>({});
  const [activeView, setActiveView] = useState<ActiveView>('overview');
  const [overviewCategory, setOverviewCategory] = useState<AccountSwitchCategoryFilter>('all');
  const [groups, setGroups] = useState<AccountGroup[]>([]);
  const [loading, setLoading] = useState(true);
  const [refreshingAll, setRefreshingAll] = useState(false);
  const [refreshingPlatformId, setRefreshingPlatformId] = useState<SwitchPlatformId | null>(null);
  const [quotaBusyIds, setQuotaBusyIds] = useState<Set<string>>(() => new Set());
  const [switchingAccountId, setSwitchingAccountId] = useState<string | null>(null);
  const [capturingPlatformId, setCapturingPlatformId] = useState<SwitchPlatformId | null>(null);
  const [decouplingPlatform, setDecouplingPlatform] = useState<SwitchPlatformId | null>(null);
  const [restarting, setRestarting] = useState(false);
  const [copiedAccountId, setCopiedAccountId] = useState<string | null>(null);
  const [dismissedLocalNotice, setDismissedLocalNotice] = useState<Set<string>>(() => new Set());
  const [dismissedExpiredNotice, setDismissedExpiredNotice] = useState<Set<string>>(() => new Set());
  const [notice, setNotice] = useState<{ level: 'success' | 'error' | 'info'; text: string } | null>(null);
  const [quickSettingsMap, setQuickSettingsMap] = useState<QuickSettingsMap>(() => loadQuickSettingsMap());

  const [platformMenuOpen, setPlatformMenuOpen] = useState(false);
  const platformMenuRef = useRef<HTMLDivElement | null>(null);
  const [filterPopoverOpen, setFilterPopoverOpen] = useState(false);
  const filterPopoverRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const [search, setSearch] = useState('');
  const [groupFilter, setGroupFilter] = useState('all');
  const [selectedTags, setSelectedTags] = useState<string[]>([]);
  const [selectedPlans, setSelectedPlans] = useState<string[]>([]);
  const [groupByTag, setGroupByTag] = useState(false);
  const [collapsedTagGroups, setCollapsedTagGroups] = useState<Set<string>>(() => new Set());
  const [sortBy, setSortBy] = useState<AccountSortBy>('default');
  const [sortDir, setSortDir] = useState<AccountSortDir>('desc');
  const [layoutMode, setLayoutMode] = useState<LayoutMode>(() => {
    const saved = readStorage(VIEW_MODE_KEY);
    return saved === 'compact' || saved === 'list' || saved === 'cards' ? saved : 'cards';
  });
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [inlineRenameId, setInlineRenameId] = useState<string | null>(null);
  const [inlineRenameValue, setInlineRenameValue] = useState('');
  const [modal, setModal] = useState<ModalState>(null);
  const [modalBusy, setModalBusy] = useState(false);

  const selectedPlatform: SwitchPlatformId | null = activeView === 'overview' ? null : activeView;
  const notifyError = useCallback((err: unknown) => setNotice({ level: 'error', text: errorText(err) }), []);
  const platformById = useMemo(() => new Map((catalog?.platforms ?? []).map((p) => [p.platform, p])), [catalog]);
  const groupById = useMemo(() => new Map(groups.map((g) => [g.id, g])), [groups]);
  const activeStatus = selectedPlatform ? platformById.get(selectedPlatform) : undefined;
  const activePreferences = useMemo(() => getPlatformSwitchPreferences(quickSettingsMap, selectedPlatform), [quickSettingsMap, selectedPlatform]);

  const handleUpdateQuickSettings = useCallback((patch: Partial<PlatformSwitchPreferences>) => {
    const key = selectedPlatform ?? '__global__';
    setQuickSettingsMap((prev) => {
      const next: QuickSettingsMap = { ...prev, [key]: { ...getPlatformSwitchPreferences(prev, selectedPlatform), ...patch } };
      saveQuickSettingsMap(next);
      return next;
    });
  }, [selectedPlatform]);

  const updateLayoutMode = (next: LayoutMode) => {
    setLayoutMode(next);
    writeStorage(VIEW_MODE_KEY, next);
  };

  useEffect(() => {
    if (!notice || notice.level !== 'success') return undefined;
    const timer = window.setTimeout(() => setNotice(null), 5000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (!platformMenuOpen && !filterPopoverOpen) return;
    const unregister = registerOverlay({ kind: 'popover', onEscape: () => { setPlatformMenuOpen(false); setFilterPopoverOpen(false); } });
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (platformMenuOpen && !platformMenuRef.current?.contains(target)) setPlatformMenuOpen(false);
      if (filterPopoverOpen && !filterPopoverRef.current?.contains(target)) setFilterPopoverOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => { unregister(); document.removeEventListener('mousedown', onPointerDown); };
  }, [platformMenuOpen, filterPopoverOpen]);

  useEffect(() => {
    if (!selectedPlatform) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== '/' || event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName?.toLowerCase();
      if (tag === 'input' || tag === 'textarea' || tag === 'select' || target?.isContentEditable) return;
      event.preventDefault();
      searchInputRef.current?.focus();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [selectedPlatform]);

  const loadPlatformAccounts = useCallback(async (platform: SwitchPlatformId) => {
    setRefreshingPlatformId(platform);
    try {
      const payload = await accountSwitchApi.listAccounts(platform);
      setAccountsByPlatform((prev) => ({ ...prev, [platform]: payload.accounts }));
      setGroups(payload.groups);
      setCatalog((prev) =>
        prev ? { ...prev, groups: payload.groups, platforms: prev.platforms.map((item) => (item.platform === platform ? payload.status : item)) } : prev,
      );
      return payload;
    } catch (err) {
      notifyError(err);
      return null;
    } finally {
      setRefreshingPlatformId((curr) => (curr === platform ? null : curr));
    }
  }, [notifyError]);

  const loadCatalogAndAccounts = useCallback(async () => {
    setRefreshingAll(true);
    try {
      const data = await accountSwitchApi.getCatalog();
      setCatalog(data);
      setGroups(data.groups);
      const payloads = await Promise.all(
        data.platforms.filter((p) => p.accountCount > 0).map((p) => accountSwitchApi.listAccounts(p.platform).catch(() => null)),
      );
      setAccountsByPlatform((prev) => {
        const next: Partial<Record<SwitchPlatformId, AccountSummary[]>> = { ...prev };
        for (const p of data.platforms) if (p.accountCount === 0 && !(p.platform in next)) next[p.platform] = [];
        for (const payload of payloads) if (payload) next[payload.platform] = payload.accounts;
        return next;
      });
    } catch (err) {
      notifyError(err);
    } finally {
      setRefreshingAll(false);
      setLoading(false);
    }
  }, [notifyError]);

  useEffect(() => { void loadCatalogAndAccounts(); }, [loadCatalogAndAccounts]);

  const navigateToView = useCallback((next: ActiveView) => {
    setActiveView(next);
    setPlatformMenuOpen(false);
    setFilterPopoverOpen(false);
    setSelectedIds(new Set());
    setSelectedTags([]);
    setSelectedPlans([]);
    setGroupByTag(false);
    setGroupFilter('all');
    setSearch('');
    setInlineRenameId(null);
    if (next !== 'overview') void loadPlatformAccounts(next);
  }, [loadPlatformAccounts]);

  const currentAccounts = useMemo(() => (selectedPlatform ? accountsByPlatform[selectedPlatform] ?? [] : []), [accountsByPlatform, selectedPlatform]);

  const expiredRefreshableIds = useMemo(() => {
    const now = Date.now();
    return currentAccounts.filter((acc) => {
      if (!acc.hasRefreshToken) return false;
      const ms = normalizeTimestampMs(acc.tokenExpiresAt);
      return ms !== null && ms <= now;
    }).map((acc) => acc.id);
  }, [currentAccounts]);

  const { quickNavPlatforms, cliPlatforms, idePlatforms } = useMemo(() => {
    const all = catalog?.platforms ?? [];
    return {
      quickNavPlatforms: all.filter((item) => item.accountCount > 0 || item.platform === selectedPlatform),
      cliPlatforms: all.filter((item) => item.category === 'official-cli'),
      idePlatforms: all.filter((item) => item.category === 'ai-ide'),
    };
  }, [catalog, selectedPlatform]);

  const { allTags, allPlans, currentGroupCounts } = useMemo(() => {
    const tags = new Set<string>();
    const plans = new Set<string>();
    const counts = new Map<string, number>();
    for (const acc of currentAccounts) {
      for (const tag of acc.tags) tags.add(tag);
      const plan = acc.planType?.trim();
      if (plan) plans.add(plan);
      if (acc.groupId) counts.set(acc.groupId, (counts.get(acc.groupId) ?? 0) + 1);
    }
    return { allTags: [...tags].sort(), allPlans: [...plans].sort(), currentGroupCounts: counts };
  }, [currentAccounts]);

  const groupCounts = useMemo(() => {
    const counts: Record<string, number> = {};
    for (const list of Object.values(accountsByPlatform)) {
      for (const acc of list ?? []) if (acc.groupId) counts[acc.groupId] = (counts[acc.groupId] ?? 0) + 1;
    }
    return counts;
  }, [accountsByPlatform]);

  const activeFilterCount = selectedPlans.length + selectedTags.length + (groupByTag ? 1 : 0);

  const filteredAccounts = useMemo(() => {
    const q = search.trim().toLowerCase();
    const matched = currentAccounts.filter((acc) => {
      if (groupFilter === 'ungrouped' ? acc.groupId : groupFilter !== 'all' && acc.groupId !== groupFilter) return false;
      if (selectedTags.length > 0 && !selectedTags.some((tag) => acc.tags.includes(tag))) return false;
      if (selectedPlans.length > 0 && (!acc.planType || !selectedPlans.includes(acc.planType.trim()))) return false;
      if (q) {
        const hay = `${acc.label} ${acc.email ?? ''} ${acc.accountId ?? ''} ${acc.notes ?? ''} ${acc.planType ?? ''} ${acc.tags.join(' ')}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    return sortAccountSummaries(matched, sortBy, sortDir);
  }, [currentAccounts, groupFilter, selectedTags, selectedPlans, search, sortBy, sortDir]);

  const groupedByTagSections = useMemo(() => {
    if (!groupByTag) return null;
    const untaggedKey = '__untagged__';
    const map = new Map<string, AccountSummary[]>();
    const push = (key: string, acc: AccountSummary) => {
      const list = map.get(key);
      if (list) list.push(acc);
      else map.set(key, [acc]);
    };
    for (const acc of filteredAccounts) {
      if (acc.tags.length === 0) push(untaggedKey, acc);
      else for (const tag of acc.tags) push(tag, acc);
    }
    return [...map.keys()]
      .sort((a, b) => (a === untaggedKey ? 1 : b === untaggedKey ? -1 : a.localeCompare(b)))
      .map((key) => ({ key, label: key === untaggedKey ? t('accountSwitch.filter.untagged') : `#${key}`, accounts: map.get(key) ?? [] }));
  }, [groupByTag, filteredAccounts, t]);

  const { allFilteredSelected, someFilteredSelected } = useMemo(() => {
    let selected = 0;
    for (const acc of filteredAccounts) if (selectedIds.has(acc.id)) selected += 1;
    return {
      allFilteredSelected: filteredAccounts.length > 0 && selected === filteredAccounts.length,
      someFilteredSelected: selected > 0 && selected < filteredAccounts.length,
    };
  }, [filteredAccounts, selectedIds]);

  const toggleSelectAll = () => setSelectedIds(allFilteredSelected ? new Set() : new Set(filteredAccounts.map((item) => item.id)));

  const handleCopyAccount = useCallback(async (account: AccountSummary) => {
    const value = account.email || account.label;
    await copyTextToClipboard(value).catch(() => undefined);
    setCopiedAccountId(account.id);
    setNotice({ level: 'success', text: t('accountSwitch.msg.copiedEmail', { label: mask.text(value) }) });
    window.setTimeout(() => setCopiedAccountId((curr) => (curr === account.id ? null : curr)), 1600);
  }, [t, mask]);

  const handleCommitInlineRename = async (account: AccountSummary) => {
    const trimmed = inlineRenameValue.trim();
    setInlineRenameId(null);
    if (!selectedPlatform || !trimmed || trimmed === account.label) return;
    try {
      await accountSwitchApi.updateMeta(selectedPlatform, account.id, { label: trimmed });
      setNotice({ level: 'success', text: t('accountSwitch.msg.aliasUpdated') });
      await loadPlatformAccounts(selectedPlatform);
    } catch (err) { notifyError(err); }
  };

  const handleDecoupleProxy = async (platform: SwitchPlatformId) => {
    setDecouplingPlatform(platform);
    setNotice(null);
    try {
      const result = await accountSwitchApi.decoupleProxy(platform);
      setCatalog((prev) => prev ? { ...prev, platforms: prev.platforms.map((item) => (item.platform === platform ? result.status : item)) } : prev);
      setNotice({ level: 'success', text: t('accountSwitch.msg.decoupled', { platform: result.status.displayName }) });
    } catch (err) { notifyError(err); }
    finally { setDecouplingPlatform(null); }
  };

  const handleQuickCaptureLocal = async (platform: SwitchPlatformId) => {
    setCapturingPlatformId(platform);
    setNotice(null);
    try {
      const captured = await accountSwitchApi.importLocal(platform);
      setNotice({ level: 'success', text: t('accountSwitch.msg.importedLocal', { label: mask.text(captured.label) }) });
      await loadPlatformAccounts(platform);
    } catch (err) { notifyError(err); }
    finally { setCapturingPlatformId((curr) => (curr === platform ? null : curr)); }
  };

  const executeSwitch = useCallback(async (platform: SwitchPlatformId, account: AccountSummary, options: SwitchAccountOptions) => {
    const status = platformById.get(platform);
    if (!status) return;
    setSwitchingAccountId(account.id);
    setNotice(null);
    try {
      const result = await accountSwitchApi.switchAccount(platform, account.id, options);
      const syncSummary = result.syncResults.filter((s) => s.status === 'synced').map((s) => s.target).join(', ');
      const baseMsg = t(result.decoupledProxy ? 'accountSwitch.msg.switchedDecoupled' : 'accountSwitch.msg.switched', {
        platform: status.displayName, label: mask.text(account.label),
      });
      setNotice({ level: 'success', text: syncSummary ? `${baseMsg} (+ ${syncSummary})` : baseMsg });
      setModal((curr) => (curr?.kind === 'switch' ? null : curr));
      await loadPlatformAccounts(platform);
    } catch (err) { notifyError(err); }
    finally { setSwitchingAccountId(null); }
  }, [platformById, loadPlatformAccounts, mask, t, notifyError]);

  const handleRequestSwitch = useCallback((platform: SwitchPlatformId, account: AccountSummary, forceDialog = false) => {
    if (switchingAccountId !== null) return;
    const status = platformById.get(platform);
    if (!status) return;
    const pref = getPlatformSwitchPreferences(quickSettingsMap, platform);
    if (forceDialog || pref.confirmBeforeSwitch) return setModal({ kind: 'switch', platform, account });
    void executeSwitch(platform, account, resolveSwitchOptions(status, account, pref));
  }, [platformById, executeSwitch, quickSettingsMap, switchingAccountId]);

  const handleRefreshQuota = async (platform: SwitchPlatformId, ids?: string[]) => {
    const targetIds = ids?.length ? ids : (accountsByPlatform[platform] ?? []).map((a) => a.id);
    if (targetIds.length === 0) return;
    setQuotaBusyIds((prev) => new Set([...prev, ...targetIds]));
    setRefreshingPlatformId(platform);
    try {
      const res = await accountSwitchApi.refreshQuota(platform, targetIds);
      await loadPlatformAccounts(platform);
      const failedAll = res.errors.length > 0 && res.updated.length === 0;
      setNotice({ level: failedAll ? 'error' : 'success', text: failedAll ? res.errors[0] : t('accountSwitch.msg.quotaRefreshed', { count: res.updated.length }) });
    } catch (err) { notifyError(err); }
    finally {
      setQuotaBusyIds((prev) => { const next = new Set(prev); targetIds.forEach((id) => next.delete(id)); return next; });
      setRefreshingPlatformId((curr) => (curr === platform ? null : curr));
    }
  };

  const handleOpenExportDialog = async (platform: SwitchPlatformId, explicitIds?: string[]) => {
    try {
      const ids = explicitIds?.length ? explicitIds : selectedIds.size > 0 ? [...selectedIds] : undefined;
      const jsonContent = await accountSwitchApi.exportJson(platform, ids);
      setModal({ kind: 'export', platformName: platformById.get(platform)?.displayName ?? platform, filePrefix: platform, jsonContent });
    } catch (err) { notifyError(err); }
  };

  const handleConfirmDelete = async () => {
    if (modal?.kind !== 'delete') return;
    setModalBusy(true);
    try {
      const ids = modal.accounts.map((a) => a.id);
      const count = await accountSwitchApi.deleteAccounts(modal.platform, ids);
      setSelectedIds((prev) => { const next = new Set(prev); ids.forEach((id) => next.delete(id)); return next; });
      setNotice({ level: 'success', text: t('accountSwitch.msg.deleted', { count }) });
      const targetPlat = modal.platform;
      setModal(null);
      await loadPlatformAccounts(targetPlat);
    } catch (err) { notifyError(err); }
    finally { setModalBusy(false); }
  };

  const assignSelectedToGroup = async (groupId: string | null, createdName?: string) => {
    if (!selectedPlatform || selectedIds.size === 0) return;
    setModalBusy(true);
    try {
      let targetId = groupId;
      let targetName = groupId ? groupById.get(groupId)?.name ?? '' : '';
      if (createdName) {
        const nextGroups = await accountSwitchApi.manageGroups({ action: 'create', name: createdName, color: '#3b82f6' });
        setGroups(nextGroups);
        const created = nextGroups[nextGroups.length - 1];
        if (!created) return;
        targetId = created.id;
        targetName = created.name;
      }
      const ids = [...selectedIds];
      await Promise.all(ids.map((id) => accountSwitchApi.updateMeta(selectedPlatform, id, { groupId: targetId })));
      setModal(null);
      setSelectedIds(new Set());
      setNotice({
        level: 'success',
        text: targetId ? t('accountSwitch.msg.groupAssigned', { count: ids.length, group: targetName }) : t('accountSwitch.msg.groupRemoved', { count: ids.length }),
      });
      await loadPlatformAccounts(selectedPlatform);
    } catch (err) { notifyError(err); }
    finally { setModalBusy(false); }
  };

  const handleRestartClient = async (platform: SwitchPlatformId) => {
    const status = platformById.get(platform);
    if (!status) return;
    setRestarting(true);
    try {
      await accountSwitchApi.restartClient(platform);
      setNotice({ level: 'success', text: t('accountSwitch.msg.restarted', { platform: status.displayName }) });
      await loadPlatformAccounts(platform);
    } catch (err) { notifyError(err); }
    finally { setRestarting(false); }
  };

  const renderAccountNameCell = (account: AccountSummary) => {
    const displayLabel = mask.text(account.label);
    if (inlineRenameId === account.id) {
      return (
        <input
          type="text"
          className="fd-inline-rename-input"
          value={inlineRenameValue}
          autoFocus
          onChange={(e) => setInlineRenameValue(e.target.value)}
          onBlur={() => void handleCommitInlineRename(account)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
            if (e.key === 'Enter') { e.preventDefault(); void handleCommitInlineRename(account); }
            else if (e.key === 'Escape') { e.stopPropagation(); setInlineRenameId(null); }
          }}
        />
      );
    }
    return (
      <div className="fd-name-group">
        <span
          className="fd-card-email"
          title={`${displayLabel} · ${t('accountSwitch.actions.doubleClickRename')}`}
          onDoubleClick={() => { setInlineRenameId(account.id); setInlineRenameValue(account.label); }}
        >
          {displayLabel}
        </span>
        <CopyMiniButton copied={copiedAccountId === account.id} onClick={() => void handleCopyAccount(account)} t={t} />
      </div>
    );
  };

  const renderIconActions = (platform: SwitchPlatformId, account: AccountSummary) => {
    const busyQuota = quotaBusyIds.has(account.id);
    return (
      <div className="fd-card-icon-group">
        {(
          [
            ['refresh', 'accountSwitch.actions.refreshQuota', false, busyQuota, <RotateCw size={13} className={busyQuota ? 'spin' : ''} aria-hidden="true" />, () => void handleRefreshQuota(platform, [account.id])],
            ['edit', 'accountSwitch.actions.editMeta', false, false, <Edit3 size={13} aria-hidden="true" />, () => setModal({ kind: 'edit', account })],
            ['export', 'accountSwitch.actions.exportSingle', false, false, <Upload size={13} aria-hidden="true" />, () => void handleOpenExportDialog(platform, [account.id])],
            ['delete', 'accountSwitch.actions.delete', true, false, <Trash2 size={13} aria-hidden="true" />, () => setModal({ kind: 'delete', platform, accounts: [account] })],
          ] as const
        ).map(([key, labelKey, danger, disabled, icon, onClick]) => {
          const label = t(labelKey);
          return <button key={key} type="button" className={cx('fd-card-icon', danger && 'is-danger')} title={label} aria-label={label} disabled={disabled} onClick={onClick}>{icon}</button>;
        })}
      </div>
    );
  };

  const renderSwitchCta = (platform: SwitchPlatformId, account: AccountSummary) => (
    <SwitchCtaButton isActive={account.isActive} isSwitching={switchingAccountId === account.id} disabled={switchingAccountId !== null} onSwitch={(shift) => handleRequestSwitch(platform, account, shift)} t={t} />
  );

  const renderAccountCheck = (account: AccountSummary) => (
    <Checkbox className="fd-check" checked={selectedIds.has(account.id)} onChange={() => setSelectedIds((p) => toggleSetValue(p, account.id))} aria-label={mask.text(account.label)} />
  );

  const renderAccountsCollection = (platform: SwitchPlatformId, accounts: AccountSummary[]) => {
    if (layoutMode === 'cards') {
      return (
        <div className="fd-cards-grid">
          {accounts.map((account) => {
            const groupObj = account.groupId ? groupById.get(account.groupId) : undefined;
            return (
              <article key={account.id} data-account-id={account.id} className={cx('surface-card fd-account-card', account.isActive && 'is-active', selectedIds.has(account.id) && 'is-selected')}>
                <div className="fd-card-head">
                  {renderAccountCheck(account)}
                  {renderAccountNameCell(account)}
                  <TierPill planType={account.planType} />
                </div>
                {groupObj || account.tags.length > 0 || account.notes ? (
                  <div className="fd-card-meta-row" title={account.notes ?? undefined}>
                    {groupObj ? <span className="fd-meta-group">{groupObj.name}</span> : null}
                    {account.tags.slice(0, 2).map((tag) => (
                      <button key={tag} type="button" className="fd-meta-tag" onClick={() => setSelectedTags((p) => toggleListValue(p, tag))}>#{tag}</button>
                    ))}
                    {!groupObj && account.tags.length === 0 && account.notes ? <span className="fd-card-note">{account.notes}</span> : null}
                  </div>
                ) : null}
                <div className="fd-card-meters">
                  <QuotaMeterGrid metrics={account.lastQuota?.metrics.slice(0, 4) ?? []} locale={locale} t={t} emptyText={account.lastQuota?.error ?? t('accountSwitch.card.noQuota')} />
                </div>
                <AccountExpiryStack account={account} locale={locale} t={t} refreshing={quotaBusyIds.has(account.id)} onRefresh={() => void handleRefreshQuota(platform, [account.id])} dataAccountId={account.id} />
                <div className="fd-card-foot">{renderIconActions(platform, account)}{renderSwitchCta(platform, account)}</div>
              </article>
            );
          })}
        </div>
      );
    }

    if (layoutMode === 'list') {
      return (
        <div className="surface-card fd-table-shell">
          <table className="fd-table">
            <thead>
              <tr>
                <th style={{ width: 38 }}>
                  <Checkbox className="fd-check" checked={allFilteredSelected} indeterminate={someFilteredSelected} onChange={toggleSelectAll} aria-label={t('accountSwitch.selection.selectAll')} />
                </th>
                {TABLE_COLUMNS.map(([labelKey, style]) => <th key={labelKey} style={style}>{t(labelKey)}</th>)}
              </tr>
            </thead>
            <tbody>
              {accounts.map((account) => (
                <tr key={account.id} data-account-id={account.id} className={cx(account.isActive && 'is-active', selectedIds.has(account.id) && 'is-selected')}>
                  <td>{renderAccountCheck(account)}</td>
                  <td><div className="fd-table-account">{account.isActive ? <span className="fd-active-dot" aria-hidden="true" /> : null}{renderAccountNameCell(account)}</div></td>
                  <td>{account.planType ? <TierPill planType={account.planType} /> : '—'}</td>
                  <td><QuotaMeterGrid metrics={account.lastQuota?.metrics.slice(0, 2) ?? []} locale={locale} t={t} variant="table" emptyText="—" /></td>
                  <td><AccountExpiryPill account={account} locale={locale} t={t} refreshing={quotaBusyIds.has(account.id)} onRefresh={() => void handleRefreshQuota(platform, [account.id])} showWhenNone /></td>
                  <td className="fd-card-time">{account.lastUsedAt ? formatRelativeTime(account.lastUsedAt, t) : t('accountSwitch.card.neverUsed')}</td>
                  <td><div className="fd-card-actions is-right">{renderSwitchCta(platform, account)}{renderIconActions(platform, account)}</div></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    }

    return (
      <div className="fd-compact-list">
        {accounts.map((account) => (
          <div key={account.id} data-account-id={account.id} className={cx('surface-card fd-compact-row', account.isActive && 'is-active', selectedIds.has(account.id) && 'is-selected')}>
            {renderAccountCheck(account)}
            {account.isActive ? <span className="fd-active-dot" aria-hidden="true" /> : null}
            {renderAccountNameCell(account)}
            <TierPill planType={account.planType} xs />
            <CompactQuotaPills account={account} locale={locale} t={t} refreshing={quotaBusyIds.has(account.id)} onRefresh={() => void handleRefreshQuota(platform, [account.id])} />
            <div className="fd-card-actions is-right">{renderSwitchCta(platform, account)}{renderIconActions(platform, account)}</div>
          </div>
        ))}
      </div>
    );
  };

  const renderFilterChipGroup = (headingKey: string, values: readonly string[], selected: readonly string[], onToggle: (v: string) => void, prefix = '') => (
    <div className="as-filter-section">
      <span className="as-filter-heading">{t(headingKey)}</span>
      <div className="as-filter-chips">
        {values.map((val) => (
          <button key={val} type="button" className={cx('as-filter-chip', selected.includes(val) && 'is-active')} onClick={() => onToggle(val)}>{prefix}{val}</button>
        ))}
      </div>
    </div>
  );

  const renderModal = () => {
    if (!modal) return null;
    if (modal.kind === 'add') {
      const status = platformById.get(modal.platform);
      if (!status) return null;
      return (
        <AddAccountDialog
          platform={modal.platform}
          status={status}
          platforms={modal.allowPlatformSelect ? catalog?.platforms : undefined}
          onPlatformChange={modal.allowPlatformSelect ? (nextPlatform) => setModal((p) => (p?.kind === 'add' ? { ...p, platform: nextPlatform } : p)) : undefined}
          initialTab={modal.tab}
          remoteCpaActive={remoteCpaActive}
          onClose={() => setModal(null)}
          onImported={(msg) => { setNotice({ level: 'success', text: msg }); setModal(null); void loadCatalogAndAccounts(); }}
        />
      );
    }
    if (modal.kind === 'switch') {
      const status = platformById.get(modal.platform);
      if (!status) return null;
      return (
        <SwitchAccountDialog
          status={status}
          account={modal.account}
          initialOptions={resolveSwitchOptions(status, modal.account, getPlatformSwitchPreferences(quickSettingsMap, modal.platform))}
          busy={switchingAccountId === modal.account.id}
          onClose={() => setModal(null)}
          onConfirm={(options) => void executeSwitch(modal.platform, modal.account, options)}
        />
      );
    }
    if (modal.kind === 'edit' && selectedPlatform) {
      return (
        <EditAccountMetaDialog
          account={modal.account}
          groups={groups}
          availableTags={allTags}
          onClose={() => setModal(null)}
          onSave={async (patch) => {
            await accountSwitchApi.updateMeta(selectedPlatform, modal.account.id, patch);
            setModal(null);
            await loadPlatformAccounts(selectedPlatform);
          }}
        />
      );
    }
    if (modal.kind === 'groups') {
      return (
        <ManageGroupsDialog
          groups={groups}
          groupCounts={groupCounts}
          onClose={() => setModal(null)}
          onChanged={(nextGroups) => { setGroups(nextGroups); if (selectedPlatform) void loadPlatformAccounts(selectedPlatform); }}
        />
      );
    }
    if (modal.kind === 'delete') {
      return <DeleteConfirmDialog accounts={modal.accounts} busy={modalBusy} onClose={() => setModal(null)} onConfirm={() => void handleConfirmDelete()} />;
    }
    if (modal.kind === 'assignGroup' && selectedPlatform) {
      return (
        <AssignGroupDialog
          selectedCount={selectedIds.size}
          groups={groups}
          busy={modalBusy}
          onClose={() => setModal(null)}
          onApply={(groupId) => assignSelectedToGroup(groupId)}
          onCreateAndApply={(name) => assignSelectedToGroup(null, name)}
        />
      );
    }
    if (modal.kind === 'export') {
      return <ExportJsonDialog platformName={modal.platformName} filePrefix={modal.filePrefix} jsonContent={modal.jsonContent} onClose={() => setModal(null)} />;
    }
    return null;
  };

  const showLocalCaptureStrip = Boolean(
    activeStatus && selectedPlatform && activeStatus.localCredential.detected &&
    !activeStatus.localCredential.matchedAccountId && !dismissedLocalNotice.has(selectedPlatform),
  );
  const expiredRefreshing = expiredRefreshableIds.some((id) => quotaBusyIds.has(id));
  const switcherSections: Array<[string, PlatformRuntimeStatus[]]> = [
    [t('accountSwitch.category.officialCli'), cliPlatforms],
    [t('accountSwitch.category.aiIde'), idePlatforms],
  ];

  return (
    <section className="page management-page account-switch-page" aria-label={t('accountSwitch.title')}>
      <header className="fd-topbar">
        <div className="fd-topbar-left">
          <h1>{t('accountSwitch.title')}</h1>
          <span className={`fd-status-chip ${!activeStatus || activeStatus.proxy.mode === 'direct' ? 'is-emerald' : 'is-amber'}`}>
            <i className="fd-live-dot" aria-hidden="true" />
            <span>
              {t(!activeStatus ? 'accountSwitch.offlineReady' : activeStatus.proxy.mode === 'cpa_proxy' ? 'accountSwitch.status.cpaProxy' : activeStatus.proxy.mode === 'custom_proxy' ? 'accountSwitch.status.customProxy' : 'accountSwitch.status.direct')}
            </span>
          </span>
        </div>
        <div className="fd-topbar-actions">
          <SwitchQuickSettingsPopover status={activeStatus} preferences={activePreferences} onUpdate={handleUpdateQuickSettings} />
          <button
            type="button"
            className="fd-ghost-icon"
            title={t('accountSwitch.actions.refreshAll')}
            aria-label={t('accountSwitch.actions.refreshAll')}
            disabled={refreshingAll || refreshingPlatformId !== null}
            onClick={() => void (selectedPlatform ? loadPlatformAccounts(selectedPlatform) : loadCatalogAndAccounts())}
          >
            <RefreshCw size={15} className={refreshingAll || refreshingPlatformId !== null ? 'spin' : ''} aria-hidden="true" />
          </button>
          {!selectedPlatform || activeStatus?.supportsCpaImport ? (
            <button type="button" className="secondary-button compact-button" onClick={() => setModal({ kind: 'add', platform: selectedPlatform ?? 'codex', tab: 'cpa', allowPlatformSelect: !selectedPlatform })}>
              <Download size={14} aria-hidden="true" /><span>{t('accountSwitch.actions.importCpa')}</span>
            </button>
          ) : null}
          <button type="button" className="primary-button compact-button" onClick={() => setModal({ kind: 'add', platform: selectedPlatform ?? 'codex', tab: 'local', allowPlatformSelect: !selectedPlatform })}>
            <Plus size={14} aria-hidden="true" /><span>{t('accountSwitch.actions.addAccount')}</span>
          </button>
        </div>
      </header>

      {catalog ? (
        <div className="as-platform-strip">
          <Tabs
            className="as-platform-pills"
            buttonClassName="as-plat-pill"
            selectedClassName="is-active"
            aria-label={t('accountSwitch.nav.morePlatforms')}
            value={activeView}
            onChange={navigateToView}
            items={[
              {
                value: 'overview' as ActiveView, id: 'as-platform-tab-overview', dataAttrs: { 'data-nav-view': 'overview' },
                label: (<><LayoutDashboard size={14} aria-hidden="true" /><span>{t('accountSwitch.nav.overview')}</span></>),
              },
              ...quickNavPlatforms.map((item): TabItem<ActiveView> => ({
                value: item.platform, id: `as-platform-tab-${item.platform}`, title: PLATFORM_VISUAL_META[item.platform].clientHint,
                dataAttrs: { 'data-platform-id': item.platform },
                label: (
                  <>
                    <PlatformBrandSlot platform={item.platform} size={15} />
                    <span>{item.displayName}</span>
                    {item.accountCount > 0 ? <span className="as-plat-count">{item.accountCount}</span> : null}
                    {item.proxy.mode === 'cpa_proxy' ? <i className="fd-amber-dot" /> : null}
                  </>
                ),
              })),
            ]}
          />
          <div className="fd-switcher" ref={platformMenuRef}>
            <button type="button" className={cx('as-plat-pill as-plat-more', platformMenuOpen && 'is-open')} aria-haspopup="listbox" aria-expanded={platformMenuOpen} onClick={() => setPlatformMenuOpen((p) => !p)}>
              <span>{t('accountSwitch.nav.morePlatforms')}</span><ChevronDown size={13} aria-hidden="true" />
            </button>
            {platformMenuOpen ? (
              <div className="fd-switcher-popover" role="listbox">
                {switcherSections.map(([heading, items], idx) => (
                  <div key={heading}>
                    {idx > 0 ? <div className="fd-switcher-divider" /> : null}
                    <div className="fd-switcher-group">
                      <div className="fd-switcher-heading">{heading} ({items.length})</div>
                      {items.map((item) => {
                        const isActive = activeView === item.platform;
                        return (
                          <button key={item.platform} type="button" role="option" aria-selected={isActive} data-switcher-platform={item.platform} className={cx('fd-switcher-opt', isActive && 'is-active')} onClick={() => navigateToView(item.platform)}>
                            <PlatformBrandSlot platform={item.platform} size={16} />
                            <span className="fd-switcher-opt-text"><strong>{item.displayName}</strong><small>{PLATFORM_VISUAL_META[item.platform].clientHint}</small></span>
                            {item.proxy.mode === 'cpa_proxy' ? <i className="fd-amber-dot" /> : null}
                            <span className="fd-switcher-count">{item.accountCount}</span>
                            {isActive ? <Check size={14} className="fd-switcher-check" /> : null}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        </div>
      ) : null}

      {remoteCpaActive ? <Notice tone="info">{t('accountSwitch.remoteNotice')}</Notice> : null}

      {loading && !catalog ? (
        <div className="fd-loading"><LoaderCircle size={22} className="spin" aria-hidden="true" /></div>
      ) : activeView === 'overview' && catalog ? (
        <AccountSwitchOverview
          platforms={catalog.platforms}
          accountsByPlatform={accountsByPlatform}
          categoryFilter={overviewCategory}
          onCategoryChange={setOverviewCategory}
          onSelectPlatform={navigateToView}
          onQuickSwitch={handleRequestSwitch}
          onQuickAdd={(platform, tab = 'local') => setModal({ kind: 'add', platform, tab, allowPlatformSelect: false })}
          onQuickCaptureLocal={(platform) => void handleQuickCaptureLocal(platform)}
          onDecoupleProxy={(platform) => void handleDecoupleProxy(platform)}
          onRefreshPlatformQuota={(platform, ids) => void handleRefreshQuota(platform, ids)}
          onCopyAccount={(account) => void handleCopyAccount(account)}
          copiedAccountId={copiedAccountId}
          switchingAccountId={switchingAccountId}
          capturingPlatformId={capturingPlatformId}
          decouplingPlatform={decouplingPlatform}
          refreshingPlatformId={refreshingPlatformId}
        />
      ) : activeStatus && selectedPlatform ? (
        <div className="fd-workspace">
          <div className="as-toolbar">
            <div className="as-toolbar-left">
              <Checkbox className="fd-check" checked={allFilteredSelected} indeterminate={someFilteredSelected} disabled={filteredAccounts.length === 0} onChange={toggleSelectAll} aria-label={t('accountSwitch.selection.selectAll')} title={t('accountSwitch.selection.selectAll')} />
              <Tabs
                className="fd-group-pills"
                buttonClassName="fd-gpill"
                aria-label={t('accountSwitch.actions.manageGroups')}
                value={groupFilter}
                onChange={setGroupFilter}
                items={[
                  { value: 'all', id: 'as-group-tab-all', label: (<><span>{t('accountSwitch.filter.allGroups')}</span><em>{currentAccounts.length}</em></>) },
                  ...groups.map((group): TabItem<string> => ({
                    value: group.id, id: `as-group-tab-${group.id}`, label: (<><span>{group.name}</span><em>{currentGroupCounts.get(group.id) ?? 0}</em></>),
                  })),
                ]}
                trailing={
                  <button type="button" className="fd-gpill-add" title={t('accountSwitch.actions.manageGroups')} aria-label={t('accountSwitch.actions.manageGroups')} onClick={() => setModal({ kind: 'groups' })}>
                    <Plus size={13} aria-hidden="true" />
                  </button>
                }
              />
            </div>

            <div className="as-toolbar-right">
              <div className="fd-search">
                <Search size={13} aria-hidden="true" />
                <input ref={searchInputRef} type="search" value={search} onChange={(e) => setSearch(e.target.value)} placeholder={t('accountSwitch.searchPlaceholder')} aria-label={t('accountSwitch.searchPlaceholder')} />
              </div>

              {allPlans.length > 1 || allTags.length > 0 ? (
                <div className="fd-tag-wrap" ref={filterPopoverRef}>
                  <button type="button" className={cx('fd-subtle-btn', activeFilterCount > 0 && 'is-accent')} aria-expanded={filterPopoverOpen} onClick={() => setFilterPopoverOpen((p) => !p)}>
                    <Sliders size={13} aria-hidden="true" /><span>{t('accountSwitch.filter.combined')}</span>
                    {activeFilterCount > 0 ? <em className="as-filter-badge">{activeFilterCount}</em> : null}
                  </button>
                  {filterPopoverOpen ? (
                    <div className="fd-tag-popover as-unified-filter-popover">
                      {allPlans.length > 1 ? renderFilterChipGroup('accountSwitch.filter.plans', allPlans, selectedPlans, (v) => setSelectedPlans((p) => toggleListValue(p, v))) : null}
                      {allTags.length > 0 ? (
                        <>
                          {renderFilterChipGroup('accountSwitch.filter.tags', allTags, selectedTags, (v) => setSelectedTags((p) => toggleListValue(p, v)), '#')}
                          <div className="fd-tag-sep" />
                          <label className="fd-tag-option fd-tag-group-toggle">
                            <Checkbox className="fd-check" checked={groupByTag} onChange={(e) => { setGroupByTag(e.target.checked); setCollapsedTagGroups(new Set()); }} />
                            <span>{t('accountSwitch.filter.groupByTag')}</span>
                          </label>
                        </>
                      ) : null}
                      {activeFilterCount > 0 ? (
                        <button type="button" className="fd-tag-clear" onClick={() => { setSelectedPlans([]); setSelectedTags([]); setGroupByTag(false); }}>
                          {t('accountSwitch.filter.clear')}
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ) : null}

              <div className="fd-sort-wrap">
                <Select className="fd-sort-select" value={sortBy} onChange={(e) => setSortBy(e.target.value as AccountSortBy)} aria-label={t('accountSwitch.sort.default')}>
                  {SORT_OPTIONS.map(([val, labelKey]) => <option key={val} value={val}>{t(labelKey)}</option>)}
                </Select>
                <button type="button" className="fd-ghost-icon" title={t('accountSwitch.sort.toggleDir')} aria-label={t('accountSwitch.sort.toggleDir')} onClick={() => setSortDir((p) => (p === 'desc' ? 'asc' : 'desc'))}>
                  {sortDir === 'desc' ? <ArrowDown size={13} aria-hidden="true" /> : <ArrowUp size={13} aria-hidden="true" />}
                </button>
              </div>

              <div className="fd-view-seg" role="group">
                {VIEW_MODES.map(([mode, labelKey, icon]) => {
                  const label = t(labelKey);
                  return <button key={mode} type="button" className={layoutMode === mode ? 'active' : ''} title={label} aria-label={label} onClick={() => updateLayoutMode(mode)}>{icon}</button>;
                })}
              </div>

              <div className="as-toolbar-icons">
                {(
                  [
                    ['quota', 'accountSwitch.actions.refreshQuota', true, currentAccounts.length === 0 || quotaBusyIds.size > 0, <Gauge size={14} aria-hidden="true" />, () => void handleRefreshQuota(selectedPlatform)],
                    ['export', 'accountSwitch.actions.exportJson', true, currentAccounts.length === 0, <Upload size={14} aria-hidden="true" />, () => void handleOpenExportDialog(selectedPlatform)],
                    ['restart', 'accountSwitch.actions.restartClient', activeStatus.supportsClientRestart && activeStatus.running, restarting, <RotateCw size={14} className={restarting ? 'spin' : ''} aria-hidden="true" />, () => void handleRestartClient(selectedPlatform)],
                    ['groups', 'accountSwitch.actions.manageGroups', true, false, <FolderOpen size={14} aria-hidden="true" />, () => setModal({ kind: 'groups' })],
                  ] as const
                ).filter(([, , visible]) => visible).map(([key, labelKey, , disabled, icon, onClick]) => {
                  const label = t(labelKey);
                  return <button key={key} type="button" className="fd-ghost-icon" title={label} aria-label={label} disabled={disabled} onClick={onClick}>{icon}</button>;
                })}
              </div>
            </div>
          </div>

          {isProxyMode(activeStatus.proxy.mode) ? (
            <InlineAlert
              tone="warning"
              role="alert"
              title={activeStatus.proxy.detail ?? undefined}
              icon={<ShieldAlert size={15} aria-hidden="true" />}
              heading={t(activeStatus.proxy.mode === 'cpa_proxy' ? 'accountSwitch.proxyBanner.cpaTitle' : 'accountSwitch.proxyBanner.customTitle', { platform: activeStatus.displayName })}
              action={activeStatus.proxy.canDecouple ? (
                <button type="button" className="fd-alert-cta" disabled={decouplingPlatform === selectedPlatform} onClick={() => void handleDecoupleProxy(selectedPlatform)}>
                  <Unplug size={13} aria-hidden="true" />
                  <span>{t(decouplingPlatform === selectedPlatform ? 'accountSwitch.actions.decoupling' : 'accountSwitch.actions.decoupleProxy')}</span>
                </button>
              ) : null}
            />
          ) : null}

          {showLocalCaptureStrip ? (
            <InlineAlert
              tone="info"
              icon={<KeyRound size={14} aria-hidden="true" />}
              heading={t('accountSwitch.localDetected', { label: mask.text(activeStatus.localCredential.label ?? activeStatus.displayName) })}
              subtext={t('accountSwitch.localUnimported')}
              action={<button type="button" className="fd-subtle-btn is-accent" onClick={() => void handleQuickCaptureLocal(selectedPlatform)}>{t('accountSwitch.actions.importLocal')}</button>}
              onDismiss={() => setDismissedLocalNotice((p) => new Set([...p, selectedPlatform]))}
              closeLabel={t('common.close')}
            />
          ) : null}

          {expiredRefreshableIds.length > 0 && !dismissedExpiredNotice.has(selectedPlatform) ? (
            <InlineAlert
              tone="info"
              role="status"
              icon={<RotateCw size={14} className={expiredRefreshing ? 'spin' : ''} aria-hidden="true" />}
              heading={t('accountSwitch.expiry.expiredBannerTitle', { count: expiredRefreshableIds.length })}
              subtext={t('accountSwitch.expiry.expiredBannerDesc')}
              action={(
                <button type="button" className="fd-subtle-btn is-accent" disabled={quotaBusyIds.size > 0} onClick={() => void handleRefreshQuota(selectedPlatform, expiredRefreshableIds)}>
                  <RotateCw size={12} className={expiredRefreshing ? 'spin' : ''} aria-hidden="true" />
                  <span>{t('accountSwitch.expiry.refreshExpiredNow')}</span>
                </button>
              )}
              onDismiss={() => setDismissedExpiredNotice((p) => new Set([...p, selectedPlatform]))}
              closeLabel={t('common.close')}
            />
          ) : null}

          {filteredAccounts.length === 0 ? (
            <EmptyState
              title={t('accountSwitch.empty.title', { platform: activeStatus.displayName })}
              action={
                <button type="button" className="primary-button" onClick={() => setModal({ kind: 'add', platform: selectedPlatform, tab: 'local' })}>
                  <Plus size={15} aria-hidden="true" /><span>{t('accountSwitch.actions.addAccount')}</span>
                </button>
              }
            >
              {t('accountSwitch.empty.desc')}
            </EmptyState>
          ) : groupedByTagSections ? (
            <div className="fd-tag-sections">
              {groupedByTagSections.map((section) => {
                const collapsed = collapsedTagGroups.has(section.key);
                return (
                  <div key={section.key} className="fd-tag-section" data-tag-group={section.key}>
                    <button type="button" className="fd-tag-section-head" aria-expanded={!collapsed} onClick={() => setCollapsedTagGroups((p) => toggleSetValue(p, section.key))}>
                      {collapsed ? <ChevronRight size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
                      <span>{section.label}</span><em>{section.accounts.length}</em>
                    </button>
                    {!collapsed ? renderAccountsCollection(selectedPlatform, section.accounts) : null}
                  </div>
                );
              })}
            </div>
          ) : renderAccountsCollection(selectedPlatform, filteredAccounts)}

          {selectedIds.size > 0 ? (
            <div className="fd-floating-batch" role="region">
              <span className="fd-batch-count">{t('accountSwitch.selection.selected', { count: selectedIds.size })}</span>
              <i className="fd-batch-sep" aria-hidden="true" />
              {(
                [
                  ['add-group', true, false, false, <FolderPlus size={13} aria-hidden="true" />, t('accountSwitch.actions.addToGroup'), () => setModal({ kind: 'assignGroup' })],
                  ['rm-group', groupFilter !== 'all' && groupFilter !== 'ungrouped', modalBusy, false, <FolderMinus size={13} aria-hidden="true" />, t('accountSwitch.actions.removeFromGroup'), () => void assignSelectedToGroup(null)],
                  ['export', true, false, false, <Upload size={13} aria-hidden="true" />, t('accountSwitch.actions.exportSelected'), () => void handleOpenExportDialog(selectedPlatform, [...selectedIds])],
                  ['quota', true, quotaBusyIds.size > 0, false, <Gauge size={13} aria-hidden="true" />, t('accountSwitch.actions.refreshSelectedQuota'), () => void handleRefreshQuota(selectedPlatform, [...selectedIds])],
                  ['delete', true, false, true, <Trash2 size={13} aria-hidden="true" />, t('accountSwitch.actions.deleteSelected', { count: selectedIds.size }), () => {
                    const targets = currentAccounts.filter((acc) => selectedIds.has(acc.id));
                    if (targets.length > 0) setModal({ kind: 'delete', platform: selectedPlatform, accounts: targets });
                  }],
                ] as const
              ).filter(([, visible]) => visible).map(([key, , disabled, danger, icon, label, onClick]) => (
                <button key={key} type="button" className={cx('fd-batch-btn', danger && 'is-danger')} disabled={disabled} onClick={onClick}>{icon}<span>{label}</span></button>
              ))}
              <button type="button" className="fd-batch-close" title={t('accountSwitch.selection.clear')} aria-label={t('accountSwitch.selection.clear')} onClick={() => setSelectedIds(new Set())}>
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      {notice ? (
        <div className={`as-floating-toast is-${notice.level}`} role={notice.level === 'error' ? 'alert' : 'status'} aria-live="polite">
          {notice.level === 'error' ? <ShieldAlert size={15} aria-hidden="true" /> : <CheckCircle2 size={15} aria-hidden="true" />}
          <span>{notice.text}</span>
          <button type="button" aria-label={t('common.close')} onClick={() => setNotice(null)}><X size={13} aria-hidden="true" /></button>
        </div>
      ) : null}

      {renderModal()}
    </section>
  );
}
