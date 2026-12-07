use crate::{
    cmp_ignore_case, deduplicate_with, home_directory, read_openclaw_config, slugify,
    validate_openclaw_entry_name, write_openclaw_config,
};
use ecpa_core::{core_base_dir, ensure_json_object_entry, openclaw_agent_config_path, write_bytes_atomically};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpServer {
    pub id: String,
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportResult {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

fn mcp_servers_file_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join("mcp-servers.json"))
}

pub(crate) fn read_servers_from_path(path: &Path) -> Result<Vec<McpServer>, String> {
    if !path.exists() { return Ok(Vec::new()); }
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read MCP servers file: {e}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() { return Ok(Vec::new()); }
    serde_json::from_str(trimmed).map_err(|e| format!("Corrupt MCP servers file: {e}"))
}

pub(crate) fn write_servers_to_path(path: &Path, servers: &[McpServer]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(servers).map_err(|e| format!("Failed to serialize MCP servers: {e}"))?;
    write_bytes_atomically(path, &bytes)
}

fn mutate_servers<T>(path: &Path, f: impl FnOnce(&mut Vec<McpServer>) -> Result<T, String>) -> Result<T, String> {
    let mut servers = read_servers_from_path(path)?;
    let out = f(&mut servers)?;
    write_servers_to_path(path, &servers)?;
    Ok(out)
}

pub(crate) fn generate_slug(name: &str) -> String {
    let cleaned = slugify(name);
    let mut base = format!("mcp-{}", if cleaned.is_empty() { "server" } else { &cleaned });
    if base.len() > 48 {
        base.truncate(48);
        while base.ends_with('-') { base.pop(); }
    }
    base
}

#[cfg(test)]
pub(crate) fn deduplicate_id(base: &str, existing_ids: &[String]) -> String {
    deduplicate_with(base, |c| existing_ids.iter().any(|id| id == c))
}

fn trim_non_empty(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn optional_trimmed_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn extract_string_map(obj: &Map<String, Value>, key: &str) -> BTreeMap<String, String> {
    obj.get(key).and_then(Value::as_object).map(|map| {
        map.iter().map(|(k, v)| (k.clone(), match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        })).collect()
    }).unwrap_or_default()
}

fn validate_server_fields(server: &McpServer, is_update: bool, existing_count: usize, has_dup_name: bool) -> Result<(), String> {
    if server.name.is_empty() { return Err("Server name cannot be empty".into()); }
    if server.name.chars().count() > 80 { return Err("Server name cannot exceed 80 characters".into()); }
    if !is_update && existing_count >= 200 { return Err("Cannot exceed 200 MCP servers".into()); }
    if has_dup_name { return Err(format!("Server name '{}' already exists", server.name)); }
    match server.transport.as_str() {
        "stdio" if server.command.as_deref().is_some_and(|c| !c.trim().is_empty()) => {}
        "stdio" => return Err("stdio transport requires a command".into()),
        "sse" | "http" if server.url.as_deref().is_some_and(|u| !u.trim().is_empty()) => {}
        "sse" | "http" => return Err(format!("{} transport requires a url", server.transport)),
        other => return Err(format!("Unsupported transport: '{other}'. Expected stdio, sse, or http")),
    }
    if server.args.len() > 100 { return Err("Cannot exceed 100 args".into()); }
    for (map, limit_lbl, entry_lbl) in [(&server.env, "env", "Env"), (&server.headers, "header", "Header")] {
        if map.len() > 50 { return Err(format!("Cannot exceed 50 {limit_lbl} entries")); }
        if map.iter().any(|(k, v)| k.len() > 8192 || v.len() > 8192) {
            return Err(format!("{entry_lbl} key or value exceeds 8192 characters"));
        }
    }
    Ok(())
}

pub(crate) fn save_mcp_server_to_path(path: &Path, mut s: McpServer) -> Result<McpServer, String> {
    s.name = s.name.trim().into();
    s.id = s.id.trim().into();
    s.transport = s.transport.trim().to_lowercase();
    s.command = trim_non_empty(s.command);
    s.url = trim_non_empty(s.url);
    s.description = trim_non_empty(s.description);
    mutate_servers(path, |servers| {
        if s.id.is_empty() {
            s.id = deduplicate_with(&generate_slug(&s.name), |c| servers.iter().any(|e| e.id == c));
        }
        let pos = servers.iter().position(|e| e.id == s.id);
        let dup = servers.iter().any(|e| e.id != s.id && e.name.eq_ignore_ascii_case(&s.name));
        validate_server_fields(&s, pos.is_some(), servers.len(), dup)?;
        if let Some(i) = pos { servers[i] = s.clone(); } else { servers.push(s.clone()); }
        Ok(s)
    })
}

