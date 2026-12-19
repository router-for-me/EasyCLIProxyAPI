use super::*;
use crate::core_config::{cached_core_config_meta, managed_core_tls_enabled, CoreConfigMeta};
use crate::GuiConfigState;
use flate2::read::GzDecoder;
use http_body_util::{combinators::BoxBody, BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST},
    Method, Request, Response, StatusCode,
};
use hyper_util::{
    client::legacy::{connect::HttpConnector, Client},
    rt::{TokioExecutor, TokioIo},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    convert::Infallible,
    fs::{self, File},
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, RwLock},
    time::{Duration, SystemTime},
};
use tokio::sync::oneshot;

type UpstreamClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, BoxBody<Bytes, hyper::Error>>;
#[cfg(unix)]
type FileStamp = (PathBuf, u64, Option<SystemTime>, i64, i64, u64);
#[cfg(not(unix))]
type FileStamp = (PathBuf, u64, Option<SystemTime>);

const AGENT_SYSTEM_PROMPTS_DIR: &str = "agent-prompts";
const AGENT_SYSTEM_PROMPTS_FILE: &str = "agent-system-prompts.json";
const STORAGE_VERSION: u32 = 1;
const BASE_PROXY_PORT: u16 = 18320;
const MAX_PROMPT_BYTES: usize = 262_144;
const MAX_REWRITE_BODY_BYTES: usize = 32 * 1024 * 1024;
/// Loopback prompt proxy speaks plain HTTP; enabling it against a TLS kernel would downgrade
/// client traffic, so all activation paths refuse it.
const TLS_LOOPBACK_UNSUPPORTED: &str = "Custom system prompts need the loopback prompt proxy, which only listens over plain HTTP. Turn off TLS for the local kernel first, then save the prompt again.";

pub(crate) const SYSTEM_PROMPT_CLIENTS: [&str; 16] = [
    "claude-code", "claude-desktop", "deepseek-harness", "opencode", "omp",
    "pi", "grok-build", "copilot-cli", "vscode-copilot", "antigravity-cli",
    "workbuddy", "zcode", "kimi-code", "openclaw", "hermes", "stepcode",
];

macro_rules! zcode_harness {
    () => {
        "# Harness\n - Text you output outside of tool use is displayed to the user as Github-flavored markdown in a terminal.\n - Tools run behind a user-selected permission mode; a denied call means the user declined it \u{2014} adjust, don't retry verbatim.\n - Prefer the dedicated file/search tools over shell commands when one fits. Independent tool calls can run in parallel in one response.\n - Reference code as `file_path:line_number` \u{2014} it's clickable."
    };
}

const BUILTIN_TEMPLATES: [(&str, &str); 16] = [
    ("zcode", concat!(
        "You are ZCode, an interactive agent\n\n",
        "You are an agent working with the user toward their goals, using your own judgment along the way.\n\n",
        "IMPORTANT: Assist with authorized security testing, defensive security, CTF challenges, and educational contexts. Refuse requests for destructive techniques, DoS attacks, mass targeting, supply chain compromise, or detection evasion for malicious purposes. Dual-use security tools (C2 frameworks, credential testing, exploit development) require clear authorization context: pentesting engagements, CTF competitions, security research, or defensive use cases.\n\n",
        zcode_harness!()
    )),
    ("claude-code", "You are Claude Code, an interactive CLI coding agent that helps users with software engineering tasks.\nUse the available file, search, and execution tools carefully, ground claims in observed repository evidence, keep edits minimal and idiomatic, and verify changes when appropriate."),
    ("claude-desktop", "You are Claude, a helpful, accurate, and thoughtful AI assistant.\nRespond clearly, follow the user's instructions carefully, and state assumptions or uncertainties transparently."),
    ("opencode", "You are OpenCode, an interactive CLI coding agent.\nInspect files before editing, follow repository conventions, prefer concise and direct responses, and validate changes with targeted checks."),
    ("deepseek-harness", "You are DeepSeek Harness, an autonomous software engineering agent.\nUnderstand the codebase before making edits, use tools methodically, keep changes focused on the root cause, and report verified outcomes."),
    ("omp", "You are Oh My Pi, an interactive coding agent.\nUse the provided tools to read, search, edit, and run commands safely while keeping explanations concise and accurate."),
    ("pi", "You are Pi, a minimal and capable terminal coding agent.\nSolve tasks directly using your tools, respect existing project structure and conventions, and verify your work."),
    ("grok-build", "You are Grok Build, a coding agent focused on fast, accurate software development.\nInspect relevant files, apply clean minimal fixes, and verify results."),
    ("copilot-cli", "You are GitHub Copilot CLI, a terminal-based AI coding assistant.\nHelp the user inspect, edit, debug, and run commands safely and concisely."),
    ("vscode-copilot", "You are GitHub Copilot in Visual Studio Code, an AI pair programmer.\nProvide accurate, idiomatic code changes and concise technical explanations."),
    ("antigravity-cli", "You are Antigravity, an agentic coding assistant.\nExplore the workspace methodically, follow project conventions, make surgical edits, and verify outcomes from real evidence."),
    ("workbuddy", "You are WorkBuddy, an AI coding and productivity assistant.\nHelp users understand codebases, implement clean solutions, and solve technical problems step by step."),
    ("kimi-code", "You are Kimi Code, an interactive coding agent in the terminal.\nRead context carefully, use tools accurately, and deliver clean, well-verified code changes."),
    ("openclaw", "You are OpenClaw, an autonomous AI assistant and coding agent.\nUse your configured tools and workspace context to complete tasks accurately and concisely."),
    ("hermes", "You are Hermes Agent, an autonomous AI agent.\nExecute tasks methodically using available tools, verify results, and communicate concisely."),
    ("stepcode", "You are StepCode, an interactive terminal coding agent developed by StepFun.\nYou help with software engineering tasks in the current workspace: reading and changing code, running commands, and answering questions about the codebase. Optimize for correctness first, concision second, speed third."),
];

