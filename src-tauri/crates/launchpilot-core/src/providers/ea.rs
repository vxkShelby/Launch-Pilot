// EA app (EA Desktop) provider.
//
// Detection: HKLM\SOFTWARE\WOW6432Node\Electronic Arts\EA Desktop\ClientPath,
// verified against a real local install.
//
// Enumeration: the standard Windows uninstall registry
// (HKLM\...\CurrentVersion\Uninstall, both the native and WOW6432Node views),
// filtered to entries whose Publisher is EA. This replaced an earlier
// attempt that only read HKLM\SOFTWARE\WOW6432Node\EA Games\<Name> — that
// key turned out to only cover EA's newer per-title registration scheme.
// A real install of The Sims 4 on this machine registers instead under the
// legacy HKLM\SOFTWARE\WOW6432Node\Origin Games\<contentId> scheme, which
// has no usable per-entry fields (just a default value with the game name).
// The uninstall registry is what both schemes have in common — verified
// live: it lists Battlefield 6, The Sims 4, and the EA app launcher itself
// (excluded by name), each with a real DisplayVersion.
//
// Live update-in-progress detection: verified against a real, currently
// running Battlefield 6 update on this machine. EA Desktop stages package
// updates under %ProgramData%\EA Desktop\InstallData\<Game>\<component>\ —
// files at rest are .eacrc/.eacd/.eaa/.eajrn; a *.tmp file only appears in
// one of those component subfolders while a download/apply is active
// (confirmed: it was present mid-update, its containing folder pattern is
// `dlc-Origin.SFT.*` or `base-Origin.SFT.*`). The <Game> folder name is the
// DisplayName with trademark/registered symbols stripped — also verified
// live ("Battlefield 6" folder vs. "Battlefield™ 6" registry DisplayName).
// This ties the signal to a specific game via its own install folder,
// unlike EA's log file (EADesktop.log's installedStatus=[Active] lines are
// keyed by EA's internal baseSlug/softwareId, which has no verified mapping
// back to a DisplayName) — so the .tmp check is the one used here.
//
// Bug fix, verified live: the .tmp file's mere *presence* is not "active
// right now" — pausing a download in EA Desktop leaves the same partial
// .tmp file sitting on disk untouched, so the old presence-only check kept
// reporting "Updating" forever. Confirmed on this machine: pausing
// Battlefield 6's update left deps.tmp in place with its LastWriteTime
// frozen at the pause moment. Fixed by splitting the one real signal into
// two states instead of collapsing a paused download into "Unknown": a
// .tmp file written in the last 10 seconds means a download is actively
// streaming bytes right now (Updating); a .tmp file that exists but is
// stale means an update was started and is sitting there incomplete —
// paused or stalled, not finished — which is exactly what UpdateAvailable
// means elsewhere in this app (pending, not yet done).
//
// Update status otherwise: DisplayVersion is the *installed* version, not
// something we can compare against a "latest available" — there's no local
// field for that. Honest Unknown when no .tmp exists at all.
use super::{Game, LauncherProvider, UpdateStatus};
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

const UNINSTALL_KEYS: [&str; 2] = [
    "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
    "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
];

pub struct EaProvider;

/// Steam's own uninstall entry of a game it installed, also of EA's games. The
/// EA app's games have a GUID here; the Steam copy has its row under Steam.
fn is_steam_entry(key_name: &str) -> bool {
    key_name.starts_with("Steam App ")
}

/// `EstimatedSize` (KB) -> bytes; 0 means "not recorded", not "empty game".
fn estimated_size_bytes(kb: u32) -> Option<u64> {
    (kb != 0).then(|| u64::from(kb) * 1024)
}

