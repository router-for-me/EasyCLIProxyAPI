use super::*;
use serde_norway::{Mapping, Value};
use std::sync::{Arc, RwLock};

const ROOT_MAPPING_ERR: &str = "Kernel configuration root must be a YAML mapping";

fn parse_yaml(content: &str, ctx: &str) -> Result<Value, String> {
    serde_norway::from_str(content).map_err(|e| format!("{ctx}: {e}"))
}

fn root_mapping<'a>(doc: &'a Value, err: &str) -> Result<&'a Mapping, String> {
    doc.as_mapping().ok_or_else(|| err.to_string())
}

fn read_text(path: &Path, label: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("Failed to read {label} {}: {e}", path_to_string(path)))
}

pub fn merge_core_config_for_start(install_dir: &Path, gui_config: &GuiConfigFile) -> Result<PathBuf, String> {
    let _config_guard = lock_core_config_file()?;
    let config_path = install_dir.join(CORE_CONFIG_FILE);
    let example_path = install_dir.join(CORE_EXAMPLE_CONFIG_FILE);
    if !example_path.is_file() {
        return Err(format!("Kernel configuration template not found: {}", path_to_string(&example_path)));
    }
    let template = read_text(&example_path, "kernel configuration template")?;
    let current = config_path.is_file().then(|| read_text(&config_path, "existing kernel configuration")).transpose()?;
    let merged = merge_core_config_yaml(&template, current.as_deref(), gui_config)
        .map_err(|error| format!("{CORE_CONFIG_FILE}: {error}"))?;
    let merged = patch_core_yaml_document(&merged, |doc| {
        crate::reverse_proxy::prepare_core_start(doc, gui_config.reverse_proxy.as_ref())
    })?
    .unwrap_or(merged);
    write_core_config_if_changed(&config_path, &merged)?;
    Ok(config_path)
}

/// Native key types have no `disabled` field; OpenAI-compatible providers do.
/// Drop the illegal field and preserve disabled state via `excluded-models: ["*"]`.
pub fn sanitize_unsupported_provider_disabled_yaml(content: &str) -> Result<String, String> {
    let original = parse_yaml(content, "Failed to parse kernel configuration")?;
    let mut updated = original.clone();
    if !sanitize_unsupported_provider_disabled(&mut updated) {
        return Ok(content.to_string());
    }
    render_yaml_value_changes_with_deletions(content, &original, &updated)
}

fn sanitize_unsupported_provider_disabled(document: &mut Value) -> bool {
    let Some(keys) = document.as_mapping_mut().and_then(|r| r.get_mut("api-keys")).and_then(Value::as_mapping_mut) else {
        return false;
    };
    let mut changed = false;
    for (name, groups) in keys.iter_mut() {
        if name.as_str() == Some("openai-compatibility") { continue; }
        let Some(groups) = groups.as_sequence_mut() else { continue; };
        for group in groups {
            changed |= strip_disabled_field(group);
            if let Some(entries) = group.as_mapping_mut().and_then(|g| g.get_mut("keys")).and_then(Value::as_sequence_mut) {
                for entry in entries {
                    changed |= strip_disabled_field(entry);
                }
            }
        }
    }
    changed
}

fn strip_disabled_field(value: &mut Value) -> bool {
    let Some(mapping) = value.as_mapping_mut() else { return false; };
    let Some(disabled) = mapping.remove("disabled") else { return false; };
    if disabled.as_bool() == Some(true) {
        let excluded = mapping.entry(yaml_key("excluded-models")).or_insert_with(|| Value::Sequence(Vec::new()));
        match excluded {
            Value::Sequence(models) => {
                if !models.iter().any(|m| m.as_str().is_some_and(|s| s.trim() == "*")) {
                    models.push(Value::String("*".to_string()));
                }
            }
            _ => *excluded = Value::Sequence(vec![Value::String("*".to_string())]),
        }
    }
    true
}

fn collect_removed_yaml_paths(before: &Value, after: &Value, path: &mut Vec<String>, removed: &mut Vec<Vec<String>>) {
    let (Some(before), Some(after)) = (before.as_mapping(), after.as_mapping()) else { return; };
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
    let Some((key, rest)) = path.split_first() else { return; };
    if rest.is_empty() {
        mapping.remove(key.as_str());
    } else if let Some(child) = mapping.get(key.as_str()).and_then(|n| n.as_mapping().cloned()) {
        remove_yaml_edit_path(&child, rest);
    }
}

pub(crate) fn render_yaml_value_changes_with_deletions(
    content: &str,
    original: &Value,
    updated: &Value,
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
    let before = parse_yaml(&prepared, "Failed to parse repaired kernel configuration")?;
    render_yaml_value_changes(&prepared, &before, updated)
}

fn patch_installed_core_config_text(
    missing_error: Option<&str>,
    patch: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    let _config_guard = lock_core_config_file()?;
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    if !config_path.is_file() {
        return missing_error.map_or(Ok(()), |msg| Err(msg.to_string()));
    }
    let content = read_text(&config_path, "kernel configuration")?;
    if let Some(updated) = patch(&content)? {
        write_core_config_if_changed(&config_path, &updated)?;
    }
    Ok(())
}

pub fn patch_core_network_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_network_yaml(c, config))
}
pub fn patch_core_network_routing_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_network_routing_yaml(c, config))
}
pub fn patch_core_network_endpoint_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_network_endpoint_yaml(c, config))
}
pub fn patch_core_retry_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_retry_yaml(c, config))
}
pub fn patch_core_session_routing_settings(config: &GuiConfigFile) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_session_routing_yaml(c, config))
}

pub fn lock_core_config_file() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    CORE_CONFIG_FILE_LOCK.lock().map_err(|_| "Kernel configuration file lock is poisoned".to_string())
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
        let mtime_nanos = metadata.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos());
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
    pub(crate) usage_retention_configured: bool,
    pub antigravity_prompt_rules: Result<CoreAntigravityPromptRules, String>,
}

impl CoreConfigMeta {
    fn from_document(document: &Value) -> Self {
        let tls_result = core_tls_settings_from_value(document);
        let tls = tls_result.clone().unwrap_or_else(|_| CoreTlsSettings { enabled: false, cert: String::new(), key: String::new() });
        let settings = core_config_settings_from_value(document);
        let (host, port) = settings.as_ref().map_or_else(|_| ("127.0.0.1".to_string(), 8317), |s| (s.host.clone(), s.port));
        let antigravity_prompt_rules = core_antigravity_prompt_rules_from_value(document);
        let usage_retention_configured = document.as_mapping().and_then(usage_retention_value).is_some();
        Self { host, port, tls, tls_result, settings, usage_retention_configured, antigravity_prompt_rules }
    }
}

static CORE_CONFIG_META_CACHE: LazyLock<RwLock<Option<(CoreConfigFileStamp, Arc<CoreConfigMeta>)>>> =
    LazyLock::new(|| RwLock::new(None));

fn cached_meta_if_fresh(config_path: &Path, metadata: &fs::Metadata) -> Option<Arc<CoreConfigMeta>> {
    let stamp = CoreConfigFileStamp::from_metadata(config_path, metadata);
    let guard = CORE_CONFIG_META_CACHE.read().ok()?;
    let (cached_stamp, meta) = guard.as_ref()?;
    (*cached_stamp == stamp).then(|| Arc::clone(meta))
}

const CLIENT_KEY_PATHS: &[&[&str]] = &[
    &["access", "api-keys"],
    &["api-keys"],
    &["auth", "providers", "config-api-key", "api-key-entries"],
    &["auth", "providers", "config-api-key", "api-keys"],
];
const KEY_FIELDS: &[&str] = &["api-key", "apiKey", "key", "Key"];

fn client_key_list(root: &Mapping) -> Option<(&'static [&'static str], &Value)> {
    CLIENT_KEY_PATHS.iter().find_map(|&path| {
        let value = nested_yaml_value(root, path)?;
        // The top-level map holds upstream credentials, not client keys.
        (!(path.len() == 1 && value.is_mapping())).then_some((path, value))
    })
}

// A typed string read preserves scalar spelling and follows YAML aliases.
// Only revisit the client key path when implicit typing could change a key.
pub(crate) fn parse_settings_document(content: &str) -> Result<Value, String> {
    use serde::de::DeserializeSeed;
    let mut doc = parse_yaml(content, "Failed to parse kernel configuration")?;
    if let Some((path, Value::Sequence(keys))) = doc.as_mapping().and_then(client_key_list) {
        let typed = |v: &Value| matches!(v, Value::Number(_) | Value::Bool(_));
        if keys.iter().any(|v| typed(v) || KEY_FIELDS.iter().any(|k| v.get(*k).is_some_and(typed))) {
            ClientKeyReader(&mut doc, path).deserialize(serde_norway::Deserializer::from_str(content))
                .map_err(|e| format!("Failed to read client keys: {e}"))?;
        }
    }
    Ok(doc)
}

struct ClientKeyReader<'a>(&'a mut Value, &'static [&'static str]);

impl<'de> serde::de::DeserializeSeed<'de> for ClientKeyReader<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        match self.0 {
            Value::Mapping(_) => d.deserialize_map(self),
            Value::Sequence(_) if self.1.is_empty() => d.deserialize_seq(self),
            Value::Number(_) | Value::Bool(_) => {
                *self.0 = Value::String(String::deserialize(d)?);
                Ok(())
            }
            _ => serde::de::IgnoredAny::deserialize(d).map(|_| ()),
        }
    }
}

