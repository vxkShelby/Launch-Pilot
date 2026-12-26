//! LaunchPilot native front end (egui/eframe + AccessKit). A preview unless built
//! with `--features real-app` (`shell::REAL_APP`); see
//! .research/native-progress.md for status, measurements and gaps.
//!
//! `--minimized` (what "Start with Windows" passes): with the tray icon on, no
//! window is created until the user opens it; with it off, the normal window
//! opens without taking focus.
//!
//! Test/measurement flags (none changes what is read or started):
//!   --offscreen         window placed far off-screen and not activated (UIA checks)
//!   --exit-after-ms N   quit after N ms, also from the tray
//!   --demo N            N synthetic games instead of the real providers;
//!                       Update/Launch then do nothing. Without a valid N the
//!                       app exits with code 2; it never falls back to real data
//!   --metrics FILE      append timing numbers to FILE on exit
//!   --no-persist        do not read or write the preference and settings files, no
//!                       tray and no toasts (measurement runs)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod contrast;
mod gpu;
mod prefs;
mod refresh;
mod shell;
mod theme;
mod updater;
mod view;
// A preview compiles and tests it but never calls it.
#[cfg_attr(not(feature = "real-app"), allow(dead_code))]
mod web_prefs;

use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};

#[cfg(not(windows))]
compile_error!("the native front end is Windows only");

