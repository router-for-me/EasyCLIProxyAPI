// `-max` and `-ultra` also name distinct models (for example `gpt-5.1-codex-max`),
// so only plain effort suffixes count as the same model at another reasoning tier.
const REASONING_TIER_SUFFIXES = new Set(['minimal', 'low', 'medium', 'high', 'xhigh']);
const SPEED_SUFFIX_RE = /-(?:ultrafast|fast)$/i;
const EFFORT_SUFFIX_RE = /-(none|off|minimal|low|medium|high|xhigh|max|ultra|auto)$/i;

export function inferReasoningEffortFromModelName(name: string): string {
  const match = name.trim().replace(SPEED_SUFFIX_RE, '').match(EFFORT_SUFFIX_RE);
  return match ? match[1].toLowerCase() : '';
}

function normalizeModelName(model: string): string {
  const clean = model.trim().toLowerCase().replace(/\([^()]*\)$/, '').trim();
  const slash = clean.lastIndexOf('/');
  return (slash >= 0 && slash < clean.length - 1 ? clean.slice(slash + 1) : clean).replace(/-latest$/, '');
}

const isDatedModelAlias = (base: string, dated: string): boolean => {
  if (!dated.startsWith(`${base}-`)) return false;
  const suffix = dated.slice(base.length + 1);
  return /^\d{4}-\d{2}-\d{2}$/.test(suffix) || /^\d{8}$/.test(suffix) || /^\d{3}$/.test(suffix);
};

const isReasoningTierAlias = (base: string, tiered: string): boolean =>
  tiered.startsWith(`${base}-`) && REASONING_TIER_SUFFIXES.has(tiered.slice(base.length + 1));

function isModelSubstituted(requested: string, served: string): boolean {
  const req = normalizeModelName(requested);
  const srv = normalizeModelName(served);
  if (!req || !srv || req === srv) return false;
  const srvBase = srv.endsWith('-n') ? srv.slice(0, -2) : srv;
  if (srvBase && (req === srvBase || isReasoningTierAlias(srvBase, req))) return false;
  return !(isDatedModelAlias(req, srv) || isDatedModelAlias(srv, req) || isReasoningTierAlias(srv, req) || srv === `${req}-build`);
}

/** Compare the upstream response model against the routed model and infer reasoning effort. */
export function usageModelDetails(model: string, alias = '', response = '', reasoningEffort = '') {
  const resolved = model.trim();
  const trimmedAlias = alias.trim();
  const requested = trimmedAlias || resolved || '—';
  const responseModel = response.trim();
  const effort = reasoningEffort.trim() || inferReasoningEffortFromModelName(trimmedAlias) || inferReasoningEffortFromModelName(resolved);
  return {
    requested, resolved, response: responseModel, effort,
    showResolved: Boolean(resolved && resolved !== requested),
    mismatch: Boolean(responseModel && resolved && isModelSubstituted(resolved, responseModel)),
    showResponseInTooltip: Boolean(responseModel && (!resolved || responseModel !== resolved)),
  };
}