pub(crate) fn list_mcp_servers_from_path(path: &Path) -> Result<Vec<McpServer>, String> {
    let mut servers = read_servers_from_path(path)?;
    servers.sort_by(|a, b| cmp_ignore_case(&a.name, &b.name));
    Ok(servers)
}

pub(crate) fn delete_mcp_server_from_path(path: &Path, id: &str) -> Result<(), String> {
    mutate_servers(path, |servers| {
        let len = servers.len();
        servers.retain(|s| s.id != id);
        if servers.len() == len { return Err(format!("MCP server with id '{id}' not found")); }
        Ok(())
    })
}

pub(crate) fn set_mcp_server_enabled_at_path(path: &Path, id: &str, enabled: bool) -> Result<McpServer, String> {
    mutate_servers(path, |servers| {
        let srv = servers.iter_mut().find(|s| s.id == id).ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
        srv.enabled = enabled;
        Ok(srv.clone())
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_mcp_servers() -> Result<Vec<McpServer>, String> { list_mcp_servers_from_path(&mcp_servers_file_path()?) }

#[ecpa_macros::ecpa_command]
pub(crate) fn save_mcp_server(server: McpServer) -> Result<McpServer, String> { save_mcp_server_to_path(&mcp_servers_file_path()?, server) }

#[ecpa_macros::ecpa_command]
pub(crate) fn delete_mcp_server(id: String) -> Result<(), String> { delete_mcp_server_from_path(&mcp_servers_file_path()?, &id) }

#[ecpa_macros::ecpa_command]
pub(crate) fn set_mcp_server_enabled(id: String, enabled: bool) -> Result<McpServer, String> { set_mcp_server_enabled_at_path(&mcp_servers_file_path()?, &id, enabled) }

#[derive(Serialize)]
struct ExportedMcpServer<'a> {
    #[serde(rename = "type")]
    transport: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    args: &'a [String],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: &'a BTreeMap<String, String>,
}

pub(crate) fn export_mcp_servers_from_list(servers: &[McpServer]) -> Result<String, String> {
    let map: BTreeMap<&str, ExportedMcpServer<'_>> = servers.iter().map(|s| (s.name.as_str(), ExportedMcpServer {
        transport: &s.transport,
        command: s.command.as_deref().filter(|c| !c.trim().is_empty()),
        args: &s.args, env: &s.env,
        url: s.url.as_deref().filter(|u| !u.trim().is_empty()),
        headers: &s.headers,
    })).collect();
    serde_json::to_string_pretty(&json!({ "mcpServers": map })).map_err(|e| e.to_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn export_mcp_servers_json() -> Result<String, String> {
    export_mcp_servers_from_list(&read_servers_from_path(&mcp_servers_file_path()?)?)
}

fn collect_import_entries(parsed: &Value) -> Result<Vec<(&str, &Value)>, String> {
    fn from_array<'a>(arr: &'a [Value]) -> Vec<(&'a str, &'a Value)> {
        arr.iter().map(|v| (v.get("name").and_then(Value::as_str).unwrap_or(""), v)).collect()
    }
    if let Some(root) = parsed.as_object() {
        return Ok(match root.get("mcpServers") {
            Some(Value::Object(obj)) => obj.iter().map(|(k, v)| (k.as_str(), v)).collect(),
            Some(Value::Array(arr)) => from_array(arr),
            Some(_) => Vec::new(),
            None => root.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        });
    }
    parsed.as_array().map(|a| from_array(a)).ok_or_else(|| "JSON payload must be an object or array".into())
}

