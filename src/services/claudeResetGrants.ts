import { managementApi, isRecord } from './managementApi';

const CLAUDE_REQUEST_HEADERS = {
  'User-Agent': 'claude-cli/2.1.280 (external, cli)',
  Authorization: 'Bearer $TOKEN$',
  'Content-Type': 'application/json',
  'anthropic-beta': 'oauth-2025-04-20',
};
const ANTHROPIC_API_ORIGIN = 'https://api.anthropic.com';
const ANTHROPIC_RESET_GRANT_PROGRAM = 'cedar_ember';
const ANTHROPIC_RESET_GRANT_STATUS_PATH = '/api/oauth/usage?cedar_ember=1&skip_spend=1';
const ANTHROPIC_PROFILE_PATH = '/api/oauth/profile';
const ANTHROPIC_RESET_GRANT_REDEEM_TIMEOUT_MS = 25_000;
const ANTHROPIC_RESET_GRANT_ID_RE = /^[a-z0-9_-]{1,40}$/;
const ANTHROPIC_RESET_REQUEST_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
const ORGANIZATION_UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const ANTHROPIC_RESET_WINDOWS = ['five_hour', 'seven_day', 'seven_day_overage_included'] as const;
export type AnthropicResetWindow = (typeof ANTHROPIC_RESET_WINDOWS)[number];
const ANTHROPIC_RESET_RESULTS = ['reset', 'already_used', 'not_limited', 'cooldown', 'ineligible', 'unavailable'] as const;
export type AnthropicResetUpstreamResult = (typeof ANTHROPIC_RESET_RESULTS)[number];
export type AnthropicResetSettledCode = AnthropicResetUpstreamResult | 'rate_limited' | 'auth_error';

export interface AnthropicResetGrant {
  id: string;
  label: string;
  resetsTotal: number;
  resetsLeft: number;
  startsAt: string | null;
  endsAt: string | null;
  clears: AnthropicResetWindow[];
  paused: boolean;
  usableNow: boolean;
  useRequiresLimit: boolean;
  percentUsed: Partial<Record<AnthropicResetWindow, number>>;
}
export interface AnthropicResetGrantStatus {
  eligible: boolean;
  ineligibleReason: string | null;
  atLimit: boolean;
  grants: AnthropicResetGrant[];
  nextGrantId: string | null;
  weeklyResetsAt: string | null;
  cooldownUntil: string | null;
}
export type AnthropicResetGrantErrorCode = 'auth' | 'upstream' | 'malformed';

export class AnthropicResetGrantError extends Error {
  constructor(readonly code: AnthropicResetGrantErrorCode) {
    super(`Anthropic reset-grant read failed (${code})`);
    this.name = 'AnthropicResetGrantError';
  }
}

export class AnthropicResetGrantUnknownOutcome extends Error {
  constructor() {
    super('Anthropic reset-grant claim outcome is unknown');
    this.name = 'AnthropicResetGrantUnknownOutcome';
  }
}

const KNOWN_INELIGIBLE_REASONS = new Set([
  'config_off', 'tier', 'seat', 'mobile', 'surface', 'cli_version',
  'no_grant', 'tenure', 'other_experiment', 'unavailable', 'unknown',
]);

const isCount = (v: unknown): v is number => typeof v === 'number' && Number.isInteger(v) && v >= 0;
const optTs = (v: unknown): string | null | undefined =>
  v === undefined || v === null ? null : typeof v === 'string' && !Number.isNaN(Date.parse(v)) ? v : undefined;
const optBool = (v: unknown, fallback: boolean): boolean | undefined =>
  v === undefined || v === null ? fallback : typeof v === 'boolean' ? v : undefined;
const safeLabel = (v: unknown): string =>
  typeof v === 'string'
    // eslint-disable-next-line no-control-regex
    ? v.replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 120)
    : '';

async function claudeApiCall(
  body: { authIndex: string; method: string; url: string; header: Record<string, string>; data?: string },
  timeoutMs: number,
) {
  const response = await managementApi.post<Record<string, unknown>>('/requests/api-call', body, { timeoutMs });
  let payload = response.body ?? response.bodyText;
  if (typeof payload === 'string') {
    try { payload = JSON.parse(payload); } catch { payload = null; }
  }
  return { statusCode: Number(response.status_code ?? response.statusCode ?? 0), body: isRecord(payload) ? payload : null };
}

function parseGrant(value: unknown): AnthropicResetGrant | null {
  if (!isRecord(value)) return null;
  const { id, resets_total: total, resets_left: left } = value;
  if (typeof id !== 'string' || !ANTHROPIC_RESET_GRANT_ID_RE.test(id) || !isCount(total) || !isCount(left) || left > total) return null;
  const startsAt = optTs(value.starts_at);
  const endsAt = optTs(value.ends_at);
  const clears = value.clears === undefined || value.clears === null
    ? []
    : Array.isArray(value.clears) ? ANTHROPIC_RESET_WINDOWS.filter((w) => (value.clears as unknown[]).includes(w)) : undefined;
  const paused = optBool(value.paused, false);
  const usableNow = optBool(value.usable_now, false);
  const useRequiresLimit = optBool(value.use_requires_limit, true);
  if (startsAt === undefined || endsAt === undefined || clears === undefined || paused === undefined || usableNow === undefined || useRequiresLimit === undefined) {
    return null;
  }
  const percentUsed: Partial<Record<AnthropicResetWindow, number>> = {};
  if (isRecord(value.percent_used)) {
    for (const w of ANTHROPIC_RESET_WINDOWS) {
      const p = value.percent_used[w];
      if (typeof p === 'number' && Number.isInteger(p) && p >= 0 && p <= 100) percentUsed[w] = p;
    }
  }
  return { id, label: safeLabel(value.label), resetsTotal: total, resetsLeft: left, startsAt, endsAt, clears, paused, usableNow, useRequiresLimit, percentUsed };
}

