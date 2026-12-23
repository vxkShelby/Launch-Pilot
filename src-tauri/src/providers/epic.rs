// Epic Games Launcher provider.
//
// Detection: HKLM\SOFTWARE\WOW6432Node\Epic Games\EpicGamesLauncher exists
// (written by the installer).
// Enumeration: %ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item —
// one flat JSON file per installed item. Verified against a real local
// install: fields used here (DisplayName, AppName, InstallSize,
// AppVersionString, bIsApplication) all present and populated as expected.
// Non-game items (engine installs, plugins) show bIsApplication=false, which
// is how we filter them out.
//
// Live update-in-progress detection: REAL field, verified live on this
// machine — every .item file (checked all 3 present here: an Unreal Engine
// install plus its Fab/Quixel plugin components) carries a top-level
// `bIsIncompleteInstall` boolean, currently false on all of them (nothing
// mid-download right now). This is Epic's own explicit flag, not an
// inferred one — independently corroborated by a third-party writeup of the
// same .item schema (jayd.ml/games/2020/05/16/epic-games-store-steam-libraries.html),
// which documents both `bIsIncompleteInstall` and `StagingLocation` (the
// folder Epic stages an active download's chunks into — verified live here
// too, e.g. "V:\UE_5.8\.egstore/bps").
//
// Same caveat the EA provider already hit and fixed (see ea.rs): the flag
// alone only means an install/update was started and hasn't finished —
// that covers a paused or abandoned download too, not just one actively
// streaming bytes right now. No installed item here has ever been left
// mid-download, so that distinction can't be observed live end-to-end; the
// same recency check ea.rs verified live is applied defensively — only a
// StagingLocation with a file written in the last few seconds counts as
// Updating. bIsIncompleteInstall=true with no recent write stays Unknown
// rather than guessing at a pending-but-not-active state (no evidence Epic's
// schema distinguishes one), which also keeps this within the task's
// Updating-only scope, not a fabricated UpdateAvailable.
//
// Update status otherwise: no field gives "latest available version" for a
// specific game — honest Unknown, same as before.
use super::{Game, LauncherProvider, UpdateStatus};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct EpicItem {
    #[serde(rename = "DisplayName")]
    display_name: String,
    #[serde(rename = "AppName")]
    app_name: String,
    #[serde(rename = "AppVersionString")]
    app_version: String,
    #[serde(rename = "InstallSize")]
    install_size: Option<u64>,
    #[serde(rename = "bIsApplication")]
    is_application: bool,
    // Both defaulted rather than required: only the 3 manifests on this
    // machine were verified to carry them (CORROBORATED elsewhere, not an
    // official Epic schema doc) — an older/different manifest missing either
    // field should fall back to the prior "Unknown, still listed" behavior,
    // not silently drop the whole game from the list.
    #[serde(rename = "bIsIncompleteInstall", default)]
    is_incomplete_install: bool,
    #[serde(rename = "StagingLocation", default)]
    staging_location: String,
}

pub struct EpicProvider;

impl EpicProvider {
    fn manifests_dir(&self) -> Option<PathBuf> {
        let program_data = std::env::var("ProgramData").ok()?;
        Some(PathBuf::from(program_data).join("Epic\\EpicGamesLauncher\\Data\\Manifests"))
    }

    /// True if any file directly under `staging_location` was written in the
    /// last few seconds — the same "is it actively streaming bytes right
    /// now" recency check ea.rs uses for its .tmp staging files, applied
    /// here since Epic's own bIsIncompleteInstall flag doesn't by itself
    /// distinguish "downloading right now" from "started once, now stalled."
    fn is_actively_staging(staging_location: &str) -> bool {
        // Read from a manifest file: only a local drive path is scanned, never
        // a UNC/network location (which would open an SMB connection).
        if !super::is_local_drive_path(staging_location) {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(staging_location) else {
            return false;
        };
        const ACTIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);
        entries.flatten().any(|e| super::is_recently_modified(&e.path(), ACTIVE_WINDOW))
    }
}

