import { Fragment, useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { ChevronDown, Clock, ExternalLink, Info, RefreshCw, Settings, Upload } from 'lucide-react';
import { publishGlobalNotice } from '../../appNotice';
import { Badge } from '../../components/Badge';
import { Button, IconButton } from '../../components/Button';
import { Notice } from '../../components/Notice';
import { PageHeader } from '../../components/PageHeader';
import { Popover } from '../../components/Popover';
import { SearchInput } from '../../components/SearchInput';
import { SegmentedControl } from '../../components/SegmentedControl';
import { Switch } from '../../components/Switch';
import { Tooltip } from '../../components/Tooltip';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import { openExternalUrl } from '../../services/appSettings';
import { onRankingStatusUpdated, onUsageRecordsUpdated } from '../../services/events';
import { getRankingLeaderboard, getRankingStatus, updateRankingSettings } from '../../services/ranking';
import { createRefreshScheduler } from '../../services/refreshScheduler';
import { pollWhileActive, windowActivity } from '../../services/windowActivity';
import {
  RANKING_BOARDS, RANKING_PERIODS, describeRankingRollover, describeRankingWindow, filterRankingEntries,
  formatLocalHourMinute, formatLocalMonthDayTime, formatLocalTimeZoneOffset, formatRankingCount,
  formatRankingExactCount, formatUtcMonthDayTime, normalizeRankingSyncIntervalSeconds, parseRankingRpcError,
  rankingParticipationTone, type RankingBoard, type RankingLeaderboardResponse, type RankingPeriod, type RankingStatus,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { BOARD_FORMULA_KEYS, BOARD_LABEL_KEYS, RankingBoardList } from './RankingBoardList';
import { RankingIntervalEditor } from './RankingIntervalEditor';
import { RankingJoinModal } from './RankingJoinModal';
import { RankingManageDrawer } from './RankingManageDrawer';
import { GithubMark, RankingAttribution } from './RankingMark';
import {
  canSyncRanking, canToggleRankingReporting, formatEnCount, formatIntervalText,
  RankingErrorNotice, RankingScheduleCopy, RankingTipCard, runRankingSync,
} from './rankingShared';
import './RankingPage.css';

type JoinMode = 'join' | 'rejoin' | 'sync';
const PERIOD_LABELS: Record<RankingPeriod, MessageKey> = {
  today: 'ranking.periods.today', yesterday: 'ranking.periods.yesterday', week: 'ranking.periods.week',
  month: 'ranking.periods.month', year: 'ranking.periods.year', all: 'ranking.periods.all',
};
const STATUS_NOTICES: Partial<Record<RankingStatus['participation_state'], ['warn' | 'error', MessageKey, (s: RankingStatus) => boolean]>> = {
  pending_oauth: ['warn', 'ranking.strip.pending_expired', s => Boolean(s.pending_oauth?.is_expired)],
  server_id_mismatch: ['warn', 'ranking.strip.server_id_mismatch_notice', () => true],
  service_url_mismatch: ['warn', 'ranking.strip.service_url_mismatch_notice', () => true],
  disabled: ['error', 'ranking.strip.disabled_notice', () => true],
  auth_invalid: ['error', 'ranking.strip.auth_invalid_notice', () => true],
  not_joined: ['warn', 'ranking.strip.cpa_server_id_missing', s => Boolean(s.cpa_server_id_checked && !s.cpa_server_id)],
  active: ['warn', 'ranking.strip.ingest_disabled_notice', s => !s.usage_ingest_active],
  paused: ['warn', 'ranking.strip.ingest_disabled_notice', s => !s.usage_ingest_active],
};
const PRIMARY_ACTIONS: Partial<Record<RankingStatus['participation_state'], { label: MessageKey; testId: string; mode: (s: RankingStatus) => JoinMode }>> = {
  not_joined: { label: 'ranking.action.join', testId: 'ranking-join-btn', mode: () => 'join' },
  withdrawn: { label: 'ranking.action.rejoin', testId: 'ranking-rejoin-btn', mode: () => 'rejoin' },
  pending_oauth: { label: 'ranking.action.resume_oauth', testId: 'ranking-resume-oauth-btn', mode: s => (s.has_credential ? 'rejoin' : 'join') },
};

function useVisibleNowMs(): number {
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const tick = () => { if (document.visibilityState === 'visible') setNowMs(Date.now()); };
    const timer = window.setInterval(tick, 30_000);
    document.addEventListener('visibilitychange', tick);
    return () => { window.clearInterval(timer); document.removeEventListener('visibilitychange', tick); };
  }, []);
  return nowMs;
}

