use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

pub(super) const UNSUPPORTED: &str =
    "The installed Antigravity CLI does not offer supported terminal sign-in";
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

fn exchange_diagnostic(line: &str) -> Option<(&'static str, u8)> {
    let text = line.to_ascii_lowercase();
    if text.contains("invalid_grant") {
        return Some((REJECTED, 2));
    }
    if [
        "proxyconnect tcp",
        "connection refused",
        "no such host",
        "tls handshake timeout",
        "network is unreachable",
    ]
    .iter()
    .any(|marker| text.contains(marker))
    {
        return Some((NETWORK, 1));
    }
    None
}

const DEFAULT_RESPONSE_WAIT: Duration = Duration::from_secs(300);
const EXTENDED_RESPONSE_WAIT: Duration = Duration::from_secs(900);

fn response_wait_with_opt_in(enabled: bool) -> Duration {
    if cfg!(all(target_os = "linux", debug_assertions)) && enabled {
        EXTENDED_RESPONSE_WAIT
    } else {
        DEFAULT_RESPONSE_WAIT
    }
}

fn response_wait() -> Duration {
    response_wait_with_opt_in(
        std::env::var_os("ECPA_ACP_DEBUG_EXTENDED_WAIT").is_some_and(|value| value == "1"),
    )
}

pub(super) struct TerminalLogin;

pub(super) enum LoginAdvertisement {
    Supported(TerminalLogin),
    Incompatible,
    Absent,
}

impl TerminalLogin {
    pub(super) fn advertised(initialize: &Value) -> LoginAdvertisement {
        let Some(methods) = initialize["authMethods"].as_array() else {
            return LoginAdvertisement::Absent;
        };
        let mut result = LoginAdvertisement::Absent;
        for method in methods
            .iter()
            .filter(|method| method["id"] == "terminal-login")
        {
            // Only accept the documented login-only command. Never forward
            // arbitrary arguments or environment entries from the agent.
            if method["type"] == "terminal"
                && method.get("env").is_none_or(|env| {
                    env.is_null() || env.as_object().is_some_and(|env| env.is_empty())
                })
                && method["args"]
                    .as_array()
                    .is_some_and(|args| args.len() == 1 && args[0] == "--login")
            {
                return LoginAdvertisement::Supported(Self);
            }
            result = LoginAdvertisement::Incompatible;
        }
        result
    }

    fn login_description(line: &str) -> Option<&str> {
        let rest = line.trim_start().strip_prefix("--login")?;
        (rest.is_empty() || rest.starts_with('=') || rest.starts_with(char::is_whitespace))
            .then_some(rest.trim())
    }

    fn incompatible_description(description: &str) -> bool {
        description.starts_with(['<', '[', '=', '{'])
            || description
                .split_whitespace()
                .next()
                .is_some_and(|word| matches!(word, "string" | "token" | "value" | "required"))
            || [
                "not support",
                "unsupported",
                "disabled",
                "unavailable",
                "bearer",
                "access token",
            ]
            .iter()
            .any(|marker| description.contains(marker))
    }

    fn documented(help: &str) -> bool {
        help.lines()
            .filter_map(Self::login_description)
            .any(|description| {
                let description = description.to_ascii_lowercase();
                if Self::incompatible_description(&description) {
                    return false;
                }
                let words: Vec<_> = description
                    .split(|ch: char| !ch.is_ascii_alphanumeric())
                    .collect();
                let google = words.contains(&"google") || description.contains("google");
                let interactive = words
                    .iter()
                    .any(|word| matches!(*word, "interactive" | "interactively"))
                    || (words.contains(&"terminal")
                        && (words.contains(&"paste") || words.contains(&"code")))
                    || description.contains("交互")
                    || (description.contains("终端") && description.contains("授权码"));
                let login = [
                    "log in",
                    "sign in",
                    "login",
                    "sign-in",
                    "authenticat",
                    "登录",
                ]
                .iter()
                .any(|marker| description.contains(marker));
                google && interactive && login
            })
    }

