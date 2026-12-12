//! Atomic conversation-history & projects directory linking between the isolated
//! Antigravity CPA profile and the original Antigravity data directory (`~/.gemini/antigravity`).

use crate::StrErr;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const HISTORY_DIRS: &[&str] = &["conversations", "brain", "annotations", "chapter_titles", "presence"];

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalHistorySummary {
    pub copy_conversation_count: usize,
    pub mergeable_count: usize,
    pub already_in_original_count: usize,
    pub from_backup: bool,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryMergeSummary {
    pub merged_conversations: usize,
    pub skipped_existing: usize,
    pub copied_files: usize,
}

fn lstat_exists(path: &Path) -> bool { fs::symlink_metadata(path).is_ok() }

pub(crate) fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false; };
    if meta.file_type().is_symlink() { return true; }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        return (meta.file_attributes() & 0x0400) != 0;
    }
    #[cfg(not(target_os = "windows"))]
    false
}

fn normalize_path_for_compare(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw).trim_end_matches(['\\', '/']);
    #[cfg(target_os = "windows")]
    return trimmed.replace('/', "\\").to_ascii_lowercase();
    #[cfg(not(target_os = "windows"))]
    trimmed.into()
}

fn same_link_target(link: &Path, expected_source: &Path) -> bool {
    let Ok(raw) = fs::read_link(link) else { return false; };
    let resolved = if raw.is_absolute() { raw } else { link.parent().unwrap_or(Path::new(".")).join(raw) };
    normalize_path_for_compare(&resolved) == normalize_path_for_compare(expected_source)
}

fn remove_link(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    #[cfg(not(target_os = "windows"))]
    fs::remove_file(path)
}

fn create_dir_link(source: &Path, link: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let arg = format!(r#"/C "mklink /J "{}" "{}"""#, link.to_string_lossy(), source.to_string_lossy());
        let out = Command::new("cmd").raw_arg(&arg).creation_flags(0x0800_0000)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .output().path_ctx("invoke mklink for", link)?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let msg = if !err.trim().is_empty() { err.trim().to_string() } else { String::from_utf8_lossy(&out.stdout).trim().to_string() };
            return Err(format!("Failed to create directory junction '{}': {msg}", link.display()));
        }
        Ok(())
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, link).path_ctx("create symlink", link)
}

fn backup_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".ecpa-local");
    PathBuf::from(os)
}

fn display_name_of(val: &Value) -> Option<(&'static str, String)> {
    let obj = val.as_object()?;
    for key in ["name", "displayName", "title"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some((key, s.to_string()));
        }
    }
    None
}

fn unique_display_name(base: &str, existing: &HashSet<String>) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    let mut n = 2usize;
    while existing.contains(&format!("{base} ({n})")) {
        n += 1;
    }
    format!("{base} ({n})")
}

fn merge_projects_into_original(copy_projects: &Path, orig_projects: &Path) -> Result<Vec<PathBuf>, String> {
    let mut added = Vec::new();
    if !lstat_exists(copy_projects) || is_link(copy_projects) || !copy_projects.is_dir() {
        return Ok(added);
    }
    fs::create_dir_all(orig_projects).path_ctx("prepare original projects directory", orig_projects)?;
    let mut existing_files = HashSet::new();
    let mut existing_names = HashSet::new();
    for entry in fs::read_dir(orig_projects).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") { continue; }
        existing_files.insert(name);
        if let Ok(raw) = fs::read_to_string(entry.path()) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some((_, display)) = display_name_of(&val) {
                    existing_names.insert(display);
                }
            }
        }
    }

    let mut copy_entries: Vec<(String, PathBuf)> = fs::read_dir(copy_projects)
        .path_ctx("read copy projects directory", copy_projects)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.ends_with(".json") && e.path().is_file()).then_some((name, e.path()))
        })
        .collect();
    copy_entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, src_path) in copy_entries {
        if existing_files.contains(&name) { continue; }
        let raw = fs::read_to_string(&src_path).path_ctx("read project file", &src_path)?;
        let out = match serde_json::from_str::<Value>(&raw) {
            Ok(mut val) => {
                if let Some((key, display)) = display_name_of(&val) {
                    let next = unique_display_name(&display, &existing_names);
                    existing_names.insert(next.clone());
                    if next != display {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(key.to_string(), Value::String(next));
                        }
                        format!("{}\n", serde_json::to_string_pretty(&val).ctx("serialize project file")?)
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            }
            Err(_) => raw,
        };
        let dst_path = orig_projects.join(&name);
        ecpa_core::write_bytes_atomically(&dst_path, out.as_bytes())?;
        existing_files.insert(name);
        added.push(dst_path);
    }
    Ok(added)
}

