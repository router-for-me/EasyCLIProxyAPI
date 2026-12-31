use super::support::*;
use super::*;

#[tokio::test]
async fn cancel_manual_core_update_while_background_cleanup_is_pending() {
    let app = AppHandle::mock();
    let shared = AutoUpdateOperationLock::default();
    let token = CancellationToken::new();
    let background = shared.try_download(token.clone()).unwrap();
    app.manage(shared.clone());
    app.manage(CoreDownloadState::default());
    let state = app.state::<CoreDownloadState>();
    let install = tokio::spawn(install_core_version(app.clone(), Some("8.1.41".into())));
    tokio::time::timeout(Duration::from_secs(2), token.cancelled()).await.unwrap();
    assert!(state.snapshot().running && state.snapshot().cancellable);
    cancel_core_install(state.clone());
    let result = tokio::time::timeout(Duration::from_secs(2), install).await.unwrap().unwrap();
    assert!(result.err().unwrap().contains("canceled"));
    assert!(!state.snapshot().running);
    assert_eq!(state.snapshot().phase, "Canceled");
    assert!(shared.try_operation().is_err());
    drop(background);
    assert!(shared.manual_operation().await.is_ok());
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self { Self(agent_test_home(name)) }
    fn dir(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(&p).unwrap();
        p
    }
    fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() { fs::create_dir_all(parent).unwrap(); }
        fs::write(&p, data).unwrap();
        p
    }
    fn write_all(&self, files: &[(&str, &[u8])]) { for &(rel, data) in files { self.write(rel, data); } }
    fn core_dirs(&self) -> (PathBuf, PathBuf, PathBuf) {
        (self.dir("cpa-core"), self.dir("cpa-core.staging"), self.0.join("cpa-core.rollback"))
    }
}
impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path { &self.0 }
}
impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn write_bin(dir: &Path, bytes: &[u8]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let p = dir.join(core_binary_name());
    fs::write(&p, bytes).unwrap();
    p
}
fn read_bin(dir: &Path) -> Vec<u8> { fs::read(dir.join(core_binary_name())).unwrap() }
fn assert_files(root: &Path, files: &[(&str, &[u8])]) { for &(rel, expected) in files { assert_eq!(fs::read(root.join(rel)).unwrap(), expected); } }
fn write_meta(dir: &Path, version: &str) {
    write_core_metadata(dir, &CoreMetadata { version: version.into(), asset_name: format!("{version}.tar.gz"), installed_at_unix: 1, manual_install_id: None }).unwrap();
}
fn parse_yaml(raw: &str) -> serde_norway::Value { serde_norway::from_str(raw).unwrap() }
fn migrate_v8(tpl: &str, legacy: &str) -> serde_norway::Value { parse_yaml(&migrate_legacy_core_config_to_v8(tpl, legacy).unwrap()) }
fn bind_loopback() -> (std::net::TcpListener, SocketAddr) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    (l, addr)
}
fn helper_cmd(bin: &Path, test_fn: &str, key: &str, val: impl AsRef<std::ffi::OsStr>, stdout: Stdio, stderr: Stdio) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args(["--exact", &format!("tests::core_runtime::{test_fn}"), "--nocapture"]).env(key, val).stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    configure_background_command(&mut cmd);
    cmd
}
fn core_child_sleep_command() -> Command {
    helper_cmd(&env::current_exe().unwrap(), "core_process_discovery_sleep_helper", "EASYCLIPROXYAPI_PROCESS_DISCOVERY_TEST_HELPER", "1", Stdio::null(), Stdio::null())
}
fn spawn_sleep() -> CoreChild { spawn_core_child(core_child_sleep_command()).unwrap() }
fn kill_reap(child: &mut Child) { let _ = child.kill(); let _ = child.wait(); }
fn setup_rollback(name: &str, installed: &[u8], staged: &[u8]) -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let root = TempDir::new(name);
    let (install, staging, rollback) = root.core_dirs();
    write_bin(&install, installed);
    write_bin(&staging, staged);
    (root, install, staging, rollback)
}
fn assert_tracked_status(port: u16, expected_ready: bool) {
    let (state, pid) = (CoreProcessState::new(false), std::process::id());
    state.adopt_process_ids(&env::current_exe().unwrap(), vec![pid]).unwrap();
    let status = current_core_status(Some(&state), Some(port)).unwrap();
    state.clear_adopted_processes().unwrap();
    assert_eq!((status.running, status.ready, status.process_id), (true, expected_ready, Some(pid)));
}
#[cfg(unix)]
fn file_mode(path: &Path) -> u32 { use std::os::unix::fs::PermissionsExt; fs::metadata(path).unwrap().permissions().mode() }
#[cfg(unix)]
fn file_ino(path: &Path) -> u64 { use std::os::unix::fs::MetadataExt; fs::metadata(path).unwrap().ino() }

#[test]
fn core_install_restores_runtime_for_either_startup_setting_or_running_core() {
    for (was_running, start, run) in (0..8).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0)) {
        let cfg = GuiConfigFile { start_core_on_launch: start, run_on_startup: run, ..GuiConfigFile::default() };
        assert_eq!(should_restore_core_after_install(was_running, &cfg, false), was_running || start || run);
        assert!(!should_restore_core_after_install(was_running, &cfg, true));
    }
}

#[test]
fn core_startup_retries_transient_failures_and_stops_after_success() {
    let mut calls = 0;
    assert_eq!(retry_core_operation(3, Duration::ZERO, || { calls += 1; if calls < 3 { Err("port busy") } else { Ok(()) } }), Ok(()));
    assert_eq!(calls, 3);
    calls = 0;
    assert!(retry_core_operation(3, Duration::ZERO, || { calls += 1; Ok::<_, String>(()) }).is_ok() && calls == 1);
}

#[test]
fn core_startup_retry_returns_last_failure() {
    let mut calls = 0;
    assert_eq!(retry_core_operation(3, Duration::ZERO, || { calls += 1; Err::<(), _>(calls) }), Err(3));
    assert_eq!(calls, 3);
}

#[test]
fn core_port_check_waits_for_release_and_rejects_busy_ports() {
    let (listener, address) = bind_loopback();
    assert!(!wait_for_core_port_release(address));
    drop(listener);
    let (listener, address) = bind_loopback();
    let server = thread::spawn(move || { listener.accept().unwrap(); });
    assert!(wait_for_core_port_release(address));
    server.join().unwrap();
}

#[test]
fn core_adoption_requires_a_live_process_and_ready_management_port() {
    let (_l, address) = bind_loopback();
    assert!(!core_processes_ready(&[], address) && core_processes_ready(&[std::process::id()], address));
    assert!(!core_processes_ready(&[std::process::id()], SocketAddr::from(([127, 0, 0, 1], 0))));
    let (prog, args) = if cfg!(windows) { ("cmd", ["/C", "exit 0"]) } else { ("sh", ["-c", "exit 0"]) };
    let mut child = Command::new(prog).args(args).spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    assert!(!core_processes_ready(&[pid], address));
}

#[test]
fn core_version_list_normalizes_sorts_and_filters_releases() {
    let releases: Vec<CoreReleaseVersion> = serde_json::from_str(
        r#"[{"tag_name":"v1.9.0"},{"tag_name":"1.10.0"},{"tag_name":"v1.10.0"},{"tag_name":"v2.0.0-beta.1"},{"tag_name":"v3.0.0","draft":true},{"tag_name":"invalid"},{"tag_name":"v1.8.0","prerelease":true}]"#,
    ).unwrap();
    let versions = core_version_options(releases, &current_core_platform().unwrap());
    let tags: Vec<&str> = versions.iter().map(|v| v.version.as_str()).collect();
    assert_eq!(tags, ["v2.0.0-beta.1", "v1.10.0", "v1.9.0", "v1.8.0"]);
    assert!(versions[0].prerelease && versions[3].prerelease && !versions[1].prerelease && !versions[1].asset_name.is_empty());
}

