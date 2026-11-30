//! Atomic conversation-history directory linking between the isolated Antigravity CPA
//! profile and the original Antigravity data directory (`~/.gemini/antigravity`).

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const HISTORY_DIRS: &[&str] = &[
    "conversations",
    "brain",
    "annotations",
    "chapter_titles",
    "presence",
];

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

#[cfg(target_os = "windows")]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn path_exists_lstat(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub(crate) fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        return (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn normalize_path_for_compare(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy().into_owned();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let trimmed = stripped.trim_end_matches(['\\', '/']);
    #[cfg(target_os = "windows")]
    {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        trimmed.to_string()
    }
}

fn same_link_target(link: &Path, expected_source: &Path) -> bool {
    let Ok(raw_target) = fs::read_link(link) else {
        return false;
    };
    let resolved_target = if raw_target.is_absolute() {
        raw_target
    } else {
        link.parent()
            .unwrap_or_else(|| Path::new("."))
            .join(raw_target)
    };
    normalize_path_for_compare(&resolved_target) == normalize_path_for_compare(expected_source)
}

fn remove_link(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::remove_file(path)
    }
}

fn create_dir_link(source: &Path, link: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let link_str = link.to_string_lossy();
        let source_str = source.to_string_lossy();
        let arg = format!(r#"/C "mklink /J "{link_str}" "{source_str}"""#);
        let output = Command::new("cmd")
            .raw_arg(&arg)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to invoke mklink for '{}': {e}", link.display()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = stderr.trim();
            let fallback = stdout.trim();
            let msg = if !detail.is_empty() { detail } else { fallback };
            return Err(format!(
                "Failed to create directory junction '{}': {msg}",
                link.display()
            ));
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, link)
            .map_err(|e| format!("Failed to create symlink '{}': {e}", link.display()))
    }
}

fn backup_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".ecpa-local");
    PathBuf::from(os)
}

struct PlannedChange {
    rel: &'static str,
    target: PathBuf,
    previous: Option<PathBuf>,
    replacement: Option<PathBuf>,
    backup: PathBuf,
    moved: bool,
    installed: bool,
}

fn cleanup_staging(staging: &Path) {
    if let Ok(entries) = fs::read_dir(staging) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_link(&path) {
                let _ = remove_link(&path);
            }
        }
    }
    let _ = fs::remove_dir_all(staging);
}

fn rollback_changes(changes: &mut [PlannedChange], shared: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for change in changes.iter_mut().rev() {
        if change.installed {
            let res = if shared {
                remove_link(&change.target)
            } else {
                fs::rename(&change.target, &change.backup)
            };
            if let Err(err) = res {
                failures.push(format!("{}: {err}", change.rel));
                continue;
            }
        }
        if change.moved {
            if let Some(prev) = &change.previous {
                if let Err(err) = fs::rename(prev, &change.target) {
                    failures.push(format!("{}: {err}", change.rel));
                }
            }
        }
    }
    failures
}

