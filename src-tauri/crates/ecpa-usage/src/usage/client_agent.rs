use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A client header is self-reported telemetry, never an authentication identity.
/// Only stable product identifiers leave the usage store; no header text does.
pub(super) fn identify(value: &str) -> Option<&'static str> {
    let value = value.trim();
    if value.is_empty() { return None; }
    let lower: String = value.chars().take(4096).collect::<String>().to_ascii_lowercase();
    let (mut outside, mut depth) = (String::with_capacity(lower.len().min(4096)), 0_u32);
    for ch in lower.chars().take(4096) {
        match ch {
            '(' => { depth = depth.saturating_add(1); outside.push(' '); }
            ')' => { depth = depth.saturating_sub(1); outside.push(' '); }
            _ if depth == 0 => outside.push(ch),
            _ => {}
        }
    }
    let products: Vec<&str> = outside.split_ascii_whitespace().collect();
    for token in &products {
        if let Some(("agent" | "ai-agent", tail)) = token.split_once('/') {
            if let Some(id) = canonical_product(tail.split('/').next().unwrap_or_default()) { return Some(id); }
        }
    }
    let first = products.first().copied().unwrap_or_default();
    let (head, version) = first.split_once('/').unwrap_or((first, ""));
    let versioned = version.as_bytes().first().is_some_and(u8::is_ascii_digit);
    if head == "claude-cli" && versioned {
        let desktop = lower.split_once('(').and_then(|(_, t)| t.split_once(')'))
            .is_some_and(|(c, _)| c.split([',', ';']).map(str::trim).any(|f| matches!(f, "claude-desktop" | "claude-desktop-3p")));
        return Some(if desktop { "claude-desktop" } else if version.starts_with("1.") || version.starts_with("2.") { "claude-code" } else { "other" });
    }
    if matches!(head, "codex_cli_rs" | "openai" | "asyncopenai") && comment_field(&lower, "hermes agent") {
        return Some("hermes");
    }
    if head == "codex" && products.get(1).is_some_and(|t| t.starts_with("desktop/")) {
        return Some("codex");
    }
    if head == "mozilla" && versioned {
        let has = |n: &str| products.iter().any(|t| t.strip_prefix(n).and_then(|s| s.strip_prefix('/')).and_then(|s| s.as_bytes().first()).is_some_and(u8::is_ascii_digit));
        return Some(if has("claude") && has("electron") { "claude-desktop" } else { "other" });
    }
    if versioned || (version.is_empty() && !short_product(head)) {
        if let Some(id) = canonical_product(head) { return Some(id); }
    }
    for token in products.iter().skip(1) {
        if let Some((p, rel)) = token.split_once('/') {
            if !short_product(p) && rel.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                if let Some(id) = canonical_product(p) { return Some(id); }
            }
        }
    }
    Some("other")
}

fn comment_field(value: &str, expected: &str) -> bool {
    value.split('(').skip(1).filter_map(|t| t.split_once(')'))
        .any(|(c, _)| c.split([',', ';']).map(str::trim).any(|f| f == expected))
}

fn short_product(product: &str) -> bool {
    matches!(product, "pi" | "omp" | "dsh" | "hermes" | "copilot" | "agy")
}

fn canonical_product(product: &str) -> Option<&'static str> {
    Some(match product {
        "claude-code" => "claude-code",
        "claude-desktop" => "claude-desktop",
        "codex" | "codex_cli_rs" | "codex-tui" | "codex-cli" | "codex_exec" | "codex-desktop" => "codex",
        "gemini-cli" | "geminicli" | "geminicli-tui" => "gemini-cli",
        "opencode" => "opencode",
        "openclaw" | "openclaw-gateway" => "openclaw",
        "hermes" | "hermesagent" | "hermes-agent" | "hermes-cli" => "hermes",
        "deepseek-harness" | "deepseek_harness" | "dsh" => "deepseek-harness",
        "zcode" | "zcode-cli" => "zcode",
        "workbuddy" | "workbuddy-ai" => "workbuddy",
        "antigravity-cli" | "agy" => "antigravity-cli",
        "copilot-cli" | "github-copilot-cli" | "copilot" => "copilot-cli",
        "vscode-copilot" | "githubcopilotchat" => "vscode-copilot",
        "kimi-code" | "kimi-code-cli" | "kimi-code-desktop" | "kimi-cli" | "kimicli" => "kimi-code",
        "grok-build" | "grok-shell" | "grok-pager" => "grok-build",
        "omp" | "oh-my-pi" | "oh_my_pi" => "omp",
        "pi" | "pi-coding-agent" => "pi",
        "other" => "other",
        _ => return None,
    })
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.map(|v| match v.as_str() {
        "hermes" | "omp" | "pi" => format!("Agent/{v}"),
        _ => v,
    }))
}

