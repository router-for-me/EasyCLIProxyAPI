use super::crypto::{
    decrypt_envelope, encrypt_envelope, load_or_create_vault_key, sync_dir_best_effort,
    write_atomic_secure_with_sync, write_json_pretty_secure,
};
use super::types::{
    now_millis, AccountGroup, AccountMetaPatch, AccountRecord, AccountSummary, GroupAction,
    QuotaSnapshot, SwitchPlatformId,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static VAULT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupsFile { version: u32, groups: Vec<AccountGroup> }

pub(crate) struct AccountVault {
    root: PathBuf,
    key: OnceLock<[u8; 32]>,
    state_db: Mutex<Connection>,
}

impl AccountVault {
    pub(crate) fn open_default() -> Result<Self, String> {
        Self::for_root(ecpa_core::core_base_dir()?.join("account-switch"))
    }

    pub(crate) fn for_root(root: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&root)
            .map_err(|e| format!("Failed to initialize account switch vault {}: {e}", root.display()))?;
        let conn = Connection::open(root.join("state.sqlite"))
            .map_err(|e| format!("Failed to open account switch state database: {e}"))?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS current_account (platform TEXT PRIMARY KEY, account_id TEXT NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS switch_history (id INTEGER PRIMARY KEY AUTOINCREMENT, platform TEXT NOT NULL, account_id TEXT NOT NULL, decoupled_proxy INTEGER NOT NULL DEFAULT 0, switched_at INTEGER NOT NULL);",
        )
        .map_err(|e| format!("Failed to initialize account switch schema: {e}"))?;
        Ok(Self { root, key: OnceLock::new(), state_db: Mutex::new(conn) })
    }

    pub(crate) fn root_dir(&self) -> &Path { &self.root }
    fn validate_vault_id(id: &str) -> Result<&str, String> {
        let valid = !id.is_empty()
            && id.len() <= 128
            && id != "."
            && id != ".."
            && !id.starts_with('.')
            && !id.ends_with('.')
            && !id.contains("..")
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !valid {
            return Err(format!("Invalid account vault ID: {id:?}"));
        }
        Ok(id)
    }
    pub(crate) fn snapshots_dir(&self, platform: SwitchPlatformId, id: &str) -> Result<PathBuf, String> {
        let id = Self::validate_vault_id(id)?;
        Ok(self.root.join("snapshots").join(platform.as_str()).join(id))
    }
    fn account_dir(&self, platform: SwitchPlatformId) -> PathBuf {
        self.root.join("accounts").join(platform.as_str())
    }
    fn account_file_path(&self, platform: SwitchPlatformId, id: &str) -> Result<PathBuf, String> {
        let id = Self::validate_vault_id(id)?;
        Ok(self.account_dir(platform).join(format!("{id}.enc")))
    }
    fn load_key(&self) -> Result<[u8; 32], String> {
        if let Some(&key) = self.key.get() { return Ok(key); }
        let key = load_or_create_vault_key(&self.root.join("vault.key"))?;
        let _ = self.key.set(key);
        Ok(key)
    }
    fn lock_db(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.state_db.lock().map_err(|_| "Account vault DB lock poisoned".to_string())
    }

    pub(crate) fn get_active_account_id(&self, platform: SwitchPlatformId) -> Result<Option<String>, String> {
        self.lock_db()?
            .query_row("SELECT account_id FROM current_account WHERE platform = ?1", params![platform.as_str()], |r| r.get(0))
            .optional()
            .map_err(|e| format!("Failed to query active account: {e}"))
    }

    pub(crate) fn get_all_active_account_ids(&self) -> Result<HashMap<String, String>, String> {
        let conn = self.lock_db()?;
        let mut stmt = conn.prepare("SELECT platform, account_id FROM current_account")
            .map_err(|e| format!("Failed to query active accounts: {e}"))?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("Failed to read active accounts: {e}"))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| format!("Failed to iterate active accounts: {e}"))
    }

    pub(crate) fn set_active_account_id(&self, platform: SwitchPlatformId, account_id: &str, decoupled_proxy: bool) -> Result<(), String> {
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let conn = self.lock_db()?;
        let ts = now_millis();
        conn.execute(
            "INSERT INTO current_account (platform, account_id, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(platform) DO UPDATE SET account_id = excluded.account_id, updated_at = excluded.updated_at",
            params![platform.as_str(), account_id, ts],
        )
        .map_err(|e| format!("Failed to persist active account: {e}"))?;
        let _ = conn.execute(
            "INSERT INTO switch_history (platform, account_id, decoupled_proxy, switched_at) VALUES (?1, ?2, ?3, ?4)",
            params![platform.as_str(), account_id, i32::from(decoupled_proxy), ts],
        );
        Ok(())
    }

    pub(crate) fn clear_active_account_if_matches(&self, platform: SwitchPlatformId, account_ids: &[String]) -> Result<(), String> {
        if !account_ids.is_empty() {
            if let Some(current_id) = self.get_active_account_id(platform)? {
                if account_ids.iter().any(|id| id == &current_id) {
                    self.lock_db()?
                        .execute("DELETE FROM current_account WHERE platform = ?1", params![platform.as_str()])
                        .map_err(|e| format!("Failed to clear active account: {e}"))?;
                }
            }
        }
        Ok(())
    }

    fn write_record_with_key(&self, key: &[u8; 32], record: &AccountRecord, sync: bool) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(record)
            .map_err(|e| format!("Failed to serialize account record: {e}"))?;
        let aad = format!("{}:{}", record.platform.as_str(), record.id);
        let envelope = encrypt_envelope(key, &json, Some(aad.as_bytes()))?;
        let path = self.account_file_path(record.platform, &record.id)?;
        write_atomic_secure_with_sync(&path, envelope.as_bytes(), sync)
    }

    fn read_record_file(&self, key: &[u8; 32], platform: SwitchPlatformId, path: &Path) -> Result<AccountRecord, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("Failed to read account file {}: {e}", path.display()))?;
        let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
        let (bytes, was_encrypted) = decrypt_envelope(key, &raw, Some(format!("{}:{stem}", platform.as_str()).as_bytes()))?;
        let record: AccountRecord = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Invalid account JSON {}: {e}", path.display()))?;
        if !was_encrypted { let _ = self.write_record_with_key(key, &record, true); }
        Ok(record)
    }

    pub(crate) fn load_record(&self, platform: SwitchPlatformId, account_id: &str) -> Result<Option<AccountRecord>, String> {
        let path = self.account_file_path(platform, account_id)?;
        if !path.is_file() { return Ok(None); }
        let key = self.load_key()?;
        self.read_record_file(&key, platform, &path).map(Some)
    }

    fn list_records_with_key(&self, key: &[u8; 32], platform: SwitchPlatformId) -> Result<Vec<AccountRecord>, String> {
        let dir = self.account_dir(platform);
        if !dir.is_dir() { return Ok(Vec::new()); }
        let mut records: Vec<AccountRecord> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to list platform accounts {}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|v| v.to_str()) == Some("enc"))
            .filter_map(|p| self.read_record_file(key, platform, &p).ok())
            .collect();
        records.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        Ok(records)
    }

    pub(crate) fn list_records(&self, platform: SwitchPlatformId) -> Result<Vec<AccountRecord>, String> {
        let key = self.load_key()?;
        self.list_records_with_key(&key, platform)
    }

    fn merge_record(mut existing: AccountRecord, incoming: AccountRecord, now: i64) -> AccountRecord {
        existing.updated_at = now;
        if !incoming.label.trim().is_empty()
            && (existing.label.trim().is_empty() || existing.label == existing.account_id.as_deref().unwrap_or_default())
        {
            existing.label = incoming.label;
        }
        if incoming.email.is_some() { existing.email = incoming.email; }
        if incoming.account_id.is_some() { existing.account_id = incoming.account_id; }
        if incoming.plan_type.is_some() { existing.plan_type = incoming.plan_type; }
        if incoming.last_quota.is_some() { existing.last_quota = incoming.last_quota; }
        let (old_rt, old_pe, old_extra) = (
            existing.credentials.refresh_token.clone(),
            existing.credentials.plan_expires_at,
            existing.credentials.extra.clone(),
        );
        existing.credentials = incoming.credentials;
        if existing.credentials.refresh_token.as_deref().is_none_or(|v| v.trim().is_empty()) {
            existing.credentials.refresh_token = old_rt;
        }
        if existing.credentials.plan_expires_at.is_none() {
            existing.credentials.plan_expires_at = old_pe;
        }
        for (k, v) in old_extra { existing.credentials.extra.entry(k).or_insert(v); }
        for tag in incoming.tags {
            if !existing.tags.contains(&tag) { existing.tags.push(tag); }
        }
        existing
    }

    fn upsert_many(
        &self,
        incoming: Vec<AccountRecord>,
        sync_each: bool,
    ) -> Result<Vec<Result<(AccountRecord, bool), String>>, String> {
        if incoming.is_empty() { return Ok(Vec::new()); }
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let key = self.load_key()?;
        let now = now_millis();

        struct PlatformIndex {
            records: Vec<AccountRecord>,
            by_id: HashMap<String, usize>,
            by_fp: HashMap<String, usize>,
        }
        let mut indexes: HashMap<SwitchPlatformId, PlatformIndex> = HashMap::new();
        let mut touched = HashSet::new();
        let mut results = Vec::with_capacity(incoming.len());

        for mut item in incoming {
            let platform = item.platform;
            let idx = match indexes.entry(platform) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let records = self.list_records_with_key(&key, platform)?;
                    let mut by_id = HashMap::with_capacity(records.len());
                    let mut by_fp = HashMap::with_capacity(records.len());
                    for (pos, rec) in records.iter().enumerate() {
                        by_id.insert(rec.id.clone(), pos);
                        if !rec.fingerprint.is_empty() { by_fp.entry(rec.fingerprint.clone()).or_insert(pos); }
                    }
                    e.insert(PlatformIndex { records, by_id, by_fp })
                }
            };
            let matched_pos = idx.by_id.get(&item.id).copied().or_else(|| {
                (!item.fingerprint.is_empty()).then(|| idx.by_fp.get(&item.fingerprint).copied()).flatten()
            });
            let (record, is_new, pos) = if let Some(pos) = matched_pos {
                (Self::merge_record(idx.records[pos].clone(), item, now), false, Some(pos))
            } else {
                if item.id.trim().is_empty() { item.id = uuid::Uuid::new_v4().to_string(); }
                if item.created_at == 0 { item.created_at = now; }
                item.updated_at = now;
                (item, true, None)
            };
            match self.write_record_with_key(&key, &record, sync_each) {
                Ok(()) => {
                    touched.insert(platform);
                    let slot = match pos {
                        Some(p) => { idx.records[p] = record.clone(); p }
                        None => { idx.records.push(record.clone()); idx.records.len() - 1 }
                    };
                    idx.by_id.insert(record.id.clone(), slot);
                    if !record.fingerprint.is_empty() { idx.by_fp.insert(record.fingerprint.clone(), slot); }
                    results.push(Ok((record, is_new)));
                }
                Err(err) => results.push(Err(err)),
            }
        }
        if !sync_each {
            for platform in touched { sync_dir_best_effort(&self.account_dir(platform)); }
        }
        Ok(results)
    }

    pub(crate) fn upsert_record(&self, incoming: AccountRecord) -> Result<(AccountRecord, bool), String> {
        self.upsert_many(vec![incoming], true)?.pop().unwrap()
    }

    pub(crate) fn upsert_batch(&self, incoming: Vec<AccountRecord>) -> Result<Vec<Result<(AccountRecord, bool), String>>, String> {
        self.upsert_many(incoming, false)
    }

    fn save_many(&self, records: Vec<AccountRecord>, sync_each: bool) -> Result<Vec<Result<AccountRecord, String>>, String> {
        if records.is_empty() { return Ok(Vec::new()); }
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let key = self.load_key()?;
        let now = now_millis();
        let mut touched = HashSet::new();
        let mut results = Vec::with_capacity(records.len());
        for mut record in records {
            record.updated_at = now;
            match self.write_record_with_key(&key, &record, sync_each) {
                Ok(()) => { touched.insert(record.platform); results.push(Ok(record)); }
                Err(err) => results.push(Err(err)),
            }
        }
        if !sync_each {
            for platform in touched { sync_dir_best_effort(&self.account_dir(platform)); }
        }
        Ok(results)
    }

    pub(crate) fn save_record(&self, record: AccountRecord) -> Result<AccountRecord, String> {
        self.save_many(vec![record], true)?.pop().unwrap()
    }

    pub(crate) fn save_records_batch(&self, records: Vec<AccountRecord>) -> Result<Vec<Result<AccountRecord, String>>, String> {
        self.save_many(records, false)
    }

    pub(crate) fn apply_quota_to_record(record: &mut AccountRecord, quota: QuotaSnapshot) {
        if let Some(plan) = quota.plan.clone().filter(|v| !v.trim().is_empty()) {
            record.plan_type = Some(plan);
        }
        if let Some(plan_exp) = quota.plan_expires_at {
            record.credentials.plan_expires_at = Some(plan_exp);
        }
        record.last_quota = Some(quota);
        record.updated_at = now_millis();
    }

    pub(crate) fn update_meta(&self, platform: SwitchPlatformId, account_id: &str, patch: AccountMetaPatch) -> Result<AccountSummary, String> {
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let key = self.load_key()?;
        let mut record = self.load_record(platform, account_id)?
            .ok_or_else(|| format!("Account not found: {account_id}"))?;
        let trim_opt = |opt: Option<String>| opt.map(|v| v.trim().to_string()).filter(|t| !t.is_empty());
        if let Some(label) = trim_opt(patch.label) { record.label = label; }
        if let Some(notes) = patch.notes { record.notes = trim_opt(notes); }
        if let Some(group_id) = patch.group_id { record.group_id = trim_opt(group_id); }
        if let Some(tags) = patch.tags {
            let mut norm = Vec::new();
            for t in tags.into_iter().filter_map(|t| trim_opt(Some(t))) {
                if !norm.contains(&t) { norm.push(t); }
            }
            record.tags = norm;
        }
        record.updated_at = now_millis();
        self.write_record_with_key(&key, &record, true)?;
        Ok(record.to_summary(self.get_active_account_id(platform)?.as_deref()))
    }

    pub(crate) fn delete_accounts(&self, platform: SwitchPlatformId, account_ids: &[String]) -> Result<usize, String> {
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let targets: Vec<(PathBuf, PathBuf)> = account_ids
            .iter()
            .map(|id| Ok((self.account_file_path(platform, id)?, self.snapshots_dir(platform, id)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut deleted = 0usize;
        for (path, snap_dir) in targets {
            if path.is_file() {
                fs::remove_file(&path).map_err(|e| format!("Failed to delete account file {}: {e}", path.display()))?;
                deleted += 1;
            }
            if snap_dir.is_dir() { let _ = fs::remove_dir_all(&snap_dir); }
        }
        let _ = self.clear_active_account_if_matches(platform, account_ids);
        Ok(deleted)
    }

    pub(crate) fn list_groups(&self) -> Result<Vec<AccountGroup>, String> {
        let path = self.root.join("groups.json");
        if !path.is_file() { return Ok(Vec::new()); }
        let raw = fs::read_to_string(&path).map_err(|e| format!("Failed to read groups file: {e}"))?;
        let mut file: GroupsFile = serde_json::from_str(&raw).map_err(|e| format!("Invalid groups JSON: {e}"))?;
        file.groups.sort_by_key(|g| g.order);
        Ok(file.groups)
    }

    pub(crate) fn manage_groups(&self, action: GroupAction) -> Result<Vec<AccountGroup>, String> {
        let _guard = VAULT_LOCK.lock().map_err(|_| "Account vault lock poisoned")?;
        let mut groups = self.list_groups().unwrap_or_default();
        match action.action.as_str() {
            "create" => {
                let name = action.name.as_deref().map(str::trim).filter(|v| !v.is_empty())
                    .ok_or("Group name cannot be empty")?.to_string();
                let next_order = groups.iter().map(|g| g.order).max().unwrap_or(-1) + 1;
                groups.push(AccountGroup { id: uuid::Uuid::new_v4().to_string(), name, color: action.color.flatten(), order: next_order });
            }
            "rename" | "update" => {
                let id = action.id.as_deref().ok_or("Group id is required")?;
                let g = groups.iter_mut().find(|g| g.id == id).ok_or("Group not found")?;
                if let Some(name) = action.name.as_deref().map(str::trim).filter(|v| !v.is_empty()) { g.name = name.to_string(); }
                if let Some(color) = action.color { g.color = color; }
            }
            "delete" => {
                let id = action.id.as_deref().ok_or("Group id is required")?;
                groups.retain(|g| g.id != id);
                let key = self.load_key()?;
                for platform in SwitchPlatformId::ALL {
                    for mut rec in self.list_records_with_key(&key, platform).unwrap_or_default() {
                        if rec.group_id.as_deref() == Some(id) {
                            rec.group_id = None;
                            rec.updated_at = now_millis();
                            let _ = self.write_record_with_key(&key, &rec, false);
                        }
                    }
                }
            }
            "reorder" => if let Some(order) = action.order {
                for (idx, id) in order.iter().enumerate() {
                    if let Some(g) = groups.iter_mut().find(|g| g.id == *id) { g.order = idx as i32; }
                }
                groups.sort_by_key(|g| g.order);
            },
            other => return Err(format!("Unknown group action: {other}")),
        }
        write_json_pretty_secure(&self.root.join("groups.json"), &GroupsFile { version: 1, groups: groups.clone() }, "groups")?;
        Ok(groups)
    }
}
