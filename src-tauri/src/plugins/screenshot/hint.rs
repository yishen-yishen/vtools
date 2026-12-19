use std::{
    ptr::NonNull,
    sync::Arc,
    time::{Duration, Instant},
};

use block2::RcBlock;
use objc2::{rc::Retained, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSPanel, NSScreen,
    NSScreenSaverWindowLevel, NSTextField, NSTitlePosition, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSPointInRect, NSRect, NSSize, NSString, NSTimer};
use tauri::AppHandle;

// The capture worker owns the only strong reference, including on error exits.
pub(super) fn follow_cursor(app: &AppHandle) -> Arc<()> {
    let lifetime = Arc::new(());
    let active = Arc::downgrade(&lifetime);
    let _ = app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let panel = make_panel(mtm);
        let size = panel.frame().size;
        // Give screencapture time to take its initial snapshot before showing the hint.
        let show_at = Instant::now() + Duration::from_millis(180);
        let tick = RcBlock::new(move |timer: NonNull<NSTimer>| {
            if active.upgrade().is_none() || NSEvent::pressedMouseButtons() & 1 != 0 {
                panel.orderOut(None);
                // NSTimer passes itself to the block on the main run loop.
                unsafe { timer.as_ref().invalidate() };
                return;
            }
            if Instant::now() < show_at {
                return;
            }
            let mouse = NSEvent::mouseLocation();
            for screen in NSScreen::screens(mtm).iter() {
                if NSPointInRect(mouse, screen.frame()) {
                    panel.setFrameOrigin(position(mouse, size, screen.frame()));
                    if !panel.isVisible() {
                        panel.orderFrontRegardless();
                    }
                    break;
                }
            }
        });
        // The run loop retains the timer and copies the block until invalidation.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0 / 60.0, true, &tick) };
    });
    lifetime
}

fn make_panel(mtm: MainThreadMarker) -> Retained<NSPanel> {
    let label = NSTextField::labelWithString(&NSString::from_str("框选需要翻译的内容"), mtm);
    label.setTextColor(Some(&NSColor::whiteColor()));
    label.sizeToFit();
    let size = label.frame().size;
    let frame = NSRect::new(
        NSPoint::default(),
        NSSize::new(size.width + 24., size.height + 14.),
    );
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setIgnoresMouseEvents(true);
    panel.setHidesOnDeactivate(false);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    let background = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
    background.setBoxType(NSBoxType::Custom);
    background.setTitlePosition(NSTitlePosition::NoTitle);
    background.setContentViewMargins(NSSize::default());
    background.setBorderWidth(0.);
    background.setCornerRadius(8.);
    background.setFillColor(&NSColor::colorWithWhite_alpha(0.10, 0.90));
    label.setFrameOrigin(NSPoint::new(12., 7.));
    background.addSubview(&label);
    panel.setContentView(Some(&background));
    panel
}

fn position(mouse: NSPoint, size: NSSize, screen: NSRect) -> NSPoint {
    let mut x = mouse.x + 18.;
    let mut y = mouse.y - size.height - 22.;
    if x + size.width > screen.origin.x + screen.size.width {
        x = mouse.x - size.width - 18.;
    }
    if y < screen.origin.y {
        y = mouse.y + 22.;
    }
    NSPoint::new(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_below_and_right_of_cursor() {
        let screen = NSRect::new(NSPoint::default(), NSSize::new(1440., 900.));
        let size = NSSize::new(150., 30.);
        let p = position(NSPoint::new(200., 400.), size, screen);
        assert!(p.x > 200. && p.y + size.height < 400.);
    }

    #[test]
    fn flips_at_bottom_right_on_offset_display() {
        let screen = NSRect::new(NSPoint::new(-1440., -200.), NSSize::new(1440., 900.));
        let size = NSSize::new(150., 30.);
        let p = position(NSPoint::new(-1., -199.), size, screen);
        assert!(p.x + size.width < -1. && p.y > -199.);
        assert!(NSPointInRect(p, screen));
    }
}
