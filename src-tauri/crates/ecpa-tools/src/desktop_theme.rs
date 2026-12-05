#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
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
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

impl ThemeSelection {
    fn validate(&self) -> Result<(), String> {
        if self.version != 1
            || !valid_theme_id(&self.selected_id)
            || [self.last_light_id.as_deref(), self.last_dark_id.as_deref()]
                .into_iter()
                .flatten()
                .any(|id| id == "system" || !valid_theme_id(id))
        {
            return Err("Invalid theme selection".to_string());
        }
        Ok(())
    }
}

fn read_selection(path: &std::path::Path) -> Result<Option<ThemeSelection>, String> {
    match std::fs::read(path) {
        Ok(content) => {
            let selection: ThemeSelection = serde_json::from_slice(&content)
                .map_err(|_| "Failed to parse theme selection".to_string())?;
            selection.validate()?;
            Ok(Some(selection))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Failed to read theme selection".to_string()),
    }
}

fn write_selection(path: &std::path::Path, selection: &ThemeSelection) -> Result<(), String> {
    selection.validate()?;
    let content = serde_json::to_vec(selection).map_err(|error| error.to_string())?;
    ecpa_core::write_bytes_atomically(path, &content)
}

fn read_legacy_preference(path: &std::path::Path) -> Option<ThemeSelection> {
    let content = std::fs::read(path).ok()?;
    let preference: String = serde_json::from_slice(&content).ok()?;
    matches!(preference.as_str(), "light" | "dark" | "system").then(|| ThemeSelection {
        version: 1,
        selected_id: preference,
        last_light_id: None,
        last_dark_id: None,
    })
}

fn load_selection(directory: &std::path::Path) -> Result<Option<ThemeSelection>, String> {
    Ok(read_selection(&directory.join("theme-selection.json"))?
        .or_else(|| read_legacy_preference(&directory.join("theme-preference.json"))))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_theme_selection() -> Result<Option<ThemeSelection>, String> {
    load_selection(&ecpa_core::core_base_dir()?)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_theme_selection(selection: ThemeSelection) -> Result<(), String> {
    write_selection(
        &ecpa_core::core_base_dir()?.join("theme-selection.json"),
        &selection,
    )
}

const CUSTOM_THEME_LIMIT: usize = 64;
const CUSTOM_THEME_MAX_BYTES: u64 = 64 * 1024;
const CUSTOM_THEME_IMAGE_MAX_BYTES: u64 = 8 * 1024 * 1024;
const CUSTOM_THEME_IMPORT_MAX_BYTES: u64 = 20 * 1024 * 1024;
const CUSTOM_THEME_IMPORT_MAX_FILES: usize = 128;
const CUSTOM_THEME_IMPORT_MAX_ENTRIES: usize = 256;
const CUSTOM_THEME_IMPORT_MAX_DEPTH: usize = 8;
const BUILTIN_THEME_IDS: &[&str] = &[
    "light",
    "dark",
    "warm-sand-light",
    "graphite-dark",
    "midnight-dark",
    "sakura-light",
    "anime-light",
];

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportCustomThemeResult {
    imported_ids: Vec<String>,
    existing_ids: Vec<String>,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomThemeFile {
    folder: String,
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backdrop_image: Option<String>,
}

#[derive(Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomThemeList {
    files: Vec<CustomThemeFile>,
    omitted: usize,
}

fn read_custom_theme(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut content = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(CUSTOM_THEME_MAX_BYTES + 1)
        .read_to_string(&mut content)
        .ok()?;
    (content.len() as u64 <= CUSTOM_THEME_MAX_BYTES).then_some(content)
}

fn theme_file_in(folder: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = folder.join("theme.json");
    std::fs::symlink_metadata(&path)
        .ok()
        .filter(|metadata| metadata.is_file())
        .map(|_| path)
}

fn read_backdrop_image(folder: &std::path::Path, content: &str) -> Option<String> {
    use base64::Engine;
    use std::io::Read;
    use std::path::Component;

    let theme: serde_json::Value = serde_json::from_str(content).ok()?;
    let asset = theme.get("assets")?.get("backdropImage")?.as_str()?;
    if asset.is_empty() || asset.contains(['\\', ':']) {
        return None;
    }
    let relative = std::path::Path::new(asset);
    let mime = match relative
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "avif" => "image/avif",
        _ => return None,
    };
    let mut path = folder.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        path.push(name);
        if std::fs::symlink_metadata(&path)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > CUSTOM_THEME_IMAGE_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(CUSTOM_THEME_IMAGE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > CUSTOM_THEME_IMAGE_MAX_BYTES {
        return None;
    }
    let valid = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "image/avif" => {
            let size = bytes
                .get(..4)
                .and_then(|value| value.try_into().ok())
                .map(u32::from_be_bytes)
                .unwrap_or(0) as usize;
            size >= 16
                && size <= bytes.len()
                && bytes.get(4..8) == Some(b"ftyp")
                && (bytes
                    .get(8..12)
                    .is_some_and(|brand| matches!(brand, b"avif" | b"avis"))
                    || bytes[16..size]
                        .chunks_exact(4)
                        .any(|brand| matches!(brand, b"avif" | b"avis")))
        }
        _ => false,
    };
    valid.then(|| {
        format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    })
}

fn list_theme_files(directory: &std::path::Path) -> Result<CustomThemeList, String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CustomThemeList::default())
        }
        Err(_) => return Err("Failed to read custom themes directory".to_string()),
    };
    let mut files = std::collections::BinaryHeap::with_capacity(CUSTOM_THEME_LIMIT + 1);
    let mut omitted = 0;
    for entry in entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    {
        let Ok(folder) = entry.file_name().into_string() else {
            continue;
        };
        let Some(path) = theme_file_in(&entry.path()) else {
            continue;
        };
        files.push((folder, path));
        if files.len() > CUSTOM_THEME_LIMIT {
            files.pop();
            omitted += 1;
        }
    }
    Ok(CustomThemeList {
        files: files
            .into_sorted_vec()
            .into_iter()
            .map(|(folder, path)| {
                let content = read_custom_theme(&path);
                let backdrop_image = content
                    .as_deref()
                    .and_then(|content| read_backdrop_image(path.parent()?, content));
                CustomThemeFile {
                    content,
                    folder,
                    backdrop_image,
                }
            })
            .collect(),
        omitted,
    })
}

