use base64::Engine;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BinaryHeap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ThemeSelection {
    version: u8,
    selected_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_light_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_dark_id: Option<String>,
}

fn valid_theme_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

impl ThemeSelection {
    fn validate(&self) -> Result<(), String> {
        let bad_history = [self.last_light_id.as_deref(), self.last_dark_id.as_deref()]
            .into_iter().flatten().any(|id| id == "system" || !valid_theme_id(id));
        if self.version != 1 || !valid_theme_id(&self.selected_id) || bad_history {
            return Err("Invalid theme selection".into());
        }
        Ok(())
    }
}

fn read_selection(path: &Path) -> Result<Option<ThemeSelection>, String> {
    match fs::read(path) {
        Ok(content) => {
            let sel: ThemeSelection = serde_json::from_slice(&content).map_err(|_| "Failed to parse theme selection")?;
            sel.validate()?;
            Ok(Some(sel))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Failed to read theme selection".into()),
    }
}

fn write_selection(path: &Path, selection: &ThemeSelection) -> Result<(), String> {
    selection.validate()?;
    ecpa_core::write_bytes_atomically(path, &serde_json::to_vec(selection).map_err(|e| e.to_string())?)
}

fn load_selection(directory: &Path) -> Result<Option<ThemeSelection>, String> {
    if let Some(sel) = read_selection(&directory.join("theme-selection.json"))? { return Ok(Some(sel)); }
    Ok(fs::read(directory.join("theme-preference.json")).ok()
        .and_then(|b| serde_json::from_slice::<String>(&b).ok())
        .filter(|p| matches!(p.as_str(), "light" | "dark" | "system"))
        .map(|selected_id| ThemeSelection { version: 1, selected_id, last_light_id: None, last_dark_id: None }))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_theme_selection() -> Result<Option<ThemeSelection>, String> { load_selection(&ecpa_core::core_base_dir()?) }

#[ecpa_macros::ecpa_command]
pub(crate) fn save_theme_selection(selection: ThemeSelection) -> Result<(), String> {
    write_selection(&ecpa_core::core_base_dir()?.join("theme-selection.json"), &selection)
}

const CUSTOM_THEME_LIMIT: usize = 64;
const CUSTOM_THEME_MAX_BYTES: u64 = 64 * 1024;
const CUSTOM_THEME_IMAGE_MAX_BYTES: u64 = 8 * 1024 * 1024;
const CUSTOM_THEME_IMPORT_MAX_BYTES: u64 = 20 * 1024 * 1024;
const CUSTOM_THEME_IMPORT_MAX_FILES: usize = 128;
const CUSTOM_THEME_IMPORT_MAX_ENTRIES: usize = 256;
const CUSTOM_THEME_IMPORT_MAX_DEPTH: usize = 8;
const BUILTIN_THEME_IDS: &[&str] = &["light", "dark", "warm-sand-light", "graphite-dark", "midnight-dark", "sakura-light", "anime-light"];
const THEME_LABEL_LOCALES: &[&str] = &["zh-CN", "zh-TW", "ja", "en", "ru", "pt-BR", "tr"];

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportCustomThemeResult {
    imported_ids: Vec<String>,
    existing_ids: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomThemeFile {
    folder: String,
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backdrop_image: Option<String>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomThemeList {
    files: Vec<CustomThemeFile>,
    omitted: usize,
}

fn read_custom_theme(path: &Path) -> Option<String> {
    let mut content = String::new();
    fs::File::open(path).ok()?.take(CUSTOM_THEME_MAX_BYTES + 1).read_to_string(&mut content).ok()?;
    (content.len() as u64 <= CUSTOM_THEME_MAX_BYTES).then_some(content)
}

fn theme_file_in(folder: &Path) -> Option<PathBuf> {
    let path = folder.join("theme.json");
    fs::symlink_metadata(&path).ok().filter(|m| m.is_file()).map(|_| path)
}

#[derive(Deserialize)]
struct BackdropManifest { assets: Option<BackdropAssets> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackdropAssets { backdrop_image: Option<String> }

fn is_valid_image_magic(mime: &str, b: &[u8]) -> bool {
    match mime {
        "image/png" => b.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => b.starts_with(&[0xff, 0xd8, 0xff]),
        "image/webp" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"),
        "image/avif" => {
            let size = b.get(..4).and_then(|v| v.try_into().ok()).map(u32::from_be_bytes).unwrap_or(0) as usize;
            size >= 16 && size <= b.len() && b.get(4..8) == Some(b"ftyp")
                && (b.get(8..12).is_some_and(|m| matches!(m, b"avif" | b"avis"))
                    || b[16..size].chunks_exact(4).any(|m| matches!(m, b"avif" | b"avis")))
        }
        _ => false,
    }
}

fn read_backdrop_image(folder: &Path, content: &str) -> Option<String> {
    let asset = serde_json::from_str::<BackdropManifest>(content).ok()?.assets?.backdrop_image?;
    if asset.is_empty() || asset.contains(['\\', ':']) { return None; }
    let relative = Path::new(&asset);
    let mime = match relative.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "avif" => "image/avif", _ => return None,
    };
    let mut path = folder.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else { return None };
        path.push(name);
        if fs::symlink_metadata(&path).ok()?.file_type().is_symlink() { return None; }
    }
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > CUSTOM_THEME_IMAGE_MAX_BYTES { return None; }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path).ok()?.take(CUSTOM_THEME_IMAGE_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > CUSTOM_THEME_IMAGE_MAX_BYTES || !is_valid_image_magic(mime, &bytes) { return None; }
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn list_theme_files(directory: &Path) -> Result<CustomThemeList, String> {
    let entries = match fs::read_dir(directory) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CustomThemeList::default()),
        Err(_) => return Err("Failed to read custom themes directory".into()),
    };
    let (mut files, mut omitted) = (BinaryHeap::with_capacity(CUSTOM_THEME_LIMIT + 1), 0);
    for entry in entries.filter_map(Result::ok).filter(|e| e.file_type().is_ok_and(|k| k.is_dir())) {
        let (Ok(folder), Some(path)) = (entry.file_name().into_string(), theme_file_in(&entry.path())) else { continue };
        files.push((folder, path));
        if files.len() > CUSTOM_THEME_LIMIT { files.pop(); omitted += 1; }
    }
    Ok(CustomThemeList {
        files: files.into_sorted_vec().into_iter().map(|(folder, path)| {
            let content = read_custom_theme(&path);
            let backdrop_image = content.as_deref().and_then(|c| read_backdrop_image(path.parent()?, c));
            CustomThemeFile { folder, content, backdrop_image }
        }).collect(),
        omitted,
    })
}

fn custom_themes_dir() -> Result<PathBuf, String> { Ok(ecpa_core::core_base_dir()?.join("themes")) }

#[ecpa_macros::ecpa_command]
pub(crate) fn list_custom_themes() -> Result<CustomThemeList, String> { list_theme_files(&custom_themes_dir()?) }

#[ecpa_macros::ecpa_command]
pub(crate) fn open_custom_themes_directory(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let directory = custom_themes_dir()?;
    fs::create_dir_all(&directory).map_err(|e| format!("Failed to create custom themes directory: {e}"))?;
    app.host().open_path(&directory)
}

fn import_err<T, E>(res: Result<T, E>) -> Result<T, String> { res.map_err(|_| "import-failed".into()) }

struct ImportStagingDir(PathBuf);
impl ImportStagingDir {
    fn new(parent: &Path) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = parent.join(format!(".import-{}-{nanos}", std::process::id()));
        import_err(fs::create_dir_all(&path))?;
        Ok(Self(path))
    }
}
impl Drop for ImportStagingDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[derive(Default)]
struct ImportBudget { bytes: u64, files: usize }
impl ImportBudget {
    fn copy_reader<R: Read>(&mut self, reader: R, dest: &Path) -> Result<(), String> {
        if self.files >= CUSTOM_THEME_IMPORT_MAX_FILES { return Err("too-large".into()); }
        self.files += 1;
        let remaining = CUSTOM_THEME_IMPORT_MAX_BYTES.saturating_sub(self.bytes);
        let written = import_err(std::io::copy(&mut reader.take(remaining + 1), &mut import_err(fs::File::create(dest))?))?;
        if written > remaining { return Err("too-large".into()); }
        self.bytes += written;
        Ok(())
    }
}

fn is_ignored_import_name(name: &std::ffi::OsStr) -> bool { name == "__MACOSX" || name == ".DS_Store" }

fn extract_theme_zip(archive_path: &Path, staging: &Path, budget: &mut ImportBudget) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|_| "not-found")?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| "unsupported-format")?;
    if archive.len() > CUSTOM_THEME_IMPORT_MAX_ENTRIES { return Err("too-large".into()); }
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|_| "unsupported-format")?;
        if ecpa_core::core_runtime::is_zip_symlink(&entry) { return Err("unsafe-archive".into()); }
        let rel = entry.enclosed_name().ok_or("unsafe-archive")?;
        if rel.as_os_str().is_empty() || rel.components().any(|c| matches!(c, Component::Normal(n) if is_ignored_import_name(n))) { continue; }
        if rel.components().count() > CUSTOM_THEME_IMPORT_MAX_DEPTH { return Err("too-large".into()); }
        let dest = staging.join(&rel);
        if entry.is_dir() { import_err(fs::create_dir_all(&dest))?; }
        else {
            if let Some(parent) = dest.parent() { import_err(fs::create_dir_all(parent))?; }
            budget.copy_reader(entry, &dest)?;
        }
    }
    Ok(())
}

