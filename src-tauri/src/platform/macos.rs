mod accessibility;
mod modifier_shortcut;
pub(crate) use modifier_shortcut::{
    reset_modifier_monitor, start_modifier_monitor, stop_modifier_monitor,
};

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWindow,
    NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_core_graphics::{CGEvent, CGEventFlags, CGPreflightPostEventAccess};
use tauri::{window::Monitor, WebviewWindow};
use window_vibrancy::{
    apply_vibrancy, clear_vibrancy, NSVisualEffectMaterial, NSVisualEffectState,
};

use crate::core::{AppError, AppResult};

pub(crate) fn open_link(link: &str) -> AppResult<()> {
    use objc2_foundation::{NSString, NSURL};
    let url = NSURL::URLWithString(&NSString::from_str(link)).ok_or(AppError::InvalidInput)?;
    NSWorkspace::sharedWorkspace()
        .openURL(&url)
        .then_some(())
        .ok_or(AppError::Unavailable)
}

pub(crate) fn monitor_at_cursor(window: &WebviewWindow) -> Option<Monitor> {
    // The macOS monitor lookup uses Quartz display bounds. Keep the cursor
    // in the same coordinate space, including on Retina and mixed-DPI setups.
    let event = CGEvent::new(None)?;
    let point = CGEvent::location(Some(&event));
    window.monitor_from_point(point.x, point.y).ok().flatten()
}

#[derive(Clone)]
pub(crate) struct Foreground {
    pid: i32,
    launched_at: f64,
}

pub(crate) fn capture_foreground() -> Option<Foreground> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid as u32 == std::process::id() {
        return None;
    }
    Some(Foreground {
        pid,
        launched_at: app.launchDate()?.timeIntervalSinceReferenceDate(),
    })
}

pub(crate) fn restore_foreground(target: Foreground) {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
    else {
        return;
    };
    if !app.isTerminated()
        && app
            .launchDate()
            .is_some_and(|date| date.timeIntervalSinceReferenceDate() == target.launched_at)
    {
        let options = NSApplicationActivationOptions::empty();
        if let Some(main) = MainThreadMarker::new() {
            NSApplication::sharedApplication(main).yieldActivationToApplication(&app);
            if app.activateFromApplication_options(
                &NSRunningApplication::currentApplication(),
                options,
            ) {
                return;
            }
        }
        let _ = app.activateWithOptions(options);
    }
}

pub(crate) fn selected_text(target: &Foreground, limit: usize) -> Option<String> {
    objc2::rc::autoreleasepool(|_| {
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)?;
        if app.isTerminated()
            || app.launchDate()?.timeIntervalSinceReferenceDate() != target.launched_at
        {
            return None;
        }
        accessibility::selected_text(target.pid, limit)
    })
}

pub(crate) fn remember_selection_origin(target: Option<&Foreground>, preload: bool) {
    accessibility::remember_selection_origin(
        target.map(|target| target.pid),
        preload.then_some(crate::plugins::translation::MAX_TEXT),
    );
}

pub(crate) fn paste_in_settings(window: &WebviewWindow, sequence: u64) -> bool {
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    if !still_owns_focus(window) || super::clipboard::sequence() != sequence {
        return false;
    }
    // SAFETY: paste: is the standard AppKit action. A nil target resolves
    // through the key window's responder chain, with no synthetic keystrokes.
    unsafe {
        NSApplication::sharedApplication(main).sendAction_to_from(objc2::sel!(paste:), None, None)
    }
}

pub(crate) fn request_paste_access() -> bool {
    let post_event = CGPreflightPostEventAccess();
    let accessibility = accessibility::trusted();
    tracing::debug!(
        post_event,
        accessibility,
        "automatic paste permission check"
    );
    post_event || accessibility || accessibility::request_access()
}

