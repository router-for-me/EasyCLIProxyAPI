use crate::{
    cmp_ignore_case, deduplicate_with, home_directory, read_openclaw_config, slugify,
    validate_openclaw_entry_name, write_openclaw_config,
};
use ecpa_core::{core_base_dir, ensure_json_object_entry, executable_dir, openclaw_agent_config_path, write_bytes_atomically};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) path: String,
    pub(crate) root: String,
    pub(crate) source: String,
    pub(crate) enabled: bool,
    pub(crate) file_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillDetail {
    pub(crate) entry: SkillEntry,
    pub(crate) body: String,
}

const MAX_SKILLS_LIMIT: usize = 500;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_DETAIL_BODY_BYTES: usize = 512 * 1024;
const MAX_FALLBACK_DESC_CHARS: usize = 240;

fn candidate_roots() -> Vec<(PathBuf, &'static str)> {
    let mut roots = Vec::new();
    if let Some(h) = home_directory() {
        roots.push((h.join(".openclaw/skills"), "openclaw"));
        roots.push((h.join(".openclaw/plugin-skills"), "openclaw"));
        if let Ok(entries) = fs::read_dir(h.join(".openclaw/agents")) {
            let mut dirs: Vec<PathBuf> = entries.flatten()
                .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir() && !ft.is_symlink()))
                .map(|e| e.path()).collect();
            dirs.sort();
            roots.extend(dirs.into_iter().map(|d| (d.join("agent/workshop-skills"), "workshop")));
        }
        roots.push((h.join("skills"), "project"));
        roots.push((h.join(".agents/skills"), "project"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push((cwd.join("skills"), "project"));
        roots.push((cwd.join(".agents/skills"), "project"));
    }
    if let Ok(dir) = executable_dir() {
        roots.push((dir.join("skills"), "custom"));
    }
    roots
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn split_frontmatter(body: &str) -> Option<(&str, &str)> {
    let first_end = body.find('\n').map_or(body.len(), |i| i + 1);
    if body[..first_end].trim() != "---" { return None; }
    let mut offset = first_end;
    while offset < body.len() {
        let line_end = body[offset..].find('\n').map_or(body.len(), |i| offset + i + 1);
        if body[offset..line_end].trim() == "---" {
            return Some((&body[first_end..offset], &body[line_end..]));
        }
        offset = line_end;
    }
    None
}

pub(crate) fn parse_frontmatter(body: &str) -> (Option<String>, Option<String>) {
    let Some((fm, _)) = split_frontmatter(body) else { return (None, None); };
    let (mut name, mut description) = (None, None);
    for line in fm.lines().filter(|l| !l.starts_with([' ', '\t'])) {
        if let Some(val) = line.strip_prefix("name:") { name.get_or_insert_with(|| unquote(val)); }
        else if let Some(val) = line.strip_prefix("description:") { description.get_or_insert_with(|| unquote(val)); }
    }
    (name, description)
}

fn fallback_description(body: &str) -> String {
    split_frontmatter(body)
        .map_or(body, |(_, rest)| rest)
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '*', '-', ' ']).trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(MAX_FALLBACK_DESC_CHARS).collect())
        .unwrap_or_default()
}

fn extract_name_and_desc(dir_name: &str, body: &str) -> (String, String) {
    let (fm_name, fm_desc) = parse_frontmatter(body);
    (
        fm_name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| dir_name.to_string()),
        fm_desc.filter(|d| !d.trim().is_empty()).unwrap_or_else(|| fallback_description(body)),
    )
}

fn count_skill_files(dir: &Path, depth: usize) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries.flatten().filter_map(|e| { let ft = e.file_type().ok()?; Some((e, ft)) }).map(|(e, ft)| {
        if ft.is_dir() && !ft.is_symlink() && depth < MAX_SCAN_DEPTH {
            count_skill_files(&e.path(), depth + 1)
        } else if ft.is_file() && !(depth == 0 && e.file_name() == "SKILL.md") {
            1
        } else {
            0
        }
    }).sum()
}

fn skill_slug(dir_name: &str) -> String {
    let slug = slugify(dir_name);
    if slug.is_empty() { "skill".into() } else { slug }
}

