use super::adapters::common::{http_client, send_json};
use super::crypto::fill_random_bytes;
use super::types::{AccountRecord, AccountSummary, OAuthSessionView, SwitchPlatformId};
use super::vault::AccountVault;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const MAX_CALLBACK_CONNS: usize = 16;
const CALLBACK_CONN_TIMEOUT: Duration = Duration::from_secs(10);

struct OAuthSessionEntry {
    view: OAuthSessionView,
    cancel: CancellationToken,
}

static OAUTH_SESSIONS: LazyLock<Mutex<HashMap<String, OAuthSessionEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn generate_pkce_pair() -> Result<(String, String, String), String> {
    let (mut v, mut s) = ([0u8; 32], [0u8; 16]);
    fill_random_bytes(&mut v)?;
    fill_random_bytes(&mut s)?;
    let verifier = URL_SAFE_NO_PAD.encode(v);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge, URL_SAFE_NO_PAD.encode(s)))
}

fn register_session(view: OAuthSessionView, cancel: CancellationToken) {
    if let Ok(mut map) = OAUTH_SESSIONS.lock() {
        if map.len() > 24 { map.retain(|_, e| e.view.status == "pending"); }
        map.insert(view.session_id.clone(), OAuthSessionEntry { view, cancel });
    }
}

fn update_session_success(session_id: &str, account: AccountSummary) {
    if let Ok(mut map) = OAUTH_SESSIONS.lock() {
        if let Some(e) = map.get_mut(session_id) {
            e.view.status = "completed".into();
            e.view.error = None;
            e.view.account = Some(account);
        }
    }
}

fn update_session_error(session_id: &str, error: String) {
    if let Ok(mut map) = OAUTH_SESSIONS.lock() {
        if let Some(e) = map.get_mut(session_id) {
            if e.view.status != "cancelled" {
                e.view.status = "error".into();
                e.view.error = Some(error);
            }
        }
    }
}

pub(crate) fn get_session_view(session_id: &str) -> Result<OAuthSessionView, String> {
    OAUTH_SESSIONS.lock().map_err(|_| "OAuth session store lock poisoned")?
        .get(session_id).map(|e| e.view.clone())
        .ok_or_else(|| format!("OAuth session not found: {session_id}"))
}

pub(crate) fn cancel_session(session_id: &str) -> Result<OAuthSessionView, String> {
    let mut map = OAUTH_SESSIONS.lock().map_err(|_| "OAuth session store lock poisoned")?;
    let e = map.get_mut(session_id).ok_or_else(|| format!("OAuth session not found: {session_id}"))?;
    e.cancel.cancel();
    if e.view.status == "pending" { e.view.status = "cancelled".into(); }
    Ok(e.view.clone())
}

struct CallbackResult { code: String, state: Option<String> }

