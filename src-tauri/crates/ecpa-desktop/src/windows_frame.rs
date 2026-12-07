//! Keep activation changes from repainting the hidden native caption by forwarding
//! WM_NCACTIVATE with lParam = -1 while preserving Tao's activation/focus handling.

use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{GetWindowThreadProcessId, WM_NCACTIVATE, WM_NCDESTROY},
    },
};

const SUBCLASS_ID: usize = 0x4543_5041;

pub(crate) fn install(window: &tauri::WebviewWindow) -> io::Result<()> {
    let hwnd = window.hwnd().map_err(io::Error::other)?.0 as HWND;
    unsafe { install_on_window(hwnd) }
}

unsafe fn install_on_window(hwnd: HWND) -> io::Result<()> {
    if GetWindowThreadProcessId(hwnd, ptr::null_mut()) != GetCurrentThreadId() {
        return Err(io::Error::other("The Windows caption guard must be installed on the window's owning thread"));
    }
    if SetWindowSubclass(hwnd, Some(caption_guard), SUBCLASS_ID, 0) == 0 {
        return Err(io::Error::other("Failed to install the Windows caption guard"));
    }
    Ok(())
}

unsafe extern "system" fn caption_guard(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
    if message == WM_NCDESTROY { RemoveWindowSubclass(hwnd, Some(caption_guard), SUBCLASS_ID); }
    DefSubclassProc(hwnd, message, wparam, if message == WM_NCACTIVATE { -1 } else { lparam })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows_sys::Win32::UI::{
        Shell::GetWindowSubclass,
        WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SendMessageW, WM_APP, WM_SYSCOMMAND, WS_POPUP},
    };

    thread_local! {
        static REMOVED: Cell<bool> = const { Cell::new(false) };
        static RECEIVED: Cell<(u32, WPARAM, LPARAM)> = const { Cell::new((0, 0, 0)) };
    }

    unsafe extern "system" fn observer(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        if matches!(msg, WM_NCACTIVATE | WM_SYSCOMMAND | WM_APP) {
            RECEIVED.with(|r| r.set((msg, wp, lp)));
            return 123;
        }
        if msg == WM_NCDESTROY {
            let mut data = 0;
            REMOVED.with(|r| r.set(GetWindowSubclass(hwnd, Some(caption_guard), SUBCLASS_ID, &mut data) == 0));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }

    struct TestWindow(HWND);
    impl Drop for TestWindow {
        fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
    }

    #[test]
    fn forwards_activation_and_preserves_other_window_messages() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let window = TestWindow(unsafe {
            CreateWindowExW(0, class.as_ptr(), ptr::null(), WS_POPUP, 0, 0, 100, 100, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null())
        });
        assert!(!window.0.is_null());
        unsafe {
            assert_ne!(SetWindowSubclass(window.0, Some(observer), 1, 0), 0);
            install_on_window(window.0).unwrap();
            install_on_window(window.0).unwrap();
            for active in [0, 1] {
                assert_eq!(SendMessageW(window.0, WM_NCACTIVATE, active, 42), 123);
                assert_eq!(RECEIVED.with(Cell::get), (WM_NCACTIVATE, active, -1));
            }
            for msg in [WM_SYSCOMMAND, WM_APP] {
                assert_eq!(SendMessageW(window.0, msg, 7, 42), 123);
                assert_eq!(RECEIVED.with(Cell::get), (msg, 7, 42));
            }
            drop(window);
            assert!(REMOVED.with(Cell::get), "guard removed before forwarding destruction");
        }
    }
}
