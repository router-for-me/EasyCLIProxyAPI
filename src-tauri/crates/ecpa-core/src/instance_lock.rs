use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const APP_INSTANCE_LOCK_PREFIX: &str = "EasyCLIProxyAPI-instance";
const INSTANCE_ALREADY_RUNNING_ERR: &str =
    "An application instance is already running in the current EasyCLIProxyAPI directory";

pub struct AppInstanceGuard {
    #[cfg(windows)]
    handle: isize,
    #[cfg(unix)]
    _file: fs::File,
}

pub(crate) struct AppInstanceGuardState {
    guard: std::sync::Mutex<Option<AppInstanceGuard>>,
}

impl AppInstanceGuardState {
    pub(crate) fn new(guard: AppInstanceGuard) -> Self { Self { guard: std::sync::Mutex::new(Some(guard)) } }
    pub(crate) fn release(&self) { self.guard.lock().unwrap_or_else(|e| e.into_inner()).take(); }
}

pub fn acquire_app_instance_guard() -> Result<AppInstanceGuard, String> {
    acquire_app_instance_guard_for(&super::core_base_dir()?)
}

pub(crate) fn app_instance_key(executable_dir: &Path) -> String {
    let resolved = fs::canonicalize(executable_dir).unwrap_or_else(|_| executable_dir.to_path_buf()).to_string_lossy().to_string();
    #[cfg(windows)]
    let resolved = resolved.to_lowercase();
    format!("{:x}", Sha256::digest(resolved.as_bytes()))
}

#[cfg(windows)]
pub(crate) fn acquire_app_instance_guard_for(executable_dir: &Path) -> Result<AppInstanceGuard, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name = format!("Local\\{APP_INSTANCE_LOCK_PREFIX}-{}", app_instance_key(executable_dir));
    let wide: Vec<u16> = std::ffi::OsStr::new(&name).encode_wide().chain(Some(0)).collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return Err(format!("Failed to create application instance lock for the current directory: {}", std::io::Error::last_os_error()));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        return Err(INSTANCE_ALREADY_RUNNING_ERR.to_string());
    }
    Ok(AppInstanceGuard { handle: handle as isize })
}

#[cfg(unix)]
fn app_instance_lock_path(executable_dir: &Path) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("{APP_INSTANCE_LOCK_PREFIX}-{}.lock", app_instance_key(executable_dir)))
}

#[cfg(unix)]
pub(crate) fn acquire_app_instance_guard_for(executable_dir: &Path) -> Result<AppInstanceGuard, String> {
    use std::{fs::OpenOptions, os::fd::AsRawFd};
    let file = OpenOptions::new().read(true).write(true).create(true)
        .open(app_instance_lock_path(executable_dir))
        .map_err(|e| format!("Failed to open application instance lock for the current directory: {e}"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        let raw = error.raw_os_error();
        if raw == Some(libc::EWOULDBLOCK) || raw == Some(libc::EAGAIN) {
            return Err(INSTANCE_ALREADY_RUNNING_ERR.to_string());
        }
        return Err(format!("Failed to lock the current EasyCLIProxyAPI directory: {error}"));
    }
    Ok(AppInstanceGuard { _file: file })
}

// Linux has no Dock reopen event; the running copy listens on a socket next to its lock.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const APP_ACTIVATION_CONNECT_ATTEMPTS: u32 = 10;

#[cfg(target_os = "linux")]
const APP_ACTIVATION_REQUEST: &[u8] = b"show\n";

#[cfg(target_os = "linux")]
pub(crate) fn app_activation_socket_path(executable_dir: &Path) -> std::path::PathBuf {
    app_instance_lock_path(executable_dir).with_extension("sock")
}

#[cfg(target_os = "linux")]
pub fn start_app_activation_listener<F: Fn() + Send + 'static>(on_activate: F) -> Result<(), String> {
    start_app_activation_listener_for(&super::executable_dir()?, on_activate)
}

