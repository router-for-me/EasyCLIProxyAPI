use crate::ranking::{
    protocol::{ReportItem, ReportPayload, MAX_REPORT_BYTES, MAX_REPORT_ITEMS, REPORTING_CLIENT, SCHEMA_VERSION},
    storage::RankingModelAggregate,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Upstream ranking reports reject TTFT averages below 1 ms and any duration
/// average above 3,600,000 ms (1 hour) with 422 invalid_report.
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

/// Mirrors upstream's unconditional pre-catalog normalization: trim whitespace,
/// strip path prefix through the last '/', validate non-empty UTF-8 <= 128 bytes
/// without control characters. Intentionally preserves thinking/mode suffixes.
pub(crate) fn normalize_pre_catalog_model(raw: &str) -> Option<String> {
    let mut name = raw.trim();
    if let Some(pos) = name.rfind('/') {
        name = name[pos + 1..].trim();
    }
    if name.is_empty() || name.eq_ignore_ascii_case("unknown") {
        return None;
    }
    if name.len() > 128 || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_string())
}

/// Resolves the model name for daily ranking aggregation, falling back to
/// `response_model` when the request-level `model` is missing, `"unknown"`, or
/// otherwise unusable.
pub(crate) fn resolve_snapshot_model(model: &str, response_model: &str) -> Option<String> {
    normalize_pre_catalog_model(model).or_else(|| normalize_pre_catalog_model(response_model))
}

#[derive(Default)]
struct SummaryBucket {
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    reasoning_tokens: i64,
    request_count: i64,
}

/// Computes uncapped total requests, tokens, and distinct eligible model count
/// without JSON serialization or SHA-256 digest work.
pub(crate) fn summarize_ranking_models(aggregates: &[RankingModelAggregate]) -> (i64, i64, i64) {
    let mut merged: HashMap<String, SummaryBucket> = HashMap::with_capacity(aggregates.len());
    for agg in aggregates {
        if agg.request_count <= 0 {
            continue;
        }
        let Some(name) = resolve_snapshot_model(&agg.model, &agg.response_model) else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        let b = merged.entry(key).or_default();
        b.total_tokens = sat_add_nonneg(b.total_tokens, agg.total_tokens);
        b.input_tokens = sat_add_nonneg(b.input_tokens, agg.input_tokens);
        b.output_tokens = sat_add_nonneg(b.output_tokens, agg.output_tokens);
        b.cache_read_tokens = sat_add_nonneg(b.cache_read_tokens, agg.cache_read_tokens);
        b.cache_write_tokens = sat_add_nonneg(b.cache_write_tokens, agg.cache_write_tokens);
        b.reasoning_tokens = sat_add_nonneg(b.reasoning_tokens, agg.reasoning_tokens);
        b.request_count = sat_add_nonneg(b.request_count, agg.request_count);
    }

    let mut requests = 0i64;
    let mut tokens = 0i64;
    for b in merged.values_mut() {
        let cache_sum = sat_add_nonneg(b.cache_read_tokens, b.cache_write_tokens);
        if b.input_tokens < cache_sum {
            b.input_tokens = cache_sum;
        }
        if b.output_tokens < b.reasoning_tokens {
            b.output_tokens = b.reasoning_tokens;
        }
        let classified = sat_add_nonneg(b.input_tokens, b.output_tokens);
        if b.total_tokens < classified {
            b.total_tokens = classified;
        }
        requests = sat_add_nonneg(requests, b.request_count);
        tokens = sat_add_nonneg(tokens, b.total_tokens);
    }
    (requests, tokens, merged.len() as i64)
}

struct MergedModelBucket {
    display_name: String,
    top_tokens: i64,
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    reasoning_tokens: i64,
    request_count: i64,
    success_count: i64,
    ttft_sum_ms: i64,
    ttft_samples: i64,
    latency_sum_ms: i64,
    latency_samples: i64,
}

