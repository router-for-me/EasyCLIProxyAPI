use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    collect_files_under, env_path, file_mtime, file_name_str, first_timestamp,
    for_each_jsonl_bytes, has_ext, model_opt, opt_u64, record_sample, FileDelta, UsageCounter,
    MAX_JSON_DOCUMENT_BYTES,
};

#[derive(Default, Deserialize)]
struct GeminiTokens {
    #[serde(default, alias = "promptTokenCount", alias = "input_tokens")] input: Option<f64>,
    #[serde(default, alias = "candidatesTokenCount", alias = "output_tokens")] output: Option<f64>,
    #[serde(default, alias = "cachedContentTokenCount", alias = "cache_read_tokens")] cached: Option<f64>,
    #[serde(default, alias = "thoughtsTokenCount", alias = "reasoning_tokens")] thoughts: Option<f64>,
}

#[derive(Deserialize)]
struct GeminiSetPayload { #[serde(default)] messages: Option<Vec<GeminiMsg>> }

/// Typed Gemini message/event line that skips large `"content"` / `"parts"` fields with zero allocations.
#[derive(Deserialize)]
struct GeminiMsg {
    #[serde(default)] id: Option<String>,
    #[serde(rename = "type", default)] kind: Option<String>,
    #[serde(default, alias = "modelName")] model: Option<String>,
    #[serde(default)] tokens: Option<GeminiTokens>,
    #[serde(rename = "usageMetadata", default)] usage_metadata: Option<GeminiTokens>,
    #[serde(default)] timestamp: Option<Value>,
    #[serde(default)] time: Option<Value>,
    #[serde(default)] created_at: Option<Value>,
    #[serde(rename = "createdAt", default)] created_at_camel: Option<Value>,
    #[serde(default)] date: Option<Value>,
    #[serde(rename = "$rewindTo", default)] rewind_to: Option<Value>,
    #[serde(rename = "$set", default)] set: Option<GeminiSetPayload>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum GeminiJsonDoc { Wrapped { messages: Vec<GeminiMsg> }, Array(Vec<GeminiMsg>), Single(Box<GeminiMsg>) }

impl GeminiMsg {
    fn extract(&self, mtime: Option<DateTime<Local>>) -> Option<(UsageCounter, Option<String>, DateTime<Local>)> {
        if self.kind.as_deref().is_some_and(|k| !k.eq_ignore_ascii_case("gemini")) { return None; }
        let t = self.tokens.as_ref().or(self.usage_metadata.as_ref())?;
        let (raw_in, output, thoughts) = (opt_u64(t.input), opt_u64(t.output), opt_u64(t.thoughts));
        let cached = opt_u64(t.cached).min(raw_in);
        let counter = UsageCounter::new(raw_in.saturating_sub(cached), output.saturating_add(thoughts), cached, 0, thoughts)?;
        let time = first_timestamp(&[&self.timestamp, &self.time, &self.created_at, &self.created_at_camel, &self.date], mtime)?;
        Some((counter, model_opt(self.model.clone()), time))
    }
}

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = BTreeSet::from([home.join(".gemini/tmp")]);
    if let Some(custom) = env_path("GEMINI_CLI_HOME") { roots.insert(custom.join(".gemini/tmp")); }
    let mut raw = Vec::new();
    for root in roots {
        collect_files_under(&root, &mut raw, &|path| {
            path.parent().and_then(file_name_str).is_some_and(|n| n.eq_ignore_ascii_case("chats"))
                && file_name_str(path).is_some_and(|n| n.starts_with("session-") && (n.ends_with(".jsonl") || n.ends_with(".json")))
        });
    }
    let jsonl_stems: HashSet<PathBuf> = raw.iter().filter(|p| has_ext(p, "jsonl")).map(|p| p.with_extension("")).collect();
    raw.into_iter().filter(|p| !has_ext(p, "json") || !jsonl_stems.contains(&p.with_extension(""))).collect()
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let messages = if has_ext(path, "jsonl") { replay_gemini_jsonl(path)? }
    else if has_ext(path, "json") { read_gemini_json(path)? }
    else { return Ok(()); };
    let mtime = file_mtime(path);
    for msg in &messages {
        if let Some((counter, model, time)) = msg.extract(mtime) { record_sample(delta, time, model, counter); }
    }
    Ok(())
}

fn read_gemini_json(path: &Path) -> Result<Vec<GeminiMsg>, ()> {
    if fs::metadata(path).map_err(|_| ())?.len() > MAX_JSON_DOCUMENT_BYTES { return Ok(Vec::new()); }
    Ok(match serde_json::from_slice::<GeminiJsonDoc>(&fs::read(path).map_err(|_| ())?) {
        Ok(GeminiJsonDoc::Wrapped { messages }) | Ok(GeminiJsonDoc::Array(messages)) => messages,
        Ok(GeminiJsonDoc::Single(msg)) => vec![*msg],
        Err(_) => Vec::new(),
    })
}

fn rebuild_id_index(messages: &[GeminiMsg], index: &mut HashMap<String, usize>) {
    index.clear();
    for (i, msg) in messages.iter().enumerate() {
        if let Some(id) = msg.id.as_deref().filter(|s| !s.is_empty()) { index.insert(id.to_string(), i); }
    }
}

fn replay_gemini_jsonl(path: &Path) -> Result<Vec<GeminiMsg>, ()> {
    let (mut messages, mut id_index) = (Vec::<GeminiMsg>::new(), HashMap::<String, usize>::new());
    for_each_jsonl_bytes(path, &[], |_, bytes| {
        let Ok(mut msg) = serde_json::from_slice::<GeminiMsg>(bytes) else { return };
        if let Some(rewind) = msg.rewind_to.take() {
            let cut = rewind.as_u64().map(|i| i as usize).or_else(|| rewind.as_str().and_then(|id| id_index.get(id).map(|&p| p + 1)));
            if let Some(n) = cut { messages.truncate(n); rebuild_id_index(&messages, &mut id_index); }
            return;
        }
        if let Some(set_msgs) = msg.set.take().and_then(|s| s.messages) {
            messages = set_msgs;
            rebuild_id_index(&messages, &mut id_index);
            return;
        }
        if let Some(id) = msg.id.as_deref().filter(|s| !s.is_empty()) {
            if let Some(&pos) = id_index.get(id) { messages[pos] = msg; return; }
            id_index.insert(id.to_string(), messages.len());
        }
        messages.push(msg);
    })?;
    Ok(messages)
}
