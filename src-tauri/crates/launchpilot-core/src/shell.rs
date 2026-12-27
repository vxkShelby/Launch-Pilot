//! Toolkit-free parts of the opt-in desktop-shell features: the persisted opt-ins in
//! `%APPDATA%\LaunchPilot\settings.json`, tray tooltip and toast text, and the
//! Windows "start with Windows" HKCU Run entry. Everything is OFF by default.

use serde::{Deserialize, Serialize};

/// Name of the HKCU Run value; the installer's product name, whose uninstaller removes it.
pub const APP_NAME: &str = "LaunchPilot";

/// Persisted opt-ins. Autostart is deliberately not stored here: the
/// registry Run entry is the source of truth.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub tray: bool,
    pub notify: bool,
}

pub const NO_APPDATA: &str = "settings not saved: the APPDATA folder is not set";

/// A missing or corrupt file means defaults (everything off).
pub fn load_from(path: &std::path::Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Write-then-rename so a crash mid-write can't leave a truncated file.
pub fn write_json_atomic<T: Serialize>(path: &std::path::Path, value: &T) -> Result<(), String> {
    let dir = path.parent().ok_or("no settings directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    // On the disk before the rename, or a power loss could leave an empty file.
    std::fs::File::create(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes).and_then(|()| f.sync_all()))
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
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

/// The user's own registry decides where launchers are and which program opens a
/// link, and any normal program of the user can change it. Started from an elevated
/// LaunchPilot, such a program would get administrator rights without a prompt.
pub fn refuse_elevated(elevated: bool) -> Result<(), String> {
    if elevated {
        return Err("LaunchPilot runs as administrator; close it, start it normally and try again".into());
    }
    Ok(())
}

/// Does LaunchPilot run as administrator? In doubt true.
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Security::{TokenElevation, TOKEN_ELEVATION};
    token_answer(TokenElevation, TOKEN_ELEVATION { TokenIsElevated: 1 }).TokenIsElevated != 0
}

/// Did UAC raise this process above the user's usual rights? False with UAC off
/// and on the built-in Administrator: there every program of the user has the
/// same rights, so what LaunchPilot starts gains nothing. In doubt true.
pub fn raised_by_uac() -> bool {
    use windows_sys::Win32::Security::{TokenElevationType, TokenElevationTypeFull};
    token_answer(TokenElevationType, TokenElevationTypeFull) == TokenElevationTypeFull
}

/// One fixed-size answer about this process's token, `doubt` if Windows gives none.
fn token_answer<T: Copy>(class: windows_sys::Win32::Security::TOKEN_INFORMATION_CLASS, doubt: T) -> T {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = std::ptr::null_mut();
    let mut answer = doubt;
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: out pointers to locals, `size` is that of `answer`; the token is
    // closed once, and only if it was opened.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return doubt;
        }
        let ok = GetTokenInformation(token, class, (&raw mut answer).cast(), size, &mut size);
        CloseHandle(token);
        if ok == 0 {
            return doubt;
        }
    }
    answer
}

/// "Start with Windows" on Windows (review M3): LaunchPilot writes and
/// deletes its own quoted value in `HKCU\...\Run` with winreg and reads the
/// checkbox state from that same value — never HKLM. The autostart plugin
/// (still used off Windows) tried HKLM first when the app ran elevated,
/// wrote the path unquoted, and its `is_enabled` also looked at HKLM.
#[cfg(windows)]
pub mod autostart {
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
        remove_hklm_entry(name, &exe).map_err(|_| {
            "an all-users startup entry (HKLM) left by an older version remains; switch it off in Task Manager under Startup apps"
                .to_string()
        })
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
