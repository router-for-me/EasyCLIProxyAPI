use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock, Mutex},
    time::Duration,
};
use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use ecpa_core::model_capabilities::{canonical_model_tail, find_model_capabilities, normalized_model_tail, ModelCapabilities};
use super::{db_err, load_usage_cost_groups_for_query, query_vec, run_usage_task, usage_database_path, with_usage_database, UsageQuery, UsageRecord};
#[cfg(test)]
use super::UsageSqlFilter;

pub(super) const TOKENS_PER_PRICE_UNIT: f64 = 1_000_000.0;
pub(super) const LONG_CONTEXT_INPUT_TOKEN_THRESHOLD: u64 = 272_000;
pub(super) const GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD: u64 = 200_000;
pub(super) const GROK_47_MODEL_SQL: &str = "(LOWER(TRIM(model)) = 'grok-4.7' OR LOWER(TRIM(model)) LIKE 'grok-4.7-%' OR LOWER(TRIM(model)) LIKE '%/grok-4.7' OR LOWER(TRIM(model)) LIKE '%/grok-4.7-%')";
const BUNDLED_MODEL_PRICE_CATALOG: &str = include_str!("../../../../resources/model_prices.json");
pub(super) const MODEL_PRICE_SYNC_URL: &str = "https://models.dev/api.json";
pub(super) const LITELLM_PRICE_SYNC_URL: &str = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const MODEL_PRICE_SYNC_MAX_BYTES: usize = 16 * 1024 * 1024;
const MODEL_PRICE_SYNC_ATTEMPTS: usize = 2;
const MODEL_CAPABILITY_SYNC_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

static MODEL_PRICE_EPOCH: AtomicU64 = AtomicU64::new(1);
static MODEL_PRICE_INDEX_CACHE: LazyLock<Mutex<HashMap<PathBuf, (i64, u64, Arc<ModelPriceIndex>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static BUNDLED_PRICE_INDEX: LazyLock<Result<Arc<ModelPriceIndex>, String>> = LazyLock::new(|| {
    Ok(Arc::new(ModelPriceIndex::from_map(parse_model_price_catalog(BUNDLED_MODEL_PRICE_CATALOG, "builtin", 0)?)))
});
static CATALOG_HTTP_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder().user_agent("EasyCLIProxyAPI/0.2.97").connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(60)).build()
        .map_err(|e| format!("Failed to create capability synchronization client: {e}"))
});

pub(super) fn bump_model_price_cache() { MODEL_PRICE_EPOCH.fetch_add(1, Ordering::AcqRel); }

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    pub(super) model: String, pub prompt: f64, pub completion: f64, pub cache_read: f64, pub cache_creation: f64,
    pub(super) prompt_configured: bool, pub(super) completion_configured: bool,
    pub(super) cache_read_configured: bool, pub(super) cache_creation_configured: bool,
    pub(super) source: String, pub(super) source_model_id: String, pub(super) updated_at_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelPriceCatalog { schema_version: u8, #[serde(default)] updated_at: String, models: HashMap<String, CatalogModelPrice> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogModelPrice {
    input_per_1_m: f64, output_per_1_m: f64,
    #[serde(default)] cache_read_per_1_m: Option<f64>, #[serde(default)] cache_creation_per_1_m: Option<f64>,
}

#[derive(Clone, Serialize)]
pub(super) struct UsageRecordCost { pub(super) total: f64, pub(super) pricing_model: String }

#[derive(Clone, Default)]
pub(super) struct CostTokens {
    pub(super) input: u64, pub(super) output: u64, pub(super) cache_read: u64, pub(super) cache_creation: u64,
    pub(super) long_input: u64, pub(super) long_output: u64, pub(super) long_cache_read: u64, pub(super) long_cache_creation: u64,
}

impl CostTokens {
    pub(super) fn add_assign(&mut self, o: &Self) {
        self.input = self.input.saturating_add(o.input); self.output = self.output.saturating_add(o.output);
        self.cache_read = self.cache_read.saturating_add(o.cache_read); self.cache_creation = self.cache_creation.saturating_add(o.cache_creation);
        self.long_input = self.long_input.saturating_add(o.long_input); self.long_output = self.long_output.saturating_add(o.long_output);
        self.long_cache_read = self.long_cache_read.saturating_add(o.long_cache_read); self.long_cache_creation = self.long_cache_creation.saturating_add(o.long_cache_creation);
    }
}