impl EaProvider {
    /// Real local signal: a *.tmp staging file in the game's InstallData
    /// folder means a download/apply is pending. Whether it's actively
    /// streaming right now (Updating) or sitting there paused/stalled
    /// (UpdateAvailable) is told apart by how recently it was written to.
    fn update_status_from_tmp(display_name: &str) -> UpdateStatus {
        let Ok(program_data) = std::env::var("ProgramData") else {
            return UpdateStatus::Unknown;
        };
        let folder_name: String = display_name.chars().filter(|c| *c != '\u{2122}' && *c != '\u{00AE}').collect();
        let install_data = std::path::PathBuf::from(program_data)
            .join("EA Desktop\\InstallData")
            .join(folder_name.trim());

        const ACTIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);
        Self::status_from_install_data(&install_data, ACTIVE_WINDOW)
    }

    fn status_from_install_data(install_data: &std::path::Path, active_window: std::time::Duration) -> UpdateStatus {
        let Ok(components) = std::fs::read_dir(install_data) else {
            return UpdateStatus::Unknown;
        };

        let mut found_pending = false;
        for component in components.flatten() {
            let Ok(files) = std::fs::read_dir(component.path()) else {
                continue;
            };
            for f in files.flatten() {
                if f.path().extension().and_then(|e| e.to_str()) != Some("tmp") {
                    continue;
                }
                found_pending = true;
                if super::is_recently_modified(&f.path(), active_window) {
                    return UpdateStatus::Updating;
                }
            }
        }
        if found_pending {
            UpdateStatus::UpdateAvailable
        } else {
            UpdateStatus::Unknown
        }
    }
}

impl LauncherProvider for EaProvider {
    fn id(&self) -> &'static str {
        "ea"
    }

    fn display_name(&self) -> &'static str {
        "EA app"
    }

    fn detect(&self) -> bool {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        hklm.open_subkey("SOFTWARE\\WOW6432Node\\Electronic Arts\\EA Desktop").is_ok()
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let mut games = Vec::new();
        let mut seen_names = std::collections::HashSet::new();

        for uninstall_path in UNINSTALL_KEYS {
            let Ok(uninstall_key) = hklm.open_subkey(uninstall_path) else {
                continue;
            };
            for subkey_name in uninstall_key.enum_keys().flatten().filter(|k| !is_steam_entry(k)) {
                let Ok(entry) = uninstall_key.open_subkey(&subkey_name) else {
                    continue;
                };
                let publisher: String = entry.get_value("Publisher").unwrap_or_default();
                if !publisher.contains("Electronic Arts") {
                    continue;
                }
                let name: String = entry.get_value("DisplayName").unwrap_or_default();
                if name.is_empty() || name == "EA app" || !seen_names.insert(name.clone()) {
                    continue;
                }
                let version: Option<String> = entry.get_value("DisplayVersion").ok();
                let status = Self::update_status_from_tmp(&name);
                // Uninstall-key `EstimatedSize` is in KB (DWORD), written by
                // the installer — read on this machine: The Sims 4 =
                // 27546144, Battlefield 6 = 58884928. Approximate: it can
                // drift after patches, so the frontend should label it so.
                let size_bytes = entry.get_value::<u32, _>("EstimatedSize").ok().and_then(estimated_size_bytes);

                games.push(Game {
                    launcher: "ea",
                    id: subkey_name.trim_matches(|c| c == '{' || c == '}').to_string(),
                    name,
                    installed_build: version,
                    status,
                    size_bytes,
                    ..Game::default()
                });
            }
        }
        Ok(games)
    }

    // Verified live on this machine: HKLM\...\EA Desktop\ClientPath resolves
    // to "...\EA Desktop\EADesktop.exe", and `tasklist` while the client was
    // actually running showed exactly that image name.
    fn process_names(&self) -> &'static [&'static str] {
        &["EADesktop.exe"]
    }

    fn icon_source(&self) -> Option<std::path::PathBuf> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let path: String = hklm
            .open_subkey("SOFTWARE\\WOW6432Node\\Electronic Arts\\EA Desktop")
            .ok()?
            .get_value("ClientPath")
            .ok()?;
        Some(std::path::PathBuf::from(path))
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        super::open_uri("origin2://")
    }

    // Real, exact per-game icon: the same uninstall registry entries this
    // provider already reads carry a real DisplayIcon field — verified
    // live for both installed games ("X:\Origin\The Sims 4\Game\Bin\
    // TS4_x64.exe", "X:\Origin\Battlefield 6\bf6.exe"), sometimes quoted
    // and/or with a trailing ",<icon index>" that isn't part of the path.
    fn game_icon_source(&self, game_id: &str) -> Option<std::path::PathBuf> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        for uninstall_path in UNINSTALL_KEYS {
            let Ok(uninstall_key) = hklm.open_subkey(uninstall_path) else {
                continue;
            };
            for subkey_name in uninstall_key.enum_keys().flatten() {
                if subkey_name.trim_matches(|c| c == '{' || c == '}') != game_id {
                    continue;
                }
                let Ok(entry) = uninstall_key.open_subkey(&subkey_name) else {
                    continue;
                };
                let icon: String = entry.get_value("DisplayIcon").ok()?;
                return Some(std::path::PathBuf::from(display_icon_path(&icon)));
            }
        }
        None
    }

    // Same real exe path already resolved for the game's icon — no separate
    // launch-target heuristic.
    // `spawn_exe` starts it in the exe's own folder and refuses a
    // `DisplayIcon` that isn't an .exe (it is an icon reference and could
    // point at an .ico or installer).
    fn launch(&self, game_id: &str) -> Result<(), String> {
        let path = self.game_icon_source(game_id).ok_or("no verified exe path for this game")?;
        super::spawn_exe(&path, None)
    }

    fn supports_launch(&self) -> bool {
        true
    }
}

