use std::{cell::RefCell, ffi::c_void, ptr::NonNull, time::Duration};

use objc2_core_foundation::{
    kCFRunLoopCommonModes, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource,
};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType, CGPreflightListenEventAccess, CGRequestListenEventAccess,
};
use tauri::{AppHandle, Manager};

use crate::core::{
    dispatch_shortcut,
    shortcut::{Modifier, Shortcuts},
    AppError, AppResult,
};

const TAP_INTERVAL: Duration = Duration::from_millis(450);
const MODIFIER_FLAGS: CGEventFlags = CGEventFlags::MaskCommand
    .union(CGEventFlags::MaskControl)
    .union(CGEventFlags::MaskAlternate)
    .union(CGEventFlags::MaskShift)
    .union(CGEventFlags::MaskSecondaryFn)
    .union(CGEventFlags::MaskHelp);

struct Taps {
    flags: CGEventFlags,
    down: Option<(Modifier, Duration)>,
    released: Option<(Modifier, Duration)>,
}

impl Default for Taps {
    fn default() -> Self {
        Self {
            flags: CGEventFlags::empty(),
            down: None,
            released: None,
        }
    }
}

impl Taps {
    fn flags_changed(&mut self, flags: CGEventFlags, now: Duration) -> Option<Modifier> {
        let flags = flags & MODIFIER_FLAGS;
        let previous = std::mem::replace(&mut self.flags, flags);
        let modifier = |flags| match flags {
            CGEventFlags::MaskCommand => Some(Modifier::Command),
            CGEventFlags::MaskControl => Some(Modifier::Control),
            CGEventFlags::MaskAlternate => Some(Modifier::Option),
            CGEventFlags::MaskShift => Some(Modifier::Shift),
            _ => None,
        };
        if previous.is_empty() {
            self.down = modifier(flags).map(|key| (key, now));
            if self
                .released
                .is_some_and(|(key, _)| Some(key) != modifier(flags))
            {
                self.released = None;
            }
            return None;
        }
        if flags.is_empty() {
            if let Some((key, down)) = self.down.take() {
                if now
                    .checked_sub(down)
                    .is_some_and(|elapsed| elapsed <= TAP_INTERVAL)
                {
                    if self.released.is_some_and(|(prior, released)| {
                        prior == key
                            && now
                                .checked_sub(released)
                                .is_some_and(|elapsed| elapsed <= TAP_INTERVAL)
                    }) {
                        self.released = None;
                        return Some(key);
                    }
                    self.released = Some((key, now));
                    return None;
                }
            }
        }
        self.cancel();
        None
    }

    fn cancel(&mut self) {
        self.down = None;
        self.released = None;
    }
}

struct Monitor {
    app: AppHandle,
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    taps: Taps,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.source.invalidate();
        self.port.invalidate();
    }
}

thread_local! {
    // Tauri installs and removes the tap on the main run loop, which also delivers its callbacks.
    static MONITOR: RefCell<Option<Monitor>> = const { RefCell::new(None) };
}

pub(crate) fn start_modifier_monitor(app: &AppHandle, prompt: bool) -> AppResult<()> {
    if MONITOR.with(|monitor| monitor.borrow().is_some()) {
        return Ok(());
    }
    if !(CGPreflightListenEventAccess() || (prompt && CGRequestListenEventAccess())) {
        return Err(AppError::HotkeyInputMonitoring);
    }
    let run_loop = CFRunLoop::main().ok_or(AppError::Unavailable)?;
    let mask = [
        CGEventType::FlagsChanged,
        CGEventType::KeyDown,
        CGEventType::LeftMouseDown,
        CGEventType::RightMouseDown,
        CGEventType::OtherMouseDown,
        CGEventType::ScrollWheel,
    ]
    .into_iter()
    .fold(0, |mask, event| mask | (1 << event.0));
    // The tap is listen-only and the callback returns its borrowed event untouched.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::TailAppendEventTap,
            CGEventTapOptions::ListenOnly,
            mask,
            Some(event_received),
            std::ptr::null_mut(),
        )
    }
    .ok_or(AppError::Unavailable)?;
    let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
        port.invalidate();
        return Err(AppError::Unavailable);
    };
    run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
    MONITOR.with(|monitor| {
        monitor.replace(Some(Monitor {
            app: app.clone(),
            port,
            source,
            taps: Taps::default(),
        }));
    });
    Ok(())
}

pub(crate) fn stop_modifier_monitor() {
    MONITOR.with(|monitor| drop(monitor.take()));
}

pub(crate) fn reset_modifier_monitor() {
    MONITOR.with(|monitor| {
        if let Some(monitor) = monitor.borrow_mut().as_mut() {
            monitor.taps = Taps::default();
        }
    });
}

unsafe extern "C-unwind" fn event_received(
    _: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    let completed = MONITOR.with(|monitor| {
        let mut monitor = monitor.borrow_mut();
        let monitor = monitor.as_mut()?;
        match event_type {
            CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
                monitor.taps = Taps::default();
                CGEvent::tap_enable(&monitor.port, true);
                None
            }
            CGEventType::FlagsChanged => {
                // Only modifier flags and timestamps are read. Other events simply cancel the gesture.
                let event = Some(unsafe { event.as_ref() });
                let modifier = monitor.taps.flags_changed(
                    CGEvent::flags(event),
                    Duration::from_nanos(CGEvent::timestamp(event)),
                )?;
                Some((monitor.app.clone(), modifier))
            }
            _ => {
                monitor.taps.cancel();
                None
            }
        }
    });
    if let Some((app, modifier)) = completed {
        if let Some(view) = app.state::<Shortcuts>().double_tap_target(modifier) {
            // Tauri runs main-thread tasks inline here. Return the event before
            // opening a window or asking the foreground app for its selection.
            dispatch2::DispatchQueue::main().exec_async(move || {
                if app.state::<Shortcuts>().double_tap_target(modifier) == Some(view) {
                    dispatch_shortcut(&app, view);
                }
            });
        }
    }
    event.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_short_taps_trigger_on_release_and_consume_the_pair() {
        let mut taps = Taps::default();
        let mut edge = |flags, millis| taps.flags_changed(flags, Duration::from_millis(millis));
        let command = CGEventFlags::MaskCommand;
        let up = CGEventFlags::empty();
        assert_eq!(edge(command, 0), None);
        assert_eq!(edge(up, 50), None);
        assert_eq!(edge(command, 180), None);
        assert_eq!(edge(up, 220), Some(Modifier::Command));
        assert_eq!(edge(command, 280), None);
        assert_eq!(edge(up, 320), None);
    }

    #[test]
    fn chords_long_presses_and_slow_pairs_do_not_trigger() {
        let mut taps = Taps::default();
        let command = CGEventFlags::MaskCommand;
        let shift = CGEventFlags::MaskShift;
        let up = CGEventFlags::empty();
        for (flags, millis) in [
            (command, 0),
            (up, 30),
            (command, 510),
            (up, 550),
            (command, 600),
            (command | shift, 610),
            (command, 615),
            (up, 620),
            (command, 630),
            (up, 1140),
            (command, 1150),
            (up, 1180),
        ] {
            assert_eq!(
                taps.flags_changed(flags, Duration::from_millis(millis)),
                None
            );
        }
        assert_eq!(
            taps.flags_changed(command, Duration::from_millis(1200)),
            None
        );
        taps.cancel(); // A normal keydown or mouse press breaks the pair.
        assert_eq!(taps.flags_changed(up, Duration::from_millis(1210)), None);
    }
}
