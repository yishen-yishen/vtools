use tauri::WebviewWindow;
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    },
    UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    },
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId,
        IsWindow, SetForegroundWindow, GUITHREADINFO, SM_REMOTESESSION,
    },
};

use crate::core::{AppError, AppResult};

pub(crate) fn open_link(link: &str) -> AppResult<()> {
    use windows::{
        core::HSTRING,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let url = HSTRING::from(link);
    // ShellExecuteW returns a value above 32 on success, not an owned handle.
    let result = unsafe { ShellExecuteW(None, None, &url, None, None, SW_SHOWNORMAL) };
    (result.0 as isize > 32)
        .then_some(())
        .ok_or(AppError::Unavailable)
}

#[derive(Clone)]
pub(crate) struct Foreground {
    hwnd: isize,
    pid: u32,
    focused_control: Option<isize>,
}

pub(crate) fn capture_foreground() -> Option<Foreground> {
    // Win32 returns a borrowed HWND; this code never closes it.
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, Some(&mut pid));
        if thread == 0 || pid == std::process::id() {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let focused_control = (GetGUIThreadInfo(thread, &mut info).is_ok()
            && !info.hwndFocus.0.is_null())
        .then_some(info.hwndFocus.0 as isize);
        Some(Foreground {
            hwnd: window.0 as isize,
            pid,
            focused_control,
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

pub(crate) fn selected_text(target: &Foreground, limit: usize) -> Option<String> {
    use windows::Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        },
        UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
        },
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Paired with CoInitializeEx on this worker thread.
            unsafe { CoUninitialize() };
        }
    }

    // Both the HWND and the accessibility object must belong to the original process.
    unsafe {
        let hwnd = HWND(target.focused_control.unwrap_or(target.hwnd) as *mut _);
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid != target.pid {
            return None;
        }
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let element = automation.ElementFromHandle(hwnd).ok()?;
        if element.CurrentProcessId().ok()? as u32 != target.pid
            || element.CurrentIsPassword().ok()?.as_bool()
        {
            return None;
        }
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        let count = ranges.Length().ok()?;
        if !(1..=32).contains(&count) {
            return None;
        }
        let mut selection = String::new();
        for index in 0..count {
            let remaining = limit.checked_sub(selection.len())?;
            let text = ranges
                .GetElement(index)
                .ok()?
                .GetText((remaining + 1) as i32)
                .ok()?;
            if text.is_empty() {
                continue;
            }
            let text = text.to_string();
            if !selection.is_empty() {
                selection.push('\n');
            }
            selection.push_str(&text);
            if selection.len() > limit {
                return None;
            }
        }
        Some(selection)
    }
}

pub(crate) fn request_paste_access() -> bool {
    true
}

pub(crate) fn paste_if_focused(target: &Foreground, sequence: u64) -> AppResult<bool> {
    if !capture_foreground().is_some_and(|current| {
        current.hwnd == target.hwnd
            && current.pid == target.pid
            && target
                .focused_control
                .is_none_or(|control| current.focused_control == Some(control))
    }) {
        return Ok(false);
    }
    // Wait for physical modifiers from the launch shortcut to be released.
    if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 })
    {
        return Ok(false);
    }
    let event = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let input = [
        event(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        event(VK_V, KEYBD_EVENT_FLAGS(0)),
        event(VK_V, KEYEVENTF_KEYUP),
        event(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    if unsafe { GetForegroundWindow() } != HWND(target.hwnd as *mut _) {
        return Ok(false);
    }
    if super::clipboard::sequence() != sequence {
        return Err(AppError::ClipboardBusy);
    }
    let sent = unsafe { SendInput(&input, std::mem::size_of::<INPUT>() as i32) };
    if sent == input.len() as u32 {
        Ok(true)
    } else {
        Err(AppError::Unavailable)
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

pub(crate) fn request_shutdown() -> AppResult<()> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, process::CommandExt},
        path::PathBuf,
        process::Command,
    };
    use windows::Win32::System::{
        SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
    };

    let mut directory = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut directory)) } as usize;
    if length == 0 || length >= directory.len() {
        return Err(AppError::Unavailable);
    }
    let program = PathBuf::from(OsString::from_wide(&directory[..length])).join("shutdown.exe");
    let status = Command::new(program)
        .args(["/s", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()
        .map_err(|_| AppError::Unavailable)?;
    status.success().then_some(()).ok_or(AppError::Unavailable)
}

pub(crate) fn request_sleep() -> AppResult<()> {
    use std::sync::Mutex;
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::{GetLastError, ERROR_SUCCESS, HANDLE},
            Security::{
                AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES,
                SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
                TOKEN_QUERY,
            },
            System::{
                Power::SetSuspendState,
                Threading::{GetCurrentProcess, OpenProcessToken},
            },
        },
    };

    // The privilege is process-wide. Keep requests from overlapping while it is enabled.
    static SLEEP_REQUEST: Mutex<()> = Mutex::new(());
    let _request = SLEEP_REQUEST
        .try_lock()
        .map_err(|_| AppError::Unavailable)?;

    // Windows fills the token and privilege structures on this worker thread.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .map_err(|_| AppError::Unavailable)?;
        let token = Owned::new(token);

        let mut privilege = LUID_AND_ATTRIBUTES {
            Attributes: SE_PRIVILEGE_ENABLED,
            ..Default::default()
        };
        LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut privilege.Luid)
            .map_err(|_| AppError::Unavailable)?;
        let desired = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [privilege],
        };
        let mut previous = TOKEN_PRIVILEGES::default();
        let mut previous_size = 0;
        AdjustTokenPrivileges(
            *token,
            false,
            Some(&desired),
            std::mem::size_of_val(&previous) as u32,
            Some(&mut previous),
            Some(&mut previous_size),
        )
        .map_err(|_| AppError::Unavailable)?;

        // AdjustTokenPrivileges can succeed even when the token lacks the privilege.
        let suspended = GetLastError() == ERROR_SUCCESS && SetSuspendState(false, false, false);
        if previous.PrivilegeCount != 0 {
            AdjustTokenPrivileges(*token, false, Some(&previous), 0, None, None)
                .map_err(|_| AppError::Unavailable)?;
        }
        suspended.then_some(()).ok_or(AppError::Unavailable)
    }
}
