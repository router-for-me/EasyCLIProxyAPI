import { isRecord } from './managementApi';

export type CopilotQuotaData = {
  percentRemaining: number;
  remaining: number | null;
  entitlement: number | null;
};

const parseAmount = (value: unknown): number | null => {
  if (typeof value !== 'number' && typeof value !== 'string') return null;
  if (typeof value === 'string' && !value.trim()) return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
};

export function parseCopilotQuotaPayload(payload: unknown): CopilotQuotaData | null {
  if (typeof payload === 'string') {
    try {
      payload = JSON.parse(payload);
    } catch {
      return null;
    }
  }
  if (!isRecord(payload) || !isRecord(payload.quota_snapshots)) return null;
  const premium = payload.quota_snapshots.premium_interactions;
  if (!isRecord(premium) || premium.unlimited === true) return null;
  const percentRemaining = parseAmount(premium.percent_remaining);
  if (percentRemaining === null || percentRemaining > 100) return null;
  return {
    percentRemaining,
    remaining: parseAmount(premium.quota_remaining),
    entitlement: parseAmount(premium.entitlement),
  };
}