    pub(super) fn resolve(
        executable: &Path,
        profile: &Path,
        proxy: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Self, String> {
        Self::resolve_for_platform(executable, profile, proxy, cancel, cfg!(windows))
    }

    fn resolve_for_platform(
        executable: &Path,
        profile: &Path,
        proxy: &str,
        cancel: &Arc<AtomicBool>,
        windows: bool,
    ) -> Result<Self, String> {
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        // The documented standalone command need not have a working ACP
        // initialize handshake. Verify its actual flag before probing RPC.
        let help_status = Self::probe_help(executable, profile, proxy, cancel)?;
        if help_status == Some(true) {
            return Ok(Self);
        }
        let mut probe = rpc::Client::spawn(executable, profile, proxy)?;
        let advertised = probe.initialize_manual(cancel);
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        match advertised {
            Ok(LoginAdvertisement::Supported(login)) => Ok(login),
            Ok(LoginAdvertisement::Incompatible) => Err(UNSUPPORTED.into()),
            Ok(LoginAdvertisement::Absent) if help_status == Some(false) => Err(UNSUPPORTED.into()),
            // An unrecognized help response and an ACP auth list without a
            // terminal descriptor prove neither support nor its absence. On
            // Windows, try only the fixed official login command in the pending
            // isolated profile. The runner must still see an approved OAuth URL.
            Ok(LoginAdvertisement::Absent) if windows && accounts::is_isolated_home(profile) => {
                Ok(Self)
            }
            Ok(LoginAdvertisement::Absent) => Err(
                "Could not verify Antigravity CLI terminal sign-in: command help unavailable"
                    .into(),
            ),
            Err(_) => Err(
                "Could not verify Antigravity CLI terminal sign-in: ACP initialization failed"
                    .into(),
            ),
        }
    }

    fn probe_help(
        executable: &Path,
        profile: &Path,
        proxy: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<bool>, String> {
        let mut command = rpc::command_with_args(executable, profile, proxy, &["--help"])?;
        command.stdin(Stdio::null()).stderr(Stdio::piped());
        let mut child = ecpa_core::spawn_core_child(command)
            .map_err(|_| "Could not start Antigravity CLI to check terminal sign-in")?;
        fn read_pipe(reader: impl Read + Send + 'static) -> mpsc::Receiver<(String, bool)> {
            let (send, receive) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let mut reader = reader;
                let mut bytes = Vec::new();
                let mut chunk = [0; 4096];
                let limit = 64 * 1024;
                // Drain both pipes through exit, but only retain bounded help.
                let mut truncated = false;
                let complete = loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break !truncated,
                        Ok(count) => {
                            let retained = count.min(limit - bytes.len());
                            bytes.extend_from_slice(&chunk[..retained]);
                            truncated |= retained != count;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break false,
                    }
                };
                let _ = send.send((String::from_utf8_lossy(&bytes).into_owned(), complete));
            });
            receive
        }
        let stdout = read_pipe(
            child
                .stdout
                .take()
                .ok_or("Antigravity CLI help output is unavailable")?,
        );
        let stderr = read_pipe(
            child
                .stderr
                .take()
                .ok_or("Antigravity CLI help output is unavailable")?,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            if let Some(exit) = child
                .try_wait()
                .map_err(|_| "Could not read Antigravity CLI exit status")?
            {
                if !exit.success() {
                    return Ok(None);
                }
                let (out, out_complete) = stdout
                    .recv_timeout(Duration::from_millis(150))
                    .unwrap_or_default();
                let (err, err_complete) = stderr
                    .recv_timeout(Duration::from_millis(150))
                    .unwrap_or_default();
                if Self::documented(&out) || Self::documented(&err) {
                    return Ok(Some(true));
                }
                // An ambiguous login line is not a negative capability report.
                let text = format!("{out}\n{err}");
                let mut descriptions = text.lines().filter_map(Self::login_description).peekable();
                let is_acp_help = text.lines().any(|line| {
                    line.trim_start_matches('\u{feff}')
                        .trim_start()
                        .starts_with("Usage: agy acp")
                });
                return Ok((out_complete
                    && err_complete
                    && ((is_acp_help && descriptions.peek().is_none())
                        || descriptions.any(|description| {
                            Self::incompatible_description(&description.to_ascii_lowercase())
                        })))
                .then_some(false));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    pub(super) fn command(
        &self,
        executable: &Path,
        profile: &Path,
        proxy: &str,
    ) -> Result<Command, String> {
        let mut command = rpc::command_with_args(executable, profile, proxy, &["--login"])?;
        command.stderr(Stdio::piped());
        Ok(command)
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
        if let Ok(mut input) = self.0 .0.lock() {
            input.take();
        }
    }
}

impl ManualAuth {
    pub(super) fn submit(&self, attempt: &str, response: &str) -> Result<(), String> {
        let mut slot = self.0.lock().map_err(|_| INACTIVE)?;
        let input = slot
            .as_ref()
            .filter(|input| input.attempt == attempt)
            .ok_or(INACTIVE)?;
        if Instant::now() >= input.deadline {
            return Err(WAIT_EXPIRED.into());
        }
        let response = validate_response(response, &input.state).ok_or(INVALID)?;
        input
            .sender
            .try_send(response.into())
            .map_err(|_| INACTIVE)?;
        slot.take();
        Ok(())
    }

    pub(super) fn run(
        &self,
        command: Command,
        attempt: &str,
        cancel: &AtomicBool,
        show: impl FnMut(ManualLink) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        self.run_with_wait(command, attempt, cancel, show, response_wait())
    }

    fn run_with_wait(
        &self,
        command: Command,
        attempt: &str,
        cancel: &AtomicBool,
        mut show: impl FnMut(ManualLink) -> Result<(), String>,
        wait: Duration,
    ) -> Result<Option<String>, String> {
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let _cleanup = ClearInput(self);
        let mut child = ecpa_core::spawn_core_child(command).map_err(|_| FAILED)?;
        let input = child.stdin.take().ok_or(FAILED)?;
        let output = child.stdout.take().ok_or(FAILED)?;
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
                let mut output = BufReader::new(reader);
                let mut bytes = Vec::new();
                let mut discarding = false;
                loop {
                    bytes.clear();
                    let limit = 8192;
                    match (&mut output)
                        .take(limit as u64)
                        .read_until(b'\n', &mut bytes)
                    {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let continued = bytes.len() == limit && !bytes.ends_with(b"\n");
                    if discarding || continued {
                        discarding = continued;
                        continue;
                    }
                    // A localized line in a legacy code page must not stop
                    // draining the pipe before the subsequent ASCII OAuth URL.
                    let Ok(line) = std::str::from_utf8(&bytes) else {
                        continue;
                    };
                    let line = line.trim_start_matches('\u{feff}').trim();
                    if let Some((_, category)) = exchange_diagnostic(line) {
                        diagnostic.fetch_max(category, Ordering::Relaxed);
                    }
                    if let Some(state) = official_state(line) {
                        let _ = links.try_send((line.to_owned(), state));
                    } else if let Some(email) = line
                        .strip_prefix("Logged in as ")
                        .and_then(|s| s.strip_suffix('.'))
                        .and_then(rpc::valid_account_email)
                    {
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
        let mut deadline = Instant::now() + Duration::from_secs(30);
        let mut codes = Some(codes);
        let mut writing = false;
        let mut submitted = false;
        let mut writer = Some(write_code);
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            if let (Some(_), Ok((url, state))) = (&codes, next_link.try_recv()) {
                deadline = Instant::now() + wait;
                *self.0.lock().map_err(|_| FAILED)? = Some(Input {
                    attempt: attempt.into(),
                    state,
                    sender: codes.take().unwrap(),
                    deadline,
                });
                show(ManualLink {
                    attempt: attempt.into(),
                    url,
                })?;
            }
            if !writing && !submitted {
                // Serialize expiry and queue consumption against IPC submission.
                // A response accepted before the deadline starts its own phase.
                let mut slot = self.0.lock().map_err(|_| FAILED)?;
                if let Ok(code) = next_code.try_recv() {
                    writer
                        .take()
                        .ok_or(WRITE_FAILED)?
                        .try_send(code)
                        .map_err(|_| WRITE_FAILED)?;
                    writing = true;
                    deadline = Instant::now() + Duration::from_secs(5);
                } else if Instant::now() >= deadline {
                    slot.take();
                    return Err(if codes.is_some() {
                        NO_LINK_TIMEOUT
                    } else {
                        WAIT_EXPIRED
                    }
                    .into());
                }
            }
            if writing {
                match write_result.try_recv() {
                    Ok(true) => {
                        writing = false;
                        submitted = true;
                        deadline = Instant::now() + Duration::from_secs(60);
                    }
                    Ok(false) | Err(mpsc::TryRecvError::Disconnected) => {
                        return Err(WRITE_FAILED.into())
                    }
                    Err(mpsc::TryRecvError::Empty) if Instant::now() >= deadline => {
                        return Err(WRITE_FAILED.into())
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(exit) = child.try_wait().map_err(|_| FAILED)? {
                if writing && write_result.recv_timeout(Duration::from_millis(150)) != Ok(true) {
                    return Err(WRITE_FAILED.into());
                }
                if !submitted && !writing {
                    return Err(if codes.is_some() {
                        NO_LINK_EXIT
                    } else {
                        EARLY_EXIT
                    }
                    .into());
                }
                // Output readers can still drain the final pipe bytes after exit.
                let identity = reported_identity
                    .recv_timeout(Duration::from_millis(150))
                    .ok();
                if exit.success() {
                    return Ok(identity);
                }
                return Err(match diagnostic.load(Ordering::Relaxed) {
                    2 => REJECTED,
                    1 => NETWORK,
                    _ => FAILED,
                }
                .into());
            }
            if submitted && Instant::now() >= deadline {
                return Err(EXCHANGE_TIMEOUT.into());
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

fn exact_url(url: &reqwest::Url, host: &str, path: &str) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.path() == path
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
}

fn official_state(input: &str) -> Option<String> {
    let url = reqwest::Url::parse(input).ok()?;
    if !exact_url(&url, "accounts.google.com", "/o/oauth2/auth")
        || input
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    let mut query = url.query_pairs();
    if !query
        .clone()
        .any(|(k, v)| k == "redirect_uri" && v == "https://antigravity.google/oauth-callback")
    {
        return None;
    }
    if !query
        .clone()
        .any(|(k, v)| k == "code_challenge_method" && v == "S256")
    {
        return None;
    }
    query.find_map(|(k, v)| (k == "state" && !v.is_empty()).then(|| v.into_owned()))
}

fn validate_response<'a>(input: &'a str, expected_state: &str) -> Option<&'a str> {
    let input = input.trim();
    if input.is_empty()
        || input.len() > 3072
        || input
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    if let Ok(url) = reqwest::Url::parse(input) {
        if !exact_url(&url, "antigravity.google", "/oauth-callback") {
            return None;
        }
        let mut states = url.query_pairs().filter(|(key, _)| key == "state");
        if let Some((_, state)) = states.next() {
            if state != expected_state || states.next().is_some() {
                return None;
            }
        }
        if url.query_pairs().any(|(k, v)| k == "code" && !v.is_empty()) {
            return Some(input);
        }
        return None;
    }
    input
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        .then_some(input)
}

#[cfg(test)]
mod tests;
