use std::sync::{Arc, Mutex};

use tauri::{LogicalPosition, LogicalSize, Url};

use crate::always_on_top::Mode;

pub struct FramePermit(pub Arc<Mutex<Option<Url>>>);

pub fn app_document(url: &Url) -> bool {
    matches!(url.scheme(), "tauri" | "asset" | "ipc" | "blob" | "data" | "about")
        || matches!(url.host_str(), Some("tauri.localhost" | "ipc.localhost"))
}

fn loopback_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}

fn same_frame(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
        && a.path() == b.path()
        && a.query() == b.query()
}

pub fn main_window_allows(url: &Url, permit: &mut Option<Url>) -> bool {
    if app_document(url) {
        return true;
    }
    if let Some(allowed) = permit.clone() {
        if loopback_http(&allowed) && loopback_http(url) && same_frame(&allowed, url) {
            *permit = None;
            return true;
        }
    }
    false
}

pub fn open_in_panel(window: tauri::WebviewWindow, url: &Url) {
    let text = url.as_str().to_string();
    std::thread::spawn(move || {
        // Evaluating inside the navigation callback does not run. Leave that callback first.
        std::thread::sleep(std::time::Duration::from_millis(40));
        let quoted = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into());
        let script = format!(
            "(function(){{var u={quoted};if(typeof openLink==='function'&&/^https?:/i.test(u))openLink(u);else if(window.__TAURI__&&window.__TAURI__.core)window.__TAURI__.core.invoke('open_url',{{url:u}});}})()"
        );
        let _ = window.eval(script);
    });
}

/// Where a window sits on the screen, and the size of its page.
pub struct Spot {
    position: LogicalPosition<f64>,
    size: LogicalSize<f64>,
}

impl Spot {
    /// None for a window in full screen, whose place and size are the screen's.
    pub fn of(window: &tauri::Window) -> Option<Spot> {
        if window.is_fullscreen().ok()? {
            return None;
        }
        let scale = window.scale_factor().ok()?;
        Some(Spot { position: window.outer_position().ok()?.to_logical(scale), size: window.inner_size().ok()?.to_logical(scale) })
    }
}

/// Centres the traffic lights in the page's 49 point top bar.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS: LogicalPosition<f64> = LogicalPosition { x: 14.0, y: 24.0 };

/// Makes the main window, at `spot` or where the config puts it. The config describes the panel.
pub fn install_main_window(app: &tauri::AppHandle, frames: Arc<Mutex<Option<Url>>>, mode: Mode, spot: Option<Spot>) -> tauri::Result<tauri::WebviewWindow> {
    let config = app.config().app.windows.iter().find(|window| window.label == "main").cloned().expect("main window");
    let nav_frames = frames.clone();
    let slot = Arc::new(Mutex::new(None));
    let nav_slot = slot.clone();
    let popup_slot = slot.clone();
    let mut builder = tauri::WebviewWindowBuilder::from_config(app, &config)?
        .initialization_script(format!("window.__PINNED_WINDOW = \"{}\";", mode.name()));
    if mode == Mode::App {
        builder = builder.decorations(true).closable(true).always_on_top(false).visible_on_all_workspaces(false).skip_taskbar(false);
        #[cfg(target_os = "macos")]
        {
            builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true).traffic_light_position(TRAFFIC_LIGHTS);
        }
    }
    if let Some(Spot { position, size }) = spot {
        builder = builder
            .position(position.x, position.y)
            .inner_size(size.width, size.height)
            .initialization_script("window.__PINNED_PLACED = true;");
    }
    let built = builder
        .on_navigation(move |url| {
            let mut permit = nav_frames.lock().unwrap();
            if main_window_allows(url, &mut permit) {
                return true;
            }
            drop(permit);
            if let Some(window) = nav_slot.lock().unwrap().clone() {
                open_in_panel(window, url);
            }
            false
        })
        .on_new_window(move |url, _| {
            if !app_document(&url) {
                if let Some(window) = popup_slot.lock().unwrap().clone() {
                    open_in_panel(window, &url);
                }
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .build()?;
    #[cfg(target_os = "macos")]
    paint_scrolling_boxes_with_the_page(&built);
    *slot.lock().unwrap() = Some(built.clone());
    Ok(built)
}

/// WebKit gives every box that scrolls a layer of its own, and a layer under 2048 points a side
/// gets one surface of its whole size, twice over for the frame being drawn. The thread view's is
/// the window's width by the thread's height, 20 to 35 MB each, and the ones of threads shown
/// before stay allocated. With the feature off, a box that scrolls is painted with the page, in
/// the tiles the window already has. An older WebKit that lacks these calls keeps its layers.
#[cfg(target_os = "macos")]
fn paint_scrolling_boxes_with_the_page(window: &tauri::WebviewWindow) {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSArray, NSString};
    let _ = window.with_webview(|webview| unsafe {
        let view = &*(webview.inner() as *const AnyObject);
        let Some(class) = AnyClass::get(c"WKPreferences") else { return };
        let configuration: Retained<AnyObject> = msg_send![view, configuration];
        let preferences: Retained<AnyObject> = msg_send![&*configuration, preferences];
        let settable: bool = msg_send![&*preferences, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if class.class_method(sel!(_features)).is_none() || !settable {
            return;
        }
        let features: Retained<NSArray<AnyObject>> = msg_send![class, _features];
        for feature in features.iter() {
            let key: Retained<NSString> = msg_send![&*feature, key];
            if key.to_string() == "AsyncOverflowScrollingEnabled" {
                let () = msg_send![&*preferences, _setEnabled: false, forFeature: &*feature];
            }
        }
    });
}

#[tauri::command]
pub fn permit_frame_navigation(permit: tauri::State<'_, FramePermit>, url: String) -> Result<(), String> {
    let parsed = Url::parse(&url).map_err(|e| e.to_string())?;
    if !loopback_http(&parsed) {
        return Err("not a loopback page".into());
    }
    *permit.0.lock().unwrap() = Some(parsed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn the_app_origin_stays_in_the_main_window() {
        let mut permit = None;
        assert!(main_window_allows(&url("tauri://localhost/"), &mut permit));
        assert!(main_window_allows(&url("tauri://localhost/index.html"), &mut permit));
        assert!(main_window_allows(&url("http://tauri.localhost/"), &mut permit));
        assert!(main_window_allows(&url("https://tauri.localhost/assets/index.html"), &mut permit));
        assert!(main_window_allows(&url("ipc://localhost/"), &mut permit));
        assert!(main_window_allows(&url("blob:tauri://localhost/uuid"), &mut permit));
        assert!(main_window_allows(&url("data:text/plain,hi"), &mut permit));
    }

    #[test]
    fn an_external_page_cannot_replace_the_main_window() {
        let mut permit = None;
        assert!(!main_window_allows(&url("https://example.com/notes"), &mut permit));
        assert!(!main_window_allows(&url("http://127.0.0.1:8874/nav?s=bare-body"), &mut permit));
        assert!(!main_window_allows(&url("http://localhost:3000/"), &mut permit));
    }

    #[test]
    fn a_loopback_frame_is_allowed_once() {
        let mut permit = Some(url("http://127.0.0.1:9/files/a"));
        assert!(!main_window_allows(&url("https://example.com/notes"), &mut permit));
        assert!(permit.is_some());
        assert!(main_window_allows(&url("http://127.0.0.1:9/files/a"), &mut permit));
        assert!(permit.is_none());
        assert!(!main_window_allows(&url("http://127.0.0.1:9/files/a"), &mut permit));
    }
}