pub(super) struct UsageCostGroup {
    pub(super) model: String, pub(super) alias: String, pub(super) service_tier: String, pub(super) response_service_tier: String,
    pub(super) executor_type: String, pub(super) provider: String, pub(super) auth_type: String,
    pub(super) requests: u64, pub(super) tokens: CostTokens, pub(super) total_tokens: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsagePricing {
    pub(super) rows: Vec<UsagePriceRow>, pub(super) total_cost: f64,
    pub(super) total_requests: u64, pub(super) priced_requests: u64, pub(super) saved_prices: usize,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsagePriceRow {
    pub(super) priced_requests: u64,
    pub(super) model: String, pub(super) requests: u64, pub(super) input_tokens: u64, pub(super) output_tokens: u64,
    pub(super) cache_read_tokens: u64, pub(super) cache_creation_tokens: u64, pub(super) total_tokens: u64,
    pub(super) estimated_cost: f64, pub(super) price: Option<ModelPrice>,
    // A stored manual rate can differ from the rate used for the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) manual_price: Option<ModelPrice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelPriceSyncResult { pub(super) imported: usize }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelPriceSyncPreview {
    pub(super) source: String, pub(super) source_url: String, pub(super) matches: Vec<ModelPrice>, pub(super) unmatched: Vec<String>,
}

#[derive(Clone, Copy)]
enum MatchMode { Any, AutoOnly, ManualOnly }

impl MatchMode {
    fn accepts(self, p: &ModelPrice) -> bool {
        match self { Self::Any => true, Self::AutoOnly => p.source != "manual", Self::ManualOnly => p.source == "manual" }
    }
}

pub(super) struct ModelPriceIndex {
    pub(super) prices: HashMap<String, ModelPrice>,
    lower: HashMap<String, Vec<String>>,
    tail: HashMap<String, Vec<String>>,
    normalized_tails: Vec<(String, String)>,
}

impl ModelPriceIndex {
    pub(super) fn from_map(prices: HashMap<String, ModelPrice>) -> Self {
        let cap = prices.len();
        let (mut lower, mut tail, mut normalized_tails) = (HashMap::<String, Vec<String>>::with_capacity(cap), HashMap::<String, Vec<String>>::with_capacity(cap), Vec::with_capacity(cap));
        for k in prices.keys() {
            lower.entry(k.to_ascii_lowercase()).or_default().push(k.clone());
            tail.entry(canonical_model_tail(k)).or_default().push(k.clone());
            let norm = normalized_model_tail(k);
            if !norm.is_empty() { normalized_tails.push((norm, k.clone())); }
        }
        normalized_tails.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Self { prices, lower, tail, normalized_tails }
    }
    fn unique_in<'a>(&'a self, map: &HashMap<String, Vec<String>>, key: &str, mode: MatchMode) -> Option<&'a ModelPrice> {
        let mut hit = None;
        for exact in map.get(key)? {
            if let Some(p) = self.prices.get(exact).filter(|p| mode.accepts(p)) {
                if hit.is_some() { return None; }
                hit = Some(p);
            }
        }
        hit
    }
    fn find_exact(&self, model: &str, mode: MatchMode) -> Option<&ModelPrice> {
        let model = model.trim();
        if model.is_empty() { return None; }
        self.prices.get(model).filter(|p| mode.accepts(p))
            .or_else(|| self.unique_in(&self.lower, &model.to_ascii_lowercase(), mode))
            .or_else(|| self.unique_in(&self.tail, &canonical_model_tail(model), mode))
    }
    fn find_with_prefix(&self, model: &str) -> Option<&ModelPrice> {
        if let Some(p) = self.find_exact(model, MatchMode::Any) { return Some(p); }
        let tail = normalized_model_tail(model);
        self.normalized_tails.iter().find_map(|(k, exact)| {
            (tail.starts_with(k.as_str()) && tail.as_bytes().get(k.len()) == Some(&b'-')).then(|| self.prices.get(exact)).flatten()
        })
    }
    pub(super) fn resolve<'a>(&self, model: &'a str, alias: &'a str) -> Option<(&'a str, &ModelPrice)> {
        if let Some(p) = self.find_exact(model, MatchMode::AutoOnly) { return Some((model, p)); }
        if let Some(p) = bundled_price_index().ok().and_then(|b| b.find_exact(model, MatchMode::Any)) { return Some((model, p)); }
        [model, alias].into_iter().find_map(|c| self.find_exact(c, MatchMode::ManualOnly).map(|p| (model, p)))
    }
}

pub(super) fn bundled_price_index() -> Result<&'static Arc<ModelPriceIndex>, String> { BUNDLED_PRICE_INDEX.as_ref().map_err(Clone::clone) }
pub(super) fn bundled_model_prices() -> Result<HashMap<String, ModelPrice>, String> { Ok(bundled_price_index()?.prices.clone()) }
#[cfg(test)]
pub(super) fn official_model_price(model: &str) -> Option<ModelPrice> { bundled_price_index().ok()?.find_with_prefix(model).cloned() }

fn find_exact_in_map<'a>(prices: &'a HashMap<String, ModelPrice>, model: &str, accepts: impl Fn(&ModelPrice) -> bool) -> Option<&'a ModelPrice> {
    let model = model.trim();
    if model.is_empty() { return None; }
    if let Some(p) = prices.get(model).filter(|p| accepts(p)) { return Some(p); }
    let unique = |pred: &dyn Fn(&str) -> bool| -> Option<&'a ModelPrice> {
        let mut hit = None;
        for (k, p) in prices {
            if pred(k) && accepts(p) { if hit.is_some() { return None; } hit = Some(p); }
        }
        hit
    };
    let tail = canonical_model_tail(model);
    unique(&|k| k.eq_ignore_ascii_case(model)).or_else(|| unique(&|k| canonical_model_tail(k) == tail))
}

#[cfg(test)]
pub(super) fn find_model_price<'a>(prices: &'a HashMap<String, ModelPrice>, model: &str) -> Option<&'a ModelPrice> {
    find_exact_in_map(prices, model, |_| true).or_else(|| {
        let tail = normalized_model_tail(model);
        prices.iter().filter_map(|(k, p)| {
            let kt = normalized_model_tail(k);
            (tail.starts_with(kt.as_str()) && tail.as_bytes().get(kt.len()) == Some(&b'-')).then_some((kt.len(), p))
        }).max_by_key(|(len, _)| *len).map(|(_, p)| p)
    })
}

#[cfg(test)]
pub(super) fn resolve_model_price<'a>(model: &'a str, alias: &'a str, prices: &HashMap<String, ModelPrice>) -> Option<(&'a str, ModelPrice)> {
    find_exact_in_map(prices, model, |p| p.source != "manual")
        .or_else(|| bundled_price_index().ok()?.find_exact(model, MatchMode::Any))
        .map(|p| (model, p.clone()))
        .or_else(|| [model, alias].into_iter().find_map(|c| find_exact_in_map(prices, c, |p| p.source == "manual").map(|p| (model, p.clone()))))
}

pub(super) fn enriched_model_price(model: &str, price: &ModelPrice) -> ModelPrice {
    let mut p = price.clone();
    if (!p.prompt_configured && p.prompt <= 0.0) || (!p.completion_configured && p.completion <= 0.0) {
        if let Some(off) = bundled_price_index().ok().and_then(|idx| idx.find_with_prefix(model)) {
            if !p.prompt_configured && p.prompt <= 0.0 { p.prompt = off.prompt; }
            if !p.completion_configured && p.completion <= 0.0 { p.completion = off.completion; }
        }
    }
    p
}

