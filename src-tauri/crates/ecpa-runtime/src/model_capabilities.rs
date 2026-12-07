use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
};

/// Authoritative model capabilities imported from external catalogs.
/// Replaces fallback placeholder context windows advertised for custom providers.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    pub model: String,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_modalities: Vec<String>,
    pub source: String,
    pub source_model_id: String,
    pub updated_at_ms: i64,
}

pub fn normalized_model_tail(value: &str) -> String {
    value
        .trim()
        .rsplit('/')
        .find(|part| !part.trim().is_empty() && !part.eq_ignore_ascii_case("models"))
        .unwrap_or(value)
        .to_ascii_lowercase()
}

pub fn canonical_model_tail(value: &str) -> String {
    normalized_model_tail(value)
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

/// Pre-indexed model capability lookup table (O(1) exact/canonical match, O(segments) prefix match).
#[derive(Clone, Debug, Default)]
pub struct ModelCapabilitiesIndex {
    entries: Vec<ModelCapabilities>,
    exact_lower: HashMap<String, usize>,
    canonical_tail: HashMap<String, Option<usize>>,
    normalized_tail: HashMap<String, usize>,
}

impl ModelCapabilitiesIndex {
    pub fn new(entries: Vec<ModelCapabilities>) -> Self {
        let mut exact_lower = HashMap::with_capacity(entries.len());
        let mut canonical_tail: HashMap<String, Option<usize>> = HashMap::with_capacity(entries.len());
        let mut normalized_tail = HashMap::with_capacity(entries.len());
        for (idx, entry) in entries.iter().enumerate() {
            exact_lower.entry(entry.model.to_ascii_lowercase()).or_insert(idx);
            let canonical = canonical_model_tail(&entry.model);
            canonical_tail
                .entry(canonical)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(idx));
            let tail = normalized_model_tail(&entry.model);
            if !tail.is_empty() {
                normalized_tail.entry(tail).or_insert(idx);
            }
        }
        Self {
            entries,
            exact_lower,
            canonical_tail,
            normalized_tail,
        }
    }

    pub fn find(&self, model: &str) -> Option<&ModelCapabilities> {
        let model = model.trim();
        if model.is_empty() {
            return None;
        }
        if let Some(&idx) = self.exact_lower.get(&model.to_ascii_lowercase()) {
            return self.entries.get(idx);
        }
        if let Some(Some(idx)) = self.canonical_tail.get(&canonical_model_tail(model)).copied() {
            return self.entries.get(idx);
        }
        let tail = normalized_model_tail(model);
        let bytes = tail.as_bytes();
        for pos in (1..bytes.len()).rev() {
            if matches!(bytes[pos], b'-' | b'.') {
                if let Some(&idx) = self.normalized_tail.get(&tail[..pos]) {
                    return self.entries.get(idx);
                }
            }
        }
        None
    }
}

pub fn find_model_capabilities<'a>(
    capabilities: &'a [ModelCapabilities],
    model: &str,
) -> Option<&'a ModelCapabilities> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    if let Some(entry) = capabilities
        .iter()
        .find(|entry| entry.model.eq_ignore_ascii_case(model))
    {
        return Some(entry);
    }
    let tail = canonical_model_tail(model);
    let mut exact_match: Option<&'a ModelCapabilities> = None;
    let mut exact_ambiguous = false;
    for entry in capabilities {
        if canonical_model_tail(&entry.model) == tail {
            if exact_match.is_some() {
                exact_ambiguous = true;
                break;
            }
            exact_match = Some(entry);
        }
    }
    if !exact_ambiguous {
        if let Some(entry) = exact_match {
            return Some(entry);
        }
    }
    let normalized_tail = normalized_model_tail(model);
    capabilities
        .iter()
        .filter_map(|entry| {
            let key_tail = normalized_model_tail(&entry.model);
            if key_tail.is_empty() {
                return None;
            }
            normalized_tail
                .strip_prefix(&key_tail)
                .is_some_and(|rest| rest.starts_with('-') || rest.starts_with('.'))
                .then_some((key_tail.len(), entry))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, entry)| entry)
}

pub type CapabilitiesEnsureFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Storage/sync provider registered by `ecpa-usage` so `ecpa-model-catalog` and
/// `ecpa-agents` can query or refresh cached model capabilities without
/// depending on `ecpa-usage` or `rusqlite`.
pub trait ModelCapabilitiesProvider: Send + Sync + 'static {
    fn load_snapshot(&self) -> Vec<ModelCapabilities>;
    fn ensure_catalog(&self) -> CapabilitiesEnsureFuture;
}

static CAPABILITIES_PROVIDER: OnceLock<Arc<dyn ModelCapabilitiesProvider>> = OnceLock::new();

pub fn register_model_capabilities_provider(provider: Arc<dyn ModelCapabilitiesProvider>) {
    let _ = CAPABILITIES_PROVIDER.set(provider);
}

pub fn load_model_capabilities_snapshot() -> Vec<ModelCapabilities> {
    CAPABILITIES_PROVIDER
        .get()
        .map(|provider| provider.load_snapshot())
        .unwrap_or_default()
}

pub async fn ensure_model_capabilities_catalog() -> Result<(), String> {
    if let Some(provider) = CAPABILITIES_PROVIDER.get() {
        provider.ensure_catalog().await
    } else {
        Ok(())
    }
}
