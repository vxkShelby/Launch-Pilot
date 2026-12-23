//! LaunchPilot native front end (egui/eframe + AccessKit). Not shipped: see
//! .research/native-progress.md for status, measurements and gaps.
//!
//! Test/measurement flags (none changes what is read or started):
//!   --offscreen         window placed far off-screen and not activated (UIA checks)
//!   --exit-after-ms N   close by itself after N ms
//!   --demo N            N synthetic games instead of the real providers;
//!                       Update/Launch then do nothing. Without a valid N the
//!                       app exits with code 2; it never falls back to real data
//!   --metrics FILE      append timing numbers to FILE on exit
//!   --no-persist        do not read or write native-ui.json (measurement runs)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod prefs;
mod refresh;
mod view;

use eframe::egui;
use std::sync::Arc;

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
                running: false,
                can_launch: true,
                can_update: true,
                error: None,
            })
        }),
        action: Arc::new(|_, _, _| Ok(())),
        persist: false,
    }
}

struct NativeApp {
    app: app::App,
    exit_at: Option<std::time::Instant>,
    metrics_file: Option<String>,
}

impl eframe::App for NativeApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Runs before every `ui`, and alone while the window is minimised, so
        // refreshes and timers keep going.
        self.app.tick();
        ctx.request_repaint_after(self.app.next_wake());
        if self.exit_at.is_some_and(|t| std::time::Instant::now() >= t) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
        if let Some(t) = self.exit_at {
            ui.ctx()
                .request_repaint_after(t.saturating_duration_since(std::time::Instant::now()));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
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
fn install_crash_logger() {
    std::panic::set_hook(Box::new(|info| {
        launchpilot_core::log_crash(&format!("native: {info}"));
        launchpilot_core::fatal::show_fatal_error(&launchpilot_core::fatal::panic_message(info.payload()));
    }));
}

/// One copy at a time: a second launch exits at once. The mutex name differs
/// from the Tauri app's, so the preview can run next to the installed app.
/// shortcut: the first copy's window is not brought forward (the Tauri app
/// does that); add FindWindowW + SetForegroundWindow when this ships.
#[cfg(windows)]
fn already_running() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\LaunchPilotNativePreview".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: NUL-terminated name; the handle is intentionally kept for the
    // process lifetime (Windows closes it on exit).
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    !h.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS
}

#[cfg(not(windows))]
fn already_running() -> bool {
    false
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
    // Demo/test runs may overlap a real one; only real runs are single-instance.
    if demo.is_none() && already_running() {
        return;
    }
    let exit_after = arg("--exit-after-ms").and_then(|s| s.parse::<u64>().ok());
    let mut vp = egui::ViewportBuilder::default()
        .with_title("LaunchPilot (native preview)")
        .with_inner_size([960.0, 720.0])
        .with_min_inner_size([420.0, 300.0]);
    if flag("--offscreen") {
        vp = vp.with_position([-20000.0, -20000.0]).with_active(false);
    }
    let options = eframe::NativeOptions {
        viewport: vp,
        ..Default::default()
    };
    let metrics_file = arg("--metrics");
    let result = eframe::run_native(
        "LaunchPilot",
        options,
        Box::new(move |cc| {
            // Our own Ctrl +/-/0 steps (100..200 %) replace egui's free zoom.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            let mut backend = demo.map_or_else(app::Backend::real, demo_backend);
            backend.persist &= !flag("--no-persist");
            let prefs = if backend.persist { prefs::load() } else { prefs::Prefs::default() };
            let mut app = app::App::new(backend, prefs, Some(cc.egui_ctx.clone()));
            app.metrics.start = Some(t0);
            Ok(Box::new(NativeApp {
                app,
                exit_at: exit_after.map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms)),
                metrics_file,
            }))
        }),
    );
    // For example no usable OpenGL driver.
    if let Err(e) = result {
        let message = format!("could not open the window: {e}");
        launchpilot_core::log_crash(&format!("native: {message}"));
        launchpilot_core::fatal::show_fatal_error(&message);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
