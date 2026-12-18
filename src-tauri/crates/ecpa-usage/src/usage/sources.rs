//! Labels for the usage Source column, matched by auth_index against current metadata.
use std::{sync::OnceLock, time::Instant};
use super::*;

const SOURCE_CACHE_TTL: Duration = Duration::from_secs(15);
const SOURCE_CACHE_FAILURE_TTL: Duration = Duration::from_secs(3);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Source { label: String, provider: String }

#[derive(Clone)]
pub(super) struct Snapshot { scope: String, oauth: Option<HashMap<String, Source>>, providers: Option<HashMap<String, Source>> }

fn snapshot_cache() -> &'static Mutex<HashMap<String, (Instant, Snapshot)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Snapshot)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn field<'a>(value: &'a Value, names: &[&str]) -> &'a str {
    names.iter().filter_map(|n| value.get(*n)?.as_str()).map(str::trim).find(|v| !v.is_empty()).unwrap_or("")
}

fn credentials(value: &Value) -> Option<HashMap<String, Source>> {
    Some(value.get("files")?.as_array()?.iter().filter_map(|f| {
        let id = field(f, &["auth_index", "auth-index"]);
        (!id.is_empty()).then(|| (id.into(), Source { label: field(f, &["note", "name", "email"]).into(), provider: field(f, &["provider", "type"]).into() }))
    }).collect())
}

fn provider_label(_kind: &str, group: &Value, key: &Value) -> String {
    let note = [field(key, &["note"]), field(group, &["note"])].into_iter().find(|s| !s.is_empty()).unwrap_or("");
    if !note.is_empty() { return note.to_string(); }
    if let Ok(mut url) = reqwest::Url::parse(field(group, &["base-url", "base_url"])) {
        let _ = url.set_username(""); let _ = url.set_password(None);
        url.set_query(None); url.set_fragment(None);
        return url.to_string();
    }
    "—".to_string()
}

fn providers(value: &Value) -> Option<HashMap<String, Source>> {
    let mut out = HashMap::new();
    for (kind, groups) in value.as_object()? {
        if groups.is_null() { continue; }
        for group in groups.as_array()? {
            let empty = Vec::new();
            let keys = match group.get("keys") { None | Some(Value::Null) => &empty, Some(v) => v.as_array()? };
            for key in if keys.is_empty() { vec![group] } else { keys.iter().collect() } {
                let id = field(key, &["auth_index", "auth-index"]);
                if !id.is_empty() { out.insert(id.into(), Source { label: provider_label(kind, group, key), provider: kind.clone() }); }
            }
        }
    }
    Some(out)
}

fn api_remark_locator(record: &Value) -> crate::ApiAccessRemarkLocator {
    fn norm(v: &Value) -> Option<Value> {
        match v {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::Array(a) if a.is_empty() => None,
            Value::Array(a) => Some(Value::Array(a.iter().map(|v| norm(v).unwrap_or(Value::Null)).collect())),
            Value::Object(o) => {
                let s: BTreeMap<_, _> = o.iter().filter_map(|(k, v)| norm(v).map(|v| (k.clone(), v))).collect();
                (!s.is_empty()).then(|| serde_json::to_value(s).unwrap())
            }
            _ => Some(v.clone()),
        }
    }
    let api_keys = record.get("keys").or_else(|| record.get("api-key-entries")).and_then(Value::as_array)
        .map(|a| a.iter().map(|k| field(k, &["api-key", "apiKey"]).into()).collect())
        .unwrap_or_else(|| vec![field(record, &["api-key", "apiKey"]).into()]);
    let mut id = record.clone();
    if let Some(o) = id.as_object_mut() {
        for k in ["name", "api-key", "apiKey", "api-key-entries", "keys", "base-url", "baseUrl", "disabled", "auth-index", "authIndex", "auth_index", "test-model", "testModel"] { o.remove(k); }
        if o.get("priority").and_then(Value::as_i64) == Some(0) { o.remove("priority"); }
        if o.get("websockets").and_then(Value::as_bool) == Some(false) { o.remove("websockets"); }
        if let Some(Value::Array(a)) = o.get_mut("excluded-models") { a.retain(|v| v.as_str().is_none_or(|s| s.trim() != "*")); }
        if let Some(Value::Array(a)) = o.get_mut("models") {
            for m in a {
                if let Some(t) = m.get_mut("thinking").and_then(Value::as_object_mut) {
                    for (from, to) in [("zero_allowed", "zero-allowed"), ("dynamic_allowed", "dynamic-allowed")] {
                        if let Some(v) = t.remove(from) { t.entry(to).or_insert(v); }
                    }
                }
            }
        }
    }
    crate::ApiAccessRemarkLocator {
        provider_name: field(record, &["name"]).into(),
        base_url: field(record, &["base-url", "baseUrl"]).into(),
        api_keys,
        config_identity: serde_json::to_string(&norm(&id).unwrap_or(serde_json::json!({}))).unwrap(),
    }
}

fn local_api_remark(config: &GuiConfigFile, kind: &str, group: &Value, key: &Value) -> Option<String> {
    let section = crate::usage_provider_section(kind)?;
    let mut row = group.clone();
    if section != "openai-compatibility" {
        let o = row.as_object_mut()?;
        o.remove("name"); o.remove("keys");
        if let Some(k) = key.as_object() { o.extend(k.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone()))); }
    }
    let found = [&row, group].into_iter().find_map(|rec| {
        let q = crate::ApiAccessRemarkQuery { provider_section: section.into(), locator: api_remark_locator(rec) };
        crate::app_settings::resolve_api_access_remark(config, &q).ok().flatten()
    });
    found.filter(|r| !r.is_empty())
}

