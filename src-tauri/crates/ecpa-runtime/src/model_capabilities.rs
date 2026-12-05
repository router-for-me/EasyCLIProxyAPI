use serde::{Deserialize, Serialize};
use std::{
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
    let exact_tail = capabilities
        .iter()
        .filter(|entry| canonical_model_tail(&entry.model) == tail)
        .collect::<Vec<_>>();
    if exact_tail.len() == 1 {
        return Some(exact_tail[0]);
    }
    let normalized_tail = normalized_model_tail(model);
    capabilities
        .iter()
        .filter_map(|entry| {
            let key_tail = normalized_model_tail(&entry.model);
            if key_tail.is_empty() {
                return None;
            }
            (normalized_tail.starts_with(&format!("{key_tail}-"))
                || normalized_tail.starts_with(&format!("{key_tail}.")))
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
