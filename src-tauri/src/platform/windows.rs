use tauri::WebviewWindow;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    },
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, IsWindow,
        SetForegroundWindow, SM_REMOTESESSION,
    },
};

use crate::core::{AppError, AppResult};

pub(crate) struct Foreground {
    hwnd: isize,
    pid: u32,
}

pub(crate) fn capture_foreground() -> Option<Foreground> {
    // Win32 returns a borrowed HWND; this code never closes it.
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        if GetWindowThreadProcessId(window, Some(&mut pid)) == 0 || pid == std::process::id() {
            return None;
        }
        Some(Foreground {
            hwnd: window.0 as isize,
            pid,
        })
    }
}

pub(crate) fn restore_foreground(target: Foreground) {
    let window = HWND(target.hwnd as *mut _);
    // Validate the HWND and process before asking the OS to restore focus.
    unsafe {
        let mut pid = 0;
        if IsWindow(Some(window)).as_bool()
            && GetWindowThreadProcessId(window, Some(&mut pid)) != 0
            && pid == target.pid
        {
            let _ = SetForegroundWindow(window);
        }
    }
}

pub(crate) fn still_owns_focus(window: &WebviewWindow) -> bool {
    // Compare non-owning HWND values on the UI thread.
    window
        .hwnd()
        .is_ok_and(|hwnd| unsafe { GetForegroundWindow() == hwnd })
}

pub(crate) fn configure(_: &WebviewWindow) {}

pub(crate) fn focus(window: &WebviewWindow) -> AppResult<()> {
    window.show().map_err(|_| AppError::Unavailable)?;
    let _ = window.set_focus();
    if !still_owns_focus(window) {
        if let Ok(hwnd) = window.hwnd() {
            // Make one request. The OS may decline; the shown window remains clickable.
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
    Ok(())
}

pub(crate) fn set_glass(window: &WebviewWindow, was_enabled: bool, requested: bool) -> bool {
    // Reading this system metric takes no pointers or window ownership.
    let enabled = requested && unsafe { GetSystemMetrics(SM_REMOTESESSION) == 0 };
    if enabled == was_enabled {
        return enabled;
    }
    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    let backdrop = if enabled {
        DWMSBT_TRANSIENTWINDOW
    } else {
        DWMSBT_NONE
    };
    // DWM reads the backdrop value during the call. Older versions reject
    // the attribute and allow the caller to keep the opaque panel.
    let applied = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            std::ptr::from_ref(&backdrop).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        )
    };
    enabled && applied.is_ok()
}