struct PlannedChange {
    rel: &'static str,
    target: PathBuf,
    source: PathBuf,
    merge_projects: bool,
    previous: Option<PathBuf>,
    replacement: Option<PathBuf>,
    backup: PathBuf,
    moved: bool,
    installed: bool,
}

fn cleanup_staging(staging: &Path) {
    for entry in fs::read_dir(staging).into_iter().flatten().flatten() {
        if is_link(&entry.path()) { let _ = remove_link(&entry.path()); }
    }
    let _ = fs::remove_dir_all(staging);
}

fn rollback_changes(changes: &mut [PlannedChange], shared: bool, added_projects: &[PathBuf]) -> Vec<String> {
    let mut failures = Vec::new();
    for c in changes.iter_mut().rev() {
        if c.installed {
            let res = if shared { remove_link(&c.target) } else { fs::rename(&c.target, &c.backup) };
            if let Err(err) = res { failures.push(format!("{}: {err}", c.rel)); continue; }
        }
        if c.moved {
            if let Some(Err(err)) = c.previous.as_ref().map(|p| fs::rename(p, &c.target)) {
                failures.push(format!("{}: {err}", c.rel));
            }
        }
    }
    for path in added_projects.iter().rev() {
        if let Err(err) = fs::remove_file(path) {
            failures.push(format!("{}: {err}", path.display()));
        }
    }
    failures
}

fn entry_specs(copy_app_dir: &Path, original_app_dir: &Path) -> Vec<(&'static str, &'static str, PathBuf, PathBuf, bool)> {
    let mut specs: Vec<_> = HISTORY_DIRS
        .iter()
        .map(|&rel| (rel, rel, copy_app_dir.join(rel), original_app_dir.join(rel), false))
        .collect();
    if let (Some(copy_gemini), Some(orig_gemini)) = (copy_app_dir.parent(), original_app_dir.parent()) {
        specs.push((
            "config/projects",
            "config-projects",
            copy_gemini.join("config/projects"),
            orig_gemini.join("config/projects"),
            true,
        ));
    }
    specs
}

