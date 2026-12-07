use super::*;

pub fn merge_core_config_for_start(
    install_dir: &Path,
    gui_config: &GuiConfigFile,
) -> Result<PathBuf, String> {
    let _config_guard = lock_core_config_file()?;
    let config_path = install_dir.join(CORE_CONFIG_FILE);
    let example_config_path = install_dir.join(CORE_EXAMPLE_CONFIG_FILE);
    if !example_config_path.is_file() {
        return Err(format!(
            "Kernel configuration template not found: {}",
            path_to_string(&example_config_path)
        ));
    }

    let template = fs::read_to_string(&example_config_path).map_err(|err| {
        format!(
            "Failed to read kernel configuration template {}: {err}",
            path_to_string(&example_config_path)
        )
    })?;
    let current = if config_path.is_file() {
        Some(fs::read_to_string(&config_path).map_err(|err| {
            format!(
                "Failed to read existing kernel configuration {}: {err}",
                path_to_string(&config_path)
            )
        })?)
    } else {
        None
    };
    let merged = merge_core_config_yaml(&template, current.as_deref(), gui_config)?;
    let merged = patch_core_yaml_document(&merged, |document| {
        crate::reverse_proxy::prepare_core_start(document, gui_config.reverse_proxy.as_ref())
    })?
    .unwrap_or(merged);
    write_core_config_if_changed(&config_path, &merged)?;

    Ok(config_path)
}

/// Codex, Claude, Gemini and the other native key types have no disabled field.
/// OpenAI-compatible providers do. Drop the illegal field and keep the key
/// disabled through excluded-models: ["*"], which is how the enable switch works.
pub fn sanitize_unsupported_provider_disabled_yaml(content: &str) -> Result<String, String> {
    let original = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
    let mut updated = original.clone();
    if !sanitize_unsupported_provider_disabled(&mut updated) {
        return Ok(content.to_string());
    }
    render_yaml_value_changes_with_deletions(content, &original, &updated)
}

fn sanitize_unsupported_provider_disabled(document: &mut serde_norway::Value) -> bool {
    let Some(keys) = document
        .as_mapping_mut()
        .and_then(|root| root.get_mut("api-keys"))
        .and_then(serde_norway::Value::as_mapping_mut)
    else {
        return false;
    };
    let mut changed = false;
    for (name, groups) in keys.iter_mut() {
        if name.as_str() == Some("openai-compatibility") {
            continue;
        }
        let Some(groups) = groups.as_sequence_mut() else {
            continue;
        };
        for group in groups {
            changed |= strip_disabled_field(group);
            if let Some(entries) = group
                .as_mapping_mut()
                .and_then(|group| group.get_mut("keys"))
                .and_then(serde_norway::Value::as_sequence_mut)
            {
                for entry in entries {
                    changed |= strip_disabled_field(entry);
                }
            }
        }
    }
    changed
}

fn strip_disabled_field(value: &mut serde_norway::Value) -> bool {
    let Some(mapping) = value.as_mapping_mut() else {
        return false;
    };
    let Some(disabled) = mapping.remove("disabled") else {
        return false;
    };
    if disabled.as_bool() == Some(true) {
        let excluded = mapping
            .entry(yaml_key("excluded-models"))
            .or_insert_with(|| serde_norway::Value::Sequence(Vec::new()));
        match excluded {
            serde_norway::Value::Sequence(models) => {
                let present = models.iter().any(|model| model.as_str().is_some_and(|model| model.trim() == "*"));
                if !present {
                    models.push(serde_norway::Value::String("*".to_string()));
                }
            }
            _ => {
                *excluded = serde_norway::Value::Sequence(vec![serde_norway::Value::String("*".to_string())]);
            }
        }
    }
    true
}

fn collect_removed_yaml_paths(
    before: &serde_norway::Value,
    after: &serde_norway::Value,
    path: &mut Vec<String>,
    removed: &mut Vec<Vec<String>>,
) {
    let (Some(before), Some(after)) = (before.as_mapping(), after.as_mapping()) else {
        return;
    };
    for (key, value) in before {
        let Some(key) = key.as_str() else { continue };
        path.push(key.to_string());
        if let Some(next) = after.get(key) {
            collect_removed_yaml_paths(value, next, path, removed);
        } else {
            removed.push(path.clone());
        }
        path.pop();
    }
}

fn remove_yaml_edit_path(mapping: &yaml_edit::Mapping, path: &[String]) {
    let Some((key, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        mapping.remove(key.as_str());
    } else if let Some(node) = mapping.get(key.as_str()) {
        if let Some(child) = node.as_mapping() {
            remove_yaml_edit_path(&child, rest);
        }
    }
}

pub(crate) fn render_yaml_value_changes_with_deletions(
    content: &str,
    original: &serde_norway::Value,
    updated: &serde_norway::Value,
) -> Result<String, String> {
    let mut removed = Vec::new();
    collect_removed_yaml_paths(original, updated, &mut Vec::new(), &mut removed);
    if removed.is_empty() {
        return render_yaml_value_changes(content, original, updated);
    }
    let (file, root) = parse_yaml_edit_root(content)?;
    for path in removed {
        remove_yaml_edit_path(&root, &path);
    }
    let prepared = file.to_string();
    let before = serde_norway::from_str::<serde_norway::Value>(&prepared)
        .map_err(|error| format!("Failed to parse repaired kernel configuration: {error}"))?;
    render_yaml_value_changes(&prepared, &before, updated)
}

pub fn patch_core_network_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_with(|content| patch_core_network_yaml(content, config))
}

pub fn patch_core_network_routing_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_with(|content| patch_core_network_routing_yaml(content, config))
}

fn patch_installed_core_config_with(
    patch: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    patch_installed_core_config_text(None, patch)
}

pub fn patch_core_network_endpoint_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_with(|content| patch_core_network_endpoint_yaml(content, config))
}

pub fn patch_core_retry_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_with(|content| patch_core_retry_yaml(content, config))
}

pub fn patch_core_session_routing_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_with(|content| patch_core_session_routing_yaml(content, config))
}

pub fn lock_core_config_file() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    CORE_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Kernel configuration file lock is poisoned".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CoreConfigFileStamp {
    path: PathBuf,
    len: u64,
    mtime_nanos: Option<u128>,
    #[cfg(unix)]
    ctime_nanos: (i64, i64),
    #[cfg(unix)]
    ino: u64,
}

impl CoreConfigFileStamp {
    fn from_metadata(path: &Path, metadata: &fs::Metadata) -> Self {
        let mtime_nanos = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        #[cfg(unix)]
        let (ctime_nanos, ino) = {
            use std::os::unix::fs::MetadataExt;
            ((metadata.ctime(), metadata.ctime_nsec()), metadata.ino())
        };
        Self {
            path: path.to_path_buf(),
            len: metadata.len(),
            mtime_nanos,
            #[cfg(unix)]
            ctime_nanos,
            #[cfg(unix)]
            ino,
        }
    }
}

#[derive(Clone)]
pub struct CoreConfigMeta {
    pub host: String,
    pub port: u16,
    pub tls: CoreTlsSettings,
    pub tls_result: Result<CoreTlsSettings, String>,
    pub settings: Result<CoreConfigSettings, String>,
    pub antigravity_prompt_rules: Result<CoreAntigravityPromptRules, String>,
}

impl CoreConfigMeta {
    fn from_document(document: &serde_norway::Value) -> Self {
        let tls_result = core_tls_settings_from_value(document);
        let tls = tls_result.clone().unwrap_or_else(|_| CoreTlsSettings {
            enabled: false,
            cert: String::new(),
            key: String::new(),
        });
        let settings = core_config_settings_from_value(document);
        let (host, port) = match &settings {
            Ok(s) => (s.host.clone(), s.port),
            Err(_) => ("127.0.0.1".to_string(), 8317),
        };
        let antigravity_prompt_rules = core_antigravity_prompt_rules_from_value(document);
        Self {
            host,
            port,
            tls,
            tls_result,
            settings,
            antigravity_prompt_rules,
        }
    }
}

static CORE_CONFIG_META_CACHE: LazyLock<
    std::sync::RwLock<Option<(CoreConfigFileStamp, std::sync::Arc<CoreConfigMeta>)>>,
> = LazyLock::new(|| std::sync::RwLock::new(None));

pub(crate) fn update_core_config_meta_cache(path: &Path, content: &str) {
    let Ok(metadata) = fs::metadata(path) else {
        invalidate_core_config_meta_cache_if_matches(path);
        return;
    };
    let Ok(document) = serde_norway::from_str::<serde_norway::Value>(content) else {
        invalidate_core_config_meta_cache_if_matches(path);
        return;
    };
    let stamp = CoreConfigFileStamp::from_metadata(path, &metadata);
    let meta = std::sync::Arc::new(CoreConfigMeta::from_document(&document));
    if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
        *guard = Some((stamp, meta));
    }
}

pub(crate) fn invalidate_core_config_meta_cache_if_matches(path: &Path) {
    if let Ok(guard) = CORE_CONFIG_META_CACHE.read() {
        if guard.as_ref().is_none_or(|(stamp, _)| stamp.path != path) {
            return;
        }
    }
    if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
        if guard.as_ref().is_some_and(|(stamp, _)| stamp.path == path) {
            *guard = None;
        }
    }
}

pub fn read_core_config_meta_at(config_path: &Path) -> Result<std::sync::Arc<CoreConfigMeta>, String> {
    if let Ok(metadata) = fs::metadata(config_path) {
        if metadata.is_file() {
            let stamp = CoreConfigFileStamp::from_metadata(config_path, &metadata);
            if let Ok(guard) = CORE_CONFIG_META_CACHE.read() {
                if let Some((cached_stamp, meta)) = guard.as_ref() {
                    if *cached_stamp == stamp {
                        return Ok(std::sync::Arc::clone(meta));
                    }
                }
            }
        }
    }

    let _config_guard = lock_core_config_file()?;
    let metadata = fs::metadata(config_path).ok();
    let (_, document) = read_core_config_document_at(config_path)?;
    let meta = std::sync::Arc::new(CoreConfigMeta::from_document(&document));
    if let Some(metadata) = metadata.filter(fs::Metadata::is_file) {
        let stamp = CoreConfigFileStamp::from_metadata(config_path, &metadata);
        if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
            *guard = Some((stamp, std::sync::Arc::clone(&meta)));
        }
    }
    Ok(meta)
}

pub fn cached_core_config_meta() -> Result<std::sync::Arc<CoreConfigMeta>, String> {
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    read_core_config_meta_at(&config_path)
}

pub fn read_installed_core_config_settings() -> Result<CoreConfigSettings, String> {
    cached_core_config_meta()?.settings.clone()
}