fn is_model_family(model: &str, family: &str) -> bool {
    let t = model.trim();
    let tail = t.rsplit('/').next().unwrap_or(t);
    tail.eq_ignore_ascii_case(family)
        || (tail.len() > family.len() && tail.as_bytes().get(family.len()) == Some(&b'-') && tail[..family.len()].eq_ignore_ascii_case(family))
}

fn select_service_tier<'a>(executor: &str, provider: &str, auth: &str, tier: &'a str, resp_tier: &'a str) -> &'a str {
    let is_codex = [executor, provider, auth].iter().any(|s| s.as_bytes().windows(5).any(|w| w.eq_ignore_ascii_case(b"codex")));
    if is_codex || resp_tier.trim().is_empty() { tier } else { resp_tier }
}

pub(super) fn cost_for_price(model: &str, service_tier: &str, t: &CostTokens, price: &ModelPrice) -> f64 {
    let p = enriched_model_price(model, price);
    let seg = |i: u64, o: u64, cr: u64, cc: u64, im: f64, om: f64| {
        let prompt = i.saturating_sub(cr.saturating_add(cc));
        ((prompt as f64 * p.prompt + cr as f64 * p.cache_read + cc as f64 * p.cache_creation) * im + o as f64 * p.completion * om) / TOKENS_PER_PRICE_UNIT
    };
    let short = seg(t.input.saturating_sub(t.long_input), t.output.saturating_sub(t.long_output), t.cache_read.saturating_sub(t.long_cache_read), t.cache_creation.saturating_sub(t.long_cache_creation), 1.0, 1.0);
    let long = seg(t.long_input, t.long_output, t.long_cache_read, t.long_cache_creation, 2.0, if is_model_family(model, "grok-4.7") { 2.0 } else { 1.5 });
    let tier = service_tier.trim();
    let is_prio = tier.eq_ignore_ascii_case("priority") || tier.eq_ignore_ascii_case("fast");
    let is_gpt6 = is_prio && ["gpt-6", "gpt-6.1", "gpt-6.2", "gpt-6.3"].iter().any(|f| is_model_family(model, f));
    let mult = if tier.eq_ignore_ascii_case("flex") || tier.eq_ignore_ascii_case("batch") { 0.5 }
        else if is_prio {
            if is_model_family(model, "gpt-5.5") { 2.5 }
            else if is_gpt6 || ["gpt-5.6", "gpt-5.4", "gpt-5.4-mini", "gpt-5.3-codex"].iter().any(|f| is_model_family(model, f)) { 2.0 }
            else { 1.0 }
        } else { 1.0 };
    short * mult + long * if is_prio && !is_gpt6 { 1.0 } else { mult }
}

pub(super) fn sum_usage_cost_indexed(groups: &[UsageCostGroup], index: &ModelPriceIndex) -> (f64, u64) {
    groups.iter().fold((0.0, 0_u64), |(cost, reqs), g| {
        if let Some((model, price)) = index.resolve(&g.model, &g.alias) {
            let tier = select_service_tier(&g.executor_type, &g.provider, &g.auth_type, &g.service_tier, &g.response_service_tier);
            (cost + cost_for_price(model, tier, &g.tokens, price), reqs.saturating_add(g.requests))
        } else { (cost, reqs) }
    })
}

pub(super) fn usage_record_cost_indexed(r: &UsageRecord, index: &ModelPriceIndex) -> Option<UsageRecordCost> {
    let (model, price) = index.resolve(&r.model, &r.alias)?;
    let (i, o, cr, cc) = (r.tokens.input_tokens, r.tokens.output_tokens, r.tokens.cache_read_tokens, r.tokens.cache_creation_tokens);
    let long = i > LONG_CONTEXT_INPUT_TOKEN_THRESHOLD || (i > GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD && is_model_family(model, "grok-4.7"));
    let tokens = CostTokens { input: i, output: o, cache_read: cr, cache_creation: cc, long_input: if long { i } else { 0 }, long_output: if long { o } else { 0 }, long_cache_read: if long { cr } else { 0 }, long_cache_creation: if long { cc } else { 0 } };
    let tier = select_service_tier(&r.executor_type, &r.provider, &r.auth_type, &r.service_tier, &r.response_service_tier);
    Some(UsageRecordCost { total: cost_for_price(model, tier, &tokens, price), pricing_model: price.model.clone() })
}

pub(super) fn load_model_price_index(connection: &Connection) -> Result<Arc<ModelPriceIndex>, String> {
    let bundled = bundled_price_index()?;
    let db_path = connection.path().filter(|p| !p.is_empty()).map(PathBuf::from);
    let data_version: i64 = connection.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0);
    let epoch = MODEL_PRICE_EPOCH.load(Ordering::Acquire);
    if let Some(ref path) = db_path {
        if let Ok(cache) = MODEL_PRICE_INDEX_CACHE.lock() {
            if let Some((ver, ep, idx)) = cache.get(path) {
                if *ver == data_version && *ep == epoch { return Ok(Arc::clone(idx)); }
            }
        }
    }
    let db_prices = query_vec(
        connection,
        "SELECT model, prompt_per_1m, completion_per_1m, cache_read_per_1m, cache_creation_per_1m, \
                prompt_configured, completion_configured, cache_read_configured, cache_creation_configured, \
                source, source_model_id, updated_at_ms FROM model_prices WHERE source != 'litellm' ORDER BY model",
        [], "Failed to read model pricing",
        |r| Ok(ModelPrice {
            model: r.get(0)?, prompt: r.get(1)?, completion: r.get(2)?, cache_read: r.get(3)?, cache_creation: r.get(4)?,
            prompt_configured: r.get(5)?, completion_configured: r.get(6)?, cache_read_configured: r.get(7)?,
            cache_creation_configured: r.get(8)?, source: r.get(9)?, source_model_id: r.get(10)?, updated_at_ms: r.get(11)?,
        }),
    )?;
    let index = if db_prices.is_empty() { Arc::clone(bundled) } else {
        let mut merged = bundled.prices.clone();
        let mut lower: HashMap<String, String> = merged.keys().map(|k| (k.to_ascii_lowercase(), k.clone())).collect();
        for p in db_prices {
            if let Some(old) = lower.insert(p.model.to_ascii_lowercase(), p.model.clone()) { merged.remove(&old); }
            merged.insert(p.model.clone(), p);
        }
        Arc::new(ModelPriceIndex::from_map(merged))
    };
    if let Some(path) = db_path {
        if let Ok(mut cache) = MODEL_PRICE_INDEX_CACHE.lock() {
            if cache.len() >= 16 { cache.clear(); }
            cache.insert(path, (data_version, epoch, Arc::clone(&index)));
        }
    }
    Ok(index)
}