async fn bind_loopback_callback(
    preferred_port: u16, expected_path: &'static str, expected_state: String, cancel: CancellationToken,
) -> Result<(u16, oneshot::Receiver<Result<CallbackResult, String>>), String> {
    let listener = match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], preferred_port))).await {
        Ok(l) => l,
        Err(_) if preferred_port != 0 => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await
            .map_err(|e| format!("Failed to bind local OAuth callback port: {e}"))?,
        Err(e) => return Err(format!("Failed to bind local OAuth callback port {preferred_port}: {e}")),
    };
    let port = listener.local_addr().map_err(|e| format!("Failed to inspect callback socket: {e}"))?.port();
    let (tx, rx) = oneshot::channel();
    let shared_tx = Arc::new(Mutex::new(Some(tx)));

    let send_once = |arc: &Arc<Mutex<Option<oneshot::Sender<Result<CallbackResult, String>>>>>, v| {
        if let Some(s) = arc.lock().ok().and_then(|mut g| g.take()) { let _ = s.send(v); }
    };

    tokio::spawn(async move {
        let timeout = tokio::time::sleep(Duration::from_secs(300));
        tokio::pin!(timeout);
        let done = Arc::new(Notify::new());
        let mut connections = JoinSet::new();
        loop {
            while connections.try_join_next().is_some() {}
            tokio::select! {
                _ = cancel.cancelled() => {
                    send_once(&shared_tx, Err("OAuth login cancelled".into()));
                    break;
                }
                _ = &mut timeout => {
                    send_once(&shared_tx, Err("OAuth login timed out after 5 minutes".into()));
                    break;
                }
                _ = done.notified() => {
                    break;
                }
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    while connections.try_join_next().is_some() {}
                    if connections.len() >= MAX_CALLBACK_CONNS {
                        drop(stream);
                        continue;
                    }
                    let (tx_c, state_c, done_c) = (Arc::clone(&shared_tx), expected_state.clone(), Arc::clone(&done));
                    connections.spawn(async move {
                        let tx_svc = Arc::clone(&tx_c);
                        let service = service_fn(move |req: Request<hyper::body::Incoming>| {
                            let (tx_i, state_e) = (Arc::clone(&tx_svc), state_c.clone());
                            async move {
                                let uri = req.uri();
                                if uri.path() != expected_path {
                                    return Ok::<_, Infallible>(Response::builder().status(StatusCode::NOT_FOUND).body(Full::new(Bytes::from("Not found"))).unwrap());
                                }
                                let (mut code, mut state, mut oauth_error) = (None, None, None);
                                if let Ok(u) = url::Url::parse(&format!("http://127.0.0.1{uri}")) {
                                    for (k, v) in u.query_pairs() {
                                        match k.as_ref() {
                                            "code" => code = Some(v.into_owned()),
                                            "state" => state = Some(v.into_owned()),
                                            "error" => oauth_error = Some(v.into_owned()),
                                            _ => {}
                                        }
                                    }
                                }
                                const OK_HTML: &str = "<!doctype html><html><body style='font-family:system-ui;padding:32px;text-align:center'><h2>Authorization Completed</h2><p>You can close this browser tab and return to EasyCLIProxyAPI.</p></body></html>";
                                const ERR_HTML: &str = "<!doctype html><html><body style='font-family:system-ui;padding:32px;text-align:center'><h2>Authorization Failed</h2><p>Please return to EasyCLIProxyAPI and try again.</p></body></html>";
                                let (outcome, html) = if let Some(err) = oauth_error {
                                    (Some(Err(format!("Provider returned OAuth error: {err}"))), ERR_HTML)
                                } else if let Some(c) = code {
                                    if !state_e.is_empty() && state.as_deref() != Some(state_e.as_str()) {
                                        (Some(Err("OAuth state mismatch (possible CSRF)".into())), ERR_HTML)
                                    } else {
                                        (Some(Ok(CallbackResult { code: c, state })), OK_HTML)
                                    }
                                } else { (None, ERR_HTML) };
                                if let Some(res) = outcome {
                                    if let Some(s) = tx_i.lock().ok().and_then(|mut g| g.take()) { let _ = s.send(res); }
                                }
                                Ok::<_, Infallible>(Response::builder().status(StatusCode::OK).header("Content-Type", "text/html; charset=utf-8").body(Full::new(Bytes::from(html))).unwrap())
                            }
                        });
                        let _ = tokio::time::timeout(
                            CALLBACK_CONN_TIMEOUT,
                            hyper::server::conn::http1::Builder::new()
                                .keep_alive(false)
                                .serve_connection(TokioIo::new(stream), service),
                        )
                        .await;
                        if tx_c.lock().ok().is_some_and(|g| g.is_none()) {
                            done_c.notify_one();
                        }
                    });
                }
            }
        }
        connections.abort_all();
    });
    Ok((port, rx))
}

fn new_pending_view(
    platform: SwitchPlatformId, flow: &str, auth_url: Option<String>,
    user_code: Option<String>, verification_uri: Option<String>, expires_in_seconds: Option<u64>,
) -> OAuthSessionView {
    OAuthSessionView {
        session_id: uuid::Uuid::new_v4().to_string(), platform, flow: flow.into(),
        status: "pending".into(), auth_url, user_code, verification_uri,
        expires_in_seconds, error: None, account: None,
    }
}

async fn finish_oauth_session(vault_root: PathBuf, session_id: &str, platform: SwitchPlatformId, result: Result<AccountRecord, String>) {
    let record = match result {
        Ok(r) => r,
        Err(err) => return update_session_error(session_id, err),
    };
    let saved = tokio::task::spawn_blocking(move || {
        let vault = AccountVault::for_root(vault_root)?;
        let (saved, _) = vault.upsert_record(record)?;
        Ok::<AccountSummary, String>(saved.to_summary(vault.get_active_account_id(platform).ok().flatten().as_deref()))
    })
    .await
    .map_err(|e| format!("Failed to persist OAuth account: {e}"))
    .and_then(|r| r);
    match saved {
        Ok(summary) => update_session_success(session_id, summary),
        Err(err) => update_session_error(session_id, err),
    }
}

