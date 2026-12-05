use crate::core_config::{core_config_uses_v8, nested_yaml_value, set_core_yaml_path_value};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReverseProxyConfig {
    pub enabled: bool,
    #[serde(rename = "listenHost", alias = "listen-host")]
    pub listen_host: String, // "0.0.0.0"
    #[serde(rename = "listenPort", alias = "listen-port")]
    pub listen_port: u16, // 443
    // 0 means "follow the kernel port"; a nonzero value is an explicit target
    // that is never rewritten to the kernel port.
    #[serde(default, alias = "target-port")]
    pub target_port: u16, // e.g. 8317
    #[serde(rename = "certPath", alias = "cert-path")]
    pub cert_path: String,
    #[serde(rename = "keyPath", alias = "key-path")]
    pub key_path: String,
}

/// Prepares the kernel configuration written at start-up. The reverse proxy
/// settings live in the GUI configuration only, so their presence in the kernel
/// document is limited to this decision of whether to harden the kernel.
///
/// The persisted target port is the configured contract, not a cache of the
/// kernel port: an explicit nonzero target is preserved and a 0 target keeps
/// following the kernel port at forwarding time, so neither is rewritten here.
pub fn prepare_core_start(
    document: &mut serde_norway::Value,
    proxy: Option<&ReverseProxyConfig>,
) -> Result<bool, String> {
    if !proxy.is_some_and(|config| config.enabled) {
        return Ok(false);
    }
    harden_core_config_document(document)
}

pub fn harden_core_config_document(document: &mut serde_norway::Value) -> Result<bool, String> {
    let v8 = core_config_uses_v8(document);
    let (host_path, proxies_path): (&[&str], &[&str]) = if v8 {
        (&["server", "host"], &["server", "trusted-proxies"])
    } else {
        (&["host"], &["trusted-proxies"])
    };

    let mut changed = set_core_yaml_path_value(
        document,
        host_path,
        serde_norway::Value::String("127.0.0.1".to_string()),
    )?;

    let (already_contains, existing_items) = {
        let root = document
            .as_mapping()
            .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
        match nested_yaml_value(root, proxies_path).and_then(|v| v.as_sequence()) {
            Some(seq) => {
                let contains = seq.iter().any(|item| item.as_str() == Some("127.0.0.1"));
                (contains, seq.clone())
            }
            None => (false, Vec::new()),
        }
    };

    if !already_contains {
        let mut new_seq = existing_items;
        new_seq.push(serde_norway::Value::String("127.0.0.1".to_string()));
        let proxies_changed = set_core_yaml_path_value(
            document,
            proxies_path,
            serde_norway::Value::Sequence(new_seq),
        )?;
        changed |= proxies_changed;
    }

    Ok(changed)
}
