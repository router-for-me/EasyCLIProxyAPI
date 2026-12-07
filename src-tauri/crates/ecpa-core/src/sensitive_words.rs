use crate::*;
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_URL: &str = "https://raw.githubusercontent.com/router-for-me/EasyCLIProxyAPI/main/src-tauri/resources/sensitive-words/rules.json";
const API_URL: &str = "https://api.github.com/repos/router-for-me/EasyCLIProxyAPI/contents/src-tauri/resources/sensitive-words/rules.json?ref=main";
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AntigravityRules {
    #[serde(default)] word_replacements: BTreeMap<String, String>,
    #[serde(default)] words_to_obfuscate: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DevinRules {
    #[serde(default)] word_replacements: BTreeMap<String, String>,
    #[serde(default)] system_prompt_line_filters: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile { antigravity: Option<AntigravityRules>, devin: Option<DevinRules> }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Rule { provider: String, kind: String, target: String, replacement: String }

#[derive(Debug, Serialize)]
pub(crate) struct Catalog { rules: Vec<Rule> }

fn append_section(
    rules: &mut Vec<Rule>, provider: &str, obfuscate_field: &str,
    replacements: BTreeMap<String, String>, obfuscations: Vec<String>,
) -> Result<(), String> {
    let entries = replacements.into_iter().map(|(t, r)| ("wordReplacements", "replace", t, r))
        .chain(obfuscations.into_iter().map(|t| (obfuscate_field, "obfuscate", t, String::new())));
    for (field, kind, target, replacement) in entries {
        let target = target.trim().to_string();
        if target.is_empty() || target.len() > 16384 || replacement.len() > 65536 || (kind == "obfuscate" && target.chars().count() < 2) {
            return Err(format!("{provider}.{field}: invalid text length for {target:?}"));
        }
        rules.push(Rule { provider: provider.into(), kind: kind.into(), target, replacement });
        if rules.len() > 2000 { return Err("Rule file may contain at most 2000 entries".into()); }
    }
    Ok(())
}

fn parse_catalog(content: &[u8]) -> Result<Catalog, String> {
    if content.len() > MAX_BYTES { return Err("Cloud rule file exceeds 1 MiB".into()); }
    let file: RuleFile = serde_json::from_slice(content).map_err(|e| format!("Invalid rule JSON: {e}"))?;
    if file.antigravity.is_none() && file.devin.is_none() { return Err("Rule file must contain antigravity or devin".into()); }
    let mut rules = Vec::new();
    if let Some(s) = file.antigravity { append_section(&mut rules, "antigravity", "wordsToObfuscate", s.word_replacements, s.words_to_obfuscate)?; }
    if let Some(s) = file.devin { append_section(&mut rules, "devin", "systemPromptLineFilters", s.word_replacements, s.system_prompt_line_filters)?; }
    let mut seen = BTreeSet::new();
    for r in &rules {
        if !seen.insert((&r.provider, r.target.to_lowercase())) {
            return Err(format!("{}: duplicate original text {:?} (case-insensitive)", r.provider, r.target));
        }
    }
    Ok(Catalog { rules })
}

fn configured_token(document: &serde_norway::Value, environment: Option<String>) -> Option<String> {
    let value = document.as_mapping().and_then(|root| {
        nested_yaml_value(root, &["server", "github-token"])
            .or_else(|| nested_yaml_value(root, &["github-token"]))
            .and_then(serde_norway::Value::as_str)
    });
    crate::plugins::plugin_github_token(&serde_json::json!({"github-token": value}), environment)
}

fn github_token() -> Option<String> {
    let doc = lock_core_config_file().ok().and_then(|_| read_core_config_document().ok().map(|(_, d)| d));
    configured_token(doc.as_ref().unwrap_or(&serde_norway::Value::Null), std::env::var("GITHUB_TOKEN").ok())
}

fn catalog_request(client: &reqwest::Client, api: bool, token: Option<&str>) -> reqwest::RequestBuilder {
    let mut req = client.get(if api { API_URL } else { DEFAULT_URL })
        .header("Cache-Control", "no-cache").header("User-Agent", "EasyCLIProxyAPI");
    if api {
        req = req.header("Accept", "application/vnd.github.raw+json").header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = token { req = req.bearer_auth(token); }
    }
    req
}

async fn read_catalog_request(request: reqwest::RequestBuilder) -> Result<Catalog, String> {
    let res = request.timeout(Duration::from_secs(20)).send().await
        .and_then(reqwest::Response::error_for_status).map_err(|e| format!("Cloud sync failed: {e}"))?;
    parse_catalog(&crate::management_api::read_bounded_bytes(res, MAX_BYTES, "Cloud rule file exceeds 1 MiB").await?)
}

async fn download_catalog(proxy_url: &str, token: Option<&str>) -> Result<Catalog, String> {
    let client = crate::shared_http_client(proxy_url, false, false)
        .map_err(|e| format!("Failed to create cloud rules client: {e}"))?;
    match read_catalog_request(catalog_request(&client, true, token)).await {
        Ok(catalog) => Ok(catalog),
        Err(api_err) => read_catalog_request(catalog_request(&client, false, None)).await
            .map_err(|raw_err| format!("GitHub API: {api_err}; Raw fallback: {raw_err}")),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn fetch_latest_sensitive_word_rules(gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<Catalog, String> {
    let config = gui_config_state.snapshot()?;
    let token = github_token();
    download_catalog(&config.proxy_url, token.as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_requests_authenticate_only_the_github_api() {
        let client = reqwest::Client::new();
        let api = catalog_request(&client, true, Some("fixture-token")).build().unwrap();
        assert_eq!((api.url().host_str(), api.url().path(), api.url().query()),
            (Some("api.github.com"), "/repos/router-for-me/EasyCLIProxyAPI/contents/src-tauri/resources/sensitive-words/rules.json", Some("ref=main")));
        assert_eq!((api.headers()["authorization"].to_str().unwrap(), api.headers()["accept"].to_str().unwrap()), ("Bearer fixture-token", "application/vnd.github.raw+json"));
        assert!(!catalog_request(&client, true, None).build().unwrap().headers().contains_key("authorization"));
        let raw = catalog_request(&client, false, Some("fixture-token")).build().unwrap();
        assert_eq!(raw.url().host_str(), Some("raw.githubusercontent.com"));
        assert!(!raw.headers().contains_key("authorization"));
    }

    #[test]
    fn configured_github_token_precedes_environment_and_supports_both_layouts() {
        for yaml in ["server: {github-token: ' configured '}", "github-token: ' configured '"] {
            assert_eq!(configured_token(&serde_norway::from_str(yaml).unwrap(), Some("environment".into())).as_deref(), Some("configured"));
        }
        assert_eq!(configured_token(&serde_norway::from_str("server: {github-token: ' '}").unwrap(), Some(" environment ".into())).as_deref(), Some("environment"));
        assert_eq!(configured_token(&serde_norway::Value::Null, None), None);
    }

    #[test]
    fn reads_repository_file_and_normalizes_provider_fields() {
        let catalog = parse_catalog(include_bytes!("../../../resources/sensitive-words/rules.json")).unwrap();
        assert_eq!(catalog.rules.len(), 14);
        assert!(catalog.rules.iter().any(|r| r.provider == "antigravity" && r.kind == "replace" && r.target == "Codex" && r.replacement == "Assistant"));
        assert!(catalog.rules.iter().any(|r| r.provider == "devin" && r.kind == "obfuscate" && r.target == "OpenClaw"));
    }

    #[test]
    fn preserves_empty_and_multiline_replacements() {
        let catalog = parse_catalog(br#"{"devin":{"wordReplacements":{" phrase ":"","Other":"  text\nnext  "}}}"#).unwrap();
        assert_eq!(catalog.rules.len(), 2);
        assert!(catalog.rules.iter().any(|r| r.target == "phrase" && r.replacement.is_empty()));
        assert!(catalog.rules.iter().any(|r| r.target == "Other" && r.replacement == "  text\nnext  "));
        assert!(catalog.rules.iter().all(|r| r.kind == "replace"));
    }

    #[test]
    fn allows_empty_and_omitted_optional_collections() {
        for raw in [br#"{"antigravity":{}}"#.as_slice(), br#"{"devin":{"wordReplacements":{},"systemPromptLineFilters":[]}}"#.as_slice()] {
            assert!(parse_catalog(raw).unwrap().rules.is_empty());
        }
    }

    #[test]
    fn rejects_invalid_fields_types_duplicates_and_limits() {
        for value in [
            r#"{}"#, r#"{"antigravity":{"wordReplacement":{}}}"#, r#"{"antigravity":{"systemPromptLineFilters":[]}}"#,
            r#"{"devin":{"wordsToObfuscate":[]}}"#, r#"{"devin":{"wordReplacements":{"text":null}}}"#,
            r#"{"antigravity":{"wordsToObfuscate":["A"]}}"#, r#"{"devin":{"wordReplacements":{"Text":"a"," TEXT ":"b"}}}"#,
            r#"{"antigravity":{"wordReplacements":{"Codex":"a"},"wordsToObfuscate":["codex"]}}"#,
        ] {
            assert!(parse_catalog(value.as_bytes()).is_err(), "{value}");
        }
        assert!(parse_catalog(&vec![b' '; MAX_BYTES + 1]).is_err());
        let file = serde_json::json!({"devin":{"systemPromptLineFilters":(0..2001).map(|i|format!("word-{i}")).collect::<Vec<_>>()}});
        assert!(parse_catalog(&serde_json::to_vec(&file).unwrap()).is_err());
    }
}
