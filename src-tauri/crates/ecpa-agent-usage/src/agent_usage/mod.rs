mod antigravity;
mod claude;
mod codex;
mod copilot;
mod dsh;
mod gemini;
mod grokbuild;
mod kimi;
mod mcode;
mod opencode;
mod pi;
mod stepcode;
mod workbuddy;
mod zcode;
mod zstd_frames;

use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use crate::agent_usage_store::{self, AgentUsageQuery, AgentUsageReport, AgentUsageStorage, AgentUsageSyncResult};

pub(crate) use antigravity::{
    covered_steps as antigravity_covered_steps, session_database as antigravity_session_database,
    session_id as antigravity_session_id,
};

pub(super) const MAX_SCAN_FILES: usize = 20_000;
pub(super) const MAX_JSON_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_JSON_LINE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_MODEL_NAME_CHARS: usize = 120;
const MAX_WALK_DEPTH: usize = 16;

pub(crate) const SPEED_MIN_OUTPUT_TOKENS: u64 = 100;
pub(crate) const SPEED_MIN_GENERATION_MS: u64 = 100;
pub(crate) const SPEED_ESTIMATE_MIN_OUTPUT_TOKENS: u64 = 200;
pub(crate) const SPEED_ESTIMATE_MIN_DURATION_MS: u64 = 1000;
pub(crate) const SPEED_MAX_TPS: u64 = 10_000;
pub(crate) const SPEED_ESTIMATE_MAX_DURATION_MS: u64 = 3_600_000;

const SYNC_PROGRESS_EVENT: &str = "agent-usage-sync-progress";
const SYNCED_EVENT: &str = "agent-usage-synced";
const SYNC_INTERVAL_PREFERENCE: &str = "cpa-gui.usage-agent-refresh-interval.v1";
const BACKGROUND_SYNC_INTERVALS: [i64; 5] = [0, 300_000, 900_000, 1_800_000, 3_600_000];
const DEFAULT_BACKGROUND_SYNC_INTERVAL: i64 = 0;
const BACKGROUND_SYNC_STARTUP_DELAY_SECS: u64 = 20;
const BACKGROUND_SYNC_TICK_SECS: u64 = 60;

pub(crate) const SOURCE_NAMES: &[&str] = &[
    "claude", "codex", "mcode", "opencode", "omp", "pi", "copilot", "gemini",
    "antigravity", "kimi", "workbuddy", "codebuddy", "dsh", "grokbuild", "zcode", "stepcode",
];

#[derive(Debug, Default, Clone)]
pub(crate) struct UsageCounter {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_creation_tokens: u64,
    pub(crate) cache_creation_1h_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) total_tokens: u64,
    pub(crate) cost_usd: f64,
    pub(crate) reported_cost_usd: f64,
    pub(crate) reported_samples: u64,
    pub(crate) samples: u64,
    pub(crate) speed_output_tokens: u64,
    pub(crate) speed_generation_ms: u64,
    pub(crate) est_speed_output_tokens: u64,
    pub(crate) est_speed_duration_ms: u64,
}

impl UsageCounter {
    pub(super) fn new(input: u64, output: u64, cache_read: u64, cache_creation: u64, reasoning: u64) -> Option<Self> {
        let total = input.saturating_add(output).saturating_add(cache_read).saturating_add(cache_creation);
        (total > 0).then_some(Self {
            input_tokens: input, output_tokens: output, cache_creation_tokens: cache_creation,
            cache_read_tokens: cache_read, reasoning_tokens: reasoning, total_tokens: total, samples: 1,
            ..Default::default()
        })
    }

    pub(super) fn with_cost(mut self, cost: Option<f64>) -> Self {
        if let Some(c) = cost.filter(|c| c.is_finite() && *c > 0.0) {
            self.cost_usd = c;
            self.reported_cost_usd = c;
            self.reported_samples = 1;
        }
        self
    }

    pub(super) fn with_1h(mut self, cc_1h: u64) -> Self {
        self.cache_creation_1h_tokens = cc_1h.min(self.cache_creation_tokens);
        self
    }

    pub(super) fn with_estimated_latency_ms(mut self, latency_ms: Option<u64>) -> Self {
        if let Some(ms) = latency_ms {
            if self.output_tokens >= SPEED_ESTIMATE_MIN_OUTPUT_TOKENS
                && ms >= SPEED_ESTIMATE_MIN_DURATION_MS
                && ms <= SPEED_ESTIMATE_MAX_DURATION_MS
                && self.output_tokens.saturating_mul(1000) <= SPEED_MAX_TPS.saturating_mul(ms)
            {
                self.est_speed_output_tokens = self.output_tokens;
                self.est_speed_duration_ms = ms;
            }
        }
        self
    }

