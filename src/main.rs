#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod always_on_top;
mod awake;
mod background;
mod browser;
mod commands;
mod dictation;
mod fn_key;
mod fonts;
#[cfg(target_os = "macos")]
mod menu;
mod navigation;
mod perf;
mod ram;
#[cfg(target_os = "macos")]
mod traffic_lights;

use always_on_top::{AlwaysOnTop, Mode};
use background::{Background, Fate, Moment};
use navigation::Spot;
use pinned_core::machine::{AppWindow, Launch, Machine, SelfUpdate};
use pinned_core::wire::{Call, MachineEvent, TabId, UpdateStatus};
use pinned_core::taste::{TasteField, TastePatch, TasteScope, Tastes};
use pinned_core::{agent, connectors, reminders, uploads};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, WebviewWindow, Window};
use tauri_plugin_updater::{Update, UpdaterExt};

const OPACITIES: [u8; 6] = [100, 90, 80, 60, 40, 20];
const DEFAULT_OPACITY: u8 = 94;
const LOCAL: &str = "local";

/// The pill's starting size, and the smallest it can be resized to.
const PILL: LogicalSize<f64> = LogicalSize { width: 210.0, height: 40.0 };
const EXPANDED_MIN: LogicalSize<f64> = LogicalSize { width: 150.0, height: 40.0 };

struct Panel {
    expanded: Mutex<LogicalSize<f64>>,
    pill: Mutex<LogicalSize<f64>>,
    /// Where the pill sat when it was last expanded, so shrinking again puts it back there.
    pill_pos: Mutex<Option<tauri::PhysicalPosition<i32>>>,
    update: Mutex<Option<Update>>,
    opacity: AtomicU8,
    /// How the main window was born, or the last one while the app runs without.
    mode: Mutex<Mode>,
    retired: Mutex<background::Retired<Replacement>>,
    /// Opening the app again calls off the close that waits here.
    #[cfg(target_os = "macos")]
    full_screen: Mutex<background::FullScreen>,
}

/// Where the new window opens; None is where a first launch puts it.
struct Replacement(Option<Spot>);

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum View {
    Expanded,
    Pill,
}

/// Gives the app the window `moment` asks for, on the main thread, where AppKit makes and closes windows.
fn settle(app: &AppHandle, moment: Moment) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || match fate(&handle, moment) {
        Fate::Shown => {
            if let Err(e) = open_main(&handle) {
                eprintln!("pinned: could not open the window: {e}");
            }
        }
        Fate::Hidden => hide_main(&handle),
        Fate::Gone => {
            handle.state::<Panel>().retired.lock().unwrap().call_off();
            retire_main(&handle, None);
        }
        Fate::LeavesFullScreen => leave_full_screen(&handle),
    });
}

/// Runs `task` on the main thread after the event being handled there. Asked from the main thread
/// itself, `run_on_main_thread` runs it at once.
fn after_this_event(app: &AppHandle, task: fn(&AppHandle)) {
    let app = app.clone();
    std::thread::spawn(move || {
        let main = app.clone();
        let _ = app.run_on_main_thread(move || task(&main));
    });
}

fn fate(app: &AppHandle, moment: Moment) -> Fate {
    let mode = *app.state::<Panel>().mode.lock().unwrap();
    let on = app.state::<Arc<Machine>>().background().unwrap_or(false);
    background::fate(moment, mode, on, app.state::<account::Account>().is_signed_in())
}

/// Closes the main window as its close button does. Every lookup here asks for the window and not
/// the webview window, which tauri says is gone while a browser page is open in it.
fn close_main(app: &AppHandle) {
    if app.get_window("main").is_some() {
        settle(app, Moment::Closed { full_screen: fills_screen(app) });
    }
}

/// Puts the main window out of sight and keeps its page, so the same screen comes back.
fn hide_main(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    app.state::<Arc<dictation::Dictation>>().end();
    let _ = window.hide();
}

/// Brings the main window back, making it again when the app runs without one: unminimize, show,
/// and focus. The tray icon, the Dock icon and Cmd-Tab all land here, so a window buried under
/// other apps is never lost.
fn open_main(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    app.state::<Panel>().full_screen.lock().unwrap().call_off();
    if app.state::<Panel>().retired.lock().unwrap().waits(Replacement(None)) {
        return Ok(());
    }
    if let Some(window) = app.get_window("main") {
        let _ = window.unminimize();
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::{GtkWindowExt, WidgetExt};
            // tao's show() ends in show_all(), which also shows the browser pages browser_hide hid, and
            // its set_focus() is dropped while the window is still hidden.
            if let Ok(gtk_window) = window.gtk_window() {
                gtk_window.show();
                gtk_window.present_with_time(0);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = window.show();
            let _ = window.set_focus();
        }
        return Ok(());
    }
    make_main(app, None)
}