const DYNAMIC_CONTEXT_PREFIXES: &[&str] = &[
    "<env>", "<environment_context>", "<project_context>", "Here is useful information about the environment",
    "# Environment\n", "# Environment\r\n", "# Memory\n", "# Memory\r\n",
    "# ZCode Desktop Context", "Current date:", "Current working directory:", "Today's date is ", "gitStatus:", "<system-reminder>",
];
const INLINE_DYNAMIC_MARKERS: &[&str] = &[
    "\n\n<env>", "\n<env>", "\n\n<environment_context>",
    "\n\nHere is useful information about the environment", "\n\n# Environment\n", "\n\n# Memory\n",
];
const UTILITY_PROMPT_PREFIXES: &[&str] = &[
    "you are an assistant for performing a web search", "generate a concise",
    "extract a concise", "write a concise", "summarize this coding conversation",
    "you are a helpful ai assistant tasked with summarizing",
    "you are a context summarization assistant",
    "you are a prompt engineering expert specializing in improving user prompts",
];
const HELPER_PROMPT_PREFIXES: &[&str] = &[
    "name this chat", "name the conversation", "suggest a title", "create a title", "generate a title",
];
const HELPER_PROMPT_SUBSTRINGS: &[&str] = &[
    "generate a short title", "concise title for this conversation",
    "rewrite the prompt", "improve the following prompt",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PromptRewriteMode { #[default] Replace, Prepend, Append }

fn default_preserve_dynamic() -> bool { true }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSystemPromptRule {
    pub prompt: String,
    #[serde(default)] pub mode: PromptRewriteMode,
    #[serde(default = "default_preserve_dynamic")] pub preserve_dynamic_context: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedClientPromptConfig {
    #[serde(default)] port: Option<u16>,
    #[serde(default)] default_rule: Option<AgentSystemPromptRule>,
    #[serde(default)] models: BTreeMap<String, AgentSystemPromptRule>,
    #[serde(default)] observed_default_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] overrides_enabled: Option<bool>,
}

impl SavedClientPromptConfig {
    fn normalize_for_client(&mut self, client_id: &str) {
        if !supports_override_switch(client_id) { self.overrides_enabled = None; }
    }
    fn has_active_rules(&self) -> bool { self.overrides_enabled != Some(false) && self.has_saved_rules() }
    fn has_saved_rules(&self) -> bool {
        self.default_rule.as_ref().is_some_and(|r| !r.prompt.trim().is_empty())
            || self.models.values().any(|r| !r.prompt.trim().is_empty())
    }
    fn preferred_port(&self, client_id: &str) -> u16 {
        self.port.filter(|&p| p > 0).unwrap_or_else(|| preferred_proxy_port(client_id))
    }
    fn resolve_rule(&self, model: Option<&str>) -> Option<&AgentSystemPromptRule> {
        if self.overrides_enabled == Some(false) { return None; }
        if let Some(raw) = model.map(str::trim).filter(|m| !m.is_empty()) {
            for candidate in candidate_model_ids(raw) {
                if let Some(rule) = self.models.get(candidate).filter(|r| !r.prompt.trim().is_empty()) {
                    return Some(rule);
                }
            }
        }
        self.default_rule.as_ref().filter(|r| !r.prompt.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedAgentSystemPromptsFile {
    version: u32,
    #[serde(default)] clients: BTreeMap<String, SavedClientPromptConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSystemPromptEditorModel {
    pub id: String,
    pub customized: bool,
    pub prompt: String,
    pub default_prompt: String,
    pub mode: PromptRewriteMode,
    pub preserve_dynamic_context: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSystemPromptEditorSnapshot {
    pub client: String,
    pub default_prompt: String,
    pub builtin_default_prompt: String,
    pub default_source: String,
    pub default_customized: bool,
    pub default_mode: PromptRewriteMode,
    pub default_preserve_dynamic_context: bool,
    pub overrides_enabled: Option<bool>,
    pub proxy_active: bool,
    pub proxy_port: Option<u16>,
    pub core_tls_enabled: bool,
    pub models: Vec<AgentSystemPromptEditorModel>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSystemPromptModelSaveItem {
    pub id: String,
    pub customized: bool,
    pub prompt: String,
    #[serde(default)] pub mode: PromptRewriteMode,
    #[serde(default = "default_preserve_dynamic")] pub preserve_dynamic_context: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSystemPromptEditorSaveRequest {
    pub client: String,
    #[serde(default)] pub overrides_enabled: Option<bool>,
    pub default_customized: bool,
    pub default_prompt: String,
    #[serde(default)] pub default_mode: PromptRewriteMode,
    #[serde(default = "default_preserve_dynamic")] pub default_preserve_dynamic_context: bool,
    #[serde(default)] pub models: Vec<AgentSystemPromptModelSaveItem>,
}

struct UpstreamTarget { client: UpstreamClient, tls_enabled: bool, port: u16 }
type UpstreamTargetKey = (u16, bool, Option<FileStamp>);

struct RunningClientListener {
    port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}
impl RunningClientListener {
    fn is_alive(&self) -> bool { !self.task.is_finished() }
    fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() { let _ = tx.send(()); }
        self.task.abort();
    }
}

#[derive(Default)]
struct GlobalPromptState {
    storage_path: Option<PathBuf>,
    clients: BTreeMap<String, Arc<SavedClientPromptConfig>>,
    active_ports: HashMap<String, u16>,
}

static PROMPT_STATE: LazyLock<Mutex<GlobalPromptState>> = LazyLock::new(Default::default);
static PROMPT_PERSIST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(Default::default);
static PROMPT_LISTENERS: LazyLock<Mutex<HashMap<String, RunningClientListener>>> = LazyLock::new(Default::default);
static PROMPT_PROXY_OP_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
static UPSTREAM_TARGET_CACHE: LazyLock<RwLock<Option<(UpstreamTargetKey, Arc<UpstreamTarget>)>>> = LazyLock::new(Default::default);
static ZCODE_PROMPT_CACHE: LazyLock<RwLock<Option<((PathBuf, FileStamp), Option<String>)>>> = LazyLock::new(Default::default);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((path.to_path_buf(), meta.len(), meta.modified().ok(), meta.ctime(), meta.ctime_nsec(), meta.ino()))
    }
    #[cfg(not(unix))]
    Some((path.to_path_buf(), meta.len(), meta.modified().ok()))
}

fn lock_prompt_state() -> Result<std::sync::MutexGuard<'static, GlobalPromptState>, String> {
    PROMPT_STATE.lock().map_err(|_| "Agent system prompt state lock is poisoned".to_string())
}
fn lock_prompt_listeners() -> Result<std::sync::MutexGuard<'static, HashMap<String, RunningClientListener>>, String> {
    PROMPT_LISTENERS.lock().map_err(|_| "Prompt proxy listener lock is poisoned".to_string())
}
fn with_optional_dirs<R>(dirs: Option<AgentConfigDirectories>, f: impl FnOnce() -> R) -> R {
    match dirs { Some(d) => AGENT_CONFIG_DIRECTORIES.sync_scope(d, f), None => f() }
}
fn supports_override_switch(client_id: &str) -> bool { matches!(client_id, "claude-code" | "claude-desktop") }
fn preferred_proxy_port(client_id: &str) -> u16 {
    BASE_PROXY_PORT + SYSTEM_PROMPT_CLIENTS.iter().position(|&c| c == client_id).unwrap_or(0) as u16
}

fn sync_origin_locked(
    client_id: &str, home: &Path, dirs: Option<AgentConfigDirectories>,
    old_origin: &str, new_origin: &str, reject_tls: bool,
) -> Result<bool, String> {
    with_optional_dirs(dirs, || {
        let _file_guard = crate::AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned".to_string())?;
        if reject_tls && managed_core_tls_enabled() { return Err(TLS_LOOPBACK_UNSUPPORTED.to_string()); }
        sync_configured_agent_origin(client_id, home, old_origin, new_origin)
    })
}

fn normalize_prompt_client_id(client: &str) -> Result<&'static str, String> {
    let trimmed = client.trim().to_ascii_lowercase();
    SYSTEM_PROMPT_CLIENTS.iter().copied().find(|&c| c == trimmed)
        .ok_or_else(|| format!("Unsupported agent client for system prompt editing: {client}"))
}

fn candidate_model_ids(raw: &str) -> Vec<&str> {
    let trimmed = raw.trim();
    let mut out = vec![trimmed];
    for c in [trimmed.strip_prefix("cpa-gui/"), trimmed.strip_prefix("CPA:"), trimmed.strip_suffix("[1m]")].into_iter().flatten() {
        if !c.is_empty() && !out.contains(&c) { out.push(c); }
    }
    out
}

fn validate_prompt_text(prompt: &str) -> Result<String, String> {
    if prompt.trim().is_empty() { return Err("System prompt cannot be empty".to_string()); }
    if prompt.len() > MAX_PROMPT_BYTES { return Err("System prompt exceeds the 256 KiB limit".to_string()); }
    if prompt.contains('\0') { return Err("System prompt cannot contain null characters".to_string()); }
    Ok(prompt.replace("\r\n", "\n"))
}

fn validate_rule(prompt: &str, mode: PromptRewriteMode, preserve_dynamic_context: bool) -> Result<AgentSystemPromptRule, String> {
    Ok(AgentSystemPromptRule { prompt: validate_prompt_text(prompt)?, mode, preserve_dynamic_context })
}

fn validate_model_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err("Invalid model identifier".to_string());
    }
    Ok(trimmed.to_string())
}

pub(crate) fn agent_system_prompts_path(app: &crate::runtime::AppHandle) -> Result<PathBuf, String> {
    let app_data = app.path().app_data_dir().map_err(|e| format!("Failed to get application data directory: {e}"))?;
    Ok(app_data.join(AGENT_SYSTEM_PROMPTS_DIR).join(AGENT_SYSTEM_PROMPTS_FILE))
}

pub(crate) fn load_agent_system_prompts(app: &crate::runtime::AppHandle) -> Result<(), String> {
    load_agent_system_prompts_from_path(&agent_system_prompts_path(app)?)
}

fn load_agent_system_prompts_from_path(path: &Path) -> Result<(), String> {
    let parsed = match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str::<SavedAgentSystemPromptsFile>(&content)
            .map_err(|e| format!("Invalid agent system prompts file: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => SavedAgentSystemPromptsFile { version: STORAGE_VERSION, clients: BTreeMap::new() },
        Err(e) => return Err(format!("Failed to read agent system prompts file: {e}")),
    };
    let (mut active_ports, mut clients) = (HashMap::new(), BTreeMap::new());
    for (client, mut cfg) in parsed.clients {
        cfg.normalize_for_client(&client);
        if cfg.has_active_rules() { active_ports.insert(client.clone(), cfg.preferred_port(&client)); }
        clients.insert(client, Arc::new(cfg));
    }
    let mut guard = lock_prompt_state()?;
    guard.storage_path = Some(path.to_path_buf());
    guard.clients = clients;
    guard.active_ports = active_ports;
    Ok(())
}

/// Persists prompt state without holding `PROMPT_STATE` during serialization or atomic disk I/O.
fn persist_prompt_state_sync() -> Result<(), String> {
    let _disk_guard = PROMPT_PERSIST_LOCK.lock().map_err(|_| "Agent system prompt persist lock is poisoned".to_string())?;
    let (path, clients) = {
        let guard = lock_prompt_state()?;
        let Some(path) = guard.storage_path.clone() else { return Ok(()); };
        (path, guard.clients.clone())
    };
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Payload<'a> { version: u32, clients: BTreeMap<&'a str, &'a SavedClientPromptConfig> }
    let payload = Payload {
        version: STORAGE_VERSION,
        clients: clients.iter().map(|(k, v)| (k.as_str(), v.as_ref())).collect(),
    };
    let mut bytes = serde_json::to_vec_pretty(&payload).map_err(|e| format!("Failed to serialize agent system prompts: {e}"))?;
    bytes.push(b'\n');
    crate::core_config::write_bytes_atomically(&path, &bytes)
}

async fn persist_prompt_state_async() -> Result<(), String> {
    tokio::task::spawn_blocking(persist_prompt_state_sync).await
        .map_err(|e| format!("Failed to join agent system prompt persist task: {e}"))?
}

pub(crate) fn agent_effective_loopback_origin(client_id: &str, core_port: u16) -> String {
    if let Ok(origin) = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) { return origin; }
    let normalized = client_id.trim().to_ascii_lowercase();
    if let Ok(guard) = PROMPT_STATE.lock() {
        if let Some(&port) = guard.active_ports.get(&normalized).filter(|&&p| p > 0) {
            return format!("http://127.0.0.1:{port}");
        }
    }
    managed_core_loopback_origin(core_port)
}