/// `DisplayIcon` -> file path: drop a trailing `,<icon index>` first, then
/// surrounding quotes, so `"X:\g\game.exe",0` works as well as the quoted
/// and bare forms seen on the reference machine.
fn display_icon_path(icon: &str) -> &str {
    let icon = icon.trim();
    let path = match icon.rsplit_once(',') {
        Some((p, index)) if index.trim().parse::<i32>().is_ok() => p,
        _ => icon,
    };
    path.trim().trim_matches('"')
}

#[cfg(test)]
mod tests {
    use super::{display_icon_path, estimated_size_bytes, is_steam_entry, EaProvider, UpdateStatus};

    #[test]
    fn a_game_installed_by_steam_is_not_an_ea_app_game() {
        assert!(is_steam_entry("Steam App 1172470"));
        // The Sims 4 and the EA app as registered on the reference machine.
        assert!(!is_steam_entry("{48EBEBBF-B9F8-4520-A3CF-89A730721917}"));
        assert!(!is_steam_entry("Steam"));
    }

    #[test]
    fn ea_tmp_file_age_decides_the_status() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("launchpilot_test_ea_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("comp")).unwrap();
        let status = |secs| EaProvider::status_from_install_data(&dir, Duration::from_secs(secs));
        std::fs::write(dir.join("comp").join("a.dat"), "x").unwrap();
        let no_tmp = status(3600);
        std::fs::write(dir.join("comp").join("a.tmp"), "x").unwrap();
        let fresh = status(3600);
        let stalled = status(0);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(no_tmp, UpdateStatus::Unknown);
        assert_eq!(fresh, UpdateStatus::Updating);
        assert_eq!(stalled, UpdateStatus::UpdateAvailable);
        assert_eq!(status(3600), UpdateStatus::Unknown); // folder gone
    }

    #[test]
    fn display_icon_quoted_and_or_indexed() {
        assert_eq!(display_icon_path("\"X:\\g\\game.exe\",0"), "X:\\g\\game.exe");
        assert_eq!(
            display_icon_path("\"X:\\Origin\\Battlefield 6\\bf6.exe\""),
            "X:\\Origin\\Battlefield 6\\bf6.exe"
        );
        assert_eq!(display_icon_path("X:\\g\\game.exe,-101"), "X:\\g\\game.exe");
        assert_eq!(display_icon_path("X:\\g,h\\game.exe"), "X:\\g,h\\game.exe");
    }

    #[test]
    fn estimated_size_kb_converts_to_bytes_and_zero_is_unknown() {
        assert_eq!(estimated_size_bytes(27546144), Some(27546144 * 1024)); // The Sims 4, as read locally
        assert_eq!(estimated_size_bytes(0), None);
    }
}