/// Makes the main window the way Always on top asks for now.
fn make_main(app: &AppHandle, spot: Option<Spot>) -> tauri::Result<()> {
    let mode = app.state::<AlwaysOnTop>().mode();
    *app.state::<Panel>().mode.lock().unwrap() = mode;
    // Before the window, which AppKit lets into full screen only in an app the Dock shows.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(match mode {
        Mode::App => tauri::ActivationPolicy::Regular,
        Mode::Panel => tauri::ActivationPolicy::Accessory,
    })?;
    let window = navigation::install_main_window(app, app.state::<navigation::FramePermit>().0.clone(), mode, spot)?;
    window.set_min_size(Some(EXPANDED_MIN))?;
    browser::watch_keys(app);
    match mode {
        Mode::App => {
            #[cfg(target_os = "macos")]
            {
                watch_full_screen(app);
                if let Some(main) = main_ns_window(app) {
                    traffic_lights::keep(&main);
                }
            }
            // The panel it may replace took the keyboard without making the app the active one.
            window.set_focus()?;
        }
        Mode::Panel => {
            #[cfg(target_os = "macos")]
            pin_above_fullscreen(&window)?;
        }
    }
    Ok(())
}

/// Whether the main window is the panel, which floats over every other window.
fn floats(app: &AppHandle) -> bool {
    *app.state::<Panel>().mode.lock().unwrap() == Mode::Panel
}

/// Retires a main window that was not born the way Always on top asks for now, for another to take
/// its place.
fn replace_main(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    if *app.state::<Panel>().mode.lock().unwrap() == app.state::<AlwaysOnTop>().mode() {
        return;
    }
    retire_main(app, Some(Replacement(Spot::of(&window))));
}

/// Makes the window that waited for the retired one to be gone, if any.
fn follow_main(app: &AppHandle) {
    let next = app.state::<Panel>().retired.lock().unwrap().gone();
    if let Some(Replacement(spot)) = next {
        if let Err(e) = make_main(app, spot) {
            eprintln!("pinned: could not replace the window: {e}");
        }
    }
}

/// Destroys the main window and everything that lives only for it, so its webview's memory goes:
/// the dictation mic, the tabs' output and transcript watches sent to it, and the browser pages.
/// `run` hears when it is gone, and `next` follows it.
fn retire_main(app: &AppHandle, next: Option<Replacement>) {
    let Some(window) = app.get_window("main") else { return };
    if !app.state::<Panel>().retired.lock().unwrap().retire(next) {
        return;
    }
    app.state::<Arc<dictation::Dictation>>().end();
    let machine = app.state::<Arc<Machine>>();
    for tab in machine.tabs() {
        machine.detach(&tab.id, LOCAL);
    }
    let _ = machine.call(Call::WatchThreads { tabs: vec![] });
    browser::close_all(app);
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        app.state::<Panel>().full_screen.lock().unwrap().call_off();
        // Back to the window class tao made, which tao then closes and releases as its own.
        if let Ok(panel) = app.get_webview_panel("main") {
            panel.to_window();
        }
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
    let _ = window.destroy();
}

/// The machine's way to the window, for the web app's Settings › Machines and this app's own.
struct DesktopWindow {
    app: AppHandle,
}

impl AppWindow for DesktopWindow {
    fn background(&self) -> bool {
        self.app.state::<Background>().is_on()
    }

    fn set_background(&self, on: bool) -> Result<(), String> {
        if on && !self.app.state::<account::Account>().is_signed_in() {
            return Err(background::NEEDS_HUB.into());
        }
        self.app.state::<Background>().save(on)?;
        settle(&self.app, Moment::Settle);
        Ok(())
    }
}

/// None where the app can't run without its window, so its settings show no switch.
#[tauri::command]
fn get_background(machine: State<Arc<Machine>>) -> Option<bool> {
    machine.background()
}

#[tauri::command]
fn get_always_on_top(setting: State<AlwaysOnTop>) -> always_on_top::Choice {
    setting.choice()
}

/// Saves the choice, then replaces a window that was not born that way. The page that asks goes
/// with its window, so it may never read the answer.
#[tauri::command]
fn set_always_on_top(app: AppHandle, on: bool) -> Result<(), String> {
    app.state::<AlwaysOnTop>().save(on)?;
    replace_main(&app);
    Ok(())
}

/// Sync commands run one at a time on the main thread, which keeps keystrokes in order.
#[tauri::command]
fn machine_call(machine: State<Arc<Machine>>, call: Call) -> Result<serde_json::Value, String> {
    let label = perf::call_label(&call);
    let start = std::time::Instant::now();
    let result = finish_local(&machine, call);
    perf::record_call(perf::Lane::Sync, label, start.elapsed().as_millis() as u64, result.is_ok());
    result
}

#[tauri::command]
async fn machine_call_slow(machine: State<'_, Arc<Machine>>, call: Call) -> Result<serde_json::Value, String> {
    let machine = machine.inner().clone();
    let label = perf::call_label(&call);
    let start = std::time::Instant::now();
    let result = tauri::async_runtime::spawn_blocking(move || finish_local(&machine, call)).await.map_err(|e| e.to_string())?;
    perf::record_call(perf::Lane::Slow, label, start.elapsed().as_millis() as u64, result.is_ok());
    result
}

fn finish_local(machine: &Machine, call: Call) -> Result<serde_json::Value, String> {
    let (result, armed) = machine.finish_for_restart(call);
    if armed {
        machine.restart_now();
    }
    result
}

/// A dropped file's bytes, for a tab on another machine, which can't read this Mac's paths.
#[tauri::command]
async fn read_dropped(path: String) -> Result<tauri::ipc::Response, String> {
    let read = |e: std::io::Error| format!("could not read {path}: {e}");
    if std::fs::metadata(&path).map_err(read)?.len() > uploads::LIMIT as u64 {
        return Err(uploads::too_big(&path));
    }
    std::fs::read(&path).map(tauri::ipc::Response::new).map_err(read)
}

