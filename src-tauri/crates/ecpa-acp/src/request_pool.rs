//! Multi-account request concurrency pool with priority tiers, routing
//! strategies, async slot queuing, and per-(account, model) cooldown tracking.
use super::*;
use std::collections::BTreeSet;
use std::fmt::Display;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const DEFAULT_MAX_GLOBAL_CONCURRENCY: usize = 16;
pub(super) const MIN_GLOBAL_CONCURRENCY: usize = 1;
pub(super) const MAX_GLOBAL_CONCURRENCY: usize = 128;
pub(super) const DEFAULT_QUEUE_WAIT_MS: u64 = 3000;
pub(super) const MAX_QUEUE_WAIT_MS: u64 = 60_000;
pub(super) const DEFAULT_MAX_FAILOVER_ATTEMPTS: usize = 2;
pub(super) const MAX_FAILOVER_ATTEMPTS: usize = 8;
pub(super) const DEFAULT_COOLDOWN_BASE_SECS: u64 = 60;
pub(super) const MIN_COOLDOWN_BASE_SECS: u64 = 5;
pub(super) const MAX_COOLDOWN_BASE_SECS: u64 = 3600;
pub(super) const DEFAULT_COOLDOWN_MAX_SECS: u64 = 600;
pub(super) const MIN_COOLDOWN_MAX_SECS: u64 = 10;
pub(super) const MAX_COOLDOWN_MAX_SECS: u64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoutingStrategy {
    #[default]
    RoundRobin,
    LeastBusy,
    FillFirst,
    Weighted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PoolSettings {
    #[serde(alias = "account_pool")]
    pub account_pool: bool,
    #[serde(alias = "routing_strategy")]
    pub routing_strategy: RoutingStrategy,
    #[serde(alias = "max_global_concurrency")]
    pub max_global_concurrency: usize,
    #[serde(alias = "max_live_sessions")]
    pub max_live_sessions: usize,
    #[serde(alias = "queue_wait_ms")]
    pub queue_wait_ms: u64,
    #[serde(alias = "max_failover_attempts")]
    pub max_failover_attempts: usize,
    #[serde(alias = "cooldown_base_secs")]
    pub cooldown_base_secs: u64,
    #[serde(alias = "cooldown_max_secs")]
    pub cooldown_max_secs: u64,
    #[serde(alias = "prompt_profile")]
    pub prompt_profile: bridge::PromptProfile,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self {
            account_pool: false,
            routing_strategy: RoutingStrategy::RoundRobin,
            max_global_concurrency: DEFAULT_MAX_GLOBAL_CONCURRENCY,
            max_live_sessions: agent::DEFAULT_MAX_LIVE,
            queue_wait_ms: DEFAULT_QUEUE_WAIT_MS,
            max_failover_attempts: DEFAULT_MAX_FAILOVER_ATTEMPTS,
            cooldown_base_secs: DEFAULT_COOLDOWN_BASE_SECS,
            cooldown_max_secs: DEFAULT_COOLDOWN_MAX_SECS,
            prompt_profile: bridge::PromptProfile::Append,
        }
    }
}

fn check_range<T: PartialOrd + Display>(val: T, min: T, max: T, label: &str, unit: &str) -> Result<(), String> {
    if val < min || val > max {
        return Err(format!("{label} must be between {min} and {max}{unit}"));
    }
    Ok(())
}

