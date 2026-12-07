use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const MODEL_CATALOG_JSON: &str = include_str!("../../../resources/claude_models/model-catalog.json");

static CATALOG_STATE: OnceLock<Result<ClaudeCatalog, String>> = OnceLock::new();

#[derive(Clone, Debug)]
struct ClaudeCatalog {
    fallback_context_window: u64,
    context_windows: HashMap<String, u64>,
    display_names: HashMap<String, String>,
    claude_code_effort_levels: HashMap<String, String>,
}

pub fn context_window_for(model_name: &str, runtime_context_window: Option<u64>) -> Result<u64, String> {
    let catalog = catalog_state()?;
    Ok(catalog
        .context_windows
        .get(&normalize_id(model_name))
        .copied()
        .or(runtime_context_window)
        .unwrap_or(catalog.fallback_context_window))
}

pub fn display_name_for(model_name: &str) -> Result<Option<String>, String> {
    Ok(catalog_state()?.display_names.get(&normalize_id(model_name)).cloned())
}

pub fn claude_code_effort_level_for(model_name: &str) -> Result<Option<String>, String> {
    Ok(catalog_state()?.claude_code_effort_levels.get(&normalize_id(model_name)).cloned())
}

fn catalog_state() -> Result<&'static ClaudeCatalog, String> {
    CATALOG_STATE.get_or_init(|| parse_catalog(MODEL_CATALOG_JSON)).as_ref().map_err(Clone::clone)
}

fn trimmed_str<'a>(map: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

fn parse_catalog(content: &str) -> Result<ClaudeCatalog, String> {
    let root: Value = serde_json::from_str(content)
        .map_err(|e| format!("Failed to parse bundled Claude model-catalog.json: {e}"))?;
    let root = root.as_object().ok_or("Bundled Claude model-catalog.json root must be an object")?;
    let fallback_context_window = root
        .get("fallback_model")
        .and_then(Value::as_object)
        .and_then(|m| m.get("context_window"))
        .and_then(positive_u64)
        .ok_or("Bundled Claude model-catalog.json is missing a valid fallback_model.context_window")?;
    let models = root
        .get("models")
        .and_then(Value::as_array)
        .ok_or("Bundled Claude model-catalog.json must contain a models array")?;

    let mut context_windows = HashMap::with_capacity(models.len());
    let mut display_names = HashMap::with_capacity(models.len());
    let mut claude_code_effort_levels = HashMap::with_capacity(models.len());
    let mut model_ids = HashSet::with_capacity(models.len());
    for (index, model) in models.iter().enumerate() {
        let model = model.as_object().ok_or_else(|| {
            format!("Model {} in bundled Claude model-catalog.json must be an object", index + 1)
        })?;
        let slug = trimmed_str(model, "slug").ok_or_else(|| {
            format!("The slug of model {} in bundled Claude model-catalog.json cannot be empty", index + 1)
        })?;
        let key = normalize_id(slug);
        if !model_ids.insert(key.clone()) {
            return Err(format!(
                "Bundled Claude model-catalog.json contains duplicate model slugs differing only by case: {slug}"
            ));
        }
        if let Some(window) = model.get("context_window").and_then(positive_u64) {
            context_windows.insert(key.clone(), window);
        }
        if let Some(name) = trimmed_str(model, "display_name").filter(|v| !v.eq_ignore_ascii_case(slug)) {
            display_names.insert(key.clone(), name.to_string());
        }
        if let Some(effort) = trimmed_str(model, "claude_code_effort_level") {
            claude_code_effort_levels.insert(key, effort.to_string());
        }
    }
    Ok(ClaudeCatalog { fallback_context_window, context_windows, display_names, claude_code_effort_levels })
}

fn positive_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().filter(|v| *v > 0).map(|v| v as u64))
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| *v > 0)
}

fn normalize_id(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{parse_catalog, MODEL_CATALOG_JSON};

    #[test]
    fn bundled_catalog_describes_deepseek_v4() {
        let catalog = parse_catalog(MODEL_CATALOG_JSON).unwrap();
        for (slug, display) in [
            ("deepseek-v4-flash", "DeepSeek V4 Flash"),
            ("deepseek-v4-pro", "DeepSeek V4 Pro"),
        ] {
            assert_eq!(catalog.context_windows[slug], 1_000_000);
            assert!(!catalog.claude_code_effort_levels.contains_key(slug));
            assert_eq!(catalog.display_names[slug], display);
        }
    }

    #[test]
    fn catalog_parsing_overrides_empty_entries_and_duplicate_rejection() {
        let catalog = parse_catalog(
            r#"{"fallback_model":{"context_window":200000},"models":[{"slug":"gpt-test","display_name":"GPT Test","context_window":272000,"claude_code_effort_level":"max"}]}"#,
        )
        .unwrap();
        assert_eq!(catalog.context_windows["gpt-test"], 272_000);
        assert_eq!(catalog.display_names["gpt-test"], "GPT Test");
        assert_eq!(catalog.claude_code_effort_levels["gpt-test"], "max");

        let empty = parse_catalog(
            r#"{"fallback_model":{"context_window":200000},"models":[{"slug":"runtime-model"}]}"#,
        )
        .unwrap();
        assert!(empty.context_windows.is_empty() && empty.display_names.is_empty() && empty.claude_code_effort_levels.is_empty());

        let error = parse_catalog(
            r#"{"fallback_model":{"context_window":200000},"models":[{"slug":"gpt-test","context_window":272000},{"slug":"GPT-TEST","context_window":128000}]}"#,
        )
        .unwrap_err();
        assert!(error.contains("duplicate model slugs differing only by case"));
    }
}