fn custom_themes_dir() -> Result<std::path::PathBuf, String> {
    Ok(ecpa_core::core_base_dir()?.join("themes"))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_custom_themes() -> Result<CustomThemeList, String> {
    list_theme_files(&custom_themes_dir()?)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_custom_themes_directory(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let directory = custom_themes_dir()?;
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("Failed to create custom themes directory: {error}"))?;
    app.host().open_path(&directory)
}

struct ImportStagingDir(std::path::PathBuf);

impl ImportStagingDir {
    fn new(parent: &std::path::Path) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = parent.join(format!(".import-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|_| "import-failed".to_string())?;
        Ok(Self(path))
    }
}

impl Drop for ImportStagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct ImportBudget {
    bytes: u64,
    files: usize,
}

impl ImportBudget {
    fn copy_reader<R: std::io::Read>(
        &mut self,
        reader: R,
        dest: &std::path::Path,
    ) -> Result<(), String> {
        if self.files >= CUSTOM_THEME_IMPORT_MAX_FILES {
            return Err("too-large".to_string());
        }
        self.files += 1;
        let remaining = CUSTOM_THEME_IMPORT_MAX_BYTES.saturating_sub(self.bytes);
        let mut output = std::fs::File::create(dest).map_err(|_| "import-failed".to_string())?;
        let written = std::io::copy(&mut reader.take(remaining + 1), &mut output)
            .map_err(|_| "import-failed".to_string())?;
        if written > remaining {
            return Err("too-large".to_string());
        }
        self.bytes += written;
        Ok(())
    }
}

fn is_ignored_import_name(name: &std::ffi::OsStr) -> bool {
    name == "__MACOSX" || name == ".DS_Store"
}

fn extract_theme_zip(
    archive_path: &std::path::Path,
    staging: &std::path::Path,
    budget: &mut ImportBudget,
) -> Result<(), String> {
    use std::path::Component;
    let file = std::fs::File::open(archive_path).map_err(|_| "not-found".to_string())?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| "unsupported-format".to_string())?;
    if archive.len() > CUSTOM_THEME_IMPORT_MAX_ENTRIES {
        return Err("too-large".to_string());
    }
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| "unsupported-format".to_string())?;
        if ecpa_core::core_runtime::is_zip_symlink(&entry) {
            return Err("unsafe-archive".to_string());
        }
        let Some(rel_path) = entry.enclosed_name() else {
            return Err("unsafe-archive".to_string());
        };
        if rel_path.as_os_str().is_empty()
            || rel_path.components().any(|component| {
                matches!(component, Component::Normal(name) if is_ignored_import_name(name))
            })
        {
            continue;
        }
        if rel_path.components().count() > CUSTOM_THEME_IMPORT_MAX_DEPTH {
            return Err("too-large".to_string());
        }
        let dest = staging.join(&rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|_| "import-failed".to_string())?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|_| "import-failed".to_string())?;
            }
            budget.copy_reader(entry, &dest)?;
        }
    }
    Ok(())
}