    pub(super) fn with_exact_generation_ms(mut self, generation_ms: Option<u64>) -> Self {
        if let Some(ms) = generation_ms {
            if self.output_tokens >= SPEED_MIN_OUTPUT_TOKENS
                && ms >= SPEED_MIN_GENERATION_MS
                && ms <= SPEED_ESTIMATE_MAX_DURATION_MS
                && self.output_tokens.saturating_mul(1000) <= SPEED_MAX_TPS.saturating_mul(ms)
            {
                self.speed_output_tokens = self.output_tokens;
                self.speed_generation_ms = ms;
            }
        }
        self
    }
}

pub(super) fn estimated_latency_ms(start_ms: i64, end_ms: i64) -> Option<u64> {
    let diff = end_ms.checked_sub(start_ms)?;
    (100..=SPEED_ESTIMATE_MAX_DURATION_MS as i64).contains(&diff).then_some(diff as u64)
}

#[derive(Debug, Default, Clone)]
pub(crate) struct FileDelta {
    pub(crate) daily: BTreeMap<(String, String), UsageCounter>,
    pub(crate) hourly: BTreeMap<(String, u8, String), UsageCounter>,
    pub(crate) claimed_ids: Vec<String>,
}

#[derive(Default)]
pub(crate) struct SourceSyncContext {
    codex_index: Option<codex::CodexSourceIndex>,
    pi_known_files: HashSet<PathBuf>,
    pub(crate) seen_ids: HashSet<String>,
}

#[derive(Default)]
pub struct AgentUsageState {
    syncing: AtomicBool,
    last_sync_millis: AtomicI64,
}

struct SyncGuard<'a>(&'a AtomicBool);
impl<'a> SyncGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Option<Self> { (!flag.swap(true, Ordering::SeqCst)).then_some(Self(flag)) }
}
impl Drop for SyncGuard<'_> {
    fn drop(&mut self) { self.0.store(false, Ordering::SeqCst); }
}

fn background_interval_millis(preferences: &BTreeMap<String, String>) -> i64 {
    preferences.get(SYNC_INTERVAL_PREFERENCE).and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| BACKGROUND_SYNC_INTERVALS.contains(v)).unwrap_or(DEFAULT_BACKGROUND_SYNC_INTERVAL)
}

fn sync_due(last_sync_millis: i64, interval_millis: i64, now_millis: i64) -> bool {
    interval_millis > 0 && (last_sync_millis <= 0 || now_millis.saturating_sub(last_sync_millis) >= interval_millis)
}

fn now_millis() -> i64 { Local::now().timestamp_millis() }

fn run_sync(app: &ecpa_core::runtime::AppHandle) -> Result<AgentUsageSyncResult, String> {
    let state = app.state::<AgentUsageState>();
    let Some(_guard) = SyncGuard::acquire(&state.syncing) else {
        return Ok(AgentUsageSyncResult { skipped: true, ..Default::default() });
    };
    let outcome = sync_store(app);
    if outcome.is_ok() { state.last_sync_millis.store(now_millis(), Ordering::SeqCst); }
    let _ = app.emit_to("main", SYNCED_EVENT, outcome.as_ref().ok());
    outcome
}

fn sync_store(app: &ecpa_core::runtime::AppHandle) -> Result<AgentUsageSyncResult, String> {
    let home = app.path().home_dir().map_err(|e| format!("Failed to get user directory: {e}"))?;
    let proxy_db = ecpa_usage::usage_database_path().ok();
    let mut conn = agent_usage_store::open_store()?;
    agent_usage_store::sync(&mut conn, &home, proxy_db.as_deref(), |progress| {
        if app.host().is_ui_active() { let _ = app.emit_to("main", SYNC_PROGRESS_EVENT, progress); }
    })
}

pub fn start_background_sync(app: ecpa_core::runtime::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(BACKGROUND_SYNC_STARTUP_DELAY_SECS));
        loop {
            let interval = ecpa_core::app_settings::get_usage_view_preferences()
                .map(|p| background_interval_millis(&p)).unwrap_or(DEFAULT_BACKGROUND_SYNC_INTERVAL);
            let last = app.state::<AgentUsageState>().last_sync_millis.load(Ordering::SeqCst);
            if sync_due(last, interval, now_millis()) {
                if let Err(error) = run_sync(&app) { eprintln!("Background Agent usage sync failed: {error}"); }
            }
            std::thread::sleep(std::time::Duration::from_secs(BACKGROUND_SYNC_TICK_SECS));
        }
    });
}

