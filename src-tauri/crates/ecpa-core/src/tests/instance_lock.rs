use super::support::*;
use super::*;

struct TempDir(PathBuf);
impl TempDir { fn new(name: &str) -> Self { Self(agent_test_home(name)) } }
impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path { &self.0 }
}
impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn assert_activation_roundtrip(root: &Path, msg: &str) {
    let (tx, rx) = std::sync::mpsc::channel();
    start_app_activation_listener_for(root, move || { let _ = tx.send(()); }).unwrap();
    assert!(request_running_app_activation_for(root, 1));
    rx.recv_timeout(Duration::from_secs(5)).expect(msg);
    #[cfg(target_os = "linux")]
    let _ = fs::remove_file(app_activation_socket_path(root));
}

#[test]
fn app_instance_keys_are_stable_and_directory_scoped() {
    let (a, b) = (TempDir::new("instance-key-first"), TempDir::new("instance-key-second"));
    assert!(app_instance_key(&a) == app_instance_key(&a) && app_instance_key(&a) != app_instance_key(&b));
}

#[test]
fn app_instance_guard_rejects_a_second_copy_and_releases_on_drop() {
    let root = TempDir::new("instance-lock");
    let first = acquire_app_instance_guard_for(&root).unwrap();
    assert!(acquire_app_instance_guard_for(&root).is_err());
    drop(first);
    assert!(acquire_app_instance_guard_for(&root).is_ok());
}

#[test]
fn app_instance_guard_state_release_allows_restarted_instance_to_acquire_lock() {
    let root = TempDir::new("instance-lock-restart");
    let state = AppInstanceGuardState::new(acquire_app_instance_guard_for(&root).unwrap());
    assert!(acquire_app_instance_guard_for(&root).is_err());
    state.release();
    state.release();
    drop(acquire_app_instance_guard_for(&root).unwrap());
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
fn a_second_launch_asks_the_running_copy_to_show_its_window() {
    let root = TempDir::new("instance-activation");
    let _guard = acquire_app_instance_guard_for(&root).unwrap();
    assert_activation_roundtrip(&root, "the running copy was not asked to show its window");
}

#[cfg(target_os = "windows")]
#[test]
fn activation_request_returns_false_without_a_running_listener() {
    let root = TempDir::new("instance-activation-missing");
    assert!(!request_running_app_activation_for(&root, 1));
}

#[cfg(target_os = "linux")]
#[test]
fn a_new_lock_holder_replaces_the_socket_left_by_an_exited_copy() {
    let root = TempDir::new("instance-activation-stale");
    drop(std::os::unix::net::UnixListener::bind(app_activation_socket_path(&root)).unwrap());
    assert!(!request_running_app_activation_for(&root, 1));
    assert_activation_roundtrip(&root, "the new lock holder did not receive the activation request");
}