impl LauncherProvider for EpicProvider {
    fn id(&self) -> &'static str {
        "epic"
    }

    fn display_name(&self) -> &'static str {
        "Epic Games"
    }

    fn detect(&self) -> bool {
        // Seen on one real install: the key lives in the 64-bit view
        // (HKLM\SOFTWARE\Epic Games\EpicGamesLauncher) and the WOW6432Node one
        // is absent. The old code checked only WOW6432Node, so that install
        // showed "not found" despite 6 manifests. Other installs may differ,
        // so both views are accepted.
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        [
            "SOFTWARE\\Epic Games\\EpicGamesLauncher",
            "SOFTWARE\\WOW6432Node\\Epic Games\\EpicGamesLauncher",
        ]
        .iter()
        .any(|key| hklm.open_subkey(key).is_ok())
            // The newer launcher may not write that key (unknown); its data folder
            // alone still shows the section, so the format error below is visible.
            || eglv2_dir().is_some_and(|d| d.is_dir())
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let dir = self.manifests_dir().ok_or("Epic Games not installed")?;
        read_manifests(&dir, eglv2_dir().as_deref())
    }

    // Process name not observed running here. CORROBORATED: its own installer registers the process as
    // "EpicGamesLauncher.exe" — the same name Epic uses in its own
    // launcher's window title and multiple third-party tools (e.g.
    // Legendary's Windows helper scripts) match against.
    fn process_names(&self) -> &'static [&'static str] {
        &["EpicGamesLauncher.exe"]
    }

    // Epic has no verified update-only trigger. The previous implementation
    // used `com.epicgames.launcher://apps/<id>?action=launch&silent=true`,
    // which is a *launch* action — it would have started the game under an
    // "update" label. Removed: a per-game id now returns an honest Err, and
    // `supports_update()` is false so the frontend does not offer the action.
    // The launcher-level call (empty id, the "Open" button) starts the Epic
    // client from the command registered for its own URI scheme (read from
    // HKCR\com.epicgames.launcher\shell\open\command — present on the
    // reference machine as `"<...>\EpicGamesLauncher.exe" %1`).
    //
    // Left unused on purpose: each .item's `PendingManifestPath`. Checked on
    // the reference machine: it is populated on every item, including ones
    // with nothing queued (all `bIsIncompleteInstall=false`), and the file it
    // points at does not exist — so it is not an "update pending" signal.
    fn trigger_update(&self, game_id: &str) -> Result<(), String> {
        if !game_id.is_empty() {
            return Err("Epic Games has no update-only trigger; open the Epic Games Launcher to update this game".to_string());
        }
        let exe = Self::client_exe().ok_or("Epic Games Launcher not found")?;
        super::spawn_exe(&exe, None)
    }

    fn supports_update(&self) -> bool {
        false
    }
}

impl EpicProvider {
    /// Client exe from the `com.epicgames.launcher` URI handler registration.
    fn client_exe() -> Option<PathBuf> {
        let hkcr = winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT);
        let command: String = hkcr
            .open_subkey("com.epicgames.launcher\\shell\\open\\command")
            .ok()?
            .get_value("")
            .ok()?;
        exe_from_command(&command)
    }
}

/// Data folder of the newer Epic Games Launcher (0.127.0+). CITED only
/// (Playnite issue #4448): it reportedly keeps installs in
/// `installations.jsonl` here and drops the `.item` manifests. No such
/// install was available, so this path is only used to detect the switch.
fn eglv2_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("com.epicgames.eglv2"))
}

const NEW_FORMAT_ERROR: &str = "Epic changed its library format; LaunchPilot cannot read it yet";

/// Reads the `.item` manifests in `dir`. When there are none but the newer
/// launcher's data folder exists, reports that instead of an empty list
/// (which would read as "no games installed"). The new format is never parsed.
fn read_manifests(dir: &Path, eglv2: Option<&Path>) -> Result<Vec<Game>, String> {
    let item_files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("item"))
                .collect()
        })
        .unwrap_or_default();
    // installations.jsonl lives inside this folder, so the folder check covers it.
    if item_files.is_empty() && eglv2.is_some_and(Path::is_dir) {
        return Err(NEW_FORMAT_ERROR.to_string());
    }

    let mut games = Vec::new();
    for path in item_files {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(item) = serde_json::from_str::<EpicItem>(&content) else {
            continue;
        };
        if !item.is_application {
            continue;
        }
        let status = if item.is_incomplete_install && EpicProvider::is_actively_staging(&item.staging_location) {
            UpdateStatus::Updating
        } else {
            UpdateStatus::Unknown
        };
        games.push(Game {
            launcher: "epic",
            id: item.app_name,
            name: item.display_name,
            installed_build: Some(item.app_version),
            status,
            size_bytes: item.install_size,
            ..Game::default()
        });
    }
    Ok(games)
}