fn copy_theme_dir(src: &Path, dst: &Path, depth: usize, budget: &mut ImportBudget) -> Result<(), String> {
    if depth > CUSTOM_THEME_IMPORT_MAX_DEPTH { return Err("too-large".into()); }
    import_err(fs::create_dir_all(dst))?;
    for entry in import_err(fs::read_dir(src))? {
        let entry = import_err(entry)?;
        let name = entry.file_name();
        if is_ignored_import_name(&name) { continue; }
        let path = entry.path();
        let meta = import_err(fs::symlink_metadata(&path))?;
        if meta.file_type().is_symlink() { continue; }
        let dest = dst.join(&name);
        if meta.is_dir() { copy_theme_dir(&path, &dest, depth + 1, budget)?; }
        else if meta.is_file() { budget.copy_reader(import_err(fs::File::open(&path))?, &dest)?; }
    }
    Ok(())
}

fn collect_theme_roots(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if theme_file_in(dir).is_some() { return Ok(vec![dir.to_path_buf()]); }
    let mut roots: Vec<PathBuf> = import_err(fs::read_dir(dir))?.filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|k| k.is_dir()) && {
            let n = e.file_name(); !is_ignored_import_name(&n) && !n.to_string_lossy().starts_with('.')
        })
        .map(|e| e.path()).filter(|p| theme_file_in(p).is_some()).collect();
    roots.sort();
    if roots.is_empty() { return Err("no-theme-found".into()); }
    if roots.len() > CUSTOM_THEME_LIMIT { return Err("too-large".into()); }
    Ok(roots)
}

