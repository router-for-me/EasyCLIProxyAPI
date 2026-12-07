#![allow(dead_code)]

use super::*;
use std::ops::Deref;

pub(super) struct TestHome(pub(super) PathBuf);

impl TestHome {
    pub(super) fn new(name: &str) -> Self {
        Self(agent_test_home(name))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    pub(super) fn join(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.0.join(rel)
    }

    pub(super) fn mkdir(&self, rel: impl AsRef<Path>) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(&p).unwrap();
        p
    }

    pub(super) fn write(&self, rel: impl AsRef<Path>, content: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        write_file(&p, content);
        p
    }

    pub(super) fn write_json(&self, rel: impl AsRef<Path>, val: &serde_json::Value) -> PathBuf {
        let p = self.0.join(rel);
        write_json(&p, val);
        p
    }

    pub(super) fn write_exec(&self, rel: impl AsRef<Path>, content: &str) -> PathBuf {
        let p = self.0.join(rel);
        write_exec(&p, content);
        p
    }

    pub(super) fn read(&self, rel: impl AsRef<Path>) -> String {
        read_text(self.0.join(rel))
    }

    pub(super) fn read_json(&self, rel: impl AsRef<Path>) -> serde_json::Value {
        read_json(self.0.join(rel))
    }

    pub(super) fn read_toml(&self, rel: impl AsRef<Path>) -> toml_edit::DocumentMut {
        read_toml(self.0.join(rel))
    }
}

impl Deref for TestHome {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<Path> for TestHome {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn agent_test_home(name: &str) -> PathBuf {
    let path = crate::unique_test_temp_path(&format!("cpa-gui-agent-{name}"));
    fs::create_dir_all(&path).unwrap();
    path
}

pub(super) fn write_file(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let p = path.as_ref();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

pub(super) fn write_json(path: impl AsRef<Path>, val: &serde_json::Value) {
    write_file(path, serde_json::to_string_pretty(val).unwrap());
}

pub(super) fn write_exec(path: impl AsRef<Path>, content: &str) {
    let p = path.as_ref();
    write_file(p, content);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

pub(super) fn read_text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

pub(super) fn parse_json(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap()
}

pub(super) fn read_json(path: impl AsRef<Path>) -> serde_json::Value {
    parse_json(&read_text(path))
}

pub(super) fn yaml_json(raw: &str) -> serde_json::Value {
    serde_json::to_value(serde_norway::from_str::<serde_norway::Value>(raw).unwrap()).unwrap()
}

pub(super) fn parse_toml(raw: &str) -> toml_edit::DocumentMut {
    raw.parse().unwrap()
}

pub(super) fn read_toml(path: impl AsRef<Path>) -> toml_edit::DocumentMut {
    parse_toml(&read_text(path))
}

pub(super) fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

pub(super) fn test_asar_bytes(package: &[u8], offset: &str, size: u64) -> Vec<u8> {
    let header = serde_json::to_vec(&serde_json::json!({
        "files": { "package.json": { "offset": offset, "size": size } }
    }))
    .unwrap();
    let payload_size = (4 + header.len()).next_multiple_of(4) as u32;
    let header_size = 4 + payload_size;
    let mut archive = Vec::new();
    for value in [4, header_size, payload_size, header.len() as u32] {
        archive.extend_from_slice(&value.to_le_bytes());
    }
    archive.extend(header);
    archive.resize(8 + header_size as usize, 0);
    archive.extend_from_slice(package);
    archive
}

pub(super) fn write_minimal_asar(path: impl AsRef<Path>, package_json: &[u8]) {
    write_file(
        path,
        test_asar_bytes(package_json, "0", package_json.len() as u64),
    );
}

pub(super) fn model_opt(name: impl Into<String>) -> AgentModelOption {
    AgentModelOption {
        input_modalities: None,
        reasoning_levels: Vec::new(),
        harness_metadata: None,
        name: name.into(),
        alias: None,
        is_alias: false,
        context_window: Some(200_000),
    }
}

pub(super) trait ModelOptExt: Sized {
    fn ctx(self, context_window: Option<u64>) -> Self;
    fn alias(self, alias: impl Into<String>, is_alias: bool) -> Self;
    fn reasoning(self, levels: &[&str]) -> Self;
    fn modalities(self, mods: &[&str]) -> Self;
}

impl ModelOptExt for AgentModelOption {
    fn ctx(mut self, context_window: Option<u64>) -> Self {
        self.context_window = context_window;
        self
    }

    fn alias(mut self, alias: impl Into<String>, is_alias: bool) -> Self {
        self.alias = Some(alias.into());
        self.is_alias = is_alias;
        self
    }

    fn reasoning(mut self, levels: &[&str]) -> Self {
        self.reasoning_levels = strs(levels);
        self
    }

    fn modalities(mut self, mods: &[&str]) -> Self {
        self.input_modalities = Some(strs(mods));
        self
    }
}

pub(super) fn test_agent_models(names: &[&str]) -> Vec<AgentModelOption> {
    names.iter().map(|name| model_opt(*name)).collect()
}

pub(super) fn desktop_mapping(
    model: &str,
    alias: &str,
    context_1m: bool,
) -> ClaudeDesktopModelMapping {
    ClaudeDesktopModelMapping {
        model: model.into(),
        alias: alias.into(),
        context_1m,
    }
}

pub(super) fn custom_desktop_mappings(entries: &[(&str, &str)]) -> ClaudeDesktopModelMappings {
    ClaudeDesktopModelMappings {
        desktop_models: Some(
            entries
                .iter()
                .map(|(model, alias)| desktop_mapping(model, alias, false))
                .collect(),
        ),
        ..ClaudeDesktopModelMappings::all("")
    }
}

pub(super) fn test_codex_models(names: &[&str]) -> String {
    let payload = serde_json::json!({
        "models": names.iter().map(|name| serde_json::json!({ "id": name })).collect::<Vec<_>>()
    });
    let runtime = codex_catalog::parse_runtime_models(&payload).unwrap();
    codex_catalog::prepare_catalog(&runtime).unwrap().json
}

pub(super) fn test_codex_oauth_thinking_source(model: &str) -> ResolvedThinkingAliasSource {
    ResolvedThinkingAliasSource {
        source: ThinkingAliasSource {
            id: format!("codex-oauth:{model}"),
            model: model.to_string(),
            display_name: None,
            provider: "Codex OAuth".to_string(),
            kind: "codex-oauth".to_string(),
            protocol: "codex".to_string(),
            reasoning_levels: strs(&["low", "medium", "high", "xhigh", "max"]),
        },
        location: ThinkingAliasSourceLocation::Oauth {
            channel: "codex".to_string(),
            force_mapping: false,
        },
    }
}
