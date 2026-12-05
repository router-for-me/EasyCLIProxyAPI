use super::*;

#[test]
fn claude_executor_folds_cache_into_input_and_reconciles_total() {
    let tokens = normalize(
        "ClaudeExecutor",
        "anthropic",
        "oauth",
        None,
        TokenValues {
            input: 100,
            output: 20,
            cached: 10,
            cache_read: 10,
            cache_read_present: true,
            cache_creation: 5,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 115);
    assert_eq!(tokens.cached, 10);
    assert_eq!(tokens.total, 135);
}

#[test]
fn gemini_executor_folds_reasoning_into_output() {
    let tokens = normalize(
        "GeminiExecutor",
        "gemini",
        "oauth",
        None,
        TokenValues {
            input: 11,
            output: 7,
            reasoning: 3,
            total: 21,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.output, 10);
    assert_eq!(tokens.total, 21);
}

#[test]
fn responses_executor_preserves_inclusive_output() {
    let tokens = normalize(
        "CodexExecutor",
        "codex",
        "oauth",
        None,
        TokenValues {
            input: 100,
            output: 20,
            reasoning: 5,
            cache_read: 30,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.output, 20);
    assert_eq!(tokens.total, 120);
}

#[test]
fn openai_compatibility_only_folds_proven_separated_reasoning() {
    let tokens = normalize(
        "OpenAICompatExecutor",
        "openai",
        "apikey",
        None,
        TokenValues {
            input: 1_000,
            output: 20,
            reasoning: 50,
            total: 1_070,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.output, 70);
    assert_eq!(tokens.total, 1_070);
}

#[test]
fn explicit_zero_cache_read_is_not_backfilled_from_legacy_cached() {
    let tokens = normalize(
        "CodexExecutor",
        "codex",
        "oauth",
        None,
        TokenValues {
            input: 100,
            output: 20,
            cached: 30,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.cache_read, 0);
}

#[test]
fn identity_hint_keeps_keeper_legacy_cache_read_fallback() {
    let tokens = normalize(
        "",
        "codex",
        "oauth",
        None,
        TokenValues {
            input: 100,
            output: 20,
            cached: 30,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.cache_read, 30);
}

#[test]
fn unknown_identity_does_not_use_fuzzy_provider_matching() {
    let tokens = normalize(
        "",
        "custom-anthropic-proxy",
        "oauth",
        None,
        TokenValues {
            input: 100,
            output: 20,
            cache_read: 30,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 100);
    assert_eq!(tokens.total, 120);
}
// Issue #652: a plugin executor reports the Claude protocol, but its records
// carry `executor_type: "executorAdapter"`, which has no dedicated handler.
// The flat fields keep the upstream (exclusive) convention while the core
// supplies the authoritative normalized `token_breakdown`.
#[test]
fn plugin_executor_claude_breakdown_drives_input_and_cache() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 1015,
            uncached: 15,
            cache_read: 0,
            cache_write: 1000,
            output_total: 4,
            non_reasoning: 4,
            reasoning: 0,
            total: 1019,
            unclassified: 0,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 15,
            output: 4,
            cached: 1000,
            cache_read: 0,
            cache_read_present: true,
            cache_creation: 1000,
            total: 1019,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 1015, "input must include cache writes");
    assert_eq!(
        tokens.cache_read, 0,
        "a write-only request has no cache read"
    );
    assert_eq!(tokens.cache_creation, 1000);
    assert_eq!(tokens.output, 4);
    assert_eq!(tokens.total, 1019);
    let uncached_input = tokens
        .input
        .saturating_sub(tokens.cache_read)
        .saturating_sub(tokens.cache_creation);
    assert_eq!(uncached_input, 15, "uncached input must stay billable");
}

#[test]
fn plugin_executor_gemini_breakdown_folds_thinking_into_output() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 100,
            uncached: 100,
            cache_read: 0,
            cache_write: 0,
            output_total: 520,
            non_reasoning: 20,
            reasoning: 500,
            total: 620,
            unclassified: 0,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 100,
            output: 20,
            reasoning: 500,
            cache_read_present: true,
            total: 620,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.output, 520, "thinking tokens belong in output");
    assert_eq!(tokens.reasoning, 500);
    assert_eq!(tokens.total, 620);
}

#[test]
fn plugin_executor_openai_breakdown_matches_legacy_fallback() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 100,
            uncached: 100,
            cache_read: 0,
            cache_write: 0,
            output_total: 20,
            non_reasoning: 15,
            reasoning: 5,
            total: 120,
            unclassified: 0,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 100,
            output: 20,
            reasoning: 5,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 100);
    assert_eq!(tokens.output, 20);
    assert_eq!(tokens.total, 120);
}

#[test]
fn inconsistent_breakdown_falls_back_to_executor_heuristics() {
    // cache read exceeds total input: not trustworthy, so the Claude handler runs.
    let tokens = normalize(
        "ClaudeExecutor",
        "anthropic",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 10,
            uncached: 0,
            cache_read: 50,
            cache_write: 0,
            output_total: 4,
            non_reasoning: 4,
            reasoning: 0,
            total: 64,
            unclassified: 0,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 100,
            output: 20,
            cache_read: 10,
            cache_read_present: true,
            cache_creation: 5,
            total: 120,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 115, "legacy Claude fold still applies");
}

#[test]
fn incomplete_partition_is_rejected() {
    // input total does not equal uncached + read + write.
    let tokens = normalize(
        "ClaudeExecutor",
        "anthropic",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 1015,
            uncached: 15,
            cache_read: 0,
            cache_write: 990,
            output_total: 4,
            non_reasoning: 4,
            reasoning: 0,
            total: 1019,
            unclassified: 0,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 15,
            output: 4,
            cache_read: 0,
            cache_read_present: true,
            cache_creation: 1000,
            total: 1019,
            ..TokenValues::default()
        },
    );
    // Falls back to the Claude handler: 15 + 0 + 1000.
    assert_eq!(tokens.input, 1015);
    assert_eq!(tokens.cache_creation, 1000);
}

