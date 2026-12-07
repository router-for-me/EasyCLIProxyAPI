use std::fs;
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, extract_local_timestamp, for_each_jsonl_value, model_opt,
    pi, record_sample, string_field, FileDelta, SourceSyncContext,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let default_cfg = home.join(env_path("STEPCODE_CONFIG_DIR").unwrap_or_else(|| ".stepcode".into()));
    let agent_dir = env_path("STEP_CODING_AGENT_DIR").unwrap_or_else(|| default_cfg.join("agent"));
    let cfg_dir = agent_dir.parent().unwrap_or(&default_cfg);
    let root = env_path("STEP_CODING_AGENT_SESSION_DIR")
        .or_else(|| configured_session_dir(cfg_dir, home))
        .unwrap_or_else(|| agent_dir.join("sessions"));
    collect_ext_from_roots([root], "jsonl")
}

fn configured_session_dir(config_dir: &Path, home: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(config_dir.join("config.toml")).ok()?;
    let configured = toml::from_str::<toml::Value>(raw.trim_start_matches('\u{feff}')).ok()?
        .get("sessionDir")?.as_str()?.trim().to_string();
    let path = Path::new(&configured);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let rel = configured.strip_prefix("~/").or_else(|| configured.strip_prefix("~\\"))?;
    (!rel.is_empty()).then(|| home.join(rel))
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"usage"], |_, event| {
        let msg = &event["message"];
        if event["type"] != "message" || msg["role"] != "assistant" {
            return;
        }
        let Some(counter) = msg["usage"].as_object().and_then(pi::counter_from_usage_map) else { return };
        let Some(time) = extract_local_timestamp(msg).or_else(|| extract_local_timestamp(&event)) else { return };
        if let Some(id) = event["id"].as_str().filter(|id| !id.is_empty()) {
            let key = format!("{}:{id}", time.timestamp_millis());
            if !ctx.seen_ids.insert(key.clone()) {
                return;
            }
            delta.claimed_ids.push(key);
        }
        let model = model_opt(msg.as_object().and_then(|m| string_field(m, &["responseModel", "model"])));
        record_sample(delta, time, model, counter);
    })
}