#[cfg(target_os = "linux")]
pub(crate) fn start_app_activation_listener_for<F: Fn() + Send + 'static>(executable_dir: &Path, on_activate: F) -> Result<(), String> {
    use std::{io::Read, os::unix::{fs::PermissionsExt, net::UnixListener}};
    let socket_path = app_activation_socket_path(executable_dir);
    if let Err(e) = fs::remove_file(&socket_path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("Failed to remove the stale application activation socket: {e}"));
        }
    }
    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| format!("Failed to listen for application activation requests: {e}"))?;
    if let Err(e) = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)) {
        eprintln!("Failed to restrict the application activation socket: {e}");
    }
    std::thread::Builder::new().name("app-activation".to_string()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
            let mut request = Vec::new();
            if stream.take(APP_ACTIVATION_REQUEST.len() as u64 + 1).read_to_end(&mut request).is_ok()
                && request == APP_ACTIVATION_REQUEST
            {
                on_activate();
            }
        }
    }).map_err(|e| format!("Failed to start the application activation listener: {e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn request_running_app_activation() -> bool {
    super::executable_dir().is_ok_and(|dir| request_running_app_activation_for(&dir, APP_ACTIVATION_CONNECT_ATTEMPTS))
}

#[cfg(target_os = "linux")]
pub(crate) fn request_running_app_activation_for(executable_dir: &Path, attempts: u32) -> bool {
    use std::{io::Write, os::unix::net::UnixStream};
    let socket_path = app_activation_socket_path(executable_dir);
    for attempt in 1..=attempts {
        if let Ok(mut stream) = UnixStream::connect(&socket_path) {
            return stream.write_all(APP_ACTIVATION_REQUEST).is_ok();
        }
        if attempt < attempts { std::thread::sleep(std::time::Duration::from_millis(200)); }
    }
    false
}

#[cfg(target_os = "windows")]
pub(crate) fn app_activation_event_name(base_dir: &Path) -> String {
    format!("Local\\EasyCLIProxyAPI-activate-{}", app_instance_key(base_dir))
}

#[cfg(target_os = "windows")]
struct WindowsEventHandle(isize);

#[cfg(target_os = "windows")]
impl WindowsEventHandle {
    fn as_raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.0 as windows_sys::Win32::Foundation::HANDLE
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsEventHandle {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        unsafe { CloseHandle(self.0 as HANDLE) };
    }
}

#[cfg(target_os = "windows")]
pub fn start_app_activation_listener<F: Fn() + Send + 'static>(on_activate: F) -> Result<(), String> {
    start_app_activation_listener_for(&super::core_base_dir()?, on_activate)
}

#[cfg(target_os = "windows")]
pub(crate) fn start_app_activation_listener_for<F: Fn() + Send + 'static>(base_dir: &Path, on_activate: F) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{CreateEventW, WaitForSingleObject, INFINITE},
    };
    let name = app_activation_event_name(base_dir);
    let wide: Vec<u16> = std::ffi::OsStr::new(&name).encode_wide().chain(Some(0)).collect();
    let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, wide.as_ptr()) };
    if handle.is_null() {
        return Err(format!("Failed to create the application activation event: {}", std::io::Error::last_os_error()));
    }
    let handle = WindowsEventHandle(handle as isize);
    std::thread::Builder::new().name("app-activation".to_string()).spawn(move || {
        let handle = handle;
        loop {
            let status = unsafe { WaitForSingleObject(handle.as_raw(), INFINITE) };
            if status == WAIT_OBJECT_0 {
                on_activate();
            } else {
                break;
            }
        }
    }).map_err(|e| format!("Failed to start the application activation listener: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn request_running_app_activation() -> bool {
    super::core_base_dir().is_ok_and(|dir| request_running_app_activation_for(&dir, APP_ACTIVATION_CONNECT_ATTEMPTS))
}

#[cfg(target_os = "windows")]
pub(crate) fn request_running_app_activation_for(base_dir: &Path, attempts: u32) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE},
        UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY},
    };
    let name = app_activation_event_name(base_dir);
    let wide: Vec<u16> = std::ffi::OsStr::new(&name).encode_wide().chain(Some(0)).collect();
    for attempt in 1..=attempts {
        let handle = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr()) };
        if !handle.is_null() {
            let ok = unsafe {
                // Best effort: let the running background instance raise its window to the foreground.
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let signaled = SetEvent(handle) != 0;
                CloseHandle(handle);
                signaled
            };
            return ok;
        }
        if attempt < attempts { std::thread::sleep(std::time::Duration::from_millis(200)); }
    }
    false
}

#[cfg(windows)]
impl Drop for AppInstanceGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        unsafe { CloseHandle(self.handle as HANDLE) };
    }
}
