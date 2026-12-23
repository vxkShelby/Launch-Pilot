mod commands;
mod ini;
mod leftovers;
mod providers;
mod shell;
mod steam_common;
mod vdf;

/// `%APPDATA%\LaunchPilot` (crash log, settings.json). `None` without a usable
/// `APPDATA`: nothing is written then, instead of into the working directory
/// (System32 for an autostart, review R11 L8).
pub(crate) fn data_dir() -> Option<std::path::PathBuf> {
    data_dir_in(std::env::var_os("APPDATA")?.into())
}

fn data_dir_in(appdata: std::path::PathBuf) -> Option<std::path::PathBuf> {
    appdata.is_absolute().then(|| appdata.join("LaunchPilot"))
}

/// Appends one line to `%APPDATA%\LaunchPilot\crash.log` (best effort).
fn log_crash(line: &str) {
    let Some(dir) = data_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
        use std::io::Write;
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

// panic = "abort" in the release profile still runs this hook first, it just
// skips unwinding afterward — so a panic still lands one line in the log
// before the process dies, instead of vanishing silently for the user.
// It also shows the message box: Tauri panics ("Failed to setup app") instead
// of returning Err when the WebView2 environment cannot be created, so the
// dialog after `.run()` below is never reached for that failure (verified with
// an unusable WebView2 data folder: crash.log was written, nothing visible).
fn install_crash_logger() {
    std::panic::set_hook(Box::new(|info| {
        log_crash(&info.to_string());
        let p = info.payload();
        let msg = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unexpected internal error".to_string());
        if !suppress_fatal_box(
            STARTUP_DONE.load(std::sync::atomic::Ordering::SeqCst),
            std::env::args().any(|a| a == "--minimized"),
        ) {
            show_fatal_error(&msg);
        }
    }));
}

/// Set once `setup` has finished (the main window and its WebView2 exist).
static STARTUP_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// An autostart launch (`--minimized`) happens at boot, when WebView2 creation can time out on a busy machine:
/// a startup failure is only logged, not put in a modal box for a window the user never asked to see. After
/// startup the box is shown as for any launch, since the user may have opened the window from the tray (R4 M2).
fn suppress_fatal_box(startup_done: bool, minimized: bool) -> bool {
    minimized && !startup_done
}

/// The release build is a GUI-subsystem process (`windows_subsystem =
/// "windows"` in main.rs), so a fatal error such as a missing WebView2
/// runtime would otherwise end the process with no visible sign. Show a
/// native message box with the error and where the log is.
#[cfg(windows)]
fn show_fatal_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let text = wide(&format!(
        "LaunchPilot hit a fatal error and has to close.\n\n{message}\n\nDetails were written to %APPDATA%\\LaunchPilot\\crash.log"
    ));
    let title = wide("LaunchPilot");
    // SAFETY: both buffers are NUL-terminated UTF-16 and outlive the call; a
    // null owner window is allowed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

#[cfg(not(windows))]
fn show_fatal_error(_message: &str) {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_crash_logger();
    tauri::Builder::default()
        // Must be registered first. A second launch hands off to this
        // instance (which just brings its window forward) and exits, so two
        // copies never run two refresh timers or two self-updaters.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // An autostart launch (--minimized) must not pop the window up.
            if !args.iter().any(|a| a == "--minimized") {
                shell::show_main(app);
            }
        }))
        // OUTBOUND REQUEST (started by the frontend's update check). Sends:
        // an HTTPS GET for the `latest.json` endpoint in tauri.conf.json
        // (github.com/.../releases/latest/download/latest.json), and only on
        // "Install & restart" a GET for the installer URL listed in it.
        // Headers: User-Agent "tauri-plugin-updater/<plugin version>" and an
        // Accept header (plugin source, updater.rs). The endpoint URL has no
        // {{current_version}}/{{target}}/{{arch}} placeholders, so nothing
        // else is added. No library, game or account data is sent.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        // "Start with Windows" off Windows. On Windows shell.rs writes its own
        // quoted HKCU Run value instead (review M3); the plugin's commands
        // are not exposed to the frontend (no capability).
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            use tauri::Manager;
            let stay_hidden = shell::init(app.handle());
            if !stay_hidden {
                shell::show_main(app.handle());
            } else if let Some(w) = app.get_webview_window("main") {
                let _ = w.hide();
            }
            STARTUP_DONE.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .on_window_event(|window, event| {
            use tauri::Manager;
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && shell::hide_on_close(window.app_handle()) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::launcher_ids,
            commands::launcher_icon,
            commands::game_icon,
            commands::provider_data,
            commands::trigger_update,
            commands::launch_game,
            commands::update_space,
            commands::find_leftovers,
            shell::get_settings,
            shell::set_setting,
            shell::set_pending,
            shell::set_taskbar_progress,
            shell::notify_updates
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|e| {
            let message = format!("error while running tauri application: {e}");
            log_crash(&message);
            show_fatal_error(&message);
            std::process::exit(1);
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn fatal_box_is_skipped_only_during_a_minimized_startup() {
        assert!(super::suppress_fatal_box(false, true));
        assert!(!super::suppress_fatal_box(true, true));
        assert!(!super::suppress_fatal_box(false, false));
        assert!(!super::suppress_fatal_box(true, false));
    }

    #[test]
    fn data_dir_is_never_relative() {
        assert_eq!(super::data_dir_in("C:\\A".into()), Some("C:\\A\\LaunchPilot".into()));
        assert_eq!(super::data_dir_in("".into()), None);
        assert_eq!(super::data_dir_in("rel".into()), None);
    }

    /// Review R11 H1: without this flag an old signed installer can be served
    /// under a new version number. Pins the config key the updater plugin reads.
    #[test]
    fn updater_requires_the_signed_version() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["plugins"]["updater"]["requireSignedVersion"], serde_json::Value::Bool(true));
        assert!(conf["plugins"]["updater"].get("allowDowngrades").is_none());
    }
}