#[test]
fn core_version_list_falls_back_to_multiple_atom_entries() {
    const FEED: &str = r#"<feed><entry><link href="https://github.com/router-for-me/CLIProxyAPI/releases/tag/v1.9.0"/></entry><entry><title>v2.0.0-rc.1</title></entry><entry><title>v1.10.0</title></entry><entry><title>v1.10.0</title></entry><entry><title>invalid</title></entry></feed>"#;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let platform = current_core_platform().unwrap();
    for (status, api_body) in [
        ("403 Forbidden", r#"{"message":"rate limit exceeded"}"#),
        ("429 Too Many Requests", "rate limited"),
        ("200 OK", "invalid json"),
        ("200 OK", "[]"),
    ] {
        let (listener, addr) = bind_loopback();
        let source = VersionDownloadCandidate::custom(&format!("http://{addr}/"));
        let server = thread::spawn(move || {
            for (path, resp_status, body) in [(CORE_RELEASES_API_URL, status, api_body), (RELEASE_ATOM_URL, "200 OK", FEED)] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = [0; 8192];
                let n = stream.read(&mut buf).unwrap();
                assert!(String::from_utf8_lossy(&buf[..n]).contains(path));
                write!(stream, "HTTP/1.1 {resp_status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let versions = core_version_options(runtime.block_on(fetch_core_versions_from_source(&client, &source, None)).unwrap(), &platform);
        let tags: Vec<&str> = versions.iter().map(|v| v.version.as_str()).collect();
        assert_eq!(tags, ["v2.0.0-rc.1", "v1.10.0", "v1.9.0"]);
        assert!(versions[0].prerelease);
        server.join().unwrap();
    }
}

#[test]
fn archived_failed_rollback_survives_a_successful_retry_without_installed_binary() {
    let (_r, install, staging, rollback) = setup_rollback("archive-failed-rollback-retry", b"original", b"replacement");
    backup_core_for_rollback(&install, &staging, &rollback).unwrap();
    fs::remove_file(install.join(core_binary_name())).unwrap();
    let archived = archive_previous_core_rollback(&rollback).unwrap().unwrap();
    assert!(!rollback.exists());
    apply_staged_core_with_rollback(&install, &staging, &rollback, || Ok(())).unwrap();
    assert_eq!((read_bin(&install), read_bin(&archived.join("files"))), (b"replacement".to_vec(), b"original".to_vec()));
    assert!(archived.join("added-files.txt").is_file());
}

#[test]
fn retry_with_stale_backup_can_succeed_or_roll_back_without_losing_history() {
    for fail_restart in [false, true] {
        let name = if fail_restart { "archive-retry-restart-failure" } else { "archive-retry-success" };
        let (_r, install, staging, rollback) = setup_rollback(name, b"historical", b"next");
        backup_core_for_rollback(&install, &staging, &rollback).unwrap();
        write_bin(&install, b"current");
        let archived = archive_previous_core_rollback(&rollback).unwrap().unwrap();
        let res = apply_staged_core_with_rollback(&install, &staging, &rollback, || if fail_restart { Err("restart failed".into()) } else { Ok(()) });
        assert_eq!(res.is_err(), fail_restart);
        assert_eq!(read_bin(&install), if fail_restart { b"current".as_slice() } else { b"next".as_slice() });
        assert_eq!(read_bin(&archived.join("files")), b"historical");
        assert!(!rollback.exists());
    }
}

#[test]
fn rollback_archiving_handles_empty_partial_and_repeated_backups() {
    let root = TempDir::new("archive-partial-rollback");
    let rollback = root.join("cpa-core.rollback");
    assert!(archive_previous_core_rollback(&rollback).unwrap().is_none());
    fs::create_dir_all(&rollback).unwrap();
    let empty = archive_previous_core_rollback(&rollback).unwrap().unwrap();
    root.write("cpa-core.rollback/files/partial", b"retain me");
    let partial = archive_previous_core_rollback(&rollback).unwrap().unwrap();
    assert!(empty != partial && empty.is_dir() && !rollback.exists());
    assert_eq!(fs::read(partial.join("files/partial")).unwrap(), b"retain me");
}

#[test]
fn rollback_archive_failure_preserves_original_backup() {
    let root = TempDir::new("archive-rollback-failure");
    let rollback = root.dir("cpa-core.rollback");
    root.write_all(&[("cpa-core.rollback/original", b"recoverable"), ("cpa-core.rollback-history", b"occupied")]);
    assert!(archive_previous_core_rollback(&rollback).unwrap_err().contains("backup has been preserved"));
    assert_eq!(fs::read(rollback.join("original")).unwrap(), b"recoverable");
}

#[test]
fn retry_must_preserve_backup_from_failed_rollback() {
    let (_r, install, staging, rollback) = setup_rollback("review-preserve-failed-rollback", b"working-original", b"broken-update");
    backup_core_for_rollback(&install, &staging, &rollback).unwrap();
    write_bin(&install, b"broken-update");
    let err = apply_staged_core_with_rollback(&install, &staging, &rollback, || panic!("blocked update must not restart")).unwrap_err();
    assert!(err.contains("will not be overwritten") && staging.is_dir() && read_bin(&install) == b"broken-update");
    fs::remove_file(install.join(core_binary_name())).unwrap();
    assert!(apply_staged_core_with_rollback(&install, &staging, &rollback, || panic!("must not bypass backup protection")).is_err());
    assert_eq!(read_bin(&rollback.join("files")), b"working-original", "retry destroyed recoverable original binary");
}

#[test]
fn restored_rollback_allows_a_subsequent_successful_update() {
    let (_r, install, staging, rollback) = setup_rollback("rollback-restore-then-retry", b"working-original", b"working-update");
    backup_core_for_rollback(&install, &staging, &rollback).unwrap();
    assert!(backup_core_for_rollback(&install, &staging, &rollback).is_err());
    write_bin(&install, b"broken-update");
    restore_core_rollback(&install, &rollback).unwrap();
    assert!(read_bin(&install) == b"working-original" && !rollback.exists());
    apply_staged_core_with_rollback(&install, &staging, &rollback, || Ok(())).unwrap();
    assert!(read_bin(&install) == b"working-update" && !rollback.exists());
}

#[test]
fn core_process_starting_state_tracks_automatic_launch() {
    let state = CoreProcessState::new(true);
    assert!(state.is_starting());
    state.set_starting(false);
    assert!(!state.is_starting());
}

#[test]
fn executable_path_matching_keeps_core_instances_directory_scoped() {
    let root = TempDir::new("core-process-path-scope");
    let (first, second) = (write_bin(&root.dir("first/cpa-core"), b"first"), write_bin(&root.dir("second/cpa-core"), b"second"));
    assert!(executable_paths_match(&first, &first) && !executable_paths_match(&first, &second));
}

#[test]
fn core_process_discovery_sleep_helper() {
    if env::var_os("EASYCLIPROXYAPI_PROCESS_DISCOVERY_TEST_HELPER").is_some() { thread::sleep(Duration::from_secs(10)); }
}

#[test]
fn observed_child_exit_schedules_recovery_once_without_a_new_monitor() {
    let state = CoreProcessState::new(false);
    let pid = state.store_child(spawn_sleep()).unwrap();
    assert!(state.managed_pid() == Some(pid) && state.recovery.status().is_none());
    kill_reap(state.child.lock().unwrap().as_mut().unwrap());
    assert_eq!(state.managed_pid(), None);
    let status = state.recovery.status().unwrap();
    assert_eq!((status.phase, status.attempt), ("waiting", 1));
    assert!(status.detail.contains(&pid.to_string()));
    assert!(state.managed_pid().is_none() && state.recovery.status().unwrap().attempt == 1);
    state.recovery.cancel();
}

#[test]
fn intentional_child_stop_does_not_request_recovery() {
    let state = CoreProcessState::new(false);
    state.store_child(spawn_sleep()).unwrap();
    let mut unrelated = core_child_sleep_command().spawn().unwrap();
    stop_core_processes(&state, false).unwrap();
    assert!(unrelated.try_wait().unwrap().is_none());
    kill_reap(&mut unrelated);
    assert!(state.managed_pid().is_none() && !state.recovery.wants_running() && state.recovery.status().is_none());
}

#[test]
fn adopted_process_exit_also_requests_recovery() {
    let state = CoreProcessState::new(false);
    let mut child = spawn_sleep();
    state.adopt_process_ids(&env::current_exe().unwrap(), vec![child.id()]).unwrap();
    assert_eq!(state.managed_pid(), Some(child.id()));
    kill_reap(&mut child);
    assert!(state.managed_pid().is_none() && state.recovery.status().unwrap().phase == "waiting");
    state.recovery.cancel();
}

fn assert_core_child_survives(child: &mut Child) {
    thread::sleep(Duration::from_millis(200));
    let status = child.try_wait();
    kill_reap(child);
    assert!(status.unwrap().is_none(), "core exited with its launcher");
}

#[test]
fn core_child_survives_launcher_thread_exit() {
    let mut child = thread::spawn(spawn_sleep).join().unwrap();
    assert_core_child_survives(&mut child);
}

#[test]
fn core_child_survives_blocking_runtime_shutdown() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut child = rt.block_on(rt.spawn_blocking(spawn_sleep)).unwrap();
    drop(rt);
    assert_core_child_survives(&mut child);
}

#[test]
fn core_child_spawner_remains_available_after_spawn_failure() {
    let missing = TempDir::new("missing-core-spawner-binary").join(core_binary_name());
    assert!(spawn_core_child_on_lifetime_thread(Command::new(missing)).is_err());
    let mut child = thread::spawn(|| spawn_core_child_on_lifetime_thread(core_child_sleep_command()).unwrap()).join().unwrap();
    assert_core_child_survives(&mut child);
}

#[test]
fn exiting_during_core_startup_cancels_the_port_wait() {
    let state = std::sync::Arc::new(CoreProcessState::new(true));
    let (listener, address) = bind_loopback();
    drop(listener);
    let mut child = spawn_sleep();
    let pid = child.id();
    let exiting = state.clone();
    let exit = thread::spawn(move || { thread::sleep(Duration::from_millis(100)); exiting.shutting_down.store(true, Ordering::Release); });
    let started = Instant::now();
    let result = wait_for_core_management_port(&mut child, address, &state);
    drop(child);
    exit.join().unwrap();
    assert!(matches!(result, Err(CoreStartupFailure::ShuttingDown)) && started.elapsed() < Duration::from_secs(2) && !is_process_alive(pid));
}

#[test]
fn exiting_rejects_new_core_operations_and_cleans_up_an_in_flight_child() {
    let state = CoreProcessState::new(false);
    let child = spawn_sleep();
    let pid = child.id();
    state.shutting_down.store(true, Ordering::Release);
    assert!(lock_core_operation(&state).unwrap_err().contains("Application is exiting"));
    assert!(state.store_child(child).unwrap_err().contains("Application is exiting"));
    assert!(!is_process_alive(pid) && state.managed_pid().is_none());
}

#[cfg(windows)]
#[test]
fn core_config_file_lock_helper() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let Some(path) = env::var_os("EASYCLIPROXYAPI_CORE_FILE_LOCK_TEST_HELPER") else { return };
    let _file = File::options().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(path).unwrap();
    println!("CORE_FILE_LOCKED");
    io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(10));
}

#[cfg(windows)]
#[test]
fn updating_stops_an_adopted_core_without_a_port_before_replacing_its_config() {
    use std::io::BufRead;
    let root = TempDir::new("core-stop-before-replace");
    let (config_path, replacement) = (root.write(CORE_CONFIG_FILE, b"old config"), root.write("new-config.yaml", b"new config"));
    let binary_path = env::current_exe().unwrap();
    let mut child = helper_cmd(&binary_path, "core_config_file_lock_helper", "EASYCLIPROXYAPI_CORE_FILE_LOCK_TEST_HELPER", &config_path, Stdio::piped(), Stdio::null()).spawn().unwrap();
    let ready = io::BufReader::new(child.stdout.take().unwrap()).lines().any(|l| l.unwrap() == "CORE_FILE_LOCKED");
    let state = CoreProcessState::new(false);
    state.adopt_process_ids(&binary_path, vec![child.id()]).unwrap();
    let (l, addr) = bind_loopback();
    drop(l);
    let status = current_core_status(Some(&state), Some(addr.port())).unwrap();
    let locked_res = copy_core_file_replace(&replacement, &config_path);
    let stopped = pause_core_process_for_install(&state);
    let exited = child.try_wait().unwrap().is_some();
    let replace_res = copy_core_file_replace(&replacement, &config_path);
    kill_reap(&mut child);
    assert!(ready && status.running && !status.ready && locked_res.is_err() && stopped.unwrap() && exited);
    replace_res.unwrap();
    assert_eq!(fs::read(&config_path).unwrap(), b"new config");
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn core_child_owner_process_helper() {
    if env::var_os("EASYCLIPROXYAPI_CORE_OWNER_TEST_HELPER").is_none() { return; }
    let mut cmd = core_child_sleep_command();
    cmd.stdout(Stdio::inherit());
    let _child = spawn_core_child(cmd).unwrap();
    println!("CORE_CHILD_READY");
    io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(10));
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn core_child_stops_when_owner_process_is_killed() {
    use std::io::BufRead;
    let mut owner = helper_cmd(&env::current_exe().unwrap(), "core_child_owner_process_helper", "EASYCLIPROXYAPI_CORE_OWNER_TEST_HELPER", "1", Stdio::piped(), Stdio::null()).spawn().unwrap();
    let mut output = io::BufReader::new(owner.stdout.take().unwrap());
    let mut ready = false;
    loop {
        let mut line = String::new();
        match output.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line.trim() == "CORE_CHILD_READY" => { ready = true; break; }
            Ok(_) => {}
        }
    }
    let (killed, waited) = (owner.kill(), owner.wait());
    let started = Instant::now();
    let mut remaining = String::new();
    let drained = output.read_to_string(&mut remaining);
    assert!(ready, "owner did not finish spawning its core child");
    killed.unwrap();
    waited.unwrap();
    drained.unwrap();
    assert!(started.elapsed() < Duration::from_secs(5), "core kept output pipe open after owner was killed");
}

#[test]
fn running_core_process_discovery_ignores_the_same_binary_name_in_another_directory() {
    let root = TempDir::new("running-core-process-scope");
    let (b1, b2) = (root.dir("first/cpa-core").join(core_binary_name()), root.dir("second/cpa-core").join(core_binary_name()));
    let exe = env::current_exe().unwrap();
    fs::copy(&exe, &b1).unwrap();
    fs::copy(&exe, &b2).unwrap();
    let spawn = |b: &Path| helper_cmd(b, "core_process_discovery_sleep_helper", "EASYCLIPROXYAPI_PROCESS_DISCOVERY_TEST_HELPER", "1", Stdio::null(), Stdio::null()).spawn().unwrap();
    let (mut p1, mut p2) = (spawn(&b1), spawn(&b2));
    thread::sleep(Duration::from_millis(200));
    let cands = find_candidate_core_process_ids();
    let checks = [
        (p1.try_wait().unwrap().is_none(), p1.id(), process_executable_path(p1.id()), find_core_process_ids(&b1), b1),
        (p2.try_wait().unwrap().is_none(), p2.id(), process_executable_path(p2.id()), find_core_process_ids(&b2), b2),
    ];
    kill_reap(&mut p1);
    kill_reap(&mut p2);
    for (running, pid, actual, matches, expected) in checks {
        assert_eq!(matches, vec![pid], "running={running}, cand={}, actual={actual:?}, expected={expected:?}", cands.contains(&pid));
    }
}

#[test]
fn current_process_executable_path_can_be_resolved() {
    assert!(executable_paths_match(&env::current_exe().unwrap(), &process_executable_path(std::process::id()).unwrap()));
}

#[test]
fn core_process_state_tracks_and_releases_adopted_processes() {
    let (state, pid) = (CoreProcessState::new(false), std::process::id());
    state.adopt_process_ids(&env::current_exe().unwrap(), vec![pid, pid]).unwrap();
    assert_eq!(state.managed_pid(), Some(pid));
    let pids: Vec<u32> = state.take_adopted_processes().into_iter().map(|p| p.process_id).collect();
    assert!(pids == vec![pid] && state.managed_pid().is_none());
}

#[test]
fn tracked_core_stays_running_when_a_management_port_probe_misses() { assert_tracked_status(0, false); }

#[test]
fn tracked_core_is_ready_when_its_management_port_accepts_connections() {
    let (_l, addr) = bind_loopback();
    assert_tracked_status(addr.port(), true);
}

#[test]
fn manual_commit_clears_the_queue_even_when_bundled_restart_fails() {
    struct Queue(PathBuf);
    impl crate::runtime::UpdaterHooks for Queue {
        fn manual_core_installed(&self, _: &AppHandle) -> Result<(), String> {
            fs::remove_file(&self.0).map_err(|e| e.to_string())
        }
    }
    let root = TempDir::new("manual-core-commit");
    let (installed, staging, _) = root.core_dirs();
    let queue = root.join("queued-core");
    fs::write(&queue, b"older selection").unwrap();
    let app = AppHandle::mock();
    app.manage(crate::runtime::RegisteredUpdaterHooks(std::sync::Arc::new(Queue(queue.clone()))));
    CoreInstallSource::Automatic.committed(&app, &installed, None).unwrap();
    assert!(queue.exists());

    write_installed_metadata(&staging, "8.0.80".into(), "core.zip".into(), CoreInstallSource::Manual).unwrap();
    overlay_install_dir(&installed, &staging).unwrap();
    assert!(read_core_metadata(&installed).unwrap().manual_install_id.is_some());
    let committed = CoreInstallSource::Manual.committed(&app, &installed, Some("8.0.80"));
    let error = combine_install_and_restart_results(committed, Err("port busy".into())).unwrap_err();
    assert!(error.contains("port busy"));
    assert!(!queue.exists());
    let error = CoreInstallSource::Manual.committed(&app, &installed, Some("8.0.81")).unwrap_err();
    assert!(error.contains("failed to clear the queued automatic kernel update"));
    assert_eq!(fs::read_to_string(installed.join("cpa-gui-bundled-core-handled.txt")).unwrap(), "8.0.81");
}

#[test]
fn failed_manual_swap_restores_the_previous_install_identity() {
    let (_root, installed, staging, rollback) = setup_rollback("manual-core-identity", b"old", b"new");
    write_meta(&installed, "8.0.90");
    write_installed_metadata(&staging, "8.0.89".into(), "core.zip".into(), CoreInstallSource::Manual).unwrap();
    let outcome = apply_staged_core_with_rollback(&installed, &staging, &rollback, || Err("port busy".into()));
    assert!(outcome.is_err());
    let previous = read_core_metadata(&installed).unwrap();
    assert_eq!(previous.version, "8.0.90");
    assert_eq!(previous.manual_install_id, None);
}

#[test]
fn successful_core_install_remains_successful_when_restart_succeeds() {
    assert_eq!(combine_install_and_restart_results(Ok("installed"), Ok(())).unwrap(), "installed");
}

#[test]
fn successful_core_install_reports_automatic_restart_failure() {
    assert_eq!(combine_install_and_restart_results(Ok("installed"), Err("port busy".into())).unwrap_err(), "Kernel installed, but failed to automatically resume operation: port busy");
}

#[test]
fn failed_core_install_keeps_the_install_error_after_runtime_is_restored() {
    assert_eq!(combine_install_and_restart_results::<()>(Err("download cancelled".into()), Ok(())).unwrap_err(), "download cancelled");
}

#[test]
fn failed_core_install_reports_restart_failure_too() {
    assert_eq!(
        combine_install_and_restart_results::<()>(Err("checksum mismatch".into()), Err("port busy".into())).unwrap_err(),
        "checksum mismatch; failed to automatically restore the previous kernel running state: port busy"
    );
}

#[test]
fn replacing_a_core_preserves_only_regular_bundled_assets() {
    let root = TempDir::new("bundled-assets");
    let (source, target) = (root.dir("source"), root.dir("target"));
    root.write_all(&[
        ("source/CLIProxyAPI_7.2.83_linux_amd64.tar.gz", b"archive"),
        ("source/CLIProxyAPI_7.2.83_linux_amd64_no-plugin.tar.gz", b"portable"),
    ]);
    root.write(&format!("source/{CORE_CHECKSUMS_FILE}"), b"checksums");
    preserve_bundled_core_assets(&source, &target).unwrap();
    assert!(target.join("CLIProxyAPI_7.2.83_linux_amd64.tar.gz").is_file() && !target.join("CLIProxyAPI_7.2.83_linux_amd64_no-plugin.tar.gz").exists() && target.join(CORE_CHECKSUMS_FILE).is_file());
}

#[test]
fn overlaying_a_core_updates_packaged_files_and_preserves_plugins() {
    let root = TempDir::new("core-overlay-preserves-plugins");
    let (install, staging, _) = root.core_dirs();
    write_bin(&install, b"old core");
    write_bin(&staging, b"new core");
    root.write_all(&[
        ("cpa-core/README.md", b"old readme"), ("cpa-core/user-data.json", b"user data"),
        ("cpa-core/plugins/custom-router/plugin.js", b"custom plugin"),
        ("cpa-core.staging/README.md", b"new readme"),
        ("cpa-core.staging/plugins/bundled-router/plugin.js", b"bundled plugin"),
        ("cpa-core.staging/runtime/default.json", b"new runtime"),
    ]);
    #[cfg(unix)]
    let original_ino = file_ino(&install.join(core_binary_name()));
    overlay_install_dir(&install, &staging).unwrap();
    assert_files(&install, &[
        (core_binary_name(), b"new core"), ("README.md", b"new readme"), ("runtime/default.json", b"new runtime"),
        ("plugins/custom-router/plugin.js", b"custom plugin"), ("plugins/bundled-router/plugin.js", b"bundled plugin"),
        ("user-data.json", b"user data"),
    ]);
    #[cfg(unix)]
    assert_ne!(file_ino(&install.join(core_binary_name())), original_ino, "updated kernel must use a new inode");
    assert!(!staging.exists());
}

#[test]
fn installing_a_core_into_a_missing_directory_moves_the_complete_staging_tree() {
    let root = TempDir::new("core-overlay-first-install");
    let (install, staging) = (root.join("cpa-core"), root.dir("cpa-core.staging"));
    write_bin(&staging, b"new core");
    root.write(&format!("cpa-core.staging/{CORE_EXAMPLE_CONFIG_FILE}"), b"port: 8317\n");
    overlay_install_dir(&install, &staging).unwrap();
    assert!(read_bin(&install) == b"new core" && install.join(CORE_EXAMPLE_CONFIG_FILE).is_file() && !staging.exists());
}

fn run_config_migration_fixture(name: &str, old_cfg: &str, template: &str) -> (TempDir, String, serde_norway::Value) {
    let root = TempDir::new(name);
    let (source, target) = (root.dir("source"), root.dir("target"));
    fs::write(source.join(CORE_CONFIG_FILE), old_cfg).unwrap();
    fs::write(target.join(CORE_EXAMPLE_CONFIG_FILE), template).unwrap();
    migrate_core_config_for_update(&source, &target).unwrap();
    let migrated = fs::read_to_string(target.join(CORE_CONFIG_FILE)).unwrap();
    let doc = parse_yaml(&migrated);
    (root, migrated, doc)
}

#[test]
fn replacing_a_core_migrates_old_fields_into_the_new_template() {
    let old = "# Old comment\nhost: 127.0.0.1\nport: 9527\nnested:\n  keep: old\n  old-only: retained\nlist:\n  - old-a\n  - old-b\nextra: true\n";
    let tpl = "# New template\nhost: \"\"\nport: 8317\nnested:\n  keep: new-default\n  added: new-field\nlist:\n  - new-default\nnew-option: true\n";
    let (root, migrated, doc) = run_config_migration_fixture("core-config-migrate", old, tpl);
    assert!(migrated.contains("# New template"));
    assert_eq!((&doc["host"], &doc["port"], &doc["nested"]["keep"], &doc["nested"]["added"], &doc["nested"]["old-only"]), (&"127.0.0.1".into(), &9527.into(), &"old".into(), &"new-field".into(), &"retained".into()));
    assert_eq!((&doc["list"][0], &doc["list"][1], &doc["new-option"], &doc["extra"]), (&"old-a".into(), &"old-b".into(), &true.into(), &true.into()));
    assert_eq!(fs::read_to_string(root.join("target").join(CORE_EXAMPLE_CONFIG_FILE)).unwrap(), tpl);
}

#[test]
fn replacing_v7_with_v8_lifts_legacy_values_into_the_new_layout() {
    let old = "# User v7 config\nhost: 127.0.0.1\nport: 9527\nremote-management: {secret-key: user-secret}\napi-keys: [client-key]\nproxy-url: direct\nrouting: {strategy: fill-first, session-affinity: true, session-affinity-ttl: 2h}\nplugins: {configs: {local: {enabled: true}}, store-auth: {registry: stored-token}}\n";
    let tpl = "config-version: 8\nserver: {host: '', port: 8317}\nmanagement: {secret-key: ''}\naccess: {api-keys: [template-key]}\napi-keys: {codex: [{name: template-upstream, keys: []}]}\nrequests: {proxy-url: ''}\nrouting: {strategy: round-robin, session-affinity: false, session-affinity-ttl: 30m}\nplugins: {configs: {}, store-auth: {}}\n";
    let (_r, migrated, doc) = run_config_migration_fixture("core-config-v8-preserve", old, tpl);
    let s = core_config_settings_from_value(&doc).unwrap();
    assert_eq!((s.host.as_str(), s.port, s.api_keys, s.management_secret_key.as_deref(), s.proxy_url.as_str()), ("127.0.0.1", 9527, vec!["client-key".into()], Some("user-secret"), "direct"));
    assert_eq!((&doc["routing"]["strategy"], &doc["routing"]["session-affinity"], &doc["routing"]["session-affinity-ttl"]), (&"fill-first".into(), &true.into(), &"2h".into()));
    assert_eq!((&doc["plugins"]["configs"]["local"]["enabled"], &doc["plugins"]["store-auth"]["registry"], &doc["api-keys"]["codex"][0]["name"]), (&true.into(), &"stored-token".into(), &"template-upstream".into()));
    assert!(migrated.starts_with("config-version:") && doc.get("host").is_none() && doc.get("port").is_none());
}

#[test]
fn v8_core_updates_preserve_partially_migrated_config_and_credentials() {
    let root = TempDir::new("core-v8-partial-migration");
    let (install, staging) = (root.dir("cpa-core"), root.join("cpa-core.staging"));
    let cred = root.write("oauth/account.json", b"existing-credential");
    let legacy = "# User configuration\nusage-statistics-enabled: true\nhost: 127.0.0.1\nport: 9527\nauth-dir: ../oauth\napi-keys: [client-key]\nremote-management: {secret-key: user-secret}\nproxy-url: direct\nrequest-retry: 9\ncodex-api-key: [{api-key: upstream-key, base-url: 'https://example.invalid/v1'}]\noauth-model-alias: {codex: [{name: model, alias: custom-model}]}\n";
    let template = "observability: {usage: {usage-statistics-enabled: false}}\nserver: {host: '', port: 8317}\noauth: {auth-dir: '~/.cli-proxy-api'}\naccess: {api-keys: [your-api-key-1]}\nmanagement: {secret-key: ''}\nrequests: {proxy-url: ''}\nrouting: {retry: {request-retry: 3}}\n";
    for prefix in ["", "config-version: 7\n", "server: {host: 127.0.0.1}\n"] {
        let original = format!("{prefix}{legacy}");
        fs::write(install.join(CORE_CONFIG_FILE), &original).unwrap();
        for tpl_prefix in ["config-version: 8\n", ""] {
            fs::create_dir_all(&staging).unwrap();
            fs::write(staging.join(CORE_EXAMPLE_CONFIG_FILE), format!("{tpl_prefix}{template}")).unwrap();
            migrate_core_config_for_update(&install, &staging).unwrap();
            let migrated = fs::read_to_string(staging.join(CORE_CONFIG_FILE)).unwrap();
            overlay_install_dir(&install, &staging).unwrap();
            fs::write(install.join(CORE_CONFIG_FILE), &original).unwrap();
            let doc = parse_yaml(&migrated);
            let s = core_config_settings_from_value(&doc).unwrap();
            assert_eq!(doc["config-version"].as_u64(), Some(8));
            assert_eq!((s.auth_dir.as_str(), s.port, s.usage_statistics_enabled, s.api_keys.clone(), s.management_secret_key.as_deref(), s.proxy_url.as_str(), s.request_retry), ("../oauth", 9527, true, vec!["client-key".into()], Some("user-secret"), "direct", 9));
            assert!(migrated.contains("server:") && doc.get("host").is_none() && doc.get("auth-dir").is_none() && doc.get("codex-api-key").is_none());
            assert_eq!((&doc["oauth"]["model-alias"]["codex"][0]["alias"], &doc["api-keys"]["codex"][0]["keys"][0]["api-key"]), (&"custom-model".into(), &"upstream-key".into()));

            let mut gui = GuiConfigFile::default();
            apply_core_settings_to_gui_config(&mut gui, &s);
            gui.proxy_url = s.proxy_url.clone();
            let startup = parse_yaml(&merge_core_config_yaml(template, Some(&migrated), &gui).unwrap());
            let eff = core_config_settings_from_value(&startup).unwrap();
            assert_eq!((startup["config-version"].as_u64(), auth_dir_path_for_core(&eff.auth_dir, &install).unwrap(), eff.usage_statistics_enabled), (Some(8), root.join("oauth"), true));
            assert_eq!((&startup["api-keys"]["codex"], &startup["oauth"]["model-alias"]), (&doc["api-keys"]["codex"], &doc["oauth"]["model-alias"]));
            assert_eq!(fs::read(&cred).unwrap(), b"existing-credential");
        }
    }
}

#[test]
fn v7_config_startup_with_v8_template_writes_v8_version() {
    for marker in ["", "config-version: 8\n"] {
        let tpl = format!("{marker}server: {{port: 8317}}\naccess: {{api-keys: []}}\n");
        let cur = "config-version: 7\ncodex-api-key: [{api-key: upstream-test, models: [{name: example}]}]\n";
        let doc = parse_yaml(&merge_core_config_yaml(&tpl, Some(cur), &GuiConfigFile::default()).unwrap());
        assert_eq!((doc["config-version"].as_u64(), &doc["api-keys"]["codex"][0]["keys"][0]["api-key"], doc.get("codex-api-key").is_none()), (Some(8), &"upstream-test".into(), true));
    }
}

#[test]
fn v8_migration_preserves_each_legacy_provider_family_independently() {
    let tpl = "config-version: 8\napi-keys: {codex: [], claude: []}\n";
    for marker in ["", "config-version: 7\n"] {
        let v = migrate_v8(tpl, &format!("{marker}api-keys: {{codex: []}}\ncodex-api-key: [{{api-key: ignored}}]\nclaude-api-key: [{{api-key: fixture, models: [{{name: upstream, alias: claude-alias}}]}}]\n"));
        assert_eq!((v["api-keys"]["codex"].as_sequence().unwrap().len(), &v["api-keys"]["claude"][0]["keys"][0]["api-key"], &v["api-keys"]["claude"][0]["models"][0]["alias"]), (0, &"fixture".into(), &"claude-alias".into()));
        assert!(v.get("claude-api-key").is_none() && v.get("codex-api-key").is_none());
    }
}

#[test]
fn v8_migration_preserves_narrow_fields_and_canonical_struct_leaves() {
    let tpl = "config-version: 8\nmanagement: {allow-remote: false}\noauth: {providers: {claude: {model-level-cooling: false}, codex: {response-steering: false}}}\n";
    let legacy = "remote-management: {allow-remote: true, secret-key: old-secret}\nmanagement: {secret-key: canonical-secret}\nclaude-header-defaults: {user-agent: custom-agent, timezone: custom-zone}\nclaude-code: {disable-cloaking-model-list: true}\ndisable-claude-cloak-mode: true\nclaude: {model-level-cooling: true}\ncodex-header-defaults: {user-agent: codex-agent}\ncodex: {response-steering: true, optimize-multi-agent-v2: true}\noauth:\n  providers:\n    claude: {model-level-cooling: false, header-defaults: {timezone: canonical-zone}}\n    codex: {response-steering: false}\n";
    let v = migrate_v8(tpl, legacy);
    let claude = &v["oauth"]["providers"]["claude"];
    assert_eq!((&claude["header-defaults"]["user-agent"], &claude["header-defaults"]["timezone"], claude["model-level-cooling"].as_bool()), (&"custom-agent".into(), &"canonical-zone".into(), Some(false)));
    assert_eq!((claude["claude-code"]["disable-cloaking-model-list"].as_bool(), claude["disable-claude-cloak-mode"].as_bool()), (Some(true), Some(true)));
    assert_eq!((v["management"]["allow-remote"].as_bool(), &v["management"]["secret-key"]), (Some(true), &"canonical-secret".into()));
    assert_eq!((&v["oauth"]["providers"]["codex"]["header-defaults"]["user-agent"], v["oauth"]["providers"]["codex"]["response-steering"].as_bool(), v["oauth"]["providers"]["codex"].get("optimize-multi-agent-v2").is_none(), v["client"]["codex"]["optimize-multi-agent-v2"].as_bool()), (&"codex-agent".into(), Some(false), true, Some(true)));
}

#[test]
fn v8_migration_preserves_network_settings_over_template_defaults() {
    let tpl = "config-version: 8\nserver: {trusted-proxies: [], discovery: {enabled: false}, tls: {enable: false, cert: '', key: ''}}\n";
    let v = migrate_v8(tpl, "trusted-proxies: [127.0.0.1]\ndiscovery: {enabled: true, service-name: office}\ntls: {enable: true, cert: old-cert, key: old-key}\nserver: {tls: {cert: canonical-cert}}\n");
    assert_eq!((&v["server"]["trusted-proxies"][0], v["server"]["discovery"]["enabled"].as_bool(), &v["server"]["discovery"]["service-name"]), (&"127.0.0.1".into(), Some(true), &"office".into()));
    assert_eq!((v["server"]["tls"]["enable"].as_bool(), &v["server"]["tls"]["cert"], &v["server"]["tls"]["key"]), (Some(true), &"canonical-cert".into(), &"old-key".into()));
    assert!(v.get("trusted-proxies").is_none() && v.get("discovery").is_none());
}

#[test]
fn v8_migration_preserves_github_token() {
    let tpl = "config-version: 8\nserver: {github-token: ''}\n";
    let v = migrate_v8(tpl, "github-token: legacy-token\n");
    assert!(v["server"]["github-token"] == "legacy-token" && v.get("github-token").is_none());
    let current = "config-version: 8\nserver: {github-token: current-token}\n";
    assert_eq!(migrate_legacy_core_config_to_v8(tpl, current).unwrap(), current);
}

#[test]
fn v8_migration_preserves_explicit_canonical_clears_and_existing_v8_files() {
    let tpl = "config-version: 8\nserver: {trusted-proxies: [192.0.2.1]}\n";
    let old = "trusted-proxies: [127.0.0.1]\nserver: {trusted-proxies: []}\nclaude-header-defaults: {user-agent: legacy}\nclaude: {model-level-cooling: true}\noauth: {providers: {claude: null}, model-alias: {}}\noauth-model-alias: {claude: [{name: original, alias: old-alias}]}\n";
    let v = migrate_v8(tpl, old);
    assert!(v["server"]["trusted-proxies"].as_sequence().unwrap().is_empty() && v["oauth"]["providers"]["claude"].is_null() && v["oauth"]["model-alias"].as_mapping().unwrap().is_empty());
    let already_v8 = format!("config-version: 8\n{old}");
    assert_eq!(migrate_legacy_core_config_to_v8(tpl, &already_v8).unwrap(), already_v8);
}

#[test]
fn replacing_a_core_rejects_invalid_config_without_overwriting_files() {
    let root = TempDir::new("core-config-migrate-invalid");
    let (source, target) = (root.dir("source"), root.dir("target"));
    let src_cfg = root.write(&format!("source/{CORE_CONFIG_FILE}"), "host: 127.0.0.1\nbroken: [invalid\nport: 9527\napi-keys:\n- old-a\n- old-b\n");
    root.write(&format!("target/{CORE_EXAMPLE_CONFIG_FILE}"), "host: \"\"\nbroken: new-default\nport: 8317\napi-keys:\n  - new-default\nnew-option: true\n");
    let dst_cfg = root.write(&format!("target/{CORE_CONFIG_FILE}"), "staged: untouched\n");
    let orig = fs::read(&src_cfg).unwrap();
    assert!(migrate_core_config_for_update(&source, &target).is_err() && fs::read(&src_cfg).unwrap() == orig && fs::read_to_string(&dst_cfg).unwrap() == "staged: untouched\n");
}

#[cfg(windows)]
#[test]
fn replacing_a_core_rejects_locked_config_without_using_defaults() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = TempDir::new("core-config-locked");
    let (source, target) = (root.dir("source"), root.dir("target"));
    let orig = "codex-api-key:\n  - api-key: test-key\n    base-url: https://example.test\n";
    let src_cfg = root.write(&format!("source/{CORE_CONFIG_FILE}"), orig);
    root.write(&format!("target/{CORE_EXAMPLE_CONFIG_FILE}"), "port: 8317\n");
    let dst_cfg = root.write(&format!("target/{CORE_CONFIG_FILE}"), "staged: untouched\n");
    let locked = fs::OpenOptions::new().read(true).share_mode(0).open(&src_cfg).unwrap();
    let res = migrate_core_config_for_update(&source, &target);
    drop(locked);
    assert!(res.is_err() && fs::read_to_string(src_cfg).unwrap() == orig && fs::read_to_string(dst_cfg).unwrap() == "staged: untouched\n");
}

