use super::*;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

pub(super) const UNSUPPORTED: &str = "The installed Antigravity CLI does not offer supported terminal sign-in";
pub(super) const FAILED: &str = "Antigravity terminal sign-in did not complete";
const INVALID: &str = "Enter the authorization code or the official Antigravity callback URL";
const INACTIVE: &str = "This Antigravity authorization request is no longer waiting for a code";
const CANCELLED: &str = "ACP request cancelled";
const WAIT_EXPIRED: &str = "Antigravity authorization expired while waiting for a response";
const WRITE_FAILED: &str = "Could not deliver the authorization response to Antigravity CLI";
const NO_LINK_TIMEOUT: &str = "Antigravity CLI did not provide an authorization link in time";
const NO_LINK_EXIT: &str = "Antigravity CLI exited without providing an authorization link";
const EARLY_EXIT: &str = "Antigravity CLI exited before receiving the authorization response";
const EXCHANGE_TIMEOUT: &str = "Antigravity CLI timed out completing authorization";
const REJECTED: &str = "Google rejected the authorization response";
const NETWORK: &str = "Antigravity CLI could not reach Google during authorization";
const DEFAULT_RESPONSE_WAIT: Duration = Duration::from_secs(300);
const EXTENDED_RESPONSE_WAIT: Duration = Duration::from_secs(900);

#[derive(Hash, PartialEq, Eq)]
struct HelpProbeKey {
    path: PathBuf,
    stamp: FileStamp,
    small_hash: Option<[u8; 32]>,
}

impl HelpProbeKey {
    fn for_executable(executable: &Path) -> Option<Self> {
        let meta = std::fs::metadata(executable).ok().filter(std::fs::Metadata::is_file)?;
        // Hash tiny scripts (e.g. test shims) so rapid same-tick overwrites never collide.
        let small_hash = (meta.len() <= 4096)
            .then(|| {
                use sha2::{Digest, Sha256};
                std::fs::read(executable).ok().map(|b| Sha256::digest(&b).into())
            })
            .flatten();
        Some(Self { path: executable.to_path_buf(), stamp: FileStamp::from_metadata(&meta), small_hash })
    }
}

static HELP_PROBE_CACHE: LazyLock<RwLock<HashMap<HelpProbeKey, bool>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn exchange_diagnostic(line: &str) -> Option<(&'static str, u8)> {
    let text = line.to_ascii_lowercase();
    if text.contains("invalid_grant") {
        return Some((REJECTED, 2));
    }
    ["proxyconnect tcp", "connection refused", "no such host", "tls handshake timeout", "network is unreachable"]
        .iter()
        .any(|m| text.contains(m))
        .then_some((NETWORK, 1))
}

fn response_wait_with_opt_in(enabled: bool) -> Duration {
    if cfg!(all(target_os = "linux", debug_assertions)) && enabled { EXTENDED_RESPONSE_WAIT } else { DEFAULT_RESPONSE_WAIT }
}

fn response_wait() -> Duration {
    response_wait_with_opt_in(std::env::var_os("ECPA_ACP_DEBUG_EXTENDED_WAIT").is_some_and(|v| v == "1"))
}

pub(super) struct TerminalLogin;

pub(super) enum LoginAdvertisement {
    Supported(TerminalLogin),
    Incompatible,
    Absent,
}

impl TerminalLogin {
    pub(super) fn advertised(initialize: &Value) -> LoginAdvertisement {
        let Some(methods) = initialize["authMethods"].as_array() else { return LoginAdvertisement::Absent };
        let mut result = LoginAdvertisement::Absent;
        for m in methods.iter().filter(|m| m["id"] == "terminal-login") {
            if m["type"] == "terminal"
                && m.get("env").is_none_or(|e| e.is_null() || e.as_object().is_some_and(|o| o.is_empty()))
                && m["args"].as_array().is_some_and(|a| a.len() == 1 && a[0] == "--login")
            {
                return LoginAdvertisement::Supported(Self);
            }
            result = LoginAdvertisement::Incompatible;
        }
        result
    }

    fn login_description(line: &str) -> Option<&str> {
        let rest = line.trim_start().strip_prefix("--login")?;
        (rest.is_empty() || rest.starts_with('=') || rest.starts_with(char::is_whitespace)).then_some(rest.trim())
    }

    fn incompatible_description(desc: &str) -> bool {
        desc.starts_with(['<', '[', '=', '{'])
            || desc.split_whitespace().next().is_some_and(|w| matches!(w, "string" | "token" | "value" | "required"))
            || ["not support", "unsupported", "disabled", "unavailable", "bearer", "access token"].iter().any(|m| desc.contains(m))
    }