pub(crate) fn import_mcp_servers_json_to_path(path: &Path, raw: String) -> Result<ImportResult, String> {
    if raw.len() > 1024 * 1024 { return Err("Payload exceeds 1 MiB limit".into()); }
    let parsed: Value = serde_json::from_str(&raw).map_err(|e| format!("Failed to parse JSON: {e}"))?;
    let entries = collect_import_entries(&parsed)?;
    mutate_servers(path, |servers| {
        let mut existing_ids: HashSet<String> = servers.iter().map(|s| s.id.clone()).collect();
        let mut name_indices: HashMap<String, usize> = servers.iter().enumerate().map(|(i, s)| (s.name.to_ascii_lowercase(), i)).collect();
        let mut result = ImportResult::default();
        for (fallback_name, val) in entries {
            let Some(obj) = val.as_object() else {
                result.skipped += 1;
                result.errors.push(format!("{}: entry must be a JSON object", if fallback_name.is_empty() { "unnamed" } else { fallback_name }));
                continue;
            };
            let name = optional_trimmed_str(obj, "name").unwrap_or_else(|| fallback_name.trim().to_string());
            let name_key = name.to_ascii_lowercase();
            let existing_idx = name_indices.get(&name_key).copied();
            let id = existing_idx.map_or_else(
                || deduplicate_with(&generate_slug(&name), |c| existing_ids.contains(c)),
                |idx| servers[idx].id.clone(),
            );
            let candidate = McpServer {
                id, name: name.clone(),
                transport: obj.get("type").or_else(|| obj.get("transport")).and_then(Value::as_str).unwrap_or("stdio").trim().to_lowercase(),
                command: optional_trimmed_str(obj, "command"),
                args: obj.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
                env: extract_string_map(obj, "env"),
                url: optional_trimmed_str(obj, "url"),
                headers: extract_string_map(obj, "headers"),
                enabled: obj.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                description: optional_trimmed_str(obj, "description"),
            };
            if let Err(reason) = validate_server_fields(&candidate, existing_idx.is_some(), servers.len(), false) {
                result.skipped += 1;
                result.errors.push(format!("{}: {reason}", if name.is_empty() { "unnamed" } else { &name }));
                continue;
            }
            match existing_idx {
                Some(idx) => { servers[idx] = candidate; result.updated += 1; }
                None => {
                    existing_ids.insert(candidate.id.clone());
                    name_indices.insert(name_key, servers.len());
                    servers.push(candidate);
                    result.added += 1;
                }
            }
        }
        Ok(result)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn import_mcp_servers_json(raw: String) -> Result<ImportResult, String> {
    import_mcp_servers_json_to_path(&mcp_servers_file_path()?, raw)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_mcp_skills_directory(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let path = core_base_dir()?;
    fs::create_dir_all(&path).map_err(|e| format!("Failed to create core directory: {e}"))?;
    app.host().open_path(&path)
}

pub(crate) fn sync_mcp_server_to_openclaw_config(server: &McpServer, config_path: &Path) -> Result<String, String> {
    let sanitized_name = validate_openclaw_entry_name(&server.name, "Server")?;
    let transport = server.transport.trim().to_lowercase();
    let server_val = match transport.as_str() {
        "stdio" => {
            let cmd = server.command.as_deref().map(str::trim).filter(|c| !c.is_empty()).ok_or("stdio transport requires a command")?;
            json!({ "command": cmd, "args": server.args, "env": server.env, "enabled": server.enabled })
        }
        "http" | "sse" => {
            let url = server.url.as_deref().map(str::trim).filter(|u| !u.is_empty()).ok_or_else(|| format!("{transport} transport requires a url"))?;
            let mapped = if transport == "http" { "streamable-http" } else { "sse" };
            json!({ "url": url, "transport": mapped, "headers": server.headers, "enabled": server.enabled })
        }
        other => return Err(format!("Unsupported transport: '{other}'. Expected stdio, sse, or http")),
    };
    let mut root = read_openclaw_config(config_path)?;
    ensure_json_object_entry(ensure_json_object_entry(&mut root, "mcp"), "servers")
        .insert(sanitized_name.to_string(), server_val);
    write_openclaw_config(config_path, &root)?;
    Ok(config_path.to_string_lossy().into_owned())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn sync_mcp_server_to_openclaw(id: String) -> Result<String, String> {
    let server = read_servers_from_path(&mcp_servers_file_path()?)?.into_iter()
        .find(|s| s.id == id).ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    let home = home_directory().ok_or("Failed to resolve home directory")?;
    sync_mcp_server_to_openclaw_config(&server, &openclaw_agent_config_path(&home))
}

#[cfg(test)]
mod tests;
