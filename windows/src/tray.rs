//! Notification icon owned by the native window and its message loop.
pub static CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub use crate::locale::RUSSIAN as RU;
use crate::locale::russian;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

// A second launch only requests that the existing desktop come forward.
static ACTIVATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn activate() {
    unsafe {
        let msg = RegisterWindowMessageW(w!("Veyra.Activate.1"));
        if msg != 0 {
            PostMessageW(HWND_BROADCAST, msg, 0, 0);
        }
    }
}
const CALLBACK: u32 = WM_APP + 0x561;
const ICON_ID: u32 = 1;
const SHOW: i32 = 1;
const EXIT: i32 = 2;

/// Call once on the window thread during app creation. On failure, leave
/// ordinary window close behavior intact.
pub fn install(window: &impl HasWindowHandle) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return false;
    };
    let hwnd = win.hwnd.get() as HWND;
    // The subclass stores only the broadcast message number. No Rust borrow
    // survives this call, including during reentrant popup menu callbacks.
    unsafe {
        ACTIVATE.store(
            RegisterWindowMessageW(w!("Veyra.Activate.1")),
            std::sync::atomic::Ordering::Release,
        );
        let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
        if restart == 0
            || SetWindowSubclass(hwnd, Some(proc), CALLBACK as usize, restart as usize) == 0
        {
            return false;
        }
        if !add_icon(hwnd) {
            RemoveWindowSubclass(hwnd, Some(proc), CALLBACK as usize);
            return false;
        }
    }
    true
}

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

unsafe fn add_icon(hwnd: HWND) -> bool {
    let mut data = icon(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = CALLBACK;
    for (dst, src) in data.szTip.iter_mut().zip("Veyra".encode_utf16()) {
        *dst = src;
    }
    // Both the window icon and the shared Windows fallback are borrowed.
    unsafe {
        data.hIcon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL as usize, 0) as HICON;
        if data.hIcon.is_null() {
            data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        !data.hIcon.is_null() && Shell_NotifyIconW(NIM_ADD, &data) != 0
    }
}

unsafe fn detach(hwnd: HWND) {
    unsafe {
        RemoveWindowSubclass(hwnd, Some(proc), CALLBACK as usize);
        Shell_NotifyIconW(NIM_DELETE, &icon(hwnd));
    }
}

unsafe fn show(hwnd: HWND) {
    unsafe {
        ShowWindow(
            hwnd,
            if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(hwnd);
    }
}

unsafe fn menu(hwnd: HWND) {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            show(hwnd);
            return;
        }
        let popup = CreatePopupMenu();
        if popup.is_null() {
            show(hwnd);
            return;
        }
        let (show_label, exit_label) = if russian() {
            (w!("&Показать Veyra"), w!("&Выход"))
        } else {
            (w!("&Show Veyra"), w!("E&xit"))
        };
        let command = if AppendMenuW(popup, MF_STRING, SHOW as usize, show_label) != 0
            && AppendMenuW(popup, MF_STRING, EXIT as usize, exit_label) != 0
        {
            SetForegroundWindow(hwnd);
            let selected = TrackPopupMenu(
                popup,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                null(),
            );
            // Ensure the next tray menu also dismisses on outside clicks.
            PostMessageW(hwnd, WM_NULL, 0, 0);
            selected
        } else {
            SHOW
        };
        DestroyMenu(popup);
        match command {
            SHOW => show(hwnd),
            EXIT => {
                // Let winit process a normal close and eframe run its cleanup.
                detach(hwnd);
                show(hwnd);
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    restart: usize,
) -> LRESULT {
    unsafe {
        match msg {
            _ if msg != 0 && msg == ACTIVATE.load(std::sync::atomic::Ordering::Acquire) => {
                show(hwnd);
                return 0;
            }

            CALLBACK if wp == ICON_ID as usize => {
                match lp as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => show(hwnd),
                    WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                    _ => {}
                }
                return 0;
            }
            WM_CLOSE if CLOSE.load(std::sync::atomic::Ordering::Relaxed) => {
                // Explorer may have disappeared since registration. Never
                // hide the only window without a working way back to it.
                if Shell_NotifyIconW(NIM_MODIFY, &icon(hwnd)) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                    return 0;
                }
                detach(hwnd);
                show(hwnd);
            }
            WM_NCDESTROY => detach(hwnd),
            _ if msg == restart as u32
                && !add_icon(hwnd)
                && Shell_NotifyIconW(NIM_MODIFY, &icon(hwnd)) == 0 =>
            {
                detach(hwnd);
                show(hwnd);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
