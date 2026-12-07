use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

pub(super) const MAX_ACCOUNTS: usize = 64;
pub(super) const MIN_WEIGHT: u32 = 1;
pub(super) const MAX_WEIGHT: u32 = 100;
pub(super) const MIN_ACCOUNT_CONCURRENCY: u32 = 1;
pub(super) const MAX_ACCOUNT_CONCURRENCY: u32 = 16;
pub(super) const ISOLATED_HOME: &str = "isolated-home";
pub(super) const DUPLICATE_EMAIL: &str = "This Google account is already saved. Add a different Google account, or select the existing account";
pub(super) const IDENTITY_UNKNOWN: &str = "Google identity could not be verified against saved accounts. The account was not added";

const ROUTE_CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_CACHE_ENTRIES: usize = 32;
const TOKEN_PARTS: &[&str] = &[".gemini", "antigravity-cli", "antigravity-oauth-token"];

fn default_true() -> bool { true }
fn default_one() -> u32 { 1 }

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Account {
    pub(super) id: String,
    pub(super) label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) email: Option<String>,
    // Historical local record only; missing `saved` in legacy files defaults to true.
    #[serde(default = "default_true")]
    pub(super) saved: bool,
    #[serde(default)]
    pub(super) isolated: bool,
    #[serde(default = "default_true")]
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) priority: u32,
    #[serde(default = "default_one")]
    pub(super) weight: u32,
    #[serde(default = "default_one", rename = "maxConcurrency", alias = "max_concurrency")]
    pub(super) max_concurrency: u32,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "proxyUrl", alias = "proxy_url")]
    pub(super) proxy_url: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountSettingsPatch {
    pub(super) label: Option<String>,
    pub(super) enabled: Option<bool>,
    pub(super) priority: Option<u32>,
    pub(super) weight: Option<u32>,
    pub(super) max_concurrency: Option<u32>,
    pub(super) proxy_url: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Accounts {
    pub(super) active: String,
    pub(super) accounts: Vec<Account>,
}

impl Default for Accounts {
    fn default() -> Self {
        Self {
            active: "default".into(),
            accounts: vec![Account {
                id: "default".into(),
                label: "Default".into(),
                email: None,
                saved: false,
                isolated: false,
                enabled: true,
                priority: 0,
                weight: 1,
                max_concurrency: 1,
                proxy_url: None,
            }],
        }
    }
}

struct CachedRegistry {
    root_stamp: FileStamp,
    file_stamp: FileStamp,
    accounts: Arc<Accounts>,
    candidates: Option<(Instant, Arc<Vec<request_pool::Candidate>>)>,
}

static ACCOUNTS_CACHE: LazyLock<RwLock<HashMap<PathBuf, CachedRegistry>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

pub(super) fn invalidate_cache(root: &Path) {
    if let Ok(mut cache) = ACCOUNTS_CACHE.write() {
        cache.remove(root);
    }
}

fn valid_id(id: &str) -> bool {
    id == "default" || (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn validate_label(label: &str) -> Result<&str, String> {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 80 || label.chars().any(char::is_control) {
        return Err("Enter an ACP account label of 1–80 characters without control characters".into());
    }
    Ok(trimmed)
}

pub(super) fn validate_weight(weight: u32) -> Result<u32, String> {
    (MIN_WEIGHT..=MAX_WEIGHT)
        .contains(&weight)
        .then_some(weight)
        .ok_or_else(|| format!("ACP account weight must be between {MIN_WEIGHT} and {MAX_WEIGHT}"))
}

pub(super) fn validate_max_concurrency(limit: u32) -> Result<u32, String> {
    (MIN_ACCOUNT_CONCURRENCY..=MAX_ACCOUNT_CONCURRENCY)
        .contains(&limit)
        .then_some(limit)
        .ok_or_else(|| format!("ACP account max concurrency must be between {MIN_ACCOUNT_CONCURRENCY} and {MAX_ACCOUNT_CONCURRENCY}"))
}

pub(super) fn validate_proxy_url(proxy: Option<&str>) -> Result<Option<String>, String> {
    const MSG: &str = "Enter a valid proxy URL (http://, https://, socks5://, socks5h://) or 'direct'";
    let Some(trimmed) = proxy.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    if trimmed.len() > 512 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(MSG.into());
    }
    if trimmed.eq_ignore_ascii_case("direct") {
        return Ok(Some("direct".into()));
    }
    let valid_scheme = ["http://", "https://", "socks5://", "socks5h://", "socks4://"]
        .iter()
        .any(|p| trimmed.len() > p.len() && trimmed.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes()));
    if !valid_scheme {
        return Err(MSG.into());
    }
    Ok(Some(trimmed.to_string()))
}

pub(super) fn resolve_proxy(account_proxy: Option<&str>, global_proxy: &str) -> String {
    match account_proxy.map(str::trim).filter(|p| !p.is_empty()) {
        None => global_proxy.to_string(),
        Some(p) if p.eq_ignore_ascii_case("direct") => String::new(),
        Some(p) => p.to_string(),
    }
}

// Refuse links at every existing component, including the root itself.
pub(super) fn safe_path(path: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err("Invalid ACP profile path".into());
        }
        current.push(component);
        if !matches!(component, std::path::Component::Prefix(_)) {
            check_not_symlink(&current)?;
        }
    }
    Ok(())
}