pub fn read_core_config_settings_at(
    config_path: &Path,
) -> Result<CoreConfigSettings, String> {
    read_core_config_meta_at(config_path)?.settings.clone()
}

pub fn current_core_config_settings(
    gui_config_state: &GuiConfigState,
) -> Result<CoreConfigSettings, String> {
    let base_dir = core_base_dir()?;
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    current_core_config_settings_at(&base_dir, &config_path, gui_config_state)
}

pub fn current_core_config_settings_at(
    base_dir: &Path,
    config_path: &Path,
    gui_config_state: &GuiConfigState,
) -> Result<CoreConfigSettings, String> {
    if config_path.is_file() {
        if let Err(error) =
            sync_newer_gui_config_to_core_at(base_dir, config_path, gui_config_state)
        {
            eprintln!("Failed to sync newer GUI configuration before reading kernel settings: {error}");
        }
        read_core_config_settings_at(config_path)
    } else {
        let config = gui_config_state.snapshot()?;
        Ok(CoreConfigSettings::from(&config))
    }
}

pub fn current_core_tls_settings() -> Result<CoreTlsSettings, String> {
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    match read_core_config_meta_at_opt(&config_path)? {
        Some(meta) => meta.tls_result.clone(),
        None => Ok(CoreTlsSettings { enabled: false, cert: String::new(), key: String::new() }),
    }
}

fn read_core_config_meta_at_opt(
    config_path: &Path,
) -> Result<Option<std::sync::Arc<CoreConfigMeta>>, String> {
    let Ok(metadata) = fs::metadata(config_path) else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    let stamp = CoreConfigFileStamp::from_metadata(config_path, &metadata);
    if let Ok(guard) = CORE_CONFIG_META_CACHE.read() {
        if let Some((cached_stamp, meta)) = guard.as_ref() {
            if *cached_stamp == stamp {
                return Ok(Some(std::sync::Arc::clone(meta)));
            }
        }
    }
    read_core_config_meta_at(config_path).map(Some)
}

pub fn core_tls_settings_from_value(
    document: &serde_norway::Value,
) -> Result<CoreTlsSettings, String> {
    let root = document
        .as_mapping()
        .ok_or_else(|| "Core configuration must be a YAML mapping".to_string())?;
    let field = |key: &str| nested_yaml_value(root, &["server", "tls", key])
        .or_else(|| nested_yaml_value(root, &["tls", key]));
    let enabled = field("enable")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| "tls.enable must be a boolean".to_string())
        })
        .transpose()?
        .unwrap_or(false);
    let string_value = |key: &str| -> Result<String, String> {
        field(key)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("tls.{key} must be a string"))
            })
            .transpose()
            .map(Option::unwrap_or_default)
    };
    Ok(CoreTlsSettings {
        enabled,
        cert: string_value("cert")?,
        key: string_value("key")?,
    })
}

pub fn patch_core_tls_settings_yaml(
    content: &str,
    settings: &CoreTlsSettings,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let root = document.as_mapping()
            .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
        let v8 = core_config_uses_v8(document)
            || nested_yaml_value(root, &["server", "tls"]).is_some();
        let has_legacy_mapping = yaml_mapping_value(root, "tls")
            .is_some_and(serde_norway::Value::is_mapping);
        let mut changed = false;
        for (key, value) in [
            ("enable", serde_norway::Value::Bool(settings.enabled)),
            ("cert", serde_norway::Value::String(settings.cert.clone())),
            ("key", serde_norway::Value::String(settings.key.clone())),
        ] {
            let legacy_path = ["tls", key];
            let v8_path = ["server", "tls", key];
            changed |= set_core_yaml_path_value(
                document,
                if v8 { &v8_path } else { &legacy_path },
                value.clone(),
            )?;
            if v8 && has_legacy_mapping {
                changed |= set_core_yaml_path_value(document, &["tls", key], value)?;
            }
        }
        Ok(changed)
    })
}

pub(crate) fn parse_yaml_edit_root(
    content: &str,
) -> Result<(yaml_edit::YamlFile, yaml_edit::Mapping), String> {
    let file = content
        .parse::<yaml_edit::YamlFile>()
        .map_err(|err| format!("Failed to parse editable kernel configuration: {err}"))?;
    let document = file
        .document()
        .ok_or_else(|| "Kernel configuration has no YAML document".to_string())?;
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    Ok((file, root))
}

fn patch_installed_core_config_text(
    missing_error: Option<&str>,
    patch: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    let _config_guard = lock_core_config_file()?;
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    if !config_path.is_file() {
        return match missing_error {
            Some(msg) => Err(msg.to_string()),
            None => Ok(()),
        };
    }
    let content = fs::read_to_string(&config_path).map_err(|err| {
        format!(
            "Failed to read kernel configuration {}: {err}",
            path_to_string(&config_path)
        )
    })?;
    if let Some(updated) = patch(&content)? {
        write_core_config_if_changed(&config_path, &updated)?;
    }
    Ok(())
}

pub fn patch_core_tls_settings(settings: &CoreTlsSettings) -> Result<(), String> {
    patch_installed_core_config_text(
        Some("Core configuration has not been generated yet"),
        |content| patch_core_tls_settings_yaml(content, settings),
    )
}

pub fn normalize_core_sensitive_words_settings(
    settings: CoreSensitiveWordsSettings,
) -> CoreSensitiveWordsSettings {
    let normalize = |words: Vec<String>| {
        words
            .into_iter()
            .map(|word| word.trim().to_string())
            .filter(|word| !word.is_empty())
            .collect()
    };
    CoreSensitiveWordsSettings {
        antigravity_sensitive_words: normalize(settings.antigravity_sensitive_words),
        devin_sensitive_words: normalize(settings.devin_sensitive_words),
        antigravity_sensitive_words_replace: normalize_sensitive_word_replacements(settings.antigravity_sensitive_words_replace),
        devin_sensitive_words_replace: normalize_sensitive_word_replacements(settings.devin_sensitive_words_replace),
    }
}

fn normalize_sensitive_word_replacements(
    replacements: std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    let mut normalized = std::collections::BTreeMap::new();
    for (target, replacement) in replacements {
        let trimmed = target.trim();
        if trimmed.is_empty() || (normalized.contains_key(trimmed) && target != trimmed) {
            continue;
        }
        // Replacement whitespace and empty strings are meaningful to the core.
        normalized.insert(trimmed.to_string(), replacement);
    }
    normalized
}

pub fn core_sensitive_words_settings_from_value(
    document: &serde_norway::Value,
) -> Result<CoreSensitiveWordsSettings, String> {
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let read_words = |provider: &str| -> Result<Vec<String>, String> {
        let current = nested_yaml_value(root, &["oauth", "providers", provider]);
        let legacy = yaml_mapping_value(root, provider);
        for section in [current, legacy].into_iter().flatten() {
            if !section.is_null() && !section.is_mapping() {
                return Err(format!("{provider} must be a YAML mapping"));
            }
        }
        let Some(value) = nested_yaml_value(root, &["oauth", "providers", provider, "sensitive-words"])
            .or_else(|| nested_yaml_value(root, &[provider, "sensitive-words"])) else {
            return Ok(Vec::new());
        };
        if value.is_null() {
            return Ok(Vec::new());
        }
        value
            .as_sequence()
            .ok_or_else(|| format!("{provider}.sensitive-words must be a list of strings"))?
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{provider}.sensitive-words must be a list of strings"))
            })
            .collect()
    };
    let read_replacements = |provider: &str| -> Result<std::collections::BTreeMap<String, String>, String> {
        let Some(value) = nested_yaml_value(root, &["oauth", "providers", provider, "sensitive-words-replace"])
            .or_else(|| nested_yaml_value(root, &[provider, "sensitive-words-replace"])) else {
            return Ok(Default::default());
        };
        if value.is_null() {
            return Ok(Default::default());
        }
        let invalid = || format!("{provider}.sensitive-words-replace must be a mapping of strings to strings");
        value.as_mapping().ok_or_else(invalid)?.iter().map(|(key, value)| {
            Ok((key.as_str().ok_or_else(invalid)?.to_string(), value.as_str().ok_or_else(invalid)?.to_string()))
        }).collect()
    };
    Ok(CoreSensitiveWordsSettings {
        antigravity_sensitive_words: read_words("antigravity")?,
        devin_sensitive_words: read_words("devin")?,
        antigravity_sensitive_words_replace: read_replacements("antigravity")?,
        devin_sensitive_words_replace: read_replacements("devin")?,
    })
}

pub fn read_core_sensitive_words_settings() -> Result<CoreSensitiveWordsSettings, String> {
    let _config_guard = lock_core_config_file()?;
    let (_, document) = read_core_config_document()?;
    core_sensitive_words_settings_from_value(&document)
}

#[derive(Clone, Debug, Default)]
pub struct CoreAntigravityPromptRules {
    pub sensitive_words: Vec<String>,
    pub replacements: std::collections::BTreeMap<String, String>,
    pub patterns: Vec<(String, String)>,
}

pub fn read_core_antigravity_prompt_rules() -> Result<CoreAntigravityPromptRules, String> {
    cached_core_config_meta()?.antigravity_prompt_rules.clone()
}

pub fn core_antigravity_prompt_rules_from_value(
    document: &serde_norway::Value,
) -> Result<CoreAntigravityPromptRules, String> {
    let settings = core_sensitive_words_settings_from_value(document)?;
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let value = nested_yaml_value(
        root,
        &[
            "oauth",
            "providers",
            "antigravity",
            "sensitive-patterns-replace",
        ],
    )
    .or_else(|| nested_yaml_value(root, &["antigravity", "sensitive-patterns-replace"]));
    let mut patterns = Vec::new();
    if let Some(value) = value.filter(|value| !value.is_null()) {
        let sequence = value.as_sequence().ok_or_else(|| {
            "antigravity.sensitive-patterns-replace must be a list of rules".to_string()
        })?;
        for rule in sequence {
            let mapping = rule.as_mapping().ok_or_else(|| {
                "Each antigravity sensitive pattern rule must be a mapping".to_string()
            })?;
            let pattern = yaml_mapping_value(mapping, "pattern")
                .and_then(serde_norway::Value::as_str)
                .filter(|pattern| !pattern.trim().is_empty())
                .ok_or_else(|| {
                    "Each antigravity sensitive pattern rule needs a pattern".to_string()
                })?;
            let replacement = match yaml_mapping_value(mapping, "replacement") {
                Some(value) => value.as_str().ok_or_else(|| {
                    "Antigravity sensitive pattern replacement must be a string".to_string()
                })?,
                None => "",
            };
            patterns.push((pattern.to_string(), replacement.to_string()));
        }
    }
    Ok(CoreAntigravityPromptRules {
        sensitive_words: settings.antigravity_sensitive_words,
        replacements: settings.antigravity_sensitive_words_replace,
        patterns,
    })
}

