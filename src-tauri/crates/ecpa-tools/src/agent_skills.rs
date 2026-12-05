use ecpa_core::{ensure_json_object_entry, openclaw_agent_config_path};
use ecpa_core::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use serde_json::Value;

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
const MAX_DETAIL_BODY_BYTES: usize = 512 * 1024;
const MAX_FALLBACK_DESC_CHARS: usize = 240;

fn home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn candidate_roots() -> Vec<(PathBuf, &'static str)> {
    let mut roots = Vec::new();
    let home = home_directory();

    if let Some(h) = &home {
        // 1. $HOME/.openclaw/skills -> source openclaw
        roots.push((h.join(".openclaw").join("skills"), "openclaw"));

        // 2. $HOME/.openclaw/plugin-skills -> source openclaw
        roots.push((h.join(".openclaw").join("plugin-skills"), "openclaw"));

        // 3. every $HOME/.openclaw/agents/*/agent/workshop-skills -> source workshop
        let agents_dir = h.join(".openclaw").join("agents");
        if let Ok(entries) = fs::read_dir(&agents_dir) {
            let mut agent_paths = Vec::new();
            for entry in entries.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() && !ft.is_symlink() {
                        agent_paths.push(entry.path());
                    }
                }
            }
            agent_paths.sort();
            for agent_path in agent_paths {
                let workshop_skills = agent_path.join("agent").join("workshop-skills");
                roots.push((workshop_skills, "workshop"));
            }
        }

        // 4. $HOME/skills and $HOME/.agents/skills -> source project
        roots.push((h.join("skills"), "project"));
        roots.push((h.join(".agents").join("skills"), "project"));
    }

    // 5. <cwd>/skills and <cwd>/.agents/skills -> source project
    if let Ok(cwd) = std::env::current_dir() {
        roots.push((cwd.join("skills"), "project"));
        roots.push((cwd.join(".agents").join("skills"), "project"));
    }

    // 6. <exe dir>/skills -> source custom
    if let Ok(dir) = executable_dir() {
        roots.push((dir.join("skills"), "custom"));
    }

    roots
}

pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;

    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }

    if slug.ends_with('-') {
        slug.pop();
    }
    slug
}

fn unquote(s: &str) -> String {
    let trimmed = s.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn parse_frontmatter(body: &str) -> (Option<String>, Option<String>) {
    let mut lines = body.lines();
    let first = match lines.next() {
        Some(line) => line.trim(),
        None => return (None, None),
    };
    if first != "---" {
        return (None, None);
    }

    let mut name = None;
    let mut description = None;
    let mut closed = false;

    for line in lines {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        if let Some(val) = line.strip_prefix("name:") {
            if name.is_none() {
                name = Some(unquote(val));
            }
        } else if let Some(val) = line.strip_prefix("description:") {
            if description.is_none() {
                description = Some(unquote(val));
            }
        }
    }

    if !closed {
        return (None, None);
    }
    (name, description)
}

fn fallback_description(body: &str) -> String {
    let mut lines = body.lines();
    let has_frontmatter = {
        let mut check_lines = body.lines();
        if check_lines.next().map(|l| l.trim() == "---").unwrap_or(false) {
            check_lines.any(|l| l.trim() == "---")
        } else {
            false
        }
    };

    if has_frontmatter {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }

    for line in lines {
        let trimmed = line.trim();
        let stripped = trimmed.trim_start_matches(|c| c == '#' || c == '*' || c == '-' || c == ' ');
        let cleaned = stripped.trim();
        if !cleaned.is_empty() {
            return truncate_chars(cleaned, MAX_FALLBACK_DESC_CHARS);
        }
    }

    String::new()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn count_skill_files(skill_dir: &Path) -> usize {
    let mut count = 0;
    let mut queue = VecDeque::new();
    queue.push_back((skill_dir.to_path_buf(), 0usize));

    while let Some((dir, depth)) = queue.pop_front() {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() && !ft.is_symlink() {
                        if depth < 4 {
                            queue.push_back((entry.path(), depth + 1));
                        }
                    } else if ft.is_file() {
                        if depth == 0 && entry.file_name() == "SKILL.md" {
                            continue;
                        }
                        count += 1;
                    }
                }
            }
        }
    }
    count
}

fn generate_unique_id(base_name: &str, existing_ids: &mut HashSet<String>) -> String {
    let mut slug = slugify(base_name);
    if slug.is_empty() {
        slug = "skill".to_string();
    }

    if !existing_ids.contains(&slug) {
        existing_ids.insert(slug.clone());
        return slug;
    }

    let mut counter = 2;
    loop {
        let candidate = format!("{slug}-{counter}");
        if !existing_ids.contains(&candidate) {
            existing_ids.insert(candidate.clone());
            return candidate;
        }
        counter += 1;
    }
}

