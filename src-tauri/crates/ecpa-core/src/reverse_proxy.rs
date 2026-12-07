use crate::core_config::{core_config_uses_v8, nested_yaml_value, set_core_yaml_path_value};
use serde::{Deserialize, Serialize};
use serde_norway::Value;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReverseProxyConfig {
    pub enabled: bool,
    #[serde(rename = "listenHost", alias = "listen-host")]
    pub listen_host: String,
    #[serde(rename = "listenPort", alias = "listen-port")]
    pub listen_port: u16,
    // 0 means "follow the kernel port"; a nonzero value is an explicit target.
    #[serde(default, alias = "target-port")]
    pub target_port: u16,
    #[serde(rename = "certPath", alias = "cert-path")]
    pub cert_path: String,
    #[serde(rename = "keyPath", alias = "key-path")]
    pub key_path: String,
}

/// Hardens the kernel document when reverse proxy is enabled. The reverse proxy
/// contract itself lives only in GUI configuration and is never rewritten here.
pub fn prepare_core_start(
    document: &mut Value,
    proxy: Option<&ReverseProxyConfig>,
) -> Result<bool, String> {
    if !proxy.is_some_and(|config| config.enabled) {
        return Ok(false);
    }
    harden_core_config_document(document)
}

pub fn harden_core_config_document(document: &mut Value) -> Result<bool, String> {
    let (host_path, proxies_path): (&[&str], &[&str]) = if core_config_uses_v8(document) {
        (&["server", "host"], &["server", "trusted-proxies"])
    } else {
        (&["host"], &["trusted-proxies"])
    };

    let mut changed = set_core_yaml_path_value(document, host_path, Value::String("127.0.0.1".into()))?;
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let mut items = nested_yaml_value(root, proxies_path)
        .and_then(Value::as_sequence)
        .cloned()
        .unwrap_or_default();

    if !items.iter().any(|item| item.as_str() == Some("127.0.0.1")) {
        items.push(Value::String("127.0.0.1".into()));
        changed |= set_core_yaml_path_value(document, proxies_path, Value::Sequence(items))?;
    }
    Ok(changed)
}