    fn documented(help: &str) -> bool {
        help.lines().filter_map(Self::login_description).any(|desc| {
            let desc = desc.to_ascii_lowercase();
            if Self::incompatible_description(&desc) { return false; }
            let words: Vec<_> = desc.split(|c: char| !c.is_ascii_alphanumeric()).collect();
            let google = words.contains(&"google") || desc.contains("google");
            let interactive = words.iter().any(|w| matches!(*w, "interactive" | "interactively"))
                || (words.contains(&"terminal") && (words.contains(&"paste") || words.contains(&"code")))
                || desc.contains("交互")
                || (desc.contains("终端") && desc.contains("授权码"));
            let login = ["log in", "sign in", "login", "sign-in", "authenticat", "登录"].iter().any(|m| desc.contains(m));
            google && interactive && login
        })
    }

    pub(super) fn resolve(executable: &Path, profile: &Path, proxy: &str, cancel: &Arc<AtomicBool>) -> Result<Self, String> {
        Self::resolve_for_platform(executable, profile, proxy, cancel, cfg!(windows))
    }

    fn resolve_for_platform(
        executable: &Path, profile: &Path, proxy: &str, cancel: &Arc<AtomicBool>, windows: bool,
    ) -> Result<Self, String> {
        if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        let help_status = Self::probe_help(executable, profile, proxy, cancel)?;
        if help_status == Some(true) { return Ok(Self); }
        let mut probe = rpc::Client::spawn(executable, profile, proxy)?;
        let advertised = probe.initialize_manual(cancel);
        if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        match advertised {
            Ok(LoginAdvertisement::Supported(login)) => Ok(login),
            Ok(LoginAdvertisement::Incompatible) => Err(UNSUPPORTED.into()),
            Ok(LoginAdvertisement::Absent) if help_status == Some(false) => Err(UNSUPPORTED.into()),
            Ok(LoginAdvertisement::Absent) if windows && accounts::is_isolated_home(profile) => Ok(Self),
            Ok(LoginAdvertisement::Absent) => Err("Could not verify Antigravity CLI terminal sign-in: command help unavailable".into()),
            Err(_) => Err("Could not verify Antigravity CLI terminal sign-in: ACP initialization failed".into()),
        }
    }

    fn probe_help(executable: &Path, profile: &Path, proxy: &str, cancel: &AtomicBool) -> Result<Option<bool>, String> {
        let cache_key = HelpProbeKey::for_executable(executable);
        if let Some(key) = &cache_key {
            if let Ok(cache) = HELP_PROBE_CACHE.read() {
                if let Some(&supported) = cache.get(key) {
                    return Ok(Some(supported));
                }
            }
        }
        let mut command = rpc::command_with_args(executable, profile, proxy, &["--help"])?;
        command.stdin(Stdio::null()).stderr(Stdio::piped());
        let mut child = ecpa_core::spawn_core_child(command)
            .map_err(|_| "Could not start Antigravity CLI to check terminal sign-in")?;
        fn read_pipe(mut reader: impl Read + Send + 'static) -> mpsc::Receiver<(String, bool)> {
            let (send, recv) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let (mut bytes, mut chunk, mut truncated) = (Vec::new(), [0; 4096], false);
                let complete = loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break !truncated,
                        Ok(n) => {
                            let keep = n.min((64 * 1024) - bytes.len());
                            bytes.extend_from_slice(&chunk[..keep]);
                            truncated |= keep != n;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break false,
                    }
                };
                let _ = send.send((String::from_utf8_lossy(&bytes).into_owned(), complete));
            });
            recv
        }
        let stdout = read_pipe(child.stdout.take().ok_or("Antigravity CLI help output is unavailable")?);
        let stderr = read_pipe(child.stderr.take().ok_or("Antigravity CLI help output is unavailable")?);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
            if let Some(exit) = child.try_wait().map_err(|_| "Could not read Antigravity CLI exit status")? {
                if !exit.success() { return Ok(None); }
                let (out, out_ok) = stdout.recv_timeout(Duration::from_millis(150)).unwrap_or_default();
                let (err, err_ok) = stderr.recv_timeout(Duration::from_millis(150)).unwrap_or_default();
                let status = if Self::documented(&out) || Self::documented(&err) {
                    Some(true)
                } else {
                    let text = format!("{out}\n{err}");
                    let mut descs = text.lines().filter_map(Self::login_description).peekable();
                    let is_acp_help = text.lines().any(|l| l.trim_start_matches('\u{feff}').trim_start().starts_with("Usage: agy acp"));
                    (out_ok && err_ok && ((is_acp_help && descs.peek().is_none()) || descs.any(|d| Self::incompatible_description(&d.to_ascii_lowercase()))))
                        .then_some(false)
                };
                if let (Some(key), Some(supported)) = (cache_key, status) {
                    if let Ok(mut cache) = HELP_PROBE_CACHE.write() {
                        if cache.len() >= 32 { cache.clear(); }
                        cache.insert(key, supported);
                    }
                }
                return Ok(status);
            }
            if Instant::now() >= deadline { return Ok(None); }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    pub(super) fn command(&self, executable: &Path, profile: &Path, proxy: &str) -> Result<Command, String> {
        let mut cmd = rpc::command_with_args(executable, profile, proxy, &["--login"])?;
        cmd.stderr(Stdio::piped());
        Ok(cmd)
    }
}