#[tauri::command]
fn attach_tab(machine: State<Arc<Machine>>, tab: String, output: Channel<InvokeResponseBody>) -> Result<(), String> {
    let sink = move |bytes: &[u8]| drop(output.send(InvokeResponseBody::Raw(bytes.to_vec())));
    machine.attach(&tab, LOCAL.into(), Box::new(sink))
}

#[tauri::command]
fn detach_tab(machine: State<Arc<Machine>>, tab: String) {
    machine.detach(&tab, LOCAL);
}

#[tauri::command]
fn restore_tabs(machine: State<Arc<Machine>>) -> Vec<TabId> {
    machine.restore_working()
}

#[tauri::command]
fn set_view(window: Window, panel: State<Panel>, view: View) -> Result<(), String> {
    // Only the panel shrinks to a pill and grows back; a normal window keeps the size the user gave it.
    if !floats(window.app_handle()) {
        return Ok(());
    }
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let current = window.inner_size().map_err(|e| e.to_string())?.to_logical(scale);
    let (leaving, entering, min) = match view {
        View::Pill => (&panel.expanded, &panel.pill, PILL),
        View::Expanded => (&panel.pill, &panel.expanded, EXPANDED_MIN),
    };
    *leaving.lock().unwrap() = current;
    if matches!(view, View::Expanded) {
        *panel.pill_pos.lock().unwrap() = window.outer_position().ok();
    }
    let size = *entering.lock().unwrap();
    window.set_min_size(Some(min)).map_err(|e| e.to_string())?;
    window.set_size(size).map_err(|e| e.to_string())?;
    match view {
        View::Expanded => {}
        View::Pill => {
            if let Some(pos) = *panel.pill_pos.lock().unwrap() {
                window.set_position(pos).map_err(|e| e.to_string())?;
            }
        }
    }
    keep_on_screen(&window, size, scale).map_err(|e| e.to_string())?;
    Ok(())
}

/// Moves the window so a `size`-sized frame at its position fits inside the monitor's work area.
fn keep_on_screen(window: &Window, size: LogicalSize<f64>, scale: f64) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else { return Ok(()) };
    let area = monitor.work_area();
    let size = size.to_physical::<i32>(scale);
    let pos = window.outer_position()?;
    let fit = |pos: i32, len: i32, start: i32, avail: u32| {
        pos.min(start + avail as i32 - len).max(start)
    };
    let x = fit(pos.x, size.width, area.position.x, area.size.width);
    let y = fit(pos.y, size.height, area.position.y, area.size.height);
    if (x, y) != (pos.x, pos.y) {
        window.set_position(tauri::PhysicalPosition::new(x, y))?;
    }
    Ok(())
}

/// A nonactivating panel never becomes key on its own, so keystrokes would go to the app
/// underneath. Called on every click and on start so the terminal receives typing.
#[tauri::command]
fn focus_panel(app: AppHandle, window: Window) {
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        if let Ok(panel) = app.get_webview_panel(window.label()) {
            panel.make_key_window();
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, window);
}

/// Ends the tab's session. Signed out, the app exits with the last tab; signed in, it stays up
/// so other devices can still open sessions on this Mac.
#[tauri::command]
fn close_tab(app: AppHandle, machine: State<Arc<Machine>>, account: State<account::Account>, tab: String) {
    if machine.close_tab(&tab) && !account.is_signed_in() {
        quit(&app);
    }
}

/// ⌘W that the page had no use for.
#[tauri::command]
fn close_window(app: AppHandle) {
    close_main(&app);
}

/// Settings › General's Quit, for a Linux desktop that may have no tray to quit from.
#[tauri::command]
fn quit_app(app: AppHandle) {
    quit(&app);
}

/// Ends the sessions, keeping them saved for the next launch, and the app.
fn quit(app: &AppHandle) {
    app.state::<Arc<Machine>>().quit();
    app.exit(0);
}

#[tauri::command]
fn get_opacity(panel: State<Panel>) -> u8 {
    panel.opacity.load(Ordering::Relaxed)
}

#[tauri::command]
fn get_usage(machine: State<Arc<Machine>>) -> std::collections::BTreeMap<String, agent::Usage> {
    machine.usage()
}

/// The tastes of a signed-out app, as `HubCall::GetTastes` answers a signed-in one.
#[tauri::command]
fn get_tastes(machine: State<Arc<Machine>>) -> Tastes {
    machine.local_tastes()
}

/// What the app, its webview helpers, and each thread's and terminal's processes hold now, for the
/// Memory settings page. Read only when the page asks.
#[tauri::command]
async fn memory_report(machine: State<'_, Arc<Machine>>) -> Result<ram::Report, String> {
    let machine = machine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ram::read(&machine)).await.map_err(|e| e.to_string())?
}

/// Backend IPC timings and persisted local lag incidents, read on demand by Settings -> Performance.
#[tauri::command]
async fn perf_backend_report(app: AppHandle) -> Result<perf::BackendReport, String> {
    let dir = app.path().app_config_dir().ok();
    tauri::async_runtime::spawn_blocking(move || perf::read_report(dir.as_deref())).await.map_err(|e| e.to_string())
}