export function parseAnthropicResetGrantStatus(block: unknown): AnthropicResetGrantStatus | null {
  if (!isRecord(block) || typeof block.eligible !== 'boolean') return null;
  const rawGrants = block.grants ?? [];
  if (!Array.isArray(rawGrants)) return null;
  const grants: AnthropicResetGrant[] = [];
  const seen = new Set<string>();
  for (const raw of rawGrants) {
    const grant = parseGrant(raw);
    if (!grant || seen.has(grant.id)) return null;
    seen.add(grant.id);
    grants.push(grant);
  }
  const reason = block.ineligible_reason;
  if (reason !== undefined && reason !== null && typeof reason !== 'string') return null;
  const atLimit = optBool(block.at_limit, false);
  const weeklyResetsAt = optTs(block.weekly_resets_at);
  const cooldownUntil = optTs(block.cooldown_until);
  if (atLimit === undefined || weeklyResetsAt === undefined || cooldownUntil === undefined) return null;
  return {
    eligible: block.eligible,
    ineligibleReason: typeof reason === 'string' ? (KNOWN_INELIGIBLE_REASONS.has(reason) ? reason : 'unknown') : null,
    atLimit,
    grants,
    nextGrantId: typeof block.next_grant_id === 'string' && seen.has(block.next_grant_id) ? block.next_grant_id : null,
    weeklyResetsAt,
    cooldownUntil,
  };
}

export function anthropicResetGrantBlocker(
  status: AnthropicResetGrantStatus,
  grantId: string,
): 'ineligible' | 'unknown_grant' | 'paused' | 'not_usable' | 'exhausted' | 'not_limited' | null {
  if (!status.eligible) return 'ineligible';
  const grant = status.grants.find((candidate) => candidate.id === grantId);
  if (!grant) return 'unknown_grant';
  if (grant.paused) return 'paused';
  if (!grant.usableNow) return 'not_usable';
  if (grant.resetsLeft <= 0) return 'exhausted';
  return grant.useRequiresLimit && !status.atLimit ? 'not_limited' : null;
}

async function readAccount(authIndex: string, path: string): Promise<Record<string, unknown>> {
  const response = await claudeApiCall(
    { authIndex, method: 'GET', url: ANTHROPIC_API_ORIGIN + path, header: { ...CLAUDE_REQUEST_HEADERS } },
    12_000,
  );
  if (response.statusCode < 200 || response.statusCode >= 300 || !isRecord(response.body)) {
    throw new AnthropicResetGrantError('upstream');
  }
  return response.body;
}

export async function readClaudeResetGrants(authIndex: string) {
  const body = await readAccount(authIndex, ANTHROPIC_RESET_GRANT_STATUS_PATH);
  const status = parseAnthropicResetGrantStatus(body.cedar_ember);
  if (!status) throw new AnthropicResetGrantError('malformed');
  return status;
}

export async function readClaudeOrganization(authIndex: string) {
  const body = await readAccount(authIndex, ANTHROPIC_PROFILE_PATH);
  const uuid = isRecord(body.organization) ? body.organization.uuid : undefined;
  if (typeof uuid !== 'string' || !ORGANIZATION_UUID_RE.test(uuid)) throw new AnthropicResetGrantError('malformed');
  return uuid.toLowerCase();
}

export async function claimClaudeResetGrant(
  authIndex: string,
  organization: string,
  grantId: string,
  requestId: string,
): Promise<AnthropicResetSettledCode> {
  if (!ORGANIZATION_UUID_RE.test(organization) || !ANTHROPIC_RESET_GRANT_ID_RE.test(grantId) || !ANTHROPIC_RESET_REQUEST_ID_RE.test(requestId)) {
    throw new AnthropicResetGrantError('malformed');
  }
  try {
    const response = await claudeApiCall({
      authIndex,
      method: 'POST',
      url: `${ANTHROPIC_API_ORIGIN}/api/organizations/${organization}/reset_rate_limits`,
      header: { ...CLAUDE_REQUEST_HEADERS },
      data: JSON.stringify({ program: ANTHROPIC_RESET_GRANT_PROGRAM, grant_id: grantId, request_id: requestId }),
    }, ANTHROPIC_RESET_GRANT_REDEEM_TIMEOUT_MS);
    if (response.statusCode === 429) return 'rate_limited';
    if (response.statusCode === 401 || response.statusCode === 403) return 'auth_error';
    const result = isRecord(response.body) ? response.body.result : undefined;
    if (response.statusCode >= 200 && response.statusCode < 300 && typeof result === 'string' && (ANTHROPIC_RESET_RESULTS as readonly string[]).includes(result)) {
      return result as AnthropicResetUpstreamResult;
    }
  } catch { /* Claim outcome may still have been applied upstream. */ }
  throw new AnthropicResetGrantUnknownOutcome();
}
