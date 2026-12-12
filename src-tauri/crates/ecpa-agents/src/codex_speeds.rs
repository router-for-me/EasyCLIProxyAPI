use ecpa_core::management_api::{local_management_request, read_bounded_bytes};
use ecpa_core::{GuiConfigFile, MAX_CODEX_MODEL_CATALOG_BYTES};
use ecpa_model_catalog::codex_catalog::{CodexRuntimeModel, SpeedTiers};
use futures_util::{stream, StreamExt};
use reqwest::{Method, RequestBuilder};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const CLIENT_VERSION: &str = "0.169.0";
const MAX_ACCOUNTS: usize = 8;
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);

struct Account<'file> {
    name: &'file str,
    index: &'file str,
    account_id: Option<&'file str>,
}

fn active_account(file: &Value) -> Option<Account<'_>> {
    let provider = file.get("provider").or_else(|| file.get("type"))?.as_str()?;
    let name = file.get("name")?.as_str()?.trim();
    let index = file.get("auth_index")?.as_str()?.trim();
    if !provider.eq_ignore_ascii_case("codex") || !name.to_ascii_lowercase().ends_with(".json") || index.is_empty()
        || ["disabled", "unavailable", "runtime_only"].iter().any(|key| file[key] == true)
        || file.get("source").is_some_and(|source| source != "file")
        || ["account_type", "auth_kind"].iter().filter_map(|key| file[key].as_str())
            .any(|kind| kind.replace(['-', '_'], "").eq_ignore_ascii_case("apikey"))
    {
        return None;
    }
    let account_id = [file.pointer("/id_token/chatgpt_account_id"), file.get("chatgpt_account_id"), file.get("account_id")]
        .into_iter().flatten().filter_map(Value::as_str).map(str::trim).find(|id| !id.is_empty());
    Some(Account { name, index, account_id })
}

async fn request_json(request: RequestBuilder) -> Option<Value> {
    let response = request.send().await.ok()?.error_for_status().ok()?;
    let bytes = read_bounded_bytes(response, MAX_CODEX_MODEL_CATALOG_BYTES, "Codex metadata too large").await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn account_catalog(config: &GuiConfigFile, account: &Account<'_>) -> Option<HashMap<String, SpeedTiers>> {
    let mut headers = json!({
        "Authorization": "Bearer $TOKEN$", "Accept": "application/json",
        "Originator": "codex_cli_rs", "User-Agent": format!("codex_cli_rs/{CLIENT_VERSION}")
    });
    if let Some(id) = account.account_id { headers["Chatgpt-Account-Id"] = json!(id); }
    let request = local_management_request(config, Method::POST, "requests/api-call").ok()?.json(&json!({
        "method": "GET", "auth_index": account.index, "header": headers,
        "url": format!("https://chatgpt.com/backend-api/codex/models?client_version={CLIENT_VERSION}")
    }));
    let response = request_json(request).await?;
    if response["status_code"] != 200 { return None; }
    let catalog: Value = serde_json::from_str(response["body"].as_str()?).ok()?;
    Some(catalog["models"].as_array()?.iter().filter_map(|model| {
        let slug = model["slug"].as_str()?.trim().to_ascii_lowercase();
        Some((slug, SpeedTiers::from_model(model)?))
    }).collect())
}

type Routes = HashMap<String, Option<SpeedTiers>>;

async fn account_routes(config: &GuiConfigFile, account: Account<'_>, candidates: &Routes) -> Option<Routes> {
    let request = local_management_request(config, Method::GET, "credentials/models").ok()?.query(&[("name", account.name)]);
    let response = request_json(request).await?;
    let mut routes: Routes = response["models"].as_array()?.iter()
        .filter_map(|model| model["id"].as_str()).map(|id| id.trim().to_ascii_lowercase())
        .filter_map(|id| candidates.get(&id).map(|tiers| (id, tiers.clone()))).collect();
    if routes.is_empty() { return Some(routes); }
    if let Some(catalog) = account_catalog(config, &account).await {
        for (id, tiers) in &mut routes {
            if let Some(live) = catalog.get(id).or_else(|| catalog.get(id.rsplit_once('/')?.1)) {
                *tiers = Some(live.clone());
            }
        }
    }
    Some(routes)
}

async fn discover(config: &GuiConfigFile, candidates: &Routes) -> Option<Routes> {
    let request = local_management_request(config, Method::GET, "credentials").ok()?;
    let response = request_json(request).await?;
    let files = response["files"].as_array().or_else(|| response.as_array())?;
    let mut seen = HashSet::new();
    let accounts: Vec<_> = files.iter().filter_map(active_account).filter(|account| seen.insert(account.index)).collect();
    if accounts.len() > MAX_ACCOUNTS { return None; }
    let requests: Vec<_> = accounts.into_iter().map(|account| account_routes(config, account, candidates)).collect();
    let mut lookups = stream::iter(requests).buffered(3);
    let mut shared = Routes::new();
    while let Some(routes) = lookups.next().await {
        for (slug, tiers) in routes? {
            shared.entry(slug).and_modify(|common| match (common.as_mut(), &tiers) {
                (Some(current), Some(other)) => current.intersect(other),
                _ => *common = None,
            }).or_insert(tiers);
        }
    }
    Some(shared)
}

pub(crate) async fn enrich(config: &GuiConfigFile, runtime: &mut [CodexRuntimeModel], client: &[CodexRuntimeModel]) {
    let mut candidates: Routes = runtime.iter().filter(|model| model.owned_by_openai && model.speed_tiers.is_none())
        .map(|model| (model.slug.to_ascii_lowercase(), None)).collect();
    for model in client {
        if let Some(fallback) = candidates.get_mut(&model.slug.to_ascii_lowercase()) {
            *fallback = model.speed_tiers.clone();
        }
    }
    candidates.retain(|_, tiers| tiers.as_ref().is_none_or(|tiers| !tiers.is_empty()));
    if candidates.is_empty() { return; }
    let Ok(Some(mut routes)) = tokio::time::timeout(DISCOVERY_TIMEOUT, discover(config, &candidates)).await else { return };
    for model in runtime.iter_mut().filter(|model| model.speed_tiers.is_none()) {
        model.speed_tiers = routes.remove(&model.slug.to_ascii_lowercase()).flatten();
    }
}
