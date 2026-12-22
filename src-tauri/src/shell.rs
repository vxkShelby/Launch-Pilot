//! Opt-in desktop-shell features: tray icon, close-to-tray, local toast
//! notifications and "start with Windows". Everything here is OFF by default
//! and nothing leaves the machine: notifications are local OS toasts and the
//! settings live in `%APPDATA%\LaunchPilot\settings.json`.
//!
//! Docs used: https://v2.tauri.app/learn/system-tray/ ,
//! https://v2.tauri.app/plugin/notification/ , https://v2.tauri.app/plugin/autostart/
//! (the autostart plugin is used off Windows only; see
//! `launchpilot_core::shell::autostart`). The toolkit-free rules (settings
//! file, tooltip/toast text, the HKCU Run entry) and their tests live in
//! `launchpilot_core::shell`; this file binds them to Tauri.

use launchpilot_core::shell::{load, save, toast_body, tooltip, Settings};
use serde::Serialize;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt as _;

const TRAY_ID: &str = "main";
const MAIN_WINDOW: &str = "main";
/// Frontend listens for this and runs its normal refresh.
pub const REFRESH_EVENT: &str = "lp-refresh";
/// Frontend listens for this and opens its Update-all confirmation (never
/// starts updates by itself).
pub const UPDATE_ALL_EVENT: &str = "lp-update-all";

#[derive(Serialize)]
pub struct SettingsView {
    tray: bool,
    notify: bool,
    autostart: bool,
}

pub struct Shell {
    settings: Mutex<Settings>,
    pending: Mutex<Option<u32>>,
}

impl Shell {
    pub fn new(settings: Settings) -> Self {
        Shell {
            settings: Mutex::new(settings),
            pending: Mutex::new(None),
        }
    }
    fn settings(&self) -> Settings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let visible = w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false);
        if visible {
            let _ = w.hide();
        } else {
            show_main(app);
        }
    }
}

pub fn tray_exists(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

pub fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    if tray_exists(app) {
        return Ok(());
    }
    let open = MenuItem::with_id(app, "open", "Open LaunchPilot", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "Refresh now", true, None::<&str>)?;
    let update_all = MenuItem::with_id(app, "update_all", "Update all…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &refresh, &update_all, &quit])?;
    let pending = app.state::<Shell>().pending.lock().ok().and_then(|p| *p);
    let mut b = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip(pending))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id.as_ref() {
            "open" => show_main(app),
            "refresh" => {
                let _ = app.emit(REFRESH_EVENT, ());
            }
            // The window comes forward so the confirmation dialog is seen.
            "update_all" => {
                show_main(app);
                let _ = app.emit(UPDATE_ALL_EVENT, ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                toggle_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

fn remove_tray(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// True when closing the main window should hide it instead of quitting:
/// only with the opt-in on AND a tray icon that actually exists (never hide
/// into a tray that failed to build).
pub fn hide_on_close(app: &AppHandle) -> bool {
    app.state::<Shell>().settings().tray && tray_exists(app)
}

/// Called from `setup`. Returns true if the window should stay hidden
/// (autostart's `--minimized` launch, only when the tray is on and built).
pub fn init(app: &AppHandle) -> bool {
    let settings = load();
    app.manage(Shell::new(settings.clone()));
    if settings.tray {
        if let Err(e) = build_tray(app) {
            launchpilot_core::log_crash(&format!("tray: {e}"));
        }
    }
    let handle = app.clone();
    // A click on a toast brings the window forward (the plugin reports it
    // while the toast is on screen; not once it has moved to Action Center).
    let _ = app.notification().on_action(move |_| show_main(&handle));
    std::env::args().any(|a| a == "--minimized") && tray_exists(app)
}

#[cfg(windows)]
fn autostart_enabled(app: &AppHandle) -> bool {
    launchpilot_core::shell::autostart::is_enabled(&app.package_info().name)
}

#[cfg(not(windows))]
fn autostart_enabled(app: &AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt as _;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[cfg(windows)]
fn set_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    let name = &app.package_info().name;
    if on {
        launchpilot_core::shell::autostart::enable(name)
    } else {
        launchpilot_core::shell::autostart::disable(name)
    }
}

#[cfg(not(windows))]
fn set_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt as _;
    let al = app.autolaunch();
    (if on { al.enable() } else { al.disable() }).map_err(|e| e.to_string())
}

fn view(app: &AppHandle) -> SettingsView {
    let s = app.state::<Shell>().settings();
    SettingsView {
        tray: s.tray,
        notify: s.notify,
        autostart: autostart_enabled(app),
    }
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> SettingsView {
    view(&app)
}

#[tauri::command]
pub fn set_setting(app: AppHandle, key: String, value: bool) -> Result<SettingsView, String> {
    match key.as_str() {
        "tray" | "notify" => {
            let shell = app.state::<Shell>();
            let mut next = shell.settings();
            if key == "tray" {
                next.tray = value;
            } else {
                next.notify = value;
            }
            // Only a tray created by THIS call may be undone on a failed save;
            // one that already existed stays (in-memory `tray` is still true).
            let created_tray = key == "tray" && value && !tray_exists(&app);
            if key == "tray" && value {
                build_tray(&app).map_err(|e| format!("could not create the tray icon: {e}"))?;
            }
            if let Err(e) = save(&next) {
                if created_tray {
                    remove_tray(&app);
                }
                return Err(e);
            }
            *shell.settings.lock().map_err(|e| e.to_string())? = next;
            if key == "tray" && !value {
                remove_tray(&app);
            }
        }
        "autostart" => set_autostart(&app, value)?,
        _ => return Err(format!("unknown setting: {key}")),
    }
    Ok(view(&app))
}

/// Frontend reports the real count of pending (non-ignored) updates.
#[tauri::command]
pub fn set_pending(app: AppHandle, count: u32) {
    let shell = app.state::<Shell>();
    if let Ok(mut p) = shell.pending.lock() {
        *p = Some(count);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip(Some(count))));
    }
}

/// Taskbar button progress while Update all sends its requests: `done` of
/// `total` requests sent (not download progress); `total == 0` clears it.
/// https://docs.rs/tauri/latest/tauri/window/struct.Window.html#method.set_progress_bar
#[tauri::command]
pub fn set_taskbar_progress(app: AppHandle, done: u32, total: u32) {
    use tauri::window::{ProgressBarState, ProgressBarStatus};
    let state = if total == 0 {
        ProgressBarState {
            status: Some(ProgressBarStatus::None),
            progress: None,
        }
    } else {
        ProgressBarState {
            status: Some(ProgressBarStatus::Normal),
            progress: Some(u64::from(done.min(total)) * 100 / u64::from(total)),
        }
    };
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.set_progress_bar(state);
    }
}

/// One batched local toast for newly found updates. No-op unless the user
/// opted in (checked here, not only in the frontend).
#[tauri::command]
pub fn notify_updates(app: AppHandle, names: Vec<String>) -> Result<(), String> {
    if names.is_empty() || !app.state::<Shell>().settings().notify {
        return Ok(());
    }
    app.notification()
        .builder()
        .title("LaunchPilot")
        .body(toast_body(&names))
        .show()
        .map_err(|e| e.to_string())
}