pub(super) fn load_model_prices(connection: &Connection) -> Result<HashMap<String, ModelPrice>, String> { Ok(load_model_price_index(connection)?.prices.clone()) }

pub(super) fn validate_model_price(p: &ModelPrice) -> Result<(), String> {
    if p.model.trim().is_empty() { return Err("Model name cannot be empty".into()); }
    if [p.prompt, p.completion, p.cache_read, p.cache_creation].iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(format!("Model {} contains invalid pricing", p.model));
    }
    Ok(())
}

pub(super) fn upsert_model_price(connection: &Connection, p: &ModelPrice) -> Result<(), String> {
    validate_model_price(p)?;
    let model = p.model.trim();
    connection.execute_batch("SAVEPOINT ecpa_upsert_model_price")
        .map_err(db_err("Failed to save model pricing"))?;
    let res = (|| -> Result<(), String> {
        connection.prepare_cached("DELETE FROM model_prices WHERE model = ?1 COLLATE NOCASE AND model != ?1")
            .and_then(|mut s| s.execute(params![model]))
            .map_err(db_err("Failed to save model pricing"))?;
        connection.prepare_cached(
            "INSERT INTO model_prices (model, prompt_per_1m, completion_per_1m, cache_read_per_1m, cache_creation_per_1m, \
             prompt_configured, completion_configured, cache_read_configured, cache_creation_configured, source, source_model_id, updated_at_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(model) DO UPDATE SET \
             prompt_per_1m=excluded.prompt_per_1m, completion_per_1m=excluded.completion_per_1m, cache_per_1m=0, \
             cache_read_per_1m=excluded.cache_read_per_1m, cache_creation_per_1m=excluded.cache_creation_per_1m, \
             prompt_configured=excluded.prompt_configured, completion_configured=excluded.completion_configured, \
             cache_read_configured=excluded.cache_read_configured, cache_creation_configured=excluded.cache_creation_configured, \
             source=excluded.source, source_model_id=excluded.source_model_id, updated_at_ms=excluded.updated_at_ms",
        ).and_then(|mut s| s.execute(params![
            model, p.prompt, p.completion, p.cache_read, p.cache_creation,
            p.prompt_configured, p.completion_configured, p.cache_read_configured, p.cache_creation_configured,
            p.source, p.source_model_id, p.updated_at_ms,
        ])).map_err(db_err("Failed to save model pricing"))?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            connection.execute_batch("RELEASE SAVEPOINT ecpa_upsert_model_price")
                .map_err(db_err("Failed to save model pricing"))?;
            bump_model_price_cache();
            Ok(())
        }
        Err(err) => {
            let _ = connection.execute_batch("ROLLBACK TO SAVEPOINT ecpa_upsert_model_price; RELEASE SAVEPOINT ecpa_upsert_model_price");
            Err(err)
        }
    }
}

#[cfg(test)]
pub(super) fn load_estimated_cost(connection: &Connection, filter: &UsageSqlFilter) -> Result<(f64, u64), String> {
    Ok(sum_usage_cost_indexed(&super::load_usage_cost_groups(connection, filter)?, load_model_price_index(connection)?.as_ref()))
}

pub(super) fn delete_manual_prices(connection: &mut Connection, models: &[String]) -> Result<(), String> {
    let tx = connection.transaction().map_err(db_err("Failed to begin deleting model prices"))?;
    for model in models {
        let deleted = tx.execute("DELETE FROM model_prices WHERE model = ?1 AND source = 'manual'", [model])
            .map_err(db_err("Failed to delete manual model price"))?;
        if deleted != 1 { return Err("Model prices changed. Refresh the list and try again.".into()); }
    }
    tx.commit().map_err(db_err("Failed to commit model price deletion"))?;
    bump_model_price_cache();
    Ok(())
}

pub(super) fn load_usage_pricing(connection: &Connection, query: &UsageQuery) -> Result<UsagePricing, String> {
    let index = load_model_price_index(connection)?;
    let (mut rows, mut total_requests, mut priced_requests, mut total_cost) = (HashMap::<String, UsagePriceRow>::new(), 0_u64, 0_u64, 0.0);
    for g in &load_usage_cost_groups_for_query(connection, query)? {
        total_requests = total_requests.saturating_add(g.requests);
        let e = rows.entry(g.model.clone()).or_insert_with(|| UsagePriceRow { model: g.model.clone(), ..Default::default() });
        e.requests = e.requests.saturating_add(g.requests);
        e.input_tokens = e.input_tokens.saturating_add(g.tokens.input);
        e.output_tokens = e.output_tokens.saturating_add(g.tokens.output);
        e.cache_read_tokens = e.cache_read_tokens.saturating_add(g.tokens.cache_read);
        e.cache_creation_tokens = e.cache_creation_tokens.saturating_add(g.tokens.cache_creation);
        e.total_tokens = e.total_tokens.saturating_add(g.total_tokens);
        if let Some((model, price)) = index.resolve(&g.model, &g.alias) {
            let cost = cost_for_price(model, select_service_tier(&g.executor_type, &g.provider, &g.auth_type, &g.service_tier, &g.response_service_tier), &g.tokens, price);
            e.priced_requests = e.priced_requests.saturating_add(g.requests);
            e.estimated_cost += cost; e.price = Some(enriched_model_price(model, price));
            total_cost += cost; priced_requests = priced_requests.saturating_add(g.requests);
        }
    }
    let model_filter = query.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    for p in index.prices.values() {
        if let Some(filter) = model_filter {
            if !p.model.eq_ignore_ascii_case(filter) && !rows.contains_key(&p.model) {
                continue;
            }
        }
        let row = rows.entry(p.model.clone()).or_insert_with(|| {
            let effective = index.resolve(&p.model, "").map(|(_, resolved)| resolved).unwrap_or(p);
            UsagePriceRow { model: p.model.clone(), price: Some(enriched_model_price(&p.model, effective)), ..Default::default() }
        });
        if p.source == "manual" && !row.price.as_ref().is_some_and(|price| price.source == "manual" && price.model == p.model) {
            row.manual_price = Some(p.clone());
        }
    }
    let mut rows: Vec<_> = rows.into_values().collect();
    rows.sort_by(|l, r| l.price.is_some().cmp(&r.price.is_some()).then_with(|| r.requests.cmp(&l.requests)).then_with(|| l.model.cmp(&r.model)));
    Ok(UsagePricing { rows, total_cost, total_requests, priced_requests, saved_prices: index.prices.len() })
}