#[derive(Clone, Serialize)]
pub struct ManualLink {
    pub attempt: String,
    pub url: String,
}

#[derive(Default)]
pub(super) struct ManualAuth(Mutex<Option<Input>>);

struct Input {
    attempt: String,
    state: String,
    sender: SyncSender<String>,
    deadline: Instant,
}

struct ClearInput<'a>(&'a ManualAuth);
impl Drop for ClearInput<'_> {
    fn drop(&mut self) {
        if let Ok(mut input) = self.0 .0.lock() { input.take(); }
    }
}

impl ManualAuth {
    pub(super) fn submit(&self, attempt: &str, response: &str) -> Result<(), String> {
        let mut slot = self.0.lock().map_err(|_| INACTIVE)?;
        let input = slot.as_ref().filter(|i| i.attempt == attempt).ok_or(INACTIVE)?;
        if Instant::now() >= input.deadline { return Err(WAIT_EXPIRED.into()); }
        let response = validate_response(response, &input.state).ok_or(INVALID)?;
        input.sender.try_send(response.into()).map_err(|_| INACTIVE)?;
        slot.take();
        Ok(())
    }

    pub(super) fn run(
        &self, command: Command, attempt: &str, cancel: &AtomicBool,
        show: impl FnMut(ManualLink) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        self.run_with_wait(command, attempt, cancel, show, response_wait())
    }

