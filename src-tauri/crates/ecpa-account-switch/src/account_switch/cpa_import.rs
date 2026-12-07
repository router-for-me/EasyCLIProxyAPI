use super::adapters::common::{
    extract_openai_jwt_claims, json_nested_str, json_str, parse_expiry_timestamp,
};
use super::types::{
    compute_fingerprint, now_millis, token_prefix, AccountRecord, AccountSource,
    CpaImportCandidate, CpaImportSelection, ImportBatchResult, PlatformCredentials,
    SwitchPlatformId, PLATFORM_SPECS,
};
use super::vault::AccountVault;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn resolve_local_cpa_oauth_dir() -> Result<PathBuf, String> {
    let base = ecpa_core::core_base_dir()?;
    let cfg = base.join("cpa-core").join("config.yaml");
    if let Some(dir) = fs::read_to_string(&cfg).ok()
        .and_then(|r| serde_norway::from_str::<serde_norway::Value>(&r).ok())
        .and_then(|y| y.get("auth-dir").or_else(|| y.get("auth_dir"))?.as_str().map(str::trim).filter(|v| !v.is_empty()).map(PathBuf::from))
        .map(|p| if p.is_absolute() { p } else { cfg.parent().unwrap_or(&base).join(p) })
        .filter(|p| p.is_dir())
    {
        return Ok(dir);
    }
    Ok(base.join("oauth"))
}

pub(crate) fn detect_cpa_platform(file_name: &str, root: &Value) -> Option<SwitchPlatformId> {
    let declared = json_nested_str(root, &["metadata", "attributes"], &["type", "provider", "platform"])
        .unwrap_or_default().to_ascii_lowercase().replace('_', "-");
    if matches!(declared.as_str(), "vertex" | "meta" | "muse") { return None; }
    if let Some(s) = PLATFORM_SPECS.iter().find(|s| s.cpa_aliases.contains(&declared.as_str())) {
        return Some(s.id);
    }
    let lower = file_name.to_ascii_lowercase();
    if lower.contains("codex") { return Some(SwitchPlatformId::Codex); }
    PLATFORM_SPECS.iter().find(|s| s.cpa_file_prefixes.iter().any(|p| lower.starts_with(p))).map(|s| s.id)
}