pub(crate) struct PkceOAuthSpec {
    pub(crate) platform: SwitchPlatformId,
    pub(crate) preferred_port: u16,
    pub(crate) callback_path: &'static str,
    pub(crate) auth_url: &'static str,
    pub(crate) token_url: &'static str,
    pub(crate) client_id: &'static str,
    pub(crate) scope: &'static str,
    pub(crate) extra_auth_params: &'static [(&'static str, &'static str)],
    pub(crate) exchange_as_json: bool,
    pub(crate) label: &'static str,
    pub(crate) build_record: fn(&Value) -> AccountRecord,
}

pub(crate) async fn start_pkce_oauth_flow(
    spec: PkceOAuthSpec, vault_root: PathBuf, proxy_url: Option<String>,
) -> Result<OAuthSessionView, String> {
    let (verifier, challenge, state) = generate_pkce_pair()?;
    let cancel = CancellationToken::new();
    let (port, rx) = bind_loopback_callback(spec.preferred_port, spec.callback_path, state.clone(), cancel.clone()).await?;
    let redirect_uri = format!("http://localhost:{port}{}", spec.callback_path);
    let mut auth_url = url::Url::parse(spec.auth_url).map_err(|e| e.to_string())?;
    {
        let mut q = auth_url.query_pairs_mut();
        q.append_pair("response_type", "code").append_pair("client_id", spec.client_id)
            .append_pair("redirect_uri", &redirect_uri).append_pair("scope", spec.scope)
            .append_pair("code_challenge", &challenge).append_pair("code_challenge_method", "S256")
            .append_pair("state", &state);
        for &(k, v) in spec.extra_auth_params { q.append_pair(k, v); }
    }
    let view = new_pending_view(spec.platform, "pkce_browser", Some(auth_url.to_string()), None, None, Some(300));
    let session_id = view.session_id.clone();
    register_session(view.clone(), cancel);

    tokio::spawn(async move {
        let cb = match rx.await {
            Ok(Ok(cb)) => cb,
            Ok(Err(err)) => return update_session_error(&session_id, err),
            Err(_) => return update_session_error(&session_id, "OAuth callback channel closed".into()),
        };
        let result = async {
            let client = http_client(proxy_url.as_deref())?;
            let req = if spec.exchange_as_json {
                client.post(spec.token_url).json(&json!({
                    "grant_type": "authorization_code", "code": cb.code, "state": cb.state.unwrap_or_default(),
                    "client_id": spec.client_id, "redirect_uri": redirect_uri, "code_verifier": verifier,
                }))
            } else {
                client.post(spec.token_url).form(&[
                    ("grant_type", "authorization_code"), ("code", cb.code.as_str()),
                    ("redirect_uri", redirect_uri.as_str()), ("client_id", spec.client_id), ("code_verifier", verifier.as_str()),
                ])
            };
            Ok((spec.build_record)(&send_json(req, &format!("{} token exchange", spec.label), true).await?))
        }
        .await;
        finish_oauth_session(vault_root, &session_id, spec.platform, result).await;
    });
    Ok(view)
}

pub(crate) struct DeviceOAuthSpec {
    pub(crate) platform: SwitchPlatformId,
    pub(crate) device_code_url: String,
    pub(crate) token_url: String,
    pub(crate) client_id: &'static str,
    pub(crate) scope: Option<&'static str>,
    pub(crate) accept_json: bool,
    pub(crate) min_interval_secs: u64,
    pub(crate) default_expires_in: u64,
    pub(crate) label: &'static str,
}