async fn run_blocking<T: Send + 'static>(label: &str, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    ecpa_core::runtime::async_runtime::spawn_blocking(f).await.map_err(|e| format!("{label}: {e}"))?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_usage(app: ecpa_core::runtime::AppHandle, query: Option<AgentUsageQuery>) -> Result<AgentUsageReport, String> {
    let (syncing, query) = (app.state::<AgentUsageState>().syncing.load(Ordering::SeqCst), query.unwrap_or_default());
    run_blocking("Failed to read local Agent usage", move || {
        let mut report = agent_usage_store::report(&agent_usage_store::open_store()?, &query)?;
        report.syncing = syncing;
        Ok(report)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn sync_agent_usage(app: ecpa_core::runtime::AppHandle) -> Result<AgentUsageSyncResult, String> {
    run_blocking("Failed to sync local Agent usage", move || run_sync(&app)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_usage_storage() -> Result<AgentUsageStorage, String> {
    run_blocking("Failed to read Agent usage storage", move || {
        let path = agent_usage_store::store_path()?;
        if !path.is_file() { return Ok(agent_usage_store::empty_storage()); }
        agent_usage_store::storage(&agent_usage_store::open_store_at(&path)?, &path)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn clear_agent_usage_history(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    run_blocking("Failed to clear Agent usage history", move || {
        let state = app.state::<AgentUsageState>();
        let Some(_guard) = SyncGuard::acquire(&state.syncing) else {
            return Err("Agent usage sync is running; try again when it finishes".to_string());
        };
        agent_usage_store::clear(&agent_usage_store::open_store()?)?;
        state.last_sync_millis.store(0, Ordering::SeqCst);
        Ok(())
    }).await
}

// ---------------------------------------------------------------------------
// Source dispatch & parallel parsing
// ---------------------------------------------------------------------------

pub(crate) fn source_files(home: &Path, source: &str) -> Vec<PathBuf> {
    let mut files = match source {
        "claude" => claude::discover_files(home),
        "codex" => codex::discover_files(home),
        "mcode" => mcode::discover_files(home),
        "opencode" => opencode::discover_files(home),
        "omp" => pi::discover_omp_files(home),
        "pi" => pi::discover_pi_files(home),
        "copilot" => copilot::discover_files(home),
        "gemini" => gemini::discover_files(home),
        "antigravity" => antigravity::discover_files(home),
        "kimi" => kimi::discover_files(home),
        "workbuddy" => workbuddy::discover_workbuddy_files(home),
        "codebuddy" => workbuddy::discover_codebuddy_files(home),
        "dsh" => dsh::discover_files(home),
        "grokbuild" => grokbuild::discover_files(home),
        "zcode" => zcode::discover_files(home),
        "stepcode" => stepcode::discover_files(home),
        _ => Vec::new(),
    };
    files.truncate(MAX_SCAN_FILES);
    files
}

pub(crate) fn source_uses_cross_file_dedup(source: &str) -> bool {
    matches!(source, "claude" | "kimi" | "dsh" | "stepcode")
}

pub(crate) fn source_supports_parallel_files(source: &str) -> bool {
    !source_uses_cross_file_dedup(source) && source != "codex"
}

pub(crate) fn normalize_key_slashes(raw: &str) -> String {
    #[cfg(windows)] { raw.replace('/', "\\") }
    #[cfg(not(windows))] { raw.to_string() }
}

pub(crate) fn logical_file_key(source: &str, path: &Path) -> String {
    match source {
        "antigravity" => format!("{source}:v2:{}", normalize_key_slashes(&path.to_string_lossy())),
        "codex" => {
            let name = codex::logical_filename(path);
            if !name.is_empty() { format!("{source}:{name}") } else { format!("{source}:{}", normalize_key_slashes(&path.to_string_lossy())) }
        }
        _ => format!("{source}:{}", normalize_key_slashes(&path.to_string_lossy())),
    }
}

pub(crate) fn build_source_context(source: &str, all_files: &[PathBuf], needs_codex_index: bool) -> SourceSyncContext {
    let mut ctx = SourceSyncContext::default();
    if source == "pi" { ctx.pi_known_files = pi::build_pi_known_files(all_files); }
    else if source == "codex" && needs_codex_index { ctx.codex_index = Some(codex::CodexSourceIndex::build(all_files)); }
    ctx
}

#[cfg(test)]
pub(crate) fn read_usage_file(path: &Path, source: &str, delta: &mut FileDelta) -> Result<(), ()> {
    read_usage_file_with_context(path, source, &mut SourceSyncContext::default(), delta)
}

pub(crate) fn read_usage_file_with_context(path: &Path, source: &str, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    match source {
        "claude" => claude::read_file(path, ctx, delta),
        "codex" => codex::read_file(path, ctx, delta),
        "kimi" => kimi::read_file(path, ctx, delta),
        "dsh" => dsh::read_file(path, ctx, delta),
        "stepcode" => stepcode::read_file(path, ctx, delta),
        _ => read_usage_file_parallel(path, source, ctx, delta),
    }
}

fn read_usage_file_parallel(path: &Path, source: &str, ctx: &SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    match source {
        "mcode" => mcode::read_file(path, delta),
        "opencode" => opencode::read_file(path, delta),
        "omp" => pi::read_omp_file(path, delta),
        "pi" => pi::read_pi_file(path, ctx, delta),
        "copilot" => copilot::read_file(path, delta),
        "gemini" => gemini::read_file(path, delta),
        "antigravity" => antigravity::read_file(path, delta),
        "workbuddy" => workbuddy::read_workbuddy_file(path, delta),
        "codebuddy" => workbuddy::read_codebuddy_file(path, delta),
        "grokbuild" => grokbuild::read_file(path, delta),
        "zcode" => zcode::read_file(path, delta),
        _ => Ok(()),
    }
}

fn with_owner_dedup(
    key: &str, cross_file_dedup: bool, ctx: &mut SourceSyncContext,
    seen_by_owner: &mut HashMap<String, Vec<String>>, f: impl FnOnce(&mut SourceSyncContext) -> Result<FileDelta, ()>,
) -> Result<FileDelta, ()> {
    let prev = if cross_file_dedup {
        let owned = seen_by_owner.remove(key).unwrap_or_default();
        for id in &owned { ctx.seen_ids.remove(id); }
        owned
    } else { Vec::new() };
    match f(ctx) {
        Ok(delta) => {
            if cross_file_dedup { seen_by_owner.insert(key.to_string(), delta.claimed_ids.clone()); }
            Ok(delta)
        }
        Err(()) => {
            if cross_file_dedup && !prev.is_empty() {
                ctx.seen_ids.extend(prev.iter().cloned());
                seen_by_owner.insert(key.to_string(), prev);
            }
            Err(())
        }
    }
}

pub(crate) fn parse_source_changed_files(
    source: &str, files: &[(PathBuf, (i64, i64), String)], changed_indices: &[usize],
    ctx: &mut SourceSyncContext, seen_by_owner: &mut HashMap<String, Vec<String>>,
) -> HashMap<usize, Result<FileDelta, ()>> {
    if changed_indices.is_empty() { return HashMap::new(); }
    if source == "claude" && changed_indices.len() >= 4 {
        return par_map(changed_indices, 4, |&idx| (idx, claude::parse_file_candidates(&files[idx].0)))
            .into_iter()
            .map(|(idx, res)| (idx, with_owner_dedup(&files[idx].2, true, ctx, seen_by_owner, |ctx| {
                let mut delta = FileDelta::default();
                claude::apply_candidates(res?, ctx, &mut delta);
                Ok(delta)
            }))).collect();
    }
    if source == "codex" && changed_indices.len() >= 4 {
        return par_map(changed_indices, 4, |&idx| (idx, codex::parse_rollout_events(&files[idx].0)))
            .into_iter()
            .map(|(idx, res)| (idx, res.map(|events| {
                let mut delta = FileDelta::default();
                codex::apply_parsed_events(&files[idx].0, events, ctx, &mut delta);
                delta
            }))).collect();
    }
    if source_supports_parallel_files(source) && changed_indices.len() >= 4 {
        let ctx_ref = &*ctx;
        return par_map(changed_indices, 4, |&idx| {
            let mut delta = FileDelta::default();
            (idx, read_usage_file_parallel(&files[idx].0, source, ctx_ref, &mut delta).map(|()| delta))
        }).into_iter().collect();
    }
    let dedup = source_uses_cross_file_dedup(source);
    changed_indices.iter().map(|&idx| {
        let (path, _, key) = &files[idx];
        (idx, with_owner_dedup(key, dedup, ctx, seen_by_owner, |ctx| {
            let mut delta = FileDelta::default();
            read_usage_file_with_context(path, source, ctx, &mut delta)?;
            Ok(delta)
        }))
    }).collect()
}

pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], min_par: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4);
    if items.len() < min_par || workers <= 1 { return items.iter().map(f).collect(); }
    let chunk_size = items.len().div_ceil(workers);
    std::thread::scope(|s| {
        let handles: Vec<_> = items.chunks(chunk_size).map(|c| { let f = &f; s.spawn(move || c.iter().map(f).collect::<Vec<_>>()) }).collect();
        let mut out = Vec::with_capacity(items.len());
        for h in handles { out.extend(h.join().expect("usage parallel worker panicked")); }
        out
    })
}

// ---------------------------------------------------------------------------
// Proxy Codex fallback
// ---------------------------------------------------------------------------

pub(crate) fn proxy_codex_delta(path: &Path) -> Option<FileDelta> {
    if !path.is_file() { return None; }
    let conn = open_sqlite_readonly(path).ok()?;
    let mut prices: HashMap<String, [f64; 4]> = HashMap::new();
    let _ = for_each_sqlite_row(
        &conn,
        "SELECT model, source_model_id, prompt_per_1m, completion_per_1m, cache_read_per_1m, cache_creation_per_1m FROM model_prices",
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, [r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?])),
        |(model, source_id, price)| {
            prices.insert(model.to_ascii_lowercase(), price);
            if !source_id.trim().is_empty() { prices.insert(source_id.to_ascii_lowercase(), price); }
        },
    );
    let mut delta = FileDelta::default();
    let latency_expr = if sqlite_has_column(&conn, "usage_events", "latency_ms") { "latency_ms" } else { "0" };
    let ttft_expr = if sqlite_has_column(&conn, "usage_events", "ttft_ms") { "ttft_ms" } else { "NULL" };
    let failed_expr = if sqlite_has_column(&conn, "usage_events", "failed") { "failed" } else { "0" };
    let canceled_expr = if sqlite_has_column(&conn, "usage_events", "canceled") { "canceled" } else { "0" };
    let sql = format!(
        "SELECT timestamp, model, response_model, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, {latency_expr}, {ttft_expr}, {failed_expr}, {canceled_expr} FROM usage_events WHERE lower(trim(executor_type)) IN ('codexexecutor', 'codexwebsocketsexecutor', 'codexautoexecutor', 'codex') OR (trim(executor_type) = '' AND lower(trim(source)) = 'codex') ORDER BY timestamp_ms ASC"
    );
    for_each_sqlite_row(
        &conn, &sql,
        |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            [row_u64(r, 3), row_u64(r, 4), row_u64(r, 5), row_u64(r, 6), row_u64(r, 7), row_u64(r, 8)],
            r.get::<_, Option<i64>>(9).ok().flatten().unwrap_or(0),
            r.get::<_, Option<i64>>(10).ok().flatten(),
            r.get::<_, Option<i64>>(11).ok().flatten().unwrap_or(0) != 0,
            r.get::<_, Option<i64>>(12).ok().flatten().unwrap_or(0) != 0,
        )),
        |(ts, model, resp, [input, output, reasoning, cache_read, cache_creation, total], latency_ms, ttft_ms, failed, canceled)| {
            let Ok(time) = DateTime::parse_from_rfc3339(&ts).map(|t| t.with_timezone(&Local)) else { return };
            let model = if model.trim().is_empty() { resp } else { model };
            let fresh = input.saturating_sub(cache_read.saturating_add(cache_creation));
            let cost_usd = prices.get(&model.to_ascii_lowercase()).map_or(0.0, |[p, c, cr, cc]| {
                (fresh as f64 * p + output as f64 * c + cache_read as f64 * cr + cache_creation as f64 * cc) / 1_000_000.0
            });
            let mut counter = UsageCounter {
                input_tokens: fresh, output_tokens: output, reasoning_tokens: reasoning,
                cache_read_tokens: cache_read, cache_creation_tokens: cache_creation,
                total_tokens: if total == 0 { input.saturating_add(output) } else { total },
                cost_usd, samples: 1, ..Default::default()
            };
            if !failed && !canceled {
                counter = match ttft_ms {
                    Some(ttft) if ttft > 0 => {
                        if latency_ms > ttft {
                            counter.with_exact_generation_ms(Some((latency_ms - ttft) as u64))
                        } else {
                            counter
                        }
                    }
                    _ => counter.with_estimated_latency_ms((latency_ms > 0).then_some(latency_ms as u64)),
                };
            }
            record_sample(&mut delta, time, Some(model), counter);
        },
    ).ok()?;
    (!delta.daily.is_empty()).then_some(delta)
}