/// Atomically switches `copy_app_dir`'s conversation history directories between
/// isolated (`shared = false`) and linked to `original_app_dir` (`shared = true`).
pub(crate) fn apply_history_mode(
    copy_app_dir: &Path,
    original_app_dir: &Path,
    shared: bool,
) -> Result<(), String> {
    if !shared && !copy_app_dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(copy_app_dir)
        .map_err(|e| format!("Failed to prepare profile directory '{}': {e}", copy_app_dir.display()))?;
    let staging = copy_app_dir.join(format!(
        ".ecpa-history-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&staging)
        .map_err(|e| format!("Failed to create staging directory: {e}"))?;

    let mut changes: Vec<PlannedChange> = Vec::new();
    let result = (|| -> Result<(), String> {
        for &rel in HISTORY_DIRS {
            let target = copy_app_dir.join(rel);
            let exists = path_exists_lstat(&target);
            let target_is_link = is_link(&target);
            let backup = backup_path_for(&target);
            let saved_link = staging.join(format!("{rel}.previous"));

            if !shared {
                let replacement = if path_exists_lstat(&backup) {
                    Some(backup.clone())
                } else {
                    None
                };
                if target_is_link || (!exists && replacement.is_some()) {
                    changes.push(PlannedChange {
                        rel,
                        target,
                        previous: if exists { Some(saved_link) } else { None },
                        replacement,
                        backup,
                        moved: false,
                        installed: false,
                    });
                }
                continue;
            }

            let source = original_app_dir.join(rel);
            fs::create_dir_all(&source).map_err(|e| {
                format!("Failed to prepare original directory '{}': {e}", source.display())
            })?;
            if target_is_link && same_link_target(&target, &source) {
                continue;
            }
            if exists && !target_is_link && path_exists_lstat(&backup) {
                return Err(format!(
                    "无法保留 {}：备份目录 {} 已存在。",
                    target.display(),
                    backup.display()
                ));
            }
            let replacement = staging.join(format!("{rel}.link"));
            create_dir_link(&source, &replacement)?;
            changes.push(PlannedChange {
                rel,
                target,
                previous: if exists {
                    Some(if target_is_link {
                        saved_link
                    } else {
                        backup.clone()
                    })
                } else {
                    None
                },
                replacement: Some(replacement),
                backup,
                moved: false,
                installed: false,
            });
        }

        for change in &mut changes {
            if let Some(prev) = &change.previous {
                fs::rename(&change.target, prev).map_err(|e| {
                    format!(
                        "Failed to move '{}' to '{}': {e}",
                        change.target.display(),
                        prev.display()
                    )
                })?;
                change.moved = true;
            }
            if let Some(rep) = &change.replacement {
                fs::rename(rep, &change.target).map_err(|e| {
                    format!(
                        "Failed to install '{}' at '{}': {e}",
                        rep.display(),
                        change.target.display()
                    )
                })?;
                change.installed = true;
            }
        }
        Ok(())
    })();

    if let Err(err) = result {
        let failures = rollback_changes(&mut changes, shared);
        if failures.is_empty() {
            cleanup_staging(&staging);
            return Err(format!("无法切换会话同步模式：{err}"));
        }
        return Err(format!(
            "无法切换会话同步模式：{err} 回滚未完成：{}。中间文件保留在 {}。",
            failures.join("; "),
            staging.display()
        ));
    }

    cleanup_staging(&staging);
    Ok(())
}

/// Detects whether the original Antigravity desktop application is currently running.
pub(crate) fn is_original_antigravity_running() -> bool {
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes().values().any(|proc| {
        let name = proc.name().to_string_lossy();
        #[cfg(target_os = "windows")]
        {
            name.eq_ignore_ascii_case("antigravity.exe")
        }
        #[cfg(target_os = "macos")]
        {
            proc.exe()
                .map(|p| p.to_string_lossy().contains("Antigravity.app/Contents/MacOS/Antigravity"))
                .unwrap_or(false)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            name == "antigravity"
        }
    })
}

fn local_source_dir(copy_app_dir: &Path, rel: &str) -> Option<(PathBuf, bool)> {
    let direct = copy_app_dir.join(rel);
    if path_exists_lstat(&direct) && !is_link(&direct) && direct.is_dir() {
        return Some((direct, false));
    }
    let backup = backup_path_for(&direct);
    if path_exists_lstat(&backup) && !is_link(&backup) && backup.is_dir() {
        return Some((backup, true));
    }
    None
}

fn primary_conversation_id(file_name: &str) -> Option<String> {
    if file_name.starts_with('.') {
        return None;
    }
    for suffix in [".db", ".pb"] {
        if let Some(stem) = file_name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return Some(stem.to_string());
            }
        }
    }
    None
}

fn related_conversation_id(file_name: &str) -> Option<(String, bool)> {
    if file_name.starts_with('.') {
        return None;
    }
    if let Some(stem) = file_name.strip_suffix(".db-shm") {
        // SQLite recreates -shm automatically on open; skip transient shm sidecars.
        return (!stem.is_empty()).then(|| (stem.to_string(), true));
    }
    for suffix in [".db-wal", ".db", ".pb"] {
        if let Some(stem) = file_name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return Some((stem.to_string(), false));
            }
        }
    }
    None
}

fn list_conversation_ids(dir: &Path) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return ids;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(id) = primary_conversation_id(&name.to_string_lossy()) {
            ids.insert(id);
        }
    }
    ids
}

fn copy_entry_recursive_no_overwrite(src: &Path, dst: &Path) -> Result<usize, String> {
    let meta = fs::symlink_metadata(src)
        .map_err(|e| format!("Failed to inspect '{}': {e}", src.display()))?;
    if meta.file_type().is_symlink() || is_link(src) {
        return Ok(0);
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)
            .map_err(|e| format!("Failed to create directory '{}': {e}", dst.display()))?;
        let mut copied = 0usize;
        let entries = fs::read_dir(src)
            .map_err(|e| format!("Failed to read directory '{}': {e}", src.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read entry in '{}': {e}", src.display()))?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copied += copy_entry_recursive_no_overwrite(&child_src, &child_dst)?;
        }
        return Ok(copied);
    }
    if path_exists_lstat(dst) {
        return Ok(0);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create parent directory '{}': {e}", parent.display()))?;
    }
    fs::copy(src, dst).map_err(|e| {
        format!(
            "Failed to copy '{}' to '{}': {e}",
            src.display(),
            dst.display()
        )
    })?;
    Ok(1)
}