pub fn patch_core_sensitive_words_yaml(
    content: &str,
    settings: &CoreSensitiveWordsSettings,
) -> Result<Option<String>, String> {
    let original = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
    let root = original
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let mut prepared = content.to_string();
    for (provider, words) in [
        ("antigravity", &settings.antigravity_sensitive_words),
        ("devin", &settings.devin_sensitive_words),
    ] {
        if words.is_empty() {
            continue;
        }
        let Some(section) = yaml_mapping_value(root, provider) else {
            continue;
        };
        let needs_normalization = section.is_null()
            || section
                .as_mapping()
                .and_then(|mapping| yaml_mapping_value(mapping, "sensitive-words"))
                .is_some_and(serde_norway::Value::is_null);
        if !needs_normalization {
            continue;
        }
        let mut section = if section.is_null() {
            serde_norway::Mapping::new()
        } else {
            section
                .as_mapping()
                .ok_or_else(|| format!("{provider} must be a YAML mapping"))?
                .clone()
        };
        section.insert(
            yaml_key("sensitive-words"),
            serde_norway::to_value(words).map_err(|error| format!("Failed to serialize sensitive words: {error}"))?,
        );
        let mut replacement = serde_norway::Mapping::new();
        replacement.insert(yaml_key(provider), serde_norway::Value::Mapping(section));
        let block = serde_norway::to_string(&replacement)
            .map_err(|error| format!("Failed to serialize kernel configuration section: {error}"))?;
        prepared = replace_top_level_yaml_block(&prepared, provider, &block);
    }
    let updated = patch_core_yaml_document(&prepared, |document| {
        let mut changed = false;
        for (provider, words) in [
            ("antigravity", &settings.antigravity_sensitive_words),
            ("devin", &settings.devin_sensitive_words),
        ] {
            let root = document
                .as_mapping()
                .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
            let current_words = nested_yaml_value(root, &["oauth", "providers", provider, "sensitive-words"])
                .or_else(|| nested_yaml_value(root, &[provider, "sensitive-words"]));
            if words.is_empty() && current_words.is_none_or(serde_norway::Value::is_null) {
                continue;
            }
            changed |= set_core_yaml_schema_value(
                document,
                &[provider, "sensitive-words"],
                &["oauth", "providers", provider, "sensitive-words"],
                serde_norway::Value::Sequence(
                    words
                        .iter()
                        .cloned()
                        .map(serde_norway::Value::String)
                        .collect(),
                ),
            )?;
        }
        for (provider, replacements) in [
            ("antigravity", &settings.antigravity_sensitive_words_replace),
            ("devin", &settings.devin_sensitive_words_replace),
        ] {
            let root = document.as_mapping().ok_or("Kernel configuration root must be a YAML mapping")?;
            let current = nested_yaml_value(root, &["oauth", "providers", provider, "sensitive-words-replace"])
                .or_else(|| nested_yaml_value(root, &[provider, "sensitive-words-replace"]));
            if replacements.is_empty() && current.is_none_or(serde_norway::Value::is_null) {
                continue;
            }
            changed |= set_core_yaml_schema_value(
                document,
                &[provider, "sensitive-words-replace"],
                &["oauth", "providers", provider, "sensitive-words-replace"],
                serde_norway::to_value(replacements).map_err(|error| format!("Failed to serialize sensitive-word replacements: {error}"))?,
            )?;
        }
        Ok(changed)
    })?
    .unwrap_or(prepared);
    Ok((updated != content).then_some(updated))
}

pub fn patch_core_sensitive_words_settings(
    settings: &CoreSensitiveWordsSettings,
) -> Result<(), String> {
    patch_installed_core_config_text(
        Some("Kernel configuration has not been generated. Start the CPA kernel first"),
        |content| patch_core_sensitive_words_yaml(content, settings),
    )
}

pub fn patch_core_api_keys(api_keys: &[String]) -> Result<(), String> {
    patch_installed_core_config_text(None, |content| {
        patch_core_api_keys_yaml(content, api_keys).map(Some)
    })
}

pub fn patch_core_management_secret_key(secret_key: &str) -> Result<(), String> {
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    patch_core_management_secret_key_at(&config_path, secret_key)
}

pub fn patch_core_management_secret_key_at(
    config_path: &Path,
    secret_key: &str,
) -> Result<(), String> {
    let secret_key = secret_key.to_string();
    patch_existing_core_config_at(config_path, move |document| {
        let v8 = core_config_uses_v8(document);
        set_core_yaml_path_value(
            document,
            if v8 { &["management", "secret-key"] } else { &["remote-management", "secret-key"] },
            serde_norway::Value::String(secret_key),
        )
    })
}

pub fn patch_core_auth_dir_at(config_path: &Path, auth_dir: &str) -> Result<(), String> {
    patch_existing_core_config_at(config_path, |document| {
        set_core_yaml_auth_dir(document, auth_dir)
    })
}

pub fn set_core_yaml_auth_dir(
    document: &mut serde_norway::Value,
    auth_dir: &str,
) -> Result<bool, String> {
    set_core_yaml_schema_value(
        document,
        &["auth-dir"],
        &["oauth", "auth-dir"],
        serde_norway::Value::String(auth_dir.to_string()),
    )
}

pub fn patch_core_plugins_enabled(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(|document| {
        set_core_yaml_nested_value(
            document,
            "plugins",
            "enabled",
            serde_norway::Value::Bool(enabled),
        )
    })
}

pub fn patch_core_request_log(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(|document| {
        set_core_yaml_schema_value(
            document,
            &["request-log"],
            &["observability", "logs", "request-log"],
            serde_norway::Value::Bool(enabled),
        )
    })
}

pub fn patch_core_logging_settings(settings: &CoreConfigSettings) -> Result<(), String> {
    patch_existing_core_config(|document| apply_core_logging_settings(document, settings))
}

pub fn apply_core_logging_settings(
    document: &mut serde_norway::Value,
    settings: &CoreConfigSettings,
) -> Result<bool, String> {
    let mut changed = false;
    for (key, value) in [
        ("debug", serde_norway::Value::Bool(settings.debug)),
        (
            "commercial-mode",
            serde_norway::Value::Bool(settings.commercial_mode),
        ),
        (
            "logging-to-file",
            serde_norway::Value::Bool(settings.logging_to_file),
        ),
        (
            "logs-max-total-size-mb",
            serde_norway::to_value(settings.logs_max_total_size_mb)
                .map_err(|err| format!("Failed to serialize log size limit: {err}"))?,
        ),
        (
            "error-logs-max-files",
            serde_norway::to_value(settings.error_logs_max_files)
                .map_err(|err| format!("Failed to serialize error log retention count: {err}"))?,
        ),
        (
            "usage-statistics-enabled",
            serde_norway::Value::Bool(settings.usage_statistics_enabled),
        ),
        (
            "redis-usage-queue-retention-seconds",
            serde_norway::to_value(settings.redis_usage_queue_retention_seconds)
                .map_err(|err| format!("Failed to serialize Redis usage queue retention: {err}"))?,
        ),
    ] {
        let path: &[&str] = match key {
            "commercial-mode" => &["server", "commercial-mode"],
            "usage-statistics-enabled" | "redis-usage-queue-retention-seconds" => {
                &["observability", "usage", key]
            }
            _ => &["observability", "logs", key],
        };
        changed |= set_core_yaml_schema_value(document, &[key], path, value)?;
    }
    Ok(changed)
}

pub fn patch_core_routing_strategy(strategy: &str) -> Result<(), String> {
    let strategy = strategy.to_string();
    patch_existing_core_config(move |document| {
        set_core_yaml_nested_value(
            document,
            "routing",
            "strategy",
            serde_norway::Value::String(strategy),
        )
    })
}

pub fn patch_core_proxy_url(proxy_url: &str) -> Result<(), String> {
    let proxy_url = proxy_url.to_string();
    patch_existing_core_config(move |document| {
        let v8 = core_config_uses_v8(document);
        set_core_yaml_path_value(
            document,
            if v8 { &["requests", "proxy-url"] } else { &["proxy-url"] },
            serde_norway::Value::String(proxy_url),
        )
    })
}

pub fn patch_core_session_affinity(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(move |document| {
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity",
            serde_norway::Value::Bool(enabled),
        )
    })
}

pub fn patch_core_session_affinity_ttl(ttl: &str) -> Result<(), String> {
    let ttl = ttl.to_string();
    patch_existing_core_config(move |document| {
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity-ttl",
            serde_norway::Value::String(ttl),
        )
    })
}

pub fn patch_existing_core_config<F>(update: F) -> Result<(), String>
where
    F: FnOnce(&mut serde_norway::Value) -> Result<bool, String>,
{
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    patch_existing_core_config_at(&config_path, update)
}

fn patch_existing_core_config_at<F>(config_path: &Path, update: F) -> Result<(), String>
where
    F: FnOnce(&mut serde_norway::Value) -> Result<bool, String>,
{
    let _config_guard = lock_core_config_file()?;
    let content = match fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Failed to read kernel configuration {}: {error}",
                path_to_string(config_path)
            ));
        }
    };
    let Some(updated) = patch_core_yaml_document(&content, update)? else {
        return Ok(());
    };

    write_core_config_if_changed(config_path, &updated)?;

    Ok(())
}

pub fn patch_core_yaml_document<F>(
    content: &str,
    update: F,
) -> Result<Option<String>, String>
where
    F: FnOnce(&mut serde_norway::Value) -> Result<bool, String>,
{
    let original = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|err| format!("Failed to parse kernel configuration: {err}"))?;
    let mut updated = original.clone();
    if !update(&mut updated)? {
        return Ok(None);
    }
    render_yaml_value_changes(content, &original, &updated).map(Some)
}

pub struct YamlValueChange {
    path: Vec<String>,
    value: serde_norway::Value,
}

type MissingNestedYamlGroup = (Vec<String>, Vec<(String, serde_norway::Value)>);

