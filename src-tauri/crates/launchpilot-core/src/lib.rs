//! LaunchPilot's backend without any UI toolkit: launcher providers, the
//! command logic both front ends call, and the pure shell rules (settings
//! file, tray/toast text, the HKCU Run entry). Used by the Tauri app
//! (`src-tauri`) and the native app (`crates/launchpilot-native`).

pub mod art;
pub mod commands;
pub mod fatal;
pub mod ini;
pub mod leftovers;
pub mod logic;
pub mod providers;
pub mod shell;
pub mod steam_common;
pub mod vdf;

/// `%APPDATA%\LaunchPilot` (crash log, settings.json). `None` without a usable
/// `APPDATA`: nothing is written then, instead of into the working directory
/// (System32 for an autostart, review R11 L8).
pub fn data_dir() -> Option<std::path::PathBuf> {
    data_dir_in(std::env::var_os("APPDATA")?.into())
}

fn data_dir_in(appdata: std::path::PathBuf) -> Option<std::path::PathBuf> {
    appdata.is_absolute().then(|| appdata.join("LaunchPilot"))
}

/// Appends one line to `%APPDATA%\LaunchPilot\crash.log` (best effort).
pub fn log_crash(line: &str) {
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

#[cfg(test)]
mod tests {
    #[test]
    fn data_dir_is_never_relative() {
        assert_eq!(super::data_dir_in("C:\\A".into()), Some("C:\\A\\LaunchPilot".into()));
        assert_eq!(super::data_dir_in("".into()), None);
        assert_eq!(super::data_dir_in("rel".into()), None);
    }
}