#[test]
fn bundled_core_install_handles_missing_and_unversioned_binaries() {
    let root = TempDir::new("bundled-bootstrap-detection");
    let install = root.join("cpa-core");
    assert!(core_needs_bundled_install(&install, "v7.3.17"));
    write_bin(&install.join("existing-version"), b"existing core");
    assert!(core_needs_bundled_install(&install, "v7.3.17") && !core_needs_bundled_install(&install, "invalid"));
}

#[test]
fn bundled_core_install_replaces_older_installs_without_downgrading() {
    let root = TempDir::new("bundled-upgrade-detection");
    let install = root.dir("cpa-core");
    write_bin(&install, b"installed core");
    for (installed, bundled, expect) in [
        ("v7.3.9", "v7.3.17", true), ("7.3.15", "v7.3.17", true), ("v7.3.17-beta.1", "v7.3.17", true),
        ("v7.3.17", "7.3.17", false), ("v7.3.18", "v7.3.17", false), ("unknown", "v7.3.17", true), ("v7.3.15", "invalid", false),
    ] {
        write_meta(&install, installed);
        assert_eq!(core_needs_bundled_install(&install, bundled), expect, "installed {installed}, bundled {bundled}");
    }
    fs::remove_file(install.join(core_binary_name())).unwrap();
    assert!(core_needs_bundled_install(&install, "v7.3.17"));
}