pub fn render_yaml_value_changes(
    content: &str,
    original: &serde_norway::Value,
    updated: &serde_norway::Value,
) -> Result<String, String> {
    if original == updated {
        return Ok(content.to_string());
    }
    let mut editable_content = normalize_nested_yaml_comment_indentation(content);
    let mut changes = Vec::new();
    collect_yaml_value_changes(original, updated, &mut Vec::new(), &mut changes)?;
    let mut remaining_changes = Vec::new();
    for change in changes {
        let sequence_length_changed = matches!(
            (yaml_value_at_path(original, &change.path), &change.value),
            (
                Some(serde_norway::Value::Sequence(original_values)),
                serde_norway::Value::Sequence(updated_values)
            ) if original_values.len() != updated_values.len()
        );
        if sequence_length_changed {
            editable_content =
                replace_yaml_sequence_value(&editable_content, &change.path, &change.value)?;
        } else {
            remaining_changes.push(change);
        }
    }
    let mut missing_nested_groups: Vec<MissingNestedYamlGroup> = Vec::new();
    let mut yaml_edit_changes = Vec::new();
    for change in remaining_changes {
        if change.path.len() < 2
            || yaml_value_at_path(original, &change.path).is_some()
            || yaml_value_at_path(original, &change.path[..change.path.len() - 1])
                .and_then(serde_norway::Value::as_mapping)
                .is_none()
        {
            yaml_edit_changes.push(change);
            continue;
        }
        let parent_path = change.path[..change.path.len() - 1].to_vec();
        let entry = (
            change.path.last().cloned().unwrap_or_default(),
            change.value,
        );
        if let Some((_, entries)) = missing_nested_groups
            .iter_mut()
            .find(|(existing, _)| existing == &parent_path)
        {
            entries.push(entry);
        } else {
            missing_nested_groups.push((parent_path, vec![entry]));
        }
    }
    for (parent_path, entries) in missing_nested_groups {
        if let Some(updated_content) =
            insert_yaml_mapping_values_at_path(&editable_content, &parent_path, &entries)?
        {
            editable_content = updated_content;
        } else {
            for (key, value) in entries {
                let mut path = parent_path.clone();
                path.push(key);
                yaml_edit_changes.push(YamlValueChange { path, value });
            }
        }
    }
    remaining_changes = yaml_edit_changes;
    let (file, root) = parse_yaml_edit_root(&editable_content)?;
    for change in remaining_changes {
        set_yaml_edit_mapping_path(&root, &change.path, &change.value)?;
    }
    let rendered = file.to_string();
    let validated = serde_norway::from_str::<serde_norway::Value>(&rendered)
        .map_err(|err| format!("Failed to validate updated kernel configuration: {err}"))?;
    if validated != *updated {
        let path = first_yaml_mismatch_path(updated, &validated, &mut Vec::new())
            .unwrap_or_else(|| "<unknown>".to_string());
        return Err(format!(
            "Updated kernel configuration does not match the expected value (path: {path}); write rejected"
        ));
    }
    Ok(rendered)
}

pub fn first_yaml_mismatch_path(
    expected: &serde_norway::Value,
    actual: &serde_norway::Value,
    path: &mut Vec<String>,
) -> Option<String> {
    if expected == actual {
        return None;
    }
    match (expected, actual) {
        (
            serde_norway::Value::Mapping(expected_mapping),
            serde_norway::Value::Mapping(actual_mapping),
        ) => {
            for (key, expected_value) in expected_mapping {
                let key_name = key
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| "<non-string-key>".to_string());
                path.push(key_name);
                let mismatch = actual_mapping
                    .get(key)
                    .and_then(|actual_value| {
                        first_yaml_mismatch_path(expected_value, actual_value, path)
                    })
                    .or_else(|| (!actual_mapping.contains_key(key)).then(|| path.join(".")));
                path.pop();
                if mismatch.is_some() {
                    return mismatch;
                }
            }
            for key in actual_mapping.keys() {
                if !expected_mapping.contains_key(key) {
                    let key = key.as_str().unwrap_or("<non-string-key>");
                    return Some(if path.is_empty() {
                        key.to_string()
                    } else {
                        format!("{}.{}", path.join("."), key)
                    });
                }
            }
            Some(path.join("."))
        }
        (
            serde_norway::Value::Sequence(expected_values),
            serde_norway::Value::Sequence(actual_values),
        ) => {
            for (index, (expected_value, actual_value)) in
                expected_values.iter().zip(actual_values).enumerate()
            {
                path.push(format!("[{index}]"));
                let mismatch = first_yaml_mismatch_path(expected_value, actual_value, path);
                path.pop();
                if mismatch.is_some() {
                    return mismatch;
                }
            }
            Some(format!("{}[length]", path.join(".")))
        }
        _ => Some(path.join(".")),
    }
}

pub fn normalize_nested_yaml_comment_indentation(content: &str) -> String {
    let lines = content.split_inclusive('\n').collect::<Vec<_>>();
    // Precompute next non-blank/non-comment line indent in O(N) backward pass.
    let mut next_indents = vec![None; lines.len()];
    let mut next_indent = None;
    for (index, line) in lines.iter().enumerate().rev() {
        next_indents[index] = next_indent;
        let body = line.trim_end_matches(['\r', '\n']);
        let trimmed = body.trim_start_matches([' ', '\t']);
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            next_indent = Some(body.len().saturating_sub(trimmed.len()));
        }
    }
    let mut normalized = String::with_capacity(content.len());
    let mut min_mapping_key_indent: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        let ending = &line[body.len()..];
        let trimmed = body.trim_start_matches([' ', '\t']);
        let current_indent = body.len().saturating_sub(trimmed.len());
        if !trimmed.starts_with('#') {
            if !trimmed.is_empty() && trimmed.ends_with(':') {
                min_mapping_key_indent = Some(
                    min_mapping_key_indent.map_or(current_indent, |min| min.min(current_indent)),
                );
            }
            normalized.push_str(line);
            continue;
        }
        if let Some(target_indent) = next_indents[index] {
            if current_indent < target_indent
                && min_mapping_key_indent.is_some_and(|min| min < target_indent)
            {
                for _ in 0..target_indent {
                    normalized.push(' ');
                }
                normalized.push_str(trimmed);
                normalized.push_str(ending);
                continue;
            }
        }
        normalized.push_str(line);
    }
    normalized
}

pub fn collect_yaml_value_changes(
    original: &serde_norway::Value,
    updated: &serde_norway::Value,
    path: &mut Vec<String>,
    changes: &mut Vec<YamlValueChange>,
) -> Result<(), String> {
    if original == updated {
        return Ok(());
    }
    // A replacement map is one setting: render it atomically so removing or
    // renaming a target does not leave stale rules in the configuration.
    if matches!(path.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["antigravity" | "devin", "sensitive-words-replace"]
        | ["oauth", "providers", "antigravity" | "devin", "sensitive-words-replace"]
    ) {
        changes.push(YamlValueChange { path: path.clone(), value: updated.clone() });
        return Ok(());
    }
    match (original, updated) {
        (
            serde_norway::Value::Mapping(original_mapping),
            serde_norway::Value::Mapping(updated_mapping),
        ) => {
            for key in original_mapping.keys() {
                if !updated_mapping.contains_key(key) {
                    return Err("The current kernel configuration update does not support deleting arbitrary YAML fields".to_string());
                }
            }
            for (key, updated_value) in updated_mapping {
                let key = key
                    .as_str()
                    .ok_or_else(|| "Kernel configuration mapping keys must be strings".to_string())?;
                path.push(key.to_string());
                if let Some(original_value) = original_mapping.get(key) {
                    collect_yaml_value_changes(original_value, updated_value, path, changes)?;
                } else {
                    changes.push(YamlValueChange {
                        path: path.clone(),
                        value: updated_value.clone(),
                    });
                }
                path.pop();
            }
            Ok(())
        }
        _ if path.is_empty() => Err("Kernel configuration root must remain a YAML mapping".to_string()),
        _ => {
            changes.push(YamlValueChange {
                path: path.clone(),
                value: updated.clone(),
            });
            Ok(())
        }
    }
}

pub fn yaml_value_at_path<'a>(
    root: &'a serde_norway::Value,
    path: &[String],
) -> Option<&'a serde_norway::Value> {
    path.iter().try_fold(root, |current, key| {
        current.as_mapping()?.get(key.as_str())
    })
}

pub fn insert_yaml_mapping_values_at_path(
    content: &str,
    parent_path: &[String],
    entries: &[(String, serde_norway::Value)],
) -> Result<Option<String>, String> {
    let (_file, root) = parse_yaml_edit_root(content)?;
    let node = yaml_edit_node_at_path(&root, parent_path);
    if let Some(mapping) = node.as_ref().and_then(|node| node.as_mapping())
        .filter(|mapping| mapping.is_flow_style())
    {
        let range = mapping.byte_range();
        let start = range.start as usize;
        let opening = content[start..range.end as usize].find('{')
            .ok_or_else(|| "Flow mapping has no opening brace".to_string())?;
        let insertion_point = start + opening + 1;
        let fields = entries.iter().map(|(key, value)| {
            serde_json::to_string(value)
                .map(|value| format!("{}: {value}", render_yaml_mapping_key(key)))
                .map_err(|error| format!("Failed to serialize kernel configuration value: {error}"))
        }).collect::<Result<Vec<_>, _>>()?.join(", ");
        let separator = if mapping.is_empty() { " " } else { ", " };
        return Ok(Some(format!(
            "{} {fields}{separator}{}",
            &content[..insertion_point],
            &content[insertion_point..]
        )));
    }
    let mut offset = 0;
    let mut parent_end = None;
    let mut parent_indent = 0;
    let mut child_indent = None;
    let mut mapping_stack: Vec<(usize, String)> = Vec::new();
    for line in content.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let trimmed = body.trim_start_matches([' ', '\t']);
        let indent = body.len().saturating_sub(trimmed.len());
        if parent_end.is_none() {
            if let Some(key) = yaml_block_mapping_key(trimmed) {
                while mapping_stack
                    .last()
                    .is_some_and(|(ancestor_indent, _)| *ancestor_indent >= indent)
                {
                    mapping_stack.pop();
                }
                mapping_stack.push((indent, key));
                if mapping_stack.len() == parent_path.len()
                    && mapping_stack
                        .iter()
                        .zip(parent_path)
                        .all(|((_, actual), expected)| actual == expected)
                {
                    parent_end = Some(offset + line.len());
                    parent_indent = indent;
                }
            }
        } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if indent <= parent_indent {
                break;
            }
            child_indent.get_or_insert(indent);
        }
        offset += line.len();
    }
    let Some(parent_end) = parent_end else {
        return Ok(None);
    };
    let newline = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let indent = " ".repeat(child_indent.unwrap_or(parent_indent + 2));
    let mut insertion = String::new();
    for (key, value) in entries {
        let value = serde_json::to_string(value)
            .map_err(|error| format!("Failed to serialize kernel configuration value: {error}"))?;
        insertion.push_str(&indent);
        insertion.push_str(&render_yaml_mapping_key(key));
        insertion.push_str(": ");
        insertion.push_str(&value);
        insertion.push_str(newline);
    }
    let mut updated = String::with_capacity(content.len() + insertion.len());
    updated.push_str(&content[..parent_end]);
    updated.push_str(&insertion);
    updated.push_str(&content[parent_end..]);
    Ok(Some(updated))
}

