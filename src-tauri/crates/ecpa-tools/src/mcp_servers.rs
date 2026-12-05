use ecpa_core::{ensure_json_object_entry, openclaw_agent_config_path};
use ecpa_core::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpServer {
    pub id: String,
    pub name: String,
    pub transport: String, /* "stdio" | "sse" | "http" */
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
    let dir = core_base_dir()?;
    Ok(dir.join("mcp-servers.json"))
}

pub(crate) fn read_servers_from_path(path: &Path) -> Result<Vec<McpServer>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read MCP servers file: {e}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Vec<McpServer>>(trimmed)
        .map_err(|e| format!("Corrupt MCP servers file: {e}"))
}

pub(crate) fn write_servers_to_path(path: &Path, servers: &[McpServer]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(servers)
        .map_err(|e| format!("Failed to serialize MCP servers: {e}"))?;
    write_bytes_atomically(path, &bytes)
}

pub(crate) fn read_servers() -> Result<Vec<McpServer>, String> {
    let path = mcp_servers_file_path()?;
    read_servers_from_path(&path)
}

pub(crate) fn write_servers(servers: &[McpServer]) -> Result<(), String> {
    let path = mcp_servers_file_path()?;
    write_servers_to_path(&path, servers)
}

pub(crate) fn generate_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let cleaned = if trimmed.is_empty() { "server" } else { trimmed };
    let mut base = format!("mcp-{}", cleaned);
    if base.len() > 48 {
        base.truncate(48);
        base = base.trim_end_matches('-').to_string();
    }
    base
}

pub(crate) fn deduplicate_id(base: &str, existing_ids: &[String]) -> String {
    if !existing_ids.iter().any(|id| id == base) {
        return base.to_string();
    }
    let mut counter = 2;
    loop {
        let candidate = format!("{}-{}", base, counter);
        if !existing_ids.iter().any(|id| id == &candidate) {
            return candidate;
        }
        counter += 1;
    }
}

pub(crate) fn validate_server(server: &McpServer, existing_servers: &[McpServer]) -> Result<(), String> {
    if server.name.is_empty() {
        return Err("Server name cannot be empty".to_string());
    }
    if server.name.chars().count() > 80 {
        return Err("Server name cannot exceed 80 characters".to_string());
    }

    let is_update = existing_servers.iter().any(|s| s.id == server.id);
    if !is_update && existing_servers.len() >= 200 {
        return Err("Cannot exceed 200 MCP servers".to_string());
    }

    if existing_servers.iter().any(|s| s.id != server.id && s.name.eq_ignore_ascii_case(&server.name)) {
        return Err(format!("Server name '{}' already exists", server.name));
    }

    match server.transport.as_str() {
        "stdio" => {
            match &server.command {
                Some(cmd) if !cmd.trim().is_empty() => {}
                _ => return Err("stdio transport requires a command".to_string()),
            }
        }
        "sse" | "http" => {
            match &server.url {
                Some(url) if !url.trim().is_empty() => {}
                _ => return Err(format!("{} transport requires a url", server.transport)),
            }
        }
        other => {
            return Err(format!("Unsupported transport: '{other}'. Expected stdio, sse, or http"));
        }
    }

    if server.args.len() > 100 {
        return Err("Cannot exceed 100 args".to_string());
    }
    if server.env.len() > 50 {
        return Err("Cannot exceed 50 env entries".to_string());
    }
    if server.headers.len() > 50 {
        return Err("Cannot exceed 50 header entries".to_string());
    }

    for (k, v) in &server.env {
        if k.len() > 8192 || v.len() > 8192 {
            return Err("Env key or value exceeds 8192 characters".to_string());
        }
    }
    for (k, v) in &server.headers {
        if k.len() > 8192 || v.len() > 8192 {
            return Err("Header key or value exceeds 8192 characters".to_string());
        }
    }

    Ok(())
}

fn sanitize_server(mut server: McpServer) -> McpServer {
    server.name = server.name.trim().to_string();
    server.id = server.id.trim().to_string();
    server.transport = server.transport.trim().to_lowercase();
    server.command = server.command.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    server.url = server.url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    server.description = server.description.map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
    server
}