#[test]
fn handled_bundled_core_does_not_undo_a_manual_rollback_on_restart() {
    let root = TempDir::new("bundled-manual-rollback");
    let install = root.dir("cpa-core");
    let binary = write_bin(&install, b"installed core");
    write_meta(&install, "v7.3.15");
    assert!(core_needs_bundled_install(&install, "v7.3.17"));
    remember_bundled_core_when_up_to_date(&install, "v7.3.17").unwrap();
    assert!(core_needs_bundled_install(&install, "v7.3.17"));
    mark_bundled_core_version_handled(&install, "v7.3.17").unwrap();
    assert!(!core_needs_bundled_install(&install, "v7.3.17") && core_needs_bundled_install(&install, "v7.3.18"));
    fs::remove_file(binary).unwrap();
    assert!(core_needs_bundled_install(&install, "v7.3.17"));
}

#[test]
fn manual_core_install_prevents_bundled_core_auto_install_on_restart() {
    let root = TempDir::new("manual-core-install-older");
    let (install, staging, rollback) = root.core_dirs();
    write_bin(&staging, b"manual-older-core-binary");
    write_meta(&staging, "v8.0.50");
    assert!(core_needs_bundled_install(&install, "v8.0.52"));
    apply_staged_core_with_rollback(&install, &staging, &rollback, || Ok(())).unwrap();
    mark_bundled_core_version_handled(&install, "v8.0.52").unwrap();
    assert_eq!(read_core_metadata(&install).unwrap().version, "v8.0.50");
    assert!(!core_needs_bundled_install(&install, "v8.0.52") && core_needs_bundled_install(&install, "v8.0.53"));
}

