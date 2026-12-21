import { resetGrantOperations, RETRY_WINDOW_MS } from './claudeResetOperations';
import { selectResetGrant } from './selectClaudeResetGrant';
import {
  captureQuotaCacheGeneration,
  commitQuotaCacheIfCurrent,
  getQuotaCacheSnapshot,
  updateQuotaCache,
} from './quotaCache';
import { selectedTargetRevision } from './remoteCpa';
import { normalizeAuthIndex, readBoolean } from './managementApi';
import { persistVerifiedCodexSubscription } from './quotaEnrichment';
import {
  consumeClaudeResetCredit, consumeCodexResetCredit, idleQuota, providerForFile, quotaKey, selectableCodexResetCredits,
  type AuthFile, type QuotaState,
} from './quotaService';

const pendingActions = new Set<string>();
type QuotaActionOutcome = 'cancelled' | 'success' | 'refresh-error' | 'cooldown-error' | 'error';

export const canResetCodexQuota = (file: AuthFile, quota: QuotaState): boolean =>
  providerForFile(file) === 'codex'
  && !readBoolean(file, 'disabled')
  && Boolean(normalizeAuthIndex(file.auth_index ?? file.authIndex))
  && quota.status === 'success'
  && quota.actionResult?.status !== 'refresh-error'
  && quota.actionResult?.status !== 'cooldown-error'
  && (quota.resetCredits ?? 0) > 0
  && selectableCodexResetCredits(quota.resetCreditItems).length > 0;

async function runConfirmedQuotaAction(
  file: AuthFile,
  action: 'reset',
  confirmAction: () => Promise<boolean>,
  execute: (file: AuthFile) => Promise<QuotaState>,
): Promise<QuotaActionOutcome> {
  const key = quotaKey(file);
  const original = getQuotaCacheSnapshot()[key];
  const previous = original ?? idleQuota();
  if (pendingActions.has(key) || previous.status === 'loading' || readBoolean(file, 'disabled')) return 'cancelled';
  const generation = captureQuotaCacheGeneration();
  const revision = selectedTargetRevision();
  pendingActions.add(key);
  let pending: QuotaState | undefined;
  const commit = (quota: QuotaState) => {
    commitQuotaCacheIfCurrent(generation, () => {
      updateQuotaCache((current) => current[key] === pending ? { ...current, [key]: quota } : current);
    });
  };
  try {
    if (await confirmAction() !== true || selectedTargetRevision() !== revision || captureQuotaCacheGeneration() !== generation
      || getQuotaCacheSnapshot()[key] !== original) return 'cancelled';
    pending = { ...previous, status: 'loading', pendingAction: action, actionResult: undefined };
    updateQuotaCache((current) => ({ ...current, [key]: pending! }));
    const result = await execute(file);
    if (selectedTargetRevision() !== revision || captureQuotaCacheGeneration() !== generation
      || getQuotaCacheSnapshot()[key] !== pending) return 'cancelled';
    if (result.status === 'error') {
      const status = result.actionResult?.status === 'cooldown-error' ? 'cooldown-error' : 'refresh-error';
      const retained = providerForFile(file) === 'codex' ? { ...previous, resetCreditItems: undefined,
        resetCredits: undefined, resetCreditsEarliestExpiry: undefined, resetCreditExpiries: undefined, resetCreditsApplicable: undefined } : previous;
      commit({ ...retained, actionResult: { action, status, error: result.error } });
      return status;
    }
    const next = { ...result, actionResult: { action, status: 'success' as const } };
    let applied = false;
    commitQuotaCacheIfCurrent(generation, () => {
      updateQuotaCache((current) => {
        if (current[key] !== pending) return current;
        applied = true;
        return { ...current, [key]: next };
      });
    });
    if (applied) persistVerifiedCodexSubscription(file, next);
    return 'success';
  } catch (error) {
    if (!pending) throw error;
    commit({ ...previous, actionResult: { action, status: 'error', error: error instanceof Error ? error.message : String(error) } });
    return 'error';
  } finally {
    pendingActions.delete(key);
  }
}

type ConfirmQuotaReset = (picker?: {
  cards: ReturnType<typeof selectableCodexResetCredits>;
  select: (id: string) => void;
}) => Promise<boolean>;

export function resetCodexQuotaWithConfirmation(file: AuthFile, confirmReset: ConfirmQuotaReset): Promise<QuotaActionOutcome> {
  const quota = getQuotaCacheSnapshot()[quotaKey(file)] ?? idleQuota();
  if (!canResetCodexQuota(file, quota)) return Promise.resolve('cancelled');
  const cards = selectableCodexResetCredits(quota.resetCreditItems);
  if (!cards.length) return Promise.resolve('cancelled');
  let selected = cards[0].id;
  return runConfirmedQuotaAction(file, 'reset',
    () => confirmReset({ cards, select: id => { selected = id; } }),
    () => consumeCodexResetCredit(file, cards.find(card => card.id === selected)?.id ?? ''));
}

export function hasPendingClaudeReset(file: AuthFile): boolean {
  const operation = resetGrantOperations.inspect(quotaKey(file));
  return Boolean(operation && !operation.code);
}

export function canResetQuota(file: AuthFile, quota: QuotaState): boolean {
  if (providerForFile(file) !== 'claude') return canResetCodexQuota(file, quota);
  if (readBoolean(file, 'disabled') || quota.status === 'loading' || !normalizeAuthIndex(file.auth_index ?? file.authIndex)) return false;
  const operation = resetGrantOperations.inspect(quotaKey(file));
  if (operation && !operation.code) return Date.now() - operation.createdAt < RETRY_WINDOW_MS;
  return Boolean(quota.claudeResetGrants && selectResetGrant(quota.claudeResetGrants, Date.now()));
}

export function resetQuotaWithConfirmation(file: AuthFile, confirmReset: ConfirmQuotaReset): Promise<QuotaActionOutcome> {
  if (providerForFile(file) !== 'claude') return resetCodexQuotaWithConfirmation(file, confirmReset);
  if (!canResetQuota(file, getQuotaCacheSnapshot()[quotaKey(file)] ?? idleQuota())) return Promise.resolve('cancelled');
  return runConfirmedQuotaAction(file, 'reset', confirmReset, consumeClaudeResetCredit);
}
