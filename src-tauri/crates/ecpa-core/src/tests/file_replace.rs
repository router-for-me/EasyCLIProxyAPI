use super::support::*;
use super::*;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> Self { Self(agent_test_home(name)) }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }
}
impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path { &self.0 }
}
impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn lock_against_replacement(path: &Path) -> File {
    File::options().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(path).unwrap()
}

fn with_brief_lock<T>(path: &Path, op: impl FnOnce() -> T) -> T {
    let lock = lock_against_replacement(path);
    let release = thread::spawn(move || { thread::sleep(Duration::from_millis(200)); drop(lock); });
    let result = op();
    release.join().unwrap();
    result
}

#[test]
fn windows_file_replace_retries_transient_errors_including_1175() {
    let (mut errors, mut waits, mut attempts) = ([1175, 32, 5, 33].into_iter(), Vec::new(), 0);
    retry_windows_file_replace(
        || { attempts += 1; errors.next().map_or(Ok(()), |c| Err(io::Error::from_raw_os_error(c))) },
        |d| waits.push(d.as_millis()),
    ).unwrap();
    assert_eq!((attempts, waits.as_slice()), (5, &[50, 100, 200, 400][..]));
}

#[test]
fn windows_file_replace_stops_retrying_and_preserves_the_last_os_error() {
    let (mut attempts, mut waits) = (0, Vec::new());
    let err = retry_windows_file_replace(
        || { attempts += 1; Err(io::Error::from_raw_os_error(if attempts < 6 { 32 } else { 1175 })) },
        |d| waits.push(d.as_millis()),
    ).unwrap_err();
    assert_eq!((err.raw_os_error(), attempts, waits.as_slice()), (Some(1175), 6, &[50, 100, 200, 400, 800][..]));
}

#[test]
fn windows_file_replace_does_not_retry_permanent_or_partial_replacement_errors() {
    for code in [2, 3, 87, 112, 1176, 1177] {
        let mut attempts = 0;
        let err = retry_windows_file_replace(
            || { attempts += 1; Err(io::Error::from_raw_os_error(code)) },
            |_| panic!("unexpected retry for Windows error {code}"),
        ).unwrap_err();
        assert_eq!((err.raw_os_error(), attempts), (Some(code), 1));
    }
}

#[test]
fn core_file_replace_succeeds_after_a_temporary_target_lock_is_released() {
    let root = TempDir::new("core-replace-transient-lock");
    for name in [CORE_CONFIG_FILE, CORE_METADATA_FILE] {
        let (target, source) = (root.write(name, b"old content"), root.write(&format!("{name}.new"), b"new content"));
        with_brief_lock(&target, || copy_core_file_replace(&source, &target)).unwrap();
        assert!(fs::read(&target).unwrap() == b"new content" && fs::read(&source).unwrap() == b"new content");
    }
    assert_eq!(fs::read_dir(&*root).unwrap().count(), 4);
}

#[test]
fn atomic_replace_retries_a_locked_temporary_file_for_existing_and_new_targets() {
    let root = TempDir::new("atomic-replace-source-lock");
    for existing in [false, true] {
        let target = root.join(format!("target-{existing}.json"));
        if existing { fs::write(&target, b"old content").unwrap(); }
        let temp = root.write(&format!("temporary-{existing}.json"), b"new content");
        with_brief_lock(&temp, || replace_file_atomically(&temp, &target)).unwrap();
        assert!(fs::read(&target).unwrap() == b"new content" && !temp.exists());
    }
}

#[test]
fn atomic_config_write_retries_a_temporary_lock_and_records_the_successful_write() {
    let root = TempDir::new("config-write-transient-lock");
    let target = root.write(CORE_CONFIG_FILE, b"port: 8317\n");
    with_brief_lock(&target, || write_bytes_atomically(&target, b"port: 8318\n")).unwrap();
    assert!(fs::read(&target).unwrap() == b"port: 8318\n" && consume_software_write(&target) && fs::read_dir(&*root).unwrap().count() == 1);
}

#[test]
fn persistent_locks_preserve_original_files_and_clean_up_failed_write_temporary_files() {
    let root = TempDir::new("file-replace-persistent-lock");
    let source = root.write("source.json", b"new content");
    for (core_file, name) in [(false, CORE_CONFIG_FILE), (true, CORE_METADATA_FILE)] {
        let target = root.write(name, b"old content");
        let lock = lock_against_replacement(&target);
        let res = if core_file { copy_core_file_replace(&source, &target) } else { write_bytes_atomically(&target, b"new content") };
        drop(lock);
        let err = res.unwrap_err();
        assert!(err.contains("os error 32"), "{err}");
        assert!(fs::read(&target).unwrap() == b"old content" && fs::read(&source).unwrap() == b"new content" && !consume_software_write(&target));
    }
    assert_eq!(fs::read_dir(&*root).unwrap().count(), 3);
}

#[test]
fn a_missing_replacement_file_leaves_the_original_intact() {
    let root = TempDir::new("file-replace-missing-source");
    let target = root.write(CORE_METADATA_FILE, b"old content");
    let err = replace_file_atomically(&root.join("missing.json"), &target).unwrap_err();
    assert!(err.kind() == io::ErrorKind::NotFound && fs::read(&target).unwrap() == b"old content");
}