export function RankingPage() {
  const { t, locale } = useI18n();
  const [board, setBoard] = useState<RankingBoard>('overall');
  const [period, setPeriod] = useState<RankingPeriod>('today');
  const [searchText, setSearchText] = useState('');
  const [joinModalMode, setJoinModalMode] = useState<JoinMode | null>(null);
  const [isManageOpen, setIsManageOpen] = useState(false);
  const [status, setStatus] = useState<RankingStatus | null>(null);
  const [statusLoading, setStatusLoading] = useState(true);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [leaderboard, setLeaderboard] = useState<RankingLeaderboardResponse | null>(null);
  const [boardLoading, setBoardLoading] = useState(true);
  const [boardError, setBoardError] = useState<{ code: string; message: string } | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshSeq, setRefreshSeq] = useState(0);
  const [toggling, setToggling] = useState(false);
  const [syncingNow, setSyncingNow] = useState(false);
  const [popoverOpen, setPopoverOpen] = useState(false);

  const scheduleSwitchId = useId();
  const schedulePillRef = useRef<HTMLDivElement | null>(null);
  const statusReqRef = useRef(0), statusAtRef = useRef(0), lastMutRef = useRef(0), boardReqRef = useRef(0), lastSeqRef = useRef(0);
  const postEnableTimerRef = useRef<number | null>(null);
  const schedulerRef = useRef<ReturnType<typeof createRefreshScheduler> | null>(null);
  schedulerRef.current ??= createRefreshScheduler(3_000);

  const clearPostEnable = useCallback(() => {
    if (postEnableTimerRef.current !== null) { window.clearTimeout(postEnableTimerRef.current); postEnableTimerRef.current = null; }
  }, []);
  useEffect(() => clearPostEnable, [clearPostEnable]);

  const applyStatus = useCallback((next: RankingStatus, reqId: number, startedAt: number) => {
    if (reqId === statusReqRef.current && statusAtRef.current <= startedAt) {
      statusAtRef.current = Date.now(); setStatus(next); setStatusError(null);
    }
  }, []);

  const loadStatus = useCallback(async (opts?: { quiet?: boolean; refresh?: boolean }) => {
    const quiet = Boolean(opts?.quiet), reqId = ++statusReqRef.current, startedAt = Date.now();
    if (!quiet) { setStatusLoading(true); setStatusError(null); }
    try { applyStatus(await getRankingStatus(Boolean(opts?.refresh)), reqId, startedAt); }
    catch (err) { if (reqId === statusReqRef.current && !quiet) setStatusError(parseRankingRpcError(err).message); }
    finally { if (!quiet && reqId === statusReqRef.current) setStatusLoading(false); }
  }, [applyStatus]);

  const loadLeaderboard = useCallback(async (b: RankingBoard, p: RankingPeriod, force: boolean) => {
    const reqId = ++boardReqRef.current;
    setBoardLoading(true); setBoardError(null);
    setLeaderboard(prev => (prev && prev.board === b ? prev : null));
    try { const next = await getRankingLeaderboard(b, p, force); if (reqId === boardReqRef.current) setLeaderboard(next); }
    catch (err) { if (reqId === boardReqRef.current) { const e = parseRankingRpcError(err); setBoardError({ code: e.code, message: e.message }); } }
    finally { if (reqId === boardReqRef.current) setBoardLoading(false); }
  }, []);

  useEffect(() => { void loadStatus({ refresh: true }); }, [loadStatus]);

  useEffect(() => {
    let disposed = false;
    const mountedAt = Date.now(), cleanups: (() => void)[] = [];
    const sub = (p: Promise<() => void>) => void p.then(stop => { if (disposed) stop(); else cleanups.push(stop); }).catch(() => {});
    const scheduleQuiet = (immediate = false) => {
      if (!disposed && windowActivity.active()) void schedulerRef.current?.schedule(() => loadStatus({ quiet: true, refresh: true }), immediate);
    };
    sub(onUsageRecordsUpdated(() => scheduleQuiet(false)));
    sub(onRankingStatusUpdated(({ payload }) => {
      if (disposed || !windowActivity.active() || Date.now() - lastMutRef.current < 1_500) return;
      scheduleQuiet(true);
      if (payload?.leaderboard_dirty) setRefreshSeq(v => v + 1);
    }));
    const stopPoll = pollWhileActive(() => { if (Date.now() - mountedAt >= 1_000) scheduleQuiet(true); }, 30_000, () => schedulerRef.current?.cancelPending());
    return () => { disposed = true; cleanups.forEach(fn => fn()); stopPoll(); schedulerRef.current?.cancelPending(); };
  }, [loadStatus]);

  useEffect(() => {
    const force = refreshSeq !== lastSeqRef.current;
    lastSeqRef.current = refreshSeq;
    void loadLeaderboard(board, period, force);
  }, [board, period, refreshSeq, loadLeaderboard]);

  const handleStatusUpdated = useCallback((next: RankingStatus) => {
    statusReqRef.current += 1;
    const now = Date.now();
    statusAtRef.current = now; lastMutRef.current = now;
    schedulerRef.current?.cancelPending();
    setStatus(next); setStatusError(null); setStatusLoading(false);
  }, []);
  const handleLeaderboardDirty = useCallback(() => { lastMutRef.current = Date.now(); setRefreshSeq(v => v + 1); }, []);
  const handleOpenManage = useCallback(() => { setIsManageOpen(true); void loadStatus({ quiet: true, refresh: true }); }, [loadStatus]);

  const handleToggleReporting = useCallback(async (enabled: boolean): Promise<boolean> => {
    if (!status || toggling) return false;
    clearPostEnable(); setToggling(true);
    try {
      const next = await updateRankingSettings({ reportingEnabled: enabled, configRevision: status.config_revision });
      handleStatusUpdated(next);
      publishGlobalNotice(t(enabled ? 'ranking.toast.resumed' : 'ranking.toast.paused', { interval: formatIntervalText(t, next.sync_interval_seconds) }), 'success');
      if (enabled) {
        const prevSync = next.last_sync_at_ms ?? null;
        postEnableTimerRef.current = window.setTimeout(() => {
          postEnableTimerRef.current = null;
          const startedAt = Date.now(), reqId = ++statusReqRef.current;
          void getRankingStatus(true).then(r => {
            if (reqId !== statusReqRef.current || statusAtRef.current > startedAt) return;
            statusAtRef.current = Date.now(); setStatus(r);
            if ((r.last_sync_at_ms ?? null) !== prevSync) setRefreshSeq(v => v + 1);
          }).catch(() => {});
        }, 2500);
      }
      return true;
    } catch (err) { publishGlobalNotice(parseRankingRpcError(err).message, 'error'); return false; }
    finally { setToggling(false); }
  }, [clearPostEnable, handleStatusUpdated, status, t, toggling]);

  const handleManualUpload = useCallback(async () => {
    if (!status || syncingNow) return;
    setSyncingNow(true);
    try { await runRankingSync(t, {}, handleStatusUpdated, handleLeaderboardDirty); }
    finally { setSyncingNow(false); }
  }, [handleLeaderboardDirty, handleStatusUpdated, status, syncingNow, t]);

  const handleUpdateSyncInterval = useCallback(async (syncIntervalSeconds: number) => {
    if (!status || toggling) return;
    setToggling(true);
    try {
      const next = await updateRankingSettings({ syncIntervalSeconds, configRevision: status.config_revision });
      handleStatusUpdated(next);
      publishGlobalNotice(t('ranking.toast.interval_updated', { interval: formatIntervalText(t, next.sync_interval_seconds) }), 'success');
    } catch (err) { publishGlobalNotice(parseRankingRpcError(err).message, 'error'); }
    finally { setToggling(false); }
  }, [handleStatusUpdated, status, t, toggling]);

  const handleRefreshAll = useCallback(async () => {
    setRefreshing(true); setBoardLoading(true); setBoardError(null);
    const startedAt = Date.now(), sReq = ++statusReqRef.current, bReq = ++boardReqRef.current;
    try {
      const [sRes, bRes] = await Promise.allSettled([getRankingStatus(true), getRankingLeaderboard(board, period, true)]);
      if (sRes.status === 'fulfilled') applyStatus(sRes.value, sReq, startedAt);
      else publishGlobalNotice(parseRankingRpcError(sRes.reason).message, 'error');
      if (bRes.status === 'fulfilled') { if (bReq === boardReqRef.current) { setLeaderboard(bRes.value); setBoardError(null); } }
      else if (bReq === boardReqRef.current) { const e = parseRankingRpcError(bRes.reason); setBoardError({ code: e.code, message: e.message }); }
    } finally { setRefreshing(false); if (bReq === boardReqRef.current) setBoardLoading(false); }
  }, [applyStatus, board, period]);

  const nowMs = useVisibleNowMs();
  const rollover = useMemo(() => describeRankingRollover(period, nowMs), [period, nowMs]);
  const passedRolloverRef = useRef<{ period: RankingPeriod; atMS: number | undefined }>({ period, atMS: rollover?.atMS });
  useEffect(() => {
    const prev = passedRolloverRef.current;
    passedRolloverRef.current = { period, atMS: rollover?.atMS };
    if (prev.period === period && prev.atMS !== undefined && rollover?.atMS !== undefined && rollover.atMS > prev.atMS) {
      setRefreshSeq(v => v + 1); void loadStatus({ quiet: true, refresh: true });
    }
  }, [loadStatus, period, rollover?.atMS]);

  const canToggle = canToggleRankingReporting(status);
  useEffect(() => { if (isManageOpen || !canToggle) setPopoverOpen(false); }, [canToggle, isManageOpen]);

  const myClientId = leaderboard?.my_client_id || status?.client_id;
  const allEntries = useMemo(() => leaderboard?.entries ?? [], [leaderboard?.entries]);
  const filteredEntries = useMemo(() => filterRankingEntries(allEntries, searchText), [allEntries, searchText]);
  const isSelfListed = Boolean(myClientId && allEntries.some(e => e.client_id === myClientId));
  const isSearching = searchText.trim() !== '';
  const hasSeat = Boolean(status?.has_credential && status.client_id && status.display_name && status.participation_state !== 'withdrawn');
  const seatTone = status ? rankingParticipationTone(status.participation_state, status.reporting_enabled) : 'neutral';
  const syncIntervalText = formatIntervalText(t, status?.sync_interval_seconds);
  const switchDisabled = !status || toggling || (!status.usage_ingest_active && !status.reporting_enabled);
  const noticeSpec = status ? STATUS_NOTICES[status.participation_state] : undefined;
  const statusNotice = status && noticeSpec && noticeSpec[2](status) ? <Notice tone={noticeSpec[0]} title={t(noticeSpec[1])} /> : null;
  const primarySpec = status ? PRIMARY_ACTIONS[status.participation_state] : undefined;
  const boardWindow = leaderboard ? describeRankingWindow(leaderboard.period, leaderboard.start, leaderboard.end, leaderboard.generated_at.slice(0, 4)) : null;
  const isBoardUnavailable = boardError?.code === 'leaderboard_unavailable' || boardError?.code === 'ranking_unavailable';
  const boardErrorDetail = boardError ? (isBoardUnavailable ? t('ranking.table.load_error_unavailable') : boardError.message) : undefined;
  const periodItems = useMemo(() => RANKING_PERIODS.map(v => ({ value: v, label: t(PERIOD_LABELS[v]) })), [t]);
  const updatedTime = leaderboard?.generated_at ? formatLocalHourMinute(leaderboard.generated_at) : '';
  const scheduleTip = status ? (!status.usage_ingest_active && !status.reporting_enabled ? t('ranking.strip.ingest_disabled_notice') : t(status.reporting_enabled ? 'ranking.schedule.header_tip_on' : 'ranking.schedule.header_tip_off', { interval: syncIntervalText })) : undefined;

  const todayTooltip = useMemo(() => {
    if (!status) return null;
    const utcStartMs = Date.parse(`${status.today.utc_day}T00:00:00Z`);
    const localRows = Number.isFinite(utcStartMs)
      ? (() => {
        const off = formatLocalTimeZoneOffset(utcStartMs);
        if (off === 'UTC+0' || off === 'UTC-0') return [];
        const localStart = formatLocalMonthDayTime(utcStartMs);
        const localEnd = formatLocalMonthDayTime(utcStartMs + 86_400_000);
        return [{ label: off, value: `${localStart} – ${localEnd}` }];
      })()
      : [];
    return (
      <RankingTipCard heading={`${t('ranking.drawer.today_label')} (${status.today.utc_day})`} note={t('ranking.strip.local_scope_note')} rows={[
        ...localRows,
        { label: t('ranking.table.tokens'), value: formatRankingExactCount(String(status.today.local_tokens)) },
        { label: t('ranking.table.requests'), value: formatEnCount(status.today.local_requests) },
        { label: t('ranking.drawer.committed_stats'), value: status.today.committed_revision > 0 ? formatRankingExactCount(String(status.today.committed_tokens)) : t('ranking.drawer.not_synced_yet') },
      ]} />
    );
  }, [status, t]);

  const rolloverTooltip = useMemo(() => {
    if (!rollover) return null;
    const off = formatLocalTimeZoneOffset(rollover.atMS);
    return <RankingTipCard heading={t('ranking.rollover.tip_heading')} note={t('ranking.rollover.tip_note')} rows={[
      { label: 'UTC', value: formatUtcMonthDayTime(rollover.atMS) },
      ...(off !== 'UTC+0' && off !== 'UTC-0' ? [{ label: off, value: formatLocalMonthDayTime(rollover.atMS) }] : []),
    ]} />;
  }, [rollover, t]);

  const seatParts: ReactNode[] = status ? [
    status.participation_state === 'active' && status.reporting_enabled ? <span key="c" className="ranking-seat-meta-item" data-testid="ranking-schedule-cadence">{t('ranking.schedule.interval_badge', { interval: syncIntervalText })}</span> : null,
    status.has_credential ? <Tooltip key="t" content={todayTooltip} placement="bottom"><span className="ranking-seat-today" tabIndex={0}>{t('ranking.strip.today_tokens', { tokens: formatRankingCount(String(status.today.local_tokens), locale) })}</span></Tooltip> : null,
    status.last_sync_at_ms ? <span key="s" className="ranking-seat-meta-item">{t('ranking.strip.last_sync', { time: formatLocalMonthDayTime(status.last_sync_at_ms) })}</span> : null,
    !status.is_default_service ? <span key="u" className="ranking-seat-meta-item">{t('ranking.modal.service_custom')}</span> : null,
  ].filter(Boolean) : [];

  const seatLine = status ? (
    <span className="ranking-seat-line">
      <Badge tone={seatTone} dot data-testid="ranking-participation-state">{t(`ranking.status.${status.participation_state}` as MessageKey)}</Badge>
      {seatParts.map((part, i) => <Fragment key={i}><span className="ranking-seat-sep" aria-hidden="true">·</span>{part}</Fragment>)}
    </span>
  ) : statusLoading ? <span className="ranking-seat-line-skeleton" aria-hidden="true" /> : undefined;

  return (
    <section className="page ranking-page" data-testid="ranking-page">
      <PageHeader title={t('ranking.title')} subtitle={seatLine} actions={<>
        {status?.service_url ? <IconButton variant="ghost" aria-label={t('ranking.action.open_external')} title={t('ranking.action.open_external')} onClick={() => void openExternalUrl({ url: status.service_url })}><ExternalLink size={16} aria-hidden="true" /></IconButton> : null}
        <IconButton variant="ghost" aria-label={t('ranking.action.refresh')} title={t('ranking.action.refresh')} disabled={refreshing || boardLoading} onClick={() => void handleRefreshAll()} data-testid="ranking-refresh-btn">
          <RefreshCw size={16} className={refreshing || boardLoading ? 'ranking-spin' : undefined} aria-hidden="true" />
        </IconButton>
        {status && canSyncRanking(status) ? (
          <Tooltip content={t(!status.usage_ingest_active ? 'ranking.strip.ingest_disabled_notice' : 'ranking.schedule.manual_upload_tip')} placement="bottom">
            <Button className="ranking-manual-upload-btn" size="sm" variant="secondary" loading={syncingNow} disabled={syncingNow || !status.usage_ingest_active} icon={<Upload size={14} aria-hidden="true" />} onClick={() => void handleManualUpload()} data-testid="ranking-header-manual-upload">{t('ranking.action.manual_upload')}</Button>
          </Tooltip>
        ) : null}
        {status && canToggle ? (
          <div ref={schedulePillRef} className="ranking-schedule-pill" data-active={status.reporting_enabled ? 'true' : undefined} data-open={popoverOpen ? 'true' : undefined} data-disabled={switchDisabled ? 'true' : undefined} data-testid="ranking-header-schedule-pill">
            <Tooltip content={scheduleTip} placement="bottom" disabled={popoverOpen}>
              <button type="button" className="ranking-schedule-pill-trigger" aria-expanded={popoverOpen} aria-haspopup="dialog" aria-label={t('ranking.schedule.expand_interval')} onClick={() => setPopoverOpen(o => !o)} data-testid="ranking-header-schedule-trigger">
                <Clock size={14} className="ranking-schedule-pill-icon" aria-hidden="true" />
                <span className="ranking-schedule-pill-label">{t('ranking.drawer.reporting_switch')}</span>
                {status.reporting_enabled ? <span className="ranking-schedule-pill-interval" data-testid="ranking-header-schedule-interval">{t('ranking.schedule.interval_badge', { interval: syncIntervalText })}</span> : null}
                <ChevronDown size={13} className="ranking-schedule-pill-chevron" data-open={popoverOpen ? 'true' : undefined} aria-hidden="true" />
              </button>
            </Tooltip>
            <span className="ranking-schedule-pill-sep" aria-hidden="true" />
            <Switch id={scheduleSwitchId} size="sm" checked={status.reporting_enabled} disabled={switchDisabled} aria-label={t('ranking.drawer.reporting_switch')} data-testid="ranking-header-schedule-switch"
              onChange={async e => { const en = e.currentTarget.checked; if (await handleToggleReporting(en)) setPopoverOpen(en); }} />
          </div>
        ) : null}
        {status ? (hasSeat ? (
          <Button className="ranking-seat-button" onClick={handleOpenManage} aria-label={t('ranking.action.seat_label', { name: status.display_name ?? '' })} aria-haspopup="dialog" data-testid="ranking-manage-btn"
            icon={<span className="ranking-seat-button-avatar" data-tone={seatTone}><RankingAvatar avatarUrl={status.avatar_url} avatarId={status.avatar_id} name={status.display_name ?? ''} size={20} /></span>}>
            <span className="ranking-seat-button-name">{status.display_name}</span>
          </Button>
        ) : <IconButton variant="ghost" aria-label={t('ranking.action.manage')} title={t('ranking.action.manage')} onClick={handleOpenManage} data-testid="ranking-manage-btn"><Settings size={16} aria-hidden="true" /></IconButton>) : null}
        {status && primarySpec ? <Button variant="primary" icon={<GithubMark size={15} />} onClick={() => setJoinModalMode(primarySpec.mode(status))} data-testid={primarySpec.testId}>{t(primarySpec.label)}</Button> : null}
      </>} />

      {statusNotice ? <div data-testid="ranking-status-strip">{statusNotice}</div> : null}
      {statusError ? <RankingErrorNotice title={t('ranking.table.load_error_title')} actionLabel={t('ranking.action.refresh')} detail={statusError} onRetry={() => void loadStatus({ refresh: true })} /> : null}

      <section className="ranking-board-panel" aria-label={t('ranking.title')}>
        <header className="ranking-board-toolbar">
          <div className="ranking-board-pills" role="tablist" aria-label={t('ranking.title')} data-testid="ranking-board-tabs">
            {RANKING_BOARDS.map(item => (
              <button key={item} id={`ranking-board-tab-${item}`} type="button" role="tab" aria-selected={board === item}
                className="ranking-board-pill" data-active={board === item ? 'true' : undefined} onClick={() => { setBoard(item); setSearchText(''); }}>{t(BOARD_LABEL_KEYS[item])}</button>
            ))}
            <Tooltip content={t(BOARD_FORMULA_KEYS[board])} meta={t(BOARD_LABEL_KEYS[board])} placement="bottom">
              <button type="button" className="ranking-formula-btn" aria-label={t('ranking.table.formula_label')}><Info size={15} aria-hidden="true" /></button>
            </Tooltip>
          </div>
          <SegmentedControl<RankingPeriod> items={periodItems} value={period} onChange={setPeriod} className="compact ranking-period-tabs" aria-label={t('ranking.title')} data-testid="ranking-period-tabs" />
        </header>

        <div className="ranking-board-panel-body">
          {boardError && !leaderboard ? (
            <RankingErrorNotice tone={isBoardUnavailable ? 'info' : 'error'} title={t('ranking.table.load_error_title')} actionLabel={t('ranking.action.refresh')} detail={boardErrorDetail} onRetry={() => void loadLeaderboard(board, period, true)} />
          ) : !leaderboard ? (
            <div className="ranking-board-skeleton" aria-busy="true" aria-label={t('common.loading')}><div className="ranking-loading-placeholder is-head" /><div className="ranking-loading-placeholder is-tall" /></div>
          ) : (
            <div className="ranking-board-body" data-fetching={boardLoading ? 'true' : undefined}>
              {boardError ? <RankingErrorNotice tone="warn" title={t('ranking.table.load_error_title')} actionLabel={t('ranking.action.refresh')} detail={boardErrorDetail} onRetry={() => void loadLeaderboard(board, period, true)} /> : null}
              <div className="ranking-board-heading-bar">
                <div className="ranking-board-heading-left">
                  <h2 className="ranking-board-heading"><span>{t(PERIOD_LABELS[period])}</span><span className="ranking-board-heading-dot" aria-hidden="true">•</span><span>{t(BOARD_LABEL_KEYS[board])}</span></h2>
                  <div className="ranking-meta-line ranking-board-meta">
                    {boardWindow ? <><span>{t(boardWindow.key as MessageKey, boardWindow.params)}</span><span aria-hidden="true">·</span></> : null}
                    <span>{leaderboard.total_entries === 1 ? t('ranking.table.participants_one') : t('ranking.table.participants_count', { count: String(leaderboard.total_entries) })}</span>
                    {rollover ? <>
                      <span aria-hidden="true">·</span>
                      <Tooltip content={rolloverTooltip} placement="bottom">
                        <span className="ranking-board-rollover" tabIndex={0} data-testid="ranking-rollover">{t(rollover.phraseKey as MessageKey, { countdown: t(rollover.countdown.key as MessageKey, rollover.countdown.params) })}</span>
                      </Tooltip>
                    </> : null}
                  </div>
                </div>
                <div className="ranking-board-heading-right">
                  {updatedTime ? <span className="ranking-meta-line ranking-meta-desktop-only">{t('ranking.table.updated_at', { time: updatedTime })}</span> : null}
                  {(allEntries.length > 12 || isSearching) ? <SearchInput size="compact" value={searchText} onChange={setSearchText} placeholder={t('ranking.table.search_placeholder')} aria-label={t('ranking.table.search_placeholder')} containerClassName="ranking-board-search" data-testid="ranking-search-input" /> : null}
                </div>
              </div>
              <RankingBoardList board={board} entries={filteredEntries} isSelfListed={isSelfListed} myClientId={myClientId} myEntry={leaderboard.my_entry ?? null} emptyText={t(isSearching ? 'ranking.table.filter_empty_title' : 'ranking.table.empty_title')} />
              <RankingAttribution />
            </div>
          )}
        </div>
      </section>

      {status ? <>
        <Popover open={popoverOpen && canToggle} onClose={() => setPopoverOpen(false)} anchor={schedulePillRef} align="end" gap={8} width={384} className="ranking-schedule-popover" ariaLabel={t('ranking.drawer.reporting_switch')}>
          <div className="ranking-schedule-popover-body" data-active={status.reporting_enabled ? 'true' : undefined} data-testid="ranking-schedule-popover">
            <div className="ranking-schedule-popover-head">
              <span className="ranking-schedule-popover-icon" aria-hidden="true"><Clock size={15} /></span>
              <RankingScheduleCopy enabled={status.reporting_enabled} intervalText={syncIntervalText} t={t} prefix="popover" titleNode={<span className="ranking-schedule-popover-title">{t('ranking.drawer.reporting_switch')}</span>} badgeTestId="ranking-popover-schedule-badge" />
            </div>
            <RankingIntervalEditor savedSeconds={normalizeRankingSyncIntervalSeconds(status.sync_interval_seconds)} disabled={toggling} testIdPrefix="ranking-popover-interval" onApply={handleUpdateSyncInterval} />
          </div>
        </Popover>
        <RankingJoinModal open={joinModalMode !== null} mode={joinModalMode ?? 'join'} status={status} onClose={() => setJoinModalMode(null)} onStatusUpdated={handleStatusUpdated} onLeaderboardDirty={handleLeaderboardDirty} />
        <RankingManageDrawer open={isManageOpen} status={status} togglingReporting={toggling} onToggleReporting={async en => { await handleToggleReporting(en); }} onUpdateSyncInterval={handleUpdateSyncInterval} onClose={() => setIsManageOpen(false)} onStatusUpdated={handleStatusUpdated} onLeaderboardDirty={handleLeaderboardDirty} onOpenSyncModal={() => { setIsManageOpen(false); setJoinModalMode('sync'); }} />
      </> : null}
    </section>
  );
}
