use super::*;
use crate::test_support::{TempDir, TempHomeGuard};
use serde_json::json;

fn server(id: &str, name: &str, transport: &str, target: Option<&str>) -> McpServer {
    let is_stdio = transport == "stdio";
    McpServer {
        id: id.to_string(),
        name: name.to_string(),
        transport: transport.to_string(),
        command: is_stdio.then(|| target.map(str::to_string)).flatten(),
        args: Vec::new(),
        env: BTreeMap::new(),
        url: (!is_stdio).then(|| target.map(str::to_string)).flatten(),
        headers: BTreeMap::new(),
        enabled: true,
        description: None,
    }
}

#[test]
fn slug_generation() {
    for (input, expected) in [
        ("My Server", "mcp-my-server"),
        ("Special @#$ Chars!!", "mcp-special-chars"),
        ("collapse---repeats", "mcp-collapse-repeats"),
        ("", "mcp-server"),
    ] {
        assert_eq!(generate_slug(input), expected);
    }
    let long_slug = generate_slug(&"a".repeat(100));
    assert!(long_slug.len() <= 48 && long_slug.starts_with("mcp-"));

    let existing = vec!["mcp-server".to_string(), "mcp-server-2".to_string()];
    assert_eq!(deduplicate_id("mcp-server", &existing), "mcp-server-3");
}

#[test]
fn transport_validation_and_duplicate_name_rejection() {
    let dir = TempDir::new("validation");
    let path = dir.path().join("mcp-servers.json");

    let err = save_mcp_server_to_path(&path, server("", "Test stdio", "stdio", None)).unwrap_err();
    assert!(err.contains("stdio transport requires a command"));

    let err = save_mcp_server_to_path(&path, server("", "Test http", "http", None)).unwrap_err();
    assert!(err.contains("http transport requires a url"));

    save_mcp_server_to_path(&path, server("id-1", "Same Name", "stdio", Some("echo"))).unwrap();
    let err = save_mcp_server_to_path(&path, server("id-2", "Same Name", "stdio", Some("echo")))
        .unwrap_err();
    assert!(err.contains("already exists"));

    let toggled = set_mcp_server_enabled_at_path(&path, "id-1", false).unwrap();
    assert!(!toggled.enabled);
    delete_mcp_server_from_path(&path, "id-1").unwrap();
    assert!(list_mcp_servers_from_path(&path).unwrap().is_empty());
}

#[test]
fn import_from_claude_desktop_map_shape() {
    let dir = TempDir::new("claude_map");
    let path = dir.path().join("mcp-servers.json");
    let raw = json!({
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
    })
    .to_string();

    let result = import_mcp_servers_json_to_path(&path, raw).unwrap();
    assert_eq!(result, ImportResult { added: 2, updated: 0, skipped: 0, errors: vec![] });

    let loaded = list_mcp_servers_from_path(&path).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].name, "filesystem");
    assert_eq!(loaded[0].transport, "stdio");
    assert_eq!(loaded[0].command.as_deref(), Some("npx"));
    assert_eq!(loaded[0].args, vec!["-y", "@modelcontextprotocol/server-filesystem"]);
    assert_eq!(loaded[0].env.get("DIR").map(String::as_str), Some("/test"));

    assert_eq!(loaded[1].name, "remote-server");
    assert_eq!(loaded[1].transport, "sse");
    assert_eq!(loaded[1].url.as_deref(), Some("https://example.com/sse"));
}

#[test]
fn import_from_array_with_one_invalid_entry_counted_as_skipped() {
    let dir = TempDir::new("array_invalid");
    let path = dir.path().join("mcp-servers.json");
    let raw = json!([
        { "name": "valid-stdio", "type": "stdio", "command": "echo" },
        { "name": "invalid-stdio", "type": "stdio" },
        { "name": "valid-http", "type": "http", "url": "https://api.example.com" }
    ])
    .to_string();

    let result = import_mcp_servers_json_to_path(&path, raw).unwrap();
    assert_eq!((result.added, result.updated, result.skipped, result.errors.len()), (2, 0, 1, 1));
    assert!(result.errors[0].contains("invalid-stdio"));
    assert!(result.errors[0].contains("stdio transport requires a command"));
    assert_eq!(read_servers_from_path(&path).unwrap().len(), 2);
}