pub(super) fn serialize<S: Serializer>(value: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    value.as_deref().and_then(identify).serialize(serializer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Projection {
        #[serde(serialize_with = "super::serialize", deserialize_with = "super::deserialize")]
        client_agent: Option<String>,
    }

    #[test]
    fn client_agent_known_products_libraries_and_export() {
        for (ua, id) in [
            ("claude-cli/2.1.280 (external, cli)", "claude-code"),
            ("claude-cli/1.0.20 (external, cli)", "claude-code"),
            ("claude-cli/2.1.280 (external, path=/home/claude-desktop)", "claude-code"),
            ("claude-cli/2.1.295 (external, claude-desktop-3p, agent-sdk/0.3)", "claude-desktop"),
            ("Mozilla/5.0 (Macintosh) Claude/2.7032.0 Chrome/140.0 Electron/37.2 Safari/537.36", "claude-desktop"),
            ("codex_cli_rs/0.47.0 (Mac OS 15.1; arm64)", "codex"),
            ("codex-tui/0.154.0", "codex"),
            ("Codex Desktop/26.820.60940 (Mac OS; arm64)", "codex"),
            ("GeminiCLI/0.66.0/gemini-test (linux; x64)", "gemini-cli"),
            ("GeminiCLI-tui/0.66.0/gemini-test", "gemini-cli"),
            ("opencode/0.15.8", "opencode"),
            ("OpenClaw/2026.11.19", "openclaw"),
            ("python-httpx/0.28 Agent/OpenClaw/2026.11.19", "openclaw"),
        ] {
            assert_eq!(identify(ua), Some(id), "{ua}");
        }
        for ua in [
            "curl/8.1", "python-httpx/0.28", "OpenAI/Python 1.0", "@anthropic-ai/sdk/0.7",
            "Mozilla/5.0 (Macintosh)", "google-api-nodejs-client/10", "claude/4.5", "gemini/3",
            "not-opencode/1", "my-openclaw/1", "codex_cli_rs_tools/1", "GeminiCLI-malware/1",
            "curl/8.1 (claude-cli/2.1.280)", "unknown (/home/opencode/token)",
            "claude-cli/0.1.5 (external, cli)", "opencode/private-token", "person@example.test/1",
        ] {
            assert_eq!(identify(ua), Some("other"), "{ua}");
        }
        assert_eq!(identify(" \t "), None);
        let json = serde_json::to_string(&Projection {
            client_agent: Some("OpenClaw/2026.11.19 (/home/private; person@example.test; token=not-for-ui)".into()),
        }).unwrap();
        assert_eq!(json, r#"{"client_agent":"openclaw"}"#);
    }

    #[test]
    fn client_agent_project_product_fixture_matches_and_serializes_without_header_details() {
        let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../../../tests/fixtures/usageClientAgents.json")).unwrap();
        for row in rows {
            let id = row["id"].as_str().unwrap();
            for h in row["headers"].as_array().unwrap() {
                let h = h.as_str().unwrap();
                assert_eq!(identify(h), Some(id), "{h}");
                let enc = serde_json::to_value(Projection { client_agent: Some(format!("{h} (/home/private; person@example.test; token=secret)")) }).unwrap();
                assert_eq!(enc["client_agent"], id);
                assert!(!enc.to_string().contains("person@example.test"));
                let dec: Projection = serde_json::from_value(enc).unwrap();
                assert_eq!(serde_json::to_value(dec).unwrap()["client_agent"], id);
            }
            assert_eq!(identify(&format!("python-httpx/0.28 Agent/{id}/1.0")), Some(id));
            assert_eq!(identify(&format!("Mozilla/5.0 AI-Agent/{id}/1.0")), Some(id));
            for c in row["collisions"].as_array().unwrap() {
                assert_eq!(identify(c.as_str().unwrap()), Some("other"));
            }
        }
    }
}
