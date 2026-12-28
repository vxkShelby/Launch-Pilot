// Ubisoft Connect provider.
//
// Detection: HKLM\SOFTWARE\WOW6432Node\Ubisoft\Launcher\InstallDir, verified
// against a real local install.
//
// Enumeration: no Ubisoft game is installed on this machine to verify
// end-to-end, so this is CORROBORATED via real third-party open-source code
// — Playnite's UplayLibrary (github.com/JosefNemec/PlayniteExtensions,
// source/Libraries/UplayLibrary/Uplay.cs) reads exactly
// HKLM\SOFTWARE\ubisoft\Launcher\Installs\<id>\InstallDir per installed
// game, the same registry shape this file's detect() already confirmed
// exists (empty, but present, on this machine). Playnite additionally
// resolves display names from a protobuf-framed YAML cache
// (cache\configuration\configurations); that byte layout was only observed
// once by hand here, not confirmed stable/documented enough to parse with
// confidence, so this provider takes the more honest simpler path: the
// game's own install folder name as the display name (e.g. InstallDir
// `...\Assassins Creed Valhalla` -> "Assassins Creed Valhalla"). Less
// polished than the catalog title, but it's real data, not a guess.
//
// Update status: no local field indicates a pending/active update for a
// specific game — honest Unknown, same as Epic/GOG.
//
// Steam-installed Ubisoft games: REAL, verified live on this machine.
// Several Ubisoft-published games bought on Steam (Far Cry 3, Rainbow Six
// Siege, Riders Republic, The Settlers: New Allies, Avatar: Frontiers of
// Pandora) never populate this file's own HKLM\...\Installs\<id>\InstallDir
// key — Steam runs Ubisoft's installer silently via its own InstallScript
// mechanism, which instead writes to HKCU\SOFTWARE\Ubisoft\Launcher\Installs
// (verified populated on this machine, 8 entries, InstallState=1 each) with
// no InstallDir or name field at all — so that HKCU key alone can't name a
// game either. What every one of those five real installs DOES ship, inside
// its own Steam install folder, is a real `UbisoftConnectInstaller.exe` (and
// often a matching `.vdf` install-script) — confirmed present on this
// machine in each of the five folders. So instead of the unusable HKCU id,
// this scans Steam's own library folders (same libraryfolders.vdf +
// appmanifest_*.acf format steam.rs already parses) for that installer
// file's presence, and reports the game using Steam's own verified name.
use super::{Game, LauncherProvider, UpdateStatus};
use crate::steam_common;
use crate::vdf;
use std::path::PathBuf;
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

pub struct UbisoftProvider;

/// Called only when the process snapshot already shows `upc.exe` or
/// `UbisoftConnect.exe`. `None` (PowerShell blocked, failed or timed out) or
/// an empty answer falls back to that snapshot (running) instead of
/// reporting "not running" while the client is up (review M4). Otherwise:
/// running unless every command line is the tray helper's.
fn running_from_command_lines(output: Option<&str>) -> bool {
    let lines: Vec<&str> = output.unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).collect();
    lines.is_empty() || lines.iter().any(|line| !line.contains("-upc_desktop_mode"))
}

/// The Ubisoft row of a game that Steam installed and lists too.
fn steam_row(appid: &str, name: &str) -> Game {
    Game {
        launcher: "ubisoft",
        id: format!("steam-{appid}"),
        name: name.to_string(),
        status: UpdateStatus::Unknown,
        status_reason: Some(
            "Ubisoft Connect's local files do not say; this game was installed through Steam, so its update status is on its Steam row"
                .into(),
        ),
        ..Game::default()
    }
}

impl UbisoftProvider {
    fn steam_path() -> Option<PathBuf> {
        steam_common::steam_path()
    }

    fn library_paths(steam_path: &std::path::Path) -> Vec<PathBuf> {
        steam_common::library_paths(steam_path)
    }