/// Appends one scrubbed frontend lag incident to the rotated local diagnostics log.
#[tauri::command]
async fn perf_record_incident(app: AppHandle, incident: serde_json::Value) -> Result<(), String> {
    let Some(path) = perf::log_path(app.path().app_config_dir().ok().as_deref()) else {
        return Ok(());
    };
    tauri::async_runtime::spawn_blocking(move || perf::append_incident(&path, &incident)).await.map_err(|e| e.to_string())?
}

/// Clears backend IPC counters and optionally removes the persisted local incident log.
#[tauri::command]
async fn perf_reset(app: AppHandle, clear_log: bool) -> Result<(), String> {
    perf::reset_memory();
    if clear_log {
        if let Some(path) = perf::log_path(app.path().app_config_dir().ok().as_deref()) {
            tauri::async_runtime::spawn_blocking(move || perf::clear_log(&path)).await.map_err(|e| e.to_string())??;
        }
    }
    Ok(())
}

/// A signed-out app's delegation totals, from this machine's tasks, as `HubCall::DelegationStats`
/// answers a signed-in one.
#[tauri::command]
fn delegation_stats(machine: State<Arc<Machine>>, days: u32) -> Result<pinned_core::delegate::DelegationStats, String> {
    let days = pinned_core::delegate::stats_days(Some(u64::from(days)))?;
    Ok(machine.local_delegation_stats(days))
}

#[tauri::command]
fn set_taste(machine: State<Arc<Machine>>, scope: TasteScope, patch: TastePatch) -> Result<Tastes, String> {
    machine.set_local_taste(&scope, patch)
}

#[tauri::command]
fn reset_taste_field(machine: State<Arc<Machine>>, scope: TasteScope, field: TasteField) -> Result<Tastes, String> {
    machine.reset_local_taste_field(&scope, field)
}

fn opacity_file(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|c| c.join("opacity"))
}

fn saved_opacity(config_dir: Option<PathBuf>) -> u8 {
    config_dir
        .and_then(|c| std::fs::read_to_string(c.join("opacity")).ok())
        .and_then(|t| t.trim().parse::<u8>().ok())
        .filter(|p| (1..=100).contains(p))
        .unwrap_or(DEFAULT_OPACITY)
}

async fn find_update(app: &AppHandle) -> Result<Option<Update>, String> {
    app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())
}

async fn download_pending(panel: &Panel) -> Result<(), String> {
    let Some(update) = panel.update.lock().unwrap().take() else {
        return Err("no update pending".into());
    };
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn check_update(app: AppHandle, panel: State<'_, Panel>) -> Result<Option<String>, String> {
    let update = find_update(&app).await?;
    let version = update.as_ref().map(|u| u.version.clone());
    *panel.update.lock().unwrap() = update;
    Ok(version)
}

#[tauri::command]
async fn install_update(machine: State<'_, Arc<Machine>>) -> Result<serde_json::Value, String> {
    let machine = machine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || finish_local(&machine, Call::UpdateSelf)).await.map_err(|e| e.to_string())?
}

struct DesktopUpdate {
    app: AppHandle,
}

impl SelfUpdate for DesktopUpdate {
    fn install(&self, machine: &Machine) -> UpdateStatus {
        let status = UpdateStatus::Updating { to: String::new() };
        machine.report(status.clone());
        machine.keep_updating();
        let app = self.app.clone();
        let machine = machine.arc();
        tauri::async_runtime::spawn(async move {
            let status = desktop_install(&app, &machine).await;
            machine.restart_if_replacing(&status);
        });
        status
    }
}

async fn desktop_install(app: &AppHandle, machine: &Machine) -> UpdateStatus {
    let found = match find_update(app).await {
        Ok(update) => update,
        Err(reason) => return failed(machine, "", reason),
    };
    let to = found.as_ref().map(|update| update.version.clone());
    *app.state::<Panel>().update.lock().unwrap() = found;
    let Some(to) = to else {
        let status = UpdateStatus::UpToDate { version: env!("CARGO_PKG_VERSION").into() };
        machine.report(status.clone());
        return status;
    };
    machine.report(UpdateStatus::Updating { to: to.clone() });
    if let Err(reason) = download_pending(&app.state::<Panel>()).await {
        return failed(machine, &to, reason);
    }
    let (quitting, app) = (machine.arc(), app.clone());
    machine.schedule_restart(Box::new(move || {
        quitting.quit();
        app.restart();
    }));
    let status = UpdateStatus::Restarting { to };
    machine.report(status.clone());
    status
}

fn failed(machine: &Machine, to: &str, reason: String) -> UpdateStatus {
    let status = UpdateStatus::Failed { to: to.into(), reason };
    machine.report(status.clone());
    status
}

fn watch_reminders(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        for reminder in app.state::<reminders::Reminders>().take_due(now) {
            notify(&app, &reminder.message);
        }
    });
}

#[cfg(target_os = "macos")]
fn notify(_app: &AppHandle, message: &str) {
    let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("display notification \"{escaped}\" with title \"Reminder\" sound name \"Glass\"");
    let _ = pinned_core::process::command("osascript").args(["-e", &script]).status();
}

#[cfg(not(target_os = "macos"))]
fn notify(app: &AppHandle, message: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title("Reminder").body(message).show();
}