fn copy_theme_dir(
    src: &std::path::Path,
    dst: &std::path::Path,
    depth: usize,
    budget: &mut ImportBudget,
) -> Result<(), String> {
    if depth > CUSTOM_THEME_IMPORT_MAX_DEPTH {
        return Err("too-large".to_string());
    }
    std::fs::create_dir_all(dst).map_err(|_| "import-failed".to_string())?;
    let entries = std::fs::read_dir(src).map_err(|_| "import-failed".to_string())?;
    for entry in entries {
        let entry = entry.map_err(|_| "import-failed".to_string())?;
        let name = entry.file_name();
        if is_ignored_import_name(&name) {
            continue;
        }
        let path = entry.path();
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|_| "import-failed".to_string())?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let dest = dst.join(&name);
        if metadata.is_dir() {
            copy_theme_dir(&path, &dest, depth + 1, budget)?;
        } else if metadata.is_file() {
            let file = std::fs::File::open(&path).map_err(|_| "import-failed".to_string())?;
            budget.copy_reader(file, &dest)?;
        }
    }
    Ok(())
}

fn collect_theme_roots(dir: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    if theme_file_in(dir).is_some() {
        return Ok(vec![dir.to_path_buf()]);
    }
    let entries = std::fs::read_dir(dir).map_err(|_| "import-failed".to_string())?;
    let mut roots = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        if is_ignored_import_name(&name) || name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if theme_file_in(&path).is_some() {
            roots.push(path);
        }
    }
    roots.sort();
    if roots.is_empty() {
        return Err("no-theme-found".to_string());
    }
    if roots.len() > CUSTOM_THEME_LIMIT {
        return Err("too-large".to_string());
    }
    Ok(roots)
}

const ALLOWED_THEME_KEYS: &[&str] = &[
    "$schema",
    "schemaVersion",
    "id",
    "name",
    "description",
    "appearance",
    "windowBackground",
    "windowMaterial",
    "icon",
    "assets",
    "tokens",
    "backdrop",
];
const THEME_LABEL_LOCALES: &[&str] = &["zh-CN", "zh-TW", "ja", "en", "ru", "pt-BR"];

fn is_valid_theme_label(value: &serde_json::Value) -> bool {
    let valid_text = |text: &str| !text.trim().is_empty() && text.chars().count() <= 80;
    match value {
        serde_json::Value::String(text) => valid_text(text),
        serde_json::Value::Object(map) => {
            !map.is_empty()
                && map.iter().all(|(locale, entry)| {
                    THEME_LABEL_LOCALES.contains(&locale.as_str())
                        && entry.as_str().is_some_and(valid_text)
                })
        }
        _ => false,
    }
}

fn validate_theme_manifest(folder: &std::path::Path) -> Result<String, String> {
    let Some(content) = read_custom_theme(&folder.join("theme.json")) else {
        return Err("invalid-theme".to_string());
    };
    let value: serde_json::Value =
        serde_json::from_str(&content).map_err(|_| "invalid-theme".to_string())?;
    let Some(object) = value.as_object() else {
        return Err("invalid-theme".to_string());
    };
    if object
        .keys()
        .any(|key| !ALLOWED_THEME_KEYS.contains(&key.as_str()))
    {
        return Err("invalid-theme".to_string());
    }
    if let Some(schema) = object.get("$schema") {
        if !schema.is_string() {
            return Err("invalid-theme".to_string());
        }
    }
    if let Some(version) = object.get("schemaVersion") {
        if version.as_u64() != Some(1) {
            return Err("invalid-theme".to_string());
        }
    }
    if let Some(material) = object.get("windowMaterial") {
        if !matches!(material.as_str(), Some("solid" | "translucent")) {
            return Err("invalid-theme".to_string());
        }
    }
    let Some(id) = object.get("id").and_then(|v| v.as_str()) else {
        return Err("invalid-theme".to_string());
    };
    if !valid_theme_id(id) || id == "system" {
        return Err("invalid-theme".to_string());
    }
    if BUILTIN_THEME_IDS.contains(&id) {
        return Err("duplicate-id".to_string());
    }
    let valid_name = object.get("name").is_some_and(is_valid_theme_label);
    let valid_description = object
        .get("description")
        .is_none_or(is_valid_theme_label);
    let valid_appearance = matches!(
        object.get("appearance").and_then(|v| v.as_str()),
        Some("light" | "dark")
    );
    let valid_background = object
        .get("windowBackground")
        .and_then(|v| v.as_str())
        .is_some_and(|bg| {
            let bytes = bg.as_bytes();
            bytes.len() == 7
                && bytes[0] == b'#'
                && bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit())
        });
    let valid_tokens = object.get("tokens").is_some_and(|v| v.is_object());
    let valid_backdrop = object.get("backdrop").is_none_or(|v| v.is_object());
    if !valid_name
        || !valid_description
        || !valid_appearance
        || !valid_background
        || !valid_tokens
        || !valid_backdrop
    {
        return Err("invalid-theme".to_string());
    }
    Ok(id.to_string())
}

