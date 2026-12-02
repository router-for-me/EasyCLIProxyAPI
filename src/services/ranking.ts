import { invoke as nativeInvoke } from './platform';
import { selectedTargetRevision } from './remoteCpa';
import type {
  RankingBoard,
  RankingCompleteOutcome,
  RankingLeaderboardResponse,
  RankingPeriod,
  RankingPreviewSnapshot,
  RankingStatus,
  RankingSyncResult,
} from '../types/ranking';

const invokeRanking = <T,>(command: string, args?: Record<string, unknown>) =>
  nativeInvoke<T>(command, { ...args, targetRevision: selectedTargetRevision() });

export function getRankingStatus(refresh = false): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('get_ranking_status', { refresh });
}

export function getRankingLeaderboard(
  board: RankingBoard,
  period: RankingPeriod,
  refresh = false,
): Promise<RankingLeaderboardResponse> {
  return invokeRanking<RankingLeaderboardResponse>('get_ranking_leaderboard', {
    board,
    period,
    refresh,
  });
}

export function getRankingPreview(day: 'today' | 'yesterday' = 'today'): Promise<RankingPreviewSnapshot> {
  return invokeRanking<RankingPreviewSnapshot>('get_ranking_preview', { day });
}

export function updateRankingSettings(payload: {
  reportingEnabled?: boolean;
  syncIntervalSeconds?: number;
  configRevision?: number;
}): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('update_ranking_settings', payload);
}

export function startRankingRegistration(): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('start_ranking_registration');
}

export function completeRankingRegistration(): Promise<RankingCompleteOutcome> {
  return invokeRanking<RankingCompleteOutcome>('complete_ranking_registration');
}

export function cancelRankingPendingRegistration(): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('cancel_ranking_pending_registration');
}

export function syncRankingNow(payload?: {
  forceConflictOverride?: boolean;
  targetDay?: string;
}): Promise<RankingSyncResult> {
  return invokeRanking<RankingSyncResult>('sync_ranking_now', payload ?? {});
}

export function withdrawRanking(): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('withdraw_ranking');
}

export function resetRankingLocal(): Promise<RankingStatus> {
  return invokeRanking<RankingStatus>('reset_ranking_local');
}

type AvatarResponse = { data_url: string };

const AVATAR_CACHE_LIMIT = 256;
const avatarCache = new Map<string, string | null>();
const avatarInflight = new Map<string, Promise<string | null>>();

export function loadRankingAvatarDataUrl(params: {
  githubAvatarUrl?: string | null;
  avatarId?: string | null;
}): Promise<string | null> {
  const gh = params.githubAvatarUrl?.trim() || '';
  const id = params.avatarId?.trim() || '';
  if (!gh && !id) return Promise.resolve(null);

  const key = gh ? `gh:${gh}` : `cat:${id}`;
  if (avatarCache.has(key)) {
    return Promise.resolve(avatarCache.get(key) ?? null);
  }
  const existing = avatarInflight.get(key);
  if (existing) return existing;

  const req = invokeRanking<AvatarResponse>('get_ranking_avatar', gh
    ? { githubAvatarUrl: gh }
    : { avatarId: id })
    .then((res) => {
      const dataUrl = res?.data_url || null;
      if (avatarCache.size >= AVATAR_CACHE_LIMIT) {
        avatarCache.clear();
      }
      avatarCache.set(key, dataUrl);
      return dataUrl;
    })
    .catch(() => {
      avatarCache.set(key, null);
      return null;
    })
    .finally(() => {
      avatarInflight.delete(key);
    });

  avatarInflight.set(key, req);
  return req;
}

export function clearRankingAvatarCache(): void {
  avatarCache.clear();
}
