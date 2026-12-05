use std::{
    ptr::{self, NonNull},
    time::{Duration, Instant},
};

use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFGetTypeID, CFNumber, CFRetained, CFString, CFType,
};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: &CFDictionary) -> u8;
    static kAXTrustedCheckOptionPrompt: &'static CFString;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementSetMessagingTimeout(element: &CFType, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: &CFType,
        attribute: &CFString,
        value: *mut *mut CFType,
    ) -> i32;
    fn AXUIElementPerformAction(element: &CFType, action: &CFString) -> i32;
}

pub(super) fn trusted() -> bool {
    // AXIsProcessTrusted is a read-only query for the calling process.
    unsafe { AXIsProcessTrusted() != 0 }
}

pub(super) fn request_access() -> bool {
    // The SDK exports this key as a process-lifetime CFString reference.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::from_slices(&[prompt_key], &[CFBoolean::new(true)]);
    // The system prompt is asynchronous. The immediate result is current trust.
    unsafe { AXIsProcessTrustedWithOptions(options.as_opaque()) != 0 }
}

pub(super) fn paste_menu_command(pid: i32, still_ready: impl FnOnce() -> bool) -> bool {
    let Some(application) = NonNull::new(unsafe { AXUIElementCreateApplication(pid) }) else {
        return false;
    };
    // The Create call returns an owned Core Foundation reference for this PID.
    let application = unsafe { CFRetained::from_raw(application) };
    find_and_press(&application, still_ready).unwrap_or(false)
}

fn find_and_press(application: &CFType, still_ready: impl FnOnce() -> bool) -> Option<bool> {
    let deadline = Instant::now() + Duration::from_millis(200);
    let menu_bar = attribute(application, "AXMenuBar")?;
    let headings = attribute(&menu_bar, "AXChildren")?
        .downcast::<CFArray>()
        .ok()?;
    for heading in elements(&headings) {
        if Instant::now() >= deadline {
            break;
        }
        let Some(menus) =
            attribute(heading, "AXChildren").and_then(|value| value.downcast::<CFArray>().ok())
        else {
            continue;
        };
        for menu in elements(&menus) {
            if Instant::now() >= deadline {
                return Some(false);
            }
            let Some(items) =
                attribute(menu, "AXChildren").and_then(|value| value.downcast::<CFArray>().ok())
            else {
                continue;
            };
            for item in elements(&items) {
                if Instant::now() >= deadline {
                    return Some(false);
                }
                if is_paste_item(item) {
                    // Recheck focus and clipboard after consulting the target app.
                    return Some(
                        still_ready()
                            && unsafe {
                                AXUIElementPerformAction(item, &CFString::from_str("AXPress"))
                            } == 0,
                    );
                }
            }
        }
    }
    Some(false)
}

fn is_paste_item(item: &CFType) -> bool {
    let command =
        attribute(item, "AXMenuItemCmdChar").and_then(|value| value.downcast::<CFString>().ok());
    if !command.is_some_and(|value| value.to_string().eq_ignore_ascii_case("v")) {
        return false;
    }
    // In the Accessibility menu API, zero represents Command alone.
    let modifiers = attribute(item, "AXMenuItemCmdModifiers")
        .and_then(|value| value.downcast::<CFNumber>().ok())
        .and_then(|value| value.as_i32());
    modifiers == Some(0)
        && attribute(item, "AXEnabled")
            .and_then(|value| value.downcast::<CFBoolean>().ok())
            .is_some_and(|value| value.as_bool())
}

fn attribute(element: &CFType, name: &str) -> Option<CFRetained<CFType>> {
    if CFGetTypeID(Some(element)) != unsafe { AXUIElementGetTypeID() } {
        return None;
    }
    let mut value = ptr::null_mut();
    // The timeout is per AX object. Apply it to each queried element.
    unsafe { AXUIElementSetMessagingTimeout(element, 0.05) };
    let status =
        unsafe { AXUIElementCopyAttributeValue(element, &CFString::from_str(name), &mut value) };
    if status != 0 {
        return None;
    }
    // AX returns an owned CF reference for a successfully copied attribute.
    NonNull::new(value).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn elements(array: &CFArray) -> impl Iterator<Item = &CFType> {
    (0..array.len()).filter_map(|index| {
        // AXChildren is a CF array of retained accessibility elements.
        unsafe {
            array
                .value_at_index(index as isize)
                .cast::<CFType>()
                .as_ref()
        }
    })
}