/// The window exists, or the app runs in the tray without one.
static STARTUP_DONE: AtomicBool = AtomicBool::new(false);

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn flag(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

/// `--demo N`. `Err` when the flag is there without a usable number: the
/// caller must stop, never fall through to the real backend (review r7 M6).
fn demo_count(args: &[String]) -> Result<Option<usize>, String> {
    let Some(i) = args.iter().position(|a| a == "--demo") else {
        return Ok(None);
    };
    match args.get(i + 1).map(|s| s.parse()) {
        Some(Ok(n)) => Ok(Some(n)),
        _ => Err("--demo needs a number of games, for example --demo 1000".into()),
    }
}

/// Synthetic data for measurements: 10 launchers, `n` games spread over them.
fn demo_backend(n: usize) -> app::Backend {
    use launchpilot_core::commands::ProviderResult;
    use launchpilot_core::providers::{Game, UpdateStatus};
    const IDS: [&str; 10] = [
        "steam",
        "epic",
        "gog",
        "ea",
        "ubisoft",
        "battlenet",
        "prismlauncher",
        "wargaming",
        "ageofthering",
        "riot",
    ];
    let statuses = [
        UpdateStatus::UpToDate,
        UpdateStatus::UpdateAvailable,
        UpdateStatus::Unknown,
        UpdateStatus::Updating,
    ];
    app::Backend {
        ids: Arc::new(|| IDS.iter().map(|s| s.to_string()).collect()),
        fetch: Arc::new(move |id: &str| {
            let lid = *IDS.iter().find(|x| **x == id)?;
            let i = IDS.iter().position(|x| *x == id).unwrap_or(0);
            let games = (0..n / IDS.len())
                .map(|k| Game {
                    launcher: lid,
                    id: format!("{k}"),
                    name: format!("Demo game {i}-{k}"),
                    status: statuses[k % 4],
                    installed_build: Some(format!("{}", 1000 + k)),
                    size_bytes: Some(1_000_000_000 + k as u64 * 7_000_000),
                    status_reason: (k % 4 == 2).then(|| "demo reason".to_string()),
                    ..Default::default()
                })
                .collect();
            Some(ProviderResult {
                id: lid,
                name: lid,
                games,
                running: Some(false),
                can_launch: true,
                can_update: true,
                error: None,
                notice: None,
            })
        }),
        ..app::Backend::offline()
    }
}

struct NativeApp {
    app: app::App,
    metrics_file: Option<String>,
    /// What the taskbar button shows.
    taskbar: Option<(usize, usize)>,
}

impl eframe::App for NativeApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Runs before every `ui`, and alone while the window is minimised, so
        // refreshes and timers keep going.
        self.app.tick();
        let progress = self.app.taskbar_progress();
        if self.taskbar != progress {
            self.taskbar = progress;
            if let Ok(RawWindowHandle::Win32(w)) = frame.window_handle().map(|h| h.as_raw()) {
                let _ = shell::set_taskbar_progress(w.hwnd.get(), progress);
            }
        }
        let (minimized, focused, close) = ctx.input(|i| {
            let v = i.viewport();
            (v.minimized == Some(true), v.focused == Some(true), v.close_requested())
        });
        let commands = self.app.window_commands(minimized, focused, close);
        if !commands.is_empty() {
            commands.into_iter().for_each(|c| ctx.send_viewport_cmd(c));
            ctx.request_repaint(); // a Close is only acted on in the next frame
        }
        ctx.request_repaint_after(self.app.next_wake());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
    }

    fn on_exit(&mut self) {
        self.app.remove_tray();
        if let Some(path) = &self.metrics_file {
            let m = &self.app.metrics;
            let line = format!(
                "first_frame_ms={:?} first_pass_ms={:?} frames={} avg_ui_ms={:.3} rows_last_frame={}\n",
                m.first_frame_ms,
                m.first_pass_ms,
                m.frames,
                if m.frames > 0 {
                    m.ui_time.as_secs_f64() * 1000.0 / m.frames as f64
                } else {
                    0.0
                },
                m.rows_last_frame
            );
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}

/// `panic = "abort"` still runs this hook first: one line in the log and a
/// message box, as in the Tauri app, instead of a window that just disappears.
/// Only a panic while reading a cover does not end the app.
fn install_crash_logger() {
    std::panic::set_hook(Box::new(|info| {
        launchpilot_core::log_crash(&format!("native: {info}"));
        app::covers::stop_if_worker();
        if !launchpilot_core::fatal::suppress_fatal_box(STARTUP_DONE.load(Ordering::SeqCst), flag("--minimized")) {
            launchpilot_core::fatal::show_fatal_error(&launchpilot_core::fatal::panic_message(info.payload()));
        }
    }));
}

fn main() {
    // Metrics count from here, so window and GL creation are included.
    let t0 = std::time::Instant::now();
    install_crash_logger();
    let args: Vec<String> = std::env::args().collect();
    let demo = match demo_count(&args) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    shell::set_dpi_aware();
    let minimized = flag("--minimized");
    let wake = Arc::new(shell::Waker::new());
    let (shell_tx, events) = std::sync::mpsc::channel();
    // Demo/test runs may overlap a real one; only real runs are single-instance.
    if demo.is_none() {
        match shell::claim_instance(minimized) {
            shell::Instance::First(signal) => signal.forward(shell_tx.clone(), wake.clone()),
            shell::Instance::Second => return,
        }
    }
    let exit_after = arg("--exit-after-ms").and_then(|s| s.parse::<u64>().ok());
    let mut backend = demo.map_or_else(app::Backend::real, demo_backend);
    backend.persist &= !flag("--no-persist");
    let real = backend.persist;
    if real && updater::INSTALL_ENABLED {
        updater::clean_up(&std::env::temp_dir());
    }
    let prefs = if real { prefs::load() } else { prefs::Prefs::default() };
    let parts = shell::ShellParts {
        shell: if real {
            Box::new(shell::RealShell::new(shell_tx, wake.clone()))
        } else {
            Box::new(shell::NoShell)
        },
        settings: if real { shell::load_settings() } else { Default::default() },
        events,
    };
    let (waker, repaint) = (wake.clone(), wake.clone());
    let mut app = app::App::new(backend, prefs, parts, Arc::new(move || waker.wake()));
    app.metrics.start = Some(t0);
    app.contrast = contrast::watch(move || repaint.wake());
    app.animations = contrast::animations_on();
    if real && !app.prefs.intro_seen {
        app.open_intro();
    }
    app.exit_at = exit_after.map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms));
    // The Tauri app's rule: stay hidden only behind a tray icon that exists.
    let in_tray = minimized && app.tray_exists();
    if in_tray {
        STARTUP_DONE.store(true, Ordering::SeqCst);
        if !shell::run_without_window(&mut app) {
            app.remove_tray();
            return;
        }
    }
    let mut vp = egui::ViewportBuilder::default()
        .with_title(shell::WINDOW_TITLE)
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([800.0, 500.0]);
    if let Ok(icon) = shell::app_icon() {
        vp = vp.with_icon(icon);
    }
    if minimized && !in_tray {
        vp = vp.with_active(false); // started by Windows, not by the user
    }
    if flag("--offscreen") {
        vp = vp.with_position([-20000.0, -20000.0]).with_active(false);
    }
    let metrics_file = arg("--metrics");
    // Taken by the window that opens.
    let app = std::cell::RefCell::new(Some(app));
    let open = |software| {
        let options = eframe::NativeOptions {
            viewport: vp.clone(),
            wgpu_options: gpu::options(software),
            ..Default::default()
        };
        let creator = |cc: &eframe::CreationContext| {
            // Our own Ctrl +/-/0 steps (100..200 %) replace egui's free zoom.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            let _ = wake.ctx.set(cc.egui_ctx.clone());
            let mut app = app.take().expect("one window per start");
            app.window_opened();
            STARTUP_DONE.store(true, Ordering::SeqCst);
            let metrics_file = metrics_file.clone();
            Ok(Box::new(NativeApp {
                app,
                metrics_file,
                taskbar: None,
            }) as Box<dyn eframe::App>)
        };
        eframe::run_native("LaunchPilot", options, Box::new(creator)).inspect_err(|e| {
            let renderer = if software { " with the software renderer" } else { "" };
            launchpilot_core::log_crash(&format!("native: could not open the window{renderer}: {e}"));
        })
    };
    let result = gpu::start(open, || app.borrow().is_none());
    // For example no usable Direct3D 12 device.
    if let Err(e) = result {
        launchpilot_core::fatal::show_fatal_error(&format!("could not open the window: {e}"));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_shown_is_the_tauri_apps() {
        let tauri = include_str!("../../../Cargo.toml");
        let line = tauri.lines().find(|l| l.starts_with("version = ")).unwrap();
        assert_eq!(line, format!("version = \"{}\"", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn demo_without_a_number_is_an_error_never_real_data() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(demo_count(&args(&["lp"])), Ok(None));
        assert_eq!(demo_count(&args(&["lp", "--demo", "50"])), Ok(Some(50)));
        for bad in [
            &["lp", "--demo"][..],
            &["lp", "--demo", "abc"],
            &["lp", "--demo", "--offscreen"],
            &["lp", "--demo", "-1"],
        ] {
            assert!(demo_count(&args(bad)).is_err(), "{bad:?}");
        }
    }
}