#[test]
fn an_already_newer_core_satisfies_the_bundle_after_manual_rollback() {
    let root = TempDir::new("bundled-newer-manual-rollback");
    let install = root.dir("cpa-core");
    write_bin(&install, b"installed core");
    write_meta(&install, "v7.3.18");
    assert!(!core_needs_bundled_install(&install, "v7.3.17"));
    remember_bundled_core_when_up_to_date(&install, "v7.3.17").unwrap();
    write_meta(&install, "v7.3.15");
    assert!(!core_needs_bundled_install(&install, "v7.3.17") && core_needs_bundled_install(&install, "v7.3.19"));
}

#[test]
fn stale_core_checksums_do_not_block_a_new_bundled_archive() {
    let root = TempDir::new("bundled-stale-checksums");
    let archive_name = "CLIProxyAPI_7.3.17_windows_amd64.zip";
    let archive = root.write(archive_name, b"new bundled core");
    for (entry, expect_ok) in [
        (format!("{}  CLIProxyAPI_7.3.15_windows_amd64.zip\n", "a".repeat(64)), true),
        (format!("{}  {archive_name}\n", "a".repeat(64)), false),
        (format!("{}  {archive_name}\n", sha256_file(&archive).unwrap()), true),
    ] {
        root.write(CORE_CHECKSUMS_FILE, entry);
        assert_eq!(validate_bundled_core_checksum(&archive).is_ok(), expect_ok);
    }
}

