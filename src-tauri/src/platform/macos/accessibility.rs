use std::{
    cell::RefCell,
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
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementGetPid(element: &CFType, pid: *mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(element: &CFType, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: &CFType,
        attribute: &CFString,
        value: *mut *mut CFType,
    ) -> i32;
    fn AXUIElementPerformAction(element: &CFType, action: &CFString) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: &CFType,
        attribute: &CFString,
        parameter: &CFType,
        value: *mut *mut CFType,
    ) -> i32;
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
    application(pid).is_some_and(|app| find_and_press(&app, still_ready).unwrap_or(false))
}

struct SelectionOrigin {
    pid: i32,
    focused: Option<CFRetained<CFType>>,
    text: Option<String>,
}

thread_local! {
    // AX references stay on the main thread.
    static SELECTION_ORIGIN: RefCell<Option<SelectionOrigin>> = const { RefCell::new(None) };
}

pub(super) fn remember_selection_origin(pid: Option<i32>, preload_limit: Option<usize>) {
    let origin = pid.filter(|_| trusted()).map(|pid| SelectionOrigin {
        pid,
        focused: system_focused_element(pid).or_else(|| focused_element(pid)),
        text: None,
    });
    SELECTION_ORIGIN.with(|slot| slot.replace(origin));
    // A direct translation shortcut can capture the selection before the app loses focus.
    if let Some((pid, limit)) = pid.zip(preload_limit) {
        let text = selected_text(pid, limit);
        SELECTION_ORIGIN.with(|slot| {
            if let Some(origin) = slot.borrow_mut().as_mut() {
                origin.text = text;
            }
        });
    }
}

fn focused_element(pid: i32) -> Option<CFRetained<CFType>> {
    let app = application(pid)?;
    attribute(&app, "AXFocusedUIElement")
}

fn system_focused_element(pid: i32) -> Option<CFRetained<CFType>> {
    // CreateSystemWide returns an owned AX reference.
    let system = NonNull::new(unsafe { AXUIElementCreateSystemWide() })?;
    let system = unsafe { CFRetained::from_raw(system) };
    let focused = attribute(&system, "AXFocusedUIElement")?;
    let mut owner = 0;
    (unsafe { AXUIElementGetPid(&focused, &mut owner) } == 0 && owner == pid).then_some(focused)
}

pub(super) fn selected_text(pid: i32, limit: usize) -> Option<String> {
    if !trusted() {
        return None;
    }
    let (focused, text) = SELECTION_ORIGIN.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|origin| origin.pid == pid)
            .map(|origin| (origin.focused.clone(), origin.text.clone()))
            .unwrap_or_default()
    });
    if text.is_some() {
        return text;
    }
    let deadline = Instant::now() + Duration::from_millis(180);
    let mut node = focused.or_else(|| focused_element(pid));
    // Native editors, Electron and WebKit may expose the selection on different
    // elements, for example on the containing web area instead of the focused control.
    for _ in 0..5 {
        let Some(element) = node.take().filter(|_| Instant::now() < deadline) else {
            break;
        };
        if string_attribute(&element, "AXSubrole")
            .is_some_and(|role| role.to_string() == "AXSecureTextField")
        {
            return None;
        }
        if let Some(selection) = selection_on(&element, limit, deadline) {
            return Some(selection);
        }
        node = attribute(&element, "AXParent");
    }

    if Instant::now() < deadline {
        let app = application(pid)?;
        let window = attribute(&app, "AXFocusedWindow")?;
        return selection_on(&window, limit, deadline)
            .or_else(|| window_selection(&window, limit, deadline));
    }
    None
}

fn window_selection(window: &CFType, limit: usize, deadline: Instant) -> Option<String> {
    // Some apps report focus on window chrome while a web view owns the selection.
    // Stay within the focused window and inspect only its outer accessibility layers.
    let mut queue = std::collections::VecDeque::new();
    let children = attribute(window, "AXChildren")?
        .downcast::<CFArray>()
        .ok()?;
    queue.extend(
        elements(&children)
            .take(12)
            .map(|child| (retain_child(child), 0)),
    );
    let mut selection = None;
    for _ in 0..20 {
        if Instant::now() >= deadline {
            break;
        }
        let Some((node, depth)) = queue.pop_front() else {
            break;
        };
        if string_attribute(&node, "AXRole").is_some_and(|role| role.to_string() == "AXWebArea") {
            if let Some(text) = selection_on(&node, limit, deadline) {
                if selection.as_ref().is_some_and(|previous| previous != &text) {
                    return None;
                }
                selection = Some(text);
            }
        } else if depth < 4 {
            if let Some(children) = attribute(&node, "AXChildren")
                .and_then(|children| children.downcast::<CFArray>().ok())
            {
                queue.extend(
                    elements(&children)
                        .take(12)
                        .map(|child| (retain_child(child), depth + 1)),
                );
            }
        }
    }
    selection
}

fn retain_child(child: &CFType) -> CFRetained<CFType> {
    // The AX children array owns this element while we take our own reference.
    unsafe { CFRetained::retain(NonNull::from(child)) }
}

fn string_attribute(element: &CFType, name: &str) -> Option<CFRetained<CFString>> {
    attribute(element, name)?.downcast::<CFString>().ok()
}

fn selection_on(element: &CFType, limit: usize, deadline: Instant) -> Option<String> {
    let bounded_text = |value: CFRetained<CFString>| {
        if value.length() as usize > limit {
            return None;
        }
        let text = value.to_string();
        (text.len() <= limit && !text.trim().is_empty()).then_some(text)
    };
    if let Some(text) = string_attribute(element, "AXSelectedText").and_then(bounded_text) {
        return Some(text);
    }
    for (range, read) in [
        ("AXSelectedTextMarkerRange", "AXStringForTextMarkerRange"),
        ("AXSelectedTextRange", "AXStringForRange"),
    ] {
        if Instant::now() >= deadline {
            break;
        }
        if let Some(text) = attribute(element, range).and_then(|range| {
            let mut value = ptr::null_mut();
            // The successful Copy call returns an owned CF reference.
            let status = unsafe {
                AXUIElementCopyParameterizedAttributeValue(
                    element,
                    &CFString::from_str(read),
                    &range,
                    &mut value,
                )
            };
            if status != 0 {
                return None;
            }
            let value = unsafe { CFRetained::from_raw(NonNull::new(value)?) };
            bounded_text(value.downcast::<CFString>().ok()?)
        }) {
            return Some(text);
        }
    }
    None
}

fn application(pid: i32) -> Option<CFRetained<CFType>> {
    let application = NonNull::new(unsafe { AXUIElementCreateApplication(pid) })?;
    // The Create call returns an owned Core Foundation reference for this PID.
    Some(unsafe { CFRetained::from_raw(application) })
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
