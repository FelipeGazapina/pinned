//! Puts a normal window's traffic lights on the row of the page's top bar.
//!
//! tauri's `traffic_light_position` does nothing here: with its `unstable` feature the page is a
//! child of the window's view, and wry moves the lights only for a page that is that view. The same
//! setting in the window's config reaches tao, which moves them in full screen too, where AppKit
//! keeps them in a window of its own.

use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSWindow, NSWindowButton, NSWindowOrderingMode, NSWindowStyleMask};
use objc2_foundation::NSPoint;

/// From the window's left edge to the first light.
const LEFT: f64 = 14.0;
/// From the window's top edge to the middle of the lights, in a top bar of 49 points.
const MIDDLE: f64 = 24.0;

define_class!(
    /// Lies behind the page and draws nothing. AppKit asks it to draw after laying out a window that
    /// is new, was resized or changed its theme, which is when the lights are back in AppKit's place.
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
    }
);

/// Keeps the lights of a new window in place for as long as it lives.
pub fn keep(window: &NSWindow) {
    let Some(content) = window.contentView() else { return };
    let keeper = Keeper::alloc(window.mtm()).set_ivars(());
    let keeper: Retained<Keeper> = unsafe { msg_send![super(keeper), initWithFrame: content.bounds()] };
    keeper.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    content.addSubview_positioned_relativeTo(&keeper, NSWindowOrderingMode::Below, None);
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
    let step = second.origin.x - first.origin.x;
    for (light, x) in [(close, LEFT), (minimize, LEFT + step), (zoom, LEFT + 2.0 * step)] {
        light.setFrameOrigin(NSPoint::new(x, first.size.height / 2.0));
    }
}
