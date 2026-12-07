use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, extract_standard_tokens, first_cost, for_each_jsonl_value,
    model_opt, record_sample, sample_time, string_field, FileDelta, SourceSyncContext, UsageCounter,
};

fn is_omp_title_header(path: &Path) -> bool {
    let Ok(file) = File::open(path) else { return false };
    let (mut reader, mut line) = (BufReader::new(file), String::new());
    for _ in 0..4 {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return serde_json::from_str::<Value>(trimmed).ok().is_some_and(|v| v["type"] == "title");
        }
    }
    false
}

fn discover_with_shared(roots: BTreeSet<PathBuf>, want_omp: bool) -> Vec<PathBuf> {
    let mut files = collect_ext_from_roots(roots, "jsonl");
    if let Some(shared) = env_path("PI_CODING_AGENT_SESSION_DIR") {
        let mut seen: HashSet<PathBuf> = files.iter().cloned().collect();
        files.extend(collect_ext_from_roots([shared], "jsonl").into_iter().filter(|p| is_omp_title_header(p) == want_omp && seen.insert(p.clone())));
    }
    files
}

pub(super) fn discover_pi_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = BTreeSet::from([home.join(".pi/agent/sessions"), home.join(".pi/sessions")]);
    if let Some(dir) = env_path("PI_CODING_AGENT_DIR") { roots.insert(dir.join("sessions")); }
    discover_with_shared(roots, false)
}

pub(super) fn discover_omp_files(home: &Path) -> Vec<PathBuf> {
    let omp_home = home.join(".omp");
    let mut roots = BTreeSet::from([omp_home.join("agent/sessions"), omp_home.join("sessions")]);
    if let Some(cfg) = env_path("PI_CONFIG_DIR") { roots.insert(cfg.join("agent/sessions")); }
    if let Ok(profile) = std::env::var("OMP_PROFILE").or_else(|_| std::env::var("PI_PROFILE")) {
        if !profile.trim().is_empty() { roots.insert(omp_home.join("profiles").join(profile.trim()).join("agent/sessions")); }
    }
    if let Ok(entries) = fs::read_dir(omp_home.join("profiles")) {
        roots.extend(entries.flatten().map(|e| e.path().join("agent/sessions")).filter(|p| p.is_dir()));
    }
    discover_with_shared(roots, true)
}

pub(super) fn build_pi_known_files(files: &[PathBuf]) -> HashSet<PathBuf> {
    let mut known = HashSet::with_capacity(files.len() * 2);
    for path in files {
        known.insert(path.clone());
        if let Ok(canon) = fs::canonicalize(path) { known.insert(canon); }
    }
    known
}

pub(super) fn counter_from_usage_map(usage: &Map<String, Value>) -> Option<UsageCounter> {
    let (input, output, cache_read, cache_write, reasoning) = extract_standard_tokens(usage);
    let cost = usage.get("cost").and_then(|v| v.as_object().and_then(|c| first_cost(c, &["total", "costUSD", "cost"])).or_else(|| v.as_f64()));
    UsageCounter::new(input, output, cache_read, cache_write, reasoning).map(|c| c.with_cost(cost))
}

fn is_known_session_file(raw: &str, parent_file: &Path, known: &HashSet<PathBuf>) -> bool {
    let candidate = PathBuf::from(raw.trim());
    let check = |p: &Path| known.contains(p) || fs::canonicalize(p).is_ok_and(|c| known.contains(&c));
    check(&candidate) || (candidate.is_relative() && parent_file.parent().is_some_and(|dir| check(&dir.join(&candidate))))
}

fn record_usage_map(
    usage: &Map<String, Value>, model_src: &Map<String, Value>, fallback_model: Option<&Map<String, Value>>,
    time_src: &Value, fallback_time: Option<&Value>, path: &Path, delta: &mut FileDelta,
) -> bool {
    let Some(counter) = counter_from_usage_map(usage) else { return false };
    let Some(time) = sample_time(time_src, path).or_else(|| fallback_time.and_then(|v| sample_time(v, path))) else { return false };
    let model = model_opt(
        string_field(model_src, &["responseModel", "model", "modelName"])
            .or_else(|| fallback_model.and_then(|m| string_field(m, &["model", "responseModel"]))),
    );
    record_sample(delta, time, model, counter);
    true
}

pub(super) fn read_pi_file(path: &Path, ctx: &SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"usage", b"subagent"], |_, value| {
        let Some(obj) = value.as_object() else { return };
        match obj.get("type").and_then(Value::as_str) {
            Some("message") => {
                let Some(msg) = obj.get("message").and_then(Value::as_object) else { return };
                match msg.get("role").and_then(Value::as_str) {
                    Some("assistant") => if let Some(u) = msg.get("usage").and_then(Value::as_object) { record_usage_map(u, msg, None, &value, None, path, delta); },
                    Some("toolResult") if msg.get("toolName").and_then(Value::as_str) == Some("subagent") => {
                        for res in msg.get("details").and_then(|d| d.get("results")).and_then(Value::as_array).into_iter().flatten() {
                            let Some(res_obj) = res.as_object() else { continue };
                            if res_obj.get("sessionFile").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
                                .is_some_and(|sf| is_known_session_file(sf, path, &ctx.pi_known_files))
                            { continue; }
                            let mut extracted = false;
                            for child in res_obj.get("messages").and_then(Value::as_array).into_iter().flatten() {
                                if let Some(cm) = child.as_object().filter(|m| m.get("role").and_then(Value::as_str).is_none_or(|r| r == "assistant")) {
                                    if let Some(u) = cm.get("usage").and_then(Value::as_object) {
                                        extracted |= record_usage_map(u, cm, Some(res_obj), child, Some(&value), path, delta);
                                    }
                                }
                            }
                            if !extracted {
                                if let Some(u) = res_obj.get("usage").and_then(Value::as_object) { record_usage_map(u, res_obj, None, &value, None, path, delta); }
                            }
                        }
                    }
                    _ => {}
                }
            }
            None => if let Some(u) = obj.get("usage").and_then(Value::as_object) { record_usage_map(u, obj, None, &value, None, path, delta); },
            Some(_) => {}
        }
    })
}

pub(super) fn read_omp_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"usage"], |_, value| {
        let Some(obj) = value.as_object() else { return };
        let src = match obj.get("type").and_then(Value::as_str) {
            Some("message") => match obj.get("message").and_then(Value::as_object) {
                Some(m) if m.get("role").and_then(Value::as_str) == Some("assistant") => m,
                _ => return,
            },
            Some("model_usage" | "compaction" | "branch_summary") | None => obj,
            Some(_) => return,
        };
        if let Some(u) = src.get("usage").and_then(Value::as_object) { record_usage_map(u, src, None, &value, None, path, delta); }
    })
}