impl PoolSettings {
    pub(crate) fn validate(&self) -> Result<(), String> {
        check_range(self.max_global_concurrency, MIN_GLOBAL_CONCURRENCY, MAX_GLOBAL_CONCURRENCY, "ACP global max concurrency", "")?;
        check_range(self.max_live_sessions, agent::MIN_MAX_LIVE, agent::MAX_MAX_LIVE, "ACP max live sessions", "")?;
        check_range(self.queue_wait_ms, 0, MAX_QUEUE_WAIT_MS, "ACP queue wait timeout", " ms")?;
        check_range(self.max_failover_attempts, 0, MAX_FAILOVER_ATTEMPTS, "ACP failover attempts", "")?;
        check_range(self.cooldown_base_secs, MIN_COOLDOWN_BASE_SECS, MAX_COOLDOWN_BASE_SECS, "ACP cooldown base", " seconds")?;
        check_range(self.cooldown_max_secs, self.cooldown_base_secs.max(MIN_COOLDOWN_MAX_SECS), MAX_COOLDOWN_MAX_SECS, "ACP cooldown max", " seconds")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountRoute {
    pub id: String,
    pub profile: PathBuf,
}

#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub route: AccountRoute,
    pub priority: u32,
    pub weight: u32,
    pub max_concurrency: usize,
    pub proxy_url: Option<String>,
}

impl Candidate {
    fn default_primary(route: AccountRoute) -> Self {
        Self { route, priority: 0, weight: 1, max_concurrency: 1, proxy_url: None }
    }

