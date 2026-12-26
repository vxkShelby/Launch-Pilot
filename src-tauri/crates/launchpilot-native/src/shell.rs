//! Opt-in background features of the native app: tray icon, close-to-tray,
//! hidden `--minimized` start, toasts, "start with Windows" and the
//! single-instance hand-over. Everything is off by default. The rules live in
//! `App` (tested with a fake shell) and `launchpilot_core::shell`; this file is
//! only the binding to Windows, so nothing here runs in a test except
//! `claim_instance`.
//!
//! UNVERIFIED: none of the Windows calls below has been run on a desktop yet
//! (tray icon and menu, hidden start, toast, focus on "Open").

use crate::view;
use launchpilot_core::shell::Settings;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// The build switch: `--features real-app` makes this the LaunchPilot that
/// replaces the web app; without it, it is a preview next to it. Everything that
/// differs asks this constant (and build.rs the feature). The preview's ids
/// differ on purpose, so trying it never takes over the installed app's "Start
/// with Windows" entry, its settings.json (both apps keep a copy in memory, so
/// one would overwrite the other's change) or, by an update, the app itself.
pub const REAL_APP: bool = cfg!(feature = "real-app");

const fn real_or(real: &'static str, preview: &'static str) -> &'static str {
    if REAL_APP {
        real
    } else {
        preview
    }
}

pub const WINDOW_TITLE: &str = real_or("LaunchPilot", "LaunchPilot (native preview)");
pub const VERSION_LABEL: &str = real_or(
    concat!("v", env!("CARGO_PKG_VERSION")),
    concat!("v", env!("CARGO_PKG_VERSION"), " (native preview)"),
);
pub const RUN_VALUE: &str = real_or(launchpilot_core::shell::APP_NAME, "LaunchPilotNativePreview");
/// Not "LaunchPilotNativePreview": an earlier preview build has a mutex of that
/// name, and an event cannot be created while it exists.
const INSTANCE_EVENT: &str = real_or("Local\\LaunchPilotOpen", "Local\\LaunchPilotNativePreviewOpen");
/// The web app's file, so tray and notification choices carry over.
const SETTINGS_FILE: &str = real_or("settings.json", "native-settings.json");
/// What the web app kept in localStorage.
pub const PREFS_FILE: &str = real_or("ui.json", "native-ui.json");
/// Toasts need an AppUserModelID that a Start menu shortcut carries: this is the
/// one the Tauri installer registers. Without that install, Windows may drop them.
/// It is the one id still shared: a preview toast is listed under the installed
/// app and follows its Windows notification setting.
const APP_USER_MODEL_ID: &str = "dev.mmedv.launchpilot";

/// Asked for from outside the window: tray, toast click, second launch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShellEvent {
    Open,
    /// Left click on the tray icon: hide a visible window, else open it.
    Toggle,
    Refresh,
    /// Opens the window with the Update all confirmation; never starts updates.
    UpdateAll,
    Quit,
}

/// The desktop side effects `App` may ask for.
pub trait Shell {
    /// Adds or removes the tray icon; doing so twice is fine. `Ok(on)` means the
    /// taskbar confirmed the icon. After `Err` a pending icon may remain, which
    /// appears if the taskbar starts later; `show_tray(false, ..)` drops it.
    fn show_tray(&mut self, on: bool, tooltip: &str) -> Result<(), String>;
    /// Asks the taskbar now. In doubt false: the window then stays visible.
    fn tray_exists(&self) -> bool;
    fn set_tooltip(&mut self, tooltip: &str);
    fn toast(&mut self, body: &str) -> Result<(), String>;
    fn save_settings(&mut self, settings: &Settings) -> Result<(), String>;
    fn autostart(&self) -> bool;
    fn set_autostart(&mut self, on: bool) -> Result<(), String>;
    /// This PC's clock, minutes after midnight (quiet hours).
    fn local_minutes(&self) -> Option<u32> {
        let (_, _, _, h, m) = view::local_parts(crate::refresh::now_ms() / 1000)?;
        Some(u32::from(h) * 60 + u32::from(m))
    }
}

/// What `App` starts with: its shell, the stored opt-ins and the event source.
pub struct ShellParts {
    pub shell: Box<dyn Shell>,
    pub settings: Settings,
    pub events: Receiver<ShellEvent>,
}

/// `--demo` and `--no-persist`: no tray, no toast, nothing written.
pub struct NoShell;