/// Debug builds run the script `PINNED_PROBE` names in the main window once it has loaded, so a
/// probe can check what only the native window does.
#[cfg(debug_assertions)]
fn run_probe(app: &tauri::App) {
    let Some(script) = std::env::var_os("PINNED_PROBE").and_then(|path| std::fs::read_to_string(path).ok()) else { return };
    let Some(window) = app.get_webview_window("main") else { return };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        drop(window.eval(&script));
    });
}

fn add_tray(app: &tauri::App) -> tauri::Result<()> {
    let current = app.state::<Panel>().opacity.load(Ordering::Relaxed);
    let levels = OPACITIES
        .iter()
        .map(|&p| CheckMenuItem::with_id(app, format!("opacity-{p}"), format!("{p}%"), true, p == current, None::<&str>))
        .collect::<tauri::Result<Vec<_>>>()?;
    let level_refs: Vec<&dyn tauri::menu::IsMenuItem<_>> = levels.iter().map(|i| i as _).collect();
    let opacity = Submenu::with_items(app, "Opacity", true, &level_refs)?;
    let quit = MenuItem::with_id(app, "quit", "Quit pinned", true, None::<&str>)?;
    // Linux tray icons only open their menu and never report a click, so the menu carries what
    // the click does elsewhere.
    #[cfg(not(target_os = "macos"))]
    let show = MenuItem::with_id(app, "show", "Show pinned", true, None::<&str>)?;
    #[cfg(not(target_os = "macos"))]
    let items: [&dyn tauri::menu::IsMenuItem<_>; 3] = [&show, &opacity, &quit];
    #[cfg(target_os = "macos")]
    let items: [&dyn tauri::menu::IsMenuItem<_>; 2] = [&opacity, &quit];
    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&Menu::with_items(app, &items)?)
        .on_tray_icon_event(|tray, event| {
            if matches!(event, tauri::tray::TrayIconEvent::Click { button: tauri::tray::MouseButton::Left, .. }) {
                settle(tray.app_handle(), Moment::Reopen);
            }
        })
        .on_menu_event(move |app, e| {
            if e.id() == "show" {
                settle(app, Moment::Reopen);
                return;
            }
            let Some(percent) = e.id().as_ref().strip_prefix("opacity-").and_then(|p| p.parse::<u8>().ok()) else {
                return;
            };
            for item in &levels {
                let _ = item.set_checked(item.id() == e.id());
            }
            app.state::<Panel>().opacity.store(percent, Ordering::Relaxed);
            if let Some(file) = opacity_file(app) {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(file, percent.to_string());
            }
            let _ = app.emit("opacity", percent);
        })
        .build(app)?;
    Ok(())
}

/// Without a tray the app still runs: Linux loads the tray library when the first icon is made,
/// and panics when the system has none (no libayatana-appindicator3).
fn add_tray_or_go_without(app: &tauri::App) -> tauri::Result<()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| add_tray(app))) {
        Ok(added) => added,
        Err(_) => {
            eprintln!("pinned: no tray icon on this system; reopen the window by launching pinned again");
            Ok(())
        }
    }
}