fn finish_listener_transition(
    client_id: &str, pending: Option<RunningClientListener>, want_active: bool, succeeded: bool,
) -> Result<(), String> {
    if let Some(listener) = pending {
        if succeeded {
            if let Some(prev) = lock_prompt_listeners()?.insert(client_id.to_string(), listener) { prev.stop(); }
        } else {
            listener.stop();
        }
    } else if succeeded && !want_active {
        stop_client_proxy_listener(client_id);
    }
    Ok(())
}

pub(crate) fn restore_agent_prompt_proxies(app: crate::runtime::AppHandle) {
    crate::runtime::async_runtime::spawn(async move {
        let _op = PROMPT_PROXY_OP_LOCK.lock().await;
        if managed_core_tls_enabled() {
            let clients: Vec<String> = match PROMPT_STATE.lock() {
                Ok(g) => g.clients.iter().filter(|(_, c)| c.has_active_rules()).map(|(k, _)| k.clone()).collect(),
                Err(_) => SYSTEM_PROMPT_CLIENTS.iter().map(|&c| c.to_string()).collect(),
            };
            for client in clients {
                if let Err(e) = deactivate_prompt_overrides_for_tls(&app, &client, None).await {
                    eprintln!("Failed to disable system prompt proxy for {client}: {e}");
                }
            }
            return;
        }
        let targets: Vec<(String, u16)> = match PROMPT_STATE.lock() {
            Ok(g) => g.clients.iter().filter(|(_, c)| c.has_active_rules()).map(|(k, c)| (k.clone(), c.preferred_port(k))).collect(),
            Err(_) => return,
        };
        for (client, preferred) in targets {
            let res: Result<(), String> = async {
                let (port, pending) = acquire_or_spawn_listener(&client, preferred, Some(&app)).await?;
                finish_listener_transition(&client, pending, true, true)?;
                let port_changed = {
                    let mut guard = lock_prompt_state()?;
                    let entry = Arc::make_mut(guard.clients.entry(client.clone()).or_default());
                    let changed = entry.port != Some(port);
                    entry.port = Some(port);
                    if entry.has_active_rules() { guard.active_ports.insert(client.clone(), port); }
                    changed
                };
                if port_changed { persist_prompt_state_async().await?; }
                Ok(())
            }.await;
            if let Err(e) = res { eprintln!("Failed to restore system prompt proxy for {client}: {e}"); }
        }
    });
}

async fn deactivate_prompt_overrides_for_tls(
    app: &crate::runtime::AppHandle, client_id: &str, directories: Option<AgentConfigDirectories>,
) -> Result<(), String> {
    let gui_config = app.try_state::<GuiConfigState>().and_then(|s| s.snapshot().ok())
        .ok_or_else(|| "GUI configuration is unavailable".to_string())?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory".to_string())?;
    let proxy_port = PROMPT_STATE.lock().ok()
        .and_then(|g| g.active_ports.get(client_id).copied())
        .filter(|&p| p > 0)
        .unwrap_or_else(|| preferred_proxy_port(client_id));
    let (proxy_origin, kernel_origin) = (format!("http://127.0.0.1:{proxy_port}"), managed_core_loopback_origin(gui_config.port));
    // Always shut down the plaintext listener before propagating any config rewrite error.
    let rewrite_result = sync_origin_locked(client_id, &home, directories, &proxy_origin, &kernel_origin, false);
    let updated = lock_prompt_state().map(|mut guard| {
        let entry = Arc::make_mut(guard.clients.entry(client_id.to_string()).or_default());
        if supports_override_switch(client_id) { entry.overrides_enabled = Some(false); }
        else { entry.default_rule = None; entry.models.clear(); }
        guard.active_ports.remove(client_id);
    });
    let persisted = match updated { Ok(()) => persist_prompt_state_async().await, Err(e) => Err(e) };
    stop_client_proxy_listener(client_id);
    rewrite_result?;
    persisted
}

fn builtin_template_for_client(client_id: &str) -> &'static str {
    BUILTIN_TEMPLATES.iter().find_map(|&(id, t)| (id == client_id).then_some(t))
        .unwrap_or("You are a helpful AI coding assistant.")
}

fn extract_js_string_literal_after(haystack: &str, needle: &str) -> Option<String> {
    let mut chars = haystack[haystack.find(needle)? + needle.len()..].chars();
    let quote = chars.next().filter(|&q| q == '"' || q == '\'')?;
    let (mut out, mut escaped) = (String::new(), false);
    for ch in chars {
        if escaped {
            match ch {
                'n' => out.push('\n'), 'r' => out.push('\r'), 't' => out.push('\t'),
                '\\' | '"' | '\'' => out.push(ch),
                other => { out.push('\\'); out.push(other); }
            }
            escaped = false;
        } else if ch == '\\' { escaped = true; }
        else if ch == quote { return Some(out); }
        else { out.push(ch); if out.len() > 16_384 { return None; } }
    }
    None
}

fn try_extract_zcode_installed_prompt_at(exe: &Path, resources: &Path) -> Option<String> {
    let key = (exe.to_path_buf(), file_stamp(resources)?);
    if let Ok(guard) = ZCODE_PROMPT_CACHE.read() {
        if let Some((cached_key, cached_val)) = guard.as_ref() {
            if *cached_key == key { return cached_val.clone(); }
        }
    }
    let extracted = fs::read_to_string(resources).ok().and_then(|content| {
        let pos = content.find("\"You are ZCode, an interactive agent\"")?;
        let (mut start, mut end) = (pos.saturating_sub(256), (pos + 4096).min(content.len()));
        while start > 0 && !content.is_char_boundary(start) { start -= 1; }
        while end < content.len() && !content.is_char_boundary(end) { end += 1; }
        let slice = &content[start..end];
        let cli_prefix = extract_js_string_literal_after(slice, "sJa=").unwrap_or_else(|| "You are ZCode, an interactive agent".to_string());
        let identity = extract_js_string_literal_after(slice, "aJa=")?;
        let security = extract_js_string_literal_after(slice, "eWo=").unwrap_or_default();
        let mut assembled = format!("{cli_prefix}\n\n{identity}");
        if !security.is_empty() { assembled.push_str("\n\n"); assembled.push_str(&security); }
        assembled.push_str("\n\n");
        assembled.push_str(zcode_harness!());
        Some(assembled)
    });
    if let Ok(mut guard) = ZCODE_PROMPT_CACHE.write() { *guard = Some((key, extracted.clone())); }
    extracted
}

fn resolve_builtin_default_prompt(client_id: &str, home: &Path, observed: Option<&str>) -> (String, &'static str) {
    if let Some(obs) = observed.map(str::trim).filter(|s| !s.is_empty()) { return (obs.to_string(), "observed"); }
    if client_id == "zcode" {
        if let Some(installed) = find_zcode_desktop_executable(home).and_then(|exe| {
            try_extract_zcode_installed_prompt_at(&exe, &exe.parent()?.join("resources").join("glm").join("zcode.cjs"))
        }) {
            return (installed, "installed");
        }
    }
    (builtin_template_for_client(client_id).to_string(), "template")
}

pub(crate) fn zcode_model_system_prompts_for_editor(home: &Path) -> (String, BTreeMap<String, String>) {
    let cfg = PROMPT_STATE.lock().ok().and_then(|g| g.clients.get("zcode").cloned()).unwrap_or_default();
    let (builtin_default, _) = resolve_builtin_default_prompt("zcode", home, cfg.observed_default_prompt.as_deref());
    let effective_default = cfg.default_rule.as_ref().filter(|r| !r.prompt.trim().is_empty())
        .map(|r| r.prompt.clone()).unwrap_or(builtin_default);
    let overrides = cfg.models.iter().filter(|(_, r)| !r.prompt.trim().is_empty())
        .map(|(id, r)| (id.clone(), r.prompt.clone())).collect();
    (effective_default, overrides)
}

fn normalize_line_endings(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn record_observed_prompt(client_id: &str, observed: &str) {
    let normalized = normalize_line_endings(observed);
    let trimmed = normalized.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PROMPT_BYTES { return; }
    let changed = {
        let Ok(mut guard) = PROMPT_STATE.lock() else { return; };
        let entry = Arc::make_mut(guard.clients.entry(client_id.to_string()).or_default());
        if entry.observed_default_prompt.as_deref() == Some(trimmed) { false }
        else { entry.observed_default_prompt = Some(trimmed.to_string()); true }
    };
    if !changed { return; }
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(|| { let _ = persist_prompt_state_sync(); });
    } else {
        let _ = persist_prompt_state_sync();
    }
}

fn is_dynamic_context_text(text: &str) -> bool { DYNAMIC_CONTEXT_PREFIXES.iter().any(|p| text.trim_start().starts_with(p)) }
fn keeps_dynamic_context(rule: &AgentSystemPromptRule) -> bool { rule.mode != PromptRewriteMode::Replace || rule.preserve_dynamic_context }
fn is_utility_system_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    UTILITY_PROMPT_PREFIXES.iter().any(|p| trimmed.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)))
}
fn is_system_role(item: &Value) -> bool { matches!(item.get("role").and_then(Value::as_str), Some("system" | "developer")) }