pub(crate) fn parse_cpa_credential_json(
    file_name: &str, root: &Value, forced_platform: Option<SwitchPlatformId>, source: AccountSource,
) -> Result<AccountRecord, String> {
    let platform = forced_platform
        .or_else(|| detect_cpa_platform(file_name, root))
        .ok_or_else(|| format!("Unrecognized or unsupported credential platform in {file_name}"))?;
    let c = ["token", "tokens", "oauth", "credentials", "metadata", "attributes", "user"];
    let access_token = json_nested_str(root, &c, &["access_token", "accessToken", "oauth_token", "oauthToken"]);
    let refresh_token = json_nested_str(root, &c, &["refresh_token", "refreshToken"]);
    let id_token = json_nested_str(root, &c, &["id_token", "idToken"]);
    let api_key = json_nested_str(root, &c, &["api_key", "apiKey", "ide_token", "ideToken", "OPENAI_API_KEY"]);
    if access_token.is_none() && refresh_token.is_none() && api_key.is_none() {
        return Err(format!("No usable OAuth token or API key found in {file_name}"));
    }
    let jwt = extract_openai_jwt_claims(id_token.as_deref(), access_token.as_deref());
    let email = json_nested_str(root, &c, &["email", "email_address", "emailAddress", "user_email"]).or(jwt.email);
    let account_id = json_nested_str(root, &c, &["account_id", "accountId", "chatgpt_account_id", "user_id", "userId", "sub", "subject", "organization_uuid"]).or(jwt.account_id);
    let organization_id = json_nested_str(root, &c, &["organization_id", "organizationId", "org_id", "team_id", "teamId"]);
    let project_id = json_nested_str(root, &c, &["project_id", "projectId", "cloudaicompanionProject"]);
    let domain = json_nested_str(root, &c, &["domain"]).or_else(|| (platform == SwitchPlatformId::Kimi).then(|| {
        let text = format!("{file_name} {}", json_str(root, &["type", "base_url", "base-url"]).unwrap_or_default()).to_ascii_lowercase();
        if text.contains("kimi-ai") || text.contains("kimi.ai") { "ai" } else { "com" }.to_string()
    }));
    let api_server_url = json_nested_str(root, &c, &["api_server_url", "apiServerUrl", "base_url", "base-url"]);
    let plan_type = json_nested_str(root, &c, &["plan_type", "planType", "plan", "subscription_tier"]).or(jwt.plan_type);

    let plan_expires_at = [
        "plan_expires_at", "planExpiresAt", "subscription_active_until", "subscriptionActiveUntil",
        "subscription_expires_at", "subscriptionExpiresAt", "account_expires_at", "accountExpiresAt",
    ].iter().find_map(|k| parse_expiry_timestamp(root.get(*k)))
        .or_else(|| root.get("credentials").and_then(|cr| parse_expiry_timestamp(cr.get("planExpiresAt").or_else(|| cr.get("plan_expires_at")))))
        .or(jwt.plan_expires_at);
    let expires_at = ["expires_at", "expiresAt", "expired", "expiry"]
        .iter().find_map(|k| parse_expiry_timestamp(root.get(*k)))
        .or_else(|| root.get("token").and_then(|t| parse_expiry_timestamp(t.get("expiry").or_else(|| t.get("expires_at")))))
        .or_else(|| root.get("tokens").and_then(|t| parse_expiry_timestamp(t.get("expires_at"))))
        .or(jwt.expires_at);

    let label = json_str(root, &["label", "name", "display_name", "displayName"])
        .or_else(|| email.clone()).or_else(|| account_id.clone())
        .unwrap_or_else(|| Path::new(file_name).file_stem().and_then(|v| v.to_str()).unwrap_or(platform.display_name()).to_string());
    let fp = compute_fingerprint(platform, &[
        email.as_deref(), account_id.as_deref(),
        token_prefix(refresh_token.as_deref(), 24), token_prefix(api_key.as_deref(), 24), token_prefix(access_token.as_deref(), 24),
    ]);

    let mut extra = HashMap::from([("sourceFile".to_string(), Value::String(file_name.to_string()))]);
    if let Some(t) = json_str(root, &["type", "provider"]) { extra.insert("cpaType".into(), Value::String(t)); }
    for (dst, keys) in [("client_id", &["client_id", "clientId"][..]), ("client_secret", &["client_secret", "clientSecret"][..])] {
        if let Some(v) = json_nested_str(root, &c, keys) { extra.insert(dst.into(), Value::String(v)); }
    }
    Ok(AccountRecord::new(platform, source, label, email, account_id.clone(), plan_type, fp, PlatformCredentials {
        access_token, refresh_token, id_token, api_key,
        token_type: json_nested_str(root, &c, &["token_type", "tokenType"]),
        scope: json_nested_str(root, &c, &["scope", "scopes"]),
        expires_at, plan_expires_at, account_id, organization_id, project_id, domain, api_server_url, extra,
        ..Default::default()
    }))
}

pub(crate) fn preview_cpa_oauth_dir(
    vault: &AccountVault, oauth_dir: &Path, platform_filter: Option<SwitchPlatformId>,
) -> Result<Vec<CpaImportCandidate>, String> {
    if !oauth_dir.is_dir() { return Ok(Vec::new()); }
    let mut existing_by_fp: HashMap<(SwitchPlatformId, String), String> = HashMap::new();
    for p in SwitchPlatformId::ALL.into_iter().filter(|p| platform_filter.is_none_or(|f| f == *p)) {
        for r in vault.list_records(p).unwrap_or_default() {
            existing_by_fp.insert((p, r.fingerprint), r.id);
        }
    }
    let mut candidates = Vec::new();
    for path in fs::read_dir(oauth_dir)
        .map_err(|e| format!("Failed to scan CPA oauth directory {}: {e}", oauth_dir.display()))?
        .flatten().map(|e| e.path())
    {
        if !path.is_file() || path.extension().and_then(|v| v.to_str()) != Some("json") { continue; }
        let file_name = path.file_name().and_then(|v| v.to_str()).unwrap_or_default().to_string();
        let Some(value) = fs::read_to_string(&path).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()) else { continue };
        let Ok(parsed) = parse_cpa_credential_json(&file_name, &value, None, AccountSource::CpaImport) else { continue };
        if platform_filter.is_some_and(|f| f != parsed.platform) { continue; }
        let existing = existing_by_fp.get(&(parsed.platform, parsed.fingerprint.clone())).cloned();
        candidates.push(CpaImportCandidate {
            file_name, file_path: path.to_string_lossy().into_owned(),
            platform: parsed.platform, label: parsed.label, email: parsed.email,
            account_id: parsed.account_id, fingerprint: parsed.fingerprint,
            action: if existing.is_some() { "update" } else { "import" }.into(),
            existing_account_id: existing,
        });
    }
    candidates.sort_by(|a, b| a.platform.as_str().cmp(b.platform.as_str()).then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase())));
    Ok(candidates)
}