pub fn yaml_block_mapping_key(line: &str) -> Option<String> {
    let header = line
        .split_once('#')
        .map(|(value, _)| value)
        .unwrap_or(line)
        .trim_end();
    let key = header.strip_suffix(':')?.trim_end();
    if key.is_empty() {
        return None;
    }
    if key.starts_with('"') && key.ends_with('"') {
        return serde_json::from_str(key).ok();
    }
    if key.starts_with('\'') && key.ends_with('\'') {
        return Some(key[1..key.len() - 1].replace("''", "'"));
    }
    Some(key.to_string())
}

pub fn render_yaml_mapping_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| key.to_string())
    }
}

pub fn replace_yaml_sequence_value(
    content: &str,
    path: &[String],
    value: &serde_norway::Value,
) -> Result<String, String> {
    let (_file, root) = parse_yaml_edit_root(content)?;
    let node = yaml_edit_node_at_path(&root, path)
        .ok_or_else(|| format!("Kernel configuration sequence {} not found", path.join(".")))?;
    let sequence = node
        .as_sequence()
        .ok_or_else(|| format!("Kernel configuration field {} must be a YAML sequence", path.join(".")))?;
    let range = sequence.byte_range();
    let start = range.start as usize;
    let end = range.end as usize;
    let line_start = content[..start]
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let prefix = &content[line_start..start];
    let original = &content[start..end];
    let trimmed_end = original.trim_end_matches(char::is_whitespace).len();
    let trailing = &original[trimmed_end..];

    let serialized = if prefix.trim().is_empty() {
        let serialized = serde_norway::to_string(value)
            .map_err(|err| format!("Failed to serialize kernel configuration sequence: {err}"))?;
        let serialized = serialized.trim_end_matches(['\r', '\n']);
        let mut indented = String::with_capacity(serialized.len() + prefix.len() * 2);
        for (index, line) in serialized.split('\n').enumerate() {
            if index > 0 {
                indented.push('\n');
                indented.push_str(prefix);
            }
            indented.push_str(line);
        }
        indented
    } else {
        serde_json::to_string(value).map_err(|err| format!("Failed to serialize kernel configuration sequence: {err}"))?
    };

    Ok(format!(
        "{}{}{}{}",
        &content[..start],
        serialized,
        trailing,
        &content[end..]
    ))
}

pub fn yaml_edit_node_at_path(
    mapping: &yaml_edit::Mapping,
    path: &[String],
) -> Option<yaml_edit::YamlNode> {
    let (key, remaining) = path.split_first()?;
    let node = mapping.get(key.as_str())?;
    if remaining.is_empty() {
        return Some(node);
    }
    let child = node.as_mapping()?;
    yaml_edit_node_at_path(child, remaining)
}

pub fn set_yaml_edit_mapping_path(
    mapping: &yaml_edit::Mapping,
    path: &[String],
    value: &serde_norway::Value,
) -> Result<(), String> {
    let Some((key, remaining)) = path.split_first() else {
        return Err("Kernel configuration update path cannot be empty".to_string());
    };
    if remaining.is_empty() {
        return set_yaml_edit_mapping_value(mapping, key, value);
    }
    if let Some(child) = mapping.get(key.as_str()) {
        let child = child
            .as_mapping()
            .ok_or_else(|| format!("Kernel configuration section {key} must be a YAML mapping"))?;
        return set_yaml_edit_mapping_path(child, remaining, value);
    }
    let nested_value = nested_yaml_value_for_path(remaining, value.clone());
    set_yaml_edit_mapping_value(mapping, key, &nested_value)
}

pub fn set_yaml_edit_mapping_value(
    mapping: &yaml_edit::Mapping,
    key: &str,
    value: &serde_norway::Value,
) -> Result<(), String> {
    match value {
        serde_norway::Value::String(value) => {
            mapping.set(key, value.as_str());
            return Ok(());
        }
        serde_norway::Value::Bool(value) => {
            mapping.set(key, *value);
            return Ok(());
        }
        serde_norway::Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                mapping.set(key, value);
                return Ok(());
            }
            if let Some(value) = value.as_u64() {
                mapping.set(key, value);
                return Ok(());
            }
            if let Some(value) = value.as_f64() {
                mapping.set(key, value);
                return Ok(());
            }
        }
        _ => {}
    }
    if let serde_norway::Value::Sequence(values) = value {
        if let Some(node) = mapping.get(key) {
            if let Some(sequence) = node.as_sequence() {
                if sequence.len() != values.len() {
                    return Err(format!("Length change in kernel configuration sequence {key} was not preprocessed"));
                }
                for (index, value) in values.iter().enumerate() {
                    let value = yaml_edit_node_from_value(value)?;
                    if !sequence.set(index, value) {
                        return Err(format!("Failed to update kernel configuration sequence {key}[{index}]"));
                    }
                }
                return Ok(());
            }
        }
    }
    match yaml_edit_node_from_value(value)? {
        yaml_edit::YamlNode::Scalar(node) => mapping.set(key, node),
        yaml_edit::YamlNode::Sequence(node) => mapping.set(key, node),
        yaml_edit::YamlNode::Mapping(node) => mapping.set(key, node),
        yaml_edit::YamlNode::Alias(node) => mapping.set(key, node),
        yaml_edit::YamlNode::TaggedNode(node) => mapping.set(key, node),
    }
    Ok(())
}

pub fn nested_yaml_value_for_path(
    path: &[String],
    value: serde_norway::Value,
) -> serde_norway::Value {
    path.iter().rev().fold(value, |nested, key| {
        let mut mapping = serde_norway::Mapping::new();
        mapping.insert(yaml_key(key), nested);
        serde_norway::Value::Mapping(mapping)
    })
}

pub fn yaml_edit_node_from_value(
    value: &serde_norway::Value,
) -> Result<yaml_edit::YamlNode, String> {
    const WRAPPER_KEY: &str = "__cpa_gui_value__";
    let value =
        serde_json::to_string(value).map_err(|err| format!("Failed to serialize kernel configuration value: {err}"))?;
    let serialized = format!("{WRAPPER_KEY}: {value}\n");
    let file = serialized
        .parse::<yaml_edit::YamlFile>()
        .map_err(|err| format!("Failed to parse kernel configuration value: {err}"))?;
    file.document()
        .and_then(|document| document.get(WRAPPER_KEY))
        .ok_or_else(|| "Unable to construct kernel configuration value".to_string())
}

pub fn set_core_yaml_nested_value(
    document: &mut serde_norway::Value,
    section: &str,
    key: &str,
    value: serde_norway::Value,
) -> Result<bool, String> {
    set_core_yaml_path_value(document, &[section, key], value)
}

pub fn core_config_uses_v8(document: &serde_norway::Value) -> bool {
    let Some(root) = document.as_mapping() else {
        return false;
    };
    if yaml_mapping_value(root, "config-version")
        .and_then(serde_norway::Value::as_u64)
        .is_some_and(|version| version >= 8)
    {
        return true;
    }
    [
        "server", "management", "access", "credentials", "requests", "oauth",
        "multimedia", "observability",
    ]
    .iter()
    .any(|section| yaml_mapping_value(root, section).is_some_and(serde_norway::Value::is_mapping))
        || ["retry", "cooldown"].iter().any(|section| {
            nested_yaml_value(root, &["routing", section])
                .is_some_and(serde_norway::Value::is_mapping)
        })
        || yaml_mapping_value(root, "api-keys").is_some_and(serde_norway::Value::is_mapping)
}

/// Removes one top-level section from the kernel configuration text while
/// keeping every other line and comment untouched. Used for sections that no
/// longer belong in the kernel configuration, which the general value walker
/// refuses to delete.
pub fn remove_core_yaml_section(content: &str, section: &str) -> Result<Option<String>, String> {
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let Some(first) = lines.iter().position(|line| is_root_yaml_section(line, section)) else {
        return Ok(None);
    };
    let mut last = first + 1;
    for (index, line) in lines.iter().enumerate().skip(first + 1) {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.trim().is_empty() {
            continue;
        }
        // The section owns every following line indented deeper than its key.
        if body.len() == body.trim_start().len() {
            break;
        }
        last = index + 1;
    }
    let start: usize = lines[..first].iter().map(|line| line.len()).sum();
    let end: usize = lines[..last].iter().map(|line| line.len()).sum();
    let mut updated = String::with_capacity(content.len());
    updated.push_str(&content[..start]);
    updated.push_str(&content[end..]);

    let original = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|err| format!("Failed to parse kernel configuration: {err}"))?;
    let mut expected = original.clone();
    if let Some(mapping) = expected.as_mapping_mut() {
        mapping.remove(section);
    }
    let actual = serde_norway::from_str::<serde_norway::Value>(&updated)
        .map_err(|err| format!("Failed to validate updated kernel configuration: {err}"))?;
    if actual != expected {
        return Err(format!(
            "Removing kernel configuration section {section} would change other settings; write rejected"
        ));
    }
    Ok(Some(updated))
}

fn is_root_yaml_section(line: &str, section: &str) -> bool {
    let body = line.trim_end_matches(['\r', '\n']);
    let Some(rest) = body.strip_prefix(section) else {
        return false;
    };
    // A top-level key starts at column zero and is followed by ": " or ":<end>".
    body.len() == body.trim_start().len()
        && (rest.starts_with(": ") || rest == ":" || rest.starts_with(":\t"))
}

pub fn core_config_declares_v8(document: &serde_norway::Value) -> bool {
    document
        .as_mapping()
        .and_then(|root| yaml_mapping_value(root, "config-version"))
        .and_then(serde_norway::Value::as_u64)
        .is_some_and(|version| version >= 8)
}

pub fn set_core_yaml_path_value(
    document: &mut serde_norway::Value,
    path: &[&str],
    value: serde_norway::Value,
) -> Result<bool, String> {
    let Some((key, parents)) = path.split_last() else {
        return Err("Kernel configuration path cannot be empty".to_string());
    };
    let mut mapping = document
        .as_mapping_mut()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    for section in parents {
        let parent = mapping
            .entry(yaml_key(section))
            .or_insert_with(|| serde_norway::Value::Mapping(serde_norway::Mapping::new()));
        if parent.is_null() {
            *parent = serde_norway::Value::Mapping(serde_norway::Mapping::new());
        }
        mapping = parent
            .as_mapping_mut()
            .ok_or_else(|| format!("Kernel configuration section {section} must be a YAML mapping"))?;
    }
    let key = yaml_key(key);
    if mapping.get(&key) == Some(&value) {
        return Ok(false);
    }
    mapping.insert(key, value);
    Ok(true)
}

