use super::*;
use std::process::Stdio;

const LINK: &str = "https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&code_challenge_method=S256&state=fixture";

#[test]
fn extended_response_wait_is_bounded_and_debug_linux_only() {
    assert_eq!(response_wait_with_opt_in(false), Duration::from_secs(300));
    assert_eq!(
        response_wait_with_opt_in(true),
        Duration::from_secs(if cfg!(all(target_os = "linux", debug_assertions)) {
            900
        } else {
            300
        })
    );
}

#[test]
fn terminal_method_accepts_only_supported_invocation() {
    for env in [Value::Null, json!({})] {
        let value = json!({"authMethods":[{"id":"terminal-login","type":"terminal","args":["--login"],"env":env}]});
        assert!(matches!(
            TerminalLogin::advertised(&value),
            LoginAdvertisement::Supported(_)
        ));
    }
    for method in [
        json!({"id":"terminal-login","args":["--login"]}),
        json!({"id":"terminal-login","type":"terminal","args":["--login","--gemini-dir","other"]}),
        json!({"id":"terminal-login","type":"terminal","args":["--login"],"env":{"PATH":"other"}}),
    ] {
        assert!(matches!(
            TerminalLogin::advertised(&json!({"authMethods":[method]})),
            LoginAdvertisement::Incompatible
        ));
    }
    assert!(TerminalLogin::documented("Usage: agy acp [flags]\r\n  --login    Log in with Google interactively, then exit (ACP terminal auth)\r\n"));
    assert!(!TerminalLogin::documented(
        "  --login-file  Unrelated option\n"
    ));
    assert!(!TerminalLogin::documented("Pass --login to continue\n"));
    assert!(TerminalLogin::documented(
        "  --login  在终端交互式登录 Google\r\n"
    ));
}

#[test]
fn ambiguous_login_help_is_not_authorization_capability() {
    for line in [
        "--login=<token> Use a custom bearer credential",
        "--login Use a custom bearer credential",
        "--login is not supported in this build",
        "--login <token> Interactively sign in to Google",
        "--login string  Interactively sign in to Google",
    ] {
        assert!(!TerminalLogin::documented(line), "{line}");
    }
    assert!(TerminalLogin::documented(
        "  --login  Sign in interactively with your Google account"
    ));
}

#[cfg(unix)]
#[test]
fn absent_descriptor_resolves_only_when_installed_cli_documents_terminal_login() {
    use std::os::unix::fs::PermissionsExt;
    let root = ecpa_core::unique_test_temp_path("acp-manual-help");
    prepare_profile(&root).unwrap();
    let executable = root.join("agy");
    let cancel = Arc::new(AtomicBool::new(false));
    for supported in [true, false] {
        let help = if supported {
            "  --login   Log in with Google interactively, then exit (ACP terminal auth)"
        } else {
            "  --login-file   Unrelated option"
        };
        std::fs::write(&executable, format!(r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = '--help' ]; then printf '%s\n' 'Usage: agy acp [flags]' '{help}' >&2; exit 0; fi
done
read -r input
if [ "{supported}" = 'true' ]; then exit 17; fi
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"authMethods":[{{"id":"oauth-personal"}}]}}}}'
"#)).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = TerminalLogin::resolve(&executable, &root, "", &cancel);
        if supported {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(ref error) if error == UNSUPPORTED));
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn ambiguous_help_falls_back_to_advertisement_and_failed_rpc_is_not_unsupported() {
    use std::os::unix::fs::PermissionsExt;
    let root = ecpa_core::unique_test_temp_path("acp-help-negative");
    prepare_profile(&root).unwrap();
    let executable = root.join("agy");
    for (reply, expected) in [
        (
            r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"authMethods":[{"id":"terminal-login","type":"terminal","args":["--login"]}]}}'"#,
            None,
        ),
        (
            "exit 17",
            Some(
                "Could not verify Antigravity CLI terminal sign-in: ACP initialization failed",
            ),
        ),
    ] {
        std::fs::write(&executable, format!("#!/bin/sh\nfor arg; do [ \"$arg\" != --help ] || {{ printf '%s\\n' 'Usage: agy acp [flags]' '--login Use a custom bearer credential' >&2; exit 0; }}; done\nread -r request\n{reply}\n")).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result =
            TerminalLogin::resolve(&executable, &root, "", &Arc::new(AtomicBool::new(false)));
        assert_eq!(result.err().as_deref(), expected);
    }
    std::fs::write(
        &executable,
        "#!/bin/sh\necho $$ > child.pid\nwhile :; do :; done\n",
    )
    .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let marker = root.join("workspace/child.pid");
    let wait = marker.clone();
    let stop = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !wait.is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        flag.store(true, Ordering::Release);
    });
    assert_eq!(
        TerminalLogin::resolve(&executable, &root, "", &cancel)
            .err()
            .as_deref(),
        Some(CANCELLED)
    );
    stop.join().unwrap();
    #[cfg(target_os = "linux")]
    assert!(!Path::new("/proc")
        .join(std::fs::read_to_string(marker).unwrap().trim())
        .exists());
    std::fs::remove_dir_all(root).unwrap();
}