// ---------------------------------------------------------------------------
// Shared streaming JSONL, SQLite, discovery & counter framework
// ---------------------------------------------------------------------------

#[inline]
fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    const W: usize = std::mem::size_of::<usize>();
    const LO: usize = usize::MAX / 0xFF;
    const HI: usize = LO << 7;
    let (splat, mut i) = (LO * (needle as usize), 0);
    while i + W <= haystack.len() {
        let xor = usize::from_ne_bytes(haystack[i..i + W].try_into().unwrap()) ^ splat;
        let mask = xor.wrapping_sub(LO) & !xor & HI;
        if mask != 0 {
            let off = if cfg!(target_endian = "little") { mask.trailing_zeros() } else { mask.leading_zeros() } as usize >> 3;
            return Some(i + off);
        }
        i += W;
    }
    haystack[i..].iter().position(|&b| b == needle).map(|p| i + p)
}

#[inline]
pub(super) fn bytes_contains(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else { return true };
    if needle.len() > haystack.len() { return false; }
    let (end, mut i) = (haystack.len() - rest.len(), 0);
    while i < end {
        let Some(rel) = find_byte(&haystack[i..end], first) else { return false };
        let pos = i + rel;
        if &haystack[pos + 1..pos + 1 + rest.len()] == rest { return true; }
        i = pos + 1;
    }
    false
}