impl<'de> serde::de::Visitor<'de> for ClientKeyReader<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("client key list or mapping")
    }

    fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        while let Some(key) = map.next_key::<Value>()? {
            let path = match self.1.split_first() {
                Some((&name, rest)) if key.as_str() == Some(name) => rest,
                None if key.as_str().is_some_and(|k| KEY_FIELDS.contains(&k)) => &[],
                _ => { map.next_value::<serde::de::IgnoredAny>()?; continue; }
            };
            map.next_value_seed(ClientKeyReader(&mut self.0[&key], path))?;
        }
        Ok(())
    }

    fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        if let Value::Sequence(keys) = self.0 {
            for key in keys {
                seq.next_element_seed(ClientKeyReader(key, &[]))?;
            }
        }
        Ok(())
    }
}

// Managed YAML must carry a concrete value: an omitted field falls back to the
// running kernel's own default, which can differ from the saved GUI preference.
pub(crate) fn restore_usage_retention(content: &str, saved: u32) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |doc| {
        let root = root_mapping(doc, ROOT_MAPPING_ERR)?;
        if usage_retention_value(root).is_some() { return Ok(false); }
        set_core_yaml_schema_value(doc, &["redis-usage-queue-retention-seconds"],
            &["observability", "usage", "redis-usage-queue-retention-seconds"], Value::from(saved))
    })
}

pub fn reload_core_config_at(path: &Path, gui: &GuiConfigFile) -> Result<CoreConfigSettings, String> {
    restore_managed_settings(path, gui, true)
}

fn restore_managed_settings(path: &Path, gui: &GuiConfigFile, restore_keys: bool) -> Result<CoreConfigSettings, String> {
    let _guard = lock_core_config_file()?;
    let content = read_text(path, "kernel configuration")?;
    let document = parse_settings_document(&content)?;
    let settings = core_config_settings_from_value(&document)?;
    let mut updated = if restore_keys && !settings.api_keys_configured && !gui.api_keys.is_empty() {
        patch_core_api_keys_yaml(&content, &gui_api_key_values(&gui.api_keys))?
    } else if restore_keys && client_keys_need_conversion(&document) && settings.api_keys_configured {
        patch_core_api_keys_yaml(&content, &settings.api_keys)?
    } else {
        content.clone()
    };
    if let Some(patched) = restore_usage_retention(&updated, gui.redis_usage_queue_retention_seconds)? {
        updated = patched;
    }
    if updated == content { return Ok(settings); }
    if read_text(path, "kernel configuration")? != content {
        return Err("Kernel configuration changed while restoring managed settings".into());
    }
    write_core_config_if_changed(path, &updated)?;
    core_config_settings_from_value(&parse_settings_document(&updated)?)
}

// A running kernel reads client key strings, not historical provider records.
pub(crate) fn client_keys_need_conversion(document: &Value) -> bool {
    document.as_mapping().and_then(client_key_list).is_some_and(|(path, value)| {
        path.starts_with(&["auth", "providers"])
            || value.as_sequence().is_some_and(|items| items.iter().any(Value::is_mapping))
    })
}

pub(crate) fn update_core_config_meta_cache(path: &Path, content: &str) {
    let (Ok(metadata), Ok(document)) = (fs::metadata(path), parse_settings_document(content)) else {
        invalidate_core_config_meta_cache_if_matches(path);
        return;
    };
    let stamp = CoreConfigFileStamp::from_metadata(path, &metadata);
    let meta = Arc::new(CoreConfigMeta::from_document(&document));
    if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
        *guard = Some((stamp, meta));
    }
}

pub(crate) fn invalidate_core_config_meta_cache_if_matches(path: &Path) {
    if CORE_CONFIG_META_CACHE.read().ok().is_some_and(|g| g.as_ref().is_none_or(|(s, _)| s.path != path)) {
        return;
    }
    if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
        if guard.as_ref().is_some_and(|(s, _)| s.path == path) {
            *guard = None;
        }
    }
}

pub fn read_core_config_meta_at(config_path: &Path) -> Result<Arc<CoreConfigMeta>, String> {
    if let Ok(metadata) = fs::metadata(config_path) {
        if metadata.is_file() {
            if let Some(meta) = cached_meta_if_fresh(config_path, &metadata) {
                return Ok(meta);
            }
        }
    }
    let _config_guard = lock_core_config_file()?;
    let metadata = fs::metadata(config_path).ok();
    let document = parse_settings_document(&read_text(config_path, "kernel configuration")?)?;
    let meta = Arc::new(CoreConfigMeta::from_document(&document));
    if let Some(metadata) = metadata.filter(fs::Metadata::is_file) {
        let stamp = CoreConfigFileStamp::from_metadata(config_path, &metadata);
        if let Ok(mut guard) = CORE_CONFIG_META_CACHE.write() {
            *guard = Some((stamp, Arc::clone(&meta)));
        }
    }
    Ok(meta)
}

pub fn cached_core_config_meta() -> Result<Arc<CoreConfigMeta>, String> {
    read_core_config_meta_at(&core_install_dir()?.join(CORE_CONFIG_FILE))
}

pub fn read_installed_core_config_settings() -> Result<CoreConfigSettings, String> {
    cached_core_config_meta()?.settings.clone()
}

pub fn read_core_config_settings_at(config_path: &Path) -> Result<CoreConfigSettings, String> {
    read_core_config_meta_at(config_path)?.settings.clone()
}

pub fn current_core_config_settings(gui_config_state: &GuiConfigState) -> Result<CoreConfigSettings, String> {
    current_core_config_settings_at(&core_base_dir()?, &core_install_dir()?.join(CORE_CONFIG_FILE), gui_config_state)
}

pub fn current_core_config_settings_at(
    base_dir: &Path,
    config_path: &Path,
    gui_config_state: &GuiConfigState,
) -> Result<CoreConfigSettings, String> {
    if config_path.is_file() {
        if let Err(error) = sync_newer_gui_config_to_core_at(base_dir, config_path, gui_config_state) {
            eprintln!("Failed to sync newer GUI configuration before reading kernel settings: {error}");
        }
        let meta = read_core_config_meta_at(config_path)?;
        if meta.usage_retention_configured { return meta.settings.clone(); }
        restore_managed_settings(config_path, &gui_config_state.snapshot()?, false)
    } else {
        Ok(CoreConfigSettings::from(&gui_config_state.snapshot()?))
    }
}

pub fn current_core_tls_settings() -> Result<CoreTlsSettings, String> {
    let config_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    match fs::metadata(&config_path) {
        Ok(metadata) if metadata.is_file() => {
            let meta = match cached_meta_if_fresh(&config_path, &metadata) {
                Some(meta) => meta,
                None => read_core_config_meta_at(&config_path)?,
            };
            meta.tls_result.clone()
        }
        _ => Ok(CoreTlsSettings { enabled: false, cert: String::new(), key: String::new() }),
    }
}

pub fn core_tls_settings_from_value(document: &Value) -> Result<CoreTlsSettings, String> {
    let root = root_mapping(document, "Core configuration must be a YAML mapping")?;
    let field = |key: &str| nested_yaml_value(root, &["server", "tls", key]).or_else(|| nested_yaml_value(root, &["tls", key]));
    let enabled = field("enable")
        .map(|v| v.as_bool().ok_or_else(|| "tls.enable must be a boolean".to_string()))
        .transpose()?
        .unwrap_or(false);
    let str_field = |key: &str| {
        field(key)
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("tls.{key} must be a string")))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    Ok(CoreTlsSettings { enabled, cert: str_field("cert")?, key: str_field("key")? })
}

pub fn patch_core_tls_settings_yaml(content: &str, settings: &CoreTlsSettings) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let root = root_mapping(document, ROOT_MAPPING_ERR)?;
        let v8 = core_config_uses_v8(document) || nested_yaml_value(root, &["server", "tls"]).is_some();
        let has_legacy = yaml_mapping_value(root, "tls").is_some_and(Value::is_mapping);
        let mut changed = false;
        for (key, value) in [
            ("enable", Value::Bool(settings.enabled)),
            ("cert", Value::String(settings.cert.clone())),
            ("key", Value::String(settings.key.clone())),
        ] {
            let path: &[&str] = if v8 { &["server", "tls", key] } else { &["tls", key] };
            changed |= set_core_yaml_path_value(document, path, value.clone())?;
            if v8 && has_legacy {
                changed |= set_core_yaml_path_value(document, &["tls", key], value)?;
            }
        }
        Ok(changed)
    })
}

pub(crate) fn parse_yaml_edit_root(content: &str) -> Result<(yaml_edit::YamlFile, yaml_edit::Mapping), String> {
    let file = content.parse::<yaml_edit::YamlFile>().map_err(|e| format!("Failed to parse editable kernel configuration: {e}"))?;
    let document = file.document().ok_or_else(|| "Kernel configuration has no YAML document".to_string())?;
    let root = document.as_mapping().ok_or_else(|| ROOT_MAPPING_ERR.to_string())?;
    Ok((file, root))
}

pub fn patch_core_tls_settings(settings: &CoreTlsSettings) -> Result<(), String> {
    patch_installed_core_config_text(Some("Core configuration has not been generated yet"), |c| patch_core_tls_settings_yaml(c, settings))
}

