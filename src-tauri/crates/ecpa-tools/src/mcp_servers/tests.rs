use super::*;
use std::fs;

fn temp_test_dir(name: &str) -> PathBuf {
    let unique = format!("cpa_test_mcp_{}_{}", name, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn slug_generation() {
    assert_eq!(generate_slug("My Server"), "mcp-my-server");
    assert_eq!(generate_slug("Special @#$ Chars!!"), "mcp-special-chars");
    assert_eq!(generate_slug("collapse---repeats"), "mcp-collapse-repeats");
    assert_eq!(generate_slug(""), "mcp-server");

    let long_name = "a".repeat(100);
    let long_slug = generate_slug(&long_name);
    assert!(long_slug.len() <= 48);
    assert!(long_slug.starts_with("mcp-"));

    let existing = vec!["mcp-server".to_string(), "mcp-server-2".to_string()];
    let dedup = deduplicate_id("mcp-server", &existing);
    assert_eq!(dedup, "mcp-server-3");
}

#[test]
fn stdio_missing_command_error() {
    let dir = temp_test_dir("stdio_missing_cmd");
    let file_path = dir.join("mcp-servers.json");

    let server = McpServer {
        id: String::new(),
        name: "Test stdio".to_string(),
        transport: "stdio".to_string(),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let err = save_mcp_server_to_path(&file_path, server).unwrap_err();
    assert!(err.contains("stdio transport requires a command"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn http_missing_url_error() {
    let dir = temp_test_dir("http_missing_url");
    let file_path = dir.join("mcp-servers.json");

    let server = McpServer {
        id: String::new(),
        name: "Test http".to_string(),
        transport: "http".to_string(),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let err = save_mcp_server_to_path(&file_path, server).unwrap_err();
    assert!(err.contains("http transport requires a url"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_name_rejection() {
    let dir = temp_test_dir("dup_name");
    let file_path = dir.join("mcp-servers.json");

    let server1 = McpServer {
        id: "id-1".to_string(),
        name: "Same Name".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let res1 = save_mcp_server_to_path(&file_path, server1);
    assert!(res1.is_ok());

    let server2 = McpServer {
        id: "id-2".to_string(),
        name: "Same Name".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let err = save_mcp_server_to_path(&file_path, server2).unwrap_err();
    assert!(err.contains("already exists"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_from_claude_desktop_map_shape() {
    let dir = temp_test_dir("claude_map");
    let file_path = dir.join("mcp-servers.json");

    let json = r#"{
            "mcpServers": {
                "filesystem": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem"],
                    "env": { "DIR": "/test" }
                },
                "remote-server": {
                    "type": "sse",
                    "url": "https://example.com/sse",
                    "headers": { "Authorization": "Bearer token" }
                }
            }
        }"#;

    let result = import_mcp_servers_json_to_path(&file_path, json.to_string()).unwrap();
    assert_eq!(result.added, 2);
    assert_eq!(result.updated, 0);
    assert_eq!(result.skipped, 0);
    assert!(result.errors.is_empty());

    let loaded = read_servers_from_path(&file_path).unwrap();
    assert_eq!(loaded.len(), 2);

    let fs_srv = loaded.iter().find(|s| s.name == "filesystem").unwrap();
    assert_eq!(fs_srv.transport, "stdio");
    assert_eq!(fs_srv.command, Some("npx".to_string()));
    assert_eq!(fs_srv.args, vec!["-y", "@modelcontextprotocol/server-filesystem"]);
    assert_eq!(fs_srv.env.get("DIR").map(|s| s.as_str()), Some("/test"));

    let remote_srv = loaded.iter().find(|s| s.name == "remote-server").unwrap();
    assert_eq!(remote_srv.transport, "sse");
    assert_eq!(remote_srv.url, Some("https://example.com/sse".to_string()));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_from_array_with_one_invalid_entry_counted_as_skipped() {
    let dir = temp_test_dir("array_invalid_entry");
    let file_path = dir.join("mcp-servers.json");

    let json = r#"[
            {
                "name": "valid-stdio",
                "type": "stdio",
                "command": "echo"
            },
            {
                "name": "invalid-stdio",
                "type": "stdio"
            },
            {
                "name": "valid-http",
                "type": "http",
                "url": "https://api.example.com"
            }
        ]"#;

    let result = import_mcp_servers_json_to_path(&file_path, json.to_string()).unwrap();
    assert_eq!(result.added, 2);
    assert_eq!(result.updated, 0);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains("invalid-stdio"));
    assert!(result.errors[0].contains("stdio transport requires a command"));

    let loaded = read_servers_from_path(&file_path).unwrap();
    assert_eq!(loaded.len(), 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_round_trip_re_importable() {
    let dir = temp_test_dir("export_round_trip");
    let file_path = dir.join("mcp-servers.json");

    let s1 = McpServer {
        id: "mcp-local".to_string(),
        name: "Local Service".to_string(),
        transport: "stdio".to_string(),
        command: Some("run-server".to_string()),
        args: vec!["--port".to_string(), "8080".to_string()],
        env: BTreeMap::from([("KEY".to_string(), "VAL".to_string())]),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: Some("Description here".to_string()),
    };

    let s2 = McpServer {
        id: "mcp-remote".to_string(),
        name: "Remote API".to_string(),
        transport: "http".to_string(),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: Some("https://example.com/mcp".to_string()),
        headers: BTreeMap::from([("X-Token".to_string(), "secret".to_string())]),
        enabled: true,
        description: None,
    };

    write_servers_to_path(&file_path, &[s1.clone(), s2.clone()]).unwrap();
    let loaded_for_export = read_servers_from_path(&file_path).unwrap();
    let exported_json = export_mcp_servers_from_list(&loaded_for_export).unwrap();

    let dir2 = temp_test_dir("export_round_trip_target");
    let file_path2 = dir2.join("mcp-servers.json");

    let import_res = import_mcp_servers_json_to_path(&file_path2, exported_json).unwrap();
    assert_eq!(import_res.added, 2);
    assert_eq!(import_res.updated, 0);
    assert_eq!(import_res.skipped, 0);
    assert!(import_res.errors.is_empty());

    let imported = read_servers_from_path(&file_path2).unwrap();
    assert_eq!(imported.len(), 2);

    let local = imported.iter().find(|s| s.name == "Local Service").unwrap();
    assert_eq!(local.transport, "stdio");
    assert_eq!(local.command, Some("run-server".to_string()));
    assert_eq!(local.args, vec!["--port", "8080"]);
    assert_eq!(local.env.get("KEY").map(|s| s.as_str()), Some("VAL"));

    let remote = imported.iter().find(|s| s.name == "Remote API").unwrap();
    assert_eq!(remote.transport, "http");
    assert_eq!(remote.url, Some("https://example.com/mcp".to_string()));
    assert_eq!(remote.headers.get("X-Token").map(|s| s.as_str()), Some("secret"));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

struct TempHomeGuard {
    home_dir: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    prev_userprofile: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl TempHomeGuard {
    fn new(name: &str) -> Self {
        let lock = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_test_dir(name);
        let prev_home = std::env::var_os("HOME");
        let prev_userprofile = std::env::var_os("USERPROFILE");
        std::env::set_var("HOME", &dir);
        std::env::set_var("USERPROFILE", &dir);
        Self {
            home_dir: dir,
            prev_home,
            prev_userprofile,
            _lock: lock,
        }
    }
}

impl Drop for TempHomeGuard {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(val) => std::env::set_var("HOME", val),
            None => std::env::remove_var("HOME"),
        }
        match &self.prev_userprofile {
            Some(val) => std::env::set_var("USERPROFILE", val),
            None => std::env::remove_var("USERPROFILE"),
        }
        let _ = fs::remove_dir_all(&self.home_dir);
    }
}

#[test]
fn sync_creates_mcp_servers_without_dropping_unrelated_keys() {
    let guard = TempHomeGuard::new("sync_preserves_keys");
    let openclaw_dir = guard.home_dir.join(".openclaw");
    fs::create_dir_all(&openclaw_dir).unwrap();
    let config_file = openclaw_dir.join("openclaw.json");

    let initial_json = r#"{
            "unrelated_root": 42,
            "mcp": {
                "unrelated_mcp_key": "persisted",
                "servers": {
                    "existing_server": {
                        "command": "cat",
                        "args": ["-n"],
                        "env": {"TEST_VAR": "true"},
                        "enabled": true
                    }
                }
            }
        }"#;
    fs::write(&config_file, initial_json).unwrap();

    let stdio_server = McpServer {
        id: "mcp-test-stdio".to_string(),
        name: "test-stdio".to_string(),
        transport: "stdio".to_string(),
        command: Some("npx".to_string()),
        args: vec!["-y".to_string(), "test-pkg".to_string()],
        env: BTreeMap::from([("ENV_KEY".to_string(), "env_val".to_string())]),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let resolved_path = sync_mcp_server_to_openclaw_config(&stdio_server, &config_file).unwrap();
    assert_eq!(resolved_path, config_file.to_string_lossy().to_string());

    let http_server = McpServer {
        id: "mcp-test-http".to_string(),
        name: "test-http".to_string(),
        transport: "http".to_string(),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: Some("https://example.com/mcp-endpoint".to_string()),
        headers: BTreeMap::from([("Authorization".to_string(), "Bearer secret".to_string())]),
        enabled: false,
        description: None,
    };
    sync_mcp_server_to_openclaw_config(&http_server, &config_file).unwrap();

    let sse_server = McpServer {
        id: "mcp-test-sse".to_string(),
        name: "test-sse".to_string(),
        transport: "sse".to_string(),
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: Some("https://example.com/sse-endpoint".to_string()),
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };
    sync_mcp_server_to_openclaw_config(&sse_server, &config_file).unwrap();

    let updated_content = fs::read_to_string(&config_file).unwrap();
    let parsed: Value = serde_json::from_str(&updated_content).unwrap();

    // Unrelated root and mcp keys preserved
    assert_eq!(parsed["unrelated_root"], 42);
    assert_eq!(parsed["mcp"]["unrelated_mcp_key"], "persisted");

    // Existing server entry preserved
    let existing = &parsed["mcp"]["servers"]["existing_server"];
    assert_eq!(existing["command"], "cat");
    assert_eq!(existing["args"], serde_json::json!(["-n"]));
    assert_eq!(existing["enabled"], true);

    // Stdio server properly mapped
    let stdio_entry = &parsed["mcp"]["servers"]["test-stdio"];
    assert_eq!(stdio_entry["command"], "npx");
    assert_eq!(stdio_entry["args"], serde_json::json!(["-y", "test-pkg"]));
    assert_eq!(stdio_entry["env"]["ENV_KEY"], "env_val");
    assert_eq!(stdio_entry["enabled"], true);
    assert!(stdio_entry.get("transport").is_none());

    // HTTP server mapped with "streamable-http"
    let http_entry = &parsed["mcp"]["servers"]["test-http"];
    assert_eq!(http_entry["url"], "https://example.com/mcp-endpoint");
    assert_eq!(http_entry["transport"], "streamable-http");
    assert_eq!(http_entry["headers"]["Authorization"], "Bearer secret");
    assert_eq!(http_entry["enabled"], false);

    // SSE server mapped with "sse"
    let sse_entry = &parsed["mcp"]["servers"]["test-sse"];
    assert_eq!(sse_entry["url"], "https://example.com/sse-endpoint");
    assert_eq!(sse_entry["transport"], "sse");
    assert_eq!(sse_entry["enabled"], true);
}

#[test]
fn repeated_sync_replaces_rather_than_duplicates() {
    let guard = TempHomeGuard::new("sync_replaces");
    let openclaw_dir = guard.home_dir.join(".openclaw");
    fs::create_dir_all(&openclaw_dir).unwrap();
    let config_file = openclaw_dir.join("openclaw.json");

    let mut server = McpServer {
        id: "mcp-test-repeat".to_string(),
        name: "repeat-server".to_string(),
        transport: "stdio".to_string(),
        command: Some("cmd1".to_string()),
        args: vec!["--v1".to_string()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: false,
        description: None,
    };

    sync_mcp_server_to_openclaw_config(&server, &config_file).unwrap();

    let content_v1 = fs::read_to_string(&config_file).unwrap();
    let parsed_v1: Value = serde_json::from_str(&content_v1).unwrap();
    let servers_map_v1 = parsed_v1["mcp"]["servers"].as_object().unwrap();
    assert_eq!(servers_map_v1.len(), 1);
    assert_eq!(servers_map_v1["repeat-server"]["args"], serde_json::json!(["--v1"]));
    assert_eq!(servers_map_v1["repeat-server"]["enabled"], false);

    // Update server and sync again
    server.command = Some("cmd2".to_string());
    server.args = vec!["--v2".to_string()];
    server.enabled = true;

    sync_mcp_server_to_openclaw_config(&server, &config_file).unwrap();

    let content_v2 = fs::read_to_string(&config_file).unwrap();
    let parsed_v2: Value = serde_json::from_str(&content_v2).unwrap();
    let servers_map_v2 = parsed_v2["mcp"]["servers"].as_object().unwrap();
    assert_eq!(servers_map_v2.len(), 1);
    assert_eq!(servers_map_v2["repeat-server"]["command"], "cmd2");
    assert_eq!(servers_map_v2["repeat-server"]["args"], serde_json::json!(["--v2"]));
    assert_eq!(servers_map_v2["repeat-server"]["enabled"], true);
}

#[test]
fn corrupt_config_returns_error_and_leaves_file_untouched() {
    let guard = TempHomeGuard::new("corrupt_config");
    let openclaw_dir = guard.home_dir.join(".openclaw");
    fs::create_dir_all(&openclaw_dir).unwrap();
    let config_file = openclaw_dir.join("openclaw.json");

    let corrupt_content = "{ corrupt json: [unclosed";
    fs::write(&config_file, corrupt_content).unwrap();

    let server = McpServer {
        id: "mcp-test".to_string(),
        name: "test-server".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let result = sync_mcp_server_to_openclaw_config(&server, &config_file);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Corrupt OpenClaw configuration"));

    let file_after = fs::read_to_string(&config_file).unwrap();
    assert_eq!(file_after, corrupt_content);
}

#[test]
fn proto_and_empty_names_rejected() {
    let guard = TempHomeGuard::new("proto_rejected");
    let config_file = guard.home_dir.join(".openclaw").join("openclaw.json");

    let proto_server = McpServer {
        id: "mcp-proto".to_string(),
        name: "__proto__".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let err = sync_mcp_server_to_openclaw_config(&proto_server, &config_file).unwrap_err();
    assert!(err.contains("__proto__"));

    let empty_server = McpServer {
        id: "mcp-empty".to_string(),
        name: "   ".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec![],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    let err2 = sync_mcp_server_to_openclaw_config(&empty_server, &config_file).unwrap_err();
    assert!(err2.contains("empty"));
    assert!(!config_file.exists());
}

#[test]
fn sync_command_resolves_home_and_saves() {
    let guard = TempHomeGuard::new("cmd_sync");
    let openclaw_dir = guard.home_dir.join(".openclaw");
    fs::create_dir_all(&openclaw_dir).unwrap();
    let config_file = openclaw_dir.join("openclaw.json");

    let server = McpServer {
        id: "mcp-live-test".to_string(),
        name: "live-test".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: vec!["hello".to_string()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    };

    // Save server using regular save_mcp_server
    let saved = save_mcp_server(server).unwrap();

    let resolved_path = sync_mcp_server_to_openclaw(saved.id.clone()).unwrap();
    assert_eq!(resolved_path, config_file.to_string_lossy().to_string());

    let parsed: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed["mcp"]["servers"]["live-test"]["command"], "echo");

    // Clean up stored server
    let _ = delete_mcp_server(saved.id);
}
