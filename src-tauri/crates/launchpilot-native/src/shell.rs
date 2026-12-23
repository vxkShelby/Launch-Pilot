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

/// Ids of the unshipped preview. They differ from the installed Tauri app's on
/// purpose, so trying the preview never takes over the app's "Start with
/// Windows" entry or its single-instance slot. The bridge release must switch
/// `RUN_VALUE` to `launchpilot_core::shell::APP_NAME`
/// (docs/native-updater-migration.md).
pub const RUN_VALUE: &str = "LaunchPilotNativePreview";
const INSTANCE_EVENT: &str = "Local\\LaunchPilotNativePreview";
/// Toasts need an AppUserModelID that a Start menu shortcut carries: this is the
/// one the Tauri installer registers. Without that install, Windows may drop them.
const APP_USER_MODEL_ID: &str = "dev.mmedv.launchpilot";

/// Asked for from outside the window: tray, toast click, second launch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShellEvent {
    Open,
    /// Left click on the tray icon: hide a visible window, else open it.
    Toggle,
    Refresh,
    Quit,
}

/// The desktop side effects `App` may ask for.
pub trait Shell {
    /// Adds or removes the tray icon; doing so twice is fine.
    fn show_tray(&mut self, on: bool, tooltip: &str) -> Result<(), String>;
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

const NOT_IN_DEMO: &str = "not available in a test run";

mod win {
    use super::*;
    use eframe::egui;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, OnceLock};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, SetEvent, WaitForSingleObject, INFINITE};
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
        tx: Sender<ShellEvent>,
        wake: Arc<Waker>,
    }

    impl RealShell {
        /// Create once per process: tray-icon keeps one event handler for good.
        pub fn new(tx: Sender<ShellEvent>, wake: Arc<Waker>) -> Self {
            let (t, w) = (tx.clone(), wake.clone());
            TrayIconEvent::set_event_handler(Some(move |ev| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    let _ = t.send(ShellEvent::Toggle);
                    w.wake();
                }
            }));
            let (t, w) = (tx.clone(), wake.clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
                let event = match ev.id.as_ref() {
                    "open" => ShellEvent::Open,
                    "refresh" => ShellEvent::Refresh,
                    "quit" => ShellEvent::Quit,
                    _ => return,
                };
                let _ = t.send(event);
                w.wake();
            })));
            RealShell { tray: None, tx, wake }
        }
    }

    impl Shell for RealShell {
        fn show_tray(&mut self, on: bool, tooltip: &str) -> Result<(), String> {
            if !on {
                self.tray = None;
                return Ok(());
            }
            if self.tray.is_some() {
                return Ok(());
            }
            // The Tauri app's "Update all…" is missing: this front end has no Update all.
            let item = |id: &str, text: &str| MenuItem::with_id(id, text, true, None);
            let menu = Menu::with_items(&[
                &item("open", "Open LaunchPilot"),
                &item("refresh", "Refresh now"),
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
            Ok(())
        }
        fn tray_exists(&self) -> bool {
            self.tray.is_some()
        }
        fn set_tooltip(&mut self, tooltip: &str) {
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
            launchpilot_core::shell::save(settings)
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
