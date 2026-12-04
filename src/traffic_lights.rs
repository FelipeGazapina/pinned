//! Puts a normal window's traffic lights on the row of the page's top bar.
//!
//! tauri's `traffic_light_position` does nothing here: with its `unstable` feature the page is a
//! child of the window's view, and wry moves the lights only for a page that is that view. The same
//! setting in the window's config reaches tao, which moves them in full screen too, where AppKit
//! keeps them in a window of its own.

use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{NSView, NSWindow, NSWindowButton, NSWindowDidResizeNotification, NSWindowOrderingMode, NSWindowStyleMask};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint};

/// The middle of the first light, from the window's left edge.
const FIRST: f64 = 22.0;
/// The middle of every light, from the window's top edge, in a top bar of 49 points.
const MIDDLE: f64 = 24.0;

define_class!(
    /// Lies behind the page and draws nothing. AppKit puts the lights back in its own place when it
    /// lays the window out, and draws after that, so this view places them when it is told to draw.
    /// AppKit tells it in a new window and after a change of theme, but not after a resize.
    #[unsafe(super(NSView))]
    struct Keeper;

    impl Keeper {
        /// Spares the view a bitmap as large as the window.
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            if let Some(window) = self.window() {
                place(&window);
            }
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _: &NSNotification) {
            self.setNeedsDisplay(true);
        }
    }
);

/// Keeps the lights of a new window in place for as long as it lives.
pub fn keep(window: &NSWindow) {
    let Some(content) = window.contentView() else { return };
    let keeper = Keeper::alloc(window.mtm()).set_ivars(());
    let keeper: Retained<Keeper> = unsafe { msg_send![super(keeper), initWithFrame: content.bounds()] };
    content.addSubview_positioned_relativeTo(&keeper, NSWindowOrderingMode::Below, None);
    // The notification center forgets the view when it dies, with its window.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &keeper,
            sel!(windowDidResize:),
            Some(NSWindowDidResizeNotification),
            Some(window),
        );
    }
}

/// Does nothing in full screen.
pub fn place(window: &NSWindow) {
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    let light = |button| window.standardWindowButton(button);
    let (Some(close), Some(minimize), Some(zoom)) =
        (light(NSWindowButton::CloseButton), light(NSWindowButton::MiniaturizeButton), light(NSWindowButton::ZoomButton))
    else {
        return;
    };
    let Some(title_bar) = (unsafe { close.superview().and_then(|view| view.superview()) }) else { return };
    let (first, second) = (close.frame(), minimize.frame());
    // The title bar cuts off what is outside it, so it grows to hold the lights.
    let mut bar = title_bar.frame();
    bar.size.height = MIDDLE + first.size.height;
    bar.origin.y = window.frame().size.height - bar.size.height;
    title_bar.setFrame(bar);
    let (left, step) = (FIRST - first.size.width / 2.0, second.origin.x - first.origin.x);
    for (light, x) in [(close, left), (minimize, left + step), (zoom, left + 2.0 * step)] {
        light.setFrameOrigin(NSPoint::new(x, first.size.height / 2.0));
    }
}
