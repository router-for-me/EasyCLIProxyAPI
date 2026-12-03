use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use super::{
    collect_files_under, env_path, extract_local_timestamp, pi, record_sample, sanitize_model_name,
    string_field, FileDelta, SourceSyncContext, MAX_JSON_LINE_BYTES,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let default_config =
        home.join(env_path("STEPCODE_CONFIG_DIR").unwrap_or_else(|| ".stepcode".into()));
    let agent_dir =
        env_path("STEP_CODING_AGENT_DIR").unwrap_or_else(|| default_config.join("agent"));
    let config_dir = agent_dir.parent().unwrap_or(&default_config);
    let root = env_path("STEP_CODING_AGENT_SESSION_DIR")
        .or_else(|| configured_session_dir(config_dir, home))
        .unwrap_or_else(|| agent_dir.join("sessions"));
    let mut files = Vec::new();
    collect_files_under(&root, &mut files, &|path| {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("jsonl"))
    });
    files
}

fn configured_session_dir(config_dir: &Path, home: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(config_dir.join("config.toml")).ok()?;
    let config = toml::from_str::<toml::Value>(raw.trim_start_matches('\u{feff}')).ok()?;
    let configured = config.get("sessionDir")?.as_str()?.trim();
    let path = Path::new(configured);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let relative = configured
        .strip_prefix("~/")
        .or_else(|| configured.strip_prefix("~\\"))?;
    (!relative.is_empty()).then(|| home.join(relative))
}

pub(super) fn read_file(
    path: &Path,
    context: &mut SourceSyncContext,
    delta: &mut FileDelta,
) -> Result<(), ()> {
    let mut reader = BufReader::new(File::open(path).map_err(|_| ())?);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).map_err(|_| ())? == 0 {
            return Ok(());
        }
        if line.len() > MAX_JSON_LINE_BYTES {
            continue;
        }
        let Ok(event) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let message = &event["message"];
        if event["type"] != "message" || message["role"] != "assistant" {
            continue;
        }
        let Some(counter) = message["usage"]
            .as_object()
            .and_then(pi::counter_from_usage_map)
        else {
            continue;
        };
        let Some(time) =
            extract_local_timestamp(message).or_else(|| extract_local_timestamp(&event))
        else {
            continue;
        };
        if let Some(id) = event["id"].as_str().filter(|id| !id.is_empty()) {
            // Forked sessions can repeat entries. StepCode entry IDs are short,
            // so combine the ID with the inherited timestamp before deduplicating.
            let key = format!("{}:{id}", time.timestamp_millis());
            if !context.seen_ids.insert(key.clone()) {
                continue;
            }
            delta.claimed_ids.push(key);
        }
        let model = message
            .as_object()
            .and_then(|message| string_field(message, &["responseModel", "model"]))
            .map(|model| sanitize_model_name(&model))
            .filter(|model| !model.is_empty());
        record_sample(delta, time, model, counter);
    }
}