/// First token of a registry shell command: the quoted path, or the text up
/// to the first space when unquoted.
pub(super) fn exe_from_command(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let exe = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        command.split_whitespace().next()?
    };
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_from_command_handles_quoted_and_unquoted() {
        // Shape read from this machine's registry.
        assert_eq!(
            exe_from_command("\"X:\\Epic Games\\Launcher\\Portal\\Binaries\\Win64\\EpicGamesLauncher.exe\" %1"),
            Some(PathBuf::from(
                "X:\\Epic Games\\Launcher\\Portal\\Binaries\\Win64\\EpicGamesLauncher.exe"
            ))
        );
        assert_eq!(exe_from_command("C:\\x\\a.exe %1"), Some(PathBuf::from("C:\\x\\a.exe")));
        assert_eq!(exe_from_command(""), None);
    }

    #[test]
    fn unc_or_relative_staging_location_is_never_scanned() {
        for bad in ["", "\\\\host\\share", "//host/share", "\\\\?\\C:\\x", "relative\\bps", "C:rel"] {
            assert!(!EpicProvider::is_actively_staging(bad), "{bad:?}");
            assert!(!crate::providers::is_local_drive_path(bad), "{bad:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn system_drive_path_counts_as_local() {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        assert!(crate::providers::is_local_drive_path(&format!("{sys}\\Windows")));
    }

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_epic_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const GAME_ITEM: &str = r#"{"DisplayName":"Some Game","AppName":"abc","AppVersionString":"1.0","InstallSize":5,"bIsApplication":true}"#;

    #[test]
    fn new_launcher_folder_without_item_files_is_an_error_not_an_empty_list() {
        let root = make_temp_dir("newfmt");
        let manifests = root.join("Manifests");
        let eglv2 = root.join("com.epicgames.eglv2");
        std::fs::create_dir_all(&eglv2).unwrap();
        // Only the file name is known (cited); its content is never read.
        std::fs::write(eglv2.join("installations.jsonl"), "").unwrap();

        // Legacy folder missing.
        assert_eq!(read_manifests(&manifests, Some(&eglv2)).err().as_deref(), Some(NEW_FORMAT_ERROR));
        // Legacy folder present but holding no .item file.
        std::fs::create_dir_all(&manifests).unwrap();
        std::fs::write(manifests.join("notes.txt"), "x").unwrap();
        assert_eq!(read_manifests(&manifests, Some(&eglv2)).err().as_deref(), Some(NEW_FORMAT_ERROR));

        // .item files present: read as before, even with the new folder alongside.
        std::fs::write(manifests.join("a.item"), GAME_ITEM).unwrap();
        let games = read_manifests(&manifests, Some(&eglv2)).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Some Game");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_new_launcher_folder_keeps_the_old_behaviour() {
        let root = make_temp_dir("legacy");
        let manifests = root.join("Manifests");
        let absent = root.join("com.epicgames.eglv2");
        assert!(read_manifests(&manifests, Some(&absent)).unwrap().is_empty());
        assert!(read_manifests(&manifests, None).unwrap().is_empty());
        std::fs::create_dir_all(&manifests).unwrap();
        std::fs::write(manifests.join("a.item"), GAME_ITEM).unwrap();
        assert_eq!(read_manifests(&manifests, Some(&absent)).unwrap().len(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn per_game_update_is_refused_instead_of_launching_the_game() {
        let err = EpicProvider.trigger_update("0449f415f5404df093b8d67c31940024").unwrap_err();
        assert!(err.contains("no update-only trigger"), "{err}");
        assert!(!EpicProvider.supports_update());
    }
}