/// Streams a JSONL (or `.zst`/`.zstd`) file line-by-line with a 64KB `BufReader`,
/// discarding lines that do not contain any byte-substring needle BEFORE deserialization.
pub(super) fn for_each_jsonl_bytes(path: &Path, needles: &[&[u8]], mut on_line: impl FnMut(usize, &[u8])) -> Result<(), ()> {
    let mut reader = zstd_frames::open_jsonl_reader(path)?;
    let (mut buffer, mut line_index) = (Vec::with_capacity(4096), 0usize);
    loop {
        buffer.clear();
        if reader.read_until(b'\n', &mut buffer).map_err(|_| ())? == 0 { break; }
        line_index += 1;
        if buffer.len() <= MAX_JSON_LINE_BYTES && (needles.is_empty() || needles.iter().any(|n| bytes_contains(&buffer, n))) {
            on_line(line_index, &buffer);
        }
    }
    Ok(())
}

pub(super) fn for_each_jsonl_value(path: &Path, needles: &[&[u8]], mut on_value: impl FnMut(usize, Value)) -> Result<(), ()> {
    for_each_jsonl_bytes(path, needles, |idx, bytes| {
        if let Ok(value) = serde_json::from_slice::<Value>(bytes) { on_value(idx, value); }
    })
}

