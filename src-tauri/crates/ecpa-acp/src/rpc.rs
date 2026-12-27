use super::{read_bounded_line, LineRead};
use serde_json::{json, Value};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc};
use std::time::{Duration, Instant};

pub(super) const PROMPT_TIMEOUT: Duration = Duration::from_secs(600);

fn request_timeout(method: &str) -> Duration {
    match method {
        "authenticate" => Duration::from_secs(300),
        "session/prompt" => PROMPT_TIMEOUT,
        _ => Duration::from_secs(30),
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Rejection {
    InvalidRequest,
    Authentication,
    Permission,
    AccountRestricted,
    Quota,
    Overloaded,
    Timeout,
    Unknown,
}

#[derive(Debug)]
pub(super) enum RpcFailure {
    Local(String),
    Remote { kind: Rejection, message: String },
}

impl From<String> for RpcFailure { fn from(e: String) -> Self { Self::Local(e) } }
impl From<&str> for RpcFailure { fn from(e: &str) -> Self { Self::Local(e.into()) } }

impl RpcFailure {
    fn remote(error: &Value) -> Self {
        let data = &error["data"];
        let message = error["message"].as_str().unwrap_or("ACP request failed");
        let status = data["status"].as_str().or_else(|| data["error"]["status"].as_str());
        const RESTRICTION: &str = "This service has been disabled in this account for violation of Terms of Service.";
        let restricted = matches!(status, None | Some("PERMISSION_DENIED"))
            && [Some(message), data["message"].as_str(), data["error"]["message"].as_str()]
                .into_iter()
                .flatten()
                .any(|t| t.contains(RESTRICTION));
        let kind = match status {
            _ if restricted => Rejection::AccountRestricted,
            Some("INVALID_ARGUMENT") => Rejection::InvalidRequest,
            Some("UNAUTHENTICATED") => Rejection::Authentication,
            Some("PERMISSION_DENIED") => Rejection::Permission,
            Some("RESOURCE_EXHAUSTED") => Rejection::Quota,
            Some("UNAVAILABLE") => Rejection::Overloaded,
            Some("DEADLINE_EXCEEDED") => Rejection::Timeout,
            Some(_) => Rejection::Unknown,
            None => match error["code"].as_i64() {
                Some(-32000) => Rejection::Authentication,
                Some(-32602) => Rejection::InvalidRequest,
                _ => Rejection::Unknown,
            },
        };
        Self::Remote { kind, message: message.into() }
    }

    fn local_message(self) -> String {
        match self { Self::Local(m) | Self::Remote { message: m, .. } => m }
    }
}

pub(super) struct Client {
    child: ecpa_core::CoreChild,
    input: mpsc::SyncSender<WriteRequest>,
    output: mpsc::Receiver<Result<Value, String>>,
    next_id: u64,
    supports_logout: bool,
    supports_prompt_images: bool,
    system_prompt: SystemPromptSupport,
    api_tools: Vec<String>,
    cancelled_permission: bool,
    started: std::time::SystemTime,
}

type WriteRequest = (Value, mpsc::SyncSender<Result<(), String>>);

#[derive(Default)]
enum SystemPromptSupport { #[default] Unavailable, Standard, Antigravity }

pub(super) fn command(executable: &Path, profile: &Path, proxy: &str) -> Result<Command, String> {
    command_with_args(executable, profile, proxy, &[])
}

pub(super) fn command_with_args(executable: &Path, profile: &Path, proxy: &str, extra: &[&str]) -> Result<Command, String> {
    let isolated = super::accounts::is_isolated_home(profile);
    let canonical;
    let profile = if isolated {
        canonical = super::accounts::checked_isolated_home(profile)?;
        canonical.as_path()
    } else {
        profile
    };
    let mut args = vec![std::ffi::OsString::from("acp")];
    if extra.is_empty() {
        args.extend(["--gemini-dir".into(), profile.join(".gemini").into_os_string()]);
        args.extend(["--app-data-dir", "antigravity-cli", "--disable-telemetry", "--include-default-customizations=false"].map(std::ffi::OsString::from));
    }
    args.extend(extra.iter().map(std::ffi::OsString::from));
    #[cfg(windows)]
    let mut command = {
        let arguments = args.into_iter().map(|a| a.into_string().map_err(|_| "ACP argument is not valid Unicode")).collect::<Result<Vec<_>, _>>()?;
        ecpa_core::windows_literal_cli_command(executable, &arguments)?
    };
    #[cfg(not(windows))]
    let mut command = { let mut c = Command::new(executable); c.args(args); c };
    command.current_dir(profile.join("workspace")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        let bytes = name.as_bytes();
        let strip = ["GEMINI_", "GOOGLE_", "GCLOUD_", "VERTEX_", "CLIPROXYAPI_"].iter().any(|p| {
            if cfg!(windows) { bytes.len() >= p.len() && bytes[..p.len()].eq_ignore_ascii_case(p.as_bytes()) } else { name.starts_with(p) }
        });
        if strip { command.env_remove(name.as_ref()); }
    }
    command.env("GEMINI_CLI_HOME", profile);
    if isolated {
        command
            .env("HOME", profile)
            .env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0")
            .env("XDG_CONFIG_HOME", profile.join(".config"))
            .env("XDG_DATA_HOME", profile.join(".local/share"))
            .env("XDG_CACHE_HOME", profile.join(".cache"));
        #[cfg(windows)]
        command
            .env("USERPROFILE", profile)
            .env("APPDATA", profile.join("AppData/Roaming"))
            .env("LOCALAPPDATA", profile.join("AppData/Local"));
    }
    ecpa_core::configure_networked_command(&mut command, proxy);
    ecpa_core::configure_background_command(&mut command);
    Ok(command)
}

fn matches_api_tool(label: &str, name: &str) -> bool {
    let label = label.strip_prefix("Run ").unwrap_or(label);
    ["api_client/", "api_client__", "mcp_api_client_", "mcp__api_client__"]
        .iter()
        .any(|prefix| label.strip_prefix(prefix) == Some(name))
}

fn is_permitted_api_tool_call(tool: &Value, api_tools: &[String]) -> bool {
    if api_tools.iter().any(|name| {
        [tool["name"].as_str(), tool["title"].as_str()]
            .into_iter()
            .flatten()
            .any(|label| matches_api_tool(label, name))
    }) {
        return true;
    }
    if tool["name"].as_str() == Some("call_mcp_tool") {
        let raw = &tool["rawInput"];
        let server = raw["ServerName"]
            .as_str()
            .or_else(|| raw["serverName"].as_str())
            .or_else(|| raw["server_name"].as_str());
        let tool_name = raw["ToolName"]
            .as_str()
            .or_else(|| raw["toolName"].as_str())
            .or_else(|| raw["tool_name"].as_str());
        if server == Some("api_client") {
            return tool_name.is_some_and(|name| api_tools.iter().any(|allowed| allowed == name));
        }
    }
    false
}

impl Client {
    pub(super) fn account_email(&self, profile: &Path) -> Option<String> {
        let dir = profile.join(".gemini/antigravity-cli/log");
        super::accounts::safe_path(&dir).ok()?;
        let suffix = format!("-{}.log", self.child.id());
        let path = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                name.starts_with("acp-server-")
                    && name.ends_with(&suffix)
                    && e.file_type().is_ok_and(|k| k.is_file())
                    && e.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|m| m >= self.started)
            })
            .max_by_key(|e| e.file_name())?
            .path();
        super::accounts::safe_path(&path).ok()?;
        let mut file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(512 * 1024))).ok()?;
        let mut bytes = Vec::new();
        file.take(512 * 1024).read_to_end(&mut bytes).ok()?;
        email_from_auth_log(&String::from_utf8_lossy(&bytes))
    }

    pub(super) fn spawn(executable: &Path, profile: &Path, proxy: &str) -> Result<Self, String> {
        std::fs::create_dir_all(profile.join("workspace")).map_err(|e| e.to_string())?;
        Self::spawn_command(command(executable, profile, proxy)?)
    }

    pub(super) fn spawn_command(command: Command) -> Result<Self, String> {
        let started = std::time::SystemTime::now();
        let mut child = ecpa_core::spawn_core_child(command)?;
        let mut stdin = child.stdin.take().ok_or("ACP stdin unavailable")?;
        let (input, writes) = mpsc::sync_channel::<WriteRequest>(1);
        std::thread::spawn(move || {
            for (value, reply) in writes {
                let res = serde_json::to_writer(&mut stdin, &value)
                    .map_err(|e| e.to_string())
                    .and_then(|_| stdin.write_all(b"\n").and_then(|_| stdin.flush()).map_err(|e| format!("ACP write failed: {e}")));
                let failed = res.is_err();
                if reply.send(res).is_err() || failed { break; }
            }
        });
        let stdout = child.stdout.take().ok_or("ACP stdout unavailable")?;
        let (sender, output) = mpsc::sync_channel(128);
        std::thread::spawn(move || {
            let (mut reader, mut line) = (BufReader::new(stdout), Vec::with_capacity(4096));
            loop {
                match read_bounded_line(&mut reader, &mut line, 4 * 1024 * 1024) {
                    Ok(LineRead::Eof) => { let _ = sender.send(Err("ACP process closed its output".into())); break; }
                    Ok(LineRead::Oversized | LineRead::PartialEof) => { let _ = sender.send(Err("ACP frame exceeds 4 MiB".into())); break; }
                    Ok(LineRead::Line) => if let Ok(v) = serde_json::from_slice(&line) { if sender.send(Ok(v)).is_err() { break; } }
                    Err(e) => { let _ = sender.send(Err(format!("ACP read failed: {e}"))); break; }
                }
            }
        });
        Ok(Self {
            child, input, output, next_id: 0, supports_logout: false,
            supports_prompt_images: false, system_prompt: SystemPromptSupport::default(),
            api_tools: Vec::new(), cancelled_permission: false, started,
        })
    }

    fn send(&self, value: Value, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<(), String> {
        let (reply, result) = mpsc::sync_channel(1);
        self.input.try_send((value, reply)).map_err(|_| "ACP input unavailable")?;
        loop {
            if cancel.load(Ordering::Acquire) { return Err("ACP request cancelled".into()); }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err("ACP input write timed out".into()); }
            match result.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err("ACP input disconnected".into()),
            }
        }
    }

    pub(super) fn call<F: FnMut(Value)>(&mut self, method: &str, params: Value, cancel: &Arc<AtomicBool>, update: F) -> Result<Value, String> {
        self.call_with_timeout(method, params, cancel, request_timeout(method), update).map_err(RpcFailure::local_message)
    }

    pub(super) fn agent_prompt<F: FnMut(Value)>(&mut self, params: Value, cancel: &Arc<AtomicBool>, waits_for_tools: bool, update: F) -> Result<Value, RpcFailure> {
        let timeout = if waits_for_tools { PROMPT_TIMEOUT + Duration::from_secs(120) } else { request_timeout("session/prompt") };
        self.call_with_timeout("session/prompt", params, cancel, timeout, update)
    }

    fn call_with_timeout<F: FnMut(Value)>(&mut self, method: &str, params: Value, cancel: &Arc<AtomicBool>, timeout: Duration, update: F) -> Result<Value, RpcFailure> {
        let res = self.receive_response(method, params, cancel, timeout, update);
        if res.is_err() {
            if let Err(cleanup) = ecpa_core::terminate_child(&mut self.child) {
                return Err(format!("Failed to stop ACP process: {cleanup}").into());
            }
        }
        res
    }

    fn receive_response<F: FnMut(Value)>(&mut self, method: &str, params: Value, cancel: &Arc<AtomicBool>, timeout: Duration, mut update: F) -> Result<Value, RpcFailure> {
        self.cancelled_permission = false;
        if cancel.load(Ordering::Acquire) { return Err("ACP request cancelled".into()); }
        let deadline = Instant::now() + timeout;
        let session = params["sessionId"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}), cancel, deadline)?;
        loop {
            if cancel.load(Ordering::Acquire) { return Err("ACP request cancelled".into()); }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("ACP {method} timed out after {} seconds", timeout.as_secs_f64()).into());
            }
            let mut msg = match self.output.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(v) => v?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err("ACP output disconnected".into()),
            };
            if msg.get("method").is_some() {
                let current_session = session.as_deref().is_some_and(|sid| msg["params"]["sessionId"].as_str() == Some(sid));
                if let Some(req_id) = msg.get("id") {
                    let reply = if msg["method"] == "session/request_permission" {
                        let tool = &msg["params"]["toolCall"];
                        let permitted = current_session
                            && method == "session/prompt"
                            && is_permitted_api_tool_call(tool, &self.api_tools);
                        let outcome = msg["params"]["options"].as_array()
                            .and_then(|opts| opts.iter().find(|o| permitted && o["kind"] == "allow_once"))
                            .map(|o| json!({"outcome":"selected","optionId":o["optionId"]}))
                            .unwrap_or_else(|| {
                                self.cancelled_permission = true;
                                json!({"outcome":"cancelled"})
                            });
                        json!({"jsonrpc":"2.0","id":req_id,"result":{"outcome":outcome}})
                    } else {
                        json!({"jsonrpc":"2.0","id":req_id,"error":{"code":-32601,"message":"ACP client capability disabled"}})
                    };
                    self.send(reply, cancel, deadline)?;
                } else if current_session && msg["method"] == "session/update" {
                    update(msg["params"]["update"].take());
                }
            } else if msg["id"] == id {
                if let Some(err) = msg.get("error") { return Err(RpcFailure::remote(err)); }
                return Ok(msg["result"].take());
            }
        }
    }

    pub(super) fn initialize(&mut self, cancel: &Arc<AtomicBool>) -> Result<(), String> {
        self.initialize_with_auth(cancel, false).map(|_| ())
    }

    pub(super) fn initialize_manual(&mut self, cancel: &Arc<AtomicBool>) -> Result<super::manual_auth::LoginAdvertisement, String> {
        Ok(super::manual_auth::TerminalLogin::advertised(&self.initialize_with_auth(cancel, true)?))
    }

    fn initialize_with_auth(&mut self, cancel: &Arc<AtomicBool>, manual: bool) -> Result<Value, String> {
        let caps_req = if manual { json!({"auth":{"terminal":true}}) } else { json!({}) };
        let res = self.call(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":caps_req,"clientInfo":{"name":"EasyCLIProxyAPI","version":ecpa_core::app_version()}}),
            cancel, |_| {},
        )?;
        let caps = &res["agentCapabilities"];
        self.supports_logout = caps["auth"].get("logout").is_some_and(|v| v.is_object() || v == true);
        self.supports_prompt_images = caps["promptCapabilities"]["image"] == true;
        self.system_prompt = if caps["sessionCapabilities"].get("systemPrompt").is_some_and(Value::is_object) {
            SystemPromptSupport::Standard
        } else if caps["_meta"]["antigravity"]["systemPrompt"]["append"] == true {
            SystemPromptSupport::Antigravity
        } else {
            SystemPromptSupport::Unavailable
        };
        Ok(res)
    }

    pub(super) fn supports_prompt_images(&self) -> bool { self.supports_prompt_images }

    pub(super) fn logout(&mut self, cancel: &Arc<AtomicBool>) -> Result<(), String> {
        if !self.supports_logout {
            return Err("This official CLI does not support ACP logout. Update Antigravity CLI to sign out or authorize again; alternatively remove this app's local account record.".into());
        }
        self.call("logout", json!({}), cancel, |_| {}).map(|_| ())
    }

    pub(super) fn session(&mut self, profile: &Path, cancel: &Arc<AtomicBool>) -> Result<Value, String> {
        self.new_session(profile, "", &[], false, cancel)
    }
    pub(super) fn session_with_system(&mut self, profile: &Path, system: &str, cancel: &Arc<AtomicBool>) -> Result<Value, String> {
        self.api_session(profile, system, &[], cancel)
    }
    pub(super) fn api_session(&mut self, profile: &Path, system: &str, servers: &[Value], cancel: &Arc<AtomicBool>) -> Result<Value, String> {
        self.new_session(profile, system, servers, true, cancel)
    }

    fn new_session(&mut self, profile: &Path, system: &str, servers: &[Value], restrict_tools: bool, cancel: &Arc<AtomicBool>) -> Result<Value, String> {
        let mut params = json!({"cwd":profile.join("workspace"),"mcpServers":servers});
        if !system.is_empty() {
            match self.system_prompt {
                SystemPromptSupport::Standard => params["systemPrompt"] = json!({"mode":"append","content":[{"type":"text","text":system}]}),
                SystemPromptSupport::Antigravity => params["_meta"] = json!({"antigravity":{"systemPrompt":{"append":system}}}),
                SystemPromptSupport::Unavailable => return Err("The installed ACP CLI does not advertise system instructions support; update Antigravity CLI".into()),
            }
        }
        if restrict_tools {
            params["_meta"]["agy"]["disabledTools"] = json!([
                "list_directory", "search_directory", "find_file", "view_file", "create_file",
                "edit_file", "run_command", "ask_question", "start_subagent", "invoke_subagent",
                "generate_image", "search_web", "read_url_content"
            ]);
            if servers.iter().any(|s| s["name"] == "api_client") {
                params["_meta"]["antigravity"]["eagerMcpServers"] = json!(["api_client"]);
            }
        }
        self.call("session/new", params, cancel, |_| {})
    }

    pub(super) fn cancelled_permission(&self) -> bool { self.cancelled_permission }

    pub(super) fn allow_api_tools(&mut self, tools: &[Value]) {
        self.api_tools = tools.iter().filter_map(|t| t["function"]["name"].as_str().map(str::to_owned)).collect();
    }

    pub(super) fn model(&mut self, session: &Value, model: &str, cancel: &Arc<AtomicBool>) -> Result<(), String> {
        let available = session["models"]["availableModels"].as_array().ok_or("ACP did not return a model list")?;
        if !available.iter().any(|i| i["modelId"] == model) {
            return Err("Selected model is no longer available; refresh models".into());
        }
        if session["models"]["currentModelId"] != model {
            self.call("session/set_model", json!({"sessionId":session["sessionId"],"modelId":model}), cancel, |_| {})?;
        }
        Ok(())
    }
}

fn email_from_auth_log(log: &str) -> Option<String> {
    let line = log.lines().rev().find(|l| l.contains("server_oauth.go:") && l.contains("] applyAuthResult: email="))?;
    valid_account_email(line.split_once("] applyAuthResult: email=")?.1.split_once(',')?.0.trim()).map(str::to_owned)
}

pub(super) fn valid_account_email(email: &str) -> Option<&str> {
    let (local, domain) = email.split_once('@')?;
    (!local.is_empty() && domain.contains('.') && email.len() <= 254 && !domain.contains('@')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"')))
        .then_some(email)
}

impl Drop for Client {
    fn drop(&mut self) { let _ = ecpa_core::terminate_child(&mut self.child); }
}

#[cfg(test)]
mod tests;
