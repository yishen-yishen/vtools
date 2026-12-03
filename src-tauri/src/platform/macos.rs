use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWindow,
    NSWindowCollectionBehavior, NSWorkspace,
};
use tauri::WebviewWindow;
use window_vibrancy::{
    apply_vibrancy, clear_vibrancy, NSVisualEffectMaterial, NSVisualEffectState,
};

use crate::core::{AppError, AppResult};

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
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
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