pub(super) fn parse_timestamp_value(field: &Value) -> Option<DateTime<Local>> {
    if let Some(text) = field.as_str() {
        if let Ok(time) = DateTime::parse_from_rfc3339(text) { return Some(time.with_timezone(&Local)); }
        if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            return date.and_hms_opt(0, 0, 0).and_then(|n| Local.from_local_datetime(&n).single().or_else(|| Local.from_local_datetime(&n).earliest()));
        }
    }
    let inner = field.get("completed").or_else(|| field.get("created")).unwrap_or(field);
    let n = inner.as_f64().filter(|n| n.is_finite())?;
    let ms = if n.abs() > 10_000_000_000.0 { n } else { n * 1000.0 };
    (ms > 0.0 && ms <= i64::MAX as f64).then(|| DateTime::from_timestamp_millis(ms as i64).map(|t| t.with_timezone(&Local))).flatten()
}

pub(super) fn first_timestamp(fields: &[&Option<Value>], mtime: Option<DateTime<Local>>) -> Option<DateTime<Local>> {
    fields.iter().copied().flatten().find_map(parse_timestamp_value).or(mtime)
}

pub(super) fn open_sqlite_readonly(path: &Path) -> Result<Connection, rusqlite::Error> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    Ok(conn)
}

/// Runs `f` on a read-only SQLite connection, automatically retrying on a temp snapshot copy on transient lock/IO errors.
pub(super) fn with_sqlite_readonly<T>(path: &Path, snapshot_prefix: &str, mut f: impl FnMut(&Connection) -> Result<T, ()>) -> Result<T, ()> {
    let attempt = |db: &Path, f: &mut dyn FnMut(&Connection) -> Result<T, ()>| f(&open_sqlite_readonly(db).map_err(|_| ())?);
    attempt(path, &mut f).or_else(|()| {
        let snapshot = copy_sqlite_snapshot(path, snapshot_prefix).ok_or(())?;
        let outcome = attempt(&snapshot, &mut f);
        if let Some(dir) = snapshot.parent() { let _ = fs::remove_dir_all(dir); }
        outcome
    })
}

pub(super) fn read_sqlite_file(path: &Path, prefix: &str, f: impl FnMut(&Connection) -> Result<(), ()>) -> Result<(), ()> {
    if !is_non_empty_regular_file(path) { return Ok(()); }
    with_sqlite_readonly(path, prefix, f)
}

pub(super) fn for_each_sqlite_row<T>(
    conn: &Connection, sql: &str,
    mut map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    mut on_row: impl FnMut(T),
) -> Result<(), ()> {
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) if is_transient_sqlite_error(&e) => return Err(()),
        Err(_) => return Ok(()),
    };
    let iter = match stmt.query_map([], |r| map(r)) {
        Ok(it) => it,
        Err(e) if is_transient_sqlite_error(&e) => return Err(()),
        Err(_) => return Ok(()),
    };
    for item in iter {
        match item {
            Ok(v) => on_row(v),
            Err(e) if is_transient_sqlite_error(&e) => return Err(()),
            Err(_) => {}
        }
    }
    Ok(())
}

pub(crate) fn row_u64(row: &rusqlite::Row<'_>, idx: usize) -> u64 {
    row.get::<_, i64>(idx).unwrap_or(0).max(0) as u64
}

pub(super) fn sqlite_table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [table], |r| r.get::<_, bool>(0)).unwrap_or(false)
}

pub(crate) fn sqlite_has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else { return false };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else { return false };
    let found = rows.flatten().any(|name| name.eq_ignore_ascii_case(column));
    found
}

pub(crate) fn with_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub(crate) fn is_sqlite_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("db") || e.eq_ignore_ascii_case("sqlite") || e.eq_ignore_ascii_case("sqlite3"))
}

pub(super) fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

pub(super) fn file_name_str(path: &Path) -> Option<&str> { path.file_name()?.to_str() }