    fn run_with_wait(
        &self, command: Command, attempt: &str, cancel: &AtomicBool,
        mut show: impl FnMut(ManualLink) -> Result<(), String>, wait: Duration,
    ) -> Result<Option<String>, String> {
        if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
        let _cleanup = ClearInput(self);
        let mut child = ecpa_core::spawn_core_child(command).map_err(|_| FAILED)?;
        let (input, output) = (child.stdin.take().ok_or(FAILED)?, child.stdout.take().ok_or(FAILED)?);
        let (links, next_link) = mpsc::sync_channel(1);
        let (identity, reported_identity) = mpsc::sync_channel(1);
        let (codes, next_code) = mpsc::sync_channel::<String>(1);
        let (write_code, code_to_write) = mpsc::sync_channel::<String>(1);
        let (written, write_result) = mpsc::sync_channel(1);
        let diagnostic = Arc::new(std::sync::atomic::AtomicU8::new(0));
        fn scan(
            reader: impl Read + Send + 'static,
            links: SyncSender<(String, String)>,
            identity: SyncSender<String>,
            diagnostic: Arc<std::sync::atomic::AtomicU8>,
        ) {
            std::thread::spawn(move || {
                let (mut output, mut bytes, mut discarding) = (BufReader::new(reader), Vec::with_capacity(512), false);
                loop {
                    match read_bounded_line(&mut output, &mut bytes, 8192) {
                        Ok(LineRead::Eof) | Err(_) => break,
                        Ok(LineRead::Oversized) => { discarding = bytes.last() != Some(&b'\n'); continue; }
                        Ok(LineRead::Line | LineRead::PartialEof) if std::mem::take(&mut discarding) => continue,
                        Ok(LineRead::Line | LineRead::PartialEof) => {}
                    }
                    let Ok(line) = std::str::from_utf8(&bytes) else { continue };
                    let line = line.trim_start_matches('\u{feff}').trim();
                    if let Some((_, cat)) = exchange_diagnostic(line) {
                        diagnostic.fetch_max(cat, Ordering::Relaxed);
                    }
                    if let Some(state) = official_state(line) {
                        let _ = links.try_send((line.to_owned(), state));
                    } else if let Some(email) = line.strip_prefix("Logged in as ").and_then(|s| s.strip_suffix('.')).and_then(rpc::valid_account_email) {
                        let _ = identity.try_send(email.to_owned());
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            scan(stderr, links.clone(), identity.clone(), diagnostic.clone());
        }
        scan(output, links, identity, diagnostic.clone());
        std::thread::spawn(move || {
            let mut input = input;
            if let Ok(code) = code_to_write.recv() {
                let _ = written.send(writeln!(input, "{code}").is_ok() && input.flush().is_ok());
            }
        });
        let (mut deadline, mut codes, mut writing, mut submitted, mut writer) =
            (Instant::now() + Duration::from_secs(30), Some(codes), false, false, Some(write_code));
        loop {
            if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
            if let (Some(_), Ok((url, state))) = (&codes, next_link.try_recv()) {
                deadline = Instant::now() + wait;
                *self.0.lock().map_err(|_| FAILED)? = Some(Input { attempt: attempt.into(), state, sender: codes.take().unwrap(), deadline });
                show(ManualLink { attempt: attempt.into(), url })?;
            }
            if !writing && !submitted {
                let mut slot = self.0.lock().map_err(|_| FAILED)?;
                if let Ok(code) = next_code.try_recv() {
                    writer.take().ok_or(WRITE_FAILED)?.try_send(code).map_err(|_| WRITE_FAILED)?;
                    writing = true;
                    deadline = Instant::now() + Duration::from_secs(5);
                } else if Instant::now() >= deadline {
                    slot.take();
                    return Err(if codes.is_some() { NO_LINK_TIMEOUT } else { WAIT_EXPIRED }.into());
                }
            }
            if writing {
                match write_result.try_recv() {
                    Ok(true) => { writing = false; submitted = true; deadline = Instant::now() + Duration::from_secs(60); }
                    Ok(false) | Err(mpsc::TryRecvError::Disconnected) => return Err(WRITE_FAILED.into()),
                    Err(mpsc::TryRecvError::Empty) if Instant::now() >= deadline => return Err(WRITE_FAILED.into()),
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(exit) = child.try_wait().map_err(|_| FAILED)? {
                if writing && write_result.recv_timeout(Duration::from_millis(150)) != Ok(true) {
                    return Err(WRITE_FAILED.into());
                }
                if !submitted && !writing {
                    return Err(if codes.is_some() { NO_LINK_EXIT } else { EARLY_EXIT }.into());
                }
                let identity = reported_identity.recv_timeout(Duration::from_millis(150)).ok();
                if exit.success() { return Ok(identity); }
                return Err(match diagnostic.load(Ordering::Relaxed) { 2 => REJECTED, 1 => NETWORK, _ => FAILED }.into());
            }
            if submitted && Instant::now() >= deadline { return Err(EXCHANGE_TIMEOUT.into()); }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

fn exact_url(url: &reqwest::Url, host: &str, path: &str) -> bool {
    url.scheme() == "https" && url.host_str() == Some(host) && url.path() == path
        && url.username().is_empty() && url.password().is_none() && url.port().is_none() && url.fragment().is_none()
}

fn official_state(input: &str) -> Option<String> {
    let url = reqwest::Url::parse(input).ok()?;
    if !exact_url(&url, "accounts.google.com", "/o/oauth2/auth")
        || input.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    let (mut has_redirect, mut has_s256, mut state) = (false, false, None);
    for (k, v) in url.query_pairs() {
        match (k.as_ref(), v.as_ref()) {
            ("redirect_uri", "https://antigravity.google/oauth-callback") => has_redirect = true,
            ("code_challenge_method", "S256") => has_s256 = true,
            ("state", s) if !s.is_empty() && state.is_none() => state = Some(v.into_owned()),
            _ => {}
        }
    }
    (has_redirect && has_s256).then_some(state).flatten()
}

fn validate_response<'a>(input: &'a str, expected_state: &str) -> Option<&'a str> {
    let input = input.trim();
    if input.is_empty() || input.len() > 3072 || input.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return None;
    }
    if let Ok(url) = reqwest::Url::parse(input) {
        if !exact_url(&url, "antigravity.google", "/oauth-callback") { return None; }
        let mut states = url.query_pairs().filter(|(k, _)| k == "state");
        if let Some((_, s)) = states.next() {
            if s != expected_state || states.next().is_some() { return None; }
        }
        return url.query_pairs().any(|(k, v)| k == "code" && !v.is_empty()).then_some(input);
    }
    input.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b)).then_some(input)
}

#[cfg(test)]
mod tests;