pub fn migrate_legacy_core_config_to_v8(
    template: &str,
    legacy: &str,
) -> Result<String, String> {
    let template_document = serde_norway::from_str::<serde_norway::Value>(template)
        .map_err(|error| format!("Failed to parse new kernel configuration template: {error}"))?;
    if !core_config_uses_v8(&template_document) {
        return Err("New kernel configuration template is not v8".to_string());
    }
    let legacy_document = serde_norway::from_str::<serde_norway::Value>(legacy)
        .map_err(|error| format!("Failed to parse existing kernel configuration: {error}"))?;
    if core_config_declares_v8(&legacy_document) {
        return Ok(legacy.to_string());
    }
    let legacy_root = legacy_document
        .as_mapping()
        .ok_or_else(|| "Existing kernel configuration root must be a YAML mapping".to_string())?;
    let mut migrated = template_document.clone();
    // Start from the new template so newly introduced defaults remain available,
    // then overlay the complete legacy document. The explicit lifts below only
    // move fields whose spelling changed between schemas; all other user-owned
    // sections must survive the upgrade as-is.
    merge_yaml_values(&mut migrated, legacy_document.clone());
    if let Some(version) = yaml_mapping_value(
        template_document
            .as_mapping()
            .ok_or_else(|| "New kernel configuration template root must be a YAML mapping".to_string())?,
        "config-version",
    ).cloned() {
        set_core_yaml_path_value(&mut migrated, &["config-version"], version)?;
    } else {
        set_core_yaml_path_value(&mut migrated, &["config-version"], serde_norway::Value::Number(8.into()))?;
    }
    lift_legacy_core_config_fields(
        &mut migrated,
        legacy_root,
        template_document
            .as_mapping()
            .ok_or_else(|| "New kernel configuration template root must be a YAML mapping".to_string())?,
    )?;
    render_yaml_value_changes(template, &template_document, &migrated)
}

fn lift_legacy_core_config_fields(
    document: &mut serde_norway::Value,
    legacy: &serde_norway::Mapping,
    template: &serde_norway::Mapping,
) -> Result<(), String> {
    let copy = |document: &mut serde_norway::Value, legacy_path: &[&str], v8_path: &[&str]| -> Result<(), String> {
        // Read the remaining source: narrower moves may already have consumed
        // children which now belong elsewhere in the v8 layout.
        let Some(value) = document.as_mapping().and_then(|root| nested_yaml_value(root, legacy_path)).cloned() else {
            return Ok(());
        };
        lift_legacy_config_value(document, legacy, v8_path, value)?;
        if nested_yaml_value(template, legacy_path).is_none() {
            remove_core_yaml_path_value(document, legacy_path);
        }
        Ok(())
    };
    for (legacy_path, v8_path) in [
        (&["host"][..], &["server", "host"][..]),
        (&["port"], &["server", "port"]),
        (&["tls"], &["server", "tls"]),
        (&["commercial-mode"], &["server", "commercial-mode"]),
        (&["auth-dir"], &["oauth", "auth-dir"]),
        (&["debug"], &["observability", "logs", "debug"]),
        (&["logging-to-file"], &["observability", "logs", "logging-to-file"]),
        (&["logs-max-total-size-mb"], &["observability", "logs", "logs-max-total-size-mb"]),
        (&["error-logs-max-files"], &["observability", "logs", "error-logs-max-files"]),
        (&["request-log"], &["observability", "logs", "request-log"]),
        (&["usage-statistics-enabled"], &["observability", "usage", "usage-statistics-enabled"]),
        (&["redis-usage-queue-retention-seconds"], &["observability", "usage", "redis-usage-queue-retention-seconds"]),
        (&["proxy-url"], &["requests", "proxy-url"]),
        (&["disable-cooling"], &["routing", "cooldown", "disable-cooling"]),
        (&["request-retry"], &["routing", "retry", "request-retry"]),
        (&["max-retry-credentials"], &["routing", "retry", "max-retry-credentials"]),
        (&["max-retry-interval"], &["routing", "retry", "max-retry-interval"]),
        (&["streaming", "bootstrap-retries"], &["requests", "streaming", "bootstrap-retries"]),
        (&["remote-management", "secret-key"], &["management", "secret-key"]),
        (&["oauth-model-alias"], &["oauth", "model-alias"]),
        (&["payload"], &["requests", "payload"]),
    ] {
        copy(document, legacy_path, v8_path)?;
    }
    if let Some(keys) = yaml_mapping_value(legacy, "api-keys").filter(|value| value.is_sequence()).cloned() {
        if nested_yaml_value(legacy, &["access", "api-keys"]).is_none() {
            set_core_yaml_path_value(document, &["access", "api-keys"], keys)?;
        }
        if let Some(template_upstreams) = yaml_mapping_value(template, "api-keys")
            .filter(|value| value.is_mapping())
            .cloned()
        {
            // A v8 template may already contain the upstream credential map at
            // the root. The legacy client-key sequence must not replace it.
            set_core_yaml_path_value(document, &["api-keys"], template_upstreams)?;
        } else {
            remove_core_yaml_path_value(document, &["api-keys"]);
        }
    }
    for (legacy_name, provider) in V8_PROVIDER_FAMILIES {
        let Some(records) = yaml_mapping_value(legacy, legacy_name) else {
            continue;
        };
        if nested_yaml_value(legacy, &["api-keys", provider]).is_none() {
            let grouped = group_legacy_provider_records(provider, records)?;
            set_core_yaml_path_value(document, &["api-keys", provider], grouped)?;
        }
        if yaml_mapping_value(template, legacy_name).is_none() {
            remove_core_yaml_path_value(document, &[legacy_name]);
        }
    }
    for (legacy_path, v8_path) in legacy_extended_config_paths() {
        copy(document, &legacy_path, &v8_path)?;
    }
    Ok(())
}

// Structs have independent leaf settings. User-owned maps (aliases, payload
// params, headers, etc.) instead retain the canonical value as a whole.
fn lift_legacy_config_value(
    document: &mut serde_norway::Value,
    original: &serde_norway::Mapping,
    path: &[&str],
    value: serde_norway::Value,
) -> Result<(), String> {
    // Explicit canonical null/scalar parents must not be recreated by a
    // narrower legacy spelling such as claude-header-defaults.
    if (1..path.len()).any(|length| {
        nested_yaml_value(original, &path[..length]).is_some_and(|value| !value.is_mapping())
    }) {
        return Ok(());
    }
    let is_struct = matches!(path,
        ["server", "tls"] | ["server", "discovery"]
        | ["server", "discovery", "interfaces"] | ["management"]
        | ["credentials", "concurrency"] | ["credentials", "in-flight"]
        | ["requests", "streaming"] | ["observability", "pprof"]
        | ["oauth", "providers", "codex"] | ["oauth", "providers", "claude"]
        | ["oauth", "providers", "antigravity"] | ["oauth", "providers", "devin"]
        | ["oauth", "providers", "xai"]
        | ["oauth", "providers", "codex", "live-media-relay"]
        | ["oauth", "providers", "codex", "header-defaults"]
        | ["oauth", "providers", "claude", "header-defaults"]
        | ["oauth", "providers", "claude", "claude-code"]
        | ["oauth", "providers", "antigravity", "connection-pool"]
    );
    let canonical = nested_yaml_value(original, path);
    if is_struct && value.is_mapping() && canonical.is_none_or(serde_norway::Value::is_mapping) {
        for (key, child) in value.as_mapping().unwrap() {
            let key = key.as_str().ok_or("Configuration field must be a string")?;
            let mut child_path = path.to_vec();
            child_path.push(key);
            lift_legacy_config_value(document, original, &child_path, child.clone())?;
        }
    } else if canonical.is_none() {
        set_core_yaml_path_value(document, path, value)?;
    }
    Ok(())
}

fn remove_core_yaml_path_value(document: &mut serde_norway::Value, path: &[&str]) -> bool {
    let Some((key, parents)) = path.split_last() else {
        return false;
    };
    let Some(mut mapping) = document.as_mapping_mut() else {
        return false;
    };
    for section in parents {
        let Some(parent) = mapping.get_mut(*section) else {
            return false;
        };
        let Some(parent) = parent.as_mapping_mut() else {
            return false;
        };
        mapping = parent;
    }
    mapping.remove(*key).is_some()
}

pub fn set_core_yaml_schema_value(
    document: &mut serde_norway::Value,
    legacy_path: &[&str],
    v8_path: &[&str],
    value: serde_norway::Value,
) -> Result<bool, String> {
    let root = document.as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let v8 = core_config_uses_v8(document) || nested_yaml_value(root, v8_path).is_some();
    let has_legacy = nested_yaml_value(root, legacy_path).is_some();
    let mut changed = set_core_yaml_path_value(
        document,
        if v8 { v8_path } else { legacy_path },
        value.clone(),
    )?;
    if v8 && has_legacy {
        changed |= set_core_yaml_path_value(document, legacy_path, value)?;
    }
    Ok(changed)
}

pub fn patch_core_api_keys_yaml(
    content: &str,
    api_keys: &[String],
) -> Result<String, String> {
    let parsed = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|err| format!("Failed to parse kernel configuration: {err}"))?;
    let root = parsed
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    if core_config_uses_v8(&parsed) {
        return patch_core_yaml_document(content, |document| {
            set_core_yaml_path_value(
                document,
                &["access", "api-keys"],
                serde_norway::Value::Sequence(
                    api_keys.iter().cloned().map(serde_norway::Value::String).collect(),
                ),
            )
        })
        .map(|updated| updated.unwrap_or_else(|| content.to_string()));
    }
    let has_legacy_api_keys = nested_yaml_value(
        root,
        &["auth", "providers", "config-api-key", "api-key-entries"],
    )
    .is_some()
        || nested_yaml_value(root, &["auth", "providers", "config-api-key", "api-keys"]).is_some();
    let content = if has_legacy_api_keys {
        let file = content
            .parse::<yaml_edit::YamlFile>()
            .map_err(|err| format!("Failed to parse kernel configuration: {err}"))?;
        let document = file
            .document()
            .ok_or_else(|| "Kernel configuration has no YAML document".to_string())?;
        clear_legacy_api_key_paths(&document);
        file.to_string()
    } else {
        content.to_string()
    };
    let block = render_core_api_keys_yaml(api_keys)?;
    let updated = replace_top_level_yaml_block(&content, "api-keys", &block);
    serde_norway::from_str::<serde_norway::Value>(&updated)
        .map_err(|err| format!("Failed to validate updated kernel configuration: {err}"))?;
    Ok(updated)
}

