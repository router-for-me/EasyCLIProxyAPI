import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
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
import {
  getRankingLeaderboard,
  getRankingStatus,
  syncRankingNow,
  updateRankingSettings,
} from '../../services/ranking';
import { createRefreshScheduler } from '../../services/refreshScheduler';
import { pollWhileActive, windowActivity } from '../../services/windowActivity';
import {
  RANKING_BOARDS,
  RANKING_PERIODS,
  describeRankingRollover,
  describeRankingSyncInterval,
  describeRankingWindow,
  filterRankingEntries,
  formatLocalHourMinute,
  formatLocalMonthDayTime,
  formatLocalTimeZoneOffset,
  formatRankingCount,
  formatRankingExactCount,
  formatUtcMonthDayTime,
  normalizeRankingSyncIntervalSeconds,
  parseRankingRpcError,
  rankingParticipationTone,
  type RankingBoard,
  type RankingLeaderboardResponse,
  type RankingPeriod,
  type RankingStatus,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { BOARD_FORMULA_KEYS, BOARD_LABEL_KEYS, RankingBoardList } from './RankingBoardList';
import { RankingIntervalEditor } from './RankingIntervalEditor';
import { RankingJoinModal } from './RankingJoinModal';
import { RankingManageDrawer } from './RankingManageDrawer';
import { GithubMark, RankingAttribution } from './RankingMark';
import './RankingPage.css';

type JoinMode = 'join' | 'rejoin' | 'sync';

const PERIOD_LABEL_KEYS: Record<RankingPeriod, MessageKey> = {
  today: 'ranking.periods.today',
  yesterday: 'ranking.periods.yesterday',
  week: 'ranking.periods.week',
  month: 'ranking.periods.month',
  year: 'ranking.periods.year',
  all: 'ranking.periods.all',
};

const SEARCH_THRESHOLD = 12;
const VISIBLE_TICK_MS = 30_000;
const STATUS_POLL_MS = 30_000;
const STATUS_EVENT_COALESCE_MS = 3_000;
const SELF_UPDATE_DEDUP_MS = 1_500;

function useVisibleNowMs(): number {
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    const tick = () => {
      if (document.visibilityState === 'visible') {
        setNowMs(Date.now());
      }
    };
    const timer = window.setInterval(tick, VISIBLE_TICK_MS);
    const onVisible = () => {
      if (document.visibilityState === 'visible') {
        setNowMs(Date.now());
      }
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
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
  const [togglingReporting, setTogglingReporting] = useState(false);
  const [syncingNow, setSyncingNow] = useState(false);
  const [schedulePopoverOpen, setSchedulePopoverOpen] = useState(false);

  const scheduleSwitchId = useId();
  const schedulePillRef = useRef<HTMLDivElement | null>(null);
  const statusReqRef = useRef(0);
  const statusUpdatedAtRef = useRef(0);
  const lastLocalMutationAtRef = useRef(0);
  const boardReqRef = useRef(0);
  const lastRefreshSeqRef = useRef(0);
  const postEnableRefreshTimerRef = useRef<number | null>(null);
  const statusSchedulerRef = useRef<ReturnType<typeof createRefreshScheduler> | null>(null);
  if (!statusSchedulerRef.current) {
    statusSchedulerRef.current = createRefreshScheduler(STATUS_EVENT_COALESCE_MS);
  }

  const clearPostEnableRefreshTimer = useCallback(() => {
    if (postEnableRefreshTimerRef.current !== null) {
      window.clearTimeout(postEnableRefreshTimerRef.current);
      postEnableRefreshTimerRef.current = null;
    }
  }, []);

  useEffect(() => clearPostEnableRefreshTimer, [clearPostEnableRefreshTimer]);

  const loadStatus = useCallback(async (options?: { quiet?: boolean; refresh?: boolean }) => {
    const quiet = Boolean(options?.quiet);
    const refresh = Boolean(options?.refresh);
    const reqId = ++statusReqRef.current;
    const startedAt = Date.now();
    if (!quiet) {
      setStatusLoading(true);
      setStatusError(null);
    }
    try {
      const next = await getRankingStatus(refresh);
      if (reqId !== statusReqRef.current) return;
      if (statusUpdatedAtRef.current <= startedAt) {
        statusUpdatedAtRef.current = Date.now();
        setStatus(next);
        setStatusError(null);
      }
    } catch (err) {
      if (reqId !== statusReqRef.current) return;
      if (!quiet) {
        setStatusError(parseRankingRpcError(err).message);
      }
    } finally {
      if (!quiet && reqId === statusReqRef.current) {
        setStatusLoading(false);
      }
    }
  }, []);

  const loadLeaderboard = useCallback(async (targetBoard: RankingBoard, targetPeriod: RankingPeriod, forceRefresh: boolean) => {
    const reqId = ++boardReqRef.current;
    setBoardLoading(true);
    setBoardError(null);
    setLeaderboard((prev) => (prev && prev.board === targetBoard ? prev : null));
    try {
      const next = await getRankingLeaderboard(targetBoard, targetPeriod, forceRefresh);
      if (reqId !== boardReqRef.current) return;
      setLeaderboard(next);
    } catch (err) {
      if (reqId !== boardReqRef.current) return;
      const parsed = parseRankingRpcError(err);
      setBoardError({ code: parsed.code, message: parsed.message });
    } finally {
      if (reqId === boardReqRef.current) {
        setBoardLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void loadStatus({ refresh: true });
  }, [loadStatus]);

  useEffect(() => {
    let disposed = false;
    const mountedAt = Date.now();
    let stopUsage: (() => void) | null = null;
    let stopRanking: (() => void) | null = null;

    const scheduleQuietStatus = (immediate = false) => {
      if (disposed || !windowActivity.active()) return;
      void statusSchedulerRef.current?.schedule(
        () => loadStatus({ quiet: true, refresh: true }),
        immediate,
      );
    };

    onUsageRecordsUpdated(() => {
      scheduleQuietStatus(false);
    })
      .then((stop) => {
        if (disposed) stop();
        else stopUsage = stop;
      })
      .catch(() => {});

    onRankingStatusUpdated(({ payload }) => {
      if (disposed || !windowActivity.active()) return;
      if (Date.now() - lastLocalMutationAtRef.current < SELF_UPDATE_DEDUP_MS) return;
      scheduleQuietStatus(true);
      if (payload?.leaderboard_dirty) {
        setRefreshSeq((v) => v + 1);
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else stopRanking = stop;
      })
      .catch(() => {});

    const stopPolling = pollWhileActive(
      () => {
        if (Date.now() - mountedAt < 1_000) return;
        scheduleQuietStatus(true);
      },
      STATUS_POLL_MS,
      () => statusSchedulerRef.current?.cancelPending(),
    );

    return () => {
      disposed = true;
      stopUsage?.();
      stopRanking?.();
      stopPolling();
      statusSchedulerRef.current?.cancelPending();
    };
  }, [loadStatus]);

  useEffect(() => {
    const forceRefresh = refreshSeq !== lastRefreshSeqRef.current;
    lastRefreshSeqRef.current = refreshSeq;
    void loadLeaderboard(board, period, forceRefresh);
  }, [board, period, refreshSeq, loadLeaderboard]);

  const handleStatusUpdated = useCallback((next: RankingStatus) => {
    statusReqRef.current += 1;
    const now = Date.now();
    statusUpdatedAtRef.current = now;
    lastLocalMutationAtRef.current = now;
    statusSchedulerRef.current?.cancelPending();
    setStatus(next);
    setStatusError(null);
    setStatusLoading(false);
  }, []);

  const handleLeaderboardDirty = useCallback(() => {
    lastLocalMutationAtRef.current = Date.now();
    setRefreshSeq((v) => v + 1);
  }, []);

  const handleOpenManage = useCallback(() => {
    setIsManageOpen(true);
    void loadStatus({ quiet: true, refresh: true });
  }, [loadStatus]);

  const formatIntervalText = useCallback((seconds?: number | null) => {
    const desc = describeRankingSyncInterval(seconds);
    return t(desc.key as MessageKey, desc.params);
  }, [t]);

  const handleToggleReporting = useCallback(async (enabled: boolean): Promise<boolean> => {
    if (!status || togglingReporting) return false;
    clearPostEnableRefreshTimer();
    setTogglingReporting(true);
    try {
      const next = await updateRankingSettings({
        reportingEnabled: enabled,
        configRevision: status.config_revision,
      });
      handleStatusUpdated(next);
      const interval = formatIntervalText(next.sync_interval_seconds);
      publishGlobalNotice(
        t(enabled ? 'ranking.toast.resumed' : 'ranking.toast.paused', { interval }),
        'success',
      );
      if (enabled) {
        const previousSyncAt = next.last_sync_at_ms ?? null;
        postEnableRefreshTimerRef.current = window.setTimeout(() => {
          postEnableRefreshTimerRef.current = null;
          const startedAt = Date.now();
          const reqId = ++statusReqRef.current;
          void getRankingStatus(true)
            .then((refreshed) => {
              if (reqId !== statusReqRef.current || statusUpdatedAtRef.current > startedAt) return;
              statusUpdatedAtRef.current = Date.now();
              setStatus(refreshed);
              if ((refreshed.last_sync_at_ms ?? null) !== previousSyncAt) {
                setRefreshSeq((v) => v + 1);
              }
            })
            .catch(() => {
              /* ignore background refresh failure after enabling schedule */
            });
        }, 2500);
      }
      return true;
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
      return false;
    } finally {
      setTogglingReporting(false);
    }
  }, [clearPostEnableRefreshTimer, formatIntervalText, handleStatusUpdated, status, t, togglingReporting]);

  const handleHeaderToggleReporting = useCallback(async (enabled: boolean) => {
    const ok = await handleToggleReporting(enabled);
    if (!ok) return;
    setSchedulePopoverOpen(enabled);
  }, [handleToggleReporting]);

  const handleManualUpload = useCallback(async () => {
    if (!status || syncingNow) return;
    setSyncingNow(true);
    try {
      const res = await syncRankingNow({});
      handleStatusUpdated(res.status);
      handleLeaderboardDirty();
      if (res.failed_days.length > 0) {
        publishGlobalNotice(res.status.last_error_message || t('ranking.day_status.error'), 'error');
      } else if (res.synced_days.length > 0) {
        publishGlobalNotice(t('ranking.toast.synced'), 'success');
      } else {
        publishGlobalNotice(t('ranking.toast.synced_noop'), 'info');
      }
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
    } finally {
      setSyncingNow(false);
    }
  }, [handleLeaderboardDirty, handleStatusUpdated, status, syncingNow, t]);

  const handleUpdateSyncInterval = useCallback(async (syncIntervalSeconds: number) => {
    if (!status || togglingReporting) return;
    setTogglingReporting(true);
    try {
      const next = await updateRankingSettings({
        syncIntervalSeconds,
        configRevision: status.config_revision,
      });
      handleStatusUpdated(next);
      publishGlobalNotice(
        t('ranking.toast.interval_updated', { interval: formatIntervalText(next.sync_interval_seconds) }),
        'success',
      );
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
    } finally {
      setTogglingReporting(false);
    }
  }, [formatIntervalText, handleStatusUpdated, status, t, togglingReporting]);

  const handleRefreshAll = useCallback(async () => {
    setRefreshing(true);
    const startedAt = Date.now();
    const statusReq = ++statusReqRef.current;
    const boardReq = ++boardReqRef.current;
    setBoardLoading(true);
    setBoardError(null);
    try {
      const [statusResult, boardResult] = await Promise.allSettled([
        getRankingStatus(true),
        getRankingLeaderboard(board, period, true),
      ]);
      if (statusResult.status === 'fulfilled') {
        if (statusReq === statusReqRef.current && statusUpdatedAtRef.current <= startedAt) {
          statusUpdatedAtRef.current = Date.now();
          setStatus(statusResult.value);
          setStatusError(null);
        }
      } else {
        publishGlobalNotice(parseRankingRpcError(statusResult.reason).message, 'error');
      }
      if (boardResult.status === 'fulfilled') {
        if (boardReq === boardReqRef.current) {
          setLeaderboard(boardResult.value);
          setBoardError(null);
        }
      } else if (boardReq === boardReqRef.current) {
        const parsed = parseRankingRpcError(boardResult.reason);
        setBoardError({ code: parsed.code, message: parsed.message });
      }
    } finally {
      setRefreshing(false);
      if (boardReq === boardReqRef.current) {
        setBoardLoading(false);
      }
    }
  }, [board, period]);

  const nowMs = useVisibleNowMs();
  const rollover = useMemo(() => describeRankingRollover(period, nowMs), [period, nowMs]);
  const rolloverAtMs = rollover?.atMS;
  const passedRolloverRef = useRef<{ period: RankingPeriod; atMS: number | undefined }>({
    period,
    atMS: rolloverAtMs,
  });

  useEffect(() => {
    const prev = passedRolloverRef.current;
    passedRolloverRef.current = { period, atMS: rolloverAtMs };
    if (prev.period === period && prev.atMS !== undefined && rolloverAtMs !== undefined && rolloverAtMs > prev.atMS) {
      setRefreshSeq((v) => v + 1);
      void loadStatus({ quiet: true, refresh: true });
    }
  }, [loadStatus, period, rolloverAtMs]);

  const myClientId = leaderboard?.my_client_id || status?.client_id;
  const myEntry = leaderboard?.my_entry ?? null;
  const allEntries = useMemo(() => leaderboard?.entries ?? [], [leaderboard?.entries]);
  const filteredEntries = useMemo(() => filterRankingEntries(allEntries, searchText), [allEntries, searchText]);
  const isSelfListed = Boolean(myClientId && allEntries.some((entry) => entry.client_id === myClientId));
  const isSearching = searchText.trim() !== '';

  const statusNotice = useMemo(() => {
    if (!status) return null;
    switch (status.participation_state) {
      case 'pending_oauth':
        return status.pending_oauth?.is_expired
          ? <Notice tone="warn" title={t('ranking.strip.pending_expired')} />
          : null;
      case 'server_id_mismatch':
        return <Notice tone="warn" title={t('ranking.strip.server_id_mismatch_notice')} />;
      case 'service_url_mismatch':
        return <Notice tone="warn" title={t('ranking.strip.service_url_mismatch_notice')} />;
      case 'disabled':
        return <Notice tone="error" title={t('ranking.strip.disabled_notice')} />;
      case 'auth_invalid':
        return <Notice tone="error" title={t('ranking.strip.auth_invalid_notice')} />;
      case 'not_joined':
        return status.cpa_server_id_checked && !status.cpa_server_id
          ? <Notice tone="warn" title={t('ranking.strip.cpa_server_id_missing')} />
          : null;
      case 'active':
      case 'paused':
        return status.usage_ingest_active
          ? null
          : <Notice tone="warn" title={t('ranking.strip.ingest_disabled_notice')} />;
      default:
        return null;
    }
  }, [status, t]);

  const hasSeat = Boolean(
    status?.has_credential
    && status.client_id
    && status.display_name
    && status.participation_state !== 'withdrawn',
  );
  const seatTone = status
    ? rankingParticipationTone(status.participation_state, status.reporting_enabled)
    : 'neutral';

  const todayTooltipContent = useMemo(() => {
    if (!status) return null;
    const today = status.today;
    const committedText = today.committed_revision > 0
      ? formatRankingExactCount(String(today.committed_tokens))
      : t('ranking.drawer.not_synced_yet');
    return (
      <div className="ranking-tip-card">
        <div className="ranking-tip-heading">{`${t('ranking.drawer.today_label')} (${today.utc_day})`}</div>
        <div className="ranking-tip-row">
          <span>{t('ranking.table.tokens')}</span>
          <span>{formatRankingExactCount(String(today.local_tokens))}</span>
        </div>
        <div className="ranking-tip-row">
          <span>{t('ranking.table.requests')}</span>
          <span>{today.local_requests.toLocaleString('en-US')}</span>
        </div>
        <div className="ranking-tip-row">
          <span>{t('ranking.drawer.committed_stats')}</span>
          <span>{committedText}</span>
        </div>
        <div className="ranking-tip-note">{t('ranking.strip.local_scope_note')}</div>
      </div>
    );
  }, [status, t]);

  const syncIntervalText = formatIntervalText(status?.sync_interval_seconds);
  const canToggleReporting = Boolean(
    status && (status.participation_state === 'active' || status.participation_state === 'paused'),
  );
  const scheduleSwitchDisabled = Boolean(
    !status
    || togglingReporting
    || (!status.usage_ingest_active && !status.reporting_enabled),
  );

  const seatLine = status ? (
    <span className="ranking-seat-line">
      <Badge
        tone={seatTone}
        dot
        data-testid="ranking-participation-state"
      >
        {t(`ranking.status.${status.participation_state}` as MessageKey)}
      </Badge>
      {status.participation_state === 'active' && status.reporting_enabled ? (
        <>
          <span className="ranking-seat-sep" aria-hidden="true">·</span>
          <span className="ranking-seat-meta-item" data-testid="ranking-schedule-cadence">
            {t('ranking.schedule.interval_badge', { interval: syncIntervalText })}
          </span>
        </>
      ) : null}
      {status.has_credential ? (
        <>
          <span className="ranking-seat-sep" aria-hidden="true">·</span>
          <Tooltip content={todayTooltipContent} placement="bottom">
            <span className="ranking-seat-today" tabIndex={0}>
              {t('ranking.strip.today_tokens', {
                tokens: formatRankingCount(String(status.today.local_tokens), locale),
              })}
            </span>
          </Tooltip>
        </>
      ) : null}
      {status.last_sync_at_ms ? (
        <>
          <span className="ranking-seat-sep" aria-hidden="true">·</span>
          <span className="ranking-seat-meta-item">
            {t('ranking.strip.last_sync', { time: formatLocalMonthDayTime(status.last_sync_at_ms) })}
          </span>
        </>
      ) : null}
      {!status.is_default_service ? (
        <>
          <span className="ranking-seat-sep" aria-hidden="true">·</span>
          <span className="ranking-seat-meta-item">{t('ranking.modal.service_custom')}</span>
        </>
      ) : null}
    </span>
  ) : statusLoading ? (
    <span className="ranking-seat-line-skeleton" aria-hidden="true" />
  ) : undefined;

  const primaryAction = (() => {
    if (!status) return null;
    switch (status.participation_state) {
      case 'not_joined':
        return (
          <Button
            variant="primary"
            icon={<GithubMark size={15} />}
            onClick={() => setJoinModalMode('join')}
            data-testid="ranking-join-btn"
          >
            {t('ranking.action.join')}
          </Button>
        );
      case 'withdrawn':
        return (
          <Button
            variant="primary"
            icon={<GithubMark size={15} />}
            onClick={() => setJoinModalMode('rejoin')}
            data-testid="ranking-rejoin-btn"
          >
            {t('ranking.action.rejoin')}
          </Button>
        );
      case 'pending_oauth':
        return (
          <Button
            variant="primary"
            icon={<GithubMark size={15} />}
            onClick={() => setJoinModalMode(status.has_credential ? 'rejoin' : 'join')}
            data-testid="ranking-resume-oauth-btn"
          >
            {t('ranking.action.resume_oauth')}
          </Button>
        );
      default:
        return null;
    }
  })();

  const scheduleTooltip = status
    ? !status.usage_ingest_active && !status.reporting_enabled
      ? t('ranking.strip.ingest_disabled_notice')
      : t(
        status.reporting_enabled ? 'ranking.schedule.header_tip_on' : 'ranking.schedule.header_tip_off',
        { interval: syncIntervalText },
      )
    : undefined;

  const canManualUpload = Boolean(
    status
    && status.has_credential
    && status.client_id
    && (
      status.participation_state === 'active'
      || status.participation_state === 'paused'
      || status.participation_state === 'disabled'
    ),
  );
  const manualUploadDisabled = !status || syncingNow || !status.usage_ingest_active;

  useEffect(() => {
    if (isManageOpen || !canToggleReporting) {
      setSchedulePopoverOpen(false);
    }
  }, [canToggleReporting, isManageOpen]);

  const manualUploadAction = status && canManualUpload ? (
    <Tooltip
      content={
        !status.usage_ingest_active
          ? t('ranking.strip.ingest_disabled_notice')
          : t('ranking.schedule.manual_upload_tip')
      }
      placement="bottom"
    >
      <Button
        className="ranking-manual-upload-btn"
        size="sm"
        variant="secondary"
        loading={syncingNow}
        disabled={manualUploadDisabled}
        icon={<Upload size={14} aria-hidden="true" />}
        onClick={() => void handleManualUpload()}
        data-testid="ranking-header-manual-upload"
      >
        {t('ranking.action.manual_upload')}
      </Button>
    </Tooltip>
  ) : null;

  const scheduleAction = status && canToggleReporting ? (
    <div
      ref={schedulePillRef}
      className="ranking-schedule-pill"
      data-active={status.reporting_enabled ? 'true' : undefined}
      data-open={schedulePopoverOpen ? 'true' : undefined}
      data-disabled={scheduleSwitchDisabled ? 'true' : undefined}
      data-testid="ranking-header-schedule-pill"
    >
      <Tooltip content={scheduleTooltip} placement="bottom" disabled={schedulePopoverOpen}>
        <button
          type="button"
          className="ranking-schedule-pill-trigger"
          aria-expanded={schedulePopoverOpen}
          aria-haspopup="dialog"
          aria-label={t('ranking.schedule.expand_interval')}
          onClick={() => setSchedulePopoverOpen((open) => !open)}
          data-testid="ranking-header-schedule-trigger"
        >
          <Clock size={14} className="ranking-schedule-pill-icon" aria-hidden="true" />
          <span className="ranking-schedule-pill-label">
            {t('ranking.drawer.reporting_switch')}
          </span>
          {status.reporting_enabled ? (
            <span className="ranking-schedule-pill-interval" data-testid="ranking-header-schedule-interval">
              {t('ranking.schedule.interval_badge', { interval: syncIntervalText })}
            </span>
          ) : null}
          <ChevronDown
            size={13}
            className="ranking-schedule-pill-chevron"
            data-open={schedulePopoverOpen ? 'true' : undefined}
            aria-hidden="true"
          />
        </button>
      </Tooltip>
      <span className="ranking-schedule-pill-sep" aria-hidden="true" />
      <Switch
        id={scheduleSwitchId}
        size="sm"
        checked={status.reporting_enabled}
        disabled={scheduleSwitchDisabled}
        onChange={(event) => void handleHeaderToggleReporting(event.currentTarget.checked)}
        aria-label={t('ranking.drawer.reporting_switch')}
        data-testid="ranking-header-schedule-switch"
      />
    </div>
  ) : null;

  const manageAction = status ? (hasSeat ? (
    <Button
      className="ranking-seat-button"
      onClick={handleOpenManage}
      aria-label={t('ranking.action.seat_label', { name: status.display_name ?? '' })}
      aria-haspopup="dialog"
      data-testid="ranking-manage-btn"
      icon={(
        <span className="ranking-seat-button-avatar" data-tone={seatTone}>
          <RankingAvatar
            avatarUrl={status.avatar_url}
            avatarId={status.avatar_id}
            name={status.display_name ?? ''}
            size={20}
          />
        </span>
      )}
    >
      <span className="ranking-seat-button-name">{status.display_name}</span>
    </Button>
  ) : (
    <IconButton
      variant="ghost"
      aria-label={t('ranking.action.manage')}
      title={t('ranking.action.manage')}
      onClick={handleOpenManage}
      data-testid="ranking-manage-btn"
    >
      <Settings size={16} aria-hidden="true" />
    </IconButton>
  )) : null;

  const boardWindow = leaderboard
    ? describeRankingWindow(leaderboard.period, leaderboard.start, leaderboard.end, leaderboard.generated_at.slice(0, 4))
    : null;

  const rolloverTooltipContent = useMemo(() => {
    if (!rollover) return null;
    const offset = formatLocalTimeZoneOffset(rollover.atMS);
    return (
      <div className="ranking-tip-card">
        <div className="ranking-tip-heading">{t('ranking.rollover.tip_heading')}</div>
        <div className="ranking-tip-row">
          <span>UTC</span>
          <span>{formatUtcMonthDayTime(rollover.atMS)}</span>
        </div>
        {offset !== 'UTC+0' && offset !== 'UTC-0' ? (
          <div className="ranking-tip-row">
            <span>{offset}</span>
            <span>{formatLocalMonthDayTime(rollover.atMS)}</span>
          </div>
        ) : null}
        <div className="ranking-tip-note">{t('ranking.rollover.tip_note')}</div>
      </div>
    );
  }, [rollover, t]);

  const isBoardUnavailable = boardError?.code === 'leaderboard_unavailable'
    || boardError?.code === 'ranking_unavailable';
  const boardErrorDetail = boardError
    ? isBoardUnavailable
      ? t('ranking.table.load_error_unavailable')
      : boardError.message
    : undefined;

  const periodItems = useMemo(
    () => RANKING_PERIODS.map((item) => ({
      value: item,
      label: t(PERIOD_LABEL_KEYS[item]),
    })),
    [t],
  );

  const updatedTime = leaderboard?.generated_at ? formatLocalHourMinute(leaderboard.generated_at) : '';

  return (
    <section className="page ranking-page" data-testid="ranking-page">
      <PageHeader
        title={t('ranking.title')}
        subtitle={seatLine}
        actions={(
          <>
            {status?.service_url ? (
              <IconButton
                variant="ghost"
                aria-label={t('ranking.action.open_external')}
                title={t('ranking.action.open_external')}
                onClick={() => void openExternalUrl({ url: status.service_url })}
              >
                <ExternalLink size={16} aria-hidden="true" />
              </IconButton>
            ) : null}
            <IconButton
              variant="ghost"
              aria-label={t('ranking.action.refresh')}
              title={t('ranking.action.refresh')}
              disabled={refreshing || boardLoading}
              onClick={() => void handleRefreshAll()}
              data-testid="ranking-refresh-btn"
            >
              <RefreshCw
                size={16}
                className={refreshing || boardLoading ? 'ranking-spin' : undefined}
                aria-hidden="true"
              />
            </IconButton>
            {manualUploadAction}
            {scheduleAction}
            {manageAction}
            {primaryAction}
          </>
        )}
      />

      {statusNotice ? <div data-testid="ranking-status-strip">{statusNotice}</div> : null}

      {statusError ? (
        <Notice
          tone="error"
          title={t('ranking.table.load_error_title')}
          action={
            <Button size="sm" onClick={() => void loadStatus({ refresh: true })}>
              {t('ranking.action.refresh')}
            </Button>
          }
        >
          {statusError}
        </Notice>
      ) : null}

      <section className="ranking-board-panel" aria-label={t('ranking.title')}>
        <header className="ranking-board-toolbar">
          <div className="ranking-board-pills" role="tablist" aria-label={t('ranking.title')} data-testid="ranking-board-tabs">
            {RANKING_BOARDS.map((item) => {
              const active = board === item;
              return (
                <button
                  key={item}
                  id={`ranking-board-tab-${item}`}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  className="ranking-board-pill"
                  data-active={active ? 'true' : undefined}
                  onClick={() => {
                    setBoard(item);
                    setSearchText('');
                  }}
                >
                  {t(BOARD_LABEL_KEYS[item])}
                </button>
              );
            })}
            <Tooltip
              content={t(BOARD_FORMULA_KEYS[board])}
              meta={t(BOARD_LABEL_KEYS[board])}
              placement="bottom"
            >
              <button
                type="button"
                className="ranking-formula-btn"
                aria-label={t('ranking.table.formula_label')}
              >
                <Info size={15} aria-hidden="true" />
              </button>
            </Tooltip>
          </div>
          <SegmentedControl<RankingPeriod>
            items={periodItems}
            value={period}
            onChange={(next) => setPeriod(next)}
            className="compact ranking-period-tabs"
            aria-label={t('ranking.title')}
            data-testid="ranking-period-tabs"
          />
        </header>

        <div className="ranking-board-panel-body">
          {boardError && !leaderboard ? (
            <Notice
              tone={isBoardUnavailable ? 'info' : 'error'}
              title={t('ranking.table.load_error_title')}
              action={
                <Button size="sm" onClick={() => void loadLeaderboard(board, period, true)}>
                  {t('ranking.action.refresh')}
                </Button>
              }
            >
              {boardErrorDetail}
            </Notice>
          ) : !leaderboard ? (
            <div className="ranking-board-skeleton" aria-busy="true" aria-label={t('common.loading')}>
              <div className="ranking-loading-placeholder is-head" />
              <div className="ranking-loading-placeholder is-tall" />
            </div>
          ) : (
            <div className="ranking-board-body" data-fetching={boardLoading ? 'true' : undefined}>
              {boardError ? (
                <Notice
                  tone="warn"
                  title={t('ranking.table.load_error_title')}
                  action={
                    <Button size="sm" onClick={() => void loadLeaderboard(board, period, true)}>
                      {t('ranking.action.refresh')}
                    </Button>
                  }
                >
                  {boardErrorDetail}
                </Notice>
              ) : null}

              <div className="ranking-board-heading-bar">
                <div className="ranking-board-heading-left">
                  <h2 className="ranking-board-heading">
                    <span>{t(PERIOD_LABEL_KEYS[period])}</span>
                    <span className="ranking-board-heading-dot" aria-hidden="true">•</span>
                    <span>{t(BOARD_LABEL_KEYS[board])}</span>
                  </h2>
                  <div className="ranking-meta-line ranking-board-meta">
                    {boardWindow ? (
                      <span>{t(boardWindow.key as MessageKey, boardWindow.params)}</span>
                    ) : null}
                    {boardWindow ? <span aria-hidden="true">·</span> : null}
                    <span>
                      {leaderboard.total_entries === 1
                        ? t('ranking.table.participants_one')
                        : t('ranking.table.participants_count', { count: String(leaderboard.total_entries) })}
                    </span>
                    {rollover ? (
                      <>
                        <span aria-hidden="true">·</span>
                        <Tooltip content={rolloverTooltipContent} placement="bottom">
                          <span
                            className="ranking-board-rollover"
                            tabIndex={0}
                            data-testid="ranking-rollover"
                          >
                            {t(rollover.phraseKey as MessageKey, {
                              countdown: t(rollover.countdown.key as MessageKey, rollover.countdown.params),
                            })}
                          </span>
                        </Tooltip>
                      </>
                    ) : null}
                  </div>
                </div>

                <div className="ranking-board-heading-right">
                  {updatedTime ? (
                    <span className="ranking-meta-line ranking-meta-desktop-only">
                      {t('ranking.table.updated_at', { time: updatedTime })}
                    </span>
                  ) : null}
                  {(allEntries.length > SEARCH_THRESHOLD || isSearching) ? (
                    <SearchInput
                      size="compact"
                      value={searchText}
                      onChange={setSearchText}
                      placeholder={t('ranking.table.search_placeholder')}
                      aria-label={t('ranking.table.search_placeholder')}
                      containerClassName="ranking-board-search"
                      data-testid="ranking-search-input"
                    />
                  ) : null}
                </div>
              </div>

              <RankingBoardList
                board={board}
                entries={filteredEntries}
                isSelfListed={isSelfListed}
                myClientId={myClientId}
                myEntry={myEntry}
                emptyText={isSearching ? t('ranking.table.filter_empty_title') : t('ranking.table.empty_title')}
              />

              <RankingAttribution />
            </div>
          )}
        </div>
      </section>

      {status ? (
        <>
          <Popover
            open={schedulePopoverOpen && canToggleReporting}
            onClose={() => setSchedulePopoverOpen(false)}
            anchor={schedulePillRef}
            align="end"
            gap={8}
            width={384}
            className="ranking-schedule-popover"
            ariaLabel={t('ranking.drawer.reporting_switch')}
          >
            <div
              className="ranking-schedule-popover-body"
              data-active={status.reporting_enabled ? 'true' : undefined}
              data-testid="ranking-schedule-popover"
            >
              <div className="ranking-schedule-popover-head">
                <span className="ranking-schedule-popover-icon" aria-hidden="true">
                  <Clock size={15} />
                </span>
                <div className="ranking-schedule-popover-copy">
                  <div className="ranking-schedule-popover-title-line">
                    <span className="ranking-schedule-popover-title">
                      {t('ranking.drawer.reporting_switch')}
                    </span>
                    <Badge
                      tone={status.reporting_enabled ? 'success' : 'neutral'}
                      size="sm"
                      data-testid="ranking-popover-schedule-badge"
                    >
                      {status.reporting_enabled
                        ? t('ranking.schedule.interval_badge', { interval: syncIntervalText })
                        : t('ranking.schedule.off_badge')}
                    </Badge>
                  </div>
                  <p className="ranking-schedule-popover-desc">
                    {t(
                      status.reporting_enabled ? 'ranking.schedule.desc_on' : 'ranking.schedule.desc_off',
                      { interval: syncIntervalText },
                    )}
                  </p>
                </div>
              </div>
              <RankingIntervalEditor
                savedSeconds={normalizeRankingSyncIntervalSeconds(status.sync_interval_seconds)}
                disabled={togglingReporting}
                testIdPrefix="ranking-popover-interval"
                onApply={handleUpdateSyncInterval}
              />
            </div>
          </Popover>
          <RankingJoinModal
            open={joinModalMode !== null}
            mode={joinModalMode ?? 'join'}
            status={status}
            onClose={() => setJoinModalMode(null)}
            onStatusUpdated={handleStatusUpdated}
            onLeaderboardDirty={handleLeaderboardDirty}
          />
          <RankingManageDrawer
            open={isManageOpen}
            status={status}
            togglingReporting={togglingReporting}
            onToggleReporting={async (enabled) => {
              await handleToggleReporting(enabled);
            }}
            onUpdateSyncInterval={handleUpdateSyncInterval}
            onClose={() => setIsManageOpen(false)}
            onStatusUpdated={handleStatusUpdated}
            onLeaderboardDirty={handleLeaderboardDirty}
            onOpenSyncModal={() => {
              setIsManageOpen(false);
              setJoinModalMode('sync');
            }}
          />
        </>
      ) : null}
    </section>
  );
}
