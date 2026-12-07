use super::*;

fn tv(input: u64, output: u64, reasoning: u64, cached: u64, cache_read: u64, cache_read_present: bool, cache_creation: u64, total: u64) -> TokenValues {
    TokenValues { input, output, reasoning, cached, cache_read, cache_read_present, cache_creation, total, clamped: ClampedTokenFields::default() }
}

fn tb(
    input_total: u64, uncached: u64, cache_read: u64, cache_write: u64,
    output_total: u64, non_reasoning: u64, reasoning: u64, total: u64, unclassified: u64, quality: TokenQuality,
) -> TokenBreakdownValues {
    TokenBreakdownValues { input_total, uncached, cache_read, cache_write, output_total, non_reasoning, reasoning, total, unclassified, quality }
}

#[test]
fn executor_heuristics_and_legacy_fallbacks() {
    // (label, exec, prov, auth, input_tv, expected (input, output, cached, cache_read, total))
    let cases = [
        ("claude_fold", "ClaudeExecutor", "anthropic", "oauth", tv(100, 20, 0, 10, 10, true, 5, 120), (115, 20, 10, 10, 135)),
        ("gemini_fold", "GeminiExecutor", "gemini", "oauth", tv(11, 7, 3, 0, 0, false, 0, 21), (11, 10, 0, 0, 21)),
        ("responses_inclusive", "CodexExecutor", "codex", "oauth", tv(100, 20, 5, 0, 30, true, 0, 120), (100, 20, 0, 30, 120)),
        ("openai_compat_proven", "OpenAICompatExecutor", "openai", "apikey", tv(1_000, 20, 50, 0, 0, false, 0, 1_070), (1_000, 70, 0, 0, 1_070)),
        ("explicit_zero_cache_read", "CodexExecutor", "codex", "oauth", tv(100, 20, 0, 30, 0, true, 0, 120), (100, 20, 30, 0, 120)),
        ("identity_hint_legacy_cache", "", "codex", "oauth", tv(100, 20, 0, 30, 0, true, 0, 120), (100, 20, 30, 30, 120)),
        ("unknown_no_fuzzy_provider", "", "custom-anthropic-proxy", "oauth", tv(100, 20, 0, 0, 30, true, 0, 120), (100, 20, 0, 30, 120)),
    ];
    for (name, exec, prov, auth, raw, (ei, eo, ec, ecr, et)) in cases {
        let got = normalize(exec, prov, auth, None, raw);
        assert_eq!((got.input, got.output, got.cached, got.cache_read, got.total), (ei, eo, ec, ecr, et), "{name}");
    }
}

#[test]
fn token_breakdown_partitions_and_rejections() {
    use TokenQuality::{Complete, Unclassified};
    // (label, exec, prov, breakdown, raw, expected (input, output, reasoning, cache_read, cache_creation, total))
    let cases = [
        ("plugin_claude_write_only", "executorAdapter", "example-plugin",
            tb(1015, 15, 0, 1000, 4, 4, 0, 1019, 0, Complete), tv(15, 4, 0, 1000, 0, true, 1000, 1019),
            (1015, 4, 0, 0, 1000, 1019)),
        ("plugin_gemini_thinking", "executorAdapter", "example-plugin",
            tb(100, 100, 0, 0, 520, 20, 500, 620, 0, Complete), tv(100, 20, 500, 0, 0, true, 0, 620),
            (100, 520, 500, 0, 0, 620)),
        ("plugin_openai_matches_legacy", "executorAdapter", "example-plugin",
            tb(100, 100, 0, 0, 20, 15, 5, 120, 0, Complete), tv(100, 20, 5, 0, 0, true, 0, 120),
            (100, 20, 5, 0, 0, 120)),
        ("inconsistent_falls_back_claude", "ClaudeExecutor", "anthropic",
            tb(10, 0, 50, 0, 4, 4, 0, 64, 0, Complete), tv(100, 20, 0, 0, 10, true, 5, 120),
            (115, 20, 0, 10, 5, 135)),
        ("incomplete_partition_rejected", "ClaudeExecutor", "anthropic",
            tb(1015, 15, 0, 990, 4, 4, 0, 1019, 0, Complete), tv(15, 4, 0, 0, 0, true, 1000, 1019),
            (1015, 4, 0, 0, 1000, 1019)),
        ("complete_with_unclassified_rejected", "GeminiExecutor", "gemini",
            tb(100, 100, 0, 0, 20, 20, 0, 130, 10, Complete), tv(100, 10, 10, 0, 0, true, 0, 130),
            (100, 20, 10, 0, 0, 120)),
        ("unclassified_uses_canonical", "executorAdapter", "example-plugin",
            tb(100, 90, 10, 0, 20, 20, 0, 130, 10, Unclassified), tv(90, 20, 0, 0, 10, true, 0, 130),
            (100, 20, 0, 10, 0, 130)),
        ("unclassified_zero_rejected", "executorAdapter", "example-plugin",
            tb(100, 100, 0, 0, 20, 20, 0, 120, 0, Unclassified), tv(100, 20, 0, 0, 0, true, 0, 120),
            (100, 20, 0, 0, 0, 120)),
        ("empty_breakdown_ignored", "executorAdapter", "example-plugin",
            TokenBreakdownValues::default(), tv(15, 4, 0, 0, 0, true, 0, 19),
            (15, 4, 0, 0, 0, 19)),
    ];
    for (name, exec, prov, breakdown, raw, (ei, eo, er, ecr, ecc, et)) in cases {
        let got = normalize(exec, prov, "oauth", Some(breakdown), raw);
        assert_eq!((got.input, got.output, got.reasoning, got.cache_read, got.cache_creation, got.total), (ei, eo, er, ecr, ecc, et), "{name}");
        if name == "plugin_claude_write_only" {
            assert_eq!(got.input.saturating_sub(got.cache_read).saturating_sub(got.cache_creation), 15);
        }
    }
}