    /// Steam-installed games that ship Ubisoft's own installer in their
    /// install folder — the real signal a Steam copy also needs Ubisoft
    /// Connect, since Ubisoft's own registry doesn't name these installs.
    /// Uses the manifest list the Steam provider parsed in the same refresh
    /// (`steam_common::manifests`, review L7) instead of re-reading them.
    fn steam_ubisoft_games() -> Vec<Game> {
        let mut games = Vec::new();
        for m in steam_common::manifests().iter() {
            let (Some(appid), Some(name), Some(installdir)) = (m.get("appid"), m.get("name"), m.get("installdir")) else {
                continue;
            };
            let Some(game_dir) = steam_common::game_dir(&m.steamapps, installdir) else {
                continue;
            };
            let has_ubisoft_installer =
                game_dir.join("UbisoftConnectInstaller.exe").exists() || game_dir.join("UbisoftConnectInstaller.vdf").exists();
            if !has_ubisoft_installer {
                continue;
            }
            games.push(steam_row(appid, name));
        }
        steam_common::unique_rows(games)
    }

    /// Re-finds a Steam-installed game's own install folder by appid, for
    /// icon lookup — same library-scan logic as `steam_ubisoft_games`,
    /// factored out since icon lookup only needs the one game, not a list.
    fn steam_game_dir(appid: &str) -> Option<PathBuf> {
        let steam_path = Self::steam_path()?;
        for library in Self::library_paths(&steam_path) {
            let manifest = library.join("steamapps").join(format!("appmanifest_{appid}.acf"));
            let Ok(content) = super::read_text_capped(&manifest) else {
                continue;
            };
            let Some(root) = vdf::parse(&content) else {
                continue;
            };
            let Some(installdir) = root
                .get("AppState")
                .and_then(|v| v.as_block())
                .and_then(|s| s.get("installdir"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            return steam_common::game_dir(&library.join("steamapps"), installdir);
        }
        None
    }
}

impl LauncherProvider for UbisoftProvider {
    fn id(&self) -> &'static str {
        "ubisoft"
    }

    fn display_name(&self) -> &'static str {
        "Ubisoft Connect"
    }

    fn detect(&self) -> bool {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        hklm.open_subkey("SOFTWARE\\WOW6432Node\\Ubisoft\\Launcher").is_ok()
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let Ok(installs_key) = hklm.open_subkey("SOFTWARE\\WOW6432Node\\Ubisoft\\Launcher\\Installs") else {
            return Ok(Vec::new());
        };

        let mut games = Vec::new();
        for id in installs_key.enum_keys().flatten() {
            let Ok(game_key) = installs_key.open_subkey(&id) else {
                continue;
            };
            let Ok(install_dir) = game_key.get_value::<String, _>("InstallDir") else {
                continue;
            };
            // The key can outlive the game. Only a folder that is provably gone hides the row: an
            // absent drive or a share is not asked about.
            if super::is_local_drive_path(&install_dir) && !std::path::Path::new(&install_dir).exists() {
                continue;
            }
            let name = std::path::Path::new(&install_dir)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(&id)
                .to_string();

            games.push(Game {
                launcher: "ubisoft",
                id,
                name,
                installed_build: None,
                status: UpdateStatus::Unknown,
                ..Game::default()
            });
        }

        let mut seen_names: std::collections::HashSet<String> = games.iter().map(|g| g.name.clone()).collect();
        for game in Self::steam_ubisoft_games() {
            if seen_names.insert(game.name.clone()) {
                games.push(game);
            }
        }
        Ok(games)
    }