fn safe_relative_metadata(base: &Path, components: &[&str]) -> Result<Option<std::fs::Metadata>, String> {
    let mut current = base.to_path_buf();
    let mut last = None;
    for part in components {
        if *part == ".." || part.contains('/') || part.contains('\\') {
            return Err("Invalid ACP profile path".into());
        }
        current.push(part);
        last = check_not_symlink(&current)?;
    }
    Ok(last)
}

fn check_not_symlink(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if unsafe_path_metadata(&meta) => Err("ACP account paths must not contain symbolic links".into()),
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect ACP account path: {e}")),
    }
}

fn unsafe_path_metadata(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return meta.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn has_legacy_default_history(root: &Path) -> Result<bool, String> {
    if safe_relative_metadata(root, &["selected-model.json"])?.is_some_and(|m| m.is_file()) {
        return Ok(true);
    }
    for name in [".gemini", "workspace"] {
        safe_relative_metadata(root, &[name])?;
        let mut dirs = vec![root.join(name)];
        while let Some(dir) = dirs.pop() {
            let entries = match std::fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("Cannot inspect historical ACP profile: {e}")),
            };
            for entry in entries {
                let entry = entry.map_err(|e| format!("Cannot inspect historical ACP profile: {e}"))?;
                let kind = entry.file_type().map_err(|e| format!("Cannot inspect historical ACP profile: {e}"))?;
                if kind.is_dir() {
                    dirs.push(entry.path());
                } else {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn parse_and_validate_registry(bytes: &[u8]) -> Result<Accounts, String> {
    let mut registry: Accounts =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid ACP account registry: {e}"))?;
    if registry.accounts.is_empty() || registry.accounts.len() > MAX_ACCOUNTS {
        return Err("Invalid ACP account registry".into());
    }
    let mut has_active = false;
    for account in &mut registry.accounts {
        if !valid_id(&account.id)
            || validate_weight(account.weight).is_err()
            || validate_max_concurrency(account.max_concurrency).is_err()
        {
            return Err("Invalid ACP account registry".into());
        }
        account.label = validate_label(&account.label).map_err(|_| "Invalid ACP account registry")?.to_owned();
        account.proxy_url = validate_proxy_url(account.proxy_url.as_deref()).map_err(|_| "Invalid ACP account registry")?;
        has_active |= account.id == registry.active;
    }
    let mut ids = HashSet::with_capacity(registry.accounts.len());
    if !has_active || registry.accounts.iter().any(|a| !ids.insert(a.id.as_str())) {
        return Err("Invalid ACP account registry".into());
    }
    Ok(registry)
}

fn pool_profile_under_checked_accounts(accounts_dir: &Path, account: &Account) -> Option<PathBuf> {
    if !account.saved || !account.isolated || account.id == "default" || !valid_id(&account.id) {
        return None;
    }
    let parts = [account.id.as_str(), ISOLATED_HOME, TOKEN_PARTS[0], TOKEN_PARTS[1], TOKEN_PARTS[2]];
    let meta = safe_relative_metadata(accounts_dir, &parts).ok()??;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    Some(accounts_dir.join(&account.id).join(ISOLATED_HOME))
}

fn resolve_candidates(root: &Path, accounts: &Accounts) -> Vec<request_pool::Candidate> {
    let accounts_dir = root.join("accounts");
    let dir_ok = safe_relative_metadata(root, &["accounts"]).is_ok();
    let mut out = Vec::with_capacity(accounts.accounts.len());
    for account in accounts.accounts.iter().filter(|a| a.enabled && a.saved) {
        let profile = if account.id == "default" {
            Some(root.to_path_buf())
        } else if dir_ok {
            pool_profile_under_checked_accounts(&accounts_dir, account)
        } else {
            None
        };
        if let Some(profile) = profile {
            out.push(request_pool::Candidate::from_account(account, profile));
        }
    }
    out
}

fn store_cache(
    root: &Path,
    root_stamp: FileStamp,
    file_stamp: FileStamp,
    accounts: Arc<Accounts>,
    candidates: Option<(Instant, Arc<Vec<request_pool::Candidate>>)>,
) {
    if let Ok(mut cache) = ACCOUNTS_CACHE.write() {
        if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(root) {
            cache.clear();
        }
        cache.insert(root.to_path_buf(), CachedRegistry { root_stamp, file_stamp, accounts, candidates });
    }
}

fn read_cached_inner(
    root: &Path,
    need_candidates: bool,
) -> Result<(Arc<Accounts>, Option<Arc<Vec<request_pool::Candidate>>>), String> {
    let accounts_path = root.join("accounts.json");
    let root_meta = check_not_symlink(root)?;
    let file_meta = check_not_symlink(&accounts_path)?;
    if let (Some(rm), Some(fm)) = (&root_meta, &file_meta) {
        if fm.is_file() {
            let (root_stamp, file_stamp) = (FileStamp::from_metadata(rm), FileStamp::from_metadata(fm));
            let hit = ACCOUNTS_CACHE.read().ok().and_then(|cache| {
                let entry = cache.get(root)?;
                (entry.root_stamp == root_stamp && entry.file_stamp == file_stamp).then(|| {
                    let cands = need_candidates
                        .then(|| {
                            entry.candidates.as_ref().filter(|(at, _)| at.elapsed() < ROUTE_CACHE_TTL).map(|(_, c)| Arc::clone(c))
                        })
                        .flatten();
                    (Arc::clone(&entry.accounts), cands)
                })
            });
            if let Some((accounts, cands)) = hit {
                if !need_candidates {
                    return Ok((accounts, None));
                }
                if let Some(cands) = cands {
                    return Ok((accounts, Some(cands)));
                }
                let computed = Arc::new(resolve_candidates(root, &accounts));
                store_cache(root, root_stamp, file_stamp, Arc::clone(&accounts), Some((Instant::now(), Arc::clone(&computed))));
                return Ok((accounts, Some(computed)));
            }
        }
    }

    safe_path(root)?;
    safe_relative_metadata(root, &["accounts.json"])?;
    match std::fs::read(&accounts_path) {
        Ok(bytes) => {
            let accounts = Arc::new(parse_and_validate_registry(&bytes)?);
            let cands = need_candidates.then(|| Arc::new(resolve_candidates(root, &accounts)));
            if let (Some(rm), Some(fm)) = (&root_meta, &file_meta) {
                if fm.is_file() {
                    store_cache(
                        root,
                        FileStamp::from_metadata(rm),
                        FileStamp::from_metadata(fm),
                        Arc::clone(&accounts),
                        cands.as_ref().map(|c| (Instant::now(), Arc::clone(c))),
                    );
                }
            }
            Ok((accounts, cands))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            invalidate_cache(root);
            let mut registry = Accounts::default();
            registry.accounts[0].saved = has_legacy_default_history(root)?;
            let accounts = Arc::new(registry);
            let cands = need_candidates.then(|| Arc::new(resolve_candidates(root, &accounts)));
            Ok((accounts, cands))
        }
        Err(e) => Err(format!("Failed to read ACP accounts: {e}")),
    }
}

pub(super) fn read_cached(root: &Path) -> Result<Arc<Accounts>, String> {
    read_cached_inner(root, false).map(|(accounts, _)| accounts)
}

pub(super) fn read_cached_candidates(
    root: &Path,
) -> Result<(Arc<Accounts>, Arc<Vec<request_pool::Candidate>>), String> {
    read_cached_inner(root, true).map(|(accounts, cands)| (accounts, cands.unwrap()))
}

pub(super) fn read(root: &Path) -> Result<Accounts, String> {
    read_cached(root).map(|accounts| (*accounts).clone())
}

#[cfg(test)]
pub(super) fn read_uncached(root: &Path) -> Result<Accounts, String> {
    safe_path(&root.join("accounts.json"))?;
    match std::fs::read(root.join("accounts.json")) {
        Ok(bytes) => parse_and_validate_registry(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut registry = Accounts::default();
            registry.accounts[0].saved = has_legacy_default_history(root)?;
            Ok(registry)
        }
        Err(e) => Err(format!("Failed to read ACP accounts: {e}")),
    }
}

fn write(root: &Path, registry: &Accounts) -> Result<(), String> {
    safe_path(root)?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    set_private_mode(root, 0o700)?;
    let destination = root.join("accounts.json");
    safe_relative_metadata(root, &["accounts.json"])?;
    let temporary = root.join(format!(".accounts-{}.tmp", random_hex::<16>()?));
    let bytes = serde_json::to_vec(registry).map_err(|e| e.to_string())?;
    let result = write_atomic_private(&destination, &temporary, &bytes, true, false, None);
    let cached = result.is_ok()
        && match (std::fs::symlink_metadata(root), std::fs::symlink_metadata(&destination)) {
            (Ok(rm), Ok(fm)) if !unsafe_path_metadata(&rm) && !unsafe_path_metadata(&fm) && fm.is_file() => {
                store_cache(root, FileStamp::from_metadata(&rm), FileStamp::from_metadata(&fm), Arc::new(registry.clone()), None);
                true
            }
            _ => false,
        };
    if !cached {
        invalidate_cache(root);
    }
    result
}

fn mutate_registry<R>(root: &Path, f: impl FnOnce(&mut Accounts) -> Result<R, String>) -> Result<R, String> {
    let mut registry = read(root)?;
    let out = f(&mut registry)?;
    write(root, &registry)?;
    Ok(out)
}

fn mutate_account<R>(root: &Path, id: Option<&str>, f: impl FnOnce(&mut Account) -> Result<R, String>) -> Result<R, String> {
    mutate_registry(root, |registry| {
        let target = id.unwrap_or(registry.active.as_str());
        let account = registry.accounts.iter_mut().find(|a| a.id == target).ok_or("Unknown ACP account")?;
        f(account)
    })
}

#[cfg(test)]
pub(super) fn get(root: &Path, id: &str) -> Result<Account, String> {
    read_cached(root)?
        .accounts
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or_else(|| "Unknown ACP account".into())
}

pub(super) fn set_active_email(root: &Path, email: Option<String>) -> Result<(), String> {
    mutate_account(root, None, |a| { a.email = email; Ok(()) })
}

pub(super) fn set_email(root: &Path, id: &str, email: Option<String>) -> Result<(), String> {
    mutate_account(root, Some(id), |a| { a.email = email; Ok(()) })
}

#[cfg(test)]
pub(super) fn recoveries_path(root: &Path) -> PathBuf { root.join("removed-accounts") }

pub(super) fn mark_saved(root: &Path) -> Result<(), String> {
    mutate_account(root, None, |a| { a.saved = true; Ok(()) })
}

pub(super) fn mark_saved_by_id(root: &Path, id: &str) -> Result<(), String> {
    mutate_account(root, Some(id), |a| { a.saved = true; Ok(()) })
}

fn account_dir(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("Invalid ACP account ID".into());
    }
    safe_path(root)?;
    if id == "default" {
        Ok(root.to_path_buf())
    } else {
        safe_relative_metadata(root, &["accounts", id])?;
        Ok(root.join("accounts").join(id))
    }
}

pub(super) fn directory_for(root: &Path, registry: &Accounts, id: &str) -> Result<PathBuf, String> {
    let mut path = account_dir(root, id)?;
    if registry.accounts.iter().any(|a| a.id == id && a.isolated) {
        if id == "default" {
            return Err("Invalid isolated ACP account".into());
        }
        safe_relative_metadata(&path, &[ISOLATED_HOME])?;
        path.push(ISOLATED_HOME);
    }
    Ok(path)
}

pub(super) fn directory(root: &Path, id: &str) -> Result<PathBuf, String> {
    let registry = read_cached(root)?;
    directory_for(root, &registry, id)
}

pub(super) fn is_isolated_home(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == ISOLATED_HOME)
        && path.parent().and_then(Path::file_name).and_then(|n| n.to_str()).is_some_and(|id| id != "default" && valid_id(id))
        && path.parent().and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n == "accounts")
}

pub(super) fn isolated_token(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli/antigravity-oauth-token")
}

pub(super) fn require_isolated_token(home: &Path) -> Result<(), String> {
    let home = checked_isolated_home(home)?;
    if !std::fs::metadata(isolated_token(&home)).is_ok_and(|f| f.is_file() && f.len() > 0) {
        return Err("Antigravity CLI did not save authorization in the isolated ACP profile".into());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn pool_profile(root: &Path, account: &Account) -> Option<PathBuf> {
    if !account.saved || !account.isolated || account.id == "default" {
        return None;
    }
    safe_path(root).ok()?;
    safe_relative_metadata(root, &["accounts"]).ok()?;
    pool_profile_under_checked_accounts(&root.join("accounts"), account)
}

#[cfg(test)]
pub(super) fn route_profile(root: &Path, account: &Account) -> Option<PathBuf> {
    if !account.enabled || !account.saved {
        return None;
    }
    if account.id == "default" {
        return safe_path(root).ok().map(|_| root.to_path_buf());
    }
    pool_profile(root, account)
}

pub(super) fn checked_isolated_home(path: &Path) -> Result<PathBuf, String> {
    safe_path(path)?;
    let home = path.canonicalize().map_err(|_| "Isolated ACP profile is unavailable")?;
    #[cfg(windows)]
    let home = {
        if !path.is_absolute() {
            return Err("Isolated ACP profile must be absolute".into());
        }
        safe_path(&home)?;
        path.to_path_buf()
    };
    if let Some(meta) = safe_relative_metadata(&home, TOKEN_PARTS)? {
        if !meta.is_file() {
            return Err("Unsafe isolated ACP credential file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return Err("Unsafe isolated ACP credential file".into());
            }
            set_private_mode(&isolated_token(&home), 0o600)?;
        }
    }
    set_private_mode(&home, 0o700)?;
    Ok(home)
}

pub(super) fn active(root: &Path) -> Result<PathBuf, String> {
    let registry = read_cached(root)?;
    directory_for(root, &registry, &registry.active)
}

pub(super) fn select(root: &Path, id: &str) -> Result<(), String> {
    mutate_registry(root, |registry| {
        if !registry.accounts.iter().any(|a| a.id == id) {
            return Err("Unknown ACP account".into());
        }
        prepare_profile(&directory_for(root, registry, id)?)?;
        registry.active = id.into();
        Ok(())
    })
}

pub(super) fn rename(root: &Path, id: &str, label: &str) -> Result<(), String> {
    update_settings(root, id, &AccountSettingsPatch { label: Some(label.to_string()), ..Default::default() }).map(|_| ())
}

pub(super) fn update_settings(root: &Path, id: &str, patch: &AccountSettingsPatch) -> Result<Account, String> {
    let label = patch.label.as_deref().map(validate_label).transpose()?.map(str::to_owned);
    let weight = patch.weight.map(validate_weight).transpose()?;
    let concurrency = patch.max_concurrency.map(validate_max_concurrency).transpose()?;
    let proxy = patch.proxy_url.as_deref().map(|raw| validate_proxy_url(Some(raw))).transpose()?;
    mutate_account(root, Some(id), |a| {
        if let Some(v) = label { a.label = v; }
        if let Some(v) = patch.enabled { a.enabled = v; }
        if let Some(v) = patch.priority { a.priority = v; }
        if let Some(v) = weight { a.weight = v; }
        if let Some(v) = concurrency { a.max_concurrency = v; }
        if let Some(v) = proxy { a.proxy_url = v; }
        Ok(a.clone())
    })
}

pub(super) struct PendingAccount {
    root: PathBuf,
    pub(super) id: String,
    label: String,
    finished: bool,
    isolated: bool,
}

impl PendingAccount {
    #[cfg(test)]
    pub(super) fn new(root: &Path, label: &str) -> Result<Self, String> {
        Self::create(root, label, false, false)
    }

    pub(super) fn new_isolated(root: &Path, label: &str, replacement: bool) -> Result<Self, String> {
        Self::create(root, label, true, replacement)
    }

    fn create(root: &Path, label: &str, isolated: bool, replacement: bool) -> Result<Self, String> {
        let label = validate_label(label)?.to_string();
        let registry = read_cached(root)?;
        if !replacement && registry.accounts.iter().filter(|a| a.saved || a.id != "default").count() >= MAX_ACCOUNTS {
            return Err(format!("Up to {MAX_ACCOUNTS} ACP accounts can be saved"));
        }
        let id = random_hex::<16>()?;
        let path = account_dir(root, &id)?;
        if path.exists() {
            return Err("ACP account directory already exists".into());
        }
        prepare_profile(&path)?;
        if isolated {
            prepare_profile(&path.join(ISOLATED_HOME))?;
        }
        set_private_mode(&root.join("accounts"), 0o700)?;
        Ok(Self { root: root.into(), id, label, finished: false, isolated })
    }

    pub(super) fn directory(&self) -> Result<PathBuf, String> {
        let mut path = account_dir(&self.root, &self.id)?;
        if self.isolated {
            safe_relative_metadata(&path, &[ISOLATED_HOME])?;
            path.push(ISOLATED_HOME);
        }
        Ok(path)
    }

    pub(super) fn commit(&mut self, email: Option<String>) -> Result<(), String> {
        self.commit_replacing(email, None, true)
    }

    pub(super) fn commit_replacing(
        &mut self,
        email: Option<String>,
        replace: Option<&str>,
        activate: bool,
    ) -> Result<(), String> {
        let recovery_error = |error| {
            format!("Google authorization completed, but the account registry could not be saved. Login data is preserved at {}: {error}", self.root.join("accounts").join(&self.id).display())
        };
        let mut registry = match read(&self.root) {
            Ok(registry) => registry,
            Err(error) => {
                self.finished = true;
                return Err(recovery_error(error));
            }
        };
        let email = email.as_deref().and_then(rpc::valid_account_email);
        let mut comparable = !self.isolated || email.is_some();
        for account in &registry.accounts {
            if replace == Some(account.id.as_str()) {
                if account.email.as_deref().zip(email).is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b)) {
                    return Err(IDENTITY_UNKNOWN.into());
                }
                continue;
            }
            let existing = account.email.as_deref().map(str::trim).and_then(rpc::valid_account_email);
            match (existing, email) {
                (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => return Err(DUPLICATE_EMAIL.into()),
                (Some(_), Some(_)) => {}
                _ if (account.saved || account.id != "default") && (!self.isolated || account.isolated) => comparable = false,
                _ => {}
            }
        }
        if !comparable {
            return Err(IDENTITY_UNKNOWN.into());
        }
        self.finished = true;
        let previous = registry.active.clone();
        let preserved = replace.and_then(|t| {
            registry.accounts.iter().find(|a| a.id == t).map(|a| (a.enabled, a.priority, a.weight, a.max_concurrency, a.proxy_url.clone()))
        });
        registry.accounts.retain(|a| {
            (!activate && a.id == previous)
                || (replace != Some(a.id.as_str()) && (a.id != "default" || a.saved || a.email.is_some()))
        });
        let (enabled, priority, weight, max_concurrency, proxy_url) = preserved.unwrap_or((true, 0, 1, 1, None));
        registry.accounts.push(Account {
            id: self.id.clone(),
            label: self.label.clone(),
            email: email.map(str::to_owned),
            saved: true,
            isolated: self.isolated,
            enabled,
            priority,
            weight,
            max_concurrency,
            proxy_url,
        });
        if activate {
            registry.active = self.id.clone();
        }
        write(&self.root, &registry).map_err(recovery_error)
    }

    pub(super) fn rollback(&mut self) -> Result<(), String> {
        if !self.finished {
            quarantine(&self.root, &self.id, None)?;
            self.finished = true;
        }
        Ok(())
    }
}

impl Drop for PendingAccount {
    fn drop(&mut self) { let _ = self.rollback(); }
}

fn quarantine(root: &Path, id: &str, registry: Option<&Accounts>) -> Result<PathBuf, String> {
    let source = account_dir(root, id)?;
    let recycle_name = format!("{id}-{}", random_hex::<16>()?);
    safe_relative_metadata(root, &["removed-accounts", &recycle_name])?;
    let recycle = root.join("removed-accounts").join(&recycle_name);
    let sources = if id == "default" {
        let names = [".gemini", "workspace", "selected-model.json"];
        for name in names {
            safe_relative_metadata(&source, &[name])?;
        }
        names.into_iter().map(|n| source.join(n)).collect()
    } else {
        vec![source]
    };
    std::fs::create_dir_all(&recycle).map_err(|e| e.to_string())?;
    set_private_mode(&root.join("removed-accounts"), 0o700)?;
    set_private_mode(&recycle, 0o700)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| {
        for path in sources {
            if path.exists() {
                let target = recycle.join(path.file_name().ok_or("Invalid ACP account path")?);
                std::fs::rename(&path, &target).map_err(|e| format!("Failed to isolate ACP login data: {e}"))?;
                moved.push((path, target));
            }
        }
        match registry {
            Some(reg) => write(root, reg)?,
            None => invalidate_cache(root),
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut errors = vec![error];
        for (src, dst) in moved.iter().rev() {
            if let Err(e) = std::fs::rename(dst, src) {
                errors.push(format!("Recovery data remains at {}: {e}", dst.display()));
            }
        }
        return Err(errors.join("; "));
    }
    Ok(recycle)
}

pub(super) fn archive_replaced(root: &Path, id: &str) -> Result<(), String> {
    quarantine(root, id, None).map(|_| ())
}

pub(super) fn remove(root: &Path, id: &str) -> Result<PathBuf, String> {
    let mut registry = read(root)?;
    if !registry.accounts.iter().any(|a| a.id == id) {
        return Err("Unknown ACP account".into());
    }
    registry.accounts.retain(|a| a.id != id);
    if registry.accounts.is_empty() {
        registry = Accounts::default();
    } else if registry.active == id {
        registry.active = registry.accounts[0].id.clone();
    }
    quarantine(root, id, Some(&registry))
}

#[cfg(test)]
mod tests;