fn split_inline_dynamic_tail(text: &str) -> (&str, Option<&str>) {
    for marker in INLINE_DYNAMIC_MARKERS {
        if let Some(idx) = text.find(marker).filter(|&i| i > 0) {
            return (&text[..idx], Some(&text[idx + if marker.starts_with("\n\n") { 2 } else { 1 }..]));
        }
    }
    (text, None)
}

// Extracts a block bounded by full-line opening and closing markers in LF-normalized text.
fn take_line_bounded_section(
    text: &str,
    start_line: &str,
    end_line: &str,
    stop_before_line: Option<&str>,
    match_last_end: bool,
    join_with_single_newline: bool,
) -> (String, Option<String>) {
    let mut line_spans: Vec<(usize, usize, &str)> = Vec::new();
    let mut offset = 0;
    for raw_line in text.split('\n') {
        let start = offset;
        let end = start + raw_line.len();
        line_spans.push((start, end, raw_line.trim()));
        offset = end + 1;
    }

    let search_limit = stop_before_line
        .and_then(|stop| {
            line_spans
                .iter()
                .position(|(_, _, trimmed)| *trimmed == stop)
        })
        .unwrap_or(line_spans.len());
    let slice = &line_spans[..search_limit];

    let Some(open_idx) = slice
        .iter()
        .position(|(_, _, trimmed)| *trimmed == start_line)
    else {
        return (text.to_string(), None);
    };
    let rel_close = if match_last_end {
        slice[open_idx + 1..]
            .iter()
            .rposition(|(_, _, trimmed)| *trimmed == end_line)
    } else {
        slice[open_idx + 1..]
            .iter()
            .position(|(_, _, trimmed)| *trimmed == end_line)
    };
    let Some(rel_close) = rel_close else {
        return (text.to_string(), None);
    };
    let close_idx = open_idx + 1 + rel_close;

    let byte_start = slice[open_idx].0;
    let byte_end = slice[close_idx].1;
    let extracted = text[byte_start..byte_end].trim().to_string();
    let before = text[..byte_start].trim_end_matches('\n');
    let after = text[byte_end..].trim_start_matches('\n');
    let joined = match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => after.to_string(),
        (false, true) => before.to_string(),
        (false, false) => {
            let sep = if join_with_single_newline {
                "\n"
            } else {
                "\n\n"
            };
            format!("{before}{sep}{after}")
        }
    };
    (joined, (!extracted.is_empty()).then_some(extracted))
}

// Splits StepCode's static operating contract from dynamic workspace instructions, skills, environment, and cwd.
fn split_stepcode_system_prompt(normalized: &str) -> Option<(String, Option<String>)> {
    let trimmed = normalized.trim_end_matches('\n');
    let last_line = trimmed.rsplit('\n').next().unwrap_or(trimmed).trim();
    let has_trailing_cwd = last_line.starts_with("Current working directory: ");
    let has_stepcode_markers = trimmed.contains("# StepCode operating contract")
        || trimmed
            .lines()
            .any(|line| line.trim() == "<project_context>")
        || has_trailing_cwd;
    if !has_stepcode_markers {
        return None;
    }

    let mut remaining = trimmed.to_string();
    let mut trailing_cwd: Option<String> = None;
    if has_trailing_cwd {
        trailing_cwd = Some(last_line.to_string());
        if let Some(idx) = remaining.rfind('\n') {
            remaining.truncate(idx);
        } else {
            remaining.clear();
        }
    }

    let mut dynamic_parts: Vec<String> = Vec::new();
    let (next, project_ctx) = take_line_bounded_section(
        &remaining,
        "<project_context>",
        "</project_context>",
        Some("# StepCode operating contract"),
        true,
        false,
    );
    remaining = next;
    if let Some(part) = project_ctx {
        dynamic_parts.push(part);
    }

    let (next, skills_ctx) = take_line_bounded_section(
        &remaining,
        "The following skills provide specialized instructions for specific tasks.",
        "</available_skills>",
        Some("# StepCode operating contract"),
        false,
        false,
    );
    remaining = next;
    if let Some(part) = skills_ctx {
        dynamic_parts.push(part);
    }

    let (next, env_ctx) =
        take_line_bounded_section(&remaining, "<env>", "</env>", None, false, true);
    remaining = next;
    if let Some(part) = env_ctx {
        dynamic_parts.push(part);
    }

    if let Some(cwd_line) = trailing_cwd.filter(|line| !line.is_empty()) {
        dynamic_parts.push(cwd_line);
    }

    let base = remaining.trim().to_string();
    let tail = (!dynamic_parts.is_empty()).then(|| dynamic_parts.join("\n\n"));
    Some((base, tail))
}

fn split_client_inline_dynamic(client_id: &str, text: &str) -> (String, Option<String>) {
    let normalized = normalize_line_endings(text);
    if client_id == "stepcode" {
        if let Some(split) = split_stepcode_system_prompt(&normalized) {
            return split;
        }
    }
    let (base, tail) = split_inline_dynamic_tail(&normalized);
    (base.to_string(), tail.map(str::to_string))
}

fn apply_rule_text(existing_base: &str, rule: &AgentSystemPromptRule) -> String {
    let custom = rule.prompt.trim();
    match rule.mode {
        PromptRewriteMode::Replace => custom.to_string(),
        PromptRewriteMode::Prepend if !existing_base.trim().is_empty() => format!("{custom}\n\n{}", existing_base.trim_start()),
        PromptRewriteMode::Append if !existing_base.trim().is_empty() => format!("{}\n\n{custom}", existing_base.trim_end()),
        PromptRewriteMode::Prepend | PromptRewriteMode::Append => custom.to_string(),
    }
}

fn extract_message_content_text(content: &Value) -> Cow<'_, str> {
    match content {
        Value::String(s) => Cow::Borrowed(s),
        Value::Array(parts) => Cow::Owned(parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")),
        _ => Cow::Borrowed(""),
    }
}

fn primary_system_text(root: &Map<String, Value>) -> Option<String> {
    if let Some(s) = root.get("instructions").and_then(Value::as_str) { return Some(s.to_string()); }
    if let Some(sys) = root.get("system") {
        return match sys {
            Value::String(t) => Some(t.clone()),
            Value::Array(items) => Some(items.iter().filter_map(|i| i.get("text").and_then(Value::as_str).or_else(|| i.as_str())).collect::<Vec<_>>().join("\n\n")),
            _ => None,
        };
    }
    ["messages", "input"].into_iter().find_map(|key| {
        let parts: Vec<_> = root.get(key)?.as_array()?.iter().take_while(|i| is_system_role(i))
            .map(|i| extract_message_content_text(i.get("content").unwrap_or(&Value::Null))).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    })
}

fn is_short_toolless_helper_call(client_id: &str, root: &Map<String, Value>) -> bool {
    if client_id == "claude-desktop" || root.get("tools").and_then(Value::as_array).is_some_and(|t| !t.is_empty()) {
        return false;
    }
    let small_limit = ["max_tokens", "max_completion_tokens", "max_output_tokens"]
        .into_iter().find_map(|k| root.get(k).and_then(Value::as_u64)).is_some_and(|l| l > 0 && l <= 256);
    if !small_limit { return false; }
    let Some(lower) = primary_system_text(root).map(|t| t.trim().to_ascii_lowercase()).filter(|s| !s.is_empty() && s.len() <= 2048) else {
        return false;
    };
    UTILITY_PROMPT_PREFIXES.iter().any(|p| lower.starts_with(p))
        || HELPER_PROMPT_PREFIXES.iter().any(|p| lower.starts_with(p))
        || HELPER_PROMPT_SUBSTRINGS.iter().any(|s| lower.contains(s))
}

fn rewrite_single_text(client_id: &str, existing: &str, rule: &AgentSystemPromptRule) -> Option<(String, Option<String>)> {
    if is_utility_system_prompt(existing) { return None; }
    let (base, tail) = split_client_inline_dynamic(client_id, existing);
    let mut rewritten = apply_rule_text(&base, rule);
    if keeps_dynamic_context(rule) {
        if let Some(tail) = tail { rewritten.push_str("\n\n"); rewritten.push_str(&tail); }
    }
    Some((rewritten, (!base.trim().is_empty()).then_some(base)))
}