fn finish_batch_import(
    vault: &AccountVault, records: Vec<(String, AccountRecord)>, mut skipped: usize, mut errors: Vec<String>,
) -> Result<ImportBatchResult, String> {
    let (names, to_upsert): (Vec<String>, Vec<AccountRecord>) = records.into_iter().unzip();
    let actives = vault.get_all_active_account_ids().unwrap_or_default();
    let (mut imported, mut updated) = (0usize, 0usize);
    let mut accounts = Vec::with_capacity(names.len());
    for (name, outcome) in names.into_iter().zip(vault.upsert_batch(to_upsert)?) {
        match outcome {
            Ok((saved, is_new)) => {
                if is_new { imported += 1; } else { updated += 1; }
                accounts.push(saved.to_summary(actives.get(saved.platform.as_str()).map(String::as_str)));
            }
            Err(err) => {
                skipped += 1;
                errors.push(if name.is_empty() { err } else { format!("{name}: {err}") });
            }
        }
    }
    Ok(ImportBatchResult { imported, updated, skipped, errors, accounts })
}

pub(crate) fn import_cpa_selections(vault: &AccountVault, selections: Vec<CpaImportSelection>) -> Result<ImportBatchResult, String> {
    let (mut records, mut skipped, mut errors) = (Vec::with_capacity(selections.len()), 0, Vec::new());
    for sel in selections {
        let (file_name, value) = if let Some(raw) = sel.raw_json {
            (sel.file_name.unwrap_or_else(|| "cpa-credential.json".into()), raw)
        } else if let Some(path_str) = sel.file_path {
            let path = PathBuf::from(&path_str);
            let name = sel.file_name.unwrap_or_else(|| path.file_name().and_then(|v| v.to_str()).unwrap_or("credential.json").into());
            match fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|r| serde_json::from_str::<Value>(&r).map_err(|e| e.to_string())) {
                Ok(parsed) => (name, parsed),
                Err(err) => { skipped += 1; errors.push(format!("{name}: {err}")); continue; }
            }
        } else { skipped += 1; continue; };
        match parse_cpa_credential_json(&file_name, &value, sel.platform, AccountSource::CpaImport) {
            Ok(rec) => records.push((file_name, rec)),
            Err(err) => { skipped += 1; errors.push(err); }
        }
    }
    finish_batch_import(vault, records, skipped, errors)
}

pub(crate) fn import_json_payload(vault: &AccountVault, platform: SwitchPlatformId, payload: &str) -> Result<ImportBatchResult, String> {
    let parsed: Value = serde_json::from_str(payload.trim()).map_err(|e| format!("Invalid JSON payload: {e}"))?;
    let items: Vec<Value> = if let Some(arr) = parsed.as_array() { arr.clone() }
        else if let Some(arr) = parsed.get("accounts").and_then(Value::as_array) { arr.clone() }
        else if parsed.is_object() { vec![parsed] }
        else { return Err("Expected a JSON object or an array of accounts".into()); };

    let (mut records, mut skipped, mut errors) = (Vec::with_capacity(items.len()), 0, Vec::new());
    for (idx, item) in items.into_iter().enumerate() {
        let res = if item.get("credentials").is_some() && item.get("platform").is_some() {
            serde_json::from_value::<AccountRecord>(item).map(|mut rec| {
                rec.platform = platform;
                rec.source = AccountSource::JsonImport;
                if rec.fingerprint.is_empty() {
                    rec.fingerprint = compute_fingerprint(platform, &[
                        rec.email.as_deref(), rec.account_id.as_deref(),
                        rec.credentials.refresh_token.as_deref(), rec.credentials.access_token.as_deref(),
                    ]);
                }
                rec
            }).map_err(|e| format!("Entry #{}: {e}", idx + 1))
        } else {
            parse_cpa_credential_json(&format!("import-{}.json", idx + 1), &item, Some(platform), AccountSource::JsonImport)
        };
        match res {
            Ok(rec) => records.push((String::new(), rec)),
            Err(err) => { skipped += 1; errors.push(err); }
        }
    }
    finish_batch_import(vault, records, skipped, errors)
}

pub(crate) fn export_json_payload(vault: &AccountVault, platform: SwitchPlatformId, account_ids: Option<Vec<String>>) -> Result<String, String> {
    let mut records = vault.list_records(platform)?;
    if let Some(ids) = account_ids.filter(|l| !l.is_empty()) {
        records.retain(|r| ids.iter().any(|id| id == &r.id));
    }
    serde_json::to_string_pretty(&serde_json::json!({
        "format": "easycliproxyapi-account-switch-v1",
        "platform": platform.as_str(),
        "exportedAt": now_millis(),
        "accounts": records,
    }))
    .map_err(|e| format!("Failed to serialize exported accounts: {e}"))
}
