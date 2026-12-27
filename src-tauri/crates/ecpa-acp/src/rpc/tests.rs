use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn only_structured_error_fields_classify_a_remote_rejection() {
    for status in [
        "INVALID_ARGUMENT",
        "UNAUTHENTICATED",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "UNAVAILABLE",
        "DEADLINE_EXCEEDED",
    ] {
        let failure = RpcFailure::remote(
            &json!({"code":-32603,"message":"not the status","data":{"error":{"status":status}}}),
        );
        assert!(matches!(failure, RpcFailure::Remote { kind, .. } if !matches!(kind, Rejection::Unknown)));
    }
    assert!(matches!(
        RpcFailure::remote(&json!({"code":-32603,"message":"UNAVAILABLE HTTP 503"})),
        RpcFailure::Remote { kind: Rejection::Unknown, .. }
    ));
    assert!(matches!(
        RpcFailure::remote(&json!({"code":-32000,"message":"only local UI detail"})),
        RpcFailure::Remote { kind: Rejection::Authentication, .. }
    ));
}

#[test]
fn identity_uses_only_latest_official_auth_result() {
    let valid = "I1117 01:41:28.850018 98 server_oauth.go:224] applyAuthResult: email=person@example.test, authMethod=consumer, quotaProject=";
    assert_eq!(email_from_auth_log(valid).as_deref(), Some("person@example.test"));
    assert_eq!(
        email_from_auth_log(&format!("{valid}\nunrelated email=other@example.test")).as_deref(),
        Some("person@example.test")
    );
    assert!(email_from_auth_log("user said applyAuthResult: email=other@example.test,").is_none());
    for email in ["", "unknown", "a@b@c.test", "person @example.test"] {
        let cleared = format!("{valid}\nI1117 server_oauth.go:224] applyAuthResult: email={email}, authMethod=consumer");
        assert!(email_from_auth_log(&cleared).is_none());
    }
}