fn non_null<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> { T::deserialize(d).map(Some) }

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ThemeAppearance { Light, Dark }

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum WindowMaterial { Solid, Translucent }

#[derive(Deserialize)]
#[serde(untagged)]
enum ThemeLabel { Text(String), Localized(BTreeMap<String, String>) }

impl ThemeLabel {
    fn is_valid(&self) -> bool {
        let ok = |t: &str| !t.trim().is_empty() && t.chars().count() <= 80;
        match self {
            Self::Text(t) => ok(t),
            Self::Localized(m) => !m.is_empty() && m.iter().all(|(l, v)| THEME_LABEL_LOCALES.contains(&l.as_str()) && ok(v)),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
struct ThemeManifest {
    #[serde(rename = "$schema", default, deserialize_with = "non_null")]
    schema: Option<String>,
    #[serde(default, deserialize_with = "non_null")]
    schema_version: Option<u64>,
    id: String,
    name: ThemeLabel,
    #[serde(default, deserialize_with = "non_null")]
    description: Option<ThemeLabel>,
    appearance: ThemeAppearance,
    window_background: String,
    #[serde(default, deserialize_with = "non_null")]
    window_material: Option<WindowMaterial>,
    #[serde(default)]
    icon: Option<serde_json::Value>,
    #[serde(default)]
    assets: Option<serde_json::Value>,
    tokens: serde_json::Map<String, serde_json::Value>,
    #[serde(default, deserialize_with = "non_null")]
    backdrop: Option<serde_json::Map<String, serde_json::Value>>,
}

fn validate_theme_manifest(folder: &Path) -> Result<String, String> {
    let content = read_custom_theme(&folder.join("theme.json")).ok_or("invalid-theme")?;
    let m: ThemeManifest = serde_json::from_str(&content).map_err(|_| "invalid-theme")?;
    if m.schema_version.is_some_and(|v| v != 1) || !valid_theme_id(&m.id) || m.id == "system" { return Err("invalid-theme".into()); }
    if BUILTIN_THEME_IDS.contains(&m.id.as_str()) { return Err("duplicate-id".into()); }
    let bg = m.window_background.as_bytes();
    let valid_bg = bg.len() == 7 && bg[0] == b'#' && bg[1..].iter().all(u8::is_ascii_hexdigit);
    if !m.name.is_valid() || m.description.as_ref().is_some_and(|d| !d.is_valid()) || !valid_bg { return Err("invalid-theme".into()); }
    Ok(m.id)
}

fn import_theme_from_path(source: &Path, themes_dir: &Path, overwrite: bool) -> Result<ImportCustomThemeResult, String> {
    let meta = fs::metadata(source).map_err(|_| "not-found")?;
    import_err(fs::create_dir_all(themes_dir))?;
    let staging = ImportStagingDir::new(themes_dir)?;
    let (mut budget, mut seen, mut prepared) = (ImportBudget::default(), HashSet::new(), Vec::new());

    let (source_roots, stage_copies) = if meta.is_file() {
        if !source.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip")) { return Err("unsupported-format".into()); }
        if meta.len() > CUSTOM_THEME_IMPORT_MAX_BYTES { return Err("too-large".into()); }
        let extract_dir = staging.0.join("extract");
        import_err(fs::create_dir_all(&extract_dir))?;
        extract_theme_zip(source, &extract_dir, &mut budget)?;
        (collect_theme_roots(&extract_dir)?, false)
    } else if meta.is_dir() {
        (collect_theme_roots(source)?, true)
    } else {
        return Err("unsupported-format".into());
    };

    let ready_dir = staging.0.join("ready");
    for root in source_roots {
        let id = validate_theme_manifest(&root)?;
        if !seen.insert(id.clone()) { return Err("invalid-theme".into()); }
        if !stage_copies { prepared.push((id, Some(root))); continue; }
        let target = themes_dir.join(&id);
        if target.exists() && fs::canonicalize(&root).ok() == fs::canonicalize(&target).ok() {
            prepared.push((id, None));
        } else {
            let staged = ready_dir.join(&id);
            copy_theme_dir(&root, &staged, 0, &mut budget)?;
            prepared.push((id, Some(staged)));
        }
    }

    if !overwrite {
        let existing_ids: Vec<String> = prepared.iter()
            .filter_map(|(id, staged)| (staged.is_some() && themes_dir.join(id).exists()).then(|| id.clone())).collect();
        if !existing_ids.is_empty() {
            return Ok(ImportCustomThemeResult { imported_ids: Vec::new(), existing_ids });
        }
    }

    let mut imported_ids = Vec::with_capacity(prepared.len());
    for (id, staged) in prepared {
        if let Some(staged_path) = staged {
            let target = themes_dir.join(&id);
            if target.exists() {
                let backup = staging.0.join(format!("backup-{id}"));
                import_err(fs::rename(&target, &backup))?;
                if fs::rename(&staged_path, &target).is_err() {
                    let _ = fs::rename(&backup, &target);
                    return Err("import-failed".into());
                }
            } else {
                import_err(fs::rename(&staged_path, &target))?;
            }
        }
        imported_ids.push(id);
    }
    Ok(ImportCustomThemeResult { imported_ids, existing_ids: Vec::new() })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn import_custom_theme(path: String, overwrite: Option<bool>) -> Result<ImportCustomThemeResult, String> {
    let themes_dir = custom_themes_dir()?;
    let overwrite = overwrite.unwrap_or(false);
    ecpa_core::runtime::async_runtime::spawn_blocking(move || import_theme_from_path(Path::new(&path), &themes_dir, overwrite))
        .await.map_err(|_| "import-failed".to_string())?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_linux_system_theme() -> Option<String> { None }

#[cfg(test)]
mod tests;