fn import_theme_from_path(
    source: &std::path::Path,
    themes_dir: &std::path::Path,
    overwrite: bool,
) -> Result<ImportCustomThemeResult, String> {
    let metadata = std::fs::metadata(source).map_err(|_| "not-found".to_string())?;
    std::fs::create_dir_all(themes_dir).map_err(|_| "import-failed".to_string())?;
    let staging = ImportStagingDir::new(themes_dir)?;
    let mut budget = ImportBudget::default();
    let mut seen = std::collections::HashSet::new();
    let mut prepared: Vec<(String, Option<std::path::PathBuf>)> = Vec::new();

    if metadata.is_file() {
        let is_zip = source
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if !is_zip {
            return Err("unsupported-format".to_string());
        }
        if metadata.len() > CUSTOM_THEME_IMPORT_MAX_BYTES {
            return Err("too-large".to_string());
        }
        let extract_dir = staging.0.join("extract");
        std::fs::create_dir_all(&extract_dir).map_err(|_| "import-failed".to_string())?;
        extract_theme_zip(source, &extract_dir, &mut budget)?;
        for root in collect_theme_roots(&extract_dir)? {
            let id = validate_theme_manifest(&root)?;
            if !seen.insert(id.clone()) {
                return Err("invalid-theme".to_string());
            }
            prepared.push((id, Some(root)));
        }
    } else if metadata.is_dir() {
        let ready_dir = staging.0.join("ready");
        for root in collect_theme_roots(source)? {
            let id = validate_theme_manifest(&root)?;
            if !seen.insert(id.clone()) {
                return Err("invalid-theme".to_string());
            }
            let target = themes_dir.join(&id);
            let same_folder = target.exists()
                && std::fs::canonicalize(&root).ok() == std::fs::canonicalize(&target).ok();
            if same_folder {
                prepared.push((id, None));
            } else {
                let staged = ready_dir.join(&id);
                copy_theme_dir(&root, &staged, 0, &mut budget)?;
                prepared.push((id, Some(staged)));
            }
        }
    } else {
        return Err("unsupported-format".to_string());
    }

    if !overwrite {
        let existing_ids: Vec<String> = prepared
            .iter()
            .filter_map(|(id, staged)| (staged.is_some() && themes_dir.join(id).exists()).then(|| id.clone()))
            .collect();
        if !existing_ids.is_empty() {
            return Ok(ImportCustomThemeResult {
                imported_ids: Vec::new(),
                existing_ids,
            });
        }
    }

    let mut imported_ids = Vec::with_capacity(prepared.len());
    for (id, staged) in prepared {
        if let Some(staged_path) = staged {
            let target = themes_dir.join(&id);
            if target.exists() {
                let backup = staging.0.join(format!("backup-{id}"));
                std::fs::rename(&target, &backup).map_err(|_| "import-failed".to_string())?;
                if std::fs::rename(&staged_path, &target).is_err() {
                    let _ = std::fs::rename(&backup, &target);
                    return Err("import-failed".to_string());
                }
            } else {
                std::fs::rename(&staged_path, &target).map_err(|_| "import-failed".to_string())?;
            }
        }
        imported_ids.push(id);
    }

    Ok(ImportCustomThemeResult {
        imported_ids,
        existing_ids: Vec::new(),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn import_custom_theme(
    path: String,
    overwrite: Option<bool>,
) -> Result<ImportCustomThemeResult, String> {
    let themes_dir = custom_themes_dir()?;
    let overwrite = overwrite.unwrap_or(false);
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        import_theme_from_path(std::path::Path::new(&path), &themes_dir, overwrite)
    })
    .await
    .map_err(|_| "import-failed".to_string())?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_linux_system_theme() -> Option<String> {
    None
}

#[cfg(test)]
mod tests;