#[test]
fn export_round_trip_re_importable() {
    let dir1 = TempDir::new("export_src");
    let dir2 = TempDir::new("export_dst");
    let path1 = dir1.path().join("mcp-servers.json");
    let path2 = dir2.path().join("mcp-servers.json");

    let mut s1 = server("mcp-local", "Local Service", "stdio", Some("run-server"));
    s1.args = vec!["--port".into(), "8080".into()];
    s1.env.insert("KEY".into(), "VAL".into());
    s1.description = Some("Description here".into());

    let mut s2 = server("mcp-remote", "Remote API", "http", Some("https://example.com/mcp"));
    s2.headers.insert("X-Token".into(), "secret".into());

    write_servers_to_path(&path1, &[s1, s2]).unwrap();
    let exported = export_mcp_servers_from_list(&read_servers_from_path(&path1).unwrap()).unwrap();
    let res = import_mcp_servers_json_to_path(&path2, exported).unwrap();
    assert_eq!(res, ImportResult { added: 2, updated: 0, skipped: 0, errors: vec![] });

    let imported = list_mcp_servers_from_path(&path2).unwrap();
    assert_eq!(imported.len(), 2);
    assert_eq!(imported[0].command.as_deref(), Some("run-server"));
    assert_eq!(imported[0].args, vec!["--port", "8080"]);
    assert_eq!(imported[0].env.get("KEY").map(String::as_str), Some("VAL"));
    assert_eq!(imported[1].transport, "http");
    assert_eq!(imported[1].url.as_deref(), Some("https://example.com/mcp"));
    assert_eq!(imported[1].headers.get("X-Token").map(String::as_str), Some("secret"));
}

