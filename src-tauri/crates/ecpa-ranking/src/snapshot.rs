use crate::{
    protocol::{ReportItem, ReportPayload, MAX_REPORT_BYTES, MAX_REPORT_ITEMS, REPORTING_CLIENT, SCHEMA_VERSION},
    storage::RankingModelAggregate,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MIN_TTFT_AVERAGE_MS: f64 = 1.0;
const MAX_DURATION_AVG_MS: f64 = 3_600_000.0;

#[derive(Clone, Debug)]
pub(crate) struct BuiltReport {
    pub(crate) payload: ReportPayload,
    pub(crate) payload_json: String,
    pub(crate) content_digest: String,
    pub(crate) total_requests: i64,
    pub(crate) total_tokens: i64,
    pub(crate) source_total_requests: i64,
    pub(crate) source_total_tokens: i64,
    pub(crate) model_count: i64,
    pub(crate) dropped_models: usize,
    #[allow(dead_code)]
    pub(crate) truncated_by_size: bool,
}

pub(crate) fn normalize_pre_catalog_model(raw: &str) -> Option<String> {
    let mut name = raw.trim();
    if let Some(pos) = name.rfind('/') { name = name[pos + 1..].trim(); }
    if name.is_empty() || name.eq_ignore_ascii_case("unknown") || name.len() > 128 || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_string())
}

pub(crate) fn resolve_snapshot_model(model: &str, response_model: &str) -> Option<String> {
    normalize_pre_catalog_model(response_model).or_else(|| normalize_pre_catalog_model(model))
}

#[derive(Default)]
struct MergedModelBucket {
    display_name: String, top_tokens: i64, total_tokens: i64, input_tokens: i64, output_tokens: i64,
    cache_read_tokens: i64, cache_write_tokens: i64, reasoning_tokens: i64,
    request_count: i64, success_count: i64, ttft_sum_ms: i64, ttft_samples: i64, latency_sum_ms: i64, latency_samples: i64,
}

fn fold_ranking_models(aggregates: &[RankingModelAggregate]) -> Vec<MergedModelBucket> {
    let mut merged: HashMap<String, MergedModelBucket> = HashMap::with_capacity(aggregates.len());
    for agg in aggregates {
        if agg.request_count <= 0 { continue; }
        let Some(name) = resolve_snapshot_model(&agg.model, &agg.response_model) else { continue };
        let b = merged.entry(name.to_ascii_lowercase()).or_insert_with(|| MergedModelBucket {
            display_name: name.clone(), top_tokens: agg.total_tokens, ..MergedModelBucket::default()
        });
        if agg.total_tokens > b.top_tokens || (agg.total_tokens == b.top_tokens && name < b.display_name) {
            b.display_name = name;
            b.top_tokens = agg.total_tokens;
        }
        let req = agg.request_count.max(0);
        b.total_tokens = sat_add_nonneg(b.total_tokens, agg.total_tokens);
        b.input_tokens = sat_add_nonneg(b.input_tokens, agg.input_tokens);
        b.output_tokens = sat_add_nonneg(b.output_tokens, agg.output_tokens);
        b.cache_read_tokens = sat_add_nonneg(b.cache_read_tokens, agg.cache_read_tokens);
        b.cache_write_tokens = sat_add_nonneg(b.cache_write_tokens, agg.cache_write_tokens);
        b.reasoning_tokens = sat_add_nonneg(b.reasoning_tokens, agg.reasoning_tokens);
        b.request_count = sat_add_nonneg(b.request_count, req);
        b.success_count = sat_add_nonneg(b.success_count, agg.success_count.max(0).min(req));
        if agg.ttft_samples > 0 && agg.ttft_sum_ms > 0 {
            b.ttft_samples = sat_add_nonneg(b.ttft_samples, agg.ttft_samples.min(req));
            b.ttft_sum_ms = sat_add_nonneg(b.ttft_sum_ms, agg.ttft_sum_ms);
        }
        if agg.latency_samples > 0 && agg.latency_sum_ms >= 0 {
            b.latency_samples = sat_add_nonneg(b.latency_samples, agg.latency_samples.min(req));
            b.latency_sum_ms = sat_add_nonneg(b.latency_sum_ms, agg.latency_sum_ms);
        }
    }
    merged.into_values().map(|mut b| {
        b.input_tokens = b.input_tokens.max(sat_add_nonneg(b.cache_read_tokens, b.cache_write_tokens));
        b.output_tokens = b.output_tokens.max(b.reasoning_tokens);
        b.total_tokens = b.total_tokens.max(sat_add_nonneg(b.input_tokens, b.output_tokens));
        b.success_count = b.success_count.min(b.request_count);
        b.ttft_samples = b.ttft_samples.min(b.request_count);
        b.latency_samples = b.latency_samples.min(b.request_count);
        b
    }).collect()
}