// This exercises the same decision as resolve() on Windows, even on
// Unix CI. Neither preflight step attests the login, so only the isolated
// fixed command can emit the validated prompt.
#[cfg(unix)]
#[test]
fn windows_fallback_requires_an_isolated_profile_and_a_valid_prompt() {
    use std::os::unix::fs::PermissionsExt;
    let root = ecpa_core::unique_test_temp_path("acp-windows-fallback");
    let home = root
        .join("accounts")
        .join("a".repeat(32))
        .join(accounts::ISOLATED_HOME);
    let legacy = root.join("legacy");
    for directory in [&home, &legacy] {
        prepare_profile(directory).unwrap();
    }
    let cli = root.join("agy");
    std::fs::write(&cli, format!(r#"#!/bin/sh
[ "$1" = acp ] || exit 2
if [ "$2" = --help ]; then
  exit 0
fi
if [ "$2" = --login ]; then
  [ "$#" -eq 2 ] && [ "$HOME" = "$GEMINI_CLI_HOME" ] && [ "$PWD" = "$HOME/workspace" ] || exit 3
  printf '\377localized preamble\r\n' >&2
  printf '%s\r\n' 'https://example.invalid/oauth' '{LINK}' >&2
  read -r input
  exit 4
fi
read -r input
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"authMethods":[{{"id":"oauth-personal"}}]}}}}'
"#)).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    assert_eq!(
        TerminalLogin::probe_help(&cli, &home, "", &cancel).unwrap(),
        None
    );
    for (profile, windows) in [(&home, false), (&legacy, true)] {
        assert_eq!(
            TerminalLogin::resolve_for_platform(&cli, profile, "", &cancel, windows)
                .err()
                .as_deref(),
            Some("Could not verify Antigravity CLI terminal sign-in: command help unavailable")
        );
    }
    let login = TerminalLogin::resolve_for_platform(&cli, &home, "", &cancel, true).unwrap();
    let auth = ManualAuth::default();
    let mut shown = false;
    let result = auth.run(
        login.command(&cli, &home, "").unwrap(),
        "fallback",
        &cancel,
        |link| {
            assert_eq!(link.url, LINK);
            shown = true;
            cancel.store(true, Ordering::Release);
            Ok(())
        },
    );
    assert!(shown);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert_eq!(
        auth.submit("fallback", "4/synthetic-code").unwrap_err(),
        INACTIVE
    );
    assert!(!accounts::isolated_token(&home).exists());
    assert_eq!(
        TerminalLogin::resolve_for_platform(&cli, &home, "", &cancel, true)
            .err()
            .as_deref(),
        Some(CANCELLED)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn windows_fallback_does_not_override_negative_capability_or_failed_rpc() {
    use std::os::unix::fs::PermissionsExt;
    let root = ecpa_core::unique_test_temp_path("acp-windows-negative");
    let home = root
        .join("accounts")
        .join("a".repeat(32))
        .join(accounts::ISOLATED_HOME);
    prepare_profile(&home).unwrap();
    let cli = root.join("agy");
    let cancel = Arc::new(AtomicBool::new(false));
    let absent = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"authMethods":[]}}'"#;
    for (help, reply, expected) in [
        ("printf '%s\\n' 'Usage: agy acp [flags]' '  --socket  Serve on a socket' >&2", absent, UNSUPPORTED),
        ("printf '%s\\n' 'Usage: agy acp [flags]' '  --login is not supported in this build' >&2", absent, UNSUPPORTED),
        (":", r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"authMethods":[{"id":"terminal-login","type":"terminal","args":["--login"],"env":{"HOME":"other"}}]}}'"#, UNSUPPORTED),
        (":", "exit 17", "Could not verify Antigravity CLI terminal sign-in: ACP initialization failed"),
    ] {
        std::fs::write(&cli, format!("#!/bin/sh\nif [ \"$2\" = --help ]; then {help}; exit 0; fi\nread -r input\n{reply}\n")).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(TerminalLogin::resolve_for_platform(&cli, &home, "", &cancel, true).err().as_deref(), Some(expected));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_piped_launcher_reaches_fixed_login_after_inconclusive_preflight() {
    let root = ecpa_core::unique_test_temp_path("acp Windows & fallback");
    let home = root
        .join("accounts")
        .join("a".repeat(32))
        .join(accounts::ISOLATED_HOME);
    prepare_profile(&home).unwrap();
    let cli = root.join("agy.ps1");
    std::fs::write(&cli, format!(r#"
if ($args[0] -ne 'acp') {{ exit 2 }}
if ($args[1] -eq '--help') {{ exit 0 }}
if ($args[1] -eq '--login') {{
  if ($args.Count -ne 2 -or $env:HOME -ne $env:USERPROFILE -or $env:HOME -ne $env:GEMINI_CLI_HOME) {{ exit 3 }}
  [Console]::Error.WriteLine('{LINK}')
  [void][Console]::ReadLine()
  exit 4
}}
[void][Console]::ReadLine()
[Console]::WriteLine('{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"authMethods":[{{"id":"oauth-personal"}}]}}}}')
"#)).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let login = TerminalLogin::resolve(&cli, &home, "", &cancel).unwrap();
    let auth = ManualAuth::default();
    let mut shown = false;
    let result = auth.run(
        login.command(&cli, &home, "").unwrap(),
        "win-launch",
        &cancel,
        |link| {
            assert_eq!(link.url, LINK);
            shown = true;
            cancel.store(true, Ordering::Release);
            Ok(())
        },
    );
    assert!(shown);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(!accounts::isolated_token(&home).exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn terminal_child_fixture() {
    let Ok(mode) = std::env::var("ECPA_MANUAL_CHILD_FIXTURE") else {
        return;
    };
    if mode == "early" {
        std::process::exit(3);
    }
    eprintln!("Open this link in a browser to log in with Google:\n  {LINK}");
    std::io::stderr().flush().unwrap();
    let mut line = String::new();
    assert!(std::io::stdin().read_line(&mut line).unwrap() > 0);
    if mode == "full-length" {
        assert_eq!(line, format!("{}\n", full_length_response()));
    } else {
        assert_eq!(line, "4/synthetic-code\n");
    }
    match mode.as_str() {
        "reject" => {
            eprintln!("invalid_grant private-fixture-marker");
            std::process::exit(1);
        }
        "network" => {
            eprintln!("proxyconnect tcp: connection refused private-fixture-marker");
            std::process::exit(1);
        }
        "unknown" => {
            eprintln!("private-fixture-marker");
            std::process::exit(1);
        }
        _ => println!("Logged in as fixture@example.test."),
    }
}

fn full_length_response() -> String {
    format!("4/{}z", "a".repeat(3069))
}

#[test]
fn authorization_maximum_length_reaches_child_without_truncation() {
    let auth = ManualAuth::default();
    let response = full_length_response();
    assert_eq!(response.len(), 3072);
    let result = auth.run(
        terminal_fixture("full-length"),
        "exact-length",
        &AtomicBool::new(false),
        |link| {
            let too_long = format!("{response}x");
            assert_eq!(auth.submit(&link.attempt, &too_long).unwrap_err(), INVALID);
            auth.submit(&link.attempt, &response)
        },
    );
    assert_eq!(result.unwrap().as_deref(), Some("fixture@example.test"));
}

fn terminal_fixture(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "manual_auth::tests::terminal_child_fixture",
            "--nocapture",
        ])
        .env("ECPA_MANUAL_CHILD_FIXTURE", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[test]
fn terminal_phase_outcomes_are_distinct_and_do_not_expose_child_output() {
    let auth = ManualAuth::default();
    let cancel = AtomicBool::new(false);
    for (mode, error) in [
        ("early", NO_LINK_EXIT),
        ("reject", REJECTED),
        ("network", NETWORK),
        ("unknown", FAILED),
    ] {
        let result = auth.run(terminal_fixture(mode), "once", &cancel, |link| {
            auth.submit(&link.attempt, "4/synthetic-code")
        });
        assert_eq!(result.unwrap_err(), error);
        assert_eq!(
            auth.submit("once", "4/synthetic-code").unwrap_err(),
            INACTIVE
        );
    }
    let result = auth.run_with_wait(
        terminal_fixture("ok"),
        "expire",
        &cancel,
        |link| {
            std::thread::sleep(Duration::from_millis(90));
            assert_eq!(
                auth.submit(&link.attempt, "4/synthetic-code").unwrap_err(),
                WAIT_EXPIRED
            );
            Ok(())
        },
        Duration::from_millis(40),
    );
    assert_eq!(result.unwrap_err(), WAIT_EXPIRED);
    let result = auth.run_with_wait(
        terminal_fixture("ok"),
        "queued",
        &cancel,
        |link| {
            auth.submit(&link.attempt, "4/synthetic-code")?;
            // The accepted submission survives even if the runner resumes after expiry.
            std::thread::sleep(Duration::from_millis(90));
            Ok(())
        },
        Duration::from_millis(40),
    );
    assert_eq!(result.unwrap().as_deref(), Some("fixture@example.test"));
}

#[cfg(unix)]
#[test]
fn terminal_closed_stdin_reports_delivery_failure() {
    let auth = ManualAuth::default();
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!(
            "exec 0<&-; printf '%s\\n' '{LINK}'; exec /bin/sleep 5"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let result = auth.run(command, "closed", &AtomicBool::new(false), |link| {
        auth.submit(&link.attempt, "4/synthetic-code")
    });
    assert_eq!(result.unwrap_err(), WRITE_FAILED);
}

#[test]
fn only_approved_terminal_urls_and_single_use_local_response() {
    let auth = ManualAuth::default();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "manual_auth::tests::terminal_child_fixture",
            "--nocapture",
        ])
        .env("ECPA_MANUAL_CHILD_FIXTURE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let result = auth
        .run(command, "once", &AtomicBool::new(false), |link| {
            assert!(link.url == LINK);
            assert_eq!(
                auth.submit("other", "4/synthetic-code").unwrap_err(),
                INACTIVE
            );
            for invalid in [
                "https://antigravity.google.evil.test/oauth-callback?code=a",
                "https://antigravity.google/oauth-callback?code=a&state=stale",
                "code\nextra",
            ] {
                assert_eq!(auth.submit(&link.attempt, invalid).unwrap_err(), INVALID);
            }
            auth.submit(&link.attempt, "4/synthetic-code")?;
            assert_eq!(
                auth.submit(&link.attempt, "4/synthetic-code").unwrap_err(),
                INACTIVE
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(result.as_deref(), Some("fixture@example.test"));
    assert!(official_state(
        &LINK.replace("accounts.google.com", "accounts.google.com.evil.test")
    )
    .is_none());
    assert!(validate_response(
        "https://antigravity.google/oauth-callback?code=synthetic&state=fixture",
        "fixture"
    )
    .is_some());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires checksum-verified CLI; sends a synthetic response only to a refused loopback proxy"]
fn official_synthetic_exchange_classifies_proxy_failure() {
    let cli = PathBuf::from(std::env::var_os("ECPA_ACP_UNAUTHORIZED_PROBE_CLI").unwrap());
    let root = ecpa_core::unique_test_temp_path("acp-manual-no-network");
    let profile = root
        .join("accounts")
        .join("a".repeat(32))
        .join(accounts::ISOLATED_HOME);
    prepare_profile(&profile).unwrap();
    let mut command = TerminalLogin
        .command(&cli, &profile, "http://127.0.0.1:1")
        .unwrap();
    command
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "");
    let auth = ManualAuth::default();
    let result = auth.run(command, "local-test", &AtomicBool::new(false), |link| {
        auth.submit(&link.attempt, "4/synthetic-ecpa-fixture")
    });
    assert_eq!(result.unwrap_err(), NETWORK);
    assert!(!accounts::isolated_token(&profile).exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires a checksum-verified official CLI; no authorization response is submitted"]
fn official_advertised_terminal_handoff_without_authorization() {
    let executable =
        PathBuf::from(std::env::var_os("ECPA_ACP_UNAUTHORIZED_PROBE_CLI").unwrap());
    let root = ecpa_core::unique_test_temp_path("acp-manual-official");
    let directory = root
        .join("accounts")
        .join("a".repeat(32))
        .join(accounts::ISOLATED_HOME);
    prepare_profile(&directory).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let plan = TerminalLogin::resolve(&executable, &directory, "", &cancel).unwrap();
    let command = plan.command(&executable, &directory, "").unwrap();
    let auth = ManualAuth::default();
    let mut received = false;
    let result = auth.run(command, "current", &cancel, |link| {
        assert!(official_state(&link.url).is_some());
        received = true;
        cancel.store(true, Ordering::Release);
        Ok(())
    });
    assert!(received);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert_eq!(
        auth.submit("current", "4/synthetic-code").unwrap_err(),
        INACTIVE
    );
    assert!(directory.join(".gemini/antigravity-cli/log").is_dir());
    std::fs::remove_dir_all(root).unwrap();
}
