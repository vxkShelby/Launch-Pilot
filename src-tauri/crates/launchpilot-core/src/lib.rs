//! LaunchPilot's backend without any UI toolkit: launcher providers, the
//! command logic both front ends call, and the pure shell rules (settings
//! file, tray/toast text, the HKCU Run entry). Used by the Tauri app
//! (`src-tauri`) and the native app (`crates/launchpilot-native`).

pub mod commands;
pub mod fatal;
pub mod ini;
pub mod leftovers;
pub mod logic;
pub mod providers;
pub mod shell;
pub mod steam_common;
pub mod vdf;

/// `%APPDATA%\LaunchPilot` (crash log, settings.json).
pub fn data_dir() -> std::path::PathBuf {
    std::env::var("APPDATA")
        .map(|p| std::path::PathBuf::from(p).join("LaunchPilot"))
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

/// Appends one line to `%APPDATA%\LaunchPilot\crash.log` (best effort).
pub fn log_crash(line: &str) {
    let dir = data_dir();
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