pub fn normalize_core_sensitive_words_settings(settings: CoreSensitiveWordsSettings) -> CoreSensitiveWordsSettings {
    let normalize = |words: Vec<String>| words.into_iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
    let normalize_map = |replacements: std::collections::BTreeMap<String, String>| {
        let mut out = std::collections::BTreeMap::new();
        for (target, replacement) in replacements {
            let trimmed = target.trim();
            if trimmed.is_empty() || (out.contains_key(trimmed) && target != trimmed) { continue; }
            // Replacement whitespace and empty strings are meaningful to the core.
            out.insert(trimmed.to_string(), replacement);
        }
        out
    };
    CoreSensitiveWordsSettings {
        antigravity_sensitive_words: normalize(settings.antigravity_sensitive_words),
        devin_sensitive_words: normalize(settings.devin_sensitive_words),
        antigravity_sensitive_words_replace: normalize_map(settings.antigravity_sensitive_words_replace),
        devin_sensitive_words_replace: normalize_map(settings.devin_sensitive_words_replace),
        ..settings
    }
}

struct ProviderPromptRules {
    words: Vec<String>,
    replacements: std::collections::BTreeMap<String, String>,
    patterns: Vec<SensitivePatternRule>,
}

fn provider_prompt_rules(document: &Value, provider: &str) -> Result<ProviderPromptRules, String> {
    let root = root_mapping(document, ROOT_MAPPING_ERR)?;
    let current = nested_yaml_value(root, &["oauth", "providers", provider]);
    let legacy = yaml_mapping_value(root, provider);
    for section in [current, legacy].into_iter().flatten() {
        if !section.is_null() && !section.is_mapping() { return Err(format!("{provider} must be a YAML mapping")); }
    }
    let field = |key: &str| {
        nested_yaml_value(root, &["oauth", "providers", provider, key])
            .or_else(|| nested_yaml_value(root, &[provider, key])).filter(|v| !v.is_null())
    };
    let mut words = Vec::new();
    if let Some(value) = field("sensitive-words") {
        let invalid = || format!("{provider}.sensitive-words must be a list of strings");
        for word in value.as_sequence().ok_or_else(invalid)? {
            words.push(word.as_str().ok_or_else(invalid)?.to_string());
        }
    }
    let mut replacements = std::collections::BTreeMap::new();
    if let Some(value) = field("sensitive-words-replace") {
        let invalid = || format!("{provider}.sensitive-words-replace must be a mapping of strings to strings");
        for (key, replacement) in value.as_mapping().ok_or_else(invalid)? {
            replacements.insert(key.as_str().ok_or_else(invalid)?.into(), replacement.as_str().ok_or_else(invalid)?.into());
        }
    }
    let mut patterns = Vec::new();
    if let Some(value) = field("sensitive-patterns-replace") {
        let rules = value.as_sequence().ok_or_else(|| format!("{provider}.sensitive-patterns-replace must be a list"))?;
        for (i, rule) in rules.iter().enumerate() {
            let invalid = || format!("{provider}.sensitive-patterns-replace rule {} requires pattern and replacement strings", i + 1);
            let map = rule.as_mapping().ok_or_else(invalid)?;
            let pattern = yaml_mapping_value(map, "pattern").and_then(Value::as_str).ok_or_else(invalid)?;
            let replacement = yaml_mapping_value(map, "replacement").map(|v| v.as_str().ok_or_else(invalid)).transpose()?.unwrap_or("");
            patterns.push(SensitivePatternRule { pattern: pattern.into(), replacement: replacement.into() });
        }
    }
    Ok(ProviderPromptRules { words, replacements, patterns })
}