fn build_price(model: &str, prompt: f64, completion: f64, cache_read: Option<f64>, cache_creation: Option<f64>, source: &str, source_model_id: String, updated_at_ms: i64) -> ModelPrice {
    ModelPrice {
        model: model.trim().into(), prompt, completion, cache_read: cache_read.unwrap_or(0.0), cache_creation: cache_creation.unwrap_or(0.0),
        prompt_configured: true, completion_configured: true, cache_read_configured: cache_read.is_some(), cache_creation_configured: cache_creation.is_some(),
        source: source.into(), source_model_id, updated_at_ms,
    }
}

fn parse_model_price_catalog(content: &str, source: &str, updated_at_ms: i64) -> Result<HashMap<String, ModelPrice>, String> {
    let cat: ModelPriceCatalog = serde_json::from_str(content).map_err(|e| format!("Failed to parse model pricing file: {e}"))?;
    if cat.schema_version != 1 { return Err(format!("Unsupported model pricing file version {}", cat.schema_version)); }
    if cat.models.is_empty() { return Err("Model pricing file contains no models".into()); }
    let _ = cat.updated_at;
    let mut prices = HashMap::with_capacity(cat.models.len());
    for (model, e) in cat.models {
        let p = build_price(&model, e.input_per_1_m, e.output_per_1_m, e.cache_read_per_1_m, e.cache_creation_per_1_m, source, String::new(), updated_at_ms);
        validate_model_price(&p)?;
        prices.insert(p.model.clone(), p);
    }
    Ok(prices)
}

pub(super) fn parse_models_dev_prices(content: &str, updated_at_ms: i64) -> Result<Vec<ModelPrice>, String> {
    let cat: Value = serde_json::from_str(content).map_err(|e| format!("Failed to parse models.dev pricing: {e}"))?;
    let providers = cat.get("providers").and_then(Value::as_object).or_else(|| cat.as_object()).ok_or("Invalid models.dev pricing catalog format")?;
    let mut prices = Vec::new();
    for (provider, entry) in providers {
        for (id, e) in entry.get("models").and_then(Value::as_object).into_iter().flatten() {
            let Some(cost) = e.get("cost") else { continue; };
            let (Some(pr), Some(co)) = (cost.get("input").and_then(Value::as_f64), cost.get("output").and_then(Value::as_f64)) else { continue; };
            let p = build_price(id, pr, co, cost.get("cache_read").and_then(Value::as_f64), cost.get("cache_write").and_then(Value::as_f64), "models.dev", format!("{provider}/{id}"), updated_at_ms);
            validate_model_price(&p)?;
            prices.push(p);
        }
    }
    (!prices.is_empty()).then_some(prices).ok_or_else(|| "models.dev has no available model pricing".into())
}

pub(super) fn parse_litellm_prices(content: &str, updated_at_ms: i64) -> Result<Vec<ModelPrice>, String> {
    let cat: Value = serde_json::from_str(content).map_err(|e| format!("Failed to parse LiteLLM pricing: {e}"))?;
    let mut prices = Vec::new();
    for (id, e) in cat.as_object().ok_or("Invalid LiteLLM pricing catalog format")? {
        if !matches!(e.get("mode").and_then(Value::as_str).unwrap_or_default(), "chat" | "completion" | "responses") { continue; }
        if e.get("supported_output_modalities").and_then(Value::as_array).is_some_and(|m| !m.iter().any(|v| v.as_str() == Some("text"))) { continue; }
        let (Some(pr), Some(co)) = (e.get("input_cost_per_token").and_then(Value::as_f64), e.get("output_cost_per_token").and_then(Value::as_f64)) else { continue; };
        let cr = e.get("cache_read_input_token_cost").or_else(|| e.get("input_cost_per_token_cache_hit")).and_then(Value::as_f64).map(|v| v * TOKENS_PER_PRICE_UNIT);
        let cc = e.get("cache_creation_input_token_cost").and_then(Value::as_f64).map(|v| v * TOKENS_PER_PRICE_UNIT);
        let p = build_price(id, pr * TOKENS_PER_PRICE_UNIT, co * TOKENS_PER_PRICE_UNIT, cr, cc, "litellm-sync", id.clone(), updated_at_ms);
        if validate_model_price(&p).is_ok() { prices.push(p); }
    }
    (!prices.is_empty()).then_some(prices).ok_or_else(|| "LiteLLM has no available model pricing".into())
}