fn main() {
    ram::started();
    perf::started();
    // GTK's native Wayland backend can't keep a window above others, on every workspace, or where
    // the app puts it, all of which the panel needs. XWayland can, so run there unless the user
    // chose a backend. This must happen before GTK starts. The programs pinned starts don't get it.
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() {
        pinned_core::process::set_own_env("GDK_BACKEND", "x11");
    }
    // The updater, the Linear client and the statusline's OpenCode Go usage share reqwest's
    // rustls, which ships without a crypto provider. The statusline runs as a subcommand below.
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Some(code) = pinned_core::cli::dispatch(&std::env::args().skip(1).collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    let exe = std::env::current_exe().expect("could not find pinned's own binary");
    // A second launch hands over to the running app, which shows its window, instead of starting
    // a second process that would take over the same sessions and hub link. It must come first.
    #[cfg(any(target_os = "linux", windows))]
    let builder = tauri::Builder::default().plugin(tauri_plugin_single_instance::init(|app, _, _| settle(app, Moment::Reopen)));
    #[cfg(not(any(target_os = "linux", windows)))]
    let builder = tauri::Builder::default();
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_nspanel::init()).menu(menu::bar);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_notification::init());
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut app = builder
        // Every menu reports here, so the tray's Quit and the menu bar's are the same item.
        .on_menu_event(|app, e| {
            if e.id() == "quit" {
                quit(app);
            }
        })
        .invoke_handler(tauri::generate_handler![
            machine_call,
            machine_call_slow,
            read_dropped,
            attach_tab,
            detach_tab,
            restore_tabs,
            set_view,
            focus_panel,
            close_tab,
            close_window,
            quit_app,
            get_always_on_top,
            set_always_on_top,
            awake::get_keep_awake,
            awake::set_keep_awake,
            get_background,
            fonts::font_families,
            check_update,
            install_update,
            get_opacity,
            get_usage,
            get_tastes,
            delegation_stats,
            memory_report,
            perf_backend_report,
            perf_record_incident,
            perf_reset,
            set_taste,
            reset_taste_field,
            commands::local_call,
            commands::open_linear_keys,
            commands::open_github_tokens,
            commands::open_url,
            commands::pick_folder,
            account::account,
            account::account_copy,
            account::sign_in,
            account::change_password,
            account::dictation_feedback,
            account::sign_out,
            browser::browser_show,
            browser::browser_place,
            browser::browser_hide,
            browser::browser_close,
            browser::browser_state,
            browser::browser_do,
            browser::browser_eval,
            browser::browser_snapshot,
            browser::browser_window,
            browser::save_capture,
            browser::reveal_file,
            browser::browser_debug_key,
            dictation::dictation_start,
            dictation::dictation_stop,
            dictation::dictation_status,
            dictation::dictation_permissions,
            dictation::open_privacy_settings,
            navigation::permit_frame_navigation
        ])
        .setup(move |app| {
            app.manage(navigation::FramePermit(Arc::new(Mutex::new(None))));
            let config = app.path().app_config_dir().ok();
            let from_arg = std::env::args().nth(1).and_then(|d| dunce::canonicalize(d).ok()).filter(|p| p.is_dir());
            let handle = app.handle().clone();
            let updater = handle.clone();
            // Launch::prepare waits for setup: it creates a temporary folder that a second launch,
            // ended by the single-instance plugin before this runs, would otherwise leave behind.
            let launch = Launch::prepare(&exe).expect("could not prepare claude launch");
            let machine = Machine::new(launch, config.clone(), from_arg, move |event: MachineEvent| drop(handle.emit("machine", event)));
            machine.set_installer(Arc::new(DesktopUpdate { app: updater }));
            // Run in the background is not offered on Windows, where the app has not been tried
            // without its window.
            if cfg!(any(target_os = "macos", target_os = "linux")) {
                machine.set_window(Arc::new(DesktopWindow { app: app.handle().clone() }));
            }
            app.manage(machine.clone());
            app.manage(Panel {
                expanded: Mutex::new(LogicalSize::new(760.0, 460.0)),
                pill: Mutex::new(PILL),
                pill_pos: Mutex::new(None),
                update: Mutex::new(None),
                opacity: AtomicU8::new(saved_opacity(config.clone())),
                mode: Mutex::new(app.state::<AlwaysOnTop>().mode()),
                retired: Mutex::default(),
                #[cfg(target_os = "macos")]
                full_screen: Mutex::default(),
            });
            app.manage(awake::Awake::load(config.clone()));
            app.manage(reminders::Reminders::load(config));
            watch_reminders(app.handle().clone());
            let storage = connectors::FileStorage::new(app.path().app_config_dir()?);
            app.manage(Arc::new(connectors::Connectors::new(storage, exe.display().to_string())));
            app.manage(account::Account::start(app.handle(), app.path().app_config_dir()?, machine.clone(), exe.display().to_string()));
            app.manage(std::sync::Arc::new(dictation::Dictation::new(app.handle().clone())));
            fn_key::watch(app.handle());
            #[cfg(target_os = "macos")]
            watch_app_hide(app.handle());
            add_tray_or_go_without(app)?;
            let handle = app.handle().clone();
            machine.listen(move |message| match message {
                agent::Message::Remind { message, when } => handle.state::<reminders::Reminders>().add(message, &when),
                agent::Message::ListReminders => Ok(handle.state::<reminders::Reminders>().list()),
                agent::Message::CancelReminder { id } => handle.state::<reminders::Reminders>().cancel(id),
                agent::Message::Agent(_)
                | agent::Message::Usage { .. }
                | agent::Message::Delegate { .. }
                | agent::Message::TaskStatus { .. }
                | agent::Message::TaskCancel { .. }
                | agent::Message::Capabilities { .. }
                | agent::Message::Project { .. } => Err("the machine answers this itself".into()),
                callback => match handle.state::<account::Account>().forward(callback) {
                    Ok(answer) => answer,
                    Err(message) => match pinned_core::local_hub::signed_out(handle.state::<Arc<connectors::Connectors>>().inner(), message) {
                        pinned_core::local_hub::SignedOut::Done(answer) => answer,
                        pinned_core::local_hub::SignedOut::Stage { connector, subject, stage } => tauri::async_runtime::block_on(
                            handle.state::<Arc<connectors::Connectors>>().stage(&connector, &subject, stage),
                        ),
                        pinned_core::local_hub::SignedOut::SlackReply { connector, channel, thread, text } => tauri::async_runtime::block_on(
                            handle.state::<Arc<connectors::Connectors>>().slack_reply(&connector, &channel, &thread, &text),
                        ),
                        pinned_core::local_hub::SignedOut::LinearCreate { connector, channel, thread, title, description, assignee, subject } => {
                            tauri::async_runtime::block_on(handle.state::<Arc<connectors::Connectors>>().linear_create(
                                &connector, &channel, &thread, subject.as_deref(), &title, &description, &assignee,
                            ))
                        }
                        pinned_core::local_hub::SignedOut::LinearTake { connector, channel, thread, issue } => tauri::async_runtime::block_on(
                            handle.state::<Arc<connectors::Connectors>>().linear_take(&connector, &channel, &thread, &issue),
                        ),
                    },
                },
            })?;
            if fate(app.handle(), Moment::Settle) == Fate::Shown {
                open_main(app.handle())?;
            } else {
                // The window's boot reopens the sessions still going at the last quit; with no
                // window the app does it, as a node does, and the window later finds them open.
                std::thread::spawn(move || {
                    for tab in machine.restore_working() {
                        if let Err(e) = machine.start_claude(&tab, 120, 32) {
                            eprintln!("pinned: could not resume {tab}: {e}");
                        }
                    }
                });
            }
            #[cfg(debug_assertions)]
            run_probe(app);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("tauri build failed");
    let config = app.path().app_config_dir().ok();
    app.manage(AlwaysOnTop::load(config.clone()));
    app.manage(Background::load(config));
    // tao gives the app its place in the Dock as it finishes launching, before `setup` runs.
    #[cfg(target_os = "macos")]
    if app.state::<AlwaysOnTop>().mode() == Mode::Panel || app.state::<Background>().is_on() {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
    app.run(|app, event| {
        // Reopen only exists on macOS; other targets must not name it.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            settle(app, Moment::Reopen);
        }
        if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
            if label == "main" {
                api.prevent_close();
                close_main(app);
            }
        }
        if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } = &event {
            if label == "main" {
                after_this_event(app, follow_main);
            }
        }
        // No code: the last window went, which only happens when the app retires its own, to
        // run in the background or to make another. Quitting asks with a code.
        if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
            api.prevent_exit();
            return;
        }
        if let tauri::RunEvent::ExitRequested { .. } = event {
            app.state::<Panel>().retired.lock().unwrap().call_off();
            app.state::<Arc<Machine>>().quit();
        }
        if let tauri::RunEvent::Exit = event {
            let machine = app.state::<Arc<Machine>>();
            // The Dock's Quit and a logout end the app with no ExitRequested before this.
            machine.quit();
            let _ = std::fs::remove_file(&machine.launch().sock);
        }
    });
}