pub fn core_sensitive_words_settings_from_value(document: &Value) -> Result<CoreSensitiveWordsSettings, String> {
    let antigravity = provider_prompt_rules(document, "antigravity")?;
    let devin = provider_prompt_rules(document, "devin")?;
    Ok(CoreSensitiveWordsSettings {
        antigravity_sensitive_words: antigravity.words,
        devin_sensitive_words: devin.words,
        antigravity_sensitive_words_replace: antigravity.replacements,
        devin_sensitive_words_replace: devin.replacements,
        antigravity_sensitive_patterns_replace: antigravity.patterns,
        devin_sensitive_patterns_replace: devin.patterns,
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

pub fn core_antigravity_prompt_rules_from_value(document: &Value) -> Result<CoreAntigravityPromptRules, String> {
    let settings = provider_prompt_rules(document, "antigravity")?;
    let mut patterns = Vec::new();
    for rule in settings.patterns {
        if rule.pattern.trim().is_empty() { return Err("Each antigravity sensitive pattern rule needs a pattern".into()); }
        patterns.push((rule.pattern, rule.replacement));
    }
    Ok(CoreAntigravityPromptRules {
        sensitive_words: settings.words,
        replacements: settings.replacements,
        patterns,
    })
}

pub fn patch_core_sensitive_words_yaml(content: &str, settings: &CoreSensitiveWordsSettings) -> Result<Option<String>, String> {
    let original = parse_yaml(content, "Failed to parse kernel configuration")?;
    let root = root_mapping(&original, ROOT_MAPPING_ERR)?;
    let mut prepared = content.to_string();
    for (provider, words) in [("antigravity", &settings.antigravity_sensitive_words), ("devin", &settings.devin_sensitive_words)] {
        if words.is_empty() { continue; }
        let Some(section) = yaml_mapping_value(root, provider) else { continue; };
        let needs_norm = section.is_null()
            || section.as_mapping().and_then(|m| yaml_mapping_value(m, "sensitive-words")).is_some_and(Value::is_null);
        if !needs_norm { continue; }
        let mut map = if section.is_null() { Mapping::new() } else { section.as_mapping().ok_or_else(|| format!("{provider} must be a YAML mapping"))?.clone() };
        map.insert(yaml_key("sensitive-words"), serde_norway::to_value(words).map_err(|e| format!("Failed to serialize sensitive words: {e}"))?);
        let mut replacement = Mapping::new();
        replacement.insert(yaml_key(provider), Value::Mapping(map));
        let block = serde_norway::to_string(&replacement).map_err(|e| format!("Failed to serialize kernel configuration section: {e}"))?;
        prepared = replace_top_level_yaml_block(&prepared, provider, &block);
    }
    let updated = patch_core_yaml_document(&prepared, |document| {
        let mut changed = false;
        let mut apply = |provider: &str, key: &str, is_empty: bool, val: Value| -> Result<(), String> {
            let root = root_mapping(document, ROOT_MAPPING_ERR)?;
            let current = nested_yaml_value(root, &["oauth", "providers", provider, key])
                .or_else(|| nested_yaml_value(root, &[provider, key]));
            if is_empty && current.is_none_or(Value::is_null) {
                return Ok(());
            }
            changed |= set_core_yaml_schema_value(document, &[provider, key], &["oauth", "providers", provider, key], val)?;
            Ok(())
        };
        for (provider, words) in [("antigravity", &settings.antigravity_sensitive_words), ("devin", &settings.devin_sensitive_words)] {
            apply(provider, "sensitive-words", words.is_empty(), Value::Sequence(words.iter().cloned().map(Value::String).collect()))?;
        }
        for (provider, reps) in [("antigravity", &settings.antigravity_sensitive_words_replace), ("devin", &settings.devin_sensitive_words_replace)] {
            let val = serde_norway::to_value(reps).map_err(|e| format!("Failed to serialize sensitive-word replacements: {e}"))?;
            apply(provider, "sensitive-words-replace", reps.is_empty(), val)?;
        }
        for (provider, rules) in [("antigravity", &settings.antigravity_sensitive_patterns_replace), ("devin", &settings.devin_sensitive_patterns_replace)] {
            // Preserve comments, omitted replacements and extra fields in untouched rules.
            if provider_prompt_rules(&original, provider)?.patterns == *rules { continue; }
            if rules.iter().any(|rule| rule.pattern.trim().is_empty()) {
                return Err(format!("{provider}.sensitive-patterns-replace requires a non-empty pattern"));
            }
            let val = serde_norway::to_value(rules).map_err(|e| format!("Failed to serialize sensitive patterns: {e}"))?;
            apply(provider, "sensitive-patterns-replace", rules.is_empty(), val)?;
        }
        Ok(changed)
    })?
    .unwrap_or(prepared);
    Ok((updated != content).then_some(updated))
}

fn merge_sensitive_settings(
    draft: &mut CoreSensitiveWordsSettings, expected: &CoreSensitiveWordsSettings, live: CoreSensitiveWordsSettings,
) -> Result<(), String> {
    fn merge<T: PartialEq>(draft: &mut T, original: &T, current: T) -> Result<(), String> {
        if draft == original { *draft = current; }
        else if original != &current && draft != &current { return Err("Sensitive settings changed. Refresh before saving.".into()); }
        Ok(())
    }
    merge(&mut draft.antigravity_sensitive_words, &expected.antigravity_sensitive_words, live.antigravity_sensitive_words)?;
    merge(&mut draft.devin_sensitive_words, &expected.devin_sensitive_words, live.devin_sensitive_words)?;
    merge(&mut draft.antigravity_sensitive_words_replace, &expected.antigravity_sensitive_words_replace, live.antigravity_sensitive_words_replace)?;
    merge(&mut draft.devin_sensitive_words_replace, &expected.devin_sensitive_words_replace, live.devin_sensitive_words_replace)?;
    merge(&mut draft.antigravity_sensitive_patterns_replace, &expected.antigravity_sensitive_patterns_replace, live.antigravity_sensitive_patterns_replace)?;
    merge(&mut draft.devin_sensitive_patterns_replace, &expected.devin_sensitive_patterns_replace, live.devin_sensitive_patterns_replace)
}

pub fn patch_core_sensitive_words_settings(
    mut settings: CoreSensitiveWordsSettings, expected: Option<&CoreSensitiveWordsSettings>,
) -> Result<CoreSensitiveWordsSettings, String> {
    patch_installed_core_config_text(
        Some("Kernel configuration has not been generated. Start the CPA kernel first"),
        |content| {
            if let Some(expected) = expected {
                let live = core_sensitive_words_settings_from_value(&parse_yaml(content, "Failed to parse kernel configuration")?)?;
                merge_sensitive_settings(&mut settings, expected, live)?;
            }
            patch_core_sensitive_words_yaml(content, &settings)
        },
    )?;
    Ok(settings)
}

pub fn patch_core_api_keys(api_keys: &[String]) -> Result<(), String> {
    patch_installed_core_config_text(None, |c| patch_core_api_keys_yaml(c, api_keys).map(Some))
}

pub fn patch_core_management_secret_key(secret_key: &str) -> Result<(), String> {
    patch_core_management_secret_key_at(&core_install_dir()?.join(CORE_CONFIG_FILE), secret_key)
}

pub fn patch_core_management_secret_key_at(config_path: &Path, secret_key: &str) -> Result<(), String> {
    let secret_key = secret_key.to_string();
    patch_existing_core_config_at(config_path, move |doc| {
        let path: &[&str] = if core_config_uses_v8(doc) { &["management", "secret-key"] } else { &["remote-management", "secret-key"] };
        set_core_yaml_path_value(doc, path, Value::String(secret_key))
    })
}

pub fn patch_core_auth_dir_at(config_path: &Path, auth_dir: &str) -> Result<(), String> {
    patch_existing_core_config_at(config_path, |doc| set_core_yaml_auth_dir(doc, auth_dir))
}

pub fn set_core_yaml_auth_dir(document: &mut Value, auth_dir: &str) -> Result<bool, String> {
    set_core_yaml_schema_value(document, &["auth-dir"], &["oauth", "auth-dir"], Value::String(auth_dir.to_string()))
}

pub fn patch_core_plugins_enabled(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(|doc| set_core_yaml_nested_value(doc, "plugins", "enabled", Value::Bool(enabled)))
}

pub fn patch_core_request_log(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(|doc| set_core_yaml_schema_value(doc, &["request-log"], &["observability", "logs", "request-log"], Value::Bool(enabled)))
}

pub fn patch_core_logging_settings(settings: &CoreConfigSettings) -> Result<(), String> {
    patch_existing_core_config(|doc| apply_core_logging_settings(doc, settings))
}

pub fn apply_core_logging_settings(document: &mut Value, settings: &CoreConfigSettings) -> Result<bool, String> {
    let mut changed = false;
    for (key, v8_path, value) in [
        ("debug", &["observability", "logs", "debug"][..], Value::Bool(settings.debug)),
        ("commercial-mode", &["server", "commercial-mode"], Value::Bool(settings.commercial_mode)),
        ("logging-to-file", &["observability", "logs", "logging-to-file"], Value::Bool(settings.logging_to_file)),
        ("logs-max-total-size-mb", &["observability", "logs", "logs-max-total-size-mb"], Value::Number(settings.logs_max_total_size_mb.into())),
        ("error-logs-max-files", &["observability", "logs", "error-logs-max-files"], Value::Number(settings.error_logs_max_files.into())),
        ("usage-statistics-enabled", &["observability", "usage", "usage-statistics-enabled"], Value::Bool(settings.usage_statistics_enabled)),
        ("redis-usage-queue-retention-seconds", &["observability", "usage", "redis-usage-queue-retention-seconds"], Value::Number(settings.redis_usage_queue_retention_seconds.into())),
    ] {
        changed |= set_core_yaml_schema_value(document, &[key], v8_path, value)?;
    }
    Ok(changed)
}

pub fn patch_core_routing_strategy(strategy: &str) -> Result<(), String> {
    let strategy = strategy.to_string();
    patch_existing_core_config(move |doc| set_core_yaml_nested_value(doc, "routing", "strategy", Value::String(strategy)))
}

pub fn patch_core_proxy_url(proxy_url: &str) -> Result<(), String> {
    let proxy_url = proxy_url.to_string();
    patch_existing_core_config(move |doc| {
        let path: &[&str] = if core_config_uses_v8(doc) { &["requests", "proxy-url"] } else { &["proxy-url"] };
        set_core_yaml_path_value(doc, path, Value::String(proxy_url))
    })
}

pub fn patch_core_session_affinity(enabled: bool) -> Result<(), String> {
    patch_existing_core_config(move |doc| set_core_yaml_nested_value(doc, "routing", "session-affinity", Value::Bool(enabled)))
}

pub fn patch_core_session_affinity_ttl(ttl: &str) -> Result<(), String> {
    let ttl = ttl.to_string();
    patch_existing_core_config(move |doc| set_core_yaml_nested_value(doc, "routing", "session-affinity-ttl", Value::String(ttl)))
}

pub fn patch_existing_core_config<F>(update: F) -> Result<(), String>
where
    F: FnOnce(&mut Value) -> Result<bool, String>,
{
    patch_existing_core_config_at(&core_install_dir()?.join(CORE_CONFIG_FILE), update)
}

fn patch_existing_core_config_at<F>(config_path: &Path, update: F) -> Result<(), String>
where
    F: FnOnce(&mut Value) -> Result<bool, String>,
{
    let _config_guard = lock_core_config_file()?;
    let content = match fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Failed to read kernel configuration {}: {error}", path_to_string(config_path))),
    };
    if let Some(updated) = patch_core_yaml_document(&content, update)? {
        write_core_config_if_changed(config_path, &updated)?;
    }
    Ok(())
}

pub fn patch_core_yaml_document<F>(content: &str, update: F) -> Result<Option<String>, String>
where
    F: FnOnce(&mut Value) -> Result<bool, String>,
{
    let original = parse_yaml(content, "Failed to parse kernel configuration")?;
    let mut updated = original.clone();
    if !update(&mut updated)? {
        return Ok(None);
    }
    render_yaml_value_changes(content, &original, &updated).map(Some)
}

pub struct YamlValueChange {
    path: Vec<String>,
    value: Value,
}

type MissingNestedYamlGroup = (Vec<String>, Vec<(String, Value)>);

pub fn render_yaml_value_changes(content: &str, original: &Value, updated: &Value) -> Result<String, String> {
    if original == updated {
        return Ok(content.to_string());
    }
    let mut editable_content = normalize_nested_yaml_comment_indentation(content);
    let mut changes = Vec::new();
    collect_yaml_value_changes(original, updated, &mut Vec::new(), &mut changes)?;
    let mut remaining = Vec::new();
    for change in changes {
        let seq_len_changed = matches!(
            (yaml_value_at_path(original, &change.path), &change.value),
            (Some(Value::Sequence(a)), Value::Sequence(b)) if a.len() != b.len()
        );
        if seq_len_changed {
            editable_content = replace_yaml_sequence_value(&editable_content, &change.path, &change.value)?;
        } else {
            remaining.push(change);
        }
    }
    let mut missing_nested_groups: Vec<MissingNestedYamlGroup> = Vec::new();
    let mut yaml_edit_changes = Vec::new();
    for change in remaining {
        if change.path.len() < 2
            || yaml_value_at_path(original, &change.path).is_some()
            || yaml_value_at_path(original, &change.path[..change.path.len() - 1]).and_then(Value::as_mapping).is_none()
        {
            yaml_edit_changes.push(change);
            continue;
        }
        let parent_path = change.path[..change.path.len() - 1].to_vec();
        let entry = (change.path.last().cloned().unwrap_or_default(), change.value);
        if let Some((_, entries)) = missing_nested_groups.iter_mut().find(|(p, _)| p == &parent_path) {
            entries.push(entry);
        } else {
            missing_nested_groups.push((parent_path, vec![entry]));
        }
    }
    for (parent_path, entries) in missing_nested_groups {
        if let Some(updated_content) = insert_yaml_mapping_values_at_path(&editable_content, &parent_path, &entries)? {
            editable_content = updated_content;
        } else {
            for (key, value) in entries {
                let mut path = parent_path.clone();
                path.push(key);
                yaml_edit_changes.push(YamlValueChange { path, value });
            }
        }
    }
    let (file, root) = parse_yaml_edit_root(&editable_content)?;
    for change in yaml_edit_changes {
        set_yaml_edit_mapping_path(&root, &change.path, &change.value)?;
    }
    let rendered = file.to_string();
    let validated = parse_yaml(&rendered, "Failed to validate updated kernel configuration")?;
    if validated != *updated {
        let path = first_yaml_mismatch_path(updated, &validated, &mut Vec::new()).unwrap_or_else(|| "<unknown>".to_string());
        return Err(format!("Updated kernel configuration does not match the expected value (path: {path}); write rejected"));
    }
    Ok(rendered)
}

pub fn first_yaml_mismatch_path(expected: &Value, actual: &Value, path: &mut Vec<String>) -> Option<String> {
    if expected == actual {
        return None;
    }
    match (expected, actual) {
        (Value::Mapping(exp), Value::Mapping(act)) => {
            for (key, exp_val) in exp {
                path.push(key.as_str().unwrap_or("<non-string-key>").to_string());
                let mismatch = act
                    .get(key)
                    .and_then(|v| first_yaml_mismatch_path(exp_val, v, path))
                    .or_else(|| (!act.contains_key(key)).then(|| path.join(".")));
                path.pop();
                if mismatch.is_some() {
                    return mismatch;
                }
            }
            for key in act.keys() {
                if !exp.contains_key(key) {
                    let key = key.as_str().unwrap_or("<non-string-key>");
                    return Some(if path.is_empty() { key.to_string() } else { format!("{}.{key}", path.join(".")) });
                }
            }
            Some(path.join("."))
        }
        (Value::Sequence(exp), Value::Sequence(act)) => {
            for (i, (e, a)) in exp.iter().zip(act).enumerate() {
                path.push(format!("[{i}]"));
                let mismatch = first_yaml_mismatch_path(e, a, path);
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
    // Precompute next non-blank/non-comment line indent in an O(N) backward pass.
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
    let mut min_key_indent: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        let trimmed = body.trim_start_matches([' ', '\t']);
        let indent = body.len().saturating_sub(trimmed.len());
        if !trimmed.starts_with('#') {
            if !trimmed.is_empty() && trimmed.ends_with(':') {
                min_key_indent = Some(min_key_indent.map_or(indent, |m| m.min(indent)));
            }
            normalized.push_str(line);
            continue;
        }
        if let Some(target) = next_indents[index] {
            if indent < target && min_key_indent.is_some_and(|m| m < target) {
                normalized.extend(std::iter::repeat_n(' ', target));
                normalized.push_str(trimmed);
                normalized.push_str(&line[body.len()..]);
                continue;
            }
        }
        normalized.push_str(line);
    }
    normalized
}

pub fn collect_yaml_value_changes(
    original: &Value,
    updated: &Value,
    path: &mut Vec<String>,
    changes: &mut Vec<YamlValueChange>,
) -> Result<(), String> {
    if original == updated {
        return Ok(());
    }
    // Render replacement maps atomically so removing or renaming targets leaves no stale keys.
    if matches!(
        path.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["antigravity" | "devin", "sensitive-words-replace"]
            | ["oauth", "providers", "antigravity" | "devin", "sensitive-words-replace"]
    ) {
        changes.push(YamlValueChange { path: path.clone(), value: updated.clone() });
        return Ok(());
    }
    match (original, updated) {
        (Value::Mapping(orig_map), Value::Mapping(upd_map)) => {
            if orig_map.keys().any(|k| !upd_map.contains_key(k)) {
                return Err("The current kernel configuration update does not support deleting arbitrary YAML fields".to_string());
            }
            for (key, upd_val) in upd_map {
                let key = key.as_str().ok_or("Kernel configuration mapping keys must be strings")?;
                path.push(key.to_string());
                if let Some(orig_val) = orig_map.get(key) {
                    collect_yaml_value_changes(orig_val, upd_val, path, changes)?;
                } else {
                    changes.push(YamlValueChange { path: path.clone(), value: upd_val.clone() });
                }
                path.pop();
            }
            Ok(())
        }
        _ if path.is_empty() => Err("Kernel configuration root must remain a YAML mapping".to_string()),
        _ => {
            changes.push(YamlValueChange { path: path.clone(), value: updated.clone() });
            Ok(())
        }
    }
}

pub fn yaml_value_at_path<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(root, |current, key| current.as_mapping()?.get(key.as_str()))
}

pub fn insert_yaml_mapping_values_at_path(
    content: &str,
    parent_path: &[String],
    entries: &[(String, Value)],
) -> Result<Option<String>, String> {
    let (_file, root) = parse_yaml_edit_root(content)?;
    if let Some(mapping) = yaml_edit_node_at_path(&root, parent_path)
        .and_then(|n| n.as_mapping().cloned())
        .filter(|m| m.is_flow_style())
    {
        let range = mapping.byte_range();
        let start = range.start as usize;
        let opening = content[start..range.end as usize].find('{').ok_or("Flow mapping has no opening brace")?;
        let ins = start + opening + 1;
        let fields = entries
            .iter()
            .map(|(k, v)| {
                serde_json::to_string(v)
                    .map(|v| format!("{}: {v}", render_yaml_mapping_key(k)))
                    .map_err(|e| format!("Failed to serialize kernel configuration value: {e}"))
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let sep = if mapping.is_empty() { " " } else { ", " };
        return Ok(Some(format!("{} {fields}{sep}{}", &content[..ins], &content[ins..])));
    }
    let (mut offset, mut parent_end, mut parent_indent, mut child_indent) = (0, None, 0, None);
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in content.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let trimmed = body.trim_start_matches([' ', '\t']);
        let indent = body.len().saturating_sub(trimmed.len());
        if parent_end.is_none() {
            if let Some(key) = yaml_block_mapping_key(trimmed) {
                while stack.last().is_some_and(|(a, _)| *a >= indent) {
                    stack.pop();
                }
                stack.push((indent, key));
                if stack.len() == parent_path.len() && stack.iter().zip(parent_path).all(|((_, a), e)| a == e) {
                    parent_end = Some(offset + line.len());
                    parent_indent = indent;
                }
            }
        } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if indent <= parent_indent { break; }
            child_indent.get_or_insert(indent);
        }
        offset += line.len();
    }
    let Some(parent_end) = parent_end else { return Ok(None); };
    let newline = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let indent = " ".repeat(child_indent.unwrap_or(parent_indent + 2));
    let mut insertion = String::new();
    for (key, value) in entries {
        let val = serde_json::to_string(value).map_err(|e| format!("Failed to serialize kernel configuration value: {e}"))?;
        insertion.push_str(&format!("{indent}{}: {val}{newline}", render_yaml_mapping_key(key)));
    }
    Ok(Some(format!("{}{insertion}{}", &content[..parent_end], &content[parent_end..])))
}

pub fn yaml_block_mapping_key(line: &str) -> Option<String> {
    let header = line.split_once('#').map_or(line, |(v, _)| v).trim_end();
    let key = header.strip_suffix(':')?.trim_end();
    if key.is_empty() { return None; }
    if key.starts_with('"') && key.ends_with('"') {
        return serde_json::from_str(key).ok();
    }
    if key.starts_with('\'') && key.ends_with('\'') {
        return Some(key[1..key.len() - 1].replace("''", "'"));
    }
    Some(key.to_string())
}

pub fn render_yaml_mapping_key(key: &str) -> String {
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| key.to_string())
    }
}

pub fn replace_yaml_sequence_value(content: &str, path: &[String], value: &Value) -> Result<String, String> {
    let (_file, root) = parse_yaml_edit_root(content)?;
    let node = yaml_edit_node_at_path(&root, path)
        .ok_or_else(|| format!("Kernel configuration sequence {} not found", path.join(".")))?;
    let sequence = node
        .as_sequence()
        .ok_or_else(|| format!("Kernel configuration field {} must be a YAML sequence", path.join(".")))?;
    let range = sequence.byte_range();
    let (start, end) = (range.start as usize, range.end as usize);
    let line_start = content[..start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = &content[line_start..start];
    let original = &content[start..end];
    let trailing = &original[original.trim_end_matches(char::is_whitespace).len()..];

    let serialized = if prefix.trim().is_empty() && value.as_sequence().is_some_and(Vec::is_empty) {
        // Unlike block list items, a flow-style [] must be indented past its parent key.
        let parent = content[..line_start].lines().rev().find(|line| {
            let text = line.trim_start();
            !text.is_empty() && !text.starts_with('#')
        });
        if parent.is_some_and(|line| line.starts_with(prefix)) { "  []" } else { "[]" }.to_string()
    } else if prefix.trim().is_empty() {
        let s = serde_norway::to_string(value).map_err(|e| format!("Failed to serialize kernel configuration sequence: {e}"))?;
        s.trim_end_matches(['\r', '\n']).replace('\n', &format!("\n{prefix}"))
    } else {
        serde_json::to_string(value).map_err(|e| format!("Failed to serialize kernel configuration sequence: {e}"))?
    };
    Ok(format!("{}{serialized}{trailing}{}", &content[..start], &content[end..]))
}

pub fn yaml_edit_node_at_path(mapping: &yaml_edit::Mapping, path: &[String]) -> Option<yaml_edit::YamlNode> {
    let (key, remaining) = path.split_first()?;
    let node = mapping.get(key.as_str())?;
    if remaining.is_empty() { Some(node) } else { yaml_edit_node_at_path(node.as_mapping()?, remaining) }
}

pub fn set_yaml_edit_mapping_path(mapping: &yaml_edit::Mapping, path: &[String], value: &Value) -> Result<(), String> {
    let (key, remaining) = path.split_first().ok_or("Kernel configuration update path cannot be empty")?;
    if remaining.is_empty() {
        return set_yaml_edit_mapping_value(mapping, key, value);
    }
    if let Some(child) = mapping.get(key.as_str()) {
        let child = child.as_mapping().ok_or_else(|| format!("Kernel configuration section {key} must be a YAML mapping"))?;
        return set_yaml_edit_mapping_path(child, remaining, value);
    }
    set_yaml_edit_mapping_value(mapping, key, &nested_yaml_value_for_path(remaining, value.clone()))
}

pub fn set_yaml_edit_mapping_value(mapping: &yaml_edit::Mapping, key: &str, value: &Value) -> Result<(), String> {
    match value {
        Value::String(s) => { mapping.set(key, s.as_str()); return Ok(()); }
        Value::Bool(b) => { mapping.set(key, *b); return Ok(()); }
        Value::Number(n) => {
            if let Some(v) = n.as_i64() { mapping.set(key, v); return Ok(()); }
            if let Some(v) = n.as_u64() { mapping.set(key, v); return Ok(()); }
            if let Some(v) = n.as_f64() { mapping.set(key, v); return Ok(()); }
        }
        Value::Sequence(values) => {
            if let Some(sequence) = mapping.get(key).and_then(|n| n.as_sequence().cloned()) {
                if sequence.len() != values.len() {
                    return Err(format!("Length change in kernel configuration sequence {key} was not preprocessed"));
                }
                for (i, item) in values.iter().enumerate() {
                    if !sequence.set(i, yaml_edit_node_from_value(item)?) {
                        return Err(format!("Failed to update kernel configuration sequence {key}[{i}]"));
                    }
                }
                return Ok(());
            }
        }
        _ => {}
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

pub fn nested_yaml_value_for_path(path: &[String], value: Value) -> Value {
    path.iter().rev().fold(value, |nested, key| {
        let mut mapping = Mapping::new();
        mapping.insert(yaml_key(key), nested);
        Value::Mapping(mapping)
    })
}

pub fn yaml_edit_node_from_value(value: &Value) -> Result<yaml_edit::YamlNode, String> {
    const WRAPPER_KEY: &str = "__cpa_gui_value__";
    let json = serde_json::to_string(value).map_err(|e| format!("Failed to serialize kernel configuration value: {e}"))?;
    let file = format!("{WRAPPER_KEY}: {json}\n")
        .parse::<yaml_edit::YamlFile>()
        .map_err(|e| format!("Failed to parse kernel configuration value: {e}"))?;
    file.document()
        .and_then(|d| d.get(WRAPPER_KEY))
        .ok_or_else(|| "Unable to construct kernel configuration value".to_string())
}

pub fn set_core_yaml_nested_value(document: &mut Value, section: &str, key: &str, value: Value) -> Result<bool, String> {
    set_core_yaml_path_value(document, &[section, key], value)
}

pub fn core_config_uses_v8(document: &Value) -> bool {
    let Some(root) = document.as_mapping() else { return false; };
    core_config_declares_v8(document)
        || ["server", "management", "access", "credentials", "requests", "oauth", "multimedia", "observability", "api-keys"]
            .iter()
            .any(|s| yaml_mapping_value(root, s).is_some_and(Value::is_mapping))
        || ["retry", "cooldown"].iter().any(|s| nested_yaml_value(root, &["routing", s]).is_some_and(Value::is_mapping))
}

/// Removes one top-level section while keeping every other line and comment untouched.
pub fn remove_core_yaml_section(content: &str, section: &str) -> Result<Option<String>, String> {
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let Some(first) = lines.iter().position(|line| is_root_yaml_section(line, section)) else { return Ok(None); };
    let mut last = first + 1;
    for (index, line) in lines.iter().enumerate().skip(first + 1) {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.trim().is_empty() { continue; }
        if body.len() == body.trim_start().len() { break; }
        last = index + 1;
    }
    let start: usize = lines[..first].iter().map(|l| l.len()).sum();
    let end: usize = lines[..last].iter().map(|l| l.len()).sum();
    let updated = format!("{}{}", &content[..start], &content[end..]);

    let mut expected = parse_yaml(content, "Failed to parse kernel configuration")?;
    if let Some(mapping) = expected.as_mapping_mut() {
        mapping.remove(section);
    }
    if parse_yaml(&updated, "Failed to validate updated kernel configuration")? != expected {
        return Err(format!("Removing kernel configuration section {section} would change other settings; write rejected"));
    }
    Ok(Some(updated))
}

fn is_root_yaml_section(line: &str, section: &str) -> bool {
    let body = line.trim_end_matches(['\r', '\n']);
    let Some(rest) = body.strip_prefix(section) else { return false; };
    body.len() == body.trim_start().len() && (rest.starts_with(": ") || rest == ":" || rest.starts_with(":\t"))
}

pub fn core_config_declares_v8(document: &Value) -> bool {
    document
        .as_mapping()
        .and_then(|root| yaml_mapping_value(root, "config-version"))
        .and_then(Value::as_u64)
        .is_some_and(|v| v >= 8)
}

pub fn set_core_yaml_path_value(document: &mut Value, path: &[&str], value: Value) -> Result<bool, String> {
    let (key, parents) = path.split_last().ok_or("Kernel configuration path cannot be empty")?;
    let mut mapping = document.as_mapping_mut().ok_or(ROOT_MAPPING_ERR)?;
    for section in parents {
        let parent = mapping.entry(yaml_key(section)).or_insert_with(|| Value::Mapping(Mapping::new()));
        if parent.is_null() {
            *parent = Value::Mapping(Mapping::new());
        }
        mapping = parent.as_mapping_mut().ok_or_else(|| format!("Kernel configuration section {section} must be a YAML mapping"))?;
    }
    let key = yaml_key(key);
    if mapping.get(&key) == Some(&value) {
        return Ok(false);
    }
    mapping.insert(key, value);
    Ok(true)
}

pub fn migrate_legacy_core_config_to_v8(template: &str, legacy: &str) -> Result<String, String> {
    let template_doc = parse_yaml(template, "Failed to parse new kernel configuration template")?;
    if !core_config_uses_v8(&template_doc) {
        return Err("New kernel configuration template is not v8".to_string());
    }
    let legacy_doc = parse_yaml(legacy, "Failed to parse existing kernel configuration")?;
    if core_config_declares_v8(&legacy_doc) {
        return Ok(legacy.to_string());
    }
    let legacy_root = root_mapping(&legacy_doc, "Existing kernel configuration root must be a YAML mapping")?;
    let template_root = root_mapping(&template_doc, "New kernel configuration template root must be a YAML mapping")?;
    let mut migrated = template_doc.clone();
    merge_yaml_values(&mut migrated, legacy_doc.clone());
    let version = yaml_mapping_value(template_root, "config-version").cloned().unwrap_or_else(|| Value::Number(8.into()));
    set_core_yaml_path_value(&mut migrated, &["config-version"], version)?;
    lift_legacy_core_config_fields(&mut migrated, legacy_root, template_root)?;
    render_yaml_value_changes(template, &template_doc, &migrated)
}

fn lift_legacy_core_config_fields(document: &mut Value, legacy: &Mapping, template: &Mapping) -> Result<(), String> {
    let copy = |doc: &mut Value, legacy_path: &[&str], v8_path: &[&str]| -> Result<(), String> {
        let Some(value) = doc.as_mapping().and_then(|r| nested_yaml_value(r, legacy_path)).cloned() else { return Ok(()); };
        lift_legacy_config_value(doc, legacy, v8_path, value)?;
        if nested_yaml_value(template, legacy_path).is_none() {
            remove_core_yaml_path_value(doc, legacy_path);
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
    if let Some(keys) = yaml_mapping_value(legacy, "api-keys").filter(|v| v.is_sequence()).cloned() {
        if nested_yaml_value(legacy, &["access", "api-keys"]).is_none() {
            set_core_yaml_path_value(document, &["access", "api-keys"], keys)?;
        }
        if let Some(upstreams) = yaml_mapping_value(template, "api-keys").filter(|v| v.is_mapping()).cloned() {
            set_core_yaml_path_value(document, &["api-keys"], upstreams)?;
        } else {
            remove_core_yaml_path_value(document, &["api-keys"]);
        }
    }
    for (legacy_name, provider) in V8_PROVIDER_FAMILIES {
        let Some(records) = yaml_mapping_value(legacy, legacy_name) else { continue; };
        if nested_yaml_value(legacy, &["api-keys", provider]).is_none() {
            set_core_yaml_path_value(document, &["api-keys", provider], group_legacy_provider_records(provider, records)?)?;
        }
        if yaml_mapping_value(template, legacy_name).is_none() {
            remove_core_yaml_path_value(document, &[legacy_name]);
        }
    }
    for (legacy_path, v8_path) in legacy_extended_config_paths() {
        copy(document, &legacy_path, &v8_path)?;
    }
    // Migration overwrites fallbacks, so apply explicit aliases from lowest to highest priority.
    for (native, alias) in extended::CODEX_PROVIDER_ALIASES.iter().rev() {
        let path: Vec<_> = alias.split('/').collect();
        if nested_yaml_value(legacy, &path).is_some() {
            copy(document, &path, &native.split('/').collect::<Vec<_>>())?;
        }
    }
    Ok(())
}

// Structs have independent leaf settings; user-owned maps retain the canonical value whole.
fn lift_legacy_config_value(document: &mut Value, original: &Mapping, path: &[&str], value: Value) -> Result<(), String> {
    if (1..path.len()).any(|len| nested_yaml_value(original, &path[..len]).is_some_and(|v| !v.is_mapping())) {
        return Ok(());
    }
    let is_struct = matches!(
        path,
        ["server", "tls" | "discovery"]
            | ["server", "discovery", "interfaces"]
            | ["management"]
            | ["credentials", "concurrency" | "in-flight"]
            | ["requests", "streaming"]
            | ["observability", "pprof"]
            | ["oauth", "providers", "codex" | "claude" | "antigravity" | "devin" | "xai"]
            | ["oauth", "providers", "codex", "live-media-relay" | "header-defaults"]
            | ["oauth", "providers", "claude", "header-defaults" | "claude-code"]
            | ["oauth", "providers", "antigravity", "connection-pool"]
    );
    let canonical = nested_yaml_value(original, path);
    if is_struct && value.is_mapping() && canonical.is_none_or(Value::is_mapping) {
        for (key, child) in value.as_mapping().unwrap() {
            let mut child_path = path.to_vec();
            child_path.push(key.as_str().ok_or("Configuration field must be a string")?);
            lift_legacy_config_value(document, original, &child_path, child.clone())?;
        }
    } else if canonical.is_none() {
        set_core_yaml_path_value(document, path, value)?;
    }
    Ok(())
}

fn remove_core_yaml_path_value(document: &mut Value, path: &[&str]) -> bool {
    let Some((key, parents)) = path.split_last() else { return false; };
    let Some(mut mapping) = document.as_mapping_mut() else { return false; };
    for section in parents {
        let Some(parent) = mapping.get_mut(*section).and_then(Value::as_mapping_mut) else { return false; };
        mapping = parent;
    }
    mapping.remove(*key).is_some()
}

pub fn set_core_yaml_schema_value(
    document: &mut Value,
    legacy_path: &[&str],
    v8_path: &[&str],
    value: Value,
) -> Result<bool, String> {
    let root = root_mapping(document, ROOT_MAPPING_ERR)?;
    let v8 = core_config_uses_v8(document) || nested_yaml_value(root, v8_path).is_some();
    let has_legacy = nested_yaml_value(root, legacy_path).is_some();
    let mut changed = set_core_yaml_path_value(document, if v8 { v8_path } else { legacy_path }, value.clone())?;
    if v8 && has_legacy {
        changed |= set_core_yaml_path_value(document, legacy_path, value)?;
    }
    Ok(changed)
}

pub fn patch_core_api_keys_yaml(content: &str, api_keys: &[String]) -> Result<String, String> {
    let parsed = parse_yaml(content, "Failed to parse kernel configuration")?;
    let root = root_mapping(&parsed, ROOT_MAPPING_ERR)?;
    if core_config_uses_v8(&parsed) {
        let mut updated = parsed.clone();
        let keys = Value::Sequence(api_keys.iter().cloned().map(Value::String).collect());
        set_core_yaml_path_value(&mut updated, &["access", "api-keys"], keys)?;
        remove_legacy_api_keys(updated.as_mapping_mut().ok_or(ROOT_MAPPING_ERR)?);
        return render_yaml_value_changes_with_deletions(content, &parsed, &updated);
    }
    let mut expected = parsed.clone();
    set_core_api_keys(&mut expected, api_keys.to_vec())?;
    // Keep the template's insertion point only when it produces exactly the intended document.
    if !api_keys.is_empty() && !root.contains_key("api-keys") {
        let mut block = render_core_api_keys_yaml(api_keys)?;
        if content.contains("\r\n") { block = block.replace('\n', "\r\n"); }
        let candidate = replace_top_level_yaml_block(content, "api-keys", &block);
        if serde_norway::from_str::<Value>(&candidate).ok().as_ref() == Some(&expected) {
            return Ok(candidate);
        }
    }
    render_yaml_value_changes_with_deletions(content, &parsed, &expected)
}

pub fn render_core_api_keys_yaml(api_keys: &[String]) -> Result<String, String> {
    if api_keys.is_empty() {
        return Ok(String::new());
    }
    let sequence = Value::Sequence(api_keys.iter().cloned().map(Value::String).collect());
    let serialized = serde_norway::to_string(&sequence)
        .map_err(|e| format!("Failed to generate kernel authentication key configuration: {e}"))?;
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
    let is_root_key = |range, prefix: &str| {
        let line = yaml_line_content(content, range);
        !line.chars().next().is_some_and(char::is_whitespace) && line.starts_with(prefix)
    };
    if let Some((idx, (start, end))) = lines.iter().copied().enumerate().find(|&(_, r)| is_root_key(r, &key_prefix)) {
        let val = yaml_line_content(content, (start, end))[key_prefix.len()..].trim();
        let mut replace_end = end;
        if val.is_empty() || val.starts_with('#') {
            for r in lines.iter().copied().skip(idx + 1) {
                let next = yaml_line_content(content, r);
                if next.chars().next().is_some_and(char::is_whitespace) || is_indentationless_yaml_sequence_item(next) {
                    replace_end = r.1;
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
        .find(|&r| yaml_line_content(content, r).trim() == "# API keys for authentication")
        .or_else(|| lines.iter().copied().find(|&r| is_root_key(r, "auth-dir:")))
        .map_or(0, |(_, end)| end);
    replace_yaml_range(content, insertion, insertion, block)
}

pub fn is_indentationless_yaml_sequence_item(line: &str) -> bool {
    line.strip_prefix('-').is_some_and(|rest| rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace))
}

pub fn yaml_line_ranges(content: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for line in content.split_inclusive('\n') {
        let end = start + line.len();
        ranges.push((start, end));
        start = end;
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

#[cfg(test)]
pub fn set_yaml_edit_nested_value(
    document: &yaml_edit::Document,
    section: &str,
    key: &str,
    value: impl yaml_edit::AsYaml,
) -> bool {
    if let Some(mapping) = document.get(section).and_then(|n| n.as_mapping().cloned()) {
        mapping.set(key, value);
        return true;
    }
    false
}

pub fn read_core_config_document() -> Result<(PathBuf, Value), String> {
    read_core_config_document_at(&core_install_dir()?.join(CORE_CONFIG_FILE))
}

pub fn read_core_config_document_at(config_path: &Path) -> Result<(PathBuf, Value), String> {
    if !config_path.is_file() {
        return Err("Kernel configuration has not been generated. Start the CPA kernel first".to_string());
    }
    let content = read_text(config_path, "kernel configuration")?;
    Ok((config_path.to_path_buf(), parse_yaml(&content, "Failed to parse kernel configuration")?))
}

fn usage_retention_value(root: &Mapping) -> Option<&Value> {
    nested_yaml_value(root, &["observability", "usage", "redis-usage-queue-retention-seconds"])
        .or_else(|| nested_yaml_value(root, &["redis-usage-queue-retention-seconds"]))
}

pub fn core_config_settings_from_value(document: &Value) -> Result<CoreConfigSettings, String> {
    settings_with_retention_default(document, DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS)
}

// A remote instance applies its own default when the YAML omits the field or uses zero.
pub(crate) fn remote_settings_from_value(document: &Value) -> Result<CoreConfigSettings, String> {
    settings_with_retention_default(document, 60)
}

fn settings_with_retention_default(document: &Value, retention_default: u32) -> Result<CoreConfigSettings, String> {
    let root = root_mapping(document, ROOT_MAPPING_ERR)?;
    let get = |a: &[&str], b: &[&str]| nested_yaml_value(root, a).or_else(|| nested_yaml_value(root, b));
    let get1 = |p: &[&str]| nested_yaml_value(root, p);
    let parse_str = |v: Option<&Value>, n: &str, d: &str| {
        v.map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{n} must be a string")))
            .transpose()
            .map(|o| o.unwrap_or_else(|| d.to_string()))
    };
    let parse_bool = |v: Option<&Value>, n: &str, d: bool| {
        v.map(|v| v.as_bool().ok_or_else(|| format!("{n} must be a boolean"))).transpose().map(|o| o.unwrap_or(d))
    };
    let parse_u32 = |v: Option<&Value>, n: &str, d: u32| {
        v.map(|v| v.as_u64().and_then(|x| u32::try_from(x).ok()).ok_or_else(|| format!("{n} must be a non-negative integer")))
            .transpose()
            .map(|o| o.unwrap_or(d))
    };
    let parse_i64 = |v: Option<&Value>, n: &str, d: i64| {
        v.map(|v| v.as_i64().ok_or_else(|| format!("{n} must be an integer"))).transpose().map(|o| o.unwrap_or(d))
    };

    let port = get(&["server", "port"], &["port"])
        .map(|v| v.as_u64().and_then(|n| u16::try_from(n).ok()).filter(|&n| n != 0).ok_or_else(|| "port must be an integer between 1 and 65535".to_string()))
        .transpose()?
        .unwrap_or(8317);
    let auth_dir_val = get(&["oauth", "auth-dir"], &["auth-dir"]);
    let redis_ret = parse_u32(
        usage_retention_value(root),
        "redis-usage-queue-retention-seconds",
        retention_default,
    )?;
    let declared_api_keys = extract_core_api_keys(root)?;
    let api_keys: Vec<String> = declared_api_keys.iter().filter(|k| !is_example_core_api_key(k)).cloned().collect();
    let management_secret_key = extract_core_management_secret_key(root)?;

    Ok(CoreConfigSettings {
        host: parse_str(get(&["server", "host"], &["host"]), "host", "")?,
        port,
        auth_dir: parse_str(auth_dir_val, "auth-dir", "~/.cli-proxy-api")?,
        auth_dir_configured: auth_dir_val.is_some(),
        api_keys_configured: !api_keys.is_empty() || matches!(client_key_list(root), Some((_, Value::Sequence(keys))) if keys.is_empty()),
        api_keys,
        management_secret_configured: management_secret_key.as_deref().is_some_and(|v| !v.is_empty()),
        debug: parse_bool(get(&["observability", "logs", "debug"], &["debug"]), "debug", false)?,
        commercial_mode: parse_bool(get(&["server", "commercial-mode"], &["commercial-mode"]), "commercial-mode", false)?,
        logging_to_file: parse_bool(get(&["observability", "logs", "logging-to-file"], &["logging-to-file"]), "logging-to-file", false)?,
        logs_max_total_size_mb: parse_u32(get(&["observability", "logs", "logs-max-total-size-mb"], &["logs-max-total-size-mb"]), "logs-max-total-size-mb", DEFAULT_LOGS_MAX_TOTAL_SIZE_MB)?,
        error_logs_max_files: parse_u32(get(&["observability", "logs", "error-logs-max-files"], &["error-logs-max-files"]), "error-logs-max-files", DEFAULT_ERROR_LOGS_MAX_FILES)?,
        usage_statistics_enabled: parse_bool(get(&["observability", "usage", "usage-statistics-enabled"], &["usage-statistics-enabled"]), "usage-statistics-enabled", false)?,
        redis_usage_queue_retention_seconds: if redis_ret == 0 { 60 } else { redis_ret.min(3600) },
        request_log: parse_bool(get(&["observability", "logs", "request-log"], &["request-log"]), "request-log", false)?,
        plugins_enabled: parse_bool(get1(&["plugins", "enabled"]), "plugins.enabled", true)?,
        routing_strategy: parse_str(get1(&["routing", "strategy"]), "routing.strategy", "round-robin")?,
        proxy_url: parse_str(get(&["requests", "proxy-url"], &["proxy-url"]), "proxy-url", "")?,
        routing_session_affinity: parse_bool(get(&["routing", "session-affinity"], &["routing", "sessionAffinity"]), "routing.session-affinity", false)?,
        routing_session_affinity_ttl: parse_str(get(&["routing", "session-affinity-ttl"], &["routing", "sessionAffinityTTL"]), "routing.session-affinity-ttl", "")?,
        disable_cooling: parse_bool(get(&["routing", "cooldown", "disable-cooling"], &["disable-cooling"]), "disable-cooling", DEFAULT_DISABLE_COOLING)?,
        request_retry: parse_u32(get(&["routing", "retry", "request-retry"], &["request-retry"]), "request-retry", 0)?,
        max_retry_credentials: parse_u32(get(&["routing", "retry", "max-retry-credentials"], &["max-retry-credentials"]), "max-retry-credentials", DEFAULT_MAX_RETRY_CREDENTIALS)?,
        max_retry_interval: parse_i64(get(&["routing", "retry", "max-retry-interval"], &["max-retry-interval"]), "max-retry-interval", 0)?,
        transient_error_cooldown_seconds: parse_i64(
            get(&["routing", "cooldown", "transient-error-cooldown-seconds"], &["transient-error-cooldown-seconds"]),
            "transient-error-cooldown-seconds",
            DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS,
        )?,
        streaming_bootstrap_retries: parse_u32(
            get(&["requests", "streaming", "bootstrap-retries"], &["streaming", "bootstrap-retries"]),
            "streaming.bootstrap-retries",
            DEFAULT_STREAMING_BOOTSTRAP_RETRIES,
        )?,
        management_secret_key,
    })
}

pub fn extract_core_api_keys(root: &Mapping) -> Result<Vec<String>, String> {
    client_key_list(root)
        .map(|(path, value)| extract_api_key_sequence(value, &path.join(".")))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub fn extract_api_key_sequence(value: &Value, field_name: &str) -> Result<Vec<String>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    value
        .as_sequence()
        .ok_or_else(|| format!("{field_name} must be an array"))?
        .iter()
        .filter_map(extract_api_key_value)
        .collect()
}

pub fn extract_api_key_value(value: &Value) -> Option<Result<String, String>> {
    if value.is_null() { return None; }
    if let Some(s) = value.as_str() {
        let s = s.trim();
        return (!s.is_empty()).then(|| Ok(s.to_string()));
    }
    if let Value::Number(n) = value { return Some(Ok(n.to_string())); }
    if let Value::Bool(b) = value { return Some(Ok(b.to_string())); }
    let Some(mapping) = value.as_mapping() else {
        return Some(Err("Invalid authentication key entry".to_string()));
    };
    for key in KEY_FIELDS {
        if let Some(s) = yaml_mapping_value(mapping, key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(Ok(s.to_string()));
        }
    }
    Some(Err("Authentication key entry must be a string or a mapping containing a key field".to_string()))
}

pub fn extract_core_management_secret_key(root: &Mapping) -> Result<Option<String>, String> {
    let Some(value) = nested_yaml_value(root, &["management", "secret-key"])
        .or_else(|| nested_yaml_value(root, &["remote-management", "secret-key"]))
    else {
        return Ok(None);
    };
    value.as_str().map(|s| Some(s.trim().to_string())).ok_or_else(|| "remote-management.secret-key must be a string".to_string())
}

pub fn set_core_api_keys(document: &mut Value, api_keys: Vec<String>) -> Result<(), String> {
    let root = document.as_mapping_mut().ok_or(ROOT_MAPPING_ERR)?;
    if api_keys.is_empty() {
        root.remove("api-keys");
    } else {
        root.insert(yaml_key("api-keys"), Value::Sequence(api_keys.into_iter().map(Value::String).collect()));
    }
    remove_legacy_api_keys(root);
    Ok(())
}

fn remove_legacy_api_keys(root: &mut Mapping) {
    if let Some(provider) = yaml_mapping_value_mut(root, "auth")
        .and_then(Value::as_mapping_mut)
        .and_then(|m| yaml_mapping_value_mut(m, "providers"))
        .and_then(Value::as_mapping_mut)
        .and_then(|m| yaml_mapping_value_mut(m, "config-api-key"))
        .and_then(Value::as_mapping_mut)
    {
        provider.remove("api-key-entries");
        provider.remove("api-keys");
    }
}

#[cfg(test)]
pub fn set_nested_yaml_value<T: Into<Value>>(document: &mut Value, path: &[&str], value: T) -> Result<(), String> {
    if path.len() != 2 {
        return Err("Invalid kernel configuration path".to_string());
    }
    let root = document.as_mapping_mut().ok_or(ROOT_MAPPING_ERR)?;
    let section = root.entry(yaml_key(path[0])).or_insert_with(|| Value::Mapping(Mapping::new()));
    section.as_mapping_mut().ok_or_else(|| format!("{} must be a YAML mapping", path[0]))?.insert(yaml_key(path[1]), value.into());
    Ok(())
}

pub fn nested_yaml_value<'a>(root: &'a Mapping, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(yaml_mapping_value(root, first)?, |v, k| yaml_mapping_value(v.as_mapping()?, k))
}

pub fn yaml_mapping_value<'a>(mapping: &'a Mapping, key: &str) -> Option<&'a Value> {
    mapping.get(key)
}

pub fn yaml_mapping_value_mut<'a>(mapping: &'a mut Mapping, key: &str) -> Option<&'a mut Value> {
    mapping.get_mut(key)
}

pub fn yaml_key(key: &str) -> Value {
    Value::String(key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_words_merge_keeps_external_changes_and_rejects_conflicts() {
        let original = CoreSensitiveWordsSettings::default();
        let mut draft = original.clone();
        draft.antigravity_sensitive_patterns_replace.push(SensitivePatternRule { pattern: "^one".into(), replacement: "".into() });
        let mut live = original.clone();
        live.devin_sensitive_words.push("new".into());
        merge_sensitive_settings(&mut draft, &original, live.clone()).unwrap();
        assert_eq!(draft.devin_sensitive_words, live.devin_sensitive_words);
        live.antigravity_sensitive_patterns_replace.push(SensitivePatternRule { pattern: "^two".into(), replacement: "".into() });
        assert!(merge_sensitive_settings(&mut draft, &original, live).is_err());
    }

    #[test]
    fn render_yaml_value_changes_preserves_root_sections_after_plain_scalar_apostrophe() {
        let input = "plugins:\n    configs:\n        p:\n            store:\n                description: OpenCode Zen's free models.\nserver:\n    port: 1\nupstream:\n    codex:\n        x: false\n";
        let original = serde_norway::from_str::<Value>(input).unwrap();
        let mut updated = original.clone();
        set_core_yaml_path_value(&mut updated, &["upstream", "codex", "x"], Value::Bool(true)).unwrap();
        let rendered = render_yaml_value_changes(input, &original, &updated)
            .unwrap_or_else(|e| panic!("update after plain scalar apostrophe failed: {e}"));
        assert_eq!(rendered.lines().filter(|l| *l == "upstream:").count(), 1);
        assert_eq!(serde_norway::from_str::<Value>(&rendered).unwrap(), updated);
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
            assert!(core_tls_settings_from_value(&doc).unwrap().enabled);
        }
        let uncached = uncached_start.elapsed();

        let _ = read_core_config_meta_at(&config_path).unwrap();
        let cached_start = Instant::now();
        for _ in 0..ITERS {
            assert!(read_core_config_meta_at(&config_path).unwrap().tls.enabled);
        }
        let cached = cached_start.elapsed();
        let speedup = uncached.as_secs_f64() / cached.as_secs_f64().max(1e-9);
        eprintln!("[bench] CoreConfigMeta ({ITERS} lookups): uncached={uncached:?}, cached={cached:?}, speedup={speedup:.1}x");
        assert!(speedup > 10.0, "Expected CoreConfigMeta cache >10x speedup, got {speedup:.1}x (uncached={uncached:?}, cached={cached:?})");
        let _ = fs::remove_dir_all(&dir);
    }
}