async fn fetch_json(config: &GuiConfigFile, path: &str) -> Option<Value> {
    let req = match super::usage_target() {
        Some(t) => t.request(reqwest::Method::GET, path).ok()?,
        None => management_http_client().ok()?.get(management_endpoint(config, path).ok()?)
            .header("Authorization", management_authorization(config).ok()?),
    };
    req.timeout(Duration::from_secs(3)).send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

pub(super) async fn fetch(config: &GuiConfigFile) -> Snapshot {
    let scope = hash_text(&management_endpoint(config, "").unwrap_or_default());
    let tag = super::usage_target().map(|t| format!("remote:{}", t.usage_id()))
        .unwrap_or_else(|| format!("local:{scope}:{}", management_authorization(config).unwrap_or_default()));
    let key = hash_text(&format!("{tag}|{}", serde_json::to_string(&config.api_access_remarks).unwrap_or_default()));
    let now = Instant::now();
    if let Ok(cache) = snapshot_cache().lock() {
        if let Some((exp, snap)) = cache.get(&key) { if now < *exp { return snap.clone(); } }
    }
    let (oauth, api_keys) = tokio::join!(fetch_json(config, "credentials"), fetch_json(config, "config/api-keys"));
    let mut prov = api_keys.as_ref().and_then(providers);
    if let (Some(val), Some(srcs)) = (api_keys.as_ref().and_then(Value::as_object), prov.as_mut()) {
        for (kind, groups) in val {
            for group in groups.as_array().into_iter().flatten() {
                for k in group.get("keys").and_then(Value::as_array).into_iter().flatten() {
                    if !field(k, &["note"]).is_empty() || !field(group, &["note"]).is_empty() { continue; }
                    if let Some(note) = local_api_remark(config, kind, group, k)
                        .or_else(|| config.api_access_remark_for_source(kind, field(k, &["api-key", "api_key"])).map(str::to_string))
                    {
                        if let Some(src) = srcs.get_mut(field(k, &["auth_index", "auth-index"])) { src.label = note; }
                    }
                }
            }
        }
    }
    let snap = Snapshot { scope, oauth: oauth.as_ref().and_then(credentials), providers: prov };
    let ttl = if snap.oauth.is_some() || snap.providers.is_some() { SOURCE_CACHE_TTL } else { SOURCE_CACHE_FAILURE_TTL };
    if let Ok(mut cache) = snapshot_cache().lock() {
        if cache.len() >= 32 { cache.retain(|_, (exp, _)| *exp > now); }
        cache.insert(key, (Instant::now() + ttl, snap.clone()));
    }
    snap
}

pub(super) fn resolve(connection: &Connection, snapshot: Snapshot) -> Result<HashMap<String, Source>, String> {
    let (mut result, mut table_ok) = (HashMap::new(), false);
    for (kind, incoming) in [("oauth", snapshot.oauth), ("providers", snapshot.providers)] {
        let read = || connection.query_row("SELECT payload FROM usage_source_snapshots WHERE scope=?1 AND kind=?2", params![snapshot.scope, kind], |r| r.get::<_, String>(0)).optional();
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
                connection.execute("INSERT INTO usage_source_snapshots(scope, kind, payload) VALUES (?1, ?2, ?3) ON CONFLICT(scope, kind) DO UPDATE SET payload=excluded.payload", params![snapshot.scope, kind, payload])
                    .map_err(|_| "Failed to cache usage source metadata".to_string())?;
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
    analysis.upstreams.retain_mut(|e| {
        let Some(src) = e.category.key.strip_prefix("auth:").and_then(|id| sources.get(id)) else { return false; };
        e.category.label = src.label.clone(); e.provider = src.provider.clone();
        true
    });
    let mut groups: BTreeMap<String, Vec<UsageUpstream>> = BTreeMap::new();
    for e in std::mem::take(&mut analysis.upstreams) { groups.entry(e.category.label.clone()).or_default().push(e); }
    analysis.upstreams = groups.into_values().map(|mut es| {
        let mut keys: Vec<_> = es.iter().map(|e| e.category.key.clone()).collect();
        keys.sort(); keys.dedup();
        let mut comb = es.remove(0);
        for e in es {
            comb.category.requests += e.category.requests; comb.category.failures += e.category.failures; comb.category.tokens += e.category.tokens;
            if comb.provider != e.provider { comb.provider.clear(); }
        }
        if keys.len() > 1 { comb.category.key = format!("group:{}", serde_json::to_string(&keys).expect("string keys serialize")); }
        comb
    }).collect();
}

pub(super) fn apply_events(page: &mut UsageEventPage, sources: &HashMap<String, Source>, config: &GuiConfigFile) {
    for r in &mut page.items {
        r.source_display = if let Some(s) = sources.get(r.auth_index.trim()) { s.label.clone() }
            else if r.auth_type == "oauth" { usage_source_display(config, &r.provider, &r.source) }
            else { r.provider.clone() };
    }
}

#[cfg(test)]
mod tests;