#[test]
fn bundled_core_locations_include_macos_app_resources() {
    let (root, base) = (TempDir::new("bundled-macos-resources"), TempDir::new("bundled-macos-data"));
    let contents = root.join("EasyCLIProxyAPI.app/Contents");
    let (exec_dir, res) = (contents.join("MacOS"), contents.join("Resources"));
    assert_eq!(macos_app_resources_dir(&exec_dir), Some(res.clone()));
    assert_eq!(bundled_core_locations(&base, &exec_dir).first(), Some(&(res.join(CORE_VERSION_FILE), res.join("cpa-core"))));
}

#[test]
fn source_project_root_is_detected_from_the_portable_development_directory() {
    let root = TempDir::new("bundled-source-root");
    root.dir("src-tauri");
    let work = root.dir("bin-work");
    root.write("package.json", b"{}");
    assert_eq!(source_project_root(&work), Some(root.to_path_buf()));
}

#[test]
fn selected_source_archive_and_checksums_are_copied_into_the_installation() {
    let root = TempDir::new("selected-bundled-asset");
    let name = "CLIProxyAPI_7.2.83_linux_amd64.tar.gz";
    let archive = root.write(&format!("source/{name}"), b"archive");
    root.write(&format!("source/{CORE_CHECKSUMS_FILE}"), b"checksums");
    let target = root.dir("target");
    preserve_selected_bundled_core_asset(&archive, &target).unwrap();
    assert_files(&target, &[(name, b"archive"), (CORE_CHECKSUMS_FILE, b"checksums")]);
}

