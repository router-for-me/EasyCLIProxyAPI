//! Labels for the usage Source column, matched by auth_index against current metadata.
use std::{sync::OnceLock, time::Instant};
use super::*;

const SOURCE_CACHE_TTL: Duration = Duration::from_secs(15);
const SOURCE_CACHE_FAILURE_TTL: Duration = Duration::from_secs(3);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Source { label: String, provider: String }

#[derive(Clone)]
pub(super) struct Snapshot {
    scope: String,
    oauth: Option<HashMap<String, Source>>,
    providers: Option<HashMap<String, Source>>,
}

fn snapshot_cache() -> &'static Mutex<HashMap<String, (Instant, Snapshot)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Snapshot)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn field<'a>(value: &'a Value, names: &[&str]) -> &'a str {
    names.iter().filter_map(|n| value.get(*n)?.as_str()).map(str::trim).find(|v| !v.is_empty()).unwrap_or("")
}

fn credentials(value: &Value) -> Option<HashMap<String, Source>> {
    let mut result = HashMap::new();
    for file in value.get("files")?.as_array()? {
        let id = field(file, &["auth_index", "auth-index"]);
        if !id.is_empty() {
            result.insert(id.to_string(), Source {
                label: field(file, &["note", "name", "email"]).to_string(),
                provider: field(file, &["provider", "type"]).to_string(),
            });
        }
    }
    Some(result)
}

fn provider_label(_kind: &str, group: &Value, key: &Value) -> String {
    let note = field(key, &["note"]);
    let note = if note.is_empty() { field(group, &["note"]) } else { note };
    if !note.is_empty() { return note.to_string(); }
    if let Ok(mut url) = reqwest::Url::parse(field(group, &["base-url", "base_url"])) {
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return url.to_string();
    }
    "—".to_string()
}

fn providers(value: &Value) -> Option<HashMap<String, Source>> {
    let mut result = HashMap::new();
    for (kind, groups) in value.as_object()? {
        if groups.is_null() { continue; }
        for group in groups.as_array()? {
            let empty = Vec::new();
            let keys = match group.get("keys") { None | Some(Value::Null) => &empty, Some(v) => v.as_array()? };
            let entries: Vec<&Value> = if keys.is_empty() { vec![group] } else { keys.iter().collect() };
            for key in entries {
                let id = field(key, &["auth_index", "auth-index"]);
                if !id.is_empty() {
                    result.insert(id.to_string(), Source { label: provider_label(kind, group, key), provider: kind.clone() });
                }
            }
        }
    }
    Some(result)
}

fn api_remark_locator(record: &Value) -> crate::ApiAccessRemarkLocator {
    fn normalize(v: &Value) -> Option<Value> {
        match v {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::Array(a) if a.is_empty() => None,
            Value::Array(a) => Some(Value::Array(a.iter().map(|v| normalize(v).unwrap_or(Value::Null)).collect())),
            Value::Object(o) => {
                let sorted: BTreeMap<_, _> = o.iter().filter_map(|(k, v)| normalize(v).map(|v| (k.clone(), v))).collect();
                (!sorted.is_empty()).then(|| serde_json::to_value(sorted).unwrap())
            }
            _ => Some(v.clone()),
        }
    }
    let api_keys = record.get("keys").or_else(|| record.get("api-key-entries")).and_then(Value::as_array)
        .map(|a| a.iter().map(|k| field(k, &["api-key", "apiKey"]).to_string()).collect())
        .unwrap_or_else(|| vec![field(record, &["api-key", "apiKey"]).to_string()]);
    let mut identity = record.clone();
    if let Some(o) = identity.as_object_mut() {
        for k in ["name", "api-key", "apiKey", "api-key-entries", "keys", "base-url", "baseUrl", "disabled", "auth-index", "authIndex", "auth_index", "test-model", "testModel"] {
            o.remove(k);
        }
        if o.get("priority").and_then(Value::as_i64) == Some(0) { o.remove("priority"); }
        if o.get("websockets").and_then(Value::as_bool) == Some(false) { o.remove("websockets"); }
        if let Some(Value::Array(a)) = o.get_mut("excluded-models") {
            a.retain(|v| v.as_str().is_none_or(|s| s.trim() != "*"));
        }
        if let Some(Value::Array(a)) = o.get_mut("models") {
            for m in a {
                if let Some(t) = m.get_mut("thinking").and_then(Value::as_object_mut) {
                    for (from, to) in [("zero_allowed", "zero-allowed"), ("dynamic_allowed", "dynamic-allowed")] {
                        if let Some(v) = t.remove(from) { t.entry(to.to_string()).or_insert(v); }
                    }
                }
            }
        }
    }
    crate::ApiAccessRemarkLocator {
        provider_name: field(record, &["name"]).into(),
        base_url: field(record, &["base-url", "baseUrl"]).into(),
        api_keys,
        config_identity: serde_json::to_string(&normalize(&identity).unwrap_or(serde_json::json!({}))).unwrap(),
    }
}

fn local_api_remark(config: &GuiConfigFile, kind: &str, group: &Value, key: &Value) -> Option<String> {
    let section = crate::usage_provider_section(kind)?;
    let mut row = group.clone();
    if section != "openai-compatibility" {
        let o = row.as_object_mut()?;
        o.remove("name");
        o.remove("keys");
        if let Some(k) = key.as_object() {
            o.extend(k.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    for record in [&row, group] {
        let query = crate::ApiAccessRemarkQuery { provider_section: section.into(), locator: api_remark_locator(record) };
        let remark = crate::app_settings::resolve_api_access_remark(config, &query).ok()?;
        if !remark.is_empty() { return Some(remark); }
    }
    None
}

async fn fetch_json(config: &GuiConfigFile, path: &str) -> Option<Value> {
    let req = match super::usage_target() {
        Some(target) => target.request(reqwest::Method::GET, path).ok()?,
        None => management_http_client().ok()?.get(management_endpoint(config, path).ok()?)
            .header("Authorization", management_authorization(config).ok()?),
    };
    req.timeout(Duration::from_secs(3)).send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

pub(super) async fn fetch(config: &GuiConfigFile) -> Snapshot {
    let scope = hash_text(&management_endpoint(config, "").unwrap_or_default());
    let target_tag = super::usage_target()
        .map(|t| format!("remote:{}", t.usage_id()))
        .unwrap_or_else(|| format!("local:{scope}:{}", management_authorization(config).unwrap_or_default()));
    let cache_key = hash_text(&format!("{target_tag}|{}", serde_json::to_string(&config.api_access_remarks).unwrap_or_default()));
    let now = Instant::now();
    if let Ok(cache) = snapshot_cache().lock() {
        if let Some((exp, snap)) = cache.get(&cache_key) {
            if now < *exp { return snap.clone(); }
        }
    }
    let (oauth, api_keys) = tokio::join!(fetch_json(config, "credentials"), fetch_json(config, "config/api-keys"));
    let mut provider_sources = api_keys.as_ref().and_then(providers);
    if let (Some(value), Some(sources)) = (api_keys.as_ref().and_then(Value::as_object), provider_sources.as_mut()) {
        for (kind, groups) in value {
            for group in groups.as_array().into_iter().flatten() {
                for key in group.get("keys").and_then(Value::as_array).into_iter().flatten() {
                    if !field(key, &["note"]).is_empty() || !field(group, &["note"]).is_empty() { continue; }
                    if let Some(note) = local_api_remark(config, kind, group, key)
                        .or_else(|| config.api_access_remark_for_source(kind, field(key, &["api-key", "api_key"])).map(str::to_string))
                    {
                        if let Some(src) = sources.get_mut(field(key, &["auth_index", "auth-index"])) { src.label = note; }
                    }
                }
            }
        }
    }
    let snapshot = Snapshot { scope, oauth: oauth.as_ref().and_then(credentials), providers: provider_sources };
    let ttl = if snapshot.oauth.is_some() || snapshot.providers.is_some() { SOURCE_CACHE_TTL } else { SOURCE_CACHE_FAILURE_TTL };
    if let Ok(mut cache) = snapshot_cache().lock() {
        if cache.len() >= 32 { cache.retain(|_, (exp, _)| *exp > now); }
        cache.insert(cache_key, (Instant::now() + ttl, snapshot.clone()));
    }
    snapshot
}

pub(super) fn resolve(connection: &Connection, snapshot: Snapshot) -> Result<HashMap<String, Source>, String> {
    let mut result = HashMap::new();
    let mut table_ok = false;
    for (kind, incoming) in [("oauth", snapshot.oauth), ("providers", snapshot.providers)] {
        let read = || connection.query_row(
            "SELECT payload FROM usage_source_snapshots WHERE scope=?1 AND kind=?2",
            params![snapshot.scope, kind], |r| r.get::<_, String>(0),
        ).optional();
        let existing = match read() {
            Ok(v) => v,
            Err(_) if !table_ok => {
                connection.execute_batch("CREATE TABLE IF NOT EXISTS usage_source_snapshots (scope TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(scope, kind))")
                    .map_err(|_| "Failed to initialize usage source metadata".to_string())?;
                table_ok = true;
                read().map_err(|_| "Failed to read usage source metadata".to_string())?
            }
            Err(_) => return Err("Failed to read usage source metadata".to_string()),
        };
        let entries = if let Some(entries) = incoming {
            let ordered: BTreeMap<_, _> = entries.iter().collect();
            let payload = serde_json::to_string(&ordered).map_err(|_| "Failed to encode usage source metadata".to_string())?;
            if existing.as_deref() != Some(payload.as_str()) {
                connection.execute(
                    "INSERT INTO usage_source_snapshots(scope, kind, payload) VALUES (?1, ?2, ?3) ON CONFLICT(scope, kind) DO UPDATE SET payload=excluded.payload",
                    params![snapshot.scope, kind, payload],
                ).map_err(|_| "Failed to cache usage source metadata".to_string())?;
            }
            entries
        } else {
            existing.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
        };
        result.extend(entries);
    }
    Ok(result)
}

pub(super) fn apply_analysis(analysis: &mut UsageAnalysis, sources: &HashMap<String, Source>) {
    analysis.upstreams.retain_mut(|entry| {
        let Some(src) = entry.category.key.strip_prefix("auth:").and_then(|id| sources.get(id)) else { return false; };
        entry.category.label = src.label.clone();
        entry.provider = src.provider.clone();
        true
    });
    let mut groups: BTreeMap<String, Vec<UsageUpstream>> = BTreeMap::new();
    for entry in std::mem::take(&mut analysis.upstreams) {
        groups.entry(entry.category.label.clone()).or_default().push(entry);
    }
    analysis.upstreams = groups.into_values().map(|mut entries| {
        let mut keys: Vec<String> = entries.iter().map(|e| e.category.key.clone()).collect();
        keys.sort();
        keys.dedup();
        let mut combined = entries.remove(0);
        for entry in entries {
            combined.category.requests += entry.category.requests;
            combined.category.failures += entry.category.failures;
            combined.category.tokens += entry.category.tokens;
            if combined.provider != entry.provider { combined.provider.clear(); }
        }
        if keys.len() > 1 {
            combined.category.key = format!("group:{}", serde_json::to_string(&keys).expect("string keys serialize"));
        }
        combined
    }).collect();
}

pub(super) fn apply_events(page: &mut UsageEventPage, sources: &HashMap<String, Source>, config: &GuiConfigFile) {
    for record in &mut page.items {
        record.source_display = if let Some(src) = sources.get(record.auth_index.trim()) {
            src.label.clone()
        } else if record.auth_type == "oauth" {
            usage_source_display(config, &record.provider, &record.source)
        } else {
            record.provider.clone()
        };
    }
}

#[cfg(test)]
mod tests;