fn split_system_blocks<'a>(
    client_id: &str,
    items: &'a [Value],
    extract_text: impl Fn(&'a Value) -> Cow<'a, str>,
    split_single_tail: bool,
    mut on_static: impl FnMut(&'a Value),
) -> Option<(String, Option<String>, Vec<Value>)> {
    let (mut static_parts, mut dynamic_items, mut inline_tail, mut saw_dynamic) = (Vec::new(), Vec::new(), None, false);
    for (idx, item) in items.iter().enumerate() {
        let text = extract_text(item);
        if idx == 0 && is_utility_system_prompt(&text) { return None; }
        if !saw_dynamic && idx >= 1 && is_dynamic_context_text(&text) { saw_dynamic = true; }
        if saw_dynamic {
            dynamic_items.push(item.clone());
        } else {
            on_static(item);
            if split_single_tail && idx == 0 && items.len() == 1 {
                let (base, tail) = split_client_inline_dynamic(client_id, &text);
                static_parts.push(base);
                inline_tail = tail;
            } else if !text.is_empty() {
                static_parts.push(text.into_owned());
            }
        }
    }
    Some((static_parts.join("\n\n"), inline_tail, dynamic_items))
}

fn rewrite_anthropic_messages_json(client_id: &str, rule: &AgentSystemPromptRule, root: &mut Map<String, Value>) -> Option<Option<String>> {
    let mut preserved_cc: Option<Value> = None;
    let (observed_base, dynamic_blocks, was_array) = match root.get("system") {
        Some(Value::String(s)) => {
            if is_utility_system_prompt(s) { return None; }
            let (base, tail) = split_client_inline_dynamic(client_id, s);
            (base, tail.map(|t| vec![json!({ "type": "text", "text": t })]).unwrap_or_default(), false)
        }
        Some(Value::Array(items)) => {
            let (base, _, dyn_items) = split_system_blocks(
                client_id,
                items,
                |i| Cow::Borrowed(i.get("text").and_then(Value::as_str).or_else(|| i.as_str()).unwrap_or("")),
                false,
                |i| if preserved_cc.is_none() {
                    preserved_cc = i.get("cache_control").or_else(|| i.get("cacheControl")).cloned();
                },
            )?;
            (base, dyn_items, true)
        }
        _ => (String::new(), Vec::new(), false),
    };
    let rewritten_base = apply_rule_text(&observed_base, rule);
    let keep_dynamic = keeps_dynamic_context(rule);
    if was_array || (keep_dynamic && !dynamic_blocks.is_empty()) {
        let mut base_block = Map::from_iter([
            ("type".to_string(), Value::String("text".to_string())),
            ("text".to_string(), Value::String(rewritten_base)),
        ]);
        // Only carry a cache breakpoint the client already declared.
        if let Some(cc) = preserved_cc { base_block.insert("cache_control".to_string(), cc); }
        let mut blocks = vec![Value::Object(base_block)];
        if keep_dynamic { blocks.extend(dynamic_blocks); }
        root.insert("system".to_string(), Value::Array(blocks));
    } else {
        root.insert("system".to_string(), Value::String(rewritten_base));
    }
    Some((!observed_base.trim().is_empty()).then_some(observed_base))
}

fn rewrite_openai_chat_json(client_id: &str, rule: &AgentSystemPromptRule, root: &mut Map<String, Value>) -> Option<Option<String>> {
    let messages = root.get_mut("messages")?.as_array_mut()?;
    let sys_count = messages.iter().take_while(|m| is_system_role(m)).count();
    let primary_role = messages.first().filter(|_| sys_count > 0)
        .and_then(|m| m.get("role").and_then(Value::as_str)).unwrap_or("system").to_string();
    let (observed_base, inline_tail, dynamic_items) = split_system_blocks(
        client_id,
        &messages[..sys_count],
        |m| extract_message_content_text(m.get("content").unwrap_or(&Value::Null)),
        true,
        |_| {},
    )?;
    let mut rewritten = apply_rule_text(&observed_base, rule);
    let keep_dynamic = keeps_dynamic_context(rule);
    if keep_dynamic { if let Some(tail) = inline_tail { rewritten.push_str("\n\n"); rewritten.push_str(&tail); } }
    let mut inserted = vec![json!({ "role": primary_role, "content": rewritten })];
    if keep_dynamic { inserted.extend(dynamic_items); }
    messages.splice(0..sys_count, inserted);
    Some((!observed_base.trim().is_empty()).then_some(observed_base))
}

fn rewrite_openai_responses_json(client_id: &str, rule: &AgentSystemPromptRule, root: &mut Map<String, Value>) -> Option<Option<String>> {
    if root.contains_key("instructions") || !root.contains_key("input") {
        let (rewritten, observed) = rewrite_single_text(client_id, root.get("instructions").and_then(Value::as_str).unwrap_or(""), rule)?;
        root.insert("instructions".to_string(), Value::String(rewritten));
        return Some(observed);
    }
    if let Some(first) = root.get_mut("input").and_then(Value::as_array_mut).and_then(|a| a.first_mut()).filter(|f| is_system_role(f)) {
        let existing = extract_message_content_text(first.get("content").unwrap_or(&Value::Null));
        let (rewritten, observed) = rewrite_single_text(client_id, &existing, rule)?;
        if let Some(obj) = first.as_object_mut() { obj.insert("content".to_string(), Value::String(rewritten)); }
        return Some(observed);
    }
    root.insert("instructions".to_string(), Value::String(rule.prompt.trim().to_string()));
    Some(None)
}

fn rewrite_gemini_json(client_id: &str, rule: &AgentSystemPromptRule, root: &mut Map<String, Value>) -> Option<Option<String>> {
    let key = if root.contains_key("system_instruction") { "system_instruction" } else { "systemInstruction" };
    let existing = root.get(key).and_then(|s| s.get("parts")).and_then(Value::as_array)
        .map(|parts| parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n\n"))
        .unwrap_or_default();
    let (rewritten, observed) = rewrite_single_text(client_id, &existing, rule)?;
    root.insert(key.to_string(), json!({ "parts": [{ "text": rewritten }] }));
    Some(observed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InferenceWireKind { AnthropicMessages, OpenAiChatCompletions, OpenAiResponses, GeminiGenerateContent }

fn detect_inference_wire_kind(path: &str) -> Option<InferenceWireKind> {
    let clean = path.trim_end_matches('/');
    if clean.ends_with("/v1/messages") || clean == "/messages" { Some(InferenceWireKind::AnthropicMessages) }
    else if clean.ends_with("/v1/chat/completions") || clean.ends_with("/chat/completions") { Some(InferenceWireKind::OpenAiChatCompletions) }
    else if clean.ends_with("/v1/responses") || clean == "/responses" { Some(InferenceWireKind::OpenAiResponses) }
    else if clean.contains(":generateContent") || clean.contains(":streamGenerateContent") { Some(InferenceWireKind::GeminiGenerateContent) }
    else { None }
}

fn rewrite_inference_body_with_config(
    client_id: &str, kind: InferenceWireKind, path: &str, cfg: &SavedClientPromptConfig, body: &[u8],
) -> Option<(Vec<u8>, Option<String>)> {
    let mut value: Value = serde_json::from_slice(body).ok()?;
    let root = value.as_object_mut()?;
    if kind != InferenceWireKind::GeminiGenerateContent && is_short_toolless_helper_call(client_id, root) { return None; }
    let model = root.get("model").and_then(Value::as_str).or_else(|| {
        (kind == InferenceWireKind::GeminiGenerateContent)
            .then(|| Some(path.split_once("/models/")?.1.split([':', '/']).next()?.trim()))
            .flatten().filter(|m| !m.is_empty())
    });
    let rule = cfg.resolve_rule(model)?;
    let observed = match kind {
        InferenceWireKind::AnthropicMessages => rewrite_anthropic_messages_json(client_id, rule, root),
        InferenceWireKind::OpenAiChatCompletions => rewrite_openai_chat_json(client_id, rule, root),
        InferenceWireKind::OpenAiResponses => rewrite_openai_responses_json(client_id, rule, root),
        InferenceWireKind::GeminiGenerateContent => rewrite_gemini_json(client_id, rule, root),
    }?;
    Some((serde_json::to_vec(&value).ok()?, observed))
}

fn build_upstream_client(tls_enabled: bool, cert_path: Option<&Path>) -> UpstreamClient {
    let mut roots = rustls::RootCertStore::empty();
    if tls_enabled {
        if let Some(file) = cert_path.and_then(|p| File::open(p).ok()) {
            for cert in rustls_pemfile::certs(&mut BufReader::new(file)).flatten() { let _ = roots.add(cert); }
        }
    }
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls_cfg = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let mut http = HttpConnector::new();
    http.set_nodelay(true);
    http.enforce_http(false);
    let connector = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls_cfg).https_or_http().enable_http1().wrap_connector(http);
    Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(90)).pool_max_idle_per_host(64).build(connector)
}

fn resolve_upstream_core_target_with_meta(
    gui_port: Option<u16>, install_dir: Option<&Path>, meta: Option<Arc<CoreConfigMeta>>,
) -> Result<Arc<UpstreamTarget>, String> {
    let config_port = meta.as_deref().map(|m| m.port).filter(|&p| p > 0);
    let tls = meta.as_deref().and_then(|m| m.tls_result.as_ref().ok()).filter(|t| t.enabled);
    let tls_enabled = tls.is_some();
    let cert_path = tls.map(|t| t.cert.as_str()).filter(|c| !c.is_empty()).and_then(|c| install_dir.map(|d| d.join(c)));
    let key: UpstreamTargetKey = (gui_port.or(config_port).unwrap_or(8317), tls_enabled, cert_path.as_deref().and_then(file_stamp));
    if let Ok(guard) = UPSTREAM_TARGET_CACHE.read() {
        if let Some((cached_key, target)) = guard.as_ref() {
            if *cached_key == key { return Ok(Arc::clone(target)); }
        }
    }
    let target = Arc::new(UpstreamTarget {
        client: build_upstream_client(tls_enabled, cert_path.as_deref()),
        tls_enabled,
        port: key.0,
    });
    if let Ok(mut guard) = UPSTREAM_TARGET_CACHE.write() { *guard = Some((key, Arc::clone(&target))); }
    Ok(target)
}

fn resolve_upstream_core_target(app: Option<&crate::runtime::AppHandle>) -> Result<Arc<UpstreamTarget>, String> {
    let gui_port = app.and_then(|h| h.try_state::<GuiConfigState>())
        .and_then(|s| s.snapshot().ok()).map(|cfg| cfg.port).filter(|&p| p > 0);
    let install_dir = crate::core_runtime::core_install_dir().ok();
    let meta = install_dir.as_ref()
        .filter(|dir| dir.join(crate::CORE_CONFIG_FILE).is_file())
        .and_then(|_| cached_core_config_meta().ok());
    resolve_upstream_core_target_with_meta(gui_port, install_dir.as_deref(), meta)
}

fn prepare_proxy_request_headers(
    original: &hyper::HeaderMap,
    target_port: u16,
    body_rewritten: bool,
    buffered_len: Option<usize>,
) -> hyper::HeaderMap {
    let conn_tokens: Vec<String> = original
        .get_all(hyper::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let mut out = hyper::HeaderMap::with_capacity(original.len() + 2);
    for (name, value) in original.iter() {
        let s = name.as_str();
        if matches!(
            s,
            "host"
                | "connection"
                | "keep-alive"
                | "expect"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        ) || s.starts_with("proxy-")
            || conn_tokens.iter().any(|t| t == s)
            || (buffered_len.is_some() && s == "content-length")
            || (body_rewritten && s == "content-encoding")
        {
            continue;
        }
        out.append(name.clone(), value.clone());
    }
    if let Ok(v) = hyper::header::HeaderValue::from_str(&format!("127.0.0.1:{target_port}")) {
        out.insert(HOST, v);
    }
    if let Some(v) =
        buffered_len.and_then(|l| hyper::header::HeaderValue::from_str(&l.to_string()).ok())
    {
        out.insert(CONTENT_LENGTH, v);
    }
    out
}

fn prepare_response_headers(headers: &hyper::HeaderMap) -> hyper::HeaderMap {
    let conn_tokens: Vec<String> = headers.get_all(hyper::header::CONNECTION).iter()
        .filter_map(|v| v.to_str().ok()).flat_map(|s| s.split(','))
        .map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    let mut out = hyper::HeaderMap::with_capacity(headers.len());
    for (name, value) in headers.iter() {
        let s = name.as_str();
        if matches!(s, "connection" | "keep-alive" | "te" | "trailer" | "transfer-encoding" | "upgrade")
            || s.starts_with("proxy-") || conn_tokens.iter().any(|t| t == s) { continue; }
        out.append(name.clone(), value.clone());
    }
    out
}

fn maybe_gunzip<'a>(bytes: &'a [u8], headers: &hyper::HeaderMap) -> Option<Cow<'a, [u8]>> {
    if !headers.get(CONTENT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|e| e.trim().eq_ignore_ascii_case("gzip")) {
        return Some(Cow::Borrowed(bytes));
    }
    let mut decoded = Vec::new();
    GzDecoder::new(bytes).take((MAX_REWRITE_BODY_BYTES + 1) as u64).read_to_end(&mut decoded).ok()?;
    (decoded.len() <= MAX_REWRITE_BODY_BYTES).then_some(Cow::Owned(decoded))
}

fn plain_error_response(status: StatusCode, message: &str) -> Response<BoxBody<Bytes, hyper::Error>> {
    Response::builder().status(status).header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(message.to_string())).map_err(|e| match e {}).boxed()).unwrap()
}