pub(super) fn is_regular_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_type().is_dir() && !m.file_type().is_symlink()).unwrap_or(false)
}

fn collect_from_roots(roots: impl IntoIterator<Item = PathBuf>, accept: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots.into_iter().collect::<BTreeSet<_>>() { collect_files_under(&root, &mut files, accept); }
    files
}
pub(super) fn collect_ext_from_roots(roots: impl IntoIterator<Item = PathBuf>, ext: &str) -> Vec<PathBuf> {
    collect_from_roots(roots, &|p| has_ext(p, ext))
}
pub(super) fn collect_named_from_roots(roots: impl IntoIterator<Item = PathBuf>, name: &str) -> Vec<PathBuf> {
    collect_from_roots(roots, &|p| file_name_str(p).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

pub(super) fn sanitize_opt(raw: &str) -> Option<String> {
    let s = sanitize_model_name(raw);
    (!s.is_empty()).then_some(s)
}

pub(super) fn model_opt(raw: Option<String>) -> Option<String> { raw.as_deref().and_then(sanitize_opt) }

pub(super) fn opt_u64(v: Option<f64>) -> u64 {
    v.filter(|n| n.is_finite() && *n >= 0.0 && *n <= u64::MAX as f64).map_or(0, |n| n.round() as u64)
}

pub(super) fn claim_dedup_id(ctx: &mut SourceSyncContext, delta: &mut FileDelta, id: String) -> bool {
    if !ctx.seen_ids.insert(id.clone()) { return false; }
    delta.claimed_ids.push(id);
    true
}

/// Extracts `(input, output, cache_read, cache_write, reasoning)` from common flat usage objects.
pub(super) fn extract_standard_tokens(usage: &Map<String, Value>) -> (u64, u64, u64, u64, u64) {
    (
        first_counter(usage, &["input_tokens", "inputTokens", "input"]).unwrap_or(0),
        first_counter(usage, &["output_tokens", "outputTokens", "output"]).unwrap_or(0),
        first_counter(usage, &["cache_read_input_tokens", "cacheReadInputTokens", "cache_read_tokens", "cacheReadTokens", "cacheRead", "cache_read"]).unwrap_or(0),
        first_counter(usage, &["cache_creation_input_tokens", "cacheCreationInputTokens", "cache_write_tokens", "cache_creation_tokens", "cacheWriteTokens", "cacheWrite", "cache_write", "cacheCreation"]).unwrap_or(0),
        first_counter(usage, &["reasoning_tokens", "reasoningTokens", "reasoning"]).unwrap_or(0),
    )
}

/// Shared flat JSONL usage extractor (used by legacy `mcode`, `zcode`, `copilot` JSONL records).
pub(super) fn record_flat_usage(
    value: &Value, path: &Path, delta: &mut FileDelta,
    add_reasoning_to_output: bool, strip_slash_model: bool, read_cost: bool,
) {
    let Some(object) = value.as_object() else { return };
    let container = object.get("message").and_then(Value::as_object).unwrap_or(object);
    let Some(usage) = container.get("usage").and_then(Value::as_object) else { return };
    let (input, output, cache_read, cache_write, reasoning) = extract_standard_tokens(usage);
    let out = if add_reasoning_to_output { output.saturating_add(reasoning) } else { output };
    let Some(mut counter) = UsageCounter::new(input, out, cache_read, cache_write, reasoning) else { return };
    let Some(time) = sample_time(value, path) else { return };
    if read_cost {
        let cost = first_cost(container, &["costUSD", "cost_usd", "cost"])
            .or_else(|| usage.get("cost").and_then(Value::as_object).and_then(|c| first_cost(c, &["total"])));
        counter = counter.with_cost(cost);
    }
    let model = string_field(container, &["model", "modelName", "model_id"])
        .or_else(|| string_field(usage, &["model", "modelName"]))
        .and_then(|m| sanitize_opt(if strip_slash_model { m.split_once('/').map_or(m.as_str(), |(_, r)| r) } else { &m }));
    record_sample(delta, time, model, counter);
}

pub(crate) fn add_counter(target: &mut UsageCounter, delta: &UsageCounter) {
    target.input_tokens = target.input_tokens.saturating_add(delta.input_tokens);
    target.output_tokens = target.output_tokens.saturating_add(delta.output_tokens);
    target.cache_creation_tokens = target.cache_creation_tokens.saturating_add(delta.cache_creation_tokens);
    target.cache_creation_1h_tokens = target.cache_creation_1h_tokens.saturating_add(delta.cache_creation_1h_tokens);
    target.cache_read_tokens = target.cache_read_tokens.saturating_add(delta.cache_read_tokens);
    target.reasoning_tokens = target.reasoning_tokens.saturating_add(delta.reasoning_tokens);
    target.total_tokens = target.total_tokens.saturating_add(delta.total_tokens);
    target.cost_usd += delta.cost_usd;
    target.reported_cost_usd += delta.reported_cost_usd;
    target.reported_samples = target.reported_samples.saturating_add(delta.reported_samples);
    target.samples = target.samples.saturating_add(delta.samples);
    target.speed_output_tokens = target.speed_output_tokens.saturating_add(delta.speed_output_tokens);
    target.speed_generation_ms = target.speed_generation_ms.saturating_add(delta.speed_generation_ms);
    target.est_speed_output_tokens = target.est_speed_output_tokens.saturating_add(delta.est_speed_output_tokens);
    target.est_speed_duration_ms = target.est_speed_duration_ms.saturating_add(delta.est_speed_duration_ms);
}

pub(super) fn record_sample(delta: &mut FileDelta, time: DateTime<Local>, model: Option<String>, mut counter: UsageCounter) {
    let (day, hour, model) = (time.format("%Y-%m-%d").to_string(), time.hour() as u8, model.unwrap_or_default());
    if counter.samples == 0 { counter.samples = 1; }
    add_counter(delta.daily.entry((day.clone(), model.clone())).or_default(), &counter);
    add_counter(delta.hourly.entry((day, hour, model)).or_default(), &counter);
}

pub(super) fn sanitize_model_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || matches!(trimmed.to_ascii_lowercase().as_str(), "unknown" | "none" | "null") {
        return String::new();
    }
    trimmed.chars().filter(|c| !c.is_control()).take(MAX_MODEL_NAME_CHARS).collect::<String>().trim().to_string()
}

pub(super) fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub(super) fn is_non_empty_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_type().is_file() && m.len() > 0).unwrap_or(false)
}

