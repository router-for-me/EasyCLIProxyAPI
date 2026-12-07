#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TokenValues {
    pub(super) input: u64, pub(super) output: u64, pub(super) reasoning: u64, pub(super) cached: u64,
    pub(super) cache_read: u64, pub(super) cache_read_present: bool, pub(super) cache_creation: u64,
    pub(super) total: u64, pub(super) clamped: ClampedTokenFields,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ClampedTokenFields {
    pub(super) input: bool, pub(super) output: bool, pub(super) reasoning: bool, pub(super) cached: bool,
    pub(super) cache_read: bool, pub(super) cache_creation: bool, pub(super) total: bool,
}

impl ClampedTokenFields {
    fn blocks_parent_contract(self) -> bool { self.input || self.output || self.reasoning || self.cache_read || self.cache_creation }
    fn blocks_zero_total(self) -> bool { self.input || self.output || self.total }
    fn blocks_reasoning_evidence(self) -> bool { self.blocks_zero_total() || self.reasoning }
    fn any(self) -> bool { self.blocks_parent_contract() || self.cached || self.total }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TokenBreakdownValues {
    pub(super) input_total: u64, pub(super) uncached: u64, pub(super) cache_read: u64, pub(super) cache_write: u64,
    pub(super) output_total: u64, pub(super) non_reasoning: u64, pub(super) reasoning: u64,
    pub(super) total: u64, pub(super) unclassified: u64, pub(super) quality: TokenQuality,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum TokenQuality { Complete, Unclassified, #[default] Unknown }

impl TokenQuality {
    pub(super) fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("complete") => Self::Complete,
            Some("unclassified") => Self::Unclassified,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TokenHandler { Claude, Gemini, ResponsesInclusive, Strict, OpenAiCompatibility }

pub(super) fn normalize(
    executor_type: &str, provider: &str, auth_type: &str,
    breakdown: Option<TokenBreakdownValues>, mut tokens: TokenValues,
) -> TokenValues {
    if let Some(normalized) = breakdown.and_then(normalize_from_breakdown) { return normalized; }
    let (handler, contract) = resolve_handler(executor_type, provider, auth_type);
    let raw = tokens;
    if handler != TokenHandler::Claude && !tokens.clamped.cached && !tokens.clamped.cache_read
        && tokens.cache_read == 0 && tokens.cached > 0 && (!tokens.cache_read_present || !contract)
    {
        tokens.cache_read = tokens.cached;
    }
    match handler {
        TokenHandler::Claude => normalize_claude(tokens, contract),
        TokenHandler::Gemini => normalize_gemini(tokens, contract),
        TokenHandler::ResponsesInclusive => normalize_responses(tokens, contract, executor_type, raw),
        TokenHandler::OpenAiCompatibility => normalize_openai_compatibility(tokens),
        TokenHandler::Strict => reconcile_zero_total(tokens),
    }
}

fn normalize_from_breakdown(b: TokenBreakdownValues) -> Option<TokenValues> {
    if b.quality == TokenQuality::Unknown
        || (b.quality == TokenQuality::Unclassified && b.unclassified == 0)
        || (b.quality == TokenQuality::Complete && b.unclassified != 0)
        || (b.input_total == 0 && b.output_total == 0 && b.total == 0)
        || checked_sum(&[b.uncached, b.cache_read, b.cache_write]) != Some(b.input_total)
        || checked_sum(&[b.non_reasoning, b.reasoning]) != Some(b.output_total)
        || checked_sum(&[b.input_total, b.output_total, b.unclassified]) != Some(b.total)
    {
        return None;
    }
    Some(TokenValues {
        input: b.input_total, output: b.output_total, reasoning: b.reasoning,
        cached: checked_sum(&[b.cache_read, b.cache_write])?,
        cache_read: b.cache_read, cache_read_present: true, cache_creation: b.cache_write,
        total: b.total, clamped: ClampedTokenFields::default(),
    })
}

fn resolve_handler(executor_type: &str, provider: &str, auth_type: &str) -> (TokenHandler, bool) {
    let handler = match executor_type.trim().to_ascii_lowercase().as_str() {
        "claudeexecutor" => Some(TokenHandler::Claude),
        "geminiexecutor" | "geminivertexexecutor" | "geminicliexecutor" | "aistudioexecutor" | "antigravityexecutor" => Some(TokenHandler::Gemini),
        "codexexecutor" | "codexwebsocketsexecutor" | "codexautoexecutor" | "xaiexecutor" | "xaiwebsocketsexecutor" | "xaiautoexecutor" => Some(TokenHandler::ResponsesInclusive),
        "kimiexecutor" => Some(TokenHandler::Strict),
        "openaicompatexecutor" => Some(TokenHandler::OpenAiCompatibility),
        _ => None,
    };
    if let Some(h) = handler { return (h, true); }
    if !auth_type.trim().eq_ignore_ascii_case("oauth") { return (TokenHandler::Strict, false); }
    let h = match provider.trim().to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => TokenHandler::Claude,
        "gemini" | "vertex" | "gemini-cli" | "gemini-cli-code-assist" | "gemini-interactions" | "aistudio" | "ai-studio" | "antigravity" => TokenHandler::Gemini,
        "codex" | "xai" => TokenHandler::ResponsesInclusive,
        "kimi" | "moonshot" => TokenHandler::Strict,
        "openai" | "openai-compatible" | "openai_compatibility" | "openai-compatibility" => TokenHandler::OpenAiCompatibility,
        v if v.starts_with("openai-compatible-") => TokenHandler::OpenAiCompatibility,
        _ => TokenHandler::Strict,
    };
    (h, false)
}

fn normalize_claude(mut t: TokenValues, contract: bool) -> TokenValues {
    t.cached = t.cache_read;
    if t.clamped.input || t.clamped.cache_read || t.clamped.cache_creation { return reconcile_zero_total(t); }
    let (raw_in, raw_tot) = (t.input, t.total);
    let Some(canon_in) = checked_sum(&[t.input, t.cache_read, t.cache_creation]) else { return t; };
    t.input = canon_in;
    let legacy_missing_cache = !t.clamped.blocks_zero_total()
        && checked_sum(&[t.cache_read, t.cache_creation]).is_some_and(|v| v > 0)
        && checked_sum(&[raw_in, t.output]) == Some(raw_tot)
        && checked_sum(&[t.input, t.output]).is_some_and(|v| v != raw_tot);
    if contract || legacy_missing_cache { reconcile_canonical_total(t) } else { reconcile_zero_total(t) }
}

fn normalize_gemini(mut t: TokenValues, contract: bool) -> TokenValues {
    let should_fold = !t.clamped.output && !t.clamped.reasoning && if contract {
        t.reasoning > 0
    } else if t.clamped.blocks_reasoning_evidence() || t.reasoning == 0 {
        false
    } else {
        t.total == 0 || (checked_sum(&[t.input, t.output]) != Some(t.total)
            && checked_sum(&[t.input, t.output, t.reasoning]) == Some(t.total))
    };
    if should_fold {
        let Some(out) = checked_sum(&[t.output, t.reasoning]) else { return t; };
        t.output = out;
    }
    if contract && !t.clamped.blocks_parent_contract() { reconcile_canonical_total(t) } else { reconcile_zero_total(t) }
}

fn normalize_responses(t: TokenValues, contract: bool, executor_type: &str, raw: TokenValues) -> TokenValues {
    if contract && executor_type.trim().eq_ignore_ascii_case("CodexExecutor") && !raw.clamped.any()
        && raw.input == 0 && raw.output == 0 && raw.reasoning == 0 && raw.cached > 0
        && raw.cache_read == 0 && raw.cache_creation == 0 && raw.total == raw.cached
    {
        return t;
    }
    if contract && !t.clamped.blocks_parent_contract() { reconcile_canonical_total(t) } else { reconcile_zero_total(t) }
}

fn normalize_openai_compatibility(mut t: TokenValues) -> TokenValues {
    if !t.clamped.blocks_reasoning_evidence() && t.reasoning > 0 && t.total > 0
        && checked_sum(&[t.input, t.output]) != Some(t.total)
        && checked_sum(&[t.input, t.output, t.reasoning]) == Some(t.total)
    {
        if let Some(out) = checked_sum(&[t.output, t.reasoning]) { t.output = out; }
    }
    reconcile_zero_total(t)
}

fn reconcile_canonical_total(mut t: TokenValues) -> TokenValues {
    if t.clamped.blocks_parent_contract() || t.clamped.total { return t; }
    let Some(cache) = checked_sum(&[t.cache_read, t.cache_creation]) else { return reconcile_zero_total(t); };
    if t.input < cache || t.output < t.reasoning { return reconcile_zero_total(t); }
    if let Some(total) = checked_sum(&[t.input, t.output]) { t.total = total; }
    t
}

fn reconcile_zero_total(mut t: TokenValues) -> TokenValues {
    if t.total != 0 || t.clamped.blocks_zero_total() { return t; }
    if let Some(total) = checked_sum(&[t.input, t.output]).filter(|&v| v > 0) { t.total = total; return t; }
    if t.cache_read > 0 { t.total = t.cache_read; }
    t
}

fn checked_sum(values: &[u64]) -> Option<u64> {
    values.iter().try_fold(0_u64, |sum, &v| sum.checked_add(v))
}

#[cfg(test)]
mod tests;