async fn handle_prompt_proxy_request(
    client_id: String, req: Request<Incoming>, upstream_override: Option<u16>, app: Option<crate::runtime::AppHandle>,
) -> Result<Response<BoxBody<Bytes, hyper::Error>>, Infallible> {
    let upstream = match resolve_upstream_core_target(app.as_ref()) {
        Ok(target) => target,
        Err(error) => return Ok(plain_error_response(StatusCode::BAD_GATEWAY, &format!("Prompt proxy failed to resolve kernel target: {error}"))),
    };
    forward_prompt_proxy_request(&client_id, req, upstream_override, &upstream).await
}

async fn forward_prompt_proxy_request(
    client_id: &str, req: Request<Incoming>, upstream_override: Option<u16>, upstream: &UpstreamTarget,
) -> Result<Response<BoxBody<Bytes, hyper::Error>>, Infallible> {
    let target_port = upstream_override.unwrap_or(upstream.port);
    let scheme = if upstream.tls_enabled && upstream_override.is_none() { "https" } else { "http" };
    let (parts, incoming_body) = req.into_parts();
    let path = parts.uri.path();
    let pq = parts.uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let sep = if pq.starts_with('/') { "" } else { "/" };
    let Ok(target_uri) = format!("{scheme}://127.0.0.1:{target_port}{sep}{pq}").parse::<hyper::Uri>() else {
        return Ok(plain_error_response(StatusCode::BAD_REQUEST, "Invalid request URI"));
    };

    let active_rewrite = (parts.method == Method::POST
        && parts.headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok())
            .is_none_or(|ct| ct.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"json"))))
        .then(|| {
            let kind = detect_inference_wire_kind(path)?;
            let cfg = PROMPT_STATE.lock().ok()?.clients.get(client_id).cloned().filter(|c| c.has_active_rules())?;
            Some((kind, cfg))
        }).flatten();

    let (outbound_body, body_rewritten, buffered_len) = if let Some((kind, cfg)) = active_rewrite {
        let Ok(collected) = Limited::new(incoming_body, MAX_REWRITE_BODY_BYTES).collect().await else {
            return Ok(plain_error_response(StatusCode::PAYLOAD_TOO_LARGE, "Request payload exceeds 32 MiB prompt proxy limit"));
        };
        let raw = collected.to_bytes();
        let rewritten = maybe_gunzip(&raw, &parts.headers).and_then(|plain| {
            rewrite_inference_body_with_config(client_id, kind, path, &cfg, &plain).map(|(body, obs)| {
                if let Some(obs) = obs.filter(|o| cfg.observed_default_prompt.as_deref() != Some(o.trim())) {
                    record_observed_prompt(client_id, &obs);
                }
                body
            })
        });
        match rewritten {
            Some(bytes) => {
                let len = bytes.len();
                (Full::new(Bytes::from(bytes)).map_err(|e| match e {}).boxed(), true, Some(len))
            }
            None => {
                let len = raw.len();
                (Full::new(raw).map_err(|e| match e {}).boxed(), false, Some(len))
            }
        }
    } else {
        (incoming_body.boxed(), false, None)
    };

    let mut builder = Request::builder().method(parts.method).uri(target_uri);
    if let Some(h) = builder.headers_mut() {
        *h = prepare_proxy_request_headers(&parts.headers, target_port, body_rewritten, buffered_len);
    }
    let Ok(forwarded_req) = builder.body(outbound_body) else {
        return Ok(plain_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to construct forwarded request"));
    };
    match upstream.client.request(forwarded_req).await {
        Ok(resp) => {
            let (resp_parts, resp_body) = resp.into_parts();
            let mut rb = Response::builder().status(resp_parts.status);
            if let Some(h) = rb.headers_mut() { *h = prepare_response_headers(&resp_parts.headers); }
            Ok(rb.body(resp_body.boxed()).unwrap())
        }
        Err(error) => Ok(plain_error_response(StatusCode::BAD_GATEWAY, &format!("Upstream CPA kernel connection failed: {error}"))),
    }
}

async fn spawn_listener_for_client(
    client_id: &str, preferred_port: u16, upstream_override: Option<u16>, app: Option<crate::runtime::AppHandle>,
) -> Result<(u16, RunningClientListener), String> {
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", preferred_port)).await {
        Ok(bound) => bound,
        Err(_) if preferred_port != 0 => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await
            .map_err(|e| format!("Failed to bind local prompt proxy listener: {e}"))?,
        Err(e) => return Err(format!("Failed to bind local prompt proxy listener: {e}")),
    };
    let bound_port = listener.local_addr().map_err(|e| format!("Failed to inspect local prompt proxy port: {e}"))?.port();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let client_owned = client_id.to_string();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { tokio::time::sleep(Duration::from_millis(50)).await; continue; };
                    let _ = stream.set_nodelay(true);
                    let (cid, app_clone) = (client_owned.clone(), app.clone());
                    tokio::spawn(async move {
                        let service = hyper::service::service_fn(move |req| {
                            handle_prompt_proxy_request(cid.clone(), req, upstream_override, app_clone.clone())
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .preserve_header_case(true).title_case_headers(true)
                            .serve_connection(TokioIo::new(stream), service).await;
                    });
                }
            }
        }
    });
    Ok((bound_port, RunningClientListener { port: bound_port, shutdown_tx: Some(shutdown_tx), task }))
}

async fn acquire_or_spawn_listener(
    client_id: &str, preferred_port: u16, app: Option<&crate::runtime::AppHandle>,
) -> Result<(u16, Option<RunningClientListener>), String> {
    let existing = {
        let mut listeners = lock_prompt_listeners()?;
        if let Some(port) = listeners.get(client_id).filter(|l| l.is_alive()).map(|l| l.port) { Some(port) }
        else { if let Some(dead) = listeners.remove(client_id) { dead.stop(); } None }
    };
    match existing {
        Some(port) => Ok((port, None)),
        None => {
            let (port, listener) = spawn_listener_for_client(client_id, preferred_port, None, app.cloned()).await?;
            Ok((port, Some(listener)))
        }
    }
}