/// Atomically switches `copy_app_dir` history dirs (and `config/projects`) between isolated and linked to `original_app_dir`.
pub(crate) fn apply_history_mode(copy_app_dir: &Path, original_app_dir: &Path, shared: bool) -> Result<(), String> {
    let copy_projects = copy_app_dir.parent().map(|p| p.join("config/projects"));
    if !shared && !copy_app_dir.exists() && !copy_projects.as_ref().is_some_and(|p| lstat_exists(p)) {
        return Ok(());
    }
    fs::create_dir_all(copy_app_dir).path_ctx("prepare profile directory", copy_app_dir)?;
    let staging = copy_app_dir.join(format!(".ecpa-history-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&staging).ctx("Failed to create staging directory")?;

    let mut changes = Vec::new();
    let mut added_projects = Vec::new();
    let result = (|| -> Result<(), String> {
        for (rel, key, target, source, merge_projects) in entry_specs(copy_app_dir, original_app_dir) {
            let saved_link = staging.join(format!("{key}.previous"));
            let (exists, linked, backup) = (lstat_exists(&target), is_link(&target), backup_path_for(&target));
            if !shared {
                let replacement = lstat_exists(&backup).then(|| backup.clone());
                if linked || (!exists && replacement.is_some()) {
                    changes.push(PlannedChange {
                        rel, target, source, merge_projects,
                        previous: exists.then_some(saved_link), replacement, backup,
                        moved: false, installed: false,
                    });
                }
                continue;
            }
            fs::create_dir_all(&source).path_ctx("prepare original directory", &source)?;
            if linked && same_link_target(&target, &source) { continue; }
            if exists && !linked && lstat_exists(&backup) {
                return Err(format!("无法保留 {}：备份目录 {} 已存在。", target.display(), backup.display()));
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).path_ctx("prepare target parent directory", parent)?;
            }
            let replacement = staging.join(format!("{key}.link"));
            create_dir_link(&source, &replacement)?;
            changes.push(PlannedChange {
                rel, target, source, merge_projects,
                previous: exists.then(|| if linked { saved_link } else { backup.clone() }),
                replacement: Some(replacement), backup, moved: false, installed: false,
            });
        }
        for c in &mut changes {
            if shared && c.merge_projects {
                added_projects = merge_projects_into_original(&c.target, &c.source)?;
            }
            if let Some(prev) = &c.previous { fs::rename(&c.target, prev).path_ctx("move", &c.target)?; c.moved = true; }
            if let Some(rep) = &c.replacement { fs::rename(rep, &c.target).path_ctx("install", &c.target)?; c.installed = true; }
        }
        Ok(())
    })();

    if let Err(err) = result {
        let failures = rollback_changes(&mut changes, shared, &added_projects);
        if failures.is_empty() {
            cleanup_staging(&staging);
            return Err(format!("无法切换会话同步模式：{err}"));
        }
        return Err(format!("无法切换会话同步模式：{err} 回滚未完成：{}。中间文件保留在 {}。", failures.join("; "), staging.display()));
    }
    cleanup_staging(&staging);
    Ok(())
}

pub(crate) fn is_original_antigravity_running_in(sys: &sysinfo::System) -> bool {
    sys.processes().values().any(|proc| {
        #[cfg(target_os = "windows")]
        return proc.name().to_string_lossy().eq_ignore_ascii_case("antigravity.exe");
        #[cfg(target_os = "macos")]
        return proc.exe().is_some_and(|p| p.to_string_lossy().contains("Antigravity.app/Contents/MacOS/Antigravity"));
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        return proc.name().to_string_lossy() == "antigravity";
    })
}

fn local_source_dir(copy_app_dir: &Path, rel: &str) -> Option<(PathBuf, bool)> {
    let direct = copy_app_dir.join(rel);
    if lstat_exists(&direct) && !is_link(&direct) && direct.is_dir() { return Some((direct, false)); }
    let backup = backup_path_for(&direct);
    (lstat_exists(&backup) && !is_link(&backup) && backup.is_dir()).then_some((backup, true))
}

fn strip_id<'a>(name: &'a str, suffixes: &[&str]) -> Option<&'a str> {
    (!name.starts_with('.')).then(|| suffixes.iter().find_map(|s| name.strip_suffix(s)).filter(|s| !s.is_empty())).flatten()
}

fn list_conversation_ids(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| strip_id(&e.file_name().to_string_lossy(), &[".db", ".pb"]).map(str::to_string))
        .collect()
}