pub(crate) fn save_mcp_server_to_path(path: &Path, server: McpServer) -> Result<McpServer, String> {
    let mut servers = read_servers_from_path(path)?;
    let mut sanitized = sanitize_server(server);

    if sanitized.id.is_empty() {
        let slug = generate_slug(&sanitized.name);
        let existing_ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
        sanitized.id = deduplicate_id(&slug, &existing_ids);
    }

    validate_server(&sanitized, &servers)?;

    if let Some(pos) = servers.iter().position(|s| s.id == sanitized.id) {
        servers[pos] = sanitized.clone();
    } else {
        servers.push(sanitized.clone());
    }

    write_servers_to_path(path, &servers)?;
    Ok(sanitized)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn list_mcp_servers() -> Result<Vec<McpServer>, String> {
    let path = mcp_servers_file_path()?;
    list_mcp_servers_from_path(&path)
}

pub(crate) fn list_mcp_servers_from_path(path: &Path) -> Result<Vec<McpServer>, String> {
    let mut servers = read_servers_from_path(path)?;
    servers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(servers)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_mcp_server(server: McpServer) -> Result<McpServer, String> {
    let path = mcp_servers_file_path()?;
    save_mcp_server_to_path(&path, server)
}

#[allow(dead_code)]
pub(crate) fn delete_mcp_server_from_path(path: &Path, id: &str) -> Result<(), String> {
    let mut servers = read_servers_from_path(path)?;
    let initial_len = servers.len();
    servers.retain(|s| s.id != id);
    if servers.len() == initial_len {
        return Err(format!("MCP server with id '{id}' not found"));
    }
    write_servers_to_path(path, &servers)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn delete_mcp_server(id: String) -> Result<(), String> {
    let mut servers = read_servers()?;
    let initial_len = servers.len();
    servers.retain(|s| s.id != id);
    if servers.len() == initial_len {
        return Err(format!("MCP server with id '{id}' not found"));
    }
    write_servers(&servers)
}

#[allow(dead_code)]
pub(crate) fn set_mcp_server_enabled_at_path(path: &Path, id: &str, enabled: bool) -> Result<McpServer, String> {
    let mut servers = read_servers_from_path(path)?;
    let server = servers
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    server.enabled = enabled;
    let updated = server.clone();
    write_servers_to_path(path, &servers)?;
    Ok(updated)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_mcp_server_enabled(id: String, enabled: bool) -> Result<McpServer, String> {
    let mut servers = read_servers()?;
    let server = servers
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;
    server.enabled = enabled;
    let updated = server.clone();
    write_servers(&servers)?;
    Ok(updated)
}

pub(crate) fn export_mcp_servers_from_list(servers: &[McpServer]) -> Result<String, String> {
    let mut mcp_servers_map = serde_json::Map::new();
    for server in servers {
        let mut entry = serde_json::Map::new();
        entry.insert("type".to_string(), Value::String(server.transport.clone()));
        if let Some(cmd) = &server.command {
            if !cmd.trim().is_empty() {
                entry.insert("command".to_string(), Value::String(cmd.clone()));
            }
        }
        if !server.args.is_empty() {
            entry.insert("args".to_string(), serde_json::to_value(&server.args).map_err(|e| e.to_string())?);
        }
        if !server.env.is_empty() {
            entry.insert("env".to_string(), serde_json::to_value(&server.env).map_err(|e| e.to_string())?);
        }
        if let Some(url) = &server.url {
            if !url.trim().is_empty() {
                entry.insert("url".to_string(), Value::String(url.clone()));
            }
        }
        if !server.headers.is_empty() {
            entry.insert("headers".to_string(), serde_json::to_value(&server.headers).map_err(|e| e.to_string())?);
        }
        mcp_servers_map.insert(server.name.clone(), Value::Object(entry));
    }

    let mut root = serde_json::Map::new();
    root.insert("mcpServers".to_string(), Value::Object(mcp_servers_map));
    serde_json::to_string_pretty(&root).map_err(|e| e.to_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn export_mcp_servers_json() -> Result<String, String> {
    let servers = read_servers()?;
    export_mcp_servers_from_list(&servers)
}

pub(crate) fn import_mcp_servers_json_to_path(path: &Path, raw: String) -> Result<ImportResult, String> {
    if raw.len() > 1024 * 1024 {
        return Err("Payload exceeds 1 MiB limit".to_string());
    }

    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse JSON: {e}"))?;

    let mut entries: Vec<(String, Value)> = Vec::new();

    if let Some(root_obj) = parsed.as_object() {
        if let Some(mcp_servers_val) = root_obj.get("mcpServers") {
            if let Some(mcp_obj) = mcp_servers_val.as_object() {
                for (name, val) in mcp_obj {
                    entries.push((name.clone(), val.clone()));
                }
            } else if let Some(mcp_arr) = mcp_servers_val.as_array() {
                for val in mcp_arr {
                    let name = val.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                    entries.push((name, val.clone()));
                }
            }
        } else {
            // bare map name -> config
            for (name, val) in root_obj {
                entries.push((name.clone(), val.clone()));
            }
        }
    } else if let Some(arr) = parsed.as_array() {
        for val in arr {
            let name = val.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            entries.push((name, val.clone()));
        }
    } else {
        return Err("JSON payload must be an object or array".to_string());
    }

    let mut servers = read_servers_from_path(path)?;
    let mut result = ImportResult::default();

    for (fallback_name, val) in entries {
        let obj = match val.as_object() {
            Some(o) => o,
            None => {
                let name = if fallback_name.is_empty() { "unnamed" } else { &fallback_name };
                result.skipped += 1;
                result.errors.push(format!("{name}: entry must be a JSON object"));
                continue;
            }
        };

        let explicit_name = obj.get("name").and_then(|n| n.as_str()).map(|s| s.to_string());
        let name = explicit_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name)
            .trim()
            .to_string();

        let transport = obj
            .get("type")
            .or_else(|| obj.get("transport"))
            .and_then(|v| v.as_str())
            .unwrap_or("stdio")
            .trim()
            .to_lowercase();

        let command = obj.get("command").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let url = obj.get("url").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let description = obj.get("description").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);

        let mut args = Vec::new();
        if let Some(args_val) = obj.get("args") {
            if let Some(args_arr) = args_val.as_array() {
                for a in args_arr {
                    if let Some(s) = a.as_str() {
                        args.push(s.to_string());
                    }
                }
            }
        }

        let mut env = BTreeMap::new();
        if let Some(env_val) = obj.get("env") {
            if let Some(env_obj) = env_val.as_object() {
                for (k, v) in env_obj {
                    let val_str = if let Some(s) = v.as_str() {
                        s.to_string()
                    } else if v.is_null() {
                        String::new()
                    } else {
                        v.to_string()
                    };
                    env.insert(k.clone(), val_str);
                }
            }
        }

        let mut headers = BTreeMap::new();
        if let Some(headers_val) = obj.get("headers") {
            if let Some(headers_obj) = headers_val.as_object() {
                for (k, v) in headers_obj {
                    let val_str = if let Some(s) = v.as_str() {
                        s.to_string()
                    } else if v.is_null() {
                        String::new()
                    } else {
                        v.to_string()
                    };
                    headers.insert(k.clone(), val_str);
                }
            }
        }

        let existing_index = servers.iter().position(|s| s.name.eq_ignore_ascii_case(&name));
        let id = match existing_index {
            Some(idx) => servers[idx].id.clone(),
            None => {
                let slug = generate_slug(&name);
                let existing_ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
                deduplicate_id(&slug, &existing_ids)
            }
        };

        let candidate = McpServer {
            id,
            name: name.clone(),
            transport,
            command,
            args,
            env,
            url,
            headers,
            enabled,
            description,
        };

        if let Err(reason) = validate_server(&candidate, &servers) {
            let label = if name.is_empty() { "unnamed" } else { &name };
            result.skipped += 1;
            result.errors.push(format!("{label}: {reason}"));
            continue;
        }

        match existing_index {
            Some(idx) => {
                servers[idx] = candidate;
                result.updated += 1;
            }
            None => {
                servers.push(candidate);
                result.added += 1;
            }
        }
    }

    write_servers_to_path(path, &servers)?;
    Ok(result)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn import_mcp_servers_json(raw: String) -> Result<ImportResult, String> {
    let path = mcp_servers_file_path()?;
    import_mcp_servers_json_to_path(&path, raw)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_mcp_skills_directory(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let path = core_base_dir()?;
    fs::create_dir_all(&path).map_err(|e| format!("Failed to create core directory: {e}"))?;
    app.host().open_path(&path)
}

fn home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn read_openclaw_config(path: &Path) -> Result<serde_json::Map<String, Value>, String> {
    if !path.exists() {
        return Ok(serde_json::Map::new());
    }
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read OpenClaw config file: {e}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::Map::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .or_else(|_| json5::from_str(trimmed))
        .map_err(|e| format!("Corrupt OpenClaw configuration file: {e}"))?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err("Corrupt OpenClaw configuration file: root must be an object".to_string()),
    }
}

fn write_openclaw_config(path: &Path, root: &serde_json::Map<String, Value>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&Value::Object(root.clone()))
        .map_err(|e| format!("Failed to serialize OpenClaw configuration: {e}"))?;
    write_bytes_atomically(path, &bytes)
}

pub(crate) fn sync_mcp_server_to_openclaw_config(
    server: &McpServer,
    config_path: &Path,
) -> Result<String, String> {
    let sanitized_name = server.name.trim();
    if sanitized_name.is_empty() {
        return Err("Server name cannot be empty".to_string());
    }
    if sanitized_name == "__proto__" {
        return Err("Server name cannot be '__proto__'".to_string());
    }

    let transport = server.transport.trim().to_lowercase();
    let mut server_obj = serde_json::Map::new();

    match transport.as_str() {
        "stdio" => {
            let command = match &server.command {
                Some(cmd) if !cmd.trim().is_empty() => cmd.trim().to_string(),
                _ => return Err("stdio transport requires a command".to_string()),
            };
            server_obj.insert("command".to_string(), Value::String(command));
            server_obj.insert(
                "args".to_string(),
                serde_json::to_value(&server.args).map_err(|e| e.to_string())?,
            );
            server_obj.insert(
                "env".to_string(),
                serde_json::to_value(&server.env).map_err(|e| e.to_string())?,
            );
            server_obj.insert("enabled".to_string(), Value::Bool(server.enabled));
        }
        "http" | "sse" => {
            let url = match &server.url {
                Some(u) if !u.trim().is_empty() => u.trim().to_string(),
                _ => return Err(format!("{transport} transport requires a url")),
            };
            let mapped_transport = if transport == "http" {
                "streamable-http"
            } else {
                "sse"
            };
            server_obj.insert("url".to_string(), Value::String(url));
            server_obj.insert(
                "transport".to_string(),
                Value::String(mapped_transport.to_string()),
            );
            server_obj.insert(
                "headers".to_string(),
                serde_json::to_value(&server.headers).map_err(|e| e.to_string())?,
            );
            server_obj.insert("enabled".to_string(), Value::Bool(server.enabled));
        }
        other => {
            return Err(format!(
                "Unsupported transport: '{other}'. Expected stdio, sse, or http"
            ));
        }
    }

    let mut root = read_openclaw_config(config_path)?;
    let mcp = ensure_json_object_entry(&mut root, "mcp");
    let servers = ensure_json_object_entry(mcp, "servers");
    servers.insert(sanitized_name.to_string(), Value::Object(server_obj));

    write_openclaw_config(config_path, &root)?;
    Ok(config_path.to_string_lossy().to_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn sync_mcp_server_to_openclaw(id: String) -> Result<String, String> {
    let servers = read_servers()?;
    let server = servers
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("MCP server with id '{id}' not found"))?;

    let home = home_directory().ok_or_else(|| "Failed to resolve home directory".to_string())?;
    let config_path = openclaw_agent_config_path(&home);
    sync_mcp_server_to_openclaw_config(&server, &config_path)
}

#[cfg(test)]
mod tests;