pub(super) fn parse_models_dev_capabilities(content: &str, updated_at_ms: i64) -> Result<Vec<ModelCapabilities>, String> {
    let cat: Value = serde_json::from_str(content).map_err(|e| format!("Failed to parse models.dev capabilities: {e}"))?;
    let mut caps = Vec::new();
    for (provider, entry) in cat.as_object().ok_or("Invalid models.dev capabilities catalog format")? {
        for (id, m) in entry.get("models").and_then(Value::as_object).into_iter().flatten() {
            let limit = m.get("limit");
            let cw = limit.and_then(|l| l.get("context")).and_then(Value::as_u64).filter(|&v| v > 0);
            let out = limit.and_then(|l| l.get("output")).and_then(Value::as_u64).filter(|&v| v > 0);
            let mods = m.get("modalities").and_then(|x| x.get("input")).and_then(Value::as_array)
                .map(|vs| vs.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
            if cw.is_none() && out.is_none() && mods.is_empty() { continue; }
            caps.push(ModelCapabilities { model: id.trim().into(), context_window: cw, max_output_tokens: out, input_modalities: mods, source: "models.dev".into(), source_model_id: format!("{provider}/{id}"), updated_at_ms });
        }
    }
    (!caps.is_empty()).then_some(caps).ok_or_else(|| "models.dev has no available model capabilities".into())
}

pub(super) fn parse_litellm_capabilities(content: &str, updated_at_ms: i64) -> Result<Vec<ModelCapabilities>, String> {
    let cat: Value = serde_json::from_str(content).map_err(|e| format!("Failed to parse LiteLLM capabilities: {e}"))?;
    let mut caps = Vec::new();
    for (id, e) in cat.as_object().ok_or("Invalid LiteLLM capabilities catalog format")? {
        let cw = e.get("max_input_tokens").and_then(Value::as_u64).filter(|&v| v > 0);
        let out = e.get("max_output_tokens").and_then(Value::as_u64).filter(|&v| v > 0);
        if cw.is_none() && out.is_none() { continue; }
        let mut mods = vec!["text".to_string()];
        for (k, m) in [("supports_vision", "image"), ("supports_audio_input", "audio")] {
            if e.get(k).and_then(Value::as_bool) == Some(true) { mods.push(m.into()); }
        }
        caps.push(ModelCapabilities { model: id.trim().into(), context_window: cw, max_output_tokens: out, input_modalities: mods, source: "litellm-sync".into(), source_model_id: id.trim().into(), updated_at_ms });
    }
    (!caps.is_empty()).then_some(caps).ok_or_else(|| "LiteLLM has no available model capabilities".into())
}

pub(super) fn upsert_model_capabilities(connection: &Connection, capabilities: &[ModelCapabilities]) -> Result<(), String> {
    let mut stmt = connection.prepare_cached(
        "INSERT INTO model_capabilities (model, context_window, max_output_tokens, input_modalities, source, source_model_id, updated_at_ms) \
         VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(model) DO UPDATE SET \
         context_window=excluded.context_window, max_output_tokens=excluded.max_output_tokens, input_modalities=excluded.input_modalities, \
         source=excluded.source, source_model_id=excluded.source_model_id, updated_at_ms=excluded.updated_at_ms",
    ).map_err(db_err("Failed to save model capabilities"))?;
    for c in capabilities {
        let model = c.model.trim();
        if !model.is_empty() {
            stmt.execute(params![model, c.context_window, c.max_output_tokens, c.input_modalities.join(","), c.source, c.source_model_id, c.updated_at_ms])
                .map_err(db_err("Failed to save model capabilities"))?;
        }
    }
    Ok(())
}

pub(crate) fn load_model_capabilities(connection: &Connection) -> Result<Vec<ModelCapabilities>, String> {
    query_vec(
        connection,
        "SELECT model, context_window, max_output_tokens, input_modalities, source, source_model_id, updated_at_ms FROM model_capabilities",
        [], "Failed to read model capabilities",
        |r| Ok(ModelCapabilities {
            model: r.get(0)?, context_window: r.get(1).ok(), max_output_tokens: r.get(2).ok(),
            input_modalities: r.get::<_, String>(3).unwrap_or_default().split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            source: r.get(4).unwrap_or_default(), source_model_id: r.get(5).unwrap_or_default(), updated_at_ms: r.get(6).unwrap_or_default(),
        }),
    )
}

pub fn load_model_capabilities_snapshot() -> Vec<ModelCapabilities> { with_usage_database(|c| load_model_capabilities(c)).unwrap_or_default() }

pub(crate) async fn refresh_model_capabilities_catalog() -> Result<usize, String> {
    let client = CATALOG_HTTP_CLIENT.as_ref().map_err(Clone::clone)?;
    let now = Local::now().timestamp_millis();
    let (md, ll) = tokio::join!(
        fetch_model_price_catalog(client, "Models.dev", MODEL_PRICE_SYNC_URL),
        fetch_model_price_catalog(client, "LiteLLM", LITELLM_PRICE_SYNC_URL),
    );
    let (mut imported, mut failures) = (Vec::new(), Vec::new());
    for res in [md.and_then(|c| parse_models_dev_capabilities(&c, now)), ll.and_then(|c| parse_litellm_capabilities(&c, now))] {
        match res { Ok(v) => imported.extend(v), Err(e) => failures.push(e) }
    }
    if imported.is_empty() {
        return Err(if failures.is_empty() { "No external model capability catalog is available".into() } else { failures.join("; ") });
    }
    let count = imported.len();
    run_usage_task(move || with_usage_database(|c| {
        let tx = c.transaction().map_err(db_err("Failed to begin saving model capabilities"))?;
        upsert_model_capabilities(&tx, &imported)?;
        tx.commit().map_err(db_err("Failed to commit model capabilities"))?;
        Ok(count)
    })).await
}

pub async fn ensure_model_capabilities_catalog() -> Result<(), String> {
    let stale = run_usage_task(|| with_usage_database(|c| {
        let latest = c.query_row("SELECT MAX(updated_at_ms) FROM model_capabilities", [], |r| r.get::<_, Option<i64>>(0))
            .optional().map_err(db_err("Failed to read model capability catalog age"))?.flatten();
        Ok(latest.is_none_or(|v| v < Local::now().timestamp_millis() - MODEL_CAPABILITY_SYNC_MAX_AGE_MS))
    })).await?;
    if stale { refresh_model_capabilities_catalog().await?; }
    Ok(())
}

fn sync_price_for_model<'a>(model: &str, prices: &'a [ModelPrice]) -> Option<&'a ModelPrice> {
    let model = model.trim();
    if model.is_empty() { return None; }
    let exact: Vec<_> = prices.iter().filter(|p| p.source_model_id.eq_ignore_ascii_case(model)).collect();
    if exact.len() == 1 { return Some(exact[0]); }
    let tail = model.rsplit('/').next().unwrap_or(model);
    let fam = tail.to_ascii_lowercase();
    let mut cands: Vec<_> = prices.iter().filter(|p| p.model.eq_ignore_ascii_case(tail)).collect();
    if cands.is_empty() {
        let norm = canonical_model_tail(tail);
        cands = prices.iter().filter(|p| canonical_model_tail(&p.model) == norm).collect();
    }
    let provider = [
        (&["gpt-", "chatgpt-", "o1-", "o3-", "o4-"][..], "openai/"),
        (&["claude-"], "anthropic/"), (&["gemini-"], "google/"), (&["deepseek-"], "deepseek/"), (&["grok-"], "xai/"),
    ].into_iter().find_map(|(ps, out)| ps.iter().any(|p| fam.starts_with(p)).then_some(out));
    if let Some(prefix) = provider {
        let official: Vec<_> = cands.iter().filter(|p| p.source_model_id.starts_with(prefix)).copied().collect();
        if official.len() == 1 { return Some(official[0]); }
    }
    (cands.len() == 1).then(|| cands[0])
}