fn sum_buckets(buckets: &[MergedModelBucket]) -> (i64, i64) {
    buckets.iter().fold((0, 0), |(r, t), b| (sat_add_nonneg(r, b.request_count), sat_add_nonneg(t, b.total_tokens)))
}

pub(crate) fn summarize_ranking_models(aggregates: &[RankingModelAggregate]) -> (i64, i64, i64) {
    let buckets = fold_ranking_models(aggregates);
    let (requests, tokens) = sum_buckets(&buckets);
    (requests, tokens, buckets.len() as i64)
}

pub(crate) fn build_daily_report(aggregates: &[RankingModelAggregate], revision: i64) -> Result<BuiltReport, String> {
    if revision < 0 { return Err(format!("invalid report revision {revision}")); }
    let mut buckets = fold_ranking_models(aggregates);
    buckets.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens).then_with(|| b.request_count.cmp(&a.request_count)).then_with(|| a.display_name.cmp(&b.display_name)));
    let (source_total_requests, source_total_tokens) = sum_buckets(&buckets);
    let mut dropped = buckets.len().saturating_sub(MAX_REPORT_ITEMS);
    buckets.truncate(MAX_REPORT_ITEMS);

    let mut items: Vec<ReportItem> = buckets.into_iter().map(|b| {
        let (ttft_avg_ms, ttft_samples) = if b.ttft_samples > 0 {
            let v = round_duration_mean(b.ttft_sum_ms as f64 / b.ttft_samples as f64);
            if (MIN_TTFT_AVERAGE_MS..=MAX_DURATION_AVG_MS).contains(&v) { (Some(v), b.ttft_samples) } else { (None, 0) }
        } else { (None, 0) };
        let (latency_avg_ms, latency_samples) = if b.latency_samples > 0 {
            let v = round_duration_mean(b.latency_sum_ms as f64 / b.latency_samples as f64);
            if v > 0.0 && v <= MAX_DURATION_AVG_MS { (Some(v), b.latency_samples) }
            else if b.latency_sum_ms == 0 { (Some(0.0), b.latency_samples) }
            else { (None, 0) }
        } else { (None, 0) };
        ReportItem {
            model: b.display_name, total_tokens: b.total_tokens.to_string(), input_tokens: b.input_tokens.to_string(),
            output_tokens: b.output_tokens.to_string(), cache_read_tokens: b.cache_read_tokens.to_string(),
            cache_write_tokens: b.cache_write_tokens.to_string(), reasoning_tokens: b.reasoning_tokens.to_string(),
            request_count: b.request_count.to_string(), success_count: b.success_count.to_string(),
            ttft_avg_ms, ttft_samples: ttft_samples.to_string(), latency_avg_ms, latency_samples: latency_samples.to_string(),
        }
    }).collect();

    let mut truncated_by_size = false;
    loop {
        let payload = ReportPayload {
            schema_version: SCHEMA_VERSION, revision: revision.to_string(),
            reporting_client: REPORTING_CLIENT.to_string(), items: items.clone(),
        };
        let encoded = serde_json::to_string(&payload).map_err(|e| format!("encode ranking report: {e}"))?;
        if encoded.len() <= MAX_REPORT_BYTES || items.is_empty() {
            let mut canonical = items.clone();
            canonical.sort_by(|a, b| a.model.cmp(&b.model));
            let digest_bytes = serde_json::to_vec(&canonical).map_err(|e| format!("encode ranking content digest: {e}"))?;
            let content_digest = format!("{:x}", Sha256::digest(&digest_bytes));
            let (total_requests, total_tokens) = items.iter().fold((0, 0), |(r, t), item| (
                item.request_count.parse::<i64>().map_or(r, |v| sat_add_nonneg(r, v)),
                item.total_tokens.parse::<i64>().map_or(t, |v| sat_add_nonneg(t, v)),
            ));
            return Ok(BuiltReport {
                payload, payload_json: encoded, content_digest, total_requests, total_tokens,
                source_total_requests, source_total_tokens, model_count: items.len() as i64,
                dropped_models: dropped, truncated_by_size,
            });
        }
        items.pop();
        dropped += 1;
        truncated_by_size = true;
    }
}

fn sat_add_nonneg(a: i64, b: i64) -> i64 { let a = a.max(0); if b <= 0 { a } else { a.saturating_add(b) } }

fn round_duration_mean(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 { return 0.0; }
    let r = (v * 100.0).round() / 100.0;
    if r == 0.0 { 0.0 } else { r }
}