pub(crate) fn paste_if_focused(target: &Foreground, sequence: u64) -> AppResult<bool> {
    let target_is_frontmost = || {
        capture_foreground().is_some_and(|current| {
            current.pid == target.pid && current.launched_at == target.launched_at
        })
    };
    if !target_is_frontmost() {
        return Ok(false);
    }
    let clipboard_is_current = || super::clipboard::sequence() == sequence;
    if !clipboard_is_current() {
        return Err(AppError::ClipboardBusy);
    }
    if !CGPreflightPostEventAccess() {
        if !accessibility::trusted() {
            return Err(AppError::PermissionDenied);
        }
        let pasted = accessibility::paste_menu_command(target.pid, || {
            target_is_frontmost() && clipboard_is_current()
        });
        tracing::debug!(pasted, "attempted accessibility paste menu action");
        return if pasted {
            Ok(true)
        } else {
            Err(AppError::Unavailable)
        };
    }
    const ANSI_V: u16 = 9;
    let down = CGEvent::new_keyboard_event(None, ANSI_V, true).ok_or(AppError::Unavailable)?;
    let up = CGEvent::new_keyboard_event(None, ANSI_V, false).ok_or(AppError::Unavailable)?;
    for event in [&*down, &*up] {
        CGEvent::set_flags(Some(event), CGEventFlags::MaskCommand);
        CGEvent::post_to_pid(target.pid, Some(event));
    }
    tracing::debug!(pid = target.pid, "posted paste shortcut");
    Ok(true)
}

pub(crate) fn still_owns_focus(window: &WebviewWindow) -> bool {
    window.is_focused().unwrap_or(false)
        && NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .is_some_and(|app| app.processIdentifier() as u32 == std::process::id())
}

fn native_window(window: &WebviewWindow) -> Option<&NSWindow> {
    let _main_thread = MainThreadMarker::new()?;
    let pointer = window.ns_window().ok()?.cast::<NSWindow>();
    // Tauri owns the NSWindow for the lifetime of the WebviewWindow. Access it
    // on the AppKit thread without transferring ownership or retaining the pointer.
    unsafe { pointer.as_ref() }
}

pub(crate) fn configure(window: &WebviewWindow) {
    if let Some(native) = native_window(window) {
        native.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        native.setHasShadow(true);
    }
}

pub(crate) fn focus(window: &WebviewWindow) -> AppResult<()> {
    let mtm = MainThreadMarker::new().ok_or(AppError::Internal)?;
    window.show().map_err(|_| AppError::Unavailable)?;
    NSApplication::sharedApplication(mtm).activate();
    if let Some(native) = native_window(window) {
        native.makeKeyAndOrderFront(None);
    }
    window.set_focus().map_err(|_| AppError::Unavailable)
}

pub(crate) fn set_glass(window: &WebviewWindow, was_enabled: bool, requested: bool) -> bool {
    let enabled =
        requested && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency();
    if enabled == was_enabled {
        return enabled;
    }
    if !enabled {
        let _ = clear_vibrancy(window);
        return false;
    }
    apply_vibrancy(
        window,
        NSVisualEffectMaterial::Popover,
        Some(NSVisualEffectState::Active),
        Some(14.0),
    )
    .is_ok()
}

pub(crate) fn request_shutdown() -> AppResult<()> {
    // Match the Apple menu by asking loginwindow to show its shutdown dialog.
    send_power_event(objc2_core_services::kAEShowShutdownDialog)
}

pub(crate) fn request_sleep() -> AppResult<()> {
    send_power_event(objc2_core_services::kAESleep)
}

fn send_power_event(event_id: u32) -> AppResult<()> {
    use objc2_core_services::{
        kAECanInteract, kAEDefaultTimeout, kAENoReply, kAnyTransactionID, kAutoGenerateReturnID,
        kCoreEventClass, AESendMessage,
    };
    use objc2_foundation::{NSAppleEventDescriptor, NSString};

    let target = NSAppleEventDescriptor::descriptorWithBundleIdentifier(&NSString::from_str(
        "com.apple.loginwindow",
    ));
    let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
        kCoreEventClass, event_id, Some(&target), kAutoGenerateReturnID as i16, kAnyTransactionID,
    );
    // The descriptor owns the event for the duration of the call. The Apple
    // SDK permits a null reply buffer when no reply is requested.
    let code = unsafe {
        AESendMessage(
            event.aeDesc(),
            std::ptr::null_mut(),
            (kAENoReply | kAECanInteract) as i32,
            kAEDefaultTimeout.into(),
        )
    };
    if code != 0 {
        tracing::warn!(code, event_id, "system power request failed");
        return Err(AppError::Unavailable);
    }
    Ok(())
}
