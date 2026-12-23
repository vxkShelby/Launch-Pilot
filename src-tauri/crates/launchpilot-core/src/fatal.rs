//! The message box shown before the process dies on a fatal error, shared by
//! both front ends. Release builds are GUI-subsystem processes with
//! `panic = "abort"`, so without it the window would just disappear.

/// An autostart launch (`--minimized`) happens at boot, when WebView2 creation can time out on a busy machine:
/// a startup failure is only logged, not put in a modal box for a window the user never asked to see. After
/// startup the box is shown as for any launch, since the user may have opened the window from the tray (R4 M2).
pub fn suppress_fatal_box(startup_done: bool, minimized: bool) -> bool {
    minimized && !startup_done
}

/// The text of a panic payload.
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unexpected internal error".to_string())
}

/// Native message box with the error and where the log is. Blocks until closed.
#[cfg(windows)]
pub fn show_fatal_error(message: &str) {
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
pub fn show_fatal_error(_message: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_box_is_skipped_only_during_a_minimized_startup() {
        assert!(suppress_fatal_box(false, true));
        assert!(!suppress_fatal_box(true, true));
        assert!(!suppress_fatal_box(false, false));
        assert!(!suppress_fatal_box(true, false));
    }

    #[test]
    fn panic_payloads_become_readable_text() {
        assert_eq!(panic_message(&"static"), "static");
        assert_eq!(panic_message(&String::from("owned")), "owned");
        assert_eq!(panic_message(&5u8), "unexpected internal error");
    }
}