    pub(super) fn from_account(account: &accounts::Account, profile: PathBuf) -> Self {
        Self {
            route: AccountRoute { id: account.id.clone(), profile },
            priority: account.priority,
            weight: account.weight.max(1),
            max_concurrency: account.max_concurrency.max(1) as usize,
            proxy_url: account.proxy_url.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CooldownSnapshot {
    pub model: Option<String>,
    pub reason: String,
    pub until_epoch_secs: u64,
    pub remaining_secs: u64,
    pub consecutive_failures: u32,
}

#[derive(Clone, Debug)]
struct CooldownEntry {
    until: Instant,
    until_epoch_secs: u64,
    consecutive_failures: u32,
    reason: String,
}

#[derive(Default)]
struct AccountCooldowns {
    account: Option<CooldownEntry>,
    models: BTreeMap<String, CooldownEntry>,
}

impl AccountCooldowns {
    fn retain_active(&mut self, now: Instant) -> bool {
        if self.account.as_ref().is_some_and(|e| e.until <= now) {
            self.account = None;
        }
        self.models.retain(|_, e| e.until > now);
        self.account.is_some() || !self.models.is_empty()
    }
}

#[derive(Clone)]
struct ActiveSlot {
    slot_id: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct SchedulerState {
    active: BTreeMap<String, Vec<ActiveSlot>>,
    weighted_scores: BTreeMap<String, i64>,
    cooldowns: BTreeMap<String, AccountCooldowns>,
}

pub(super) struct Pool {
    inner: Mutex<SchedulerState>,
    pub root: Mutex<Option<PathBuf>>,
    settings: Mutex<PoolSettings>,
    rr_cursor: AtomicUsize,
    next_slot_id: AtomicU64,
    pinned_waiters: AtomicUsize,
    notify: Arc<tokio::sync::Notify>,
    stopped: AtomicBool,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            inner: Mutex::new(SchedulerState::default()),
            root: Mutex::new(None),
            settings: Mutex::new(PoolSettings::default()),
            rr_cursor: AtomicUsize::new(0),
            next_slot_id: AtomicU64::new(1),
            pinned_waiters: AtomicUsize::new(0),
            notify: Arc::new(tokio::sync::Notify::new()),
            stopped: AtomicBool::new(false),
        }
    }
}

impl Pool {
    pub fn settings(&self) -> PoolSettings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn is_active(&self) -> bool {
        self.root.lock().ok().is_some_and(|r| r.is_some())
    }

    pub fn is_enabled(&self) -> bool {
        self.is_active() || self.settings.lock().ok().is_some_and(|s| s.account_pool)
    }

    pub fn set_root(&self, root: Option<PathBuf>) -> Result<(), String> {
        *self.root.lock().map_err(|_| "ACP pool unavailable")? = root;
        Ok(())
    }

    pub fn set_settings(&self, settings: PoolSettings) -> bool {
        let changed = self
            .settings
            .lock()
            .map(|mut g| if *g == settings { false } else { *g = settings; true })
            .unwrap_or(false);
        if changed {
            self.notify.notify_waiters();
        }
        changed
    }

    pub fn wake_waiters(&self) { self.notify.notify_waiters(); }
    pub fn mark_running(&self) { self.stopped.store(false, Ordering::Release); }

    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(inner) = self.inner.lock() {
            for slot in inner.active.values().flatten() {
                slot.cancel.store(true, Ordering::Release);
            }
        }
        self.notify.notify_waiters();
    }

    pub fn active_count(&self) -> usize {
        self.inner.lock().map(|i| i.active.values().map(Vec::len).sum()).unwrap_or(0)
    }

    pub fn active_for(&self, account_id: &str) -> usize {
        self.inner.lock().map(|i| i.active.get(account_id).map_or(0, Vec::len)).unwrap_or(0)
    }

    pub fn active_counts_by_account(&self) -> BTreeMap<String, usize> {
        self.inner
            .lock()
            .map(|i| i.active.iter().filter(|(_, s)| !s.is_empty()).map(|(id, s)| (id.clone(), s.len())).collect())
            .unwrap_or_default()
    }

    pub fn record_failure(&self, account_id: &str, model: Option<&str>, kind: rpc::Rejection) {
        let settings = self.settings();
        let (base_secs, reason, account_wide) = match kind {
            rpc::Rejection::Quota => (settings.cooldown_base_secs, "rate_limited", false),
            rpc::Rejection::Overloaded => ((settings.cooldown_base_secs / 2).max(5), "overloaded", false),
            rpc::Rejection::Timeout => ((settings.cooldown_base_secs / 2).max(5), "timeout", false),
            rpc::Rejection::Authentication | rpc::Rejection::Permission => (settings.cooldown_max_secs, "auth_required", true),
            rpc::Rejection::AccountRestricted => (settings.cooldown_max_secs, "account_restricted", true),
            rpc::Rejection::Unknown => ((settings.cooldown_base_secs / 4).max(5), "upstream_error", false),
            rpc::Rejection::InvalidRequest => return,
        };
        let model_key = (!account_wide).then_some(model).flatten();
        let now = Instant::now();
        let now_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        if let Ok(mut inner) = self.inner.lock() {
            let slot = inner.cooldowns.entry(account_id.to_string()).or_default();
            let prev = match model_key {
                Some(m) => slot.models.get(m).map_or(0, |e| e.consecutive_failures),
                None => slot.account.as_ref().map_or(0, |e| e.consecutive_failures),
            };
            let failures = prev.saturating_add(1);
            let exp = 1_u64.checked_shl(failures.saturating_sub(1).min(10)).unwrap_or(u64::MAX);
            let duration_secs = base_secs.saturating_mul(exp).min(settings.cooldown_max_secs).max(1);
            let entry = CooldownEntry {
                until: now + Duration::from_secs(duration_secs),
                until_epoch_secs: now_epoch.saturating_add(duration_secs),
                consecutive_failures: failures,
                reason: reason.to_string(),
            };
            match model_key {
                Some(m) => { slot.models.insert(m.to_string(), entry); }
                None => { slot.account = Some(entry); }
            }
        }
        self.notify.notify_waiters();
    }

    pub fn record_spawn_failure(&self, account_id: &str) {
        self.record_failure(account_id, None, rpc::Rejection::Unknown);
    }

    pub fn record_success(&self, account_id: &str, model: Option<&str>) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(cd) = inner.cooldowns.get_mut(account_id) {
                cd.account = None;
                if let Some(m) = model {
                    cd.models.remove(m);
                }
                if cd.models.is_empty() {
                    inner.cooldowns.remove(account_id);
                }
            }
        }
    }

    pub fn reset_cooldown(&self, account_id: Option<&str>) {
        if let Ok(mut inner) = self.inner.lock() {
            match account_id {
                Some(target) => { inner.cooldowns.remove(target); }
                None => inner.cooldowns.clear(),
            }
        }
        self.notify.notify_waiters();
    }