pub fn render_core_api_keys_yaml(api_keys: &[String]) -> Result<String, String> {
    if api_keys.is_empty() {
        return Ok(String::new());
    }

    let sequence = serde_norway::Value::Sequence(
        api_keys
            .iter()
            .cloned()
            .map(serde_norway::Value::String)
            .collect(),
    );
    let serialized = serde_norway::to_string(&sequence)
        .map_err(|err| format!("Failed to generate kernel authentication key configuration: {err}"))?;
    let mut block = String::from("api-keys:\n");
    for line in serialized.lines() {
        block.push_str("  ");
        block.push_str(line);
        block.push('\n');
    }
    Ok(block)
}

pub fn replace_top_level_yaml_block(content: &str, key: &str, block: &str) -> String {
    let lines = yaml_line_ranges(content);
    let key_prefix = format!("{key}:");

    if let Some((line_index, (start, end))) =
        lines.iter().copied().enumerate().find(|(_, range)| {
            let line = yaml_line_content(content, *range);
            !line.chars().next().is_some_and(char::is_whitespace) && line.starts_with(&key_prefix)
        })
    {
        let line = yaml_line_content(content, (start, end));
        let value = line[key_prefix.len()..].trim();
        let mut replace_end = end;
        if value.is_empty() || value.starts_with('#') {
            for (next_start, next_end) in lines.iter().copied().skip(line_index + 1) {
                let next = yaml_line_content(content, (next_start, next_end));
                if next.chars().next().is_some_and(char::is_whitespace)
                    || is_indentationless_yaml_sequence_item(next)
                {
                    replace_end = next_end;
                } else {
                    break;
                }
            }
        }
        return replace_yaml_range(content, start, replace_end, block);
    }

    let insertion = lines
        .iter()
        .copied()
        .find(|range| yaml_line_content(content, *range).trim() == "# API keys for authentication")
        .map(|(_, end)| end)
        .or_else(|| {
            lines
                .iter()
                .copied()
                .find(|range| {
                    let line = yaml_line_content(content, *range);
                    !line.chars().next().is_some_and(char::is_whitespace)
                        && line.starts_with("auth-dir:")
                })
                .map(|(_, end)| end)
        })
        .unwrap_or(0);
    replace_yaml_range(content, insertion, insertion, block)
}

pub fn is_indentationless_yaml_sequence_item(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('-') else {
        return false;
    };
    rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace)
}

pub fn yaml_line_ranges(content: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (index, character) in content.char_indices() {
        if character == '\n' {
            ranges.push((start, index + 1));
            start = index + 1;
        }
    }
    if start < content.len() {
        ranges.push((start, content.len()));
    }
    ranges
}

pub fn yaml_line_content(content: &str, (start, end): (usize, usize)) -> &str {
    content[start..end].trim_end_matches(['\r', '\n'])
}

pub fn replace_yaml_range(content: &str, start: usize, end: usize, block: &str) -> String {
    let mut result = String::with_capacity(content.len() + block.len());
    result.push_str(&content[..start]);
    if !block.is_empty() {
        result.push_str(block);
        if !block.ends_with('\n') && (end < content.len() || content.ends_with('\n')) {
            result.push('\n');
        }
    }
    result.push_str(&content[end..]);
    result
}

pub fn clear_legacy_api_key_paths(document: &yaml_edit::Document) {
    use yaml_edit::path::YamlPath;

    let _ = document.try_remove_path("auth.providers.config-api-key.api-key-entries");
    let _ = document.try_remove_path("auth.providers.config-api-key.api-keys");
}

#[cfg(test)]
pub fn set_yaml_edit_nested_value(
    document: &yaml_edit::Document,
    section: &str,
    key: &str,
    value: impl yaml_edit::AsYaml,
) -> bool {
    if let Some(node) = document.get(section) {
        if let Some(mapping) = node.as_mapping() {
            mapping.set(key, value);
            return true;
        }
    }
    false
}

pub fn read_core_config_document() -> Result<(PathBuf, serde_norway::Value), String> {
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    read_core_config_document_at(&config_path)
}

pub fn read_core_config_document_at(
    config_path: &Path,
) -> Result<(PathBuf, serde_norway::Value), String> {
    if !config_path.is_file() {
        return Err("Kernel configuration has not been generated. Start the CPA kernel first".to_string());
    }

    let content = fs::read_to_string(config_path)
        .map_err(|err| format!("Failed to read kernel configuration {}: {err}", path_to_string(config_path)))?;
    let document = serde_norway::from_str(&content)
        .map_err(|err| format!("Failed to parse kernel configuration: {err}"))?;
    Ok((config_path.to_path_buf(), document))
}

pub fn core_config_settings_from_value(
    document: &serde_norway::Value,
) -> Result<CoreConfigSettings, String> {
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let v8_or_legacy = |v8: &[&str], legacy: &[&str]| {
        nested_yaml_value(root, v8).or_else(|| nested_yaml_value(root, legacy))
    };
    let parse_str = |val: Option<&serde_norway::Value>, name: &str, default: &str| {
        val.map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{name} must be a string")))
            .transpose()
            .map(|o| o.unwrap_or_else(|| default.to_string()))
    };
    let parse_bool = |val: Option<&serde_norway::Value>, name: &str, default: bool| {
        val.map(|v| v.as_bool().ok_or_else(|| format!("{name} must be a boolean")))
            .transpose()
            .map(|o| o.unwrap_or(default))
    };
    let parse_u32 = |val: Option<&serde_norway::Value>, name: &str, default: u32| {
        val.map(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("{name} must be a non-negative integer"))
        })
        .transpose()
        .map(|o| o.unwrap_or(default))
    };
    let parse_i64 = |val: Option<&serde_norway::Value>, name: &str, default: i64| {
        val.map(|v| v.as_i64().ok_or_else(|| format!("{name} must be an integer")))
            .transpose()
            .map(|o| o.unwrap_or(default))
    };

    let host = parse_str(v8_or_legacy(&["server", "host"], &["host"]), "host", "")?;
    let port = v8_or_legacy(&["server", "port"], &["port"])
        .map(|v| {
            v.as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&n| n != 0)
                .ok_or_else(|| "port must be an integer between 1 and 65535".to_string())
        })
        .transpose()?
        .unwrap_or(8317);
    let auth_dir_val = v8_or_legacy(&["oauth", "auth-dir"], &["auth-dir"]);
    let auth_dir_configured = auth_dir_val.is_some();
    let auth_dir = parse_str(auth_dir_val, "auth-dir", "~/.cli-proxy-api")?;
    let debug = parse_bool(v8_or_legacy(&["observability", "logs", "debug"], &["debug"]), "debug", false)?;
    let commercial_mode = parse_bool(v8_or_legacy(&["server", "commercial-mode"], &["commercial-mode"]), "commercial-mode", false)?;
    let logging_to_file = parse_bool(v8_or_legacy(&["observability", "logs", "logging-to-file"], &["logging-to-file"]), "logging-to-file", false)?;
    let logs_max_total_size_mb = parse_u32(v8_or_legacy(&["observability", "logs", "logs-max-total-size-mb"], &["logs-max-total-size-mb"]), "logs-max-total-size-mb", DEFAULT_LOGS_MAX_TOTAL_SIZE_MB)?;
    let error_logs_max_files = parse_u32(v8_or_legacy(&["observability", "logs", "error-logs-max-files"], &["error-logs-max-files"]), "error-logs-max-files", DEFAULT_ERROR_LOGS_MAX_FILES)?;
    let usage_statistics_enabled = parse_bool(v8_or_legacy(&["observability", "usage", "usage-statistics-enabled"], &["usage-statistics-enabled"]), "usage-statistics-enabled", false)?;
    let redis_retention = parse_u32(
        v8_or_legacy(&["observability", "usage", "redis-usage-queue-retention-seconds"], &["redis-usage-queue-retention-seconds"]),
        "redis-usage-queue-retention-seconds",
        DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS,
    )?;
    let redis_usage_queue_retention_seconds = if redis_retention == 0 {
        DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS
    } else {
        redis_retention.min(3600)
    };
    let request_log = parse_bool(v8_or_legacy(&["observability", "logs", "request-log"], &["request-log"]), "request-log", false)?;
    let declared_api_keys = extract_core_api_keys(root)?;
    let api_keys: Vec<String> = declared_api_keys
        .iter()
        .filter(|api_key| !is_example_core_api_key(api_key))
        .cloned()
        .collect();
    let api_keys_configured =
        !api_keys.is_empty() || (declared_api_keys.is_empty() && core_api_keys_declared(root));
    let management_secret_key = extract_core_management_secret_key(root)?;
    let plugins_enabled = parse_bool(nested_yaml_value(root, &["plugins", "enabled"]), "plugins.enabled", true)?;
    let routing_strategy = parse_str(nested_yaml_value(root, &["routing", "strategy"]), "routing.strategy", "round-robin")?;
    let proxy_url = parse_str(v8_or_legacy(&["requests", "proxy-url"], &["proxy-url"]), "proxy-url", "")?;
    let routing_session_affinity = parse_bool(
        nested_yaml_value(root, &["routing", "session-affinity"])
            .or_else(|| nested_yaml_value(root, &["routing", "sessionAffinity"])),
        "routing.session-affinity",
        false,
    )?;
    let routing_session_affinity_ttl = parse_str(
        nested_yaml_value(root, &["routing", "session-affinity-ttl"])
            .or_else(|| nested_yaml_value(root, &["routing", "sessionAffinityTTL"])),
        "routing.session-affinity-ttl",
        "",
    )?;
    let disable_cooling = parse_bool(v8_or_legacy(&["routing", "cooldown", "disable-cooling"], &["disable-cooling"]), "disable-cooling", DEFAULT_DISABLE_COOLING)?;
    let request_retry = parse_u32(v8_or_legacy(&["routing", "retry", "request-retry"], &["request-retry"]), "request-retry", 0)?;
    let max_retry_credentials = parse_u32(v8_or_legacy(&["routing", "retry", "max-retry-credentials"], &["max-retry-credentials"]), "max-retry-credentials", DEFAULT_MAX_RETRY_CREDENTIALS)?;
    let max_retry_interval = parse_i64(v8_or_legacy(&["routing", "retry", "max-retry-interval"], &["max-retry-interval"]), "max-retry-interval", 0)?;
    let transient_error_cooldown_seconds = parse_i64(
        v8_or_legacy(&["routing", "cooldown", "transient-error-cooldown-seconds"], &["transient-error-cooldown-seconds"]),
        "transient-error-cooldown-seconds",
        DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS,
    )?;
    let streaming_bootstrap_retries = parse_u32(
        v8_or_legacy(&["requests", "streaming", "bootstrap-retries"], &["streaming", "bootstrap-retries"]),
        "streaming.bootstrap-retries",
        DEFAULT_STREAMING_BOOTSTRAP_RETRIES,
    )?;

    Ok(CoreConfigSettings {
        host,
        port,
        auth_dir,
        api_keys,
        auth_dir_configured,
        api_keys_configured,
        management_secret_configured: management_secret_key.as_deref().is_some_and(|v| !v.is_empty()),
        debug,
        commercial_mode,
        logging_to_file,
        logs_max_total_size_mb,
        error_logs_max_files,
        usage_statistics_enabled,
        redis_usage_queue_retention_seconds,
        request_log,
        plugins_enabled,
        routing_strategy,
        proxy_url,
        routing_session_affinity,
        routing_session_affinity_ttl,
        disable_cooling,
        request_retry,
        max_retry_credentials,
        max_retry_interval,
        transient_error_cooldown_seconds,
        streaming_bootstrap_retries,
        management_secret_key,
    })
}