/// Folds local per-model aggregates into a protocol-compliant UTC daily snapshot
/// with deterministic ordering, weighted timing averages, revision-independent
/// SHA-256 content digest, and item/byte ceiling enforcement.
pub(crate) fn build_daily_report(
    aggregates: &[RankingModelAggregate],
    revision: i64,
) -> Result<BuiltReport, String> {
    if revision < 0 {
        return Err(format!("invalid report revision {revision}"));
    }

    let mut merged: HashMap<String, MergedModelBucket> = HashMap::with_capacity(aggregates.len());
    for agg in aggregates {
        if agg.request_count <= 0 {
            continue;
        }
        let Some(name) = resolve_snapshot_model(&agg.model, &agg.response_model) else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        let bucket = merged.entry(key).or_insert_with(|| MergedModelBucket {
            display_name: name.clone(),
            top_tokens: agg.total_tokens,
            total_tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            request_count: 0,
            success_count: 0,
            ttft_sum_ms: 0,
            ttft_samples: 0,
            latency_sum_ms: 0,
            latency_samples: 0,
        });
        if agg.total_tokens > bucket.top_tokens
            || (agg.total_tokens == bucket.top_tokens && name < bucket.display_name)
        {
            bucket.display_name = name;
            bucket.top_tokens = agg.total_tokens;
        }

        let req = agg.request_count.max(0);
        bucket.total_tokens = sat_add_nonneg(bucket.total_tokens, agg.total_tokens);
        bucket.input_tokens = sat_add_nonneg(bucket.input_tokens, agg.input_tokens);
        bucket.output_tokens = sat_add_nonneg(bucket.output_tokens, agg.output_tokens);
        bucket.cache_read_tokens = sat_add_nonneg(bucket.cache_read_tokens, agg.cache_read_tokens);
        bucket.cache_write_tokens =
            sat_add_nonneg(bucket.cache_write_tokens, agg.cache_write_tokens);
        bucket.reasoning_tokens = sat_add_nonneg(bucket.reasoning_tokens, agg.reasoning_tokens);
        bucket.request_count = sat_add_nonneg(bucket.request_count, req);
        bucket.success_count =
            sat_add_nonneg(bucket.success_count, agg.success_count.max(0).min(req));

        if agg.ttft_samples > 0 && agg.ttft_sum_ms > 0 {
            let samples = agg.ttft_samples.min(req);
            bucket.ttft_samples = sat_add_nonneg(bucket.ttft_samples, samples);
            bucket.ttft_sum_ms = sat_add_nonneg(bucket.ttft_sum_ms, agg.ttft_sum_ms);
        }
        if agg.latency_samples > 0 && agg.latency_sum_ms >= 0 {
            let samples = agg.latency_samples.min(req);
            bucket.latency_samples = sat_add_nonneg(bucket.latency_samples, samples);
            bucket.latency_sum_ms = sat_add_nonneg(bucket.latency_sum_ms, agg.latency_sum_ms);
        }
    }

    let mut buckets: Vec<MergedModelBucket> = merged
        .into_values()
        .map(|mut b| {
            let cache_sum = sat_add_nonneg(b.cache_read_tokens, b.cache_write_tokens);
            if b.input_tokens < cache_sum {
                b.input_tokens = cache_sum;
            }
            if b.output_tokens < b.reasoning_tokens {
                b.output_tokens = b.reasoning_tokens;
            }
            let classified = sat_add_nonneg(b.input_tokens, b.output_tokens);
            if b.total_tokens < classified {
                b.total_tokens = classified;
            }
            b.success_count = b.success_count.min(b.request_count);
            b.ttft_samples = b.ttft_samples.min(b.request_count);
            b.latency_samples = b.latency_samples.min(b.request_count);
            b
        })
        .collect();

    buckets.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.request_count.cmp(&a.request_count))
            .then_with(|| a.display_name.cmp(&b.display_name))
    });

    let mut source_total_requests = 0i64;
    let mut source_total_tokens = 0i64;
    for b in &buckets {
        source_total_requests = sat_add_nonneg(source_total_requests, b.request_count);
        source_total_tokens = sat_add_nonneg(source_total_tokens, b.total_tokens);
    }

    let mut dropped = 0usize;
    if buckets.len() > MAX_REPORT_ITEMS {
        dropped = buckets.len() - MAX_REPORT_ITEMS;
        buckets.truncate(MAX_REPORT_ITEMS);
    }

    let mut items: Vec<ReportItem> = buckets
        .into_iter()
        .map(|b| {
            let mut ttft_avg = None;
            let mut ttft_samples = b.ttft_samples;
            if ttft_samples > 0 {
                let v = round_duration_mean(b.ttft_sum_ms as f64 / ttft_samples as f64);
                if (MIN_TTFT_AVERAGE_MS..=MAX_DURATION_AVG_MS).contains(&v) {
                    ttft_avg = Some(v);
                } else {
                    ttft_samples = 0;
                }
            }
            let mut latency_avg = None;
            let mut latency_samples = b.latency_samples;
            if latency_samples > 0 {
                let v = round_duration_mean(b.latency_sum_ms as f64 / latency_samples as f64);
                if (0.0..=MAX_DURATION_AVG_MS).contains(&v) && v > 0.0 {
                    latency_avg = Some(v);
                } else if b.latency_sum_ms == 0 {
                    latency_avg = Some(0.0);
                } else {
                    latency_samples = 0;
                }
            }
            ReportItem {
                model: b.display_name,
                total_tokens: b.total_tokens.to_string(),
                input_tokens: b.input_tokens.to_string(),
                output_tokens: b.output_tokens.to_string(),
                cache_read_tokens: b.cache_read_tokens.to_string(),
                cache_write_tokens: b.cache_write_tokens.to_string(),
                reasoning_tokens: b.reasoning_tokens.to_string(),
                request_count: b.request_count.to_string(),
                success_count: b.success_count.to_string(),
                ttft_avg_ms: ttft_avg,
                ttft_samples: ttft_samples.to_string(),
                latency_avg_ms: latency_avg,
                latency_samples: latency_samples.to_string(),
            }
        })
        .collect();

    let mut truncated_by_size = false;
    loop {
        let payload = ReportPayload {
            schema_version: SCHEMA_VERSION,
            revision: revision.to_string(),
            reporting_client: REPORTING_CLIENT.to_string(),
            items: items.clone(),
        };
        let encoded = serde_json::to_string(&payload)
            .map_err(|error| format!("encode ranking report: {error}"))?;
        if encoded.len() <= MAX_REPORT_BYTES || items.is_empty() {
            let mut canonical = items.clone();
            canonical.sort_by(|a, b| a.model.cmp(&b.model));
            let digest_bytes = serde_json::to_vec(&canonical)
                .map_err(|error| format!("encode ranking content digest: {error}"))?;
            let sum = Sha256::digest(&digest_bytes);
            let content_digest: String = sum.iter().map(|b| format!("{b:02x}")).collect();

            let mut total_requests = 0i64;
            let mut total_tokens = 0i64;
            for item in &items {
                if let Ok(req) = item.request_count.parse::<i64>() {
                    total_requests = sat_add_nonneg(total_requests, req);
                }
                if let Ok(tok) = item.total_tokens.parse::<i64>() {
                    total_tokens = sat_add_nonneg(total_tokens, tok);
                }
            }

            return Ok(BuiltReport {
                payload,
                payload_json: encoded,
                content_digest,
                total_requests,
                total_tokens,
                source_total_requests,
                source_total_tokens,
                model_count: items.len() as i64,
                dropped_models: dropped,
                truncated_by_size,
            });
        }
        items.pop();
        dropped += 1;
        truncated_by_size = true;
    }
}

fn sat_add_nonneg(a: i64, b: i64) -> i64 {
    let a = a.max(0);
    if b <= 0 {
        return a;
    }
    a.saturating_add(b)
}

fn round_duration_mean(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        return 0.0;
    }
    let rounded = (v * 100.0).round() / 100.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}
