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
import { cancelRankingPendingRegistration, completeRankingRegistration, getRankingPreview, getRankingStatus, startRankingRegistration } from '../../services/ranking';
import { computePreviewModelShares, parseRankingRpcError, type RankingCompleteOutcome, type RankingPreviewSnapshot, type RankingStatus } from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { GithubMark } from './RankingMark';
import { RankingTerms } from './RankingTerms';
import { formatIntervalText } from './rankingShared';

export interface RankingJoinModalProps {
  open: boolean; mode: 'join' | 'rejoin' | 'sync'; status: RankingStatus;
  onClose: () => void; onStatusUpdated: (next: RankingStatus) => void; onLeaderboardDirty: () => void;
}

const POLL_MS = 2500;
const OUTCOME_NOTICE: Partial<Record<string, [MessageKey, 'info' | 'warn']>> = {
  denied: ['ranking.toast.oauth_denied', 'info'], expired: ['ranking.toast.oauth_expired', 'warn'],
  closed: ['ranking.toast.oauth_closed', 'warn'], seat_limit: ['ranking.toast.oauth_seat_limit', 'warn'],
};
const retryDelay = (secs?: number) =>
  Math.max(POLL_MS, Math.min(2_147_483_647, (typeof secs === 'number' && Number.isFinite(secs) && secs > 0 ? secs : 0) * 1000));