pub(super) fn build_model_price_preview(models: &[(String, String)], remote: &[ModelPrice], source: &str, source_url: &str) -> ModelPriceSyncPreview {
    let (mut matches, mut unmatched) = (Vec::new(), Vec::new());
    for (model, alias) in models {
        if let Some(p) = [model.as_str(), alias.as_str()].into_iter().find_map(|c| sync_price_for_model(c, remote)) {
            let mut p = p.clone(); p.model = model.clone(); matches.push(p);
        } else { unmatched.push(model.clone()); }
    }
    ModelPriceSyncPreview { source: source.into(), source_url: source_url.into(), matches, unmatched }
}

pub(super) fn collect_price_preview_models(connection: &Connection, query: &UsageQuery) -> Result<Vec<(String, String)>, String> {
    let mut models = BTreeMap::<String, (String, String)>::new();
    for p in load_model_price_index(connection)?.prices.values() { models.insert(p.model.to_ascii_lowercase(), (p.model.clone(), String::new())); }
    for g in load_usage_cost_groups_for_query(connection, query)? {
        let e = models.entry(g.model.to_ascii_lowercase()).or_insert_with(|| (g.model, String::new()));
        if e.1.is_empty() && !g.alias.trim().is_empty() { e.1 = g.alias; }
    }
    Ok(models.into_values().collect())
}

pub(super) async fn fetch_model_price_catalog(client: &reqwest::Client, name: &str, url: &str) -> Result<String, String> {
    for attempt in 1..=MODEL_PRICE_SYNC_ATTEMPTS {
        let res: Result<String, (bool, String)> = async {
            let mut resp = client.get(url).send().await.map_err(|e| (true, format!("Failed to connect to {name}: {e}")))?;
            let status = resp.status();
            if !status.is_success() {
                return Err((status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS, format!("Failed to read {name} pricing: HTTP {status}")));
            }
            if resp.content_length().is_some_and(|n| n > MODEL_PRICE_SYNC_MAX_BYTES as u64) { return Err((false, format!("{name} pricing catalog is too large"))); }
            let mut buf = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| (true, format!("Failed to read {name} response: {e}")))? {
                if buf.len().saturating_add(chunk.len()) > MODEL_PRICE_SYNC_MAX_BYTES { return Err((false, format!("{name} pricing catalog is too large"))); }
                buf.extend_from_slice(&chunk);
            }
            String::from_utf8(buf).map_err(|e| (true, format!("{name} response is not UTF-8: {e}")))
        }.await;
        match res {
            Ok(c) => return Ok(c),
            Err((true, _)) if attempt < MODEL_PRICE_SYNC_ATTEMPTS => tokio::time::sleep(Duration::from_millis(400 * attempt as u64)).await,
            Err((retryable, e)) => return Err(if retryable { format!("{e} (attempted {attempt} times)") } else { e }),
        }
    }
    unreachable!()
}

pub fn load_agent_usage_prices() -> HashMap<String, ModelPrice> {
    usage_database_path().ok().filter(|p| p.is_file())
        .and_then(|p| Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok())
        .and_then(|c| load_model_prices(&c).ok())
        .unwrap_or_else(|| bundled_model_prices().unwrap_or_default())
}

pub fn resolve_agent_usage_price<'a>(prices: &'a HashMap<String, ModelPrice>, model: &str) -> Option<&'a ModelPrice> {
    if let Some(p) = find_exact_in_map(prices, model, |_| true) { return Some(p); }
    let cands = build_agent_price_candidates(model);
    cands.iter().find_map(|(id, _)| prices.get(id).or_else(|| prices.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)).map(|(_, p)| p)))
        .or_else(|| cands.iter().filter(|(id, allow)| *allow && agent_should_try_prefix_match(id)).find_map(|(id, _)| {
            prices.iter().filter(|(k, _)| k.len() > id.len() && k.as_bytes().get(id.len()) == Some(&b'-') && k[..id.len()].eq_ignore_ascii_case(id))
                .min_by_key(|(k, _)| k.len()).map(|(_, p)| p)
        }))
        .or_else(|| cands.iter().filter(|(_, allow)| *allow).find_map(|(id, _)| {
            prices.iter().filter_map(|(k, p)| {
                let kl = normalized_model_tail(k);
                (!kl.is_empty() && id.starts_with(kl.as_str()) && id.as_bytes().get(kl.len()) == Some(&b'-')).then_some((kl.len(), p))
            }).max_by_key(|(len, _)| *len).map(|(_, p)| p)
        }))
}