/// Single-pass walk: reads each directory at most once, discovering skills up to `MAX_SCAN_DEPTH`
/// while simultaneously accumulating subtree file counts up to 4 levels deep per skill.
#[allow(clippy::too_many_arguments)]
fn walk_skill_root(
    dir: &Path, depth: usize, count_depth: usize, root_str: &str, source: &str,
    existing_ids: &mut HashSet<String>, out: &mut Vec<SkillEntry>, limit: usize,
) -> [usize; MAX_SCAN_DEPTH + 1] {
    let Ok(entries) = fs::read_dir(dir) else { return [0; MAX_SCAN_DEPTH + 1]; };
    let (mut has_skill_md, mut direct_other, mut subdirs) = (false, 0usize, Vec::new());
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            subdirs.push(entry.path());
        } else if entry.file_name() == "SKILL.md" && (ft.is_file() || (ft.is_symlink() && entry.path().is_file())) {
            has_skill_md = true;
        } else if ft.is_file() {
            direct_other += 1;
        }
    }
    subdirs.sort();

    let mut entry_idx = None;
    let mut sub_count = count_depth.saturating_sub(1);
    if depth > 0 && depth <= MAX_SCAN_DEPTH && has_skill_md && out.len() < limit {
        let skill_md = dir.join("SKILL.md");
        let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("skill");
        let id = deduplicate_with(&skill_slug(dir_name), |c| existing_ids.contains(c));
        existing_ids.insert(id.clone());
        let body = fs::read_to_string(&skill_md).unwrap_or_default();
        let (name, description) = extract_name_and_desc(dir_name, &body);
        entry_idx = Some(out.len());
        out.push(SkillEntry {
            id, name, description,
            path: fs::canonicalize(&skill_md).unwrap_or(skill_md).to_string_lossy().into_owned(),
            root: root_str.into(), source: source.into(), enabled: true, file_count: 0,
        });
        sub_count = MAX_SCAN_DEPTH;
    }

    let mut by_dist = [0usize; MAX_SCAN_DEPTH + 1];
    by_dist[0] = direct_other + usize::from(has_skill_md);
    if (depth < MAX_SCAN_DEPTH && out.len() < limit) || sub_count > 0 {
        for subdir in subdirs {
            let child = walk_skill_root(&subdir, depth + 1, sub_count, root_str, source, existing_ids, out, limit);
            for d in 0..MAX_SCAN_DEPTH { by_dist[d + 1] += child[d]; }
        }
    }
    if let Some(idx) = entry_idx {
        out[idx].file_count = direct_other + by_dist[1..].iter().sum::<usize>();
    }
    by_dist
}

pub(crate) fn scan_root(root: &Path, source: &str, out: &mut Vec<SkillEntry>, limit: usize) {
    if !root.is_dir() || out.len() >= limit { return; }
    let mut existing_ids: HashSet<String> = out.iter().map(|e| e.id.clone()).collect();
    walk_skill_root(root, 0, 0, &root.to_string_lossy(), source, &mut existing_ids, out, limit);
}