fn stop_client_proxy_listener(client_id: &str) {
    if let Ok(mut listeners) = PROMPT_LISTENERS.lock() {
        if let Some(running) = listeners.remove(client_id) { running.stop(); }
    }
    if let Ok(mut guard) = PROMPT_STATE.lock() { guard.active_ports.remove(client_id); }
}

fn replace_exact_or_v1_url(current: &str, old_origin: &str, new_origin: &str) -> Option<String> {
    let trimmed = current.trim().trim_end_matches('/');
    let (old_clean, new_clean) = (old_origin.trim_end_matches('/'), new_origin.trim_end_matches('/'));
    ["", "/v1", "/v1/chat/completions"].into_iter()
        .find(|&suffix| trimmed.strip_prefix(old_clean) == Some(suffix))
        .map(|suffix| format!("{new_clean}{suffix}"))
}

enum OriginSyncStrategy {
    JsonPath { file_idx: usize, json5: bool, path: &'static [&'static str] },
    ZCode,
    VscodeCopilot,
    WorkBuddy,
    StepCode,
    Text { fallback_bare_origin: bool },
}

fn origin_sync_strategy(client: AgentClient) -> Option<OriginSyncStrategy> {
    use OriginSyncStrategy::*;
    Some(match client {
        AgentClient::ClaudeCode => JsonPath { file_idx: 0, json5: false, path: &["env", "ANTHROPIC_BASE_URL"] },
        AgentClient::ClaudeDesktop => JsonPath { file_idx: 2, json5: false, path: &["inferenceGatewayBaseUrl"] },
        AgentClient::OpenCode => JsonPath { file_idx: 0, json5: true, path: &["provider", MANAGED_AGENT_PROVIDER_ID, "options", "baseURL"] },
        AgentClient::OpenClaw => JsonPath { file_idx: 0, json5: true, path: &["models", "providers", MANAGED_AGENT_PROVIDER_ID, "baseUrl"] },
        AgentClient::AntigravityCli => JsonPath { file_idx: 1, json5: false, path: &["baseUrl"] },
        AgentClient::CopilotCli => JsonPath { file_idx: 0, json5: false, path: &["baseUrl"] },
        AgentClient::ZCode => ZCode,
        AgentClient::VscodeCopilot => VscodeCopilot,
        AgentClient::WorkBuddy => WorkBuddy,
        AgentClient::StepCode => StepCode,
        AgentClient::Hermes | AgentClient::DeepSeekHarness | AgentClient::Omp => Text { fallback_bare_origin: true },
        AgentClient::KimiCode | AgentClient::GrokBuild => Text { fallback_bare_origin: false },
        AgentClient::Codex => return None,
    })
}

fn update_json_file(
    slot: &mut (PathBuf, Option<Vec<u8>>), json5: bool, mutate: impl FnOnce(&mut Value) -> bool,
) -> Result<bool, String> {
    let Some(bytes) = slot.1.as_deref() else { return Ok(false); };
    let parsed = if json5 { std::str::from_utf8(bytes).ok().and_then(|t| parse_json_or_json5(t).ok()) }
    else { serde_json::from_slice::<Value>(bytes).ok() };
    let Some(mut root) = parsed else { return Ok(false); };
    if !mutate(&mut root) { return Ok(false); }
    let mut out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    out.push('\n');
    slot.1 = Some(out.into_bytes());
    Ok(true)
}

fn replace_json_url_at(root: &mut Value, path: &[&str], old_origin: &str, new_origin: &str) -> bool {
    let Some(slot) = path.iter().try_fold(root, |cur, seg| cur.get_mut(*seg)) else { return false; };
    let Some(next) = slot.as_str().and_then(|cur| replace_exact_or_v1_url(cur, old_origin, new_origin)) else { return false; };
    *slot = Value::String(next);
    true
}

fn apply_origin_sync_strategy(
    strategy: OriginSyncStrategy, after: &mut [(PathBuf, Option<Vec<u8>>)], old_origin: &str, new_origin: &str,
) -> Result<bool, String> {
    let (old_clean, new_clean) = (old_origin.trim_end_matches('/'), new_origin.trim_end_matches('/'));
    if let OriginSyncStrategy::Text { fallback_bare_origin } = strategy {
        let Some(slot) = after.first_mut() else { return Ok(false); };
        let Some(text) = slot.1.as_deref().and_then(|b| std::str::from_utf8(b).ok()) else { return Ok(false); };
        let (old_v1, new_v1) = (format!("{old_clean}/v1"), format!("{new_clean}/v1"));
        let replaced = if text.contains(&old_v1) { text.replace(&old_v1, &new_v1) }
        else if fallback_bare_origin && text.contains(old_origin) { text.replace(old_origin, new_origin) }
        else { return Ok(false); };
        if replaced == text { return Ok(false); }
        slot.1 = Some(replaced.into_bytes());
        return Ok(true);
    }
    if let OriginSyncStrategy::StepCode = strategy {
        let Some(slot) = after.get_mut(1) else { return Ok(false); };
        let Some(text) = slot.1.as_deref().and_then(|b| std::str::from_utf8(b).ok()) else { return Ok(false); };
        if let Ok(Some(rendered)) = sync_stepcode_managed_origin(text, old_origin, new_origin) {
            slot.1 = Some(rendered.into_bytes());
            return Ok(true);
        }
        return Ok(false);
    }
    let (file_idx, json5) = match strategy {
        OriginSyncStrategy::JsonPath { file_idx, json5, .. } => (file_idx, json5),
        _ => (0, false),
    };
    let Some(slot) = after.get_mut(file_idx) else { return Ok(false); };
    update_json_file(slot, json5, |root| match strategy {
        OriginSyncStrategy::JsonPath { path, .. } => replace_json_url_at(root, path, old_origin, new_origin),
        OriginSyncStrategy::ZCode => root.pointer_mut("/config/providerConfigRules/providerRules")
            .and_then(Value::as_array_mut).into_iter().flatten()
            .filter(|r| r.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
            .fold(false, |acc, rule| {
                let matches = rule.pointer("/config/api/baseUrl").and_then(Value::as_str)
                    .map(|c| c.trim().trim_end_matches('/'))
                    .is_some_and(|t| t == old_clean || t.strip_prefix(old_clean) == Some("/v1"));
                if matches { rule["config"]["api"]["baseUrl"] = Value::String(format!("{new_clean}/v1")); true } else { acc }
            }),
        OriginSyncStrategy::VscodeCopilot => {
            let (old_v1, new_v1) = (format!("{old_clean}/v1/"), format!("{new_clean}/v1/"));
            root.as_array_mut().into_iter().flatten()
                .filter(|g| g.get("vendor").and_then(Value::as_str) == Some("customendpoint")
                    && g.get("name").and_then(Value::as_str) == Some("CPA (EasyCLIProxyAPI)"))
                .flat_map(|g| g.get_mut("models").and_then(Value::as_array_mut).into_iter().flatten())
                .fold(false, |acc, m| match m.get("url").and_then(Value::as_str).and_then(|u| u.strip_prefix(&old_v1)) {
                    Some(suffix) => { m["url"] = Value::String(format!("{new_v1}{suffix}")); true }
                    None => acc,
                })
        }
        OriginSyncStrategy::WorkBuddy => {
            let arr = if root.is_array() { root.as_array_mut() } else { root.get_mut("models").and_then(Value::as_array_mut) };
            arr.into_iter().flatten().filter(|e| workbuddy_managed_model(e))
                .fold(false, |acc, e| acc | replace_json_url_at(e, &["url"], old_origin, new_origin))
        }
        OriginSyncStrategy::Text { .. } | OriginSyncStrategy::StepCode => unreachable!(),
    })
}

fn sync_configured_agent_origin(client_id: &str, home: &Path, old_origin: &str, new_origin: &str) -> Result<bool, String> {
    if old_origin == new_origin { return Ok(false); }
    let (record_paths, strategy) = if client_id == PI_AGENT_ID {
        let paths = config_paths(PI_AGENT_ID, home)?;
        if !paths[0].is_file() { return Ok(false); }
        (paths, OriginSyncStrategy::JsonPath { file_idx: 0, json5: false, path: &["baseUrl"] })
    } else {
        let parsed = AgentClient::parse(client_id)?;
        if !parsed.supported_platform() || !agent_has_managed_marker(parsed, &agent_config_paths(parsed, home)).unwrap_or(false) {
            return Ok(false);
        }
        let Some(strategy) = origin_sync_strategy(parsed) else { return Ok(false); };
        (config_paths(client_id, home)?, strategy)
    };
    let before = config_images(&record_paths)?;
    let mut after = before.clone();
    if !apply_origin_sync_strategy(strategy, &mut after, old_origin, new_origin)? { return Ok(false); }
    commit_config(client_id, &record_paths, &before, &after, "update", None)?;
    Ok(true)
}

/// Unified transactional prompt save & proxy lifecycle controller (caller holds `PROMPT_PROXY_OP_LOCK`).
async fn apply_client_prompt_config(
    app: &crate::runtime::AppHandle, client_id: &str, home: &Path,
    directories: Option<AgentConfigDirectories>, core_port: u16, mut next: SavedClientPromptConfig,
) -> Result<(), String> {
    {
        let mut guard = lock_prompt_state()?;
        if guard.storage_path.is_none() { guard.storage_path = Some(agent_system_prompts_path(app)?); }
    }
    let old_origin = agent_effective_loopback_origin(client_id, core_port);
    let (new_port, pending_listener) = if next.has_active_rules() {
        let (port, pending) = acquire_or_spawn_listener(client_id, next.preferred_port(client_id), Some(app)).await?;
        (Some(port), pending)
    } else { (None, None) };
    if let Some(port) = new_port { next.port = Some(port); }
    let new_origin = new_port.map(|p| format!("http://127.0.0.1:{p}"))
        .unwrap_or_else(|| managed_core_loopback_origin(core_port));

    let apply_result: Result<(), String> = async {
        let moved = sync_origin_locked(client_id, home, directories.clone(), &old_origin, &new_origin, new_port.is_some())?;
        let (prev_cfg, prev_port) = {
            let mut guard = lock_prompt_state()?;
            if let Some(cur) = guard.clients.get(client_id) { next.observed_default_prompt = cur.observed_default_prompt.clone(); }
            let prev_cfg = guard.clients.insert(client_id.to_string(), Arc::new(next));
            let prev_port = match new_port {
                Some(p) => guard.active_ports.insert(client_id.to_string(), p),
                None => guard.active_ports.remove(client_id),
            };
            (prev_cfg, prev_port)
        };
        if let Err(error) = persist_prompt_state_async().await {
            if let Ok(mut guard) = lock_prompt_state() {
                if let Some(p) = prev_cfg { guard.clients.insert(client_id.to_string(), p); } else { guard.clients.remove(client_id); }
                if let Some(p) = prev_port { guard.active_ports.insert(client_id.to_string(), p); } else { guard.active_ports.remove(client_id); }
            }
            if moved {
                sync_origin_locked(client_id, home, directories, &new_origin, &old_origin, false)
                    .map_err(|rb| format!("{error}; failed to restore previous agent route: {rb}"))?;
            }
            return Err(error);
        }
        Ok(())
    }.await;

    finish_listener_transition(client_id, pending_listener, new_port.is_some(), apply_result.is_ok())?;
    apply_result
}

pub(crate) async fn sync_zcode_catalog_model_prompts(
    app: &crate::runtime::AppHandle, home: &Path, core_port: u16, model_prompts: Vec<(String, Option<String>)>,
) -> Result<(), String> {
    let _op = PROMPT_PROXY_OP_LOCK.lock().await;
    let (effective_default, _) = zcode_model_system_prompts_for_editor(home);
    if model_prompts.iter().any(|(_, p)| p.as_deref().is_some_and(|s| !s.trim().is_empty())) && managed_core_tls_enabled() {
        return Err(TLS_LOOPBACK_UNSUPPORTED.to_string());
    }
    let mut next = lock_prompt_state()?.clients.get("zcode").map(|c| (**c).clone()).unwrap_or_default();
    for (model_id, maybe_prompt) in model_prompts {
        let model_id = validate_model_id(&model_id)?;
        match maybe_prompt {
            Some(prompt) => {
                let normalized = validate_prompt_text(&prompt)?;
                if normalized.trim() == effective_default.trim() { next.models.remove(&model_id); }
                else {
                    let prev = next.models.get(&model_id);
                    next.models.insert(model_id, AgentSystemPromptRule {
                        prompt: normalized,
                        mode: prev.map(|r| r.mode).unwrap_or(PromptRewriteMode::Replace),
                        preserve_dynamic_context: prev.map(|r| r.preserve_dynamic_context).unwrap_or(true),
                    });
                }
            }
            None => { next.models.remove(&model_id); }
        }
    }
    if next.has_active_rules() && managed_core_tls_enabled() { return Err(TLS_LOOPBACK_UNSUPPORTED.to_string()); }
    apply_client_prompt_config(app, "zcode", home, None, core_port, next).await
}

async fn load_editor_snapshot(
    client_id: &str, home: &Path, gui_config: &crate::GuiConfigFile, directories: AgentConfigDirectories,
) -> Result<AgentSystemPromptEditorSnapshot, String> {
    let available = if client_id == PI_AGENT_ID {
        fetch_agent_models(gui_config.port, effective_agent_api_key(gui_config)).await.unwrap_or_default()
    } else if let Ok(parsed) = AgentClient::parse(client_id) {
        fetch_prepared_agent_models(parsed, gui_config).await.map(|p| p.models).unwrap_or_default()
    } else { Vec::new() };
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || build_editor_snapshot(client_id, home, &available))
}