    // process_names() alone can't tell "genuinely open" from "backgrounded
    // tray helper" for upc.exe (verified live via a raw Win32 EnumWindows
    // dump — both cases produce the same hidden-window-with-a-title shape).
    // is_running() below replaces that generic check with a real signal
    // found by inspecting Task Manager's own "Command line" column: a
    // background-only upc.exe process is launched with a `-upc_desktop_mode`
    // flag (verified live: `"X:\Ubisoft Game Launcher\upc.exe"
    // -upc_desktop_mode` shown for the resident tray helper). A genuinely
    // user-opened client doesn't carry that flag.
    fn process_names(&self) -> &'static [&'static str] {
        &[]
    }

    fn is_running(&self) -> Option<bool> {
        // No client process at all: answer from the process snapshot without
        // starting PowerShell/WMI.
        let running = super::running_process_names();
        if running.is_empty() {
            return None; // the list could not be read
        }
        if !running.contains("upc.exe") && !running.contains("ubisoftconnect.exe") {
            return Some(false);
        }
        // The user's environment variables decide what PowerShell loads.
        if crate::shell::raised_by_uac() {
            return None;
        }
        let mut command = std::process::Command::new(super::powershell_exe());
        command
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg("Get-CimInstance Win32_Process -Filter \"Name='upc.exe' OR Name='UbisoftConnect.exe'\" | Select-Object -ExpandProperty CommandLine");
        // A stuck WMI service would otherwise hold this refresh forever.
        let text = super::run_with_timeout(command, std::time::Duration::from_secs(5));
        Some(running_from_command_lines(text.as_deref()))
    }

    fn icon_source(&self) -> Option<PathBuf> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let install_dir: String = hklm
            .open_subkey("SOFTWARE\\WOW6432Node\\Ubisoft\\Launcher")
            .ok()?
            .get_value("InstallDir")
            .ok()?;
        Some(PathBuf::from(install_dir).join("UbisoftConnect.exe"))
    }

    // Same disclosed "largest/matching exe in the install folder" heuristic
    // as Steam, since neither native Ubisoft installs (InstallDir only) nor
    // the Steam-cross-detected ones (installdir from Steam's own manifest)
    // give an exact exe filename the way GOG's/EA's registries do.
    fn game_icon_source(&self, game_id: &str) -> Option<PathBuf> {
        if let Some(appid) = game_id.strip_prefix("steam-") {
            return super::find_main_exe(&Self::steam_game_dir(appid)?);
        }
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let install_dir: String = hklm
            .open_subkey("SOFTWARE\\WOW6432Node\\Ubisoft\\Launcher\\Installs")
            .ok()?
            .open_subkey(game_id)
            .ok()?
            .get_value("InstallDir")
            .ok()?;
        super::find_main_exe(&PathBuf::from(install_dir))
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        super::open_uri("uplay://")
    }

    // Steam-cross-detected games (steam-{appid}) are launched the same way
    // steam.rs now launches every Steam game: steam://rungameid/<appid>,
    // Valve's own documented protocol (same one Steam's store-page "Play"
    // button uses), so Steam itself resolves the real launch target instead
    // of LaunchPilot guessing one via find_main_exe. This replaces an
    // earlier exe-spawn approach that crashed live for a Steam-cross-
    // detected-style manifest (3DMark, reproduced on this machine — see
    // steam.rs): a game whose manifest carries "InstallScripts" has no
    // single main exe, and the heuristic picked a Steam-invoked setup stub
    // that crashes standalone. rungameid hands that entirely to Steam, so
    // no InstallScripts guard is needed here anymore. Native Ubisoft
    // installs (InstallDir from Ubisoft's own registry, not Steam's) don't
    // go through Steam at all, so that branch is untouched.
    fn launch(&self, game_id: &str) -> Result<(), String> {
        if let Some(appid) = game_id.strip_prefix("steam-") {
            let appid = super::uri_safe_id(appid)?;
            return super::open_uri(&format!("steam://rungameid/{appid}"));
        }
        // find_main_exe guess: never elevated (review L2).
        let path = self.game_icon_source(game_id).ok_or("no verified exe path for this game")?;
        super::spawn_guessed_exe(&path)
    }

    fn supports_launch(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::running_from_command_lines as r;

    #[test]
    fn failed_or_empty_query_falls_back_to_the_process_snapshot() {
        assert!(r(None));
        assert!(r(Some("")));
        assert!(r(Some("\r\n  \r\n")));
    }

    #[test]
    fn tray_helper_only_is_not_running() {
        assert!(!r(Some("\"X:\\Ubisoft Game Launcher\\upc.exe\" -upc_desktop_mode\r\n")));
        assert!(r(Some("\"X:\\U\\upc.exe\" -upc_desktop_mode\r\n\"X:\\U\\UbisoftConnect.exe\"\r\n")));
    }

    #[test]
    fn a_game_installed_through_steam_points_to_its_steam_row() {
        let g = super::steam_row("10", "Made Up");
        assert_eq!((g.id.as_str(), g.status), ("steam-10", crate::providers::UpdateStatus::Unknown));
        let why = g.status_reason.unwrap();
        assert!(
            why.contains("Ubisoft Connect's local files do not say") && why.contains("Steam row"),
            "{why}"
        );
    }
}
