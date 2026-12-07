use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    env_path, for_each_jsonl_value, has_ext, local_from_epoch_ms, record_sample, sample_time,
    sanitize_model_name, FileDelta, UsageCounter,
};

fn discover_buddy_roots(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let unique: BTreeSet<PathBuf> = roots.into_iter().collect();
    let mut files = Vec::new();
    for projects in unique {
        let Ok(project_entries) = fs::read_dir(&projects) else { continue };
        for proj in project_entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let Ok(entries) = fs::read_dir(&proj) else { continue };
            for path in entries.flatten().map(|e| e.path()) {
                if path.is_file() && has_ext(&path, "jsonl") {
                    files.push(path);
                } else if path.is_dir() {
                    if let Ok(subs) = fs::read_dir(path.join("subagents")) {
                        files.extend(subs.flatten().map(|e| e.path()).filter(|p| p.is_file() && has_ext(p, "jsonl")));
                    }
                }
            }
        }
    }
    files
}

pub(super) fn discover_workbuddy_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.join(".workbuddy-ai/projects"), home.join(".workbuddy/projects")];
    if let Some(custom) = env_path("WORKBUDDY_CONFIG_DIR") {
        roots.push(custom.join("projects"));
    }
    discover_buddy_roots(roots)
}

pub(super) fn discover_codebuddy_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.join(".codebuddy/projects")];
    if let Some(custom) = env_path("CODEBUDDY_CONFIG_DIR") {
        roots.push(custom.join("projects"));
    }
    discover_buddy_roots(roots)
}

fn ptr_u64(value: &Value, pointer: &str) -> u64 {
    value.pointer(pointer).and_then(Value::as_u64).unwrap_or(0)
}

fn extract_buddy_tokens(provider_data: &Value) -> Option<UsageCounter> {
    if let Some(raw) = provider_data.get("rawUsage").filter(|v| v.is_object()) {
        let prompt = ptr_u64(raw, "/prompt_tokens").max(ptr_u64(raw, "/input_tokens"));
        let cache_read = [
            "/prompt_cache_hit_tokens", "/cache_read_input_tokens", "/cached_tokens", "/prompt_tokens_details/cached_tokens",
        ].iter().map(|p| ptr_u64(raw, p)).max().unwrap_or(0).min(prompt);
        let cache_write = ptr_u64(raw, "/prompt_cache_write_tokens")
            .max(ptr_u64(raw, "/cache_creation_input_tokens"))
            .min(prompt.saturating_sub(cache_read));
        let output = ptr_u64(raw, "/completion_tokens").max(ptr_u64(raw, "/output_tokens"));
        let reasoning = ptr_u64(raw, "/completion_thinking_tokens").max(ptr_u64(raw, "/completion_tokens_details/reasoning_tokens"));
        return UsageCounter::new(prompt.saturating_sub(cache_read).saturating_sub(cache_write), output, cache_read, cache_write, reasoning);
    }
    let usage = provider_data.get("usage").filter(|v| v.is_object())?;
    let prompt = ptr_u64(usage, "/inputTokens");
    let sum_detail = |arr_key: &str, ptr: &str| -> u64 {
        usage.get(arr_key).and_then(Value::as_array).into_iter().flatten().map(|d| ptr_u64(d, ptr)).sum()
    };
    let cache_read = sum_detail("inputTokensDetails", "/cached_tokens").min(prompt);
    let reasoning = sum_detail("outputTokensDetails", "/reasoning_tokens");
    UsageCounter::new(prompt.saturating_sub(cache_read), ptr_u64(usage, "/outputTokens"), cache_read, 0, reasoning)
}

fn extract_buddy_model(provider_data: &Value) -> Option<String> {
    ["requestModelId", "model"]
        .iter()
        .find_map(|k| provider_data.get(*k).and_then(Value::as_str))
        .map(|raw| {
            let trimmed = raw.trim();
            let stripped = match trimmed.split_once(':') {
                Some((prefix, id)) if prefix.starts_with("custom-") && !id.trim().is_empty() => id.trim(),
                _ => trimmed,
            };
            sanitize_model_name(stripped)
        })
        .filter(|m| !m.is_empty())
}

fn buddy_time(record: &Value, path: &Path) -> Option<chrono::DateTime<chrono::Local>> {
    record.get("timestamp").and_then(Value::as_i64).and_then(local_from_epoch_ms).or_else(|| sample_time(record, path))
}

pub(super) fn read_workbuddy_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut seen_ids = HashSet::new();
    for_each_jsonl_value(path, &[b"providerData"], |_, record| {
        if record.get("role").and_then(Value::as_str) == Some("user") || record.get("type").and_then(Value::as_str) == Some("user") {
            return;
        }
        let Some(pd) = record.get("providerData") else { return };
        if !pd.get("rawUsage").is_some_and(Value::is_object) {
            return;
        }
        let Some(counter) = extract_buddy_tokens(pd) else { return };
        if let Some(id) = record.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            if !seen_ids.insert(id.to_string()) { return; }
        }
        if let Some(time) = buddy_time(&record, path) {
            record_sample(delta, time, extract_buddy_model(pd), counter);
        }
    })
}

pub(super) fn read_codebuddy_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut seen_keys = HashSet::new();
    for_each_jsonl_value(path, &[b"providerData"], |_, record| {
        match record.get("type").and_then(Value::as_str) {
            Some("message") if record.get("role").and_then(Value::as_str) == Some("assistant") => {}
            Some("function_call") => {}
            _ => return,
        }
        let Some(pd) = record.get("providerData") else { return };
        let Some(counter) = extract_buddy_tokens(pd) else { return };
        let session = record.get("sessionId").and_then(Value::as_str).unwrap_or("unknown");
        let dedup_key = match (pd.get("messageId").and_then(Value::as_str).filter(|s| !s.is_empty()), pd.get("stepSeq").and_then(Value::as_i64)) {
            (Some(mid), Some(seq)) => format!("{session}:{mid}:{seq}"),
            _ => record.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map_or_else(String::new, |id| format!("{session}:{id}")),
        };
        if !dedup_key.is_empty() && !seen_keys.insert(dedup_key) {
            return;
        }
        if let Some(time) = buddy_time(&record, path) {
            record_sample(delta, time, extract_buddy_model(pd), counter);
        }
    })
}