#[test]
fn release_page_assets_parse_download_links_and_sha256() {
    let html = r#"<li><a href="/router-for-me/CLIProxyAPI/releases/download/v1.2.3/checksums.txt">checksums.txt</a></li><li><a href="/router-for-me/CLIProxyAPI/releases/download/v1.2.3/CLIProxyAPI_1.2.3_linux_amd64.tar.gz">asset</a><span>sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef</span></li>"#;
    let assets = parse_release_assets(html);
    assert_eq!((assets.len(), assets[1].name.as_str(), assets[1].digest.as_deref()), (2, "CLIProxyAPI_1.2.3_linux_amd64.tar.gz", Some("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")));
    assert!(assets[1].browser_download_url.ends_with("/releases/download/v1.2.3/CLIProxyAPI_1.2.3_linux_amd64.tar.gz"));
}

#[test]
fn rematerializing_core_binary_preserves_bytes_and_cleans_up_temporary_file() {
    let root = TempDir::new("core-rematerialize");
    let binary = write_bin(&root, b"signed core bytes");
    #[cfg(unix)]
    let original_ino = file_ino(&binary);
    rematerialize_core_binary(&binary).unwrap();
    assert!(fs::read(&binary).unwrap() == b"signed core bytes" && fs::read_dir(&*root).unwrap().count() == 1);
    #[cfg(unix)]
    assert_ne!(file_ino(&binary), original_ino);
}