    pub fn remove_account(&self, account_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.cooldowns.remove(account_id);
            inner.weighted_scores.remove(account_id);
        }
    }

    pub fn cooldowns_by_account(&self) -> BTreeMap<String, Vec<CooldownSnapshot>> {
        let mut result = BTreeMap::new();
        let now = Instant::now();
        if let Ok(mut inner) = self.inner.lock() {
            inner.cooldowns.retain(|_, cd| cd.retain_active(now));
            for (account_id, cd) in &inner.cooldowns {
                let to_snap = |model: Option<String>, e: &CooldownEntry| CooldownSnapshot {
                    model,
                    reason: e.reason.clone(),
                    until_epoch_secs: e.until_epoch_secs,
                    remaining_secs: e.until.saturating_duration_since(now).as_secs().max(1),
                    consecutive_failures: e.consecutive_failures,
                };
                let mut snaps = Vec::with_capacity(usize::from(cd.account.is_some()) + cd.models.len());
                if let Some(e) = &cd.account { snaps.push(to_snap(None, e)); }
                snaps.extend(cd.models.iter().map(|(m, e)| to_snap(Some(m.clone()), e)));
                if !snaps.is_empty() {
                    result.insert(account_id.clone(), snaps);
                }
            }
        }
        result
    }
}