#[cfg(target_os = "macos")]
tauri_nspanel::tauri_panel! {
    panel!(PinnedPanel {
        config: {
            can_become_key_window: true,
            is_floating_panel: true
        }
    })
}

// An open panel, such as the one a file input shows, opens at the modal panel level, below the
// status level the panel floats at, so it would open under the panel and out of reach. One
// observer serves every window the app makes, and leaves the dialogs of a normal one alone.
#[cfg(target_os = "macos")]
fn raise_open_panels(app: &AppHandle) {
    use objc2_app_kit::{NSSavePanel, NSStatusWindowLevel, NSWindowDidBecomeKeyNotification};
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let app = app.clone();
        let raise = block2::RcBlock::new(move |note: std::ptr::NonNull<NSNotification>| {
            if !floats(&app) {
                return;
            }
            if let Some(panel) = unsafe { note.as_ref() }.object().and_then(|o| o.downcast::<NSSavePanel>().ok()) {
                panel.setLevel(NSStatusWindowLevel + 1);
            }
        });
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSWindowDidBecomeKeyNotification), None, None, &raise)
        };
        std::mem::forget(observer);
    });
}

/// Ends the dictation of a normal window when the whole app is hidden, as Cmd-H does. AppKit then
/// takes the window out of sight without `hide_main`, and fn reaches only the active app.
#[cfg(target_os = "macos")]
fn watch_app_hide(app: &AppHandle) {
    use objc2_app_kit::NSApplicationDidHideNotification;
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    let app = app.clone();
    let hidden = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
        if !floats(&app) {
            app.state::<Arc<dictation::Dictation>>().end();
        }
    });
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationDidHideNotification), None, None, &hidden)
    };
    std::mem::forget(observer);
}

/// Follows a new main window into and out of full screen. The observers are set once and serve
/// every window the app makes.
#[cfg(target_os = "macos")]
fn watch_full_screen(app: &AppHandle) {
    use background::Passage;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{ffi, sel};
    use objc2_app_kit::{
        NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification, NSWindowWillEnterFullScreenNotification,
        NSWindowWillExitFullScreenNotification,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    static ONCE: std::sync::Once = std::sync::Once::new();
    *app.state::<Panel>().full_screen.lock().unwrap() = Default::default();
    ONCE.call_once(|| unsafe {
        for (name, passage) in [
            (NSWindowWillEnterFullScreenNotification, Passage::Enters),
            (NSWindowDidEnterFullScreenNotification, Passage::IsIn),
            (NSWindowWillExitFullScreenNotification, Passage::Leaves),
            (NSWindowDidExitFullScreenNotification, Passage::IsOut),
        ] {
            let app = app.clone();
            let heard = block2::RcBlock::new(move |note: std::ptr::NonNull<NSNotification>| {
                if let Some(window) = note.as_ref().object() {
                    full_screen_passes(&app, passage, Retained::as_ptr(&window) as usize);
                }
            });
            let observer = NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(name), None, None, &heard);
            std::mem::forget(observer);
        }
        // AppKit tells a failure to the window's delegate alone, which is tao's, and tao has no
        // method for a failure to leave. AppKit looks these two up when it calls them, so the class
        // can learn them after its first window is made.
        let Some(delegate) = AnyClass::get(c"TaoWindowDelegate") else { return };
        type Failed = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
        for (name, passage) in [(sel!(windowDidFailToEnterFullScreen:), Passage::IsOut), (sel!(windowDidFailToExitFullScreen:), Passage::FailsToLeave)] {
            let tao = delegate.instance_method(name).map(|method| std::mem::transmute::<Imp, Failed>(method.implementation()));
            let app = app.clone();
            let heard = block2::RcBlock::new(move |this: *mut AnyObject, window: *mut AnyObject| {
                if let Some(tao) = tao {
                    tao(this, name, window);
                }
                full_screen_passes(&app, passage, window as usize);
            });
            let imp = ffi::imp_implementationWithBlock(block2::RcBlock::as_ptr(&heard).cast());
            ffi::class_replaceMethod(delegate as *const _ as *mut _, name, imp, c"v@:@".as_ptr());
        }
    });
}