#[cfg(unix)]
#[test]
fn core_file_replace_installs_a_read_only_source_and_keeps_the_target_replaceable() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempDir::new("core-replace-read-only-source");
    let (source, target) = (root.write("read-only-core", b"new content"), root.write(CORE_METADATA_FILE, b"old content"));
    for p in [&source, &target] { fs::set_permissions(p, fs::Permissions::from_mode(0o555)).unwrap(); }
    copy_core_file_replace(&source, &target).unwrap();
    assert_files(&root, &[(CORE_METADATA_FILE, b"new content"), ("read-only-core", b"new content")]);
    assert_eq!((file_mode(&source) & 0o777, file_mode(&target) & 0o600, file_mode(&target) & 0o111, fs::read_dir(&*root).unwrap().count()), (0o555, 0o600, 0o111, 2));
}

#[cfg(unix)]
#[test]
fn rematerializing_a_read_only_core_binary_succeeds_and_stays_writable() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempDir::new("core-rematerialize-read-only");
    let binary = write_bin(&root, b"signed core bytes");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o555)).unwrap();
    rematerialize_core_binary(&binary).unwrap();
    assert!(fs::read(&binary).unwrap() == b"signed core bytes" && file_mode(&binary) & 0o600 == 0o600 && fs::read_dir(&*root).unwrap().count() == 1);
}

#[test]
fn core_start_log_path_follows_the_managed_logs_directory() {
    let base = PathBuf::from("test-base");
    let install = base.join("cpa-core");
    assert_eq!(core_start_log_path(&install, DEFAULT_AUTH_DIR).unwrap(), base.join("oauth/logs/core-start-output.log"));
    assert_eq!(core_start_log_path(&install, "custom-auth").unwrap(), install.join("custom-auth/logs/core-start-output.log"));
}

#[test]
fn core_start_output_helper() {
    if env::var_os("EASYCLIPROXYAPI_CORE_OUTPUT_TEST_HELPER").is_some() { println!("core stdout marker"); eprintln!("core stderr marker"); }
}

#[test]
fn core_start_log_captures_stdout_and_stderr() {
    let root = TempDir::new("core-start-output");
    let log_path = root.write("logs/core-start-output.log", "stale startup output");
    let (stdout, stderr) = core_start_stdio(&log_path).unwrap();
    assert!(helper_cmd(&env::current_exe().unwrap(), "core_start_output_helper", "EASYCLIPROXYAPI_CORE_OUTPUT_TEST_HELPER", "1", stdout, stderr).status().unwrap().success());
    let output = fs::read_to_string(&log_path).unwrap();
    assert!(output.contains("===== CPA kernel startup") && output.contains("core stdout marker") && output.contains("core stderr marker") && output.starts_with("stale startup output\n"));
    drop(core_start_stdio(&log_path).unwrap());
    let restarted = fs::read_to_string(&log_path).unwrap();
    assert!(restarted.starts_with(&output) && restarted.matches("===== CPA kernel startup").count() == 2);
}

#[test]
fn apply_staged_core_with_rollback_restores_previous_binary_on_restart_failure() {
    let (_r, install, staging, rollback) = setup_rollback("core-staged-rollback", b"working-v1-binary", b"");
    write_meta(&install, "v8.0.26");
    // 1. Empty staged binary rejected before touching install_dir
    assert!(apply_staged_core_with_rollback(&install, &staging, &rollback, || Ok(())).is_err() && read_bin(&install) == b"working-v1-binary");
    // 2. Restart failure rolls back binary & metadata
    write_bin(&staging, b"broken-v2-binary");
    write_meta(&staging, "v8.0.27");
    let err = apply_staged_core_with_rollback(&install, &staging, &rollback, || Err("new binary exited immediately".into())).unwrap_err();
    assert!(err.contains("was rolled back to the previous version") && !rollback.exists() && read_bin(&install) == b"working-v1-binary" && read_core_metadata(&install).unwrap().version == "v8.0.26");
    // 3. Healthy staged binary replaces install_dir and cleans up rollback_dir
    write_bin(&staging, b"healthy-v2-binary");
    write_meta(&staging, "v8.0.27");
    apply_staged_core_with_rollback(&install, &staging, &rollback, || Ok(())).unwrap();
    assert!(read_bin(&install) == b"healthy-v2-binary" && read_core_metadata(&install).unwrap().version == "v8.0.27" && !rollback.exists());
}

#[test]
fn rollback_removes_files_added_by_the_failed_update_and_keeps_user_files() {
    let (root, install, staging, rollback) = setup_rollback("core-staged-rollback-added-files", b"working-v1-binary", b"broken-v2-binary");
    root.write_all(&[
        ("cpa-core/README.md", b"v1 readme"), ("cpa-core/static/app.js", b"v1 js"), ("cpa-core/user-notes.txt", b"not part of any package"),
        ("cpa-core.staging/README.md", b"v2 readme"), ("cpa-core.staging/static/app.js", b"v2 js"),
        ("cpa-core.staging/static/new.css", b"v2 css"), ("cpa-core.staging/plugins/extra.so", b"v2 plugin"),
    ]);
    let err = apply_staged_core_with_rollback(&install, &staging, &rollback, || Err("new binary exited immediately".into())).unwrap_err();
    assert!(err.contains("was rolled back to the previous version") && !rollback.exists());
    assert_files(&install, &[(core_binary_name(), b"working-v1-binary"), ("README.md", b"v1 readme"), ("static/app.js", b"v1 js"), ("user-notes.txt", b"not part of any package")]);
    assert!(!install.join("static/new.css").exists() && !install.join("plugins").exists());
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn update_preserves_core_after_managed_child_is_dropped() {
    let state = CoreProcessState::new(false);
    let pid = state.store_child(spawn_sleep()).unwrap();
    prepare_core_for_app_update(&state).unwrap();
    assert!(state.preserve_on_exit.load(Ordering::Acquire) && state.ensure_active().is_err());
    drop(state);
    thread::sleep(Duration::from_millis(200));
    let survived = is_process_alive(pid);
    let _ = terminate_process_id(pid);
    assert!(survived, "preserved core exited with its managed handle");
}

#[test]
fn ordinary_exit_still_terminates_managed_core() {
    let child = spawn_sleep();
    let pid = child.id();
    drop(child);
    assert!(!is_process_alive(pid));
}

#[test]
fn preserving_an_installed_core_defers_only_the_current_bundle() {
    let root = TempDir::new("preserve-bundled-core");
    assert!(!defer_bundled_core_install(&root, "v8.0.52", true).unwrap() && core_needs_bundled_install(&root, "v8.0.52"));
    write_bin(&root, b"running-core");
    assert!(!defer_bundled_core_install(&root, "v8.0.52", false).unwrap() && core_needs_bundled_install(&root, "v8.0.52"));
    assert!(defer_bundled_core_install(&root, "v8.0.52", true).unwrap() && !core_needs_bundled_install(&root, "v8.0.52") && core_needs_bundled_install(&root, "v8.0.53"));
    assert_eq!(read_bin(&root), b"running-core");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_core_child_has_private_process_group() {
    let child = spawn_sleep();
    let pid = child.id() as libc::pid_t;
    let (group, parent_group) = unsafe { (libc::getpgid(pid), libc::getpgrp()) };
    drop(child);
    assert!(group == pid && group != parent_group && !is_process_alive(pid as u32));
}

#[test]
fn startup_invalid_yaml_reports_file_and_line_without_rewriting_it() {
    let root = TempDir::new("startup-invalid-yaml");
    let dir = root.dir("core");
    root.write(&format!("core/{CORE_EXAMPLE_CONFIG_FILE}"), "config-version: 8\nserver: {port: 8317}\n");
    let broken = "config-version: 8\nserver:\n  port: 8317\n bad: indentation\n";
    let path = root.write(&format!("core/{CORE_CONFIG_FILE}"), broken);
    let error = merge_core_config_for_start(&dir, &GuiConfigFile::default()).unwrap_err();
    assert!(error.contains("config.yaml") && error.contains("line 4"), "{error}");
    assert_eq!(fs::read_to_string(path).unwrap(), broken);
}