fn core_api_keys_declared(root: &serde_norway::Mapping) -> bool {
    if nested_yaml_value(root, &["access", "api-keys"]).is_some() {
        return true;
    }
    if let Some(value) = yaml_mapping_value(root, "api-keys") {
        return !value.is_mapping();
    }
    nested_yaml_value(root, &["auth", "providers", "config-api-key"])
        .and_then(serde_norway::Value::as_mapping)
        .is_some_and(|legacy| {
            yaml_mapping_value(legacy, "api-key-entries").is_some()
                || yaml_mapping_value(legacy, "api-keys").is_some()
        })
}

pub fn extract_core_api_keys(root: &serde_norway::Mapping) -> Result<Vec<String>, String> {
    if let Some(value) = nested_yaml_value(root, &["access", "api-keys"]) {
        return extract_api_key_sequence(value, "access.api-keys");
    }
    if let Some(value) = yaml_mapping_value(root, "api-keys") {
        if value.is_mapping() {
            return Ok(Vec::new());
        }
        return extract_api_key_sequence(value, "api-keys");
    }

    let legacy = nested_yaml_value(root, &["auth", "providers", "config-api-key"])
        .and_then(serde_norway::Value::as_mapping);
    let Some(legacy) = legacy else {
        return Ok(Vec::new());
    };
    let value = yaml_mapping_value(legacy, "api-key-entries")
        .or_else(|| yaml_mapping_value(legacy, "api-keys"));
    value
        .map(|value| extract_api_key_sequence(value, "auth.providers.config-api-key"))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub fn extract_api_key_sequence(
    value: &serde_norway::Value,
    field_name: &str,
) -> Result<Vec<String>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }

    let sequence = value
        .as_sequence()
        .ok_or_else(|| format!("{field_name} must be an array"))?;
    sequence
        .iter()
        .filter_map(extract_api_key_value)
        .collect::<Result<Vec<_>, _>>()
}

pub fn extract_api_key_value(value: &serde_norway::Value) -> Option<Result<String, String>> {
    if let Some(value) = value.as_str() {
        let value = value.trim();
        return (!value.is_empty()).then(|| Ok(value.to_string()));
    }

    let mapping = value.as_mapping()?;
    for key in ["api-key", "apiKey", "key", "Key"] {
        if let Some(value) = yaml_mapping_value(mapping, key).and_then(serde_norway::Value::as_str)
        {
            let value = value.trim();
            if !value.is_empty() {
                return Some(Ok(value.to_string()));
            }
        }
    }

    Some(Err(
        "Authentication key entry must be a string or a mapping containing a key field".to_string()
    ))
}

pub fn extract_core_management_secret_key(
    root: &serde_norway::Mapping,
) -> Result<Option<String>, String> {
    let Some(value) = nested_yaml_value(root, &["management", "secret-key"])
        .or_else(|| nested_yaml_value(root, &["remote-management", "secret-key"])) else {
        return Ok(None);
    };
    let value = value
        .as_str()
        .ok_or_else(|| "remote-management.secret-key must be a string".to_string())?
        .trim()
        .to_string();
    Ok(Some(value))
}

#[cfg(test)]
pub fn set_core_api_keys(
    document: &mut serde_norway::Value,
    api_keys: Vec<String>,
) -> Result<(), String> {
    let root = document
        .as_mapping_mut()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    root.insert(
        yaml_key("api-keys"),
        serde_norway::Value::Sequence(
            api_keys
                .into_iter()
                .map(serde_norway::Value::String)
                .collect(),
        ),
    );
    remove_legacy_api_keys(root);
    Ok(())
}

#[cfg(test)]
pub fn remove_legacy_api_keys(root: &mut serde_norway::Mapping) {
    let Some(auth) =
        yaml_mapping_value_mut(root, "auth").and_then(serde_norway::Value::as_mapping_mut)
    else {
        return;
    };
    let Some(providers) =
        yaml_mapping_value_mut(auth, "providers").and_then(serde_norway::Value::as_mapping_mut)
    else {
        return;
    };
    let Some(provider) = yaml_mapping_value_mut(providers, "config-api-key")
        .and_then(serde_norway::Value::as_mapping_mut)
    else {
        return;
    };
    provider.remove("api-key-entries");
    provider.remove("api-keys");
}

#[cfg(test)]
pub fn set_nested_yaml_value<T>(
    document: &mut serde_norway::Value,
    path: &[&str],
    value: T,
) -> Result<(), String>
where
    T: Into<serde_norway::Value>,
{
    if path.len() != 2 {
        return Err("Invalid kernel configuration path".to_string());
    }

    let root = document
        .as_mapping_mut()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let section = root
        .entry(yaml_key(path[0]))
        .or_insert_with(|| serde_norway::Value::Mapping(serde_norway::Mapping::new()));
    let section = section
        .as_mapping_mut()
        .ok_or_else(|| format!("{} must be a YAML mapping", path[0]))?;
    section.insert(yaml_key(path[1]), value.into());
    Ok(())
}

pub fn nested_yaml_value<'a>(
    root: &'a serde_norway::Mapping,
    path: &[&str],
) -> Option<&'a serde_norway::Value> {
    let (first, rest) = path.split_first()?;
    let mut value = yaml_mapping_value(root, first)?;
    for key in rest {
        value = yaml_mapping_value(value.as_mapping()?, key)?;
    }
    Some(value)
}

pub fn yaml_mapping_value<'a>(
    mapping: &'a serde_norway::Mapping,
    key: &str,
) -> Option<&'a serde_norway::Value> {
    mapping.get(key)
}

pub fn yaml_mapping_value_mut<'a>(
    mapping: &'a mut serde_norway::Mapping,
    key: &str,
) -> Option<&'a mut serde_norway::Value> {
    mapping.get_mut(key)
}

pub fn yaml_key(key: &str) -> serde_norway::Value {
    serde_norway::Value::String(key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_yaml_value_changes_preserves_root_sections_after_plain_scalar_apostrophe() {
        let input = r#"plugins:
    configs:
        p:
            store:
                description: OpenCode Zen's free models.
server:
    port: 1
upstream:
    codex:
        x: false
"#;
        let original = serde_norway::from_str::<serde_norway::Value>(input).unwrap();
        let mut updated = original.clone();
        set_core_yaml_path_value(
            &mut updated,
            &["upstream", "codex", "x"],
            serde_norway::Value::Bool(true),
        )
        .unwrap();

        let rendered = render_yaml_value_changes(input, &original, &updated)
            .unwrap_or_else(|error| panic!("update after plain scalar apostrophe failed: {error}"));

        assert_eq!(
            rendered.lines().filter(|line| *line == "upstream:").count(),
            1
        );
        let parsed = serde_norway::from_str::<serde_norway::Value>(&rendered).unwrap();
        assert_eq!(parsed, updated);
    }

    #[test]
    fn bench_core_config_meta_cache_speedup() {
        let dir = unique_test_temp_path("bench-core-config-meta");
        fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.yaml");
        let mut yaml = String::from(
            "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\n  tls:\n    enable: true\n    cert: /tmp/cert.pem\n    key: /tmp/key.pem\nmanagement:\n  secret-key: test-secret\naccess:\n  api-keys:\n    - sk-test-key-1\n    - sk-test-key-2\noauth:\n  auth-dir: ../oauth\n  providers:\n    antigravity:\n      sensitive-words:\n        - secret-alpha\n        - secret-beta\n      sensitive-words-replace:\n        foo: bar\n        baz: qux\n      sensitive-patterns-replace:\n        - pattern: 'token-[0-9]+'\n          replacement: '[REDACTED]'\nrouting:\n  strategy: round-robin\n  session-affinity: true\n  session-affinity-ttl: 30m\n  retry:\n    request-retry: 3\n    max-retry-credentials: 2\n    max-retry-interval: 30\n  cooldown:\n    disable-cooling: false\n    transient-error-cooldown-seconds: 10\napi-keys:\n  openai-compatibility:\n",
        );
        for i in 0..30 {
            yaml.push_str(&format!(
                "    - name: provider-{i}\n      base-url: https://api{i}.example.com/v1\n      keys:\n        - api-key: sk-key-{i}\n      models:\n        - name: model-{i}-a\n          alias: alias-{i}-a\n        - name: model-{i}-b\n"
            ));
        }
        fs::write(&config_path, &yaml).unwrap();

        const ITERS: usize = 300;
        let uncached_start = Instant::now();
        for _ in 0..ITERS {
            let (_, doc) = read_core_config_document_at(&config_path).unwrap();
            let tls = core_tls_settings_from_value(&doc).unwrap();
            assert!(tls.enabled);
        }
        let uncached = uncached_start.elapsed();

        // Warm cache once, then benchmark cache hits.
        let _ = read_core_config_meta_at(&config_path).unwrap();
        let cached_start = Instant::now();
        for _ in 0..ITERS {
            let meta = read_core_config_meta_at(&config_path).unwrap();
            assert!(meta.tls.enabled);
        }
        let cached = cached_start.elapsed();
        let speedup = uncached.as_secs_f64() / cached.as_secs_f64().max(1e-9);
        eprintln!(
            "[bench] CoreConfigMeta ({ITERS} lookups): uncached={uncached:?}, cached={cached:?}, speedup={speedup:.1}x"
        );
        assert!(
            speedup > 10.0,
            "Expected CoreConfigMeta cache >10x speedup, got {speedup:.1}x (uncached={uncached:?}, cached={cached:?})"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
