//! Opt-in desktop-shell features: tray icon, close-to-tray, local toast
//! notifications and "start with Windows". Everything here is OFF by default
//! and nothing leaves the machine: notifications are local OS toasts and the
//! settings live in `%APPDATA%\LaunchPilot\settings.json`.
//!
//! Docs used: https://v2.tauri.app/learn/system-tray/ ,
//! https://v2.tauri.app/plugin/notification/ , https://v2.tauri.app/plugin/autostart/
//! (the autostart plugin is used off Windows only; see `mod autostart`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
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

/// Persisted opt-ins. Autostart is deliberately not stored here: the
/// registry Run entry is the source of truth (see `get_settings`).
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub tray: bool,
    pub notify: bool,
}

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

fn settings_path() -> Option<PathBuf> {
    Some(crate::data_dir()?.join("settings.json"))
}

/// A missing or corrupt file means defaults (everything off).
pub fn load() -> Settings {
    settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(s: &Settings) -> Result<(), String> {
    let path = settings_path().ok_or("settings not saved: the APPDATA folder is not set")?;
    let dir = path.parent().ok_or("no settings directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Write-then-rename so a crash mid-write can't leave a truncated file.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

pub fn tooltip(pending: Option<u32>) -> String {
    match pending {
        None => "LaunchPilot".into(),
        Some(0) => "LaunchPilot - no updates available".into(),
        Some(1) => "LaunchPilot - 1 update available".into(),
        Some(n) => format!("LaunchPilot - {n} updates available"),
    }
}

/// Toast text for newly found updates: one batched toast, at most 3 names.
pub fn toast_body(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("{one}: update available"),
        many => {
            let shown: Vec<&str> = many.iter().take(3).map(|s| s.as_str()).collect();
            let extra = many.len() - shown.len();
            let tail = if extra > 0 { format!(" +{extra} more") } else { String::new() };
            format!("{} updates available: {}{}", many.len(), shown.join(", "), tail)
        }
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
            crate::log_crash(&format!("tray: {e}"));
        }
    }
    let handle = app.clone();
    // A click on a toast brings the window forward (the plugin reports it
    // while the toast is on screen; not once it has moved to Action Center).
    let _ = app.notification().on_action(move |_| show_main(&handle));
    std::env::args().any(|a| a == "--minimized") && tray_exists(app)
}

/// "Start with Windows" on Windows (review M3): LaunchPilot writes and
/// deletes its own quoted value in `HKCU\...\Run` with winreg and reads the
/// checkbox state from that same value — never HKLM. The autostart plugin
/// (still used off Windows) tried HKLM first when the app ran elevated,
/// wrote the path unquoted, and its `is_enabled` also looked at HKLM.
#[cfg(windows)]
mod autostart {
    use winreg::enums::*;
    use winreg::RegKey;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Task Manager's per-entry on/off switch (same key the plugin read).
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    /// The Run value: quoted exe path plus `--minimized`.
    pub fn run_value(exe: &std::path::Path) -> String {
        format!("\"{}\" --minimized", exe.display())
    }

    /// True if a Run value starts LaunchPilot's own exe (quoted or the
    /// plugin's old unquoted form); compared case-insensitively.
    pub fn targets_exe(value: &str, exe: &std::path::Path) -> bool {
        let exe = exe.to_string_lossy();
        let v = value.trim();
        match v.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or("").eq_ignore_ascii_case(&exe),
            None => {
                v.get(..exe.len()).is_some_and(|p| p.eq_ignore_ascii_case(&exe))
                    && v.get(exe.len()..).is_some_and(|r| r.is_empty() || r.starts_with(' '))
            }
        }
    }

    /// StartupApproved data: the last 8 bytes are zero while enabled (the
    /// rule tauri-plugin-autostart / auto-launch 0.6 used); absent = enabled.
    pub fn approved_bytes_enabled(data: &[u8]) -> bool {
        data.len() < 8 || data.iter().rev().take(8).all(|b| *b == 0)
    }

    pub fn is_enabled(name: &str) -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(exe) = std::env::current_exe() else { return false };
        let registered = hkcu
            .open_subkey(RUN)
            .and_then(|k| k.get_value::<String, _>(name))
            .is_ok_and(|v| targets_exe(&v, &exe));
        let approved = hkcu
            .open_subkey(APPROVED)
            .and_then(|k| k.get_raw_value(name))
            .map_or(true, |v| approved_bytes_enabled(&v.bytes));
        registered && approved
    }

    /// Idempotent: writes (or rewrites) the quoted HKCU value, re-enables a
    /// Task-Manager-disabled entry, and removes a stale HKLM entry pointing
    /// at this exe if the process may (failure there is ignored: HKCU works).
    pub fn enable(name: &str) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run, _) = hkcu.create_subkey(RUN).map_err(|e| format!("could not open the Run key: {e}"))?;
        run.set_value(name, &run_value(&exe))
            .map_err(|e| format!("could not write the Run entry: {e}"))?;
        if let Ok(approved) = hkcu.open_subkey_with_flags(APPROVED, KEY_READ | KEY_SET_VALUE) {
            if approved.get_raw_value(name).is_ok_and(|v| !approved_bytes_enabled(&v.bytes)) {
                let enabled = winreg::RegValue {
                    bytes: vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].into(),
                    vtype: REG_BINARY,
                };
                let _ = approved.set_raw_value(name, &enabled);
            }
        }
        let _ = remove_hklm_entry(name, &exe);
        Ok(())
    }

    /// Idempotent: removes the HKCU value (absent is fine) and an HKLM value
    /// that points at this exe. An HKLM entry that cannot be removed without
    /// admin rights is reported, since it would keep starting the app.
    pub fn disable(name: &str) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if let Ok(run) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, KEY_READ | KEY_SET_VALUE) {
            match run.delete_value(name) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("could not remove the Run entry: {e}")),
                _ => {}
            }
        }
        remove_hklm_entry(name, &exe)
            .map_err(|_| "an all-users startup entry (HKLM) left by an older version remains; start LaunchPilot as administrator once and turn this off again to remove it".to_string())
    }

    /// Deletes `HKLM\...\Run\<name>` only if it points at this exe.
    fn remove_hklm_entry(name: &str, exe: &std::path::Path) -> std::io::Result<()> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let Ok(read) = hklm.open_subkey(RUN) else { return Ok(()) };
        if !read.get_value::<String, _>(name).is_ok_and(|v| targets_exe(&v, exe)) {
            return Ok(());
        }
        hklm.open_subkey_with_flags(RUN, KEY_SET_VALUE)?.delete_value(name)
    }
}