pub(crate) fn scan_root(
    root: &Path,
    source: &str,
    out: &mut Vec<SkillEntry>,
    limit: usize,
) {
    if !root.is_dir() || out.len() >= limit {
        return;
    }

    let mut existing_ids: HashSet<String> = out.iter().map(|e| e.id.clone()).collect();
    let root_str = root.to_string_lossy().to_string();

    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));

    while let Some((current_dir, depth)) = queue.pop_front() {
        if out.len() >= limit {
            break;
        }

        let skill_md = current_dir.join("SKILL.md");
        if depth > 0 && skill_md.is_file() {
            let dir_name = current_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("skill");

            let id = generate_unique_id(dir_name, &mut existing_ids);

            let body = fs::read_to_string(&skill_md).unwrap_or_default();
            let (fm_name, fm_desc) = parse_frontmatter(&body);

            let name = fm_name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| dir_name.to_string());

            let description = fm_desc
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| fallback_description(&body));

            let file_count = count_skill_files(&current_dir);
            let path_str = match fs::canonicalize(&skill_md) {
                Ok(canon) => canon.to_string_lossy().to_string(),
                Err(_) => skill_md.to_string_lossy().to_string(),
            };

            out.push(SkillEntry {
                id,
                name,
                description,
                path: path_str,
                root: root_str.clone(),
                source: source.to_string(),
                enabled: true,
                file_count,
            });

            if out.len() >= limit {
                break;
            }
        }

        if depth < 4 {
            if let Ok(entries) = fs::read_dir(&current_dir) {
                let mut subdirs = Vec::new();
                for entry in entries.flatten() {
                    if let Ok(ft) = entry.file_type() {
                        if ft.is_dir() && !ft.is_symlink() {
                            subdirs.push(entry.path());
                        }
                    }
                }
                subdirs.sort();
                for subdir in subdirs {
                    queue.push_back((subdir, depth + 1));
                }
            }
        }
    }
}

fn load_skill_states() -> Result<BTreeMap<String, bool>, String> {
    let path = core_base_dir()?.join("skill-states.json");
    match fs::read(&path) {
        Ok(content) => serde_json::from_slice(&content)
            .map_err(|error| format!("Failed to parse skill states: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!("Failed to read skill states: {error}")),
    }
}

fn save_skill_states(states: &BTreeMap<String, bool>) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(states).map_err(|e| e.to_string())?;
    write_bytes_atomically(&core_base_dir()?.join("skill-states.json"), &content)
}

fn find_matching_root(
    canonical_path: &Path,
    roots: &[(PathBuf, &'static str)],
) -> Option<(PathBuf, &'static str)> {
    for (candidate, source) in roots {
        if let Ok(canon_root) = fs::canonicalize(candidate) {
            if canonical_path.starts_with(&canon_root) {
                return Some((canon_root, *source));
            }
        }
    }
    None
}

fn find_canonical_root(canonical_path: &Path) -> Result<(PathBuf, String), String> {
    let roots = candidate_roots();
    find_matching_root(canonical_path, &roots)
        .map(|(root, source)| (root, source.to_string()))
        .ok_or_else(|| {
            format!(
                "Path '{}' is not inside any known skill root",
                canonical_path.display()
            )
        })
}

fn build_entry_from_file(
    canonical_file: &Path,
    root: &Path,
    source: &str,
    enabled: bool,
) -> Result<SkillEntry, String> {
    let skill_dir = canonical_file
        .parent()
        .ok_or_else(|| "Failed to get skill directory".to_string())?;

    let dir_name = skill_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skill");

    let id = slugify(dir_name);
    let body = fs::read_to_string(canonical_file)
        .map_err(|e| format!("Failed to read skill file: {e}"))?;

    let (fm_name, fm_desc) = parse_frontmatter(&body);
    let name = fm_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| dir_name.to_string());

    let description = fm_desc
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| fallback_description(&body));

    let file_count = count_skill_files(skill_dir);

    Ok(SkillEntry {
        id: if id.is_empty() { "skill".into() } else { id },
        name,
        description,
        path: canonical_file.to_string_lossy().to_string(),
        root: root.to_string_lossy().to_string(),
        source: source.to_string(),
        enabled,
        file_count,
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_skills() -> Result<Vec<SkillEntry>, String> {
    let roots = candidate_roots();
    let mut entries = Vec::new();
    let mut seen_roots = HashSet::new();

    for (root, source) in roots {
        if !root.is_dir() {
            continue;
        }
        let canon = match fs::canonicalize(&root) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if !seen_roots.insert(canon.clone()) {
            continue;
        }
        scan_root(&canon, source, &mut entries, MAX_SKILLS_LIMIT);
        if entries.len() >= MAX_SKILLS_LIMIT {
            break;
        }
    }

    let states = load_skill_states().unwrap_or_default();
    for entry in &mut entries {
        if let Some(&enabled) = states.get(&entry.path) {
            entry.enabled = enabled;
        }
    }

    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(entries)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_skill_detail(path: String) -> Result<SkillDetail, String> {
    let canonical_path = fs::canonicalize(&path)
        .map_err(|error| format!("Failed to canonicalize path '{path}': {error}"))?;

    if canonical_path.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") || !canonical_path.is_file() {
        return Err("Target file must be named SKILL.md".into());
    }

    let (root, source) = find_canonical_root(&canonical_path)?;

    let states = load_skill_states().unwrap_or_default();
    let path_key = canonical_path.to_string_lossy().to_string();
    let enabled = states.get(&path_key).copied().unwrap_or(true);

    let entry = build_entry_from_file(&canonical_path, &root, &source, enabled)?;

    let mut file = fs::File::open(&canonical_path)
        .map_err(|e| format!("Failed to open skill file: {e}"))?;

    let mut buf = Vec::new();
    let mut handle = (&mut file).take((MAX_DETAIL_BODY_BYTES + 1) as u64);
    handle
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed to read skill file: {e}"))?;

    let truncated = buf.len() > MAX_DETAIL_BODY_BYTES;
    if truncated {
        buf.truncate(MAX_DETAIL_BODY_BYTES);
    }

    let mut body = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => {
            let valid_len = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid_len);
            String::from_utf8(bytes).map_err(|err| err.to_string())?
        }
    };

    if truncated {
        body.push_str("\n\n… (truncated)");
    }

    Ok(SkillDetail { entry, body })
}

fn read_openclaw_config(path: &Path) -> Result<serde_json::Map<String, Value>, String> {
    if !path.exists() {
        return Ok(serde_json::Map::new());
    }
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read OpenClaw config file: {e}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::Map::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .or_else(|_| json5::from_str(trimmed))
        .map_err(|e| format!("Corrupt OpenClaw configuration file: {e}"))?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err("Corrupt OpenClaw configuration file: root must be an object".to_string()),
    }
}

fn write_openclaw_config(path: &Path, root: &serde_json::Map<String, Value>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&Value::Object(root.clone()))
        .map_err(|e| format!("Failed to serialize OpenClaw configuration: {e}"))?;
    write_bytes_atomically(path, &bytes)
}