#[test]
fn complete_partition_carrying_unclassified_tokens_is_rejected() {
    let tokens = normalize(
        "GeminiExecutor",
        "gemini",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 100,
            uncached: 100,
            cache_read: 0,
            cache_write: 0,
            output_total: 20,
            non_reasoning: 20,
            reasoning: 0,
            total: 130,
            unclassified: 10,
            quality: TokenQuality::Complete,
        }),
        TokenValues {
            input: 100,
            output: 10,
            reasoning: 10,
            cache_read_present: true,
            total: 130,
            ..TokenValues::default()
        },
    );
    // Handler contract wins: reasoning folds into output.
    assert_eq!(tokens.output, 20);
}

#[test]
fn unclassified_partition_uses_canonical_totals() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 100,
            uncached: 90,
            cache_read: 10,
            cache_write: 0,
            output_total: 20,
            non_reasoning: 20,
            reasoning: 0,
            total: 130,
            unclassified: 10,
            quality: TokenQuality::Unclassified,
        }),
        TokenValues {
            input: 90,
            output: 20,
            cache_read: 10,
            cache_read_present: true,
            total: 130,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 100);
    assert_eq!(tokens.cache_read, 10);
    assert_eq!(tokens.total, 130);
}

#[test]
fn unclassified_quality_without_unclassified_tokens_is_rejected() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues {
            input_total: 100,
            uncached: 100,
            cache_read: 0,
            cache_write: 0,
            output_total: 20,
            non_reasoning: 20,
            reasoning: 0,
            total: 120,
            unclassified: 0,
            quality: TokenQuality::Unclassified,
        }),
        TokenValues {
            input: 100,
            output: 20,
            cache_read_present: true,
            total: 120,
            ..TokenValues::default()
        },
    );
    // Rejected, so the legacy fallback keeps the flat fields as-is.
    assert_eq!(tokens.input, 100);
    assert_eq!(tokens.total, 120);
}

#[test]
fn empty_breakdown_is_ignored() {
    let tokens = normalize(
        "executorAdapter",
        "example-plugin",
        "oauth",
        Some(TokenBreakdownValues::default()),
        TokenValues {
            input: 15,
            output: 4,
            cache_read_present: true,
            total: 19,
            ..TokenValues::default()
        },
    );
    assert_eq!(tokens.input, 15);
    assert_eq!(tokens.total, 19);
}
