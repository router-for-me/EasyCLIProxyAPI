use super::{
    check_revision, check_status, config_etag, Profile, RemoteCpaState, RemoteError, Selection,
    Target, TargetRemarks,
};
use crate::{CoreProcessState, GuiConfigState};
use reqwest::{header, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_norway::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CONFIG_ROUTE: &str = "config.yaml";
const LOCAL_YAML_ETAG_PREFIX: &str = "\"local-yaml-sha256:";
const LOCAL_FALLBACK_PROBE_ATTEMPTS: usize = 3;
const LOCAL_FALLBACK_PROBE_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyRemark { key: String, remark: String }

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DocumentError {
    StartCore, RestartRequired, TargetChanged, Unavailable,
    Unsupported, ReadOnly, Rejected, Conflict, VerifyRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DocumentSource { ManagementApi, LocalYamlFallback }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    pub(crate) yaml: String,
    pub(crate) etag: Option<String>,
    remarks: Vec<KeyRemark>,
    remarks_unavailable: bool,
    source: DocumentSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_file_path: Option<String>,
}

impl Document {
    fn new(yaml: String, etag: Option<String>, source: DocumentSource, local_file_path: Option<String>) -> Self {
        Self { yaml, etag, remarks: Vec::new(), remarks_unavailable: false, source, local_file_path }
    }
    fn local_fallback(yaml: String, path: &Path) -> Self {
        let etag = Some(local_file_etag(&yaml));
        Self::new(yaml, etag, DocumentSource::LocalYamlFallback, Some(crate::path_to_string(path)))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveResult {
    document: Option<Document>,
    restart_required: bool,
    sync_failed: bool,
    remarks_failed: bool,
    readback_changed: bool,
}

fn local_config_path() -> Result<PathBuf, DocumentError> {
    crate::core_install_dir().map_err(|_| DocumentError::Unavailable).map(|d| d.join(crate::CORE_CONFIG_FILE))
}

fn local_file_etag(yaml: &str) -> String { format!("{LOCAL_YAML_ETAG_PREFIX}{}\"", crate::sha256_bytes(yaml.as_bytes())) }
fn is_local_file_etag(etag: &str) -> bool { etag.starts_with(LOCAL_YAML_ETAG_PREFIX) && etag.ends_with('"') }

fn local_management_target(config: &crate::GuiConfigFile) -> Result<Target, DocumentError> {
    let key = crate::management_plaintext_key(config).map_err(|_| DocumentError::Unavailable)?;
    let endpoint = crate::management_endpoint(config, "").map_err(|_| DocumentError::Unavailable)?;
    Target::new(endpoint.strip_suffix("/v8/management/").ok_or(DocumentError::Unavailable)?, key)
        .map_err(|_| DocumentError::Unavailable)
}

fn check_local_listener_restart(process: &CoreProcessState, selection: &mut Selection) -> Result<(), DocumentError> {
    if let Some(pending_pid) = selection.config_listener_restart_pid {
        if crate::current_core_status(Some(process), None).map_err(|_| DocumentError::Unavailable)?.process_id == Some(pending_pid) {
            return Err(DocumentError::RestartRequired);
        }
        selection.config_listener_restart_pid = None;
    }
    Ok(())
}

fn read_local_remarks(app: &crate::runtime::AppHandle) -> Result<Vec<KeyRemark>, String> {
    Ok(app.state::<GuiConfigState>().snapshot()?.api_keys.into_iter()
        .filter(|e| !e.remark.is_empty()).map(|e| KeyRemark { key: e.key, remark: e.remark }).collect())
}

fn apply_remarks(result: Result<Vec<KeyRemark>, String>, doc: &mut Document) {
    match result { Ok(remarks) => doc.remarks = remarks, Err(_) => doc.remarks_unavailable = true }
}

fn read_local_yaml_document_at(app: Option<&crate::runtime::AppHandle>, path: &Path) -> Result<Document, DocumentError> {
    let _file_guard = crate::lock_core_config_file().map_err(|_| DocumentError::Unavailable)?;
    if !path.is_file() { return Err(DocumentError::Unavailable); }
    let mut doc = Document::local_fallback(std::fs::read_to_string(path).map_err(|_| DocumentError::Unavailable)?, path);
    if let Some(app) = app { apply_remarks(read_local_remarks(app), &mut doc); }
    Ok(doc)
}

fn resolve_local_running_core(
    app: &crate::runtime::AppHandle, selection: &mut Selection, missing_gui_err: DocumentError,
) -> Result<(crate::GuiConfigFile, u32), DocumentError> {
    let gui = app.try_state::<GuiConfigState>().ok_or(missing_gui_err)?;
    let process = app.try_state::<CoreProcessState>().ok_or(DocumentError::StartCore)?;
    check_local_listener_restart(process.inner(), selection)?;
    let config = gui.snapshot().map_err(|_| DocumentError::Unavailable)?;
    let pid = crate::current_core_status(Some(process.inner()), Some(config.port))
        .ok().filter(|s| s.ready).and_then(|s| s.process_id).ok_or(DocumentError::StartCore)?;
    Ok((config, pid))
}

fn selected_target(app: &crate::runtime::AppHandle, selection: &mut Selection, revision: u32) -> Result<(Target, Option<u32>), DocumentError> {
    check_revision(selection, revision).map_err(|_| DocumentError::TargetChanged)?;
    match &selection.profile {
        Ok(Profile::Remote { endpoint, key }) => Target::new(endpoint, key).map(|t| (t, None)).map_err(|_| DocumentError::Unavailable),
        Ok(Profile::Local) => {
            let (config, pid) = resolve_local_running_core(app, selection, DocumentError::StartCore)?;
            local_management_target(&config).map(|t| (t, Some(pid)))
        }
        Err(_) => Err(DocumentError::Unavailable),
    }
}

pub(crate) async fn read_yaml(target: &Target) -> Result<Document, DocumentError> {
    let response = target.send(Method::GET, CONFIG_ROUTE, None).await.map_err(|_| DocumentError::Unavailable)?;
    check_status(response.status()).map_err(|e| if e == RemoteError::Unsupported { DocumentError::Unsupported } else { DocumentError::Unavailable })?;
    let etag = config_etag(&response).ok().and_then(|v| v.to_str().ok().map(str::to_owned));
    let bytes = response.bytes().await.map_err(|_| DocumentError::Unavailable)?;
    let yaml = String::from_utf8(bytes.to_vec()).map_err(|_| DocumentError::Unsupported)?;
    Ok(Document::new(yaml, etag, DocumentSource::ManagementApi, None))
}

fn read_remarks(app: &crate::runtime::AppHandle, state: &RemoteCpaState, target: &Target, local: bool, doc: &Document) -> Result<Vec<KeyRemark>, String> {
    if local { return read_local_remarks(app); }
    let remarks = TargetRemarks::load(&TargetRemarks::path(state, target)?)?;
    Ok(parse_settings(&doc.yaml)?.api_keys.into_iter().filter_map(|key| {
        Some(KeyRemark { remark: remarks.client_keys.get(&crate::sha256_bytes(key.as_bytes()))?.clone(), key })
    }).collect())
}

fn parse_settings(yaml: &str) -> Result<crate::CoreConfigSettings, String> {
    crate::core_config_settings_from_value(&crate::parse_settings_document(yaml).map_err(|_| "Invalid configuration YAML")?)
}

fn validated_remark_updates<'a>(keys: &[String], updates: &'a [KeyRemark]) -> Result<Vec<&'a KeyRemark>, String> {
    let filtered: Vec<_> = updates.iter().filter(|e| keys.contains(&e.key)).collect();
    for entry in &filtered { crate::validate_api_key_remark(&entry.remark)?; }
    Ok(filtered)
}

fn save_local_remarks(app: &crate::runtime::AppHandle, keys: &[String], updates: &[KeyRemark]) -> Result<(), String> {
    let updates = validated_remark_updates(keys, updates)?;
    if updates.is_empty() { return Ok(()); }
    app.state::<GuiConfigState>().update(|config| {
        if updates.iter().any(|u| !config.api_keys.iter().any(|e| e.key == u.key)) {
            return Err("Client key metadata is out of date".into());
        }
        for entry in &mut config.api_keys {
            if let Some(u) = updates.iter().find(|u| entry.key == u.key) { entry.remark.clone_from(&u.remark); }
        }
        Ok(())
    })?;
    Ok(())
}

fn save_remarks(app: &crate::runtime::AppHandle, state: &RemoteCpaState, target: &Target, local: bool, keys: &[String], updates: &[KeyRemark]) -> Result<(), String> {
    if local { return save_local_remarks(app, keys, updates); }
    let updates = validated_remark_updates(keys, updates)?;
    if updates.is_empty() { return Ok(()); }
    let path = TargetRemarks::path(state, target)?;
    let mut remarks = TargetRemarks::load(&path)?;
    for entry in updates {
        let hash = crate::sha256_bytes(entry.key.as_bytes());
        if entry.remark.is_empty() { remarks.client_keys.remove(&hash); } else { remarks.client_keys.insert(hash, entry.remark.clone()); }
    }
    remarks.save(&path)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn read_cpa_config_document(
    app: crate::runtime::AppHandle, state: crate::runtime::State<'_, RemoteCpaState>, revision: u32,
) -> Result<Document, DocumentError> {
    let target_mode = {
        let mut selection = state.selection.lock().await;
        check_revision(&selection, revision).map_err(|_| DocumentError::TargetChanged)?;
        match &selection.profile {
            Ok(Profile::Remote { endpoint, key }) => Ok(Target::new(endpoint, key).map_err(|_| DocumentError::Unavailable)?),
            Ok(Profile::Local) => Err(resolve_local_running_core(&app, &mut selection, DocumentError::StartCore)?.0),
            Err(_) => return Err(DocumentError::Unavailable),
        }
    };
    let document = match target_mode {
        Ok(target) => {
            let mut doc = read_yaml(&target).await?;
            apply_remarks(read_remarks(&app, &state, &target, false, &doc), &mut doc);
            doc
        }
        Err(config) => {
            let api_result = match local_management_target(&config) {
                Ok(target) => read_yaml(&target).await.map(|mut doc| {
                    apply_remarks(read_remarks(&app, &state, &target, true, &doc), &mut doc);
                    doc
                }),
                Err(error) => Err(error),
            };
            match api_result {
                Ok(doc) => doc,
                Err(error @ (DocumentError::Unavailable | DocumentError::Unsupported)) => local_config_path()
                    .and_then(|path| read_local_yaml_document_at(Some(&app), &path))
                    .map_err(|_| error)?,
                Err(error) => return Err(error),
            }
        }
    };
    let mut selection = state.selection.lock().await;
    if selection.revision == revision { selection.config_verification_revision = None; }
    Ok(document)
}

fn plaintext_override(key: Option<String>) -> String {
    key.filter(|k| !crate::is_hashed_management_secret_key(k)).unwrap_or_default()
}

fn local_changes(before: &str, after: &str) -> Result<(bool, Option<String>), DocumentError> {
    let parse_map = |s: &str| serde_norway::from_str::<Value>(s).ok().and_then(|v| v.as_mapping().cloned()).ok_or(DocumentError::Rejected);
    let (before, after) = (parse_map(before)?, parse_map(after)?);
    let restart = [
        (&["server", "host"][..], &["host"][..]), (&["server", "port"], &["port"]),
        (&["server", "tls"], &["tls"]), (&["server", "commercial-mode"], &["commercial-mode"]),
    ].into_iter().any(|(path, legacy)| {
        crate::nested_yaml_value(&before, path).or_else(|| crate::nested_yaml_value(&before, legacy))
            != crate::nested_yaml_value(&after, path).or_else(|| crate::nested_yaml_value(&after, legacy))
    });
    let before_key = crate::extract_core_management_secret_key(&before).map_err(|_| DocumentError::Rejected)?;
    let after_key = crate::extract_core_management_secret_key(&after).map_err(|_| DocumentError::Rejected)?;
    Ok((restart, (before_key != after_key).then(|| plaintext_override(after_key))))
}

fn local_fallback_changes(before: &str, after: &str) -> Result<(bool, Option<String>), DocumentError> {
    let after_val: Value = serde_norway::from_str(after).map_err(|_| DocumentError::Rejected)?;
    let after_key = crate::extract_core_management_secret_key(after_val.as_mapping().ok_or(DocumentError::Rejected)?)
        .map_err(|_| DocumentError::Rejected)?;
    let valid_before = serde_norway::from_str::<Value>(before).ok().and_then(|v| v.as_mapping().cloned())
        .is_some_and(|m| crate::extract_core_management_secret_key(&m).is_ok());
    if valid_before { local_changes(before, after) } else { Ok((true, Some(plaintext_override(after_key)))) }
}

fn validate_local_management_key_policy(key_override: Option<&str>, after_key: Option<&str>) -> Result<(), DocumentError> {
    for key in [key_override, after_key.filter(|k| !crate::is_hashed_management_secret_key(k))] {
        if let Some(key) = key.filter(|k| !k.is_empty()) {
            crate::validate_strong_management_secret_key(key).map_err(|_| DocumentError::Rejected)?;
        }
    }
    Ok(())
}

fn sync_local_gui_after_write(
    app: &crate::runtime::AppHandle, settings: Result<&crate::CoreConfigSettings, ()>, key_override: Option<&str>, emit_event: bool,
) -> bool {
    let mut sync_failed = settings
        .and_then(|s| app.state::<GuiConfigState>().sync_core_settings_internal(s, None, true, true, key_override).map_err(|_| ()))
        .is_err();
    if let Some(cache) = app.try_state::<crate::AgentConfigStatusCache>() { sync_failed |= cache.clear().is_err(); }
    if emit_event { let _ = app.emit(crate::CONFIG_FILES_CHANGED_EVENT, ()); }
    sync_failed
}

// An ambiguous edit must not reach the running kernel, even when saving
// directly through the management API (which can reload before the watcher).
fn validate_client_key_change(before: &str, after: &str) -> Result<(), DocumentError> {
    let document = crate::parse_settings_document(after).map_err(|_| DocumentError::Rejected)?;
    if crate::client_keys_need_conversion(&document) || (parse_settings(before).is_ok_and(|s| !s.api_keys.is_empty())
        && !crate::core_config_settings_from_value(&document).is_ok_and(|s| s.api_keys_configured))
    {
        return Err(DocumentError::Rejected);
    }
    Ok(())
}

fn apply_local_fallback_write(config_path: &Path, etag: &str, yaml: &str) -> Result<(String, crate::CoreConfigSettings, bool, Option<String>, bool), DocumentError> {
    let _file_guard = crate::lock_core_config_file().map_err(|_| DocumentError::Unavailable)?;
    if !config_path.is_file() { return Err(DocumentError::Unavailable); }
    let before_yaml = std::fs::read_to_string(config_path).map_err(|_| DocumentError::Unavailable)?;
    if local_file_etag(&before_yaml) != etag { return Err(DocumentError::Conflict); }
    let changed = before_yaml != yaml;
    if changed { validate_client_key_change(&before_yaml, yaml)?; }
    let settings = parse_settings(yaml).map_err(|_| DocumentError::Rejected)?;
    let (restart_required, key_override) = if changed { local_fallback_changes(&before_yaml, yaml)? } else { (false, None) };
    validate_local_management_key_policy(key_override.as_deref(), settings.management_secret_key.as_deref())?;
    if changed { crate::write_core_config_if_changed(config_path, yaml).map_err(|_| DocumentError::Unavailable)?; }
    let saved_yaml = std::fs::read_to_string(config_path).map_err(|_| DocumentError::Unavailable)?;
    Ok((saved_yaml, settings, restart_required, key_override, changed))
}

async fn probe_local_management_api(target: &Target) -> Option<Document> {
    for attempt in 0..LOCAL_FALLBACK_PROBE_ATTEMPTS {
        if attempt > 0 { tokio::time::sleep(LOCAL_FALLBACK_PROBE_DELAY).await; }
        if let Ok(doc) = read_yaml(target).await { return Some(doc); }
    }
    None
}

async fn save_local_yaml_fallback(
    app: &crate::runtime::AppHandle, selection: &mut Selection, revision: u32, etag: &str, yaml: String, remarks: &[KeyRemark],
) -> Result<SaveResult, DocumentError> {
    if !selection.is_local() { return Err(DocumentError::Unavailable); }
    if selection.config_verification_revision == Some(revision) { return Err(DocumentError::VerifyRequired); }
    let (_, local_pid) = resolve_local_running_core(app, selection, DocumentError::Unavailable)?;
    let config_path = local_config_path()?;
    let (saved_yaml, settings, restart_required, key_override, changed) = apply_local_fallback_write(&config_path, etag, &yaml)?;
    let sync_failed = if changed {
        selection.keys_etag = None;
        if restart_required { selection.config_listener_restart_pid = Some(local_pid); }
        sync_local_gui_after_write(app, Ok(&settings), key_override.as_deref(), true)
    } else { false };
    let remarks_failed = !remarks.is_empty() && save_local_remarks(app, &settings.api_keys, remarks).is_err();
    let probed = if !restart_required {
        match app.try_state::<GuiConfigState>().and_then(|g| g.snapshot().ok()).and_then(|c| local_management_target(&c).ok()) {
            Some(target) => probe_local_management_api(&target).await,
            None => None,
        }
    } else { None };
    let mut document = probed.unwrap_or_else(|| Document::local_fallback(saved_yaml, &config_path));
    apply_remarks(read_local_remarks(app), &mut document);
    Ok(SaveResult { document: Some(document), restart_required, sync_failed, remarks_failed, readback_changed: false })
}

pub(crate) async fn put_yaml(target: &Target, etag: &str, yaml: String) -> Result<Option<header::HeaderValue>, DocumentError> {
    let response = target.request(Method::PUT, CONFIG_ROUTE).map_err(|_| DocumentError::Unavailable)?
        .header(header::IF_MATCH, etag).header(header::CONTENT_TYPE, "application/yaml").body(yaml)
        .send().await.map_err(|_| DocumentError::VerifyRequired)?;
    match response.status() {
        StatusCode::OK | StatusCode::NO_CONTENT => Ok(config_etag(&response).ok()),
        StatusCode::PRECONDITION_FAILED => Err(DocumentError::Conflict),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY | StatusCode::PAYLOAD_TOO_LARGE => Err(DocumentError::Rejected),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(DocumentError::Unavailable),
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Err(DocumentError::Unsupported),
        _ => Err(DocumentError::VerifyRequired),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_cpa_config_document(
    app: crate::runtime::AppHandle, state: crate::runtime::State<'_, RemoteCpaState>,
    revision: u32, etag: String, yaml: String, remarks: Vec<KeyRemark>,
) -> Result<SaveResult, DocumentError> {
    let mut selection = state.selection.lock().await;
    check_revision(&selection, revision).map_err(|_| DocumentError::TargetChanged)?;
    let yaml = if selection.is_local() {
        let gui = app.state::<GuiConfigState>().snapshot().map_err(|_| DocumentError::Unavailable)?;
        crate::core_config::restore_usage_retention(&yaml, gui.redis_usage_queue_retention_seconds)
            .map_err(|_| DocumentError::Rejected)?.unwrap_or(yaml)
    } else { yaml };
    if is_local_file_etag(&etag) {
        return save_local_yaml_fallback(&app, &mut selection, revision, &etag, yaml, &remarks).await;
    }
    let (target, local_pid) = selected_target(&app, &mut selection, revision)?;
    let local = local_pid.is_some();
    if selection.config_verification_revision == Some(revision) { return Err(DocumentError::VerifyRequired); }
    let before = read_yaml(&target).await?;
    let current_etag = before.etag.as_deref().ok_or(DocumentError::ReadOnly)?;
    if current_etag != etag { return Err(DocumentError::Conflict); }
    let changed = before.yaml != yaml;
    if changed { validate_client_key_change(&before.yaml, &yaml)?; }
    let (restart_required, key_override) = if changed && local { local_changes(&before.yaml, &yaml)? } else { (false, None) };
    if local { validate_local_management_key_policy(key_override.as_deref(), None)?; }
    let (mut sync_failed, mut readback_changed) = (false, false);
    let mut document = if changed {
        let saved_etag = put_yaml(&target, current_etag, yaml).await.map_err(|err| {
            if matches!(err, DocumentError::VerifyRequired) { selection.config_verification_revision = Some(revision); }
            err
        })?;
        selection.keys_etag = None;
        if restart_required { selection.config_listener_restart_pid = local_pid; }
        let replacement = key_override.as_deref().filter(|k| !k.is_empty()).and_then(|k| Target::new(target.endpoint.as_str(), k).ok());
        let mut readback = read_yaml(replacement.as_ref().unwrap_or(&target)).await.ok();
        let replacement_verified = replacement.is_some() && readback.is_some();
        if readback.is_none() && replacement.is_some() { readback = read_yaml(&target).await.ok(); }
        readback_changed = saved_etag.as_ref().and_then(|v| v.to_str().ok())
            .zip(readback.as_ref().and_then(|v| v.etag.as_deref())).is_some_and(|(s, r)| s != r);
        if local {
            let settings = match &readback { Some(v) => parse_settings(&v.yaml), None => crate::read_installed_core_config_settings() };
            let effective = settings.as_ref().ok().and_then(|s| {
                if readback_changed && key_override.is_some() && !replacement_verified {
                    match s.management_secret_key.as_deref() {
                        Some(k) if !crate::is_hashed_management_secret_key(k) => None,
                        _ => Some(""),
                    }
                } else { key_override.as_deref() }
            });
            sync_failed = sync_local_gui_after_write(&app, settings.as_ref().map_err(|_| ()), effective, false);
        }
        if readback.is_none() { selection.config_verification_revision = Some(revision); }
        readback
    } else { Some(before) };
    let remarks_failed = !remarks.is_empty() && (readback_changed || match &document {
        Some(v) => parse_settings(&v.yaml),
        None if local => crate::read_installed_core_config_settings(),
        None => Err(String::new()),
    }.and_then(|s| save_remarks(&app, &state, &target, local, &s.api_keys, &remarks)).is_err());
    if let Some(value) = &mut document { apply_remarks(read_remarks(&app, &state, &target, local, value), value); }
    Ok(SaveResult { document, restart_required, sync_failed, remarks_failed, readback_changed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn read_headers(socket: &mut TcpStream) -> String {
        let mut req = Vec::new();
        loop {
            let mut chunk = [0; 1024];
            let n = socket.read(&mut chunk).await.unwrap();
            assert_ne!(n, 0);
            req.extend_from_slice(&chunk[..n]);
            if req.windows(4).any(|b| b == b"\r\n\r\n") { return String::from_utf8(req).unwrap(); }
        }
    }

    #[test]
    fn local_connection_changes_keep_or_replace_the_cached_plaintext() {
        let prev = "server: {port: 8317}\nmanagement: {secret-key: '$2a$old'}\n";
        for (next, expected) in [
            (prev.to_string(), (false, None)),
            (prev.replace("8317", "8318"), (true, None)),
            (prev.replace("$2a$old", "new-plaintext"), (false, Some("new-plaintext".into()))),
            (prev.replace("$2a$old", "$2b$new"), (false, Some(String::new()))),
            ("server: {port: 8317}\n".to_string(), (false, Some(String::new()))),
        ] {
            assert_eq!(local_changes(prev, &next).unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn weak_etag_is_read_only_and_interrupted_write_is_uncertain() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = Target::new(&format!("http://{}/prefix/", listener.local_addr().unwrap()), "test-key").unwrap();
        let strong = format!("\"{}\"", "a".repeat(64));
        let expected = strong.clone();
        let server = tokio::spawn(async move {
            for method in ["GET", "PUT"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let req = read_headers(&mut socket).await;
                assert!(req.starts_with(&format!("{method} /prefix/v8/management/config.yaml ")) && req.contains("authorization: Bearer test-key\r\n"));
                if method == "GET" {
                    let res = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nETag: W/{expected}\r\nContent-Length: 3\r\n\r\n{{}}\n");
                    socket.write_all(res.as_bytes()).await.unwrap();
                } else {
                    assert!(req.contains(&format!("if-match: {expected}\r\n")) && req.contains("content-type: application/yaml\r\n"));
                }
            }
        });
        let doc = read_yaml(&target).await.unwrap();
        assert_eq!((doc.yaml.as_str(), doc.etag.is_none()), ("{}\n", true));
        assert_eq!(put_yaml(&target, &strong, "{}\n".into()).await, Err(DocumentError::VerifyRequired));
        server.await.unwrap();
    }

    #[test]
    fn local_yaml_fallback_reads_and_saves_remote_control_and_secret_key() {
        let dir = crate::unique_test_temp_path("config-doc-local-fallback");
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.yaml");
        let initial = "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  allow-remote: false\n  secret-key: '$2a$10$existinghash'\n";
        std::fs::write(&config_path, initial).unwrap();
        let doc = read_local_yaml_document_at(None, &config_path).unwrap();
        let etag = doc.etag.unwrap();
        assert!(doc.source == DocumentSource::LocalYamlFallback && doc.yaml == initial && is_local_file_etag(&etag));
        assert!(doc.local_file_path.as_deref().is_some_and(|p| p.ends_with("config.yaml")));

        let updated = "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  allow-remote: true\n  secret-key: webui-recovered-secret\n";
        for bad in ["invalid: [".to_string(), updated.replace("webui-recovered-secret", "bad\u{0007}key")] {
            assert_eq!(apply_local_fallback_write(&config_path, &etag, &bad).err(), Some(DocumentError::Rejected));
        }
        let (saved_yaml, settings, restart_required, key_override, changed) = apply_local_fallback_write(&config_path, &etag, updated).unwrap();
        assert!(changed && !restart_required && saved_yaml == updated);
        assert_eq!((key_override.as_deref(), settings.management_secret_key.as_deref()), (Some("webui-recovered-secret"), Some("webui-recovered-secret")));
        assert_eq!(apply_local_fallback_write(&config_path, &etag, initial).err(), Some(DocumentError::Conflict));
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), updated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_fallback_recovers_corrupted_baseline_yaml() {
        let dir = crate::unique_test_temp_path("config-doc-corrupt-fallback");
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.yaml");
        std::fs::write(&config_path, "config-version: 8\nmanagement: [broken\n").unwrap();
        let etag = read_local_yaml_document_at(None, &config_path).unwrap().etag.unwrap();
        let fixed = "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  allow-remote: true\n  secret-key: webui-fixed-key\n";
        let (saved_yaml, _, restart_required, key_override, changed) = apply_local_fallback_write(&config_path, &etag, fixed).unwrap();
        assert!(changed && restart_required && key_override.as_deref() == Some("webui-fixed-key") && saved_yaml == fixed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn probe_local_management_api_retries_and_recovers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = Target::new(&format!("http://{}", listener.local_addr().unwrap()), "webui-new-key").unwrap();
        let strong = format!("\"{}\"", "b".repeat(64));
        let expected_etag = strong.clone();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                read_headers(&mut socket).await;
                let res = if attempt == 0 {
                    "HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_string()
                } else {
                    let body = "config-version: 8\nmanagement:\n  allow-remote: true\n";
                    format!("HTTP/1.1 200 OK\r\nConnection: close\r\nETag: {expected_etag}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                };
                socket.write_all(res.as_bytes()).await.unwrap();
            }
        });
        let recovered = probe_local_management_api(&target).await.unwrap();
        assert_eq!((recovered.source, recovered.etag.as_deref()), (DocumentSource::ManagementApi, Some(strong.as_str())));
        assert!(recovered.yaml.contains("allow-remote: true"));
        server.await.unwrap();
    }

    #[test]
    fn config_document_requires_explicit_key_removal() {
        let before = "access: {api-keys: [existing]}";
        for next in ["server: {}", "auth: {providers: {config-api-key: {api-keys: [legacy]}}}", "access: {api-keys: null}", "access: {api-keys: ['']}"] {
            assert!(matches!(validate_client_key_change(before, next), Err(DocumentError::Rejected)));
        }
        for next in ["access: {api-keys: []}", "access: {api-keys: [new-key]}"] {
            assert!(validate_client_key_change(before, next).is_ok());
        }
    }
}
