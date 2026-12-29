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
static LOGIN_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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
        if login_launch() {
            LOGIN_HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
            ShowWindow(hwnd, SW_HIDE);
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
    LOGIN_HIDDEN.store(false, std::sync::atomic::Ordering::Relaxed);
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
            // GPUI applies its initial placement after the first frame even
            // for a hidden window. Keep it hidden until explicit activation.
            WM_WINDOWPOSCHANGING
                if lp != 0 && LOGIN_HIDDEN.load(std::sync::atomic::Ordering::Relaxed) =>
            {
                let pos = lp as *mut WINDOWPOS;
                (*pos).flags = ((*pos).flags & !SWP_SHOWWINDOW) | SWP_NOACTIVATE;
            }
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

pub fn login_launch() -> bool {
    std::env::args_os().skip(1).any(|s| s == "--tray")
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn login_command() -> std::io::Result<String> {
    let path = std::env::current_exe()?;
    let path = path
        .to_str()
        .filter(|s| !s.contains(['"', '\r', '\n']))
        .ok_or_else(|| std::io::Error::other("Unsupported Veyra path"))?;
    let command = format!("\"{path}\" --tray");
    if command.encode_utf16().count() >= 260 {
        return Err(std::io::Error::other("Move Veyra to a shorter path"));
    }
    Ok(command)
}

pub fn login_enabled() -> bool {
    use winreg::{RegKey, enums::*};
    login_command().is_ok_and(|expected| {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN, KEY_READ | KEY_WOW64_64KEY)
            .and_then(|key| key.get_value::<String, _>("Veyra"))
            .is_ok_and(|s| s == expected)
    })
}

pub fn set_login(enabled: bool) -> std::io::Result<()> {
    use winreg::{RegKey, enums::*};
    let expected = login_command()?;
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let access = KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY;
    let key = if enabled {
        user.create_subkey_with_flags(RUN, access)?.0
    } else {
        match user.open_subkey_with_flags(RUN, access) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        }
    };
    match key.get_value::<String, _>("Veyra") {
        Ok(value) if value != expected => Err(std::io::Error::other(
            "Disable startup in the other Veyra installation first",
        )),
        Ok(_) if !enabled => key.delete_value("Veyra"),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if enabled {
                key.set_value("Veyra", &expected)?;
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}
