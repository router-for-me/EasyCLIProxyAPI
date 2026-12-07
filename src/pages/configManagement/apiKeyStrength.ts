export type ApiKeyStrengthTier = 'weak' | 'fair' | 'good' | 'strong';
export interface ApiKeyStrength { tier: ApiKeyStrengthTier; segments: number; bits: number }

const TIER_ORDER: readonly ApiKeyStrengthTier[] = ['weak', 'fair', 'good', 'strong'];
export const API_KEY_STRENGTH_SEGMENTS = TIER_ORDER.length;

const CHARSETS: readonly [RegExp, number][] = [[/[a-z]/, 26], [/[A-Z]/, 26], [/[0-9]/, 10], [/[^a-zA-Z0-9]/, 32]];
const GUESSABLE = ['password', 'passwd', '123456', 'qwerty', 'admin', 'secret', 'apikey', 'api-key', 'letmein', 'changeme', 'iloveyou', 'default', 'test', 'demo'];
const LENGTH_CAPS: readonly [number, ApiKeyStrengthTier][] = [[8, 'weak'], [16, 'fair'], [24, 'good']];

function effectiveLength(key: string): number {
  let total = 0;
  let seqRun = 1;
  for (let i = 0; i < key.length; i += 1) {
    const code = key.charCodeAt(i);
    const prev = i > 0 ? key.charCodeAt(i - 1) : Number.NaN;
    if (code === prev) { total += 0.25; seqRun = 1; }
    else if (code - prev === 1 || code - prev === -1) { seqRun += 1; total += seqRun >= 3 ? 0.35 : 1; }
    else { seqRun = 1; total += 1; }
  }
  return total;
}

export function evaluateApiKeyStrength(rawKey: string): ApiKeyStrength {
  const key = rawKey.trim();
  if (!key) return { tier: 'weak', segments: 0, bits: 0 };
  const pool = CHARSETS.reduce((sum, [re, size]) => (re.test(key) ? sum + size : sum), 0);
  const lower = key.toLowerCase();
  const guessable = GUESSABLE.some((tok) => lower.includes(tok));
  const rawPeriod = `${key}${key}`.indexOf(key, 1);
  const period = rawPeriod > 0 && rawPeriod < key.length ? rawPeriod : key.length;
  const length = effectiveLength(key.slice(0, period)) + (key.length - period) * 0.25;
  const bits = Math.floor(length * Math.log2(pool) * (guessable ? 0.4 : 1));

  let tierIdx = bits >= 96 ? 3 : bits >= 64 ? 2 : bits >= 40 ? 1 : 0;
  for (const [below, cap] of LENGTH_CAPS) {
    if (key.length < below) tierIdx = Math.min(tierIdx, TIER_ORDER.indexOf(cap));
  }
  if (new Set(key).size < 5) tierIdx = 0;
  return { tier: TIER_ORDER[tierIdx], segments: tierIdx + 1, bits };
}