impl Shell for NoShell {
    fn show_tray(&mut self, on: bool, _: &str) -> Result<(), String> {
        if on {
            Err(NOT_IN_DEMO.into())
        } else {
            Ok(())
        }
    }
    fn tray_exists(&self) -> bool {
        false
    }
    fn set_tooltip(&mut self, _: &str) {}
    fn toast(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn save_settings(&mut self, _: &Settings) -> Result<(), String> {
        Err(NOT_IN_DEMO.into())
    }
    fn autostart(&self) -> bool {
        false
    }
    fn set_autostart(&mut self, _: bool) -> Result<(), String> {
        Err(NOT_IN_DEMO.into())
    }
}

pub fn load_settings() -> Settings {
    settings_path().map(|p| launchpilot_core::shell::load_from(&p)).unwrap_or_default()
}

fn settings_path() -> Option<std::path::PathBuf> {
    Some(launchpilot_core::data_dir()?.join(SETTINGS_FILE))
}

/// Turns the tray icon's left-button messages into toggles. Windows sends a
/// double-click as down, up, double-click, up; the second up must not undo the
/// first.
#[derive(Default)]
struct ClickFilter {
    last_toggle: Option<Instant>,
    /// The next up ends a double-click, however long the button was held.
    in_double: bool,
}

impl ClickFilter {
    fn down(&mut self) {
        self.in_double = false;
    }
    fn double(&mut self) {
        self.in_double = true;
    }
    /// True if this button release is a click to act on.
    fn up(&mut self, now: Instant, double_click_time: Duration) -> bool {
        let second = std::mem::take(&mut self.in_double)
            || self
                .last_toggle
                .is_some_and(|t| now.saturating_duration_since(t) <= double_click_time);
        if !second {
            self.last_toggle = Some(now);
        }
        !second
    }
}

const NOT_IN_DEMO: &str = "not available in a test run";

mod win {
    use super::*;
    use eframe::egui;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex, OnceLock};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, SetEvent, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, PostThreadMessageW, TranslateMessage,
        ASFW_ANY, MSG, PM_REMOVE, QS_ALLINPUT, WM_NULL, WM_QUIT,
    };

    /// Wakes the UI thread from any thread: through egui once there is a window,
    /// through a thread message while `run_without_window` waits.
    pub struct Waker {
        pub ctx: OnceLock<egui::Context>,
        ui_thread: u32,
    }

    impl Waker {
        /// Call on the UI thread.
        pub fn new() -> Self {
            // SAFETY: no arguments, cannot fail.
            Waker {
                ctx: OnceLock::new(),
                ui_thread: unsafe { GetCurrentThreadId() },
            }
        }
        pub fn wake(&self) {
            match self.ctx.get() {
                Some(c) => c.request_repaint(),
                // SAFETY: WM_NULL carries no pointers; a failed post (the thread has no
                // message queue yet) only means the next timed wake-up handles it.
                None => unsafe {
                    PostThreadMessageW(self.ui_thread, WM_NULL, 0, 0);
                },
            }
        }
    }

    pub struct RealShell {
        tray: Option<TrayIcon>,
        tooltip: String,
        tx: Sender<ShellEvent>,
        wake: Arc<Waker>,
    }

    impl RealShell {
        /// Create once per process: tray-icon keeps one event handler for good.
        pub fn new(tx: Sender<ShellEvent>, wake: Arc<Waker>) -> Self {
            let (t, w) = (tx.clone(), wake.clone());
            let clicks = Mutex::new(ClickFilter::default());
            TrayIconEvent::set_event_handler(Some(move |ev| {
                let Ok(mut clicks) = clicks.lock() else { return };
                match ev {
                    TrayIconEvent::DoubleClick {
                        button: MouseButton::Left, ..
                    } => clicks.double(),
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Down,
                        ..
                    } => clicks.down(),
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => {
                        // SAFETY: no arguments, cannot fail.
                        let window = Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
                        if clicks.up(Instant::now(), window) {
                            let _ = t.send(ShellEvent::Toggle);
                            w.wake();
                        }
                    }
                    _ => {}
                }
            }));
            let (t, w) = (tx.clone(), wake.clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
                let event = match ev.id.as_ref() {
                    "open" => ShellEvent::Open,
                    "refresh" => ShellEvent::Refresh,
                    "update_all" => ShellEvent::UpdateAll,
                    "quit" => ShellEvent::Quit,
                    _ => return,
                };
                let _ = t.send(event);
                w.wake();
            })));
            RealShell {
                tray: None,
                tooltip: String::new(),
                tx,
                wake,
            }
        }
    }

    impl Shell for RealShell {
        fn show_tray(&mut self, on: bool, tooltip: &str) -> Result<(), String> {
            if !on {
                self.tray = None;
                return Ok(());
            }
            if self.tray_exists() {
                return Ok(());
            }
            self.tray = None;
            let item = |id: &str, text: &str| MenuItem::with_id(id, text, true, None);
            let menu = Menu::with_items(&[
                &item("open", "Open LaunchPilot"),
                &item("refresh", "Refresh now"),
                &item("update_all", "Update all…"),
                &item("quit", "Quit"),
            ])
            .map_err(|e| e.to_string())?;
            let png = app_icon()?;
            let icon = tray_icon::Icon::from_rgba(png.rgba, png.width, png.height).map_err(|e| e.to_string())?;
            let tray = TrayIconBuilder::new()
                .with_tooltip(tooltip)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_icon(icon)
                .build()
                .map_err(|e| e.to_string())?;
            self.tray = Some(tray);
            self.tooltip = tooltip.into();
            // tray-icon 0.27 returns Ok even when the taskbar refused the icon.
            if self.tray_exists() {
                Ok(())
            } else {
                Err("the taskbar did not accept it".into())
            }
        }
        fn tray_exists(&self) -> bool {
            // Setting the tooltip again is NIM_MODIFY, which fails for an icon the
            // taskbar does not have. Not `rect()`: what it returns for icons in the
            // overflow area is unverified.
            self.tray.as_ref().is_some_and(|t| t.set_tooltip(Some(&self.tooltip)).is_ok())
        }
        fn set_tooltip(&mut self, tooltip: &str) {
            self.tooltip = tooltip.into();
            if let Some(t) = &self.tray {
                let _ = t.set_tooltip(Some(tooltip));
            }
        }
        fn toast(&mut self, body: &str) -> Result<(), String> {
            let (tx, wake) = (self.tx.clone(), self.wake.clone());
            tauri_winrt_notification::Toast::new(APP_USER_MODEL_ID)
                .title("LaunchPilot")
                .text1(body)
                .on_activated(move |_| {
                    let _ = tx.send(ShellEvent::Open);
                    wake.wake();
                    Ok(())
                })
                .show()
                .map_err(|e| e.to_string())
        }
        fn save_settings(&mut self, settings: &Settings) -> Result<(), String> {
            launchpilot_core::shell::write_json_atomic(&settings_path().ok_or(launchpilot_core::shell::NO_APPDATA)?, settings)
        }
        fn autostart(&self) -> bool {
            launchpilot_core::shell::autostart::is_enabled(RUN_VALUE)
        }
        fn set_autostart(&mut self, on: bool) -> Result<(), String> {
            use launchpilot_core::shell::autostart::{disable, enable};
            if on {
                enable(RUN_VALUE)
            } else {
                disable(RUN_VALUE)
            }
        }
    }

    /// Call before the tray icon exists. winit sets the same mode, but only when
    /// its event loop starts; the tray icon's own window would come first, and
    /// Windows may then refuse the change and scale the app as a blurry bitmap.
    pub fn set_dpi_aware() {
        use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        // SAFETY: a constant argument; failure leaves it to winit.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    }

    /// Progress on the window's taskbar button, `(done, all)`; None takes it away.
    /// Decoration only, so a failure is not reported.
    pub fn set_taskbar_progress(window: isize, progress: Option<(usize, usize)>) -> windows::core::Result<()> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_NOPROGRESS, TBPF_NORMAL};
        let window = HWND(window as *mut _);
        // SAFETY: plain COM calls on the UI thread, where winit has started COM; a
        // window that is gone is an error, not a fault.
        unsafe {
            let bar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            bar.HrInit()?;
            let Some((done, all)) = progress else {
                return bar.SetProgressState(window, TBPF_NOPROGRESS);
            };
            bar.SetProgressState(window, TBPF_NORMAL)?;
            bar.SetProgressValue(window, done as u64, all as u64)
        }
    }

    /// The hidden `--minimized` start: tray and refreshes run with no window at
    /// all, so nothing can appear or take focus. (eframe cannot start hidden: it
    /// shows its window after the first painted frame, whatever `with_visible`
    /// says.) True when the user opens the window, false on Quit.
    pub fn run_without_window(app: &mut crate::app::App) -> bool {
        use crate::app::WindowRequest;
        loop {
            app.tick();
            match app.take_window_request() {
                Some(WindowRequest::Show) => return true,
                Some(WindowRequest::Quit) => return false,
                Some(WindowRequest::Hide) | None => {}
            }
            let ms = app.next_wake().as_millis().min(60_000) as u32;
            // SAFETY: waits on no handles; `msg` is a plain out-struct on the stack.
            unsafe {
                MsgWaitForMultipleObjects(0, std::ptr::null(), 0, ms, QS_ALLINPUT);
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_QUIT {
                        return false;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    /// Answer to "is another copy running?".
    pub enum Instance {
        /// This is the only copy. Signalled whenever a later one asks for the window.
        First(OpenSignal),
        /// Another copy runs and, unless this start was `--minimized`, was asked to
        /// bring its window forward.
        Second,
    }

    /// Handle of the named event, kept for the process lifetime.
    pub struct OpenSignal(HANDLE);
    // SAFETY: a kernel handle is valid on every thread of the process.
    unsafe impl Send for OpenSignal {}

    impl OpenSignal {
        /// Waits up to `ms` for a later copy to ask for the window.
        pub fn wait(&self, ms: u32) -> bool {
            // SAFETY: the handle is never closed.
            unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
        }
        pub fn forward(self, tx: Sender<ShellEvent>, wake: Arc<Waker>) {
            // Without this thread a second start just does nothing; not worth failing for.
            let _ = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
                while self.wait(INFINITE) && tx.send(ShellEvent::Open).is_ok() {
                    wake.wake();
                }
            });
        }
    }

    fn claim(name: &str, minimized: bool) -> Instance {
        let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: NUL-terminated name, no call between CreateEventW and
        // GetLastError; the handle is kept (first copy) or closed at exit.
        unsafe {
            let h = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
            if h.is_null() || GetLastError() != ERROR_ALREADY_EXISTS {
                return Instance::First(OpenSignal(h));
            }
            // An autostart launch must not pop the running copy's window up.
            if !minimized {
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(h);
            }
        }
        Instance::Second
    }

    pub fn claim_instance(minimized: bool) -> Instance {
        claim(INSTANCE_EVENT, minimized)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_second_copy_signals_the_first_unless_it_was_started_minimized() {
            let name = format!("Local\\LaunchPilotNativeTest{}", std::process::id());
            let Instance::First(signal) = claim(&name, false) else {
                panic!("first")
            };
            assert!(!signal.wait(0));
            assert!(matches!(claim(&name, true), Instance::Second));
            assert!(!signal.wait(0), "an autostart launch must not open the window");
            assert!(matches!(claim(&name, false), Instance::Second));
            assert!(signal.wait(0));
            assert!(!signal.wait(0), "one start asks once");
        }

        #[test]
        fn the_bundled_icon_decodes() {
            let i = app_icon().unwrap();
            assert_eq!((i.width, i.height, i.rgba.len()), (32, 32, 32 * 32 * 4));
        }
    }
}
pub use win::*;

/// The app icon, for the window and the tray.
pub fn app_icon() -> Result<eframe::egui::IconData, String> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../icons/32x32.png")).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_toggles_once() {
        let (t0, window) = (Instant::now(), Duration::from_millis(500));
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut c = ClickFilter::default();
        c.down();
        assert!(c.up(at(0), window));
        c.double();
        assert!(!c.up(at(200), window));
        // Second press held longer than the double-click time.
        c.down();
        assert!(c.up(at(1000), window));
        c.double();
        assert!(!c.up(at(3000), window));
        // The release of a double-click never arrived: the next click still works.
        c.double();
        c.down();
        assert!(c.up(at(5000), window));
        // Without a double-click message, time alone decides.
        c.down();
        assert!(!c.up(at(5400), window));
        c.down();
        assert!(c.up(at(5600), window));
    }

    #[test]
    fn only_the_real_app_uses_the_installed_apps_names() {
        let names = [WINDOW_TITLE, RUN_VALUE, SETTINGS_FILE];
        let installed = ["LaunchPilot", "LaunchPilot", "settings.json"];
        for (name, installed) in names.iter().zip(installed) {
            assert_eq!(*name == installed, REAL_APP, "{name}");
        }
        assert_eq!(crate::updater::INSTALL_ENABLED, REAL_APP);
    }
}