#[cfg(windows)]
fn autostart_enabled(app: &AppHandle) -> bool {
    autostart::is_enabled(&app.package_info().name)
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
        autostart::enable(name)
    } else {
        autostart::disable(name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_text() {
        assert_eq!(tooltip(None), "LaunchPilot");
        assert_eq!(tooltip(Some(0)), "LaunchPilot - no updates available");
        assert_eq!(tooltip(Some(1)), "LaunchPilot - 1 update available");
        assert_eq!(tooltip(Some(4)), "LaunchPilot - 4 updates available");
    }

    #[test]
    fn toast_text_is_batched() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(toast_body(&n(&["CS2"])), "CS2: update available");
        assert_eq!(toast_body(&n(&["A", "B"])), "2 updates available: A, B");
        assert_eq!(toast_body(&n(&["A", "B", "C", "D", "E"])), "5 updates available: A, B, C +2 more");
    }

    #[cfg(windows)]
    #[test]
    fn run_value_is_quoted_and_recognised_in_both_forms() {
        use super::autostart::{run_value, targets_exe};
        let exe = std::path::Path::new("C:\\Users\\A B\\AppData\\Local\\LaunchPilot\\launchpilot.exe");
        let quoted = run_value(exe);
        assert_eq!(
            quoted,
            "\"C:\\Users\\A B\\AppData\\Local\\LaunchPilot\\launchpilot.exe\" --minimized"
        );
        assert!(targets_exe(&quoted, exe));
        // Old unquoted plugin value, different case.
        assert!(targets_exe(
            "c:\\users\\a b\\appdata\\local\\launchpilot\\LaunchPilot.exe --minimized",
            exe
        ));
        // Someone else's entry is never touched.
        assert!(!targets_exe("\"C:\\Other\\launchpilot.exe\" --minimized", exe));
        assert!(!targets_exe("C:\\Users\\A", exe));
        assert!(!targets_exe(
            "C:\\Users\\A B\\AppData\\Local\\LaunchPilot\\launchpilot.exe.bak",
            exe
        ));
        assert!(!targets_exe("", exe));
    }

    #[cfg(windows)]
    #[test]
    fn task_manager_disabled_entry_reads_as_off() {
        use super::autostart::approved_bytes_enabled;
        assert!(approved_bytes_enabled(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!approved_bytes_enabled(&[
            3, 0, 0, 0, 0x10, 0x5c, 0xa1, 0x3e, 0x7c, 0x6f, 0xdb, 0x01
        ]));
        assert!(approved_bytes_enabled(&[]));
    }

    #[test]
    fn settings_default_off_and_tolerate_garbage() {
        assert_eq!(
            Settings::default(),
            Settings {
                tray: false,
                notify: false
            }
        );
        let partial: Settings = serde_json::from_str(r#"{"tray":true}"#).unwrap();
        assert!(partial.tray && !partial.notify);
        assert!(serde_json::from_str::<Settings>("not json").is_err());
    }
}