fn strip_non_anthropic_claude(id: &str) -> Option<&str> {
    const NON_ANTHROPIC: &[&str] = &[
        "abab", "ark-code", "arctic", "astron", "codex", "command-r", "deepseek", "doubao", "ernie",
        "gemini", "gemma", "glm", "gpt", "grok", "hermes", "hy3", "hunyuan", "jamba", "kimi", "lfm",
        "llama", "longcat", "mercury", "mimo", "minimax", "mistral", "mixtral", "moonshot", "nemotron",
        "nova-", "openai", "qianfan", "qwen", "seed-", "solar", "stepfun",
    ];
    let rest = id.strip_prefix("claude-")?;
    NON_ANTHROPIC.iter().any(|m| rest.starts_with(m)).then_some(rest)
}

fn strip_gemini_flash_tiered(id: &str) -> Option<String> {
    let ver = id.strip_prefix("gemini-")?.strip_suffix("-flash-tiered")?;
    (!ver.is_empty() && ver.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then(|| format!("gemini-{ver}-flash"))
}

fn agent_should_try_prefix_match(id: &str) -> bool {
    if matches!(id, "gemini-4-hydrogen-tiered" | "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy") || strip_gemini_flash_tiered(id).is_some() { return false; }
    let dashes = id.matches('-').count();
    if id.starts_with("claude-") { return dashes >= 3; }
    if ["o1", "o3", "o4", "o5"].iter().any(|p| id.starts_with(p)) { return dashes >= 1; }
    ["gpt-", "gemini-", "deepseek-", "qwen-", "glm-", "kimi-", "minimax-"].iter().any(|p| id.starts_with(p)) && dashes >= 2
}

fn build_agent_price_candidates(model: &str) -> Vec<(String, bool)> {
    let trimmed = model.trim();
    let after_slash = trimmed.rsplit('/').find(|p| !p.trim().is_empty() && !p.eq_ignore_ascii_case("models")).unwrap_or(trimmed).trim();
    let without_colon = match after_slash.split_once(':') {
        Some((l, r)) if matches!(l.to_ascii_lowercase().as_str(), "global" | "us" | "eu" | "ap" | "cn")
            || l.to_ascii_lowercase().starts_with("custom") || l.to_ascii_lowercase().starts_with("route") => r,
        Some((l, _)) => l,
        None => after_slash,
    };
    let lower = without_colon.trim().to_ascii_lowercase();
    let cleaned = match lower.split_once('@') {
        Some((h, "default" | "latest")) => h.to_string(),
        Some(_) => lower.replace('@', "-"),
        None => lower,
    }.trim_end_matches("[1m]").trim().to_string();
    if cleaned.is_empty() || matches!(cleaned.as_str(), "unknown" | "null" | "none") { return Vec::new(); }

    let (mut out, mut q) = (Vec::<(String, bool)>::new(), VecDeque::from([(cleaned, true)]));
    while let Some((id, allow)) = q.pop_front() {
        if id.is_empty() { continue; }
        if let Some(ex) = out.iter_mut().find(|(k, _)| *k == id) {
            if !ex.1 && allow { ex.1 = true; } else { continue; }
        } else { out.push((id.clone(), allow)); }

        if let Some(pos) = id.rfind("claude-").filter(|&p| p > 0) { q.push_back((id[pos..].into(), allow)); }
        else if let Some(s) = ["openai.", "anthropic.", "google.", "moonshot.", "moonshotai.", "bedrock.", "global.", "workbuddyglobal-"]
            .iter().find_map(|p| id.strip_prefix(p).filter(|r| !r.is_empty())) { q.push_back((s.into(), allow)); }
        let non_anth = strip_non_anthropic_claude(&id);
        if let Some(s) = non_anth { q.push_back((s.into(), allow)); }
        if let Some((b, s)) = id.rsplit_once("-v") {
            if !b.is_empty() && !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) { q.push_back((b.into(), allow)); }
        }
        if id.starts_with("claude-") && id.contains('.') && non_anth.is_none() { q.push_back((id.replace('.', "-"), allow)); }
        let b = id.as_bytes();
        if b.len() > 11 && b[b.len()-11] == b'-' && b[b.len()-6] == b'-' && b[b.len()-3] == b'-'
            && b[b.len()-10..b.len()-6].iter().all(u8::is_ascii_digit) && b[b.len()-5..b.len()-3].iter().all(u8::is_ascii_digit)
            && b[b.len()-2..].iter().all(u8::is_ascii_digit)
        { q.push_back((id[..b.len()-11].into(), allow)); }
        else if let Some((base, suf)) = id.rsplit_once('-') {
            if !base.is_empty() && suf.bytes().all(|c| c.is_ascii_digit())
                && (suf.len() == 8 || (suf.len() == 6 && (1..=12).contains(&suf[2..4].parse::<u32>().unwrap_or(0)) && (1..=31).contains(&suf[4..6].parse::<u32>().unwrap_or(0))))
            { q.push_back((base.into(), allow)); }
        }
        if let Some(base) = ["-minimal", "-low", "-medium", "-high", "-xhigh"].iter().find_map(|s| id.strip_suffix(s).filter(|r| !r.is_empty())) {
            q.push_back((base.into(), allow));
        }
        if (id.starts_with("claude-") || id.starts_with("gemini-")) && id.ends_with("-max") && id.len() > 4 { q.push_back((id[..id.len()-4].into(), allow)); }
        if let Some(s) = strip_gemini_flash_tiered(&id) { q.push_back((s, false)); }
        if let Some(m) = match id.as_str() {
            "gemini-4-hydrogen-tiered" | "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy" => Some("gemini-4-hydrogen"),
            "gemini-pro-orchestrator" | "orchestrator-carbon" => Some("gemini-4-carbon"),
            "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" | "orchestrator-argon" => Some("gemini-4-argon"),
            "gemini-pro-orchestrator-neon" | "orchestrator-neon" => Some("gemini-4-neon"),
            _ => None,
        } { q.push_back((m.into(), false)); }
        if id.starts_with("claude-") && non_anth.is_none() {
            if let Some(base) = id.strip_suffix("-thinking").filter(|s| s.len() > 7) { q.push_back((base.into(), allow)); }
        }
    }
    out
}
