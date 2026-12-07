use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{env_path, for_each_jsonl_value, has_ext, record_sample, sample_time, sanitize_opt, FileDelta, UsageCounter};

fn discover_buddy_roots(home: &Path, defaults: &[&str], env_key: &str) -> Vec<PathBuf> {
    let mut roots: BTreeSet<PathBuf> = defaults.iter().map(|s| home.join(s)).collect();
    if let Some(custom) = env_path(env_key) { roots.insert(custom.join("projects")); }
    let mut files = Vec::new();
    for projects in roots {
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
    discover_buddy_roots(home, &[".workbuddy-ai/projects", ".workbuddy/projects"], "WORKBUDDY_CONFIG_DIR")
}

pub(super) fn discover_codebuddy_files(home: &Path) -> Vec<PathBuf> {
    discover_buddy_roots(home, &[".codebuddy/projects"], "CODEBUDDY_CONFIG_DIR")
}

fn ptr_u64(value: &Value, pointer: &str) -> u64 { value.pointer(pointer).and_then(Value::as_u64).unwrap_or(0) }

fn extract_buddy_tokens(pd: &Value) -> Option<UsageCounter> {
    if let Some(raw) = pd.get("rawUsage").filter(|v| v.is_object()) {
        let prompt = ptr_u64(raw, "/prompt_tokens").max(ptr_u64(raw, "/input_tokens"));
        let cache_read = ["/prompt_cache_hit_tokens", "/cache_read_input_tokens", "/cached_tokens", "/prompt_tokens_details/cached_tokens"]
            .iter().map(|p| ptr_u64(raw, p)).max().unwrap_or(0).min(prompt);
        let cache_write = ptr_u64(raw, "/prompt_cache_write_tokens").max(ptr_u64(raw, "/cache_creation_input_tokens")).min(prompt.saturating_sub(cache_read));
        let output = ptr_u64(raw, "/completion_tokens").max(ptr_u64(raw, "/output_tokens"));
        let reasoning = ptr_u64(raw, "/completion_thinking_tokens").max(ptr_u64(raw, "/completion_tokens_details/reasoning_tokens"));
        return UsageCounter::new(prompt.saturating_sub(cache_read).saturating_sub(cache_write), output, cache_read, cache_write, reasoning);
    }
    let usage = pd.get("usage").filter(|v| v.is_object())?;
    let prompt = ptr_u64(usage, "/inputTokens");
    let sum_detail = |k: &str, ptr: &str| usage.get(k).and_then(Value::as_array).into_iter().flatten().map(|d| ptr_u64(d, ptr)).sum::<u64>();
    let cache_read = sum_detail("inputTokensDetails", "/cached_tokens").min(prompt);
    UsageCounter::new(prompt.saturating_sub(cache_read), ptr_u64(usage, "/outputTokens"), cache_read, 0, sum_detail("outputTokensDetails", "/reasoning_tokens"))
}

fn extract_buddy_model(pd: &Value) -> Option<String> {
    ["requestModelId", "model"].iter().find_map(|k| pd.get(*k).and_then(Value::as_str)).and_then(|raw| {
        let t = raw.trim();
        let stripped = match t.split_once(':') { Some((p, id)) if p.starts_with("custom-") && !id.trim().is_empty() => id.trim(), _ => t };
        sanitize_opt(stripped)
    })
}

pub(super) fn read_workbuddy_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut seen = HashSet::new();
    for_each_jsonl_value(path, &[b"providerData"], |_, rec| {
        if rec["role"] == "user" || rec["type"] == "user" { return; }
        let Some(pd) = rec.get("providerData").filter(|p| p.get("rawUsage").is_some_and(Value::is_object)) else { return };
        let Some(counter) = extract_buddy_tokens(pd) else { return };
        if let Some(id) = rec["id"].as_str().filter(|s| !s.is_empty()) { if !seen.insert(id.to_string()) { return; } }
        if let Some(time) = sample_time(&rec, path) { record_sample(delta, time, extract_buddy_model(pd), counter); }
    })
}

pub(super) fn read_codebuddy_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut seen = HashSet::new();
    for_each_jsonl_value(path, &[b"providerData"], |_, rec| {
        match rec["type"].as_str() {
            Some("message") if rec["role"] == "assistant" => {}
            Some("function_call") => {}
            _ => return,
        }
        let Some(pd) = rec.get("providerData") else { return };
        let Some(counter) = extract_buddy_tokens(pd) else { return };
        let session = rec["sessionId"].as_str().unwrap_or("unknown");
        let dedup = match (pd["messageId"].as_str().filter(|s| !s.is_empty()), pd["stepSeq"].as_i64()) {
            (Some(mid), Some(seq)) => format!("{session}:{mid}:{seq}"),
            _ => rec["id"].as_str().filter(|s| !s.is_empty()).map_or_else(String::new, |id| format!("{session}:{id}")),
        };
        if !dedup.is_empty() && !seen.insert(dedup) { return; }
        if let Some(time) = sample_time(&rec, path) { record_sample(delta, time, extract_buddy_model(pd), counter); }
    })
}