fn is_cooled_down(cooldowns: &BTreeMap<String, AccountCooldowns>, id: &str, model: Option<&str>, now: Instant) -> bool {
    cooldowns.get(id).is_some_and(|cd| {
        cd.account.as_ref().is_some_and(|e| e.until > now)
            || model.is_some_and(|m| cd.models.get(m).is_some_and(|e| e.until > now))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AdmissionError {
    Busy,
    Disconnected,
    Stale,
    NoHealthyAccount(String),
    Cancelled,
}

enum Candidates {
    Shared(Arc<Vec<Candidate>>),
    Owned(Vec<Candidate>),
}

impl Candidates {
    fn as_slice(&self) -> &[Candidate] {
        match self {
            Self::Shared(v) => v.as_slice(),
            Self::Owned(v) => v.as_slice(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn select<'a>(
    candidates: &'a [Candidate],
    primary_idx: Option<usize>,
    inner: &mut SchedulerState,
    settings: &PoolSettings,
    rr_cursor: &AtomicUsize,
    pinned: Option<&AccountRoute>,
    model: Option<&str>,
    excluded: &BTreeSet<String>,
    operating: &BTreeSet<String>,
    runtime: &HashMap<String, AccountRuntime>,
    now: Instant,
) -> Result<&'a Candidate, AdmissionError> {
    if !inner.cooldowns.is_empty() {
        inner.cooldowns.retain(|_, cd| cd.retain_active(now));
    }
    let total_active: usize = inner.active.values().map(Vec::len).sum();

    if let Some(pin) = pinned {
        let candidate = candidates.iter().find(|c| c.route == *pin).ok_or(AdmissionError::Stale)?;
        if runtime.get(&pin.id).is_some_and(|e| e.auth_state == AccountAuthState::AuthRequired) {
            return Err(AdmissionError::Stale);
        }
        let account_active = inner.active.get(&pin.id).map_or(0, Vec::len);
        if operating.contains(&pin.id)
            || total_active >= settings.max_global_concurrency
            || account_active >= candidate.max_concurrency
        {
            return Err(AdmissionError::Busy);
        }
        return Ok(candidate);
    }

    // Stack-allocated candidate index buffer (0 heap allocs for <= 64 accounts).
    let mut stack_buf = [0_usize; accounts::MAX_ACCOUNTS + 1];
    let mut heap_buf = Vec::new();
    let use_stack = candidates.len() <= stack_buf.len();
    let mut avail_len = 0_usize;
    let (mut any_healthy, mut saw_cooled_down, mut saw_auth_required) = (false, false, false);
    let mut min_priority = u32::MAX;

    let bare_model = model.map(|m| m.strip_prefix("acp/").unwrap_or(m));
    let (has_excluded, has_operating, has_cooldowns, has_runtime) =
        (!excluded.is_empty(), !operating.is_empty(), !inner.cooldowns.is_empty(), !runtime.is_empty());

    for (idx, candidate) in candidates.iter().enumerate() {
        let id = &candidate.route.id;
        if (has_excluded && excluded.contains(id)) || (has_operating && operating.contains(id)) {
            continue;
        }
        if has_runtime {
            if let Some(rt) = runtime.get(id) {
                if rt.auth_state == AccountAuthState::AuthRequired {
                    saw_auth_required = true;
                    continue;
                }
                if let Some(bare) = bare_model {
                    if !rt.models.is_empty() && !model_supported_bare(&rt.models, bare) {
                        continue;
                    }
                }
            }
        }
        if has_cooldowns && is_cooled_down(&inner.cooldowns, id, model, now) {
            saw_cooled_down = true;
            continue;
        }
        any_healthy = true;
        let acct_active = if total_active == 0 { 0 } else { inner.active.get(id).map_or(0, Vec::len) };
        if total_active < settings.max_global_concurrency && acct_active < candidate.max_concurrency {
            if candidate.priority < min_priority {
                min_priority = candidate.priority;
                avail_len = 0;
                heap_buf.clear();
            }
            if candidate.priority == min_priority {
                if use_stack {
                    stack_buf[avail_len] = idx;
                    avail_len += 1;
                } else {
                    heap_buf.push(idx);
                }
            }
        }
    }

    if !any_healthy {
        return Err(if saw_cooled_down {
            AdmissionError::NoHealthyAccount("All eligible ACP accounts are currently cooling down".into())
        } else if saw_auth_required {
            AdmissionError::NoHealthyAccount("All eligible ACP accounts require attention before they can be used".into())
        } else if !excluded.is_empty() {
            AdmissionError::NoHealthyAccount("No additional healthy ACP accounts remain for failover".into())
        } else {
            AdmissionError::Disconnected
        });
    }
    let tier: &[usize] = if use_stack { &stack_buf[..avail_len] } else { &heap_buf[..] };
    if tier.is_empty() {
        return Err(AdmissionError::Busy);
    }

    match settings.routing_strategy {
        RoutingStrategy::FillFirst => {
            let chosen = primary_idx
                .filter(|p| tier.contains(p))
                .unwrap_or(tier[0]);
            Ok(&candidates[chosen])
        }
        RoutingStrategy::RoundRobin => {
            Ok(&candidates[tier[rr_cursor.fetch_add(1, Ordering::Relaxed) % tier.len()]])
        }
        RoutingStrategy::LeastBusy => {
            let start = rr_cursor.fetch_add(1, Ordering::Relaxed) % tier.len();
            let score = |idx: usize| {
                let c = &candidates[idx];
                let active = inner.active.get(&c.route.id).map_or(0, Vec::len);
                (active.saturating_mul(10_000) / c.max_concurrency.max(1), active)
            };
            let mut best = tier[start];
            let mut best_score = score(best);
            for offset in 1..tier.len() {
                let idx = tier[(start + offset) % tier.len()];
                let s = score(idx);
                if s < best_score {
                    best = idx;
                    best_score = s;
                }
            }
            Ok(&candidates[best])
        }
        RoutingStrategy::Weighted => {
            let total_weight: i64 = tier.iter().map(|&i| i64::from(candidates[i].weight.max(1))).sum();
            let (mut best_idx, mut best_score) = (tier[0], i64::MIN);
            for &idx in tier {
                let c = &candidates[idx];
                let entry = inner.weighted_scores.entry(c.route.id.clone()).or_insert(0);
                *entry += i64::from(c.weight.max(1));
                if *entry > best_score {
                    best_score = *entry;
                    best_idx = idx;
                }
            }
            let chosen = &candidates[best_idx];
            if let Some(score) = inner.weighted_scores.get_mut(&chosen.route.id) {
                *score -= total_weight;
            }
            Ok(chosen)
        }
    }
}

fn model_supported_bare(models: &[AcpModel], bare: &str) -> bool {
    models.iter().any(|m| m.id == bare || (!m.reasoning_variants.is_empty() && m.reasoning_variants.values().any(|v| v == bare)))
}

pub(super) struct Guard {
    app: ecpa_core::runtime::AppHandle,
    slot_id: u64,
    pub account: AccountRoute,
    pub proxy_url: Option<String>,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let state = self.app.state::<AcpState>();
        if let Ok(mut inner) = state.request_pool.inner.lock() {
            if let Some(slots) = inner.active.get_mut(&self.account.id) {
                slots.retain(|s| s.slot_id != self.slot_id);
                if slots.is_empty() {
                    inner.active.remove(&self.account.id);
                }
            }
        }
        if state.request_pool.pinned_waiters.load(Ordering::Acquire) > 0 {
            state.request_pool.notify.notify_waiters();
        } else {
            state.request_pool.notify.notify_one();
        }
    }
}

struct PinnedWaiterGuard<'a>(&'a AtomicUsize);
impl Drop for PinnedWaiterGuard<'_> {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Release); }
}

fn resolve_candidates_for_request(
    state: &AcpState,
    root: Option<&Path>,
) -> Result<(Candidates, Option<usize>), AdmissionError> {
    let cached = root.and_then(|r| accounts::read_cached_candidates(r).ok());
    let status = state.status.lock().map_err(|_| AdmissionError::Disconnected)?;
    if !status.upstream_enabled || (root.is_none() && !status.authenticated) {
        return Err(AdmissionError::Disconnected);
    }
    let profile_path = Path::new(&status.profile);
    if !profile_path.is_absolute() && root.is_none() {
        return Err(AdmissionError::Disconnected);
    }
    if let Some((registry, cands)) = cached {
        if let Some(idx) = cands.iter().position(|c| c.route.id == status.active_account) {
            if !status.authenticated || cands[idx].route.profile == profile_path {
                return Ok((Candidates::Shared(cands), Some(idx)));
            }
            let mut owned = (*cands).clone();
            owned[idx].route.profile = profile_path.to_path_buf();
            return Ok((Candidates::Owned(owned), Some(idx)));
        }
        if status.authenticated && !status.active_account.is_empty() && profile_path.is_absolute() {
            if let Some(acc) = registry.accounts.iter().find(|a| a.id == status.active_account) {
                if acc.enabled {
                    let mut owned = Vec::with_capacity(cands.len() + 1);
                    owned.push(Candidate::from_account(acc, profile_path.to_path_buf()));
                    owned.extend(cands.iter().cloned());
                    return Ok((Candidates::Owned(owned), Some(0)));
                }
            } else if !status.accounts.iter().any(|a| a.id == status.active_account && !a.enabled) {
                let mut owned = Vec::with_capacity(cands.len() + 1);
                owned.push(Candidate::default_primary(AccountRoute {
                    id: status.active_account.clone(),
                    profile: profile_path.to_path_buf(),
                }));
                owned.extend(cands.iter().cloned());
                return Ok((Candidates::Owned(owned), Some(0)));
            }
        }
        return Ok((Candidates::Shared(cands), None));
    }
    if !status.authenticated || status.accounts.iter().any(|a| a.id == status.active_account && !a.enabled) {
        return Ok((Candidates::Owned(Vec::new()), None));
    }
    let route = AccountRoute { id: status.active_account.clone(), profile: profile_path.to_path_buf() };
    let primary = match status.accounts.iter().find(|a| a.id == status.active_account) {
        Some(acc) => Candidate::from_account(acc, route.profile),
        None => Candidate::default_primary(route),
    };
    Ok((Candidates::Owned(vec![primary]), Some(0)))
}

fn try_begin_request(
    app: &ecpa_core::runtime::AppHandle,
    pinned: Option<&AccountRoute>,
    model: Option<&str>,
    excluded: &BTreeSet<String>,
) -> Result<Guard, AdmissionError> {
    let state = app.state::<AcpState>();
    if state.request_pool.stopped.load(Ordering::Acquire) {
        return Err(AdmissionError::Cancelled);
    }
    let root = state.request_pool.root.lock().map_err(|_| AdmissionError::Disconnected)?.clone();
    let (candidates, primary_idx) = resolve_candidates_for_request(state.inner(), root.as_deref())?;
    if candidates.as_slice().is_empty() {
        return Err(if pinned.is_some() { AdmissionError::Stale } else { AdmissionError::Disconnected });
    }
    let settings = state.request_pool.settings();
    let operating = state.operating_accounts.lock().map_err(|_| AdmissionError::Disconnected)?;
    let runtime = state.account_runtime.lock().map_err(|_| AdmissionError::Disconnected)?;
    let mut inner = state.request_pool.inner.lock().map_err(|_| AdmissionError::Disconnected)?;
    let chosen = select(
        candidates.as_slice(),
        primary_idx,
        &mut inner,
        &settings,
        &state.request_pool.rr_cursor,
        pinned,
        model,
        excluded,
        &operating,
        &runtime,
        Instant::now(),
    )?
    .clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let slot_id = state.request_pool.next_slot_id.fetch_add(1, Ordering::Relaxed);
    inner.active.entry(chosen.route.id.clone()).or_default().push(ActiveSlot { slot_id, cancel: cancel.clone() });
    Ok(Guard { app: app.clone(), slot_id, account: chosen.route, proxy_url: chosen.proxy_url, cancel })
}

pub(super) async fn acquire_request(
    app: &ecpa_core::runtime::AppHandle,
    pinned: Option<&AccountRoute>,
    model: Option<&str>,
    excluded: &BTreeSet<String>,
) -> Result<Guard, AdmissionError> {
    let state = app.state::<AcpState>();
    let wait_ms = state.request_pool.settings().queue_wait_ms;
    let deadline = (wait_ms > 0).then(|| Instant::now() + Duration::from_millis(wait_ms));
    let notify = state.request_pool.notify.clone();
    let _pinned = pinned.map(|_| {
        state.request_pool.pinned_waiters.fetch_add(1, Ordering::AcqRel);
        PinnedWaiterGuard(&state.request_pool.pinned_waiters)
    });
    loop {
        let notified = notify.notified();
        match try_begin_request(app, pinned, model, excluded) {
            Ok(admitted) => return Ok(admitted),
            Err(AdmissionError::Busy) => {
                let Some(deadline) = deadline else { return Err(AdmissionError::Busy) };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(AdmissionError::Busy);
                }
                let _ = tokio::time::timeout(remaining, notified).await;
            }
            Err(other) => return Err(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, priority: u32, weight: u32, max_concurrency: usize) -> Candidate {
        Candidate { route: AccountRoute { id: id.into(), profile: PathBuf::from(id) }, priority, weight, max_concurrency, proxy_url: None }
    }

    fn pick<'a>(
        cands: &'a [Candidate],
        primary_idx: Option<usize>,
        inner: &mut SchedulerState,
        settings: &PoolSettings,
        rr: &AtomicUsize,
        pinned: Option<&AccountRoute>,
        model: Option<&str>,
        runtime: &HashMap<String, AccountRuntime>,
        now: Instant,
    ) -> Result<&'a Candidate, AdmissionError> {
        let empty = BTreeSet::new();
        select(cands, primary_idx, inner, settings, rr, pinned, model, &empty, &empty, runtime, now)
    }

    #[test]
    fn pool_limits_global_occupancy_and_never_reroutes_a_pinned_turn() {
        let settings = PoolSettings { max_global_concurrency: 4, routing_strategy: RoutingStrategy::FillFirst, ..Default::default() };
        let cands: Vec<_> = (0..6).map(|id| cand(&id.to_string(), 0, 1, 1)).collect();
        let (mut inner, rr, empty_rt, now) = (SchedulerState::default(), AtomicUsize::new(0), HashMap::new(), Instant::now());
        for (idx, c) in cands[..4].iter().enumerate() {
            assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, None, None, &empty_rt, now).unwrap().route, c.route);
            inner.active.entry(c.route.id.clone()).or_default().push(ActiveSlot { slot_id: idx as u64, cancel: Arc::new(AtomicBool::new(false)) });
            assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, Some(&c.route), None, &empty_rt, now).unwrap_err(), AdmissionError::Busy);
        }
        assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, None, None, &empty_rt, now).unwrap_err(), AdmissionError::Busy);
        inner.active.remove(&cands[0].route.id);
        assert_eq!(pick(&cands[..1], Some(0), &mut inner, &settings, &rr, Some(&cands[1].route), None, &empty_rt, now).unwrap_err(), AdmissionError::Stale);
        assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, Some(&cands[4].route), None, &empty_rt, now).unwrap().route, cands[4].route);
        let rt = HashMap::from([(cands[4].route.id.clone(), AccountRuntime { auth_state: AccountAuthState::AuthRequired, ..Default::default() })]);
        assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, Some(&cands[4].route), None, &rt, now).unwrap_err(), AdmissionError::Stale);
    }

    #[test]
    fn routing_strategies_priority_tiers_and_per_model_cooldowns_work() {
        let (empty_rt, now, rr) = (HashMap::new(), Instant::now(), AtomicUsize::new(0));
        let cands = vec![cand("a", 0, 1, 2), cand("b", 0, 1, 2), cand("backup", 1, 1, 2)];
        let mut settings = PoolSettings { routing_strategy: RoutingStrategy::RoundRobin, ..Default::default() };
        let mut inner = SchedulerState::default();
        let first = pick(&cands, Some(0), &mut inner, &settings, &rr, None, Some("m1"), &empty_rt, now).unwrap().route.id.clone();
        let second = pick(&cands, Some(0), &mut inner, &settings, &rr, None, Some("m1"), &empty_rt, now).unwrap().route.id.clone();
        assert_ne!(first, second);
        assert!(matches!(first.as_str(), "a" | "b") && matches!(second.as_str(), "a" | "b"));

        for id in ["a", "b"] {
            inner.cooldowns.entry(id.into()).or_default().models.insert(
                "m1".into(),
                CooldownEntry { until: now + Duration::from_secs(60), until_epoch_secs: 9_999_999_999, consecutive_failures: 1, reason: "rate_limited".into() },
            );
        }
        assert_eq!(pick(&cands, Some(0), &mut inner, &settings, &rr, None, Some("m1"), &empty_rt, now).unwrap().route.id, "backup");
        assert!(matches!(pick(&cands, Some(0), &mut inner, &settings, &rr, None, Some("m2"), &empty_rt, now).unwrap().route.id.as_str(), "a" | "b"));

        inner.cooldowns.clear();
        settings.routing_strategy = RoutingStrategy::Weighted;
        let weighted = vec![cand("heavy", 0, 3, 4), cand("light", 0, 1, 4)];
        let heavy_count = (0..8).filter(|_| pick(&weighted, Some(0), &mut inner, &settings, &rr, None, None, &empty_rt, now).unwrap().route.id == "heavy").count();
        assert_eq!(heavy_count, 6);

        settings.routing_strategy = RoutingStrategy::LeastBusy;
        inner.active.insert("heavy".into(), vec![ActiveSlot { slot_id: 1, cancel: Arc::new(AtomicBool::new(false)) }]);
        assert_eq!(pick(&weighted, Some(0), &mut inner, &settings, &rr, None, None, &empty_rt, now).unwrap().route.id, "light");
    }

    #[test]
    fn cooldown_exponential_backoff_and_reset_work() {
        let pool = Pool::default();
        pool.set_settings(PoolSettings { cooldown_base_secs: 30, cooldown_max_secs: 100, ..Default::default() });
        for (failures, min_s, max_s) in [(1, 29, 30), (2, 59, 60), (3, 99, 100)] {
            pool.record_failure("acc1", Some("m1"), rpc::Rejection::Quota);
            let snap = &pool.cooldowns_by_account()["acc1"];
            assert_eq!(snap.len(), 1);
            assert_eq!(snap[0].consecutive_failures, failures);
            assert!((min_s..=max_s).contains(&snap[0].remaining_secs));
        }
        pool.record_success("acc1", Some("m1"));
        assert!(pool.cooldowns_by_account().is_empty());

        pool.record_failure("acc1", Some("m1"), rpc::Rejection::Quota);
        pool.record_failure("acc2", Some("m1"), rpc::Rejection::Quota);
        pool.reset_cooldown(Some("acc1"));
        let snap = pool.cooldowns_by_account();
        assert!(!snap.contains_key("acc1") && snap.contains_key("acc2"));
        pool.reset_cooldown(None);
        assert!(pool.cooldowns_by_account().is_empty());
    }
}