fn load_skill_states() -> Result<BTreeMap<String, bool>, String> {
    match fs::read(core_base_dir()?.join("skill-states.json")) {
        Ok(content) => serde_json::from_slice(&content).map_err(|e| format!("Failed to parse skill states: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("Failed to read skill states: {e}")),
    }
}

fn find_matching_root(canonical_path: &Path, roots: &[(PathBuf, &'static str)]) -> Option<(PathBuf, &'static str)> {
    roots.iter().find_map(|(candidate, source)| {
        let canon = fs::canonicalize(candidate).ok()?;
        canonical_path.starts_with(&canon).then_some((canon, *source))
    })
}

fn resolve_skill_file(path: &str) -> Result<(PathBuf, PathBuf, String), String> {
    let canonical = fs::canonicalize(path).map_err(|e| format!("Failed to canonicalize path '{path}': {e}"))?;
    if canonical.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") || !canonical.is_file() {
        return Err("Target file must be named SKILL.md".into());
    }
    let (root, source) = find_matching_root(&canonical, &candidate_roots())
        .ok_or_else(|| format!("Path '{}' is not inside any known skill root", canonical.display()))?;
    Ok((canonical, root, source.to_string()))
}

fn read_skill_body_bounded(path: &Path) -> Result<String, String> {
    let mut buf = Vec::new();
    fs::File::open(path).map_err(|e| format!("Failed to open skill file: {e}"))?
        .take((MAX_DETAIL_BODY_BYTES + 1) as u64)
        .read_to_end(&mut buf).map_err(|e| format!("Failed to read skill file: {e}"))?;
    let truncated = buf.len() > MAX_DETAIL_BODY_BYTES;
    if truncated { buf.truncate(MAX_DETAIL_BODY_BYTES); }
    let mut body = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => {
            let len = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(len);
            String::from_utf8(bytes).map_err(|err| err.to_string())?
        }
    };
    if truncated { body.push_str("\n\n… (truncated)"); }
    Ok(body)
}

fn build_entry_from_body(canonical_file: &Path, root: &Path, source: &str, enabled: bool, body: &str) -> Result<SkillEntry, String> {
    let skill_dir = canonical_file.parent().ok_or("Failed to get skill directory")?;
    let dir_name = skill_dir.file_name().and_then(|n| n.to_str()).unwrap_or("skill");
    let (name, description) = extract_name_and_desc(dir_name, body);
    Ok(SkillEntry {
        id: skill_slug(dir_name), name, description, enabled,
        path: canonical_file.to_string_lossy().into_owned(),
        root: root.to_string_lossy().into_owned(),
        source: source.into(),
        file_count: count_skill_files(skill_dir, 0),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_skills() -> Result<Vec<SkillEntry>, String> {
    let (mut entries, mut seen_roots) = (Vec::new(), HashSet::new());
    for (root, source) in candidate_roots() {
        if let Some(canon) = root.is_dir().then(|| fs::canonicalize(&root).ok()).flatten() {
            if seen_roots.insert(canon.clone()) {
                scan_root(&canon, source, &mut entries, MAX_SKILLS_LIMIT);
                if entries.len() >= MAX_SKILLS_LIMIT { break; }
            }
        }
    }
    let states = load_skill_states().unwrap_or_default();
    for entry in &mut entries {
        if let Some(&enabled) = states.get(&entry.path) { entry.enabled = enabled; }
    }
    entries.sort_by(|a, b| cmp_ignore_case(&a.name, &b.name));
    Ok(entries)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_skill_detail(path: String) -> Result<SkillDetail, String> {
    let (canonical, root, source) = resolve_skill_file(&path)?;
    let enabled = load_skill_states().unwrap_or_default().get(canonical.to_string_lossy().as_ref()).copied().unwrap_or(true);
    let body = read_skill_body_bounded(&canonical)?;
    let entry = build_entry_from_body(&canonical, &root, &source, enabled, &body)?;
    Ok(SkillDetail { entry, body })
}

pub(crate) fn sync_skill_enabled_to_openclaw_at_path(skill_name: &str, enabled: bool, config_path: &Path) -> Result<(), String> {
    let sanitized = validate_openclaw_entry_name(skill_name, "Skill")?;
    let mut root = read_openclaw_config(config_path)?;
    let entries = ensure_json_object_entry(ensure_json_object_entry(&mut root, "skills"), "entries");
    ensure_json_object_entry(entries, sanitized).insert("enabled".into(), Value::Bool(enabled));
    write_openclaw_config(config_path, &root)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_skill_enabled(path: String, enabled: bool) -> Result<SkillEntry, String> {
    let (canonical, root, source) = resolve_skill_file(&path)?;
    let body = fs::read_to_string(&canonical).map_err(|e| format!("Failed to read skill file: {e}"))?;
    let entry = build_entry_from_body(&canonical, &root, &source, enabled, &body)?;
    if source == "openclaw" {
        let home = home_directory().ok_or("Failed to resolve home directory")?;
        sync_skill_enabled_to_openclaw_at_path(&entry.id, enabled, &openclaw_agent_config_path(&home))?;
    }
    let mut states = load_skill_states().unwrap_or_default();
    states.insert(canonical.to_string_lossy().into_owned(), enabled);
    let content = serde_json::to_vec_pretty(&states).map_err(|e| e.to_string())?;
    write_bytes_atomically(&core_base_dir()?.join("skill-states.json"), &content)?;
    Ok(entry)
}

#[cfg(test)]
mod tests;
