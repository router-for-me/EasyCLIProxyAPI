import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ExternalLink, RefreshCw } from 'lucide-react';
import { publishGlobalNotice } from '../../appNotice';
import { Badge } from '../../components/Badge';
import { Button } from '../../components/Button';
import { Dialog } from '../../components/Dialog';
import { Notice } from '../../components/Notice';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import { openExternalUrl } from '../../services/appSettings';
import {
  cancelRankingPendingRegistration,
  completeRankingRegistration,
  getRankingPreview,
  getRankingStatus,
  startRankingRegistration,
} from '../../services/ranking';
import {
  computePreviewModelShares,
  describeRankingSyncInterval,
  parseRankingRpcError,
  type RankingCompleteOutcome,
  type RankingPreviewSnapshot,
  type RankingStatus,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { GithubMark } from './RankingMark';
import { RankingTerms } from './RankingTerms';

export interface RankingJoinModalProps {
  open: boolean;
  mode: 'join' | 'rejoin' | 'sync';
  status: RankingStatus;
  onClose: () => void;
  onStatusUpdated: (next: RankingStatus) => void;
  onLeaderboardDirty: () => void;
}

const OAUTH_POLL_INTERVAL_MS = 2500;
const MAX_TIMEOUT_MS = 2_147_483_647;

function pollDelayFromRetryAfter(retryAfterSeconds?: number): number {
  const seconds = typeof retryAfterSeconds === 'number' && Number.isFinite(retryAfterSeconds) && retryAfterSeconds > 0
    ? retryAfterSeconds
    : 0;
  return Math.max(OAUTH_POLL_INTERVAL_MS, Math.min(MAX_TIMEOUT_MS, seconds * 1000));
}

export function RankingJoinModal({
  open,
  mode,
  status,
  onClose,
  onStatusUpdated,
  onLeaderboardDirty,
}: RankingJoinModalProps) {
  const { t } = useI18n();
  const isSync = mode === 'sync';

  const [isAgreed, setIsAgreed] = useState(false);
  const [isPreviewExpanded, setIsPreviewExpanded] = useState(false);
  const [previewData, setPreviewData] = useState<RankingPreviewSnapshot | null>(null);
  const [starting, setStarting] = useState(false);
  const [checking, setChecking] = useState(false);
  const [canceling, setCanceling] = useState(false);

  const attemptEpochRef = useRef(0);
  const isSettledRef = useRef(false);
  const isCompletingRef = useRef(false);
  const nextPollDelayRef = useRef(OAUTH_POLL_INTERVAL_MS);
  const rescheduleRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    attemptEpochRef.current += 1;
    isCompletingRef.current = false;
    if (open) {
      isSettledRef.current = false;
      setIsPreviewExpanded(false);
      setPreviewData(null);
      setIsAgreed(false);
      nextPollDelayRef.current = OAUTH_POLL_INTERVAL_MS;
    }
  }, [open]);

  useEffect(() => {
    if (!open || !isPreviewExpanded || previewData) return undefined;
    let cancelled = false;
    void getRankingPreview('today')
      .then((res) => {
        if (!cancelled) setPreviewData(res);
      })
      .catch(() => {
        /* ignore preview fetch failure inside terms fold */
      });
    return () => {
      cancelled = true;
    };
  }, [open, isPreviewExpanded, previewData]);

  const handleCompleteOutcome = useCallback((result: RankingCompleteOutcome) => {
    if (isSettledRef.current) return;
    const isTerminal = result.outcome !== 'pending' && !result.status.pending_oauth;
    if (isTerminal) {
      attemptEpochRef.current += 1;
      isSettledRef.current = true;
      isCompletingRef.current = false;
    }
    onStatusUpdated(result.status);
    if (result.outcome === 'pending') {
      nextPollDelayRef.current = pollDelayFromRetryAfter(result.retry_after_seconds);
      return;
    }
    if (result.outcome === 'completed') {
      onLeaderboardDirty();
      publishGlobalNotice(t(isSync ? 'ranking.toast.profile_synced' : 'ranking.toast.joined'), 'success');
      onClose();
      return;
    }
    if (result.outcome === 'denied') {
      publishGlobalNotice(t('ranking.toast.oauth_denied'), 'info');
    } else if (result.outcome === 'expired') {
      publishGlobalNotice(t('ranking.toast.oauth_expired'), 'warn');
    } else if (result.outcome === 'closed') {
      publishGlobalNotice(t('ranking.toast.oauth_closed'), 'warn');
    } else if (result.outcome === 'seat_limit') {
      publishGlobalNotice(t('ranking.toast.oauth_seat_limit'), 'warn');
    } else {
      if (result.retry_after_seconds) {
        nextPollDelayRef.current = pollDelayFromRetryAfter(result.retry_after_seconds);
      }
      publishGlobalNotice(result.error_message || result.error_code || t('ranking.day_status.error'), 'error');
    }
  }, [isSync, onClose, onLeaderboardDirty, onStatusUpdated, t]);

  const checkNow = useCallback((): boolean => {
    if (isCompletingRef.current || isSettledRef.current) return false;
    isCompletingRef.current = true;
    setChecking(true);
    const epoch = attemptEpochRef.current;

    void completeRankingRegistration()
      .then((result) => {
        if (epoch !== attemptEpochRef.current) return;
        handleCompleteOutcome(result);
      })
      .catch((err) => {
        if (epoch !== attemptEpochRef.current) return;
        const parsed = parseRankingRpcError(err);
        if (parsed.code === 'no_pending_registration') {
          attemptEpochRef.current += 1;
          const refreshEpoch = attemptEpochRef.current;
          void getRankingStatus()
            .then((next) => {
              if (refreshEpoch !== attemptEpochRef.current) return;
              const stillPending = Boolean(next.pending_oauth && !next.pending_oauth.is_expired);
              if (!stillPending) isSettledRef.current = true;
              onStatusUpdated(next);
              if (!isSync && next.client_id && (next.participation_state === 'active' || next.participation_state === 'paused')) {
                onLeaderboardDirty();
                onClose();
              }
            })
            .catch((statusErr) => {
              publishGlobalNotice(parseRankingRpcError(statusErr).message, 'error');
            });
          return;
        }
        publishGlobalNotice(parsed.message, 'error');
      })
      .finally(() => {
        if (epoch === attemptEpochRef.current) {
          isCompletingRef.current = false;
          setChecking(false);
          if (!isSettledRef.current) {
            rescheduleRef.current?.();
          }
        }
      });
    return true;
  }, [handleCompleteOutcome, isSync, onClose, onLeaderboardDirty, onStatusUpdated]);

  const isPendingActive = Boolean(status.pending_oauth && !status.pending_oauth.is_expired);

  useEffect(() => {
    if (!open || !isPendingActive) return undefined;
    let cancelled = false;
    let timer: number | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
        timer = undefined;
      }
    };
    const schedule = () => {
      if (cancelled) return;
      clearTimer();
      timer = window.setTimeout(() => {
        timer = undefined;
        if (cancelled) return;
        checkNow();
      }, nextPollDelayRef.current);
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') {
        if (!checkNow() && !isCompletingRef.current && !isSettledRef.current) {
          schedule();
        }
      }
    };
    const onFocus = () => {
      checkNow();
    };

    rescheduleRef.current = schedule;
    schedule();
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('focus', onFocus);
    return () => {
      cancelled = true;
      clearTimer();
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('focus', onFocus);
      if (rescheduleRef.current === schedule) rescheduleRef.current = null;
    };
  }, [open, isPendingActive, checkNow]);

  const handleStart = async () => {
    setStarting(true);
    try {
      const next = await startRankingRegistration();
      attemptEpochRef.current += 1;
      isSettledRef.current = false;
      isCompletingRef.current = false;
      nextPollDelayRef.current = OAUTH_POLL_INTERVAL_MS;
      onStatusUpdated(next);
      const url = next.pending_oauth?.authorize_url;
      if (url) {
        void openExternalUrl({ url });
      }
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
    } finally {
      setStarting(false);
    }
  };

  const handleCancelPending = async () => {
    setCanceling(true);
    try {
      const next = await cancelRankingPendingRegistration();
      attemptEpochRef.current += 1;
      isSettledRef.current = true;
      isCompletingRef.current = false;
      onStatusUpdated(next);
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
    } finally {
      setCanceling(false);
    }
  };

  const previewShares = useMemo(
    () => computePreviewModelShares(previewData?.items ?? []).slice(0, 8),
    [previewData?.items],
  );

  if (!open) return null;

  const title = isSync
    ? t('ranking.modal.sync_title')
    : mode === 'rejoin'
      ? t('ranking.modal.rejoin_title')
      : t('ranking.modal.join_title');
  const missingServerID = status.cpa_server_id_checked && !status.cpa_server_id;
  const seatName = status.display_name || t('ranking.modal.seat_preview_placeholder');

  return (
    <Dialog
      size="md"
      scrollable
      title={title}
      onClose={onClose}
      dismissOnBackdrop={!starting}
      data-testid="ranking-join-modal"
      actions={
        <div className="ranking-join-footer">
          <div className="ranking-join-footer-start">
            {!isPendingActive && !isSync ? (
              <Button
                variant="link"
                onClick={() => setIsPreviewExpanded((prev) => !prev)}
                aria-expanded={isPreviewExpanded}
                data-testid="ranking-modal-preview-toggle"
              >
                {t('ranking.modal.preview_toggle')}
              </Button>
            ) : null}
          </div>
          <div className="ranking-join-footer-end">
            {isPendingActive ? (
              <>
                <Button
                  variant="ghost"
                  loading={canceling}
                  onClick={() => void handleCancelPending()}
                  data-testid="ranking-cancel-oauth"
                >
                  {t('ranking.action.cancel_oauth')}
                </Button>
                <Button
                  icon={<RefreshCw size={14} aria-hidden="true" />}
                  loading={checking}
                  onClick={() => checkNow()}
                  data-testid="ranking-check-oauth"
                >
                  {t('ranking.action.check_oauth')}
                </Button>
                <Button
                  variant="primary"
                  icon={<ExternalLink size={14} aria-hidden="true" />}
                  onClick={() => {
                    const url = status.pending_oauth?.authorize_url;
                    if (url) void openExternalUrl({ url });
                  }}
                  data-testid="ranking-open-authorize"
                >
                  {t('ranking.action.open_authorize')}
                </Button>
              </>
            ) : (
              <Button
                variant="primary"
                icon={<GithubMark size={15} />}
                loading={starting}
                disabled={missingServerID || (!isSync && !isAgreed)}
                onClick={() => void handleStart()}
                data-testid="ranking-start-oauth"
              >
                {t('ranking.modal.start_github')}
              </Button>
            )}
          </div>
        </div>
      }
    >
      <div className="ranking-join-body">
        {missingServerID ? (
          <Notice
            tone="warn"
            title={t('ranking.strip.cpa_server_id_missing')}
            data-testid="ranking-modal-server-id-missing"
          />
        ) : null}

        {isPendingActive ? (
          <div className="ranking-join-waiting" data-testid="ranking-oauth-waiting">
            <span className="ranking-join-waiting-pulse" aria-hidden="true">
              <GithubMark size={24} />
            </span>
            <Badge tone="accent">{t('ranking.modal.waiting_github')}</Badge>
            <p className="ranking-join-note">{t('ranking.modal.oauth_hint')}</p>
          </div>
        ) : isSync ? (
          <div className="ranking-join-sync">
            <div className="ranking-join-seat">
              <RankingAvatar avatarUrl={status.avatar_url} avatarId={status.avatar_id} name={seatName} size={34} />
              <span className="ranking-join-seat-name">{seatName}</span>
              <Badge tone="accent" size="sm">{t('ranking.table.you_tag')}</Badge>
            </div>
            <p className="ranking-join-note">{t('ranking.modal.sync_note')}</p>
          </div>
        ) : (
          <RankingTerms
            serviceURL={status.service_url}
            isDefaultService={status.is_default_service}
            syncIntervalText={(() => {
              const desc = describeRankingSyncInterval(status.sync_interval_seconds);
              return t(desc.key as MessageKey, desc.params);
            })()}
            isAgreed={isAgreed}
            onAgreedChange={setIsAgreed}
            isPreviewExpanded={isPreviewExpanded}
            previewShares={previewShares}
            isPreviewLoaded={Boolean(previewData)}
          />
        )}
      </div>
    </Dialog>
  );
}