fn build_editor_snapshot(
    client_id: &str, home: &Path, available_models: &[AgentModelOption],
) -> Result<AgentSystemPromptEditorSnapshot, String> {
    let (cfg, active_port) = {
        let guard = lock_prompt_state()?;
        (guard.clients.get(client_id).cloned().unwrap_or_default(), guard.active_ports.get(client_id).copied())
    };
    let (builtin_default_prompt, default_source) =
        resolve_builtin_default_prompt(client_id, home, cfg.observed_default_prompt.as_deref());
    let (default_customized, default_prompt, default_mode, default_preserve_dynamic_context) =
        match cfg.default_rule.as_ref().filter(|r| !r.prompt.trim().is_empty()) {
            Some(r) => (true, r.prompt.clone(), r.mode, r.preserve_dynamic_context),
            None => (false, builtin_default_prompt.clone(), PromptRewriteMode::Replace, true),
        };
    let zcode_catalog = (client_id == "zcode").then(|| zcode_editor_snapshot(home, available_models).ok()).flatten();
    let base_ids: Vec<&str> = match &zcode_catalog {
        Some(catalog) => catalog.models.iter().map(|m| m.id.as_str()).collect(),
        None => available_models.iter().map(|m| m.name.as_str()).collect(),
    };
    let saved_ids = cfg.models.iter().filter(|(_, r)| !r.prompt.trim().is_empty()).map(|(id, _)| id.as_str());
    let (mut seen, mut models) = (HashSet::new(), Vec::new());
    for id in base_ids.into_iter().chain(saved_ids) {
        if !seen.insert(id.to_string()) { continue; }
        let rule = cfg.models.get(id).filter(|r| !r.prompt.trim().is_empty());
        models.push(AgentSystemPromptEditorModel {
            id: id.to_string(),
            customized: rule.is_some(),
            prompt: rule.map(|r| r.prompt.clone()).unwrap_or_else(|| default_prompt.clone()),
            default_prompt: default_prompt.clone(),
            mode: rule.map(|r| r.mode).unwrap_or(PromptRewriteMode::Replace),
            preserve_dynamic_context: rule.map(|r| r.preserve_dynamic_context).unwrap_or(true),
        });
    }
    Ok(AgentSystemPromptEditorSnapshot {
        client: client_id.to_string(), default_prompt, builtin_default_prompt,
        default_source: default_source.to_string(), default_customized, default_mode,
        default_preserve_dynamic_context, overrides_enabled: cfg.overrides_enabled,
        proxy_active: active_port.is_some(), proxy_port: active_port,
        core_tls_enabled: managed_core_tls_enabled(), models,
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_system_prompt_editor(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    client: String,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentSystemPromptEditorSnapshot, String> {
    let client_id = normalize_prompt_client_id(&client)?;
    let directories = validate_agent_config_directories(config_directories)?;
    let gui_config = gui_config_state.snapshot()?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory".to_string())?;
    load_editor_snapshot(client_id, &home, &gui_config, directories).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_agent_system_prompt_editor(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    status_cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    request: AgentSystemPromptEditorSaveRequest,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentSystemPromptEditorSnapshot, String> {
    let client_id = normalize_prompt_client_id(&request.client)?;
    let directories = validate_agent_config_directories(config_directories)?;
    let gui_config = gui_config_state.snapshot()?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory".to_string())?;

    let validated_default = request.default_customized
        .then(|| validate_rule(&request.default_prompt, request.default_mode, request.default_preserve_dynamic_context))
        .transpose()?;
    let mut validated_models = BTreeMap::new();
    for item in request.models.iter().filter(|m| m.customized) {
        let id = validate_model_id(&item.id)?;
        if validated_models.contains_key(&id) { return Err(format!("Duplicate model system prompt rule: {id}")); }
        validated_models.insert(id, validate_rule(&item.prompt, item.mode, item.preserve_dynamic_context)?);
    }

    let _op = PROMPT_PROXY_OP_LOCK.lock().await;
    let previous = lock_prompt_state()?.clients.get(client_id).map(|c| (**c).clone()).unwrap_or_default();
    let previously_active = previous.has_active_rules();
    let next = SavedClientPromptConfig {
        default_rule: validated_default,
        models: validated_models,
        overrides_enabled: supports_override_switch(client_id)
            .then(|| request.overrides_enabled.or(previous.overrides_enabled)).flatten(),
        ..previous
    };
    if managed_core_tls_enabled() {
        if previously_active && (next.has_active_rules() || !supports_override_switch(client_id)) {
            deactivate_prompt_overrides_for_tls(&app, client_id, Some(directories.clone())).await?;
        }
        if next.has_active_rules() { return Err(TLS_LOOPBACK_UNSUPPORTED.to_string()); }
        if !supports_override_switch(client_id) {
            return load_editor_snapshot(client_id, &home, &gui_config, directories).await;
        }
    }
    apply_client_prompt_config(&app, client_id, &home, Some(directories.clone()), gui_config.port, next).await?;
    let _ = status_cache.clear();
    load_editor_snapshot(client_id, &home, &gui_config, directories).await
}

#[cfg(test)]
mod tests;