fn matches_conversation_entry(file_name: &str, conv_id: &str) -> bool {
    file_name == conv_id
        || file_name
            .strip_prefix(conv_id)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Inspects copy-local conversations (either active isolated directories or `.ecpa-local` backups)
/// and reports how many are new compared to `original_app_dir`.
pub(crate) fn inspect_local_history(
    copy_app_dir: &Path,
    original_app_dir: &Path,
) -> LocalHistorySummary {
    let Some((src_convs, from_backup)) = local_source_dir(copy_app_dir, "conversations") else {
        return LocalHistorySummary::default();
    };
    let copy_ids = list_conversation_ids(&src_convs);
    if copy_ids.is_empty() {
        return LocalHistorySummary {
            from_backup,
            ..LocalHistorySummary::default()
        };
    }
    let orig_ids = list_conversation_ids(&original_app_dir.join("conversations"));
    let already = copy_ids.iter().filter(|id| orig_ids.contains(*id)).count();
    LocalHistorySummary {
        copy_conversation_count: copy_ids.len(),
        mergeable_count: copy_ids.len().saturating_sub(already),
        already_in_original_count: already,
        from_backup,
    }
}

/// Copies copy-local conversations (and their matching `brain`, `annotations`, `chapter_titles`)
/// into `original_app_dir` without overwriting existing original conversations or deleting
/// copy-local files.
pub(crate) fn merge_local_history_to_original(
    copy_app_dir: &Path,
    original_app_dir: &Path,
) -> Result<HistoryMergeSummary, String> {
    let Some((src_convs, _)) = local_source_dir(copy_app_dir, "conversations") else {
        return Ok(HistoryMergeSummary::default());
    };

    let mut conv_files: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let entries = fs::read_dir(&src_convs)
        .map_err(|e| format!("Failed to read '{}': {e}", src_convs.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to inspect '{}': {e}", src_convs.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((id, skip_sidecar)) = related_conversation_id(&name) {
            if !skip_sidecar {
                conv_files.entry(id).or_default().push(path);
            }
        }
    }

    let primary_ids = list_conversation_ids(&src_convs);
    let dst_convs = original_app_dir.join("conversations");
    let orig_ids = list_conversation_ids(&dst_convs);

    let aux_dirs: Vec<(&str, PathBuf)> = ["brain", "annotations", "chapter_titles"]
        .into_iter()
        .filter_map(|rel| local_source_dir(copy_app_dir, rel).map(|(p, _)| (rel, p)))
        .collect();

    let mut summary = HistoryMergeSummary::default();

    for conv_id in primary_ids {
        if orig_ids.contains(&conv_id) {
            summary.skipped_existing += 1;
            continue;
        }
        fs::create_dir_all(&dst_convs)
            .map_err(|e| format!("Failed to create '{}': {e}", dst_convs.display()))?;
        if let Some(files) = conv_files.get(&conv_id) {
            for src_file in files {
                if let Some(name) = src_file.file_name() {
                    let dst_file = dst_convs.join(name);
                    summary.copied_files += copy_entry_recursive_no_overwrite(src_file, &dst_file)?;
                }
            }
        }

        for (rel, src_aux_dir) in &aux_dirs {
            let dst_aux_dir = original_app_dir.join(rel);
            let Ok(aux_entries) = fs::read_dir(src_aux_dir) else {
                continue;
            };
            for entry in aux_entries.flatten() {
                let name = entry.file_name();
                if matches_conversation_entry(&name.to_string_lossy(), &conv_id) {
                    let dst_entry = dst_aux_dir.join(&name);
                    summary.copied_files += copy_entry_recursive_no_overwrite(&entry.path(), &dst_entry)?;
                }
            }
        }

        summary.merged_conversations += 1;
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_sync_switches_shared_and_separate_preserving_local_backups() {
        let root = ecpa_core::unique_test_temp_path("cpa agy history sync");
        let copy_dir = root.join("profile with space").join("ecpa-antigravity");
        let orig_dir = root.join("original home").join("antigravity");

        fs::create_dir_all(copy_dir.join("conversations")).unwrap();
        fs::write(copy_dir.join("conversations").join("local.pb"), b"local-conv").unwrap();
        fs::create_dir_all(orig_dir.join("conversations")).unwrap();
        fs::write(orig_dir.join("conversations").join("orig.pb"), b"orig-conv").unwrap();

        // Enable shared mode
        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();
        for rel in HISTORY_DIRS {
            let target = copy_dir.join(rel);
            assert!(is_link(&target), "expected {rel} to be linked");
            assert!(same_link_target(&target, &orig_dir.join(rel)));
        }
        assert!(copy_dir.join("conversations").join("orig.pb").is_file());
        assert!(copy_dir.join("conversations.ecpa-local").join("local.pb").is_file());

        // Idempotent second call in shared mode
        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();
        assert!(is_link(&copy_dir.join("conversations")));

        // Switch back to separate mode -> restores local history & keeps original untouched
        apply_history_mode(&copy_dir, &orig_dir, false).unwrap();
        assert!(!is_link(&copy_dir.join("conversations")));
        assert!(copy_dir.join("conversations").join("local.pb").is_file());
        assert!(!copy_dir.join("conversations.ecpa-local").exists());
        assert!(orig_dir.join("conversations").join("orig.pb").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn history_sync_refuses_to_overwrite_existing_backup_and_rolls_back() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-history-conflict");
        let copy_dir = root.join("ecpa-antigravity");
        let orig_dir = root.join("antigravity");

        fs::create_dir_all(copy_dir.join("conversations")).unwrap();
        fs::create_dir_all(copy_dir.join("brain")).unwrap();
        fs::create_dir_all(copy_dir.join("brain.ecpa-local")).unwrap();

        let err = apply_history_mode(&copy_dir, &orig_dir, true).unwrap_err();
        assert!(err.contains("已存在"));
        // conversations must not have been partially switched
        assert!(!is_link(&copy_dir.join("conversations")));
        assert!(!copy_dir.join("conversations.ecpa-local").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_local_history_copies_new_conversations_from_active_and_backup_without_overwriting() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-history-merge");
        let copy_dir = root.join("ecpa-antigravity");
        let orig_dir = root.join("antigravity");

        // Setup copy with 2 conversations (c1 new, c2 already in original) + brain/annotations/presence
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

        // Setup original with conv-2 already present
        fs::create_dir_all(orig_dir.join("conversations")).unwrap();
        fs::write(orig_dir.join("conversations").join("conv-2.db"), b"orig-2-db").unwrap();

        // Switch to shared mode first so copy history lives in *.ecpa-local backups
        apply_history_mode(&copy_dir, &orig_dir, true).unwrap();

        let before = inspect_local_history(&copy_dir, &orig_dir);
        assert!(before.from_backup);
        assert_eq!(before.copy_conversation_count, 2);
        assert_eq!(before.mergeable_count, 1);
        assert_eq!(before.already_in_original_count, 1);

        let merged = merge_local_history_to_original(&copy_dir, &orig_dir).unwrap();
        assert_eq!(merged.merged_conversations, 1);
        assert_eq!(merged.skipped_existing, 1);
        assert_eq!(merged.copied_files, 4); // .db, .db-wal, brain/plan.md, annotations/.pbtxt

        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-1.db")).unwrap(), b"copy-1-db");
        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-1.db-wal")).unwrap(), b"copy-1-wal");
        assert!(!orig_dir.join("conversations").join("conv-1.db-shm").exists());
        assert_eq!(fs::read(orig_dir.join("conversations").join("conv-2.db")).unwrap(), b"orig-2-db");
        assert_eq!(fs::read(orig_dir.join("brain").join("conv-1").join("plan.md")).unwrap(), b"# plan");
        assert_eq!(fs::read(orig_dir.join("annotations").join("conv-1.pbtxt")).unwrap(), b"note");
        assert!(!orig_dir.join("presence").join("conv-1.lock").exists());
        // Copy backup must remain intact
        assert!(copy_dir.join("conversations.ecpa-local").join("conv-1.db").is_file());

        // Second merge is idempotent
        let after = inspect_local_history(&copy_dir, &orig_dir);
        assert_eq!(after.mergeable_count, 0);
        assert_eq!(after.already_in_original_count, 2);
        let second = merge_local_history_to_original(&copy_dir, &orig_dir).unwrap();
        assert_eq!(second.merged_conversations, 0);
        assert_eq!(second.skipped_existing, 2);

        let _ = fs::remove_dir_all(&root);
    }
}