#[cfg(windows)]
#[test]
fn windows_isolated_launch_handles_absolute_and_verbatim_profile_paths() {
    use super::super::{accounts, prepare_profile};
    let root = ecpa_core::unique_test_temp_path("acp Windows profile with spaces");
    let home = root.join("accounts").join("a".repeat(32)).join(accounts::ISOLATED_HOME);
    prepare_profile(&home).unwrap();
    for path in [&home, &home.canonicalize().unwrap()] {
        let command = command_with_args(Path::new("agy.exe"), path, "", &["--login"]).unwrap();
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, [std::ffi::OsStr::new("acp"), std::ffi::OsStr::new("--login")]);
        assert!(command.get_envs().any(|(k, v)| k == "USERPROFILE" && v == Some(path.as_os_str())));
        assert!(command.get_envs().any(|(k, v)| k == "SSH_CONNECTION" && v == Some(std::ffi::OsStr::new("127.0.0.1 0 127.0.0.1 0"))));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_isolated_launch_runs_npm_shims() {
    use super::super::{accounts, prepare_profile};
    let root = ecpa_core::unique_test_temp_path("acp Windows & profile");
    let home = root.join("accounts").join("a".repeat(32)).join(accounts::ISOLATED_HOME);
    prepare_profile(&home).unwrap();
    std::fs::write(
        root.join("probe.mjs"),
        "import assert from 'node:assert/strict';\nconst root = process.env.USERPROFILE;\nassert.equal(process.env.HOME, root);\nassert.equal(process.env.GEMINI_CLI_HOME, root);\nassert.equal(process.env.SSH_CONNECTION, '127.0.0.1 0 127.0.0.1 0');\nassert.deepEqual(process.argv.slice(2), ['acp', '--login']);\nconsole.log('ACP_WINDOWS_FIXTURE_OK');\n",
    ).unwrap();
    for name in ["agy.cmd", "agy.bat"] {
        let shim = root.join(name);
        std::fs::write(&shim, "@echo off\r\nnode \"%dp0%\\probe.mjs\" %*\r\n").unwrap();
        let output = command_with_args(&shim, &home, "", &["--login"]).unwrap().output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "ACP_WINDOWS_FIXTURE_OK");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires checksum-verified official CLI and a private synthetic Secret Service"]
fn official_isolated_credential_read_without_authorization() {
    use super::super::{accounts, prepare_profile};
    let executable = std::path::PathBuf::from(std::env::var_os("ECPA_ACP_UNAUTHORIZED_PROBE_CLI").unwrap());
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(root.file_name().unwrap().to_string_lossy().starts_with("ecpa-acp-integrated-"));
    assert_eq!(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").unwrap(), format!("unix:path={}/bus", root.display()).as_str());
    let control = std::env::var_os("ECPA_ACP_CONTROL_NO_SSH").is_some();
    for (id, marker) in [("a", "{"), ("b", "{}"), ("a", "{")] {
        let directory = root.join("accounts").join(id.repeat(32)).join(accounts::ISOLATED_HOME);
        prepare_profile(&directory).unwrap();
        let token = accounts::isolated_token(&directory);
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, marker).unwrap();
        let mut command = command(&executable, &directory, "").unwrap();
        if control { command.env_remove("SSH_CONNECTION"); }
        let mut client = Client::spawn_command(command).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        client.initialize(&cancel).unwrap();
        assert_eq!(client.session(&directory, &cancel).unwrap_err(), "Authentication required");
        assert!(client.account_email(&directory).is_none());
    }
}

#[test]
#[ignore]
fn official_acp_email_probe() {
    let profile = std::path::PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set profile"));
    let executable = std::path::PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set CLI"));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut client = Client::spawn(&executable, &profile, "").unwrap();
    client.initialize(&cancel).unwrap();
    client.session(&profile, &cancel).unwrap();
    assert!(client.account_email(&profile).is_some(), "Official CLI did not expose an email in its process log");
    println!("Official ACP email extraction passed; identity not printed, no model inference requested.");
}

#[test]
fn unresponsive_server_helper() {
    let Some(mode) = std::env::var_os("ECPA_ACP_RPC_TEST_HELPER") else {
        return;
    };
    if mode == "no-read" {
        std::thread::sleep(Duration::from_secs(15));
        return;
    }
    let mut request = String::new();
    std::io::stdin().read_line(&mut request).unwrap();
    if mode == "permission-session" {
        let prompt: Value = serde_json::from_str(&request).unwrap();
        let mut outcomes = Vec::new();
        for (index, session) in [json!("other"), Value::Null, json!("test")].into_iter().enumerate() {
            let id = format!("permission-{index}");
            println!("{}", json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":session,"toolCall":{"title":"api_client/lookup"},"options":[{"optionId":"once","kind":"allow_once"}]}}));
            std::io::stdout().flush().unwrap();
            let mut reply = String::new();
            std::io::stdin().read_line(&mut reply).unwrap();
            let reply: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(reply["id"], id);
            outcomes.push(reply["result"]["outcome"].clone());
        }
        println!("{}", json!({"jsonrpc":"2.0","id":prompt["id"],"result":outcomes}));
        std::io::stdout().flush().unwrap();
        return;
    }
    if mode == "permission-call-mcp-tool" {
        let prompt: Value = serde_json::from_str(&request).unwrap();
        let cases = [
            // Exact Antigravity CLI 1.5.26 call_mcp_tool payload for a declared api_client tool
            json!({"name":"call_mcp_tool","title":"MCP Tool bash","rawInput":{"ServerName":"api_client","ToolName":"bash","Arguments":{"command":"uname -a"}}}),
            // camelCase and snake_case rawInput variants
            json!({"name":"call_mcp_tool","rawInput":{"serverName":"api_client","toolName":"bash"}}),
            json!({"name":"call_mcp_tool","rawInput":{"server_name":"api_client","tool_name":"bash"}}),
            // Eager mode title with "Run " prefix
            json!({"title":"Run mcp_api_client_bash"}),
            // Disallowed: different MCP server
            json!({"name":"call_mcp_tool","title":"MCP Tool bash","rawInput":{"ServerName":"other_server","ToolName":"bash"}}),
            // Disallowed: undeclared tool on api_client
            json!({"name":"call_mcp_tool","title":"MCP Tool rm","rawInput":{"ServerName":"api_client","ToolName":"rm"}}),
            // Disallowed: built-in tool with matching name
            json!({"name":"run_command","title":"Run bash"}),
        ];
        let mut outcomes = Vec::new();
        for (index, tool_call) in cases.into_iter().enumerate() {
            let id = format!("mcp-{index}");
            println!("{}", json!({
                "jsonrpc":"2.0","id":id,"method":"session/request_permission",
                "params":{"sessionId":"test","toolCall":tool_call,"options":[
                    {"optionId":"allow","name":"Allow","kind":"allow_once"},
                    {"optionId":"deny","name":"Deny","kind":"reject_once"}
                ]}
            }));
            std::io::stdout().flush().unwrap();
            let mut reply = String::new();
            std::io::stdin().read_line(&mut reply).unwrap();
            let reply: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(reply["id"], id);
            outcomes.push(reply["result"]["outcome"].clone());
        }
        println!("{}", json!({"jsonrpc":"2.0","id":prompt["id"],"result":outcomes}));
        std::io::stdout().flush().unwrap();
        return;
    }
    if mode == "echo-params" {
        let mut req: Value = serde_json::from_str(&request).unwrap();
        loop {
            let id = req["id"].clone();
            let reply = if req["method"] == "initialize" {
                json!({"protocolVersion":1,"agentCapabilities":{"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}})
            } else {
                req["params"].clone()
            };
            println!("{}", json!({"jsonrpc":"2.0","id":id,"result":reply}));
            std::io::stdout().flush().unwrap();
            request.clear();
            if std::io::stdin().read_line(&mut request).unwrap() == 0 { break; }
            req = serde_json::from_str(&request).unwrap();
        }
        return;
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        if mode == "updates" {
            println!("{}", json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"test","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"still working"}}}}));
            std::io::stdout().flush().unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn unresponsive_client(mode: &str) -> Client {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "rpc::tests::unresponsive_server_helper", "--nocapture"])
        .env("ECPA_ACP_RPC_TEST_HELPER", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ecpa_core::configure_background_command(&mut command);
    Client::spawn_command(command).unwrap()
}

#[test]
fn only_the_active_prompt_can_request_its_declared_tool() {
    let mut client = unresponsive_client("permission-session");
    client.allow_api_tools(&[json!({"function":{"name":"lookup"}})]);
    let outcomes = client
        .call_with_timeout("session/prompt", json!({"sessionId":"test"}), &Arc::new(AtomicBool::new(false)), Duration::from_secs(3), |_| {})
        .unwrap();
    assert_eq!(outcomes, json!([{"outcome":"cancelled"},{"outcome":"cancelled"},{"outcome":"selected","optionId":"once"}]));
    assert!(client.cancelled_permission());
}

#[test]
fn call_mcp_tool_permission_matches_only_declared_api_client_tools() {
    let mut client = unresponsive_client("permission-call-mcp-tool");
    client.allow_api_tools(&[json!({"function":{"name":"bash"}})]);
    let outcomes = client
        .call_with_timeout("session/prompt", json!({"sessionId":"test"}), &Arc::new(AtomicBool::new(false)), Duration::from_secs(3), |_| {})
        .unwrap();
    assert_eq!(outcomes, json!([
        {"outcome":"selected","optionId":"allow"},
        {"outcome":"selected","optionId":"allow"},
        {"outcome":"selected","optionId":"allow"},
        {"outcome":"selected","optionId":"allow"},
        {"outcome":"cancelled"},
        {"outcome":"cancelled"},
        {"outcome":"cancelled"}
    ]));
    assert!(client.cancelled_permission());
}

#[test]
fn api_session_requests_eager_schemas_for_api_client_server() {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut client = unresponsive_client("echo-params");
    client.initialize(&cancel).unwrap();
    let without_tools = client.api_session(Path::new("/tmp/acp-test"), "be concise", &[], &cancel).unwrap();
    assert_eq!(without_tools["_meta"]["antigravity"]["systemPrompt"]["append"], "be concise");
    assert!(without_tools["_meta"]["antigravity"].get("eagerMcpServers").is_none());
    assert!(without_tools["_meta"]["agy"]["disabledTools"].is_array());

    let with_tools = client.api_session(
        Path::new("/tmp/acp-test"),
        "be concise",
        &[json!({"name":"api_client","command":"ecpa","args":["--cpa-acp-tools"],"env":[]})],
        &cancel,
    ).unwrap();
    assert_eq!(with_tools["_meta"]["antigravity"]["systemPrompt"]["append"], "be concise");
    assert_eq!(with_tools["_meta"]["antigravity"]["eagerMcpServers"], json!(["api_client"]));
    assert!(with_tools["_meta"]["agy"]["disabledTools"].is_array());
}

#[test]
fn silent_server_times_out_and_is_reaped() {
    let mut client = unresponsive_client("silent");
    let started = Instant::now();
    let error = client.call_with_timeout("initialize", json!({}), &Arc::new(AtomicBool::new(false)), Duration::from_millis(100), |_| {}).unwrap_err().local_message();
    assert!(error.contains("initialize timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5) && client.child.try_wait().unwrap().is_some());
}

#[test]
fn blocked_input_write_times_out_and_reaps_child() {
    let mut client = unresponsive_client("no-read");
    let started = Instant::now();
    let error = client.call_with_timeout("session/prompt", json!({"text":"x".repeat(2*1024*1024)}), &Arc::new(AtomicBool::new(false)), Duration::from_millis(150), |_| {}).unwrap_err().local_message();
    assert!(error.contains("write timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5) && client.child.try_wait().unwrap().is_some());
}

#[test]
fn progress_updates_do_not_extend_request_deadline() {
    let mut client = unresponsive_client("updates");
    let mut updates = 0;
    let error = client.call_with_timeout("session/prompt", json!({"sessionId":"test"}), &Arc::new(AtomicBool::new(false)), Duration::from_secs(1), |_| updates += 1).unwrap_err().local_message();
    assert!(updates > 0 && error.contains("session/prompt timed out"), "{error}");
    assert!(client.child.try_wait().unwrap().is_some());
}

#[test]
fn cancellation_interrupts_wait_and_reaps_child() {
    let mut client = unresponsive_client("silent");
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        signal.store(true, Ordering::Release);
    });
    let started = Instant::now();
    let error = client.call("session/prompt", json!({"sessionId":"test"}), &cancel, |_| {}).unwrap_err();
    trigger.join().unwrap();
    assert_eq!(error, "ACP request cancelled");
    assert!(started.elapsed() < Duration::from_secs(5) && client.child.try_wait().unwrap().is_some());
}

#[test]
fn pre_cancelled_request_is_not_sent() {
    let mut client = unresponsive_client("silent");
    let error = client.call("initialize", json!({}), &Arc::new(AtomicBool::new(true)), |_| {}).unwrap_err();
    assert_eq!(error, "ACP request cancelled");
    assert_eq!(client.next_id, 0);
    assert!(client.child.try_wait().unwrap().is_some());
}

#[test]
fn only_prompt_requests_use_the_long_generation_deadline() {
    assert_eq!(request_timeout("session/prompt"), Duration::from_secs(600));
    assert_eq!(request_timeout("authenticate"), Duration::from_secs(300));
    assert_eq!(request_timeout("session/new"), Duration::from_secs(30));
}