pub(crate) async fn start_device_oauth_flow<F, Fut>(
    spec: DeviceOAuthSpec, vault_root: PathBuf, proxy_url: Option<String>, build_record: F,
) -> Result<OAuthSessionView, String>
where
    F: FnOnce(reqwest::Client, Value) -> Fut + Send + 'static,
    Fut: Future<Output = Result<AccountRecord, String>> + Send + 'static,
{
    let client = http_client(proxy_url.as_deref())?;
    let mut form = vec![("client_id", spec.client_id)];
    if let Some(scope) = spec.scope { form.push(("scope", scope)); }
    let mut init_req = client.post(&spec.device_code_url).form(&form);
    if spec.accept_json { init_req = init_req.header("Accept", "application/json"); }
    let init = send_json(init_req, &format!("{} device authorization", spec.label), true).await?;

    let device_code = init.get("device_code").and_then(Value::as_str)
        .ok_or_else(|| format!("Missing device_code in {} response", spec.label))?.to_string();
    let user_code = init.get("user_code").and_then(Value::as_str).map(str::to_string);
    let uri = init.get("verification_uri_complete").or_else(|| init.get("verification_uri")).and_then(Value::as_str).map(str::to_string);
    let interval = init.get("interval").and_then(Value::as_u64).unwrap_or(5).max(spec.min_interval_secs);
    let expires_in = init.get("expires_in").and_then(Value::as_u64).unwrap_or(spec.default_expires_in);

    let view = new_pending_view(spec.platform, "device_code", uri.clone(), user_code, uri, Some(expires_in));
    let session_id = view.session_id.clone();
    let cancel = CancellationToken::new();
    register_session(view.clone(), cancel.clone());

    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(expires_in);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(interval)) => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return update_session_error(&session_id, format!("{} device code expired", spec.label));
            }
            let mut req = client.post(&spec.token_url).timeout(Duration::from_secs(25))
                .header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI/AccountSwitch")
                .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", device_code.as_str()), ("client_id", spec.client_id)]);
            if spec.accept_json { req = req.header("Accept", "application/json"); }
            let Ok(resp) = req.send().await else { continue };
            let status = resp.status();
            let Ok(val) = resp.text().await.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).ok_or(()) else { continue };
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                if matches!(err, "authorization_pending" | "slow_down") { continue; }
                return update_session_error(&session_id, format!("{} login failed: {err}", spec.label));
            }
            if !status.is_success() || val.get("access_token").and_then(Value::as_str).is_none() { continue; }
            finish_oauth_session(vault_root, &session_id, spec.platform, build_record(client, val).await).await;
            return;
        }
    });
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn callback_succeeds_while_idle_and_keepalive_sockets_are_open() {
        let cancel = CancellationToken::new();
        let (port, rx) = bind_loopback_callback(0, "/callback", "expected-state".into(), cancel)
            .await
            .unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], port));

        // 1. Open a speculative idle preconnect TCP socket and hold it open.
        let _idle = TcpStream::connect(addr).await.unwrap();

        // 2. Open an HTTP/1.1 keep-alive connection requesting /favicon.ico (404).
        let mut favicon = TcpStream::connect(addr).await.unwrap();
        favicon
            .write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n")
            .await
            .unwrap();
        let mut fav_resp = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), favicon.read_to_end(&mut fav_resp))
            .await
            .expect("favicon connection should close promptly with keep_alive(false)")
            .unwrap();
        assert!(String::from_utf8_lossy(&fav_resp).contains("404"));

        // 3. Deliver the real OAuth callback on a third connection while _idle is still open.
        let mut cb = TcpStream::connect(addr).await.unwrap();
        cb.write_all(b"GET /callback?code=auth-code-123&state=expected-state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut cb_resp = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), cb.read_to_end(&mut cb_resp))
            .await
            .expect("callback HTTP response should finish promptly")
            .unwrap();
        assert!(String::from_utf8_lossy(&cb_resp).contains("Authorization Completed"));

        let res = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .expect("callback receiver should resolve promptly")
            .unwrap()
            .unwrap();
        assert_eq!(res.code, "auth-code-123");
        assert_eq!(res.state.as_deref(), Some("expected-state"));
    }

    #[tokio::test]
    async fn cancel_aborts_even_when_idle_connection_is_held_open() {
        let cancel = CancellationToken::new();
        let (port, rx) = bind_loopback_callback(0, "/callback", "expected-state".into(), cancel.clone())
            .await
            .unwrap();
        let _idle = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], port)))
            .await
            .unwrap();

        cancel.cancel();

        let err = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .expect("cancellation should not block on idle connections")
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(err, "OAuth login cancelled");
    }
}