pub(crate) fn sync_skill_enabled_to_openclaw(skill_name: &str, enabled: bool) -> Result<(), String> {
    let home = home_directory().ok_or_else(|| "Failed to resolve home directory".to_string())?;
    let config_path = openclaw_agent_config_path(&home);
    sync_skill_enabled_to_openclaw_at_path(skill_name, enabled, &config_path)
}

pub(crate) fn sync_skill_enabled_to_openclaw_at_path(
    skill_name: &str,
    enabled: bool,
    config_path: &Path,
) -> Result<(), String> {
    let sanitized_name = skill_name.trim();
    if sanitized_name.is_empty() {
        return Err("Skill name cannot be empty".to_string());
    }
    if sanitized_name == "__proto__" {
        return Err("Skill name cannot be '__proto__'".to_string());
    }

    let mut root = read_openclaw_config(config_path)?;
    let skills = ensure_json_object_entry(&mut root, "skills");
    let entries = ensure_json_object_entry(skills, "entries");
    let skill_obj = ensure_json_object_entry(entries, sanitized_name);
    skill_obj.insert("enabled".to_string(), Value::Bool(enabled));

    write_openclaw_config(config_path, &root)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_skill_enabled(path: String, enabled: bool) -> Result<SkillEntry, String> {
    let canonical_path = fs::canonicalize(&path)
        .map_err(|error| format!("Failed to canonicalize path '{path}': {error}"))?;

    if canonical_path.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") || !canonical_path.is_file() {
        return Err("Target file must be named SKILL.md".into());
    }

    let (root, source) = find_canonical_root(&canonical_path)?;
    let entry = build_entry_from_file(&canonical_path, &root, &source, enabled)?;

    if source == "openclaw" {
        sync_skill_enabled_to_openclaw(&entry.id, enabled)?;
    }

    let mut states = load_skill_states().unwrap_or_default();
    let path_key = canonical_path.to_string_lossy().to_string();
    states.insert(path_key, enabled);
    save_skill_states(&states)?;

    Ok(entry)
}

#[cfg(test)]
mod tests;