#[cfg(target_os = "macos")]
fn full_screen_passes(app: &AppHandle, passage: background::Passage, window: usize) {
    if floats(app) {
        return;
    }
    let main = main_ns_window(app);
    let place = main.as_deref().and_then(place);
    let main = main.map(|main| objc2::rc::Retained::as_ptr(&main) as usize);
    let landing = app.state::<Panel>().full_screen.lock().unwrap().passes(passage, window, main, place);
    if landing == background::Landing::default() {
        return;
    }
    let app = app.clone();
    let land = block2::RcBlock::new(move || {
        if let Some(before) = landing.before {
            put_back(&app, before);
        }
        if landing.closes {
            after_this_event(&app, close_main);
        }
    });
    // After tao has heard the same news, and outside its events, for the reason `leave_full_screen` gives.
    unsafe { objc2_foundation::NSOperationQueue::mainQueue().addOperationWithBlock(&land) };
}

/// None while the window is on no screen.
#[cfg(target_os = "macos")]
fn place(window: &objc2_app_kit::NSWindow) -> Option<background::Place> {
    let frame = |rect: objc2_foundation::NSRect| background::Frame {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    };
    Some(background::Place { window: frame(window.frame()), screen: frame(window.screen()?.visibleFrame()) })
}

/// Gives the main window, now out of full screen, the size it had before and its traffic lights
/// their place, which AppKit changes on the way out without drawing the window again.
#[cfg(target_os = "macos")]
fn put_back(app: &AppHandle, before: background::Place) {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let Some(main) = main_ns_window(app) else { return };
    if let Some(background::Frame { x, y, width, height }) = place(&main).and_then(|now| now.correction(before)) {
        main.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)), false);
    }
    traffic_lights::place(&main);
}

#[cfg(target_os = "macos")]
fn main_ns_window(app: &AppHandle) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    let window = app.get_window("main")?.ns_window().ok()?;
    unsafe { objc2::rc::Retained::retain(window.cast()) }
}

/// Whether the main window is in full screen, or on its way in or out, when hiding it would leave
/// an empty Space behind.
#[cfg(target_os = "macos")]
fn fills_screen(app: &AppHandle) -> bool {
    let moving = app.state::<Panel>().full_screen.lock().unwrap().is_moving();
    moving || main_ns_window(app).is_some_and(|main| main.styleMask().contains(objc2_app_kit::NSWindowStyleMask::FullScreen))
}

#[cfg(not(target_os = "macos"))]
fn fills_screen(app: &AppHandle) -> bool {
    app.get_window("main").is_some_and(|main| main.is_fullscreen().unwrap_or(false))
}

/// Takes the main window out of full screen, and `full_screen_passes` closes it once the animation
/// has ended. tao's `set_fullscreen` counts the window as out at once, so after a failure it would
/// never try again.
#[cfg(target_os = "macos")]
fn leave_full_screen(app: &AppHandle) {
    app.state::<Panel>().full_screen.lock().unwrap().close();
    let app = app.clone();
    let leave = block2::RcBlock::new(move || {
        let must_leave = app.state::<Panel>().full_screen.lock().unwrap().must_leave();
        if must_leave && fills_screen(&app) {
            if let Some(main) = main_ns_window(&app) {
                main.toggleFullScreen(None);
            }
        }
    });
    // After the event this runs in: the animation may draw the window, and tao hangs when one draws
    // while it hands out an event.
    unsafe { objc2_foundation::NSOperationQueue::mainQueue().addOperationWithBlock(&leave) };
}

/// Only macOS animates a window out of full screen, so here it closes at once.
#[cfg(not(target_os = "macos"))]
fn leave_full_screen(app: &AppHandle) {
    let Some(window) = app.get_window("main") else { return };
    let _ = window.set_fullscreen(false);
    settle(app, Moment::Closed { full_screen: false });
}

// Only a nonactivating NSPanel may enter another app's fullscreen Space; a plain NSWindow
// stays on the regular desktop no matter its level or collection behavior.
#[cfg(target_os = "macos")]
fn pin_above_fullscreen(window: &WebviewWindow) -> tauri::Result<()> {
    use tauri_nspanel::{CollectionBehavior, PanelLevel, StyleMask, WebviewWindowExt};
    let panel = window.to_panel::<PinnedPanel>()?;
    panel.set_level(PanelLevel::Status.value());
    raise_open_panels(window.app_handle());
    panel
        .add_style_mask(StyleMask::empty().nonactivating_panel().value())
        .expect("nonactivating style mask rejected");
    panel.set_collection_behavior(
        CollectionBehavior::new()
            .can_join_all_spaces()
            .full_screen_auxiliary()
            .stationary()
            .value(),
    );
    panel.set_hides_on_deactivate(false);
    panel.order_front_regardless();
    Ok(())
}