#[test]
fn sync_creates_mcp_servers_without_dropping_unrelated_keys() {
    let guard = TempHomeGuard::new("sync_preserves_keys");
    let config_file = guard.home().join(".openclaw/openclaw.json");
    fs::create_dir_all(config_file.parent().unwrap()).unwrap();
    fs::write(
        &config_file,
        json!({
            "unrelated_root": 42,
            "mcp": {
                "unrelated_mcp_key": "persisted",
                "servers": {
                    "existing_server": {
                        "command": "cat", "args": ["-n"],
                        "env": {"TEST_VAR": "true"}, "enabled": true
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut stdio = server("mcp-test-stdio", "test-stdio", "stdio", Some("npx"));
    stdio.args = vec!["-y".into(), "test-pkg".into()];
    stdio.env.insert("ENV_KEY".into(), "env_val".into());
    assert_eq!(
        sync_mcp_server_to_openclaw_config(&stdio, &config_file).unwrap(),
        config_file.to_string_lossy()
    );

    let mut http = server("mcp-test-http", "test-http", "http", Some("https://example.com/mcp-endpoint"));
    http.headers.insert("Authorization".into(), "Bearer secret".into());
    http.enabled = false;
    sync_mcp_server_to_openclaw_config(&http, &config_file).unwrap();

    let sse = server("mcp-test-sse", "test-sse", "sse", Some("https://example.com/sse-endpoint"));
    sync_mcp_server_to_openclaw_config(&sse, &config_file).unwrap();

    let parsed: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed["unrelated_root"], 42);
    assert_eq!(parsed["mcp"]["unrelated_mcp_key"], "persisted");
    let servers = &parsed["mcp"]["servers"];
    assert_eq!(servers["existing_server"]["command"], "cat");
    assert_eq!(servers["existing_server"]["args"], json!(["-n"]));
    assert_eq!(servers["existing_server"]["enabled"], true);

    assert_eq!(servers["test-stdio"]["command"], "npx");
    assert_eq!(servers["test-stdio"]["args"], json!(["-y", "test-pkg"]));
    assert_eq!(servers["test-stdio"]["env"]["ENV_KEY"], "env_val");
    assert!(servers["test-stdio"].get("transport").is_none());

    assert_eq!(servers["test-http"]["url"], "https://example.com/mcp-endpoint");
    assert_eq!(servers["test-http"]["transport"], "streamable-http");
    assert_eq!(servers["test-http"]["headers"]["Authorization"], "Bearer secret");
    assert_eq!(servers["test-http"]["enabled"], false);

    assert_eq!(servers["test-sse"]["url"], "https://example.com/sse-endpoint");
    assert_eq!(servers["test-sse"]["transport"], "sse");
    assert_eq!(servers["test-sse"]["enabled"], true);
}

#[test]
fn repeated_sync_replaces_rather_than_duplicates() {
    let guard = TempHomeGuard::new("sync_replaces");
    let config_file = guard.home().join(".openclaw/openclaw.json");

    let mut srv = server("mcp-test-repeat", "repeat-server", "stdio", Some("cmd1"));
    srv.args = vec!["--v1".into()];
    srv.enabled = false;
    sync_mcp_server_to_openclaw_config(&srv, &config_file).unwrap();
    let v1: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(v1["mcp"]["servers"].as_object().unwrap().len(), 1);
    assert_eq!(v1["mcp"]["servers"]["repeat-server"]["args"], json!(["--v1"]));

    srv.command = Some("cmd2".into());
    srv.args = vec!["--v2".into()];
    srv.enabled = true;
    sync_mcp_server_to_openclaw_config(&srv, &config_file).unwrap();
    let v2: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(v2["mcp"]["servers"].as_object().unwrap().len(), 1);
    assert_eq!(v2["mcp"]["servers"]["repeat-server"]["command"], "cmd2");
    assert_eq!(v2["mcp"]["servers"]["repeat-server"]["args"], json!(["--v2"]));
    assert_eq!(v2["mcp"]["servers"]["repeat-server"]["enabled"], true);
}

#[test]
fn corrupt_config_and_invalid_names_rejected() {
    let guard = TempHomeGuard::new("corrupt_and_invalid");
    let config_file = guard.home().join(".openclaw/openclaw.json");

    for (name, expected_err) in [("__proto__", "__proto__"), ("   ", "empty")] {
        let srv = server("mcp-bad", name, "stdio", Some("echo"));
        assert!(sync_mcp_server_to_openclaw_config(&srv, &config_file)
            .unwrap_err()
            .contains(expected_err));
    }
    assert!(!config_file.exists());

    fs::create_dir_all(config_file.parent().unwrap()).unwrap();
    let corrupt = "{ corrupt json: [unclosed";
    fs::write(&config_file, corrupt).unwrap();
    let srv = server("mcp-test", "test-server", "stdio", Some("echo"));
    assert!(sync_mcp_server_to_openclaw_config(&srv, &config_file)
        .unwrap_err()
        .contains("Corrupt OpenClaw configuration"));
    assert_eq!(fs::read_to_string(&config_file).unwrap(), corrupt);
}

#[test]
fn sync_command_resolves_home_and_saves() {
    let guard = TempHomeGuard::new("cmd_sync");
    let config_file = guard.home().join(".openclaw/openclaw.json");
    let mut srv = server("mcp-live-test", "live-test", "stdio", Some("echo"));
    srv.args = vec!["hello".into()];
    let saved = save_mcp_server(srv).unwrap();
    assert_eq!(
        sync_mcp_server_to_openclaw(saved.id.clone()).unwrap(),
        config_file.to_string_lossy()
    );
    let parsed: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed["mcp"]["servers"]["live-test"]["command"], "echo");
    let _ = delete_mcp_server(saved.id);
}