pub(super) fn file_mtime(path: &Path) -> Option<DateTime<Local>> {
    fs::metadata(path).ok()?.modified().ok().map(DateTime::<Local>::from)
}

pub(super) fn is_transient_sqlite_error(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::*;
    matches!(error.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked | SystemIoFailure | CannotOpen | FileLockingProtocolFailed))
}

pub(super) fn copy_sqlite_snapshot(database: &Path, prefix: &str) -> Option<PathBuf> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).ok()?;
    let target = dir.join(database.file_name()?);
    fs::copy(database, &target).ok()?;
    for suffix in ["-wal", "-shm"] {
        let src = with_path_suffix(database, suffix);
        if src.is_file() { let _ = fs::copy(src, with_path_suffix(&target, suffix)); }
    }
    Some(target)
}

pub(super) fn collect_files_under(root: &Path, files: &mut Vec<PathBuf>, accept: &dyn Fn(&Path) -> bool) {
    if root.is_dir() { walk_directory(root, files, accept, 0); }
}

fn walk_directory(dir: &Path, files: &mut Vec<PathBuf>, accept: &dyn Fn(&Path) -> bool, depth: usize) {
    if depth > MAX_WALK_DEPTH || files.len() >= MAX_SCAN_FILES { return; }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        if files.len() >= MAX_SCAN_FILES { return; }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        let ft = meta.file_type();
        if ft.is_symlink() { continue; }
        if ft.is_dir() { walk_directory(&path, files, accept, depth + 1); }
        else if ft.is_file() && accept(&path) { files.push(path); }
    }
}

pub(super) fn local_from_epoch_ms(ms: i64) -> Option<DateTime<Local>> {
    if ms <= 0 { return None; }
    let adjusted = if ms < 10_000_000_000 { ms.saturating_mul(1000) } else { ms };
    DateTime::from_timestamp_millis(adjusted).map(|dt| dt.with_timezone(&Local))
}

pub(super) fn sample_time(value: &Value, path: &Path) -> Option<DateTime<Local>> {
    extract_local_timestamp(value).or_else(|| file_mtime(path))
}

pub(super) fn extract_local_timestamp(value: &Value) -> Option<DateTime<Local>> {
    let object = value.as_object()?;
    ["timestamp", "time", "created_at", "createdAt", "date"]
        .iter().find_map(|k| object.get(*k).and_then(parse_timestamp_value))
        .or_else(|| ["message", "payload", "data"].iter().find_map(|k| object.get(*k).and_then(extract_local_timestamp)))
}

pub(super) fn string_field(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().filter_map(|k| object.get(*k)?.as_str()).map(str::trim).find(|s| !s.is_empty()).map(str::to_string)
}

pub(super) fn first_counter(map: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter().filter_map(|k| map.get(*k)).find_map(|v| {
        v.as_u64()
            .or_else(|| v.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
            .or_else(|| v.as_f64().filter(|n| n.is_finite() && *n >= 0.0 && *n <= u64::MAX as f64).map(|n| n.round() as u64))
    })
}

pub(super) fn first_cost(map: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter().filter_map(|k| map.get(*k)).find_map(|v| {
        v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok())).filter(|n| n.is_finite() && *n >= 0.0)
    })
}

#[cfg(test)]
mod tests;