export function RankingJoinModal({ open, mode, status, onClose, onStatusUpdated, onLeaderboardDirty }: RankingJoinModalProps) {
  const { t } = useI18n();
  const isSync = mode === 'sync';
  const [isAgreed, setIsAgreed] = useState(false);
  const [isPreviewExpanded, setIsPreviewExpanded] = useState(false);
  const [previewData, setPreviewData] = useState<RankingPreviewSnapshot | null>(null);
  const [starting, setStarting] = useState(false);
  const [checking, setChecking] = useState(false);
  const [canceling, setCanceling] = useState(false);

  const epochRef = useRef(0), settledRef = useRef(false), completingRef = useRef(false), delayRef = useRef(POLL_MS);
  const rescheduleRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    epochRef.current += 1; completingRef.current = false; setChecking(false);
    if (open) { settledRef.current = false; setIsPreviewExpanded(false); setPreviewData(null); setIsAgreed(false); delayRef.current = POLL_MS; }
  }, [open]);

  useEffect(() => {
    if (!open || !isPreviewExpanded || previewData) return undefined;
    let cancelled = false;
    void getRankingPreview('today').then(res => { if (!cancelled) setPreviewData(res); }).catch(() => {});
    return () => { cancelled = true; };
  }, [open, isPreviewExpanded, previewData]);

  const handleOutcome = useCallback((res: RankingCompleteOutcome) => {
    if (settledRef.current) return;
    if (res.outcome !== 'pending' && !res.status.pending_oauth) { epochRef.current += 1; settledRef.current = true; completingRef.current = false; setChecking(false); }
    onStatusUpdated(res.status);
    if (res.outcome === 'pending') { delayRef.current = retryDelay(res.retry_after_seconds); return; }
    if (res.outcome === 'completed') { onLeaderboardDirty(); publishGlobalNotice(t(isSync ? 'ranking.toast.profile_synced' : 'ranking.toast.joined'), 'success'); onClose(); return; }
    const mapped = OUTCOME_NOTICE[res.outcome];
    if (mapped) { publishGlobalNotice(t(mapped[0]), mapped[1]); return; }
    if (res.retry_after_seconds) delayRef.current = retryDelay(res.retry_after_seconds);
    publishGlobalNotice(res.error_message || res.error_code || t('ranking.day_status.error'), 'error');
  }, [isSync, onClose, onLeaderboardDirty, onStatusUpdated, t]);

  const checkNow = useCallback((): boolean => {
    if (completingRef.current || settledRef.current) return false;
    completingRef.current = true; setChecking(true);
    const epoch = epochRef.current;
    void completeRankingRegistration()
      .then(res => { if (epoch === epochRef.current) handleOutcome(res); })
      .catch(err => {
        if (epoch !== epochRef.current) return;
        const parsed = parseRankingRpcError(err);
        if (parsed.code !== 'no_pending_registration') { publishGlobalNotice(parsed.message, 'error'); return; }
        const nextEpoch = ++epochRef.current;
        void getRankingStatus().then(next => {
          if (nextEpoch !== epochRef.current) return;
          if (!(next.pending_oauth && !next.pending_oauth.is_expired)) settledRef.current = true;
          onStatusUpdated(next);
          if (!isSync && next.client_id && (next.participation_state === 'active' || next.participation_state === 'paused')) { onLeaderboardDirty(); onClose(); }
        }).catch(e => {
          if (nextEpoch === epochRef.current) publishGlobalNotice(parseRankingRpcError(e).message, 'error');
        }).finally(() => {
          if (nextEpoch !== epochRef.current) return;
          completingRef.current = false; setChecking(false);
          if (!settledRef.current) rescheduleRef.current?.();
        });
      })
      .finally(() => {
        if (epoch !== epochRef.current) return;
        completingRef.current = false; setChecking(false);
        if (!settledRef.current) rescheduleRef.current?.();
      });
    return true;
  }, [handleOutcome, isSync, onClose, onLeaderboardDirty, onStatusUpdated]);

  const isPendingActive = Boolean(status.pending_oauth && !status.pending_oauth.is_expired);

  useEffect(() => {
    if (!open || !isPendingActive) return undefined;
    let cancelled = false, timer: number | undefined;
    const clear = () => { if (timer !== undefined) { window.clearTimeout(timer); timer = undefined; } };
    const schedule = () => { if (!cancelled) { clear(); timer = window.setTimeout(() => { timer = undefined; if (!cancelled) checkNow(); }, delayRef.current); } };
    const onVis = () => { if (document.visibilityState === 'visible' && !checkNow() && !completingRef.current && !settledRef.current) schedule(); };
    const onFocus = () => { checkNow(); };
    rescheduleRef.current = schedule; schedule();
    document.addEventListener('visibilitychange', onVis); window.addEventListener('focus', onFocus);
    return () => { cancelled = true; clear(); document.removeEventListener('visibilitychange', onVis); window.removeEventListener('focus', onFocus); if (rescheduleRef.current === schedule) rescheduleRef.current = null; };
  }, [open, isPendingActive, checkNow]);

  const runAction = async (setBusy: (v: boolean) => void, op: () => Promise<RankingStatus>, settled: boolean) => {
    setBusy(true);
    try {
      const next = await op();
      epochRef.current += 1; settledRef.current = settled; completingRef.current = false; setChecking(false);
      if (!settled) delayRef.current = POLL_MS;
      onStatusUpdated(next);
      if (!settled && next.pending_oauth?.authorize_url) void openExternalUrl({ url: next.pending_oauth.authorize_url });
    } catch (err) { publishGlobalNotice(parseRankingRpcError(err).message, 'error'); }
    finally { setBusy(false); }
  };

  const previewShares = useMemo(() => computePreviewModelShares(previewData?.items ?? []).slice(0, 8), [previewData?.items]);
  if (!open) return null;

  const missingServerID = status.cpa_server_id_checked && !status.cpa_server_id;
  const seatName = status.display_name || t('ranking.modal.seat_preview_placeholder');

  return (
    <Dialog size="md" scrollable title={t(isSync ? 'ranking.modal.sync_title' : mode === 'rejoin' ? 'ranking.modal.rejoin_title' : 'ranking.modal.join_title')}
      onClose={onClose} dismissOnBackdrop={!starting} data-testid="ranking-join-modal" actions={
        <div className="ranking-join-footer">
          <div className="ranking-join-footer-start">
            {!isPendingActive && !isSync ? <Button variant="link" onClick={() => setIsPreviewExpanded(p => !p)} aria-expanded={isPreviewExpanded} data-testid="ranking-modal-preview-toggle">{t('ranking.modal.preview_toggle')}</Button> : null}
          </div>
          <div className="ranking-join-footer-end">
            {isPendingActive ? <>
              <Button variant="ghost" loading={canceling} onClick={() => void runAction(setCanceling, cancelRankingPendingRegistration, true)} data-testid="ranking-cancel-oauth">{t('ranking.action.cancel_oauth')}</Button>
              <Button icon={<RefreshCw size={14} aria-hidden="true" />} loading={checking} onClick={() => checkNow()} data-testid="ranking-check-oauth">{t('ranking.action.check_oauth')}</Button>
              <Button variant="primary" icon={<ExternalLink size={14} aria-hidden="true" />} data-testid="ranking-open-authorize"
                onClick={() => { if (status.pending_oauth?.authorize_url) void openExternalUrl({ url: status.pending_oauth.authorize_url }); }}>{t('ranking.action.open_authorize')}</Button>
            </> : <Button variant="primary" icon={<GithubMark size={15} />} loading={starting} disabled={missingServerID || (!isSync && !isAgreed)} onClick={() => void runAction(setStarting, startRankingRegistration, false)} data-testid="ranking-start-oauth">{t('ranking.modal.start_github')}</Button>}
          </div>
        </div>
      }>
      <div className="ranking-join-body">
        {missingServerID ? <Notice tone="warn" title={t('ranking.strip.cpa_server_id_missing')} data-testid="ranking-modal-server-id-missing" /> : null}
        {isPendingActive ? (
          <div className="ranking-join-waiting" data-testid="ranking-oauth-waiting">
            <span className="ranking-join-waiting-pulse" aria-hidden="true"><GithubMark size={24} /></span>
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
          <RankingTerms serviceURL={status.service_url} isDefaultService={status.is_default_service}
            syncIntervalText={formatIntervalText(t, status.sync_interval_seconds)} isAgreed={isAgreed} onAgreedChange={setIsAgreed}
            isPreviewExpanded={isPreviewExpanded} previewShares={previewShares} isPreviewLoaded={Boolean(previewData)} />
        )}
      </div>
    </Dialog>
  );
}