fn copy_entry_recursive_no_overwrite(src: &Path, dst: &Path) -> Result<usize, String> {
    let meta = fs::symlink_metadata(src).path_ctx("inspect", src)?;
    if meta.file_type().is_symlink() || is_link(src) { return Ok(0); }
    if meta.is_dir() {
        fs::create_dir_all(dst).path_ctx("create directory", dst)?;
        let mut copied = 0;
        for entry in fs::read_dir(src).path_ctx("read directory", src)? {
            let entry = entry.path_ctx("read entry in", src)?;
            copied += copy_entry_recursive_no_overwrite(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(copied);
    }
    if lstat_exists(dst) { return Ok(0); }
    if let Some(p) = dst.parent() { fs::create_dir_all(p).path_ctx("create parent directory", p)?; }
    fs::copy(src, dst).path_ctx("copy", src)?;
    Ok(1)
}

pub(crate) fn inspect_local_history(copy_app_dir: &Path, original_app_dir: &Path) -> LocalHistorySummary {
    let Some((src_convs, from_backup)) = local_source_dir(copy_app_dir, "conversations") else { return LocalHistorySummary::default(); };
    let copy_ids = list_conversation_ids(&src_convs);
    if copy_ids.is_empty() { return LocalHistorySummary { from_backup, ..Default::default() }; }
    let orig_ids = list_conversation_ids(&original_app_dir.join("conversations"));
    let already = copy_ids.iter().filter(|id| orig_ids.contains(*id)).count();
    LocalHistorySummary { copy_conversation_count: copy_ids.len(), mergeable_count: copy_ids.len().saturating_sub(already), already_in_original_count: already, from_backup }
}

/// Merges copy-local conversations and matching aux dirs into `original_app_dir` in O(N + M).
pub(crate) fn merge_local_history_to_original(copy_app_dir: &Path, original_app_dir: &Path) -> Result<HistoryMergeSummary, String> {
    let Some((src_convs, _)) = local_source_dir(copy_app_dir, "conversations") else { return Ok(HistoryMergeSummary::default()); };
    let (mut primary_ids, mut conv_files) = (BTreeSet::new(), HashMap::<String, Vec<PathBuf>>::new());
    for entry in fs::read_dir(&src_convs).path_ctx("read", &src_convs)? {
        let entry = entry.path_ctx("inspect", &src_convs)?;
        let path = entry.path();
        if !path.is_file() { continue; }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some(id) = strip_id(&name_str, &[".db", ".pb"]) { primary_ids.insert(id.to_string()); }
        if strip_id(&name_str, &[".db-shm"]).is_none() {
            if let Some(id) = strip_id(&name_str, &[".db-wal", ".db", ".pb"]) {
                conv_files.entry(id.to_string()).or_default().push(path);
            }
        }
    }

    let dst_convs = original_app_dir.join("conversations");
    let orig_ids = list_conversation_ids(&dst_convs);
    let (mut summary, mut mergeable) = (HistoryMergeSummary::default(), BTreeSet::new());
    for id in primary_ids {
        if orig_ids.contains(&id) { summary.skipped_existing += 1; } else { mergeable.insert(id); }
    }
    if mergeable.is_empty() { return Ok(summary); }

    let mut aux_index: HashMap<String, Vec<(&'static str, OsString, PathBuf)>> = HashMap::new();
    for rel in ["brain", "annotations", "chapter_titles"] {
        let Some((src_dir, _)) = local_source_dir(copy_app_dir, rel) else { continue; };
        for entry in fs::read_dir(&src_dir).into_iter().flatten().flatten() {
            let (os_name, path) = (entry.file_name(), entry.path());
            let name = os_name.to_string_lossy();
            for key in std::iter::once(name.as_ref()).chain(name.match_indices('.').map(|(i, _)| &name[..i])) {
                if mergeable.contains(key) { aux_index.entry(key.into()).or_default().push((rel, os_name.clone(), path.clone())); }
            }
        }
    }

    fs::create_dir_all(&dst_convs).path_ctx("create", &dst_convs)?;
    for conv_id in mergeable {
        for src in conv_files.get(&conv_id).into_iter().flatten() {
            if let Some(name) = src.file_name() { summary.copied_files += copy_entry_recursive_no_overwrite(src, &dst_convs.join(name))?; }
        }
        for (rel, name, src) in aux_index.get(&conv_id).into_iter().flatten() {
            summary.copied_files += copy_entry_recursive_no_overwrite(src, &original_app_dir.join(rel).join(name))?;
        }
        summary.merged_conversations += 1;
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_sync_switches_shared_and_separate_preserving_local_backups_and_merging_projects() {
        let root = ecpa_core::unique_test_temp_path("cpa agy history sync");
        let copy_gemini = root.join("profile with space").join("gemini");
        let orig_gemini = root.join("original home").join(".gemini");
        let copy_dir = copy_gemini.join("ecpa-antigravity");
        let orig_dir = orig_gemini.join("antigravity");

        fs::create_dir_all(copy_dir.join("conversations")).unwrap();
        fs::write(copy_dir.join("conversations").join("local.pb"), b"local-conv").unwrap();
        fs::create_dir_all(orig_dir.join("conversations")).unwrap();
        fs::write(orig_dir.join("conversations").join("orig.pb"), b"orig-conv").unwrap();

        fs::create_dir_all(copy_gemini.join("config/projects")).unwrap();
        fs::write(copy_gemini.join("config/projects/proj-local.json"), r#"{"name":"Workspace"}"#).unwrap();
        fs::create_dir_all(orig_gemini.join("config/projects")).unwrap();
        fs::write(orig_gemini.join("config/projects/proj-orig.json"), r#"{"name":"Workspace"}"#).unwrap();

        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();
        for rel in HISTORY_DIRS {
            let target = copy_dir.join(rel);
            assert!(is_link(&target), "expected {rel} to be linked");
            assert!(same_link_target(&target, &orig_dir.join(rel)));
        }
        let linked_projects = copy_gemini.join("config/projects");
        assert!(is_link(&linked_projects), "expected config/projects to be linked");
        assert!(same_link_target(&linked_projects, &orig_gemini.join("config/projects")));
        let merged_proj: Value = serde_json::from_str(
            &fs::read_to_string(orig_gemini.join("config/projects/proj-local.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(merged_proj["name"].as_str(), Some("Workspace (2)"));

        assert!(copy_dir.join("conversations").join("orig.pb").is_file());
        assert!(copy_dir.join("conversations.ecpa-local").join("local.pb").is_file());

        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();
        assert!(is_link(&copy_dir.join("conversations")));

        apply_history_mode(&copy_dir, &orig_dir, false).unwrap();
        assert!(!is_link(&copy_dir.join("conversations")));
        assert!(!is_link(&linked_projects));
        assert!(copy_dir.join("conversations").join("local.pb").is_file());
        assert!(!copy_dir.join("conversations.ecpa-local").exists());
        assert!(copy_gemini.join("config/projects/proj-local.json").is_file());
        assert!(orig_dir.join("conversations").join("orig.pb").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn history_sync_refuses_to_overwrite_existing_backup_and_rolls_back() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-history-conflict");
        let copy_dir = root.join("copy").join("ecpa-antigravity");
        let orig_dir = root.join("orig").join("antigravity");

        fs::create_dir_all(copy_dir.join("conversations")).unwrap();
        fs::create_dir_all(copy_dir.join("brain")).unwrap();
        fs::create_dir_all(copy_dir.join("brain.ecpa-local")).unwrap();

        let err = apply_history_mode(&copy_dir, &orig_dir, true).unwrap_err();
        assert!(err.contains("已存在"));
        assert!(!is_link(&copy_dir.join("conversations")));
        assert!(!copy_dir.join("conversations.ecpa-local").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_local_history_copies_new_conversations_from_active_and_backup_without_overwriting() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-history-merge");
        let copy_dir = root.join("copy").join("ecpa-antigravity");
        let orig_dir = root.join("orig").join("antigravity");

        fs::create_dir_all(copy_dir.join("conversations")).unwrap();
        fs::write(copy_dir.join("conversations").join("conv-1.db"), b"copy-1-db").unwrap();
        fs::write(copy_dir.join("conversations").join("conv-1.db-wal"), b"copy-1-wal").unwrap();
        fs::write(copy_dir.join("conversations").join("conv-1.db-shm"), b"skip-shm").unwrap();
        fs::write(copy_dir.join("conversations").join("conv-2.db"), b"copy-2-should-not-overwrite").unwrap();
        fs::create_dir_all(copy_dir.join("brain").join("conv-1")).unwrap();
        fs::write(copy_dir.join("brain").join("conv-1").join("plan.md"), b"# plan").unwrap();
        fs::create_dir_all(copy_dir.join("annotations")).unwrap();
        fs::write(copy_dir.join("annotations").join("conv-1.pbtxt"), b"note").unwrap();
        fs::create_dir_all(copy_dir.join("presence")).unwrap();
        fs::write(copy_dir.join("presence").join("conv-1.lock"), b"lock").unwrap();

        fs::create_dir_all(orig_dir.join("conversations")).unwrap();
        fs::write(orig_dir.join("conversations").join("conv-2.db"), b"orig-2-db").unwrap();

        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();

        let before = inspect_local_history(&copy_dir, &orig_dir);
        assert!(before.from_backup);
        assert_eq!(before.copy_conversation_count, 2);
        assert_eq!(before.mergeable_count, 1);
        assert_eq!(before.already_in_original_count, 1);

        let merged = merge_local_history_to_original(&copy_dir, &orig_dir).unwrap();
        assert_eq!(merged.merged_conversations, 1);
        assert_eq!(merged.skipped_existing, 1);
        assert_eq!(merged.copied_files, 4);

        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-1.db")).unwrap(), b"copy-1-db");
        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-1.db-wal")).unwrap(), b"copy-1-wal");
        assert!(!orig_dir.join("conversations").join("conv-1.db-shm").exists());
        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-2.db")).unwrap(), b"orig-2-db");
        assert_eq!(fs::read(orig_dir.join("brain").join("conv-1").join("plan.md")).unwrap(), b"# plan");
        assert_eq!(fs::read(orig_dir.join("annotations").join("conv-1.pbtxt")).unwrap(), b"note");
        assert!(!orig_dir.join("presence").join("conv-1.lock").exists());
        assert!(copy_dir.join("conversations.ecpa-local").join("conv-1.db").is_file());

        let after = inspect_local_history(&copy_dir, &orig_dir);
        assert_eq!(after.mergeable_count, 0);
        assert_eq!(after.already_in_original_count, 2);
        let second = merge_local_history_to_original(&copy_dir, &orig_dir).unwrap();
        assert_eq!(second.merged_conversations, 0);
        assert_eq!(second.skipped_existing, 2);

        let _ = fs::remove_dir_all(&root);
    }
}
