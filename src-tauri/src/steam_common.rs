// Shared Steam-install helpers used by both steam.rs (native Steam games)
// and ubisoft.rs (Steam-cross-detected Ubisoft games, see ubisoft.rs's own
// top-of-file comment). Extracted because both providers need to find
// Steam's own install path and enumerate its library folders in exactly the
// same way — this was previously duplicated byte-for-byte in both files.
//
// steam_path(): reads SteamPath from HKCU\Software\Valve\Steam (written by
// the Steam client itself on every launch).
// library_paths(): parses <SteamPath>/steamapps/libraryfolders.vdf, which
// lists every Steam library folder as a numbered block with a "path" key.
use crate::providers::Game;
use crate::vdf;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One `appmanifest_<appid>.acf`, read and parsed once per refresh.
pub struct Manifest {
    /// `<library>\steamapps` the manifest sits in.
    pub steamapps: PathBuf,
    /// Appid from the file name (known even when the content does not parse).
    pub file_appid: String,
    /// The `AppState` block; `None` when the file could not be read/parsed or
    /// names another appid than the file name (two rows with one id, R11 L8).
    pub state: Option<HashMap<String, vdf::Value>>,
}

impl Manifest {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.state.as_ref()?.get(key)?.as_str()
    }
}

/// Every manifest in every library, cached for 2 s so the Steam, Ubisoft and
/// leftovers scans of one refresh share one read + parse of each file
/// (review L7) instead of each re-reading all of them.
pub fn manifests() -> Arc<Vec<Manifest>> {
    type Cached = Option<(Instant, Arc<Vec<Manifest>>)>;
    static CACHE: OnceLock<Mutex<Cached>> = OnceLock::new();
    let mut guard = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = guard.as_ref() {
        if at.elapsed() < Duration::from_secs(2) {
            return list.clone();
        }
    }
    let list = Arc::new(steam_path().map(|p| scan_manifests(&library_paths(&p))).unwrap_or_default());
    *guard = Some((Instant::now(), list.clone()));
    list
}

fn scan_manifests(libraries: &[PathBuf]) -> Vec<Manifest> {
    let mut out = Vec::new();
    for library in libraries {
        let steamapps = library.join("steamapps");
        let Ok(entries) = std::fs::read_dir(&steamapps) else {
            // Contents unknown (drive just attached, locked, ...): one entry
            // with no state, so the leftovers scan treats this library like
            // one with an unparsed manifest and reports no install folder of
            // it (review R4 L4c). Every caller skips entries without state.
            out.push(Manifest {
                steamapps,
                file_appid: String::new(),
                state: None,
            });
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(appid) = name.strip_prefix("appmanifest_").and_then(|n| n.strip_suffix(".acf")) else {
                continue;
            };
            let state = crate::providers::read_text_capped(entry.path())
                .ok()
                .and_then(|c| vdf::parse(&c))
                .and_then(|mut root| match root.remove("AppState") {
                    Some(vdf::Value::Block(b)) => Some(b),
                    _ => None,
                })
                .filter(|s| s.get("appid").and_then(|v| v.as_str()).is_none_or(|id| id == appid));
            out.push(Manifest {
                steamapps: steamapps.clone(),
                file_appid: appid.to_string(),
                state,
            });
        }
    }
    out
}

/// One row per id: the same game can have a manifest in two libraries (one
/// left behind by a move or a re-attached drive). Keeps the newest.
pub fn unique_rows(mut games: Vec<Game>) -> Vec<Game> {
    games.sort_by(|a, b| a.id.cmp(&b.id).then(b.last_updated.cmp(&a.last_updated)));
    games.dedup_by(|a, b| a.id == b.id);
    games
}

pub fn steam_path() -> Option<PathBuf> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let key = hkcu.open_subkey("Software\\Valve\\Steam").ok()?;
    let path: String = key.get_value("SteamPath").ok()?;
    Some(PathBuf::from(path.replace('/', "\\")))
}

/// Steam's library folders that LaunchPilot reads. Same local-drive rule as
/// the other providers (review R11 L1): a library on a share or network drive
/// is skipped, so a refresh never opens an SMB connection or hangs on a dead
/// server. `skipped_libraries_notice` tells the user (review R12 L3).
pub fn library_paths(steam_path: &Path) -> Vec<PathBuf> {
    let mut paths = listed_libraries(steam_path);
    paths.retain(|p| crate::providers::not_local_reason(p).is_none());
    paths
}

/// "2 Steam libraries are not shown: ..." for libraries `library_paths` skips.
pub fn skipped_libraries_notice(steam_path: &Path) -> Option<String> {
    let reasons: Vec<&str> = listed_libraries(steam_path)
        .iter()
        .filter_map(|p| crate::providers::not_local_reason(p))
        .collect();
    skipped_notice(reasons)
}

fn skipped_notice(mut reasons: Vec<&str>) -> Option<String> {
    let count = reasons.len();
    reasons.sort_unstable();
    reasons.dedup();
    let what = match count {
        0 => return None,
        1 => "1 Steam library is not shown: it".to_string(),
        n => format!("{n} Steam libraries are not shown: each"),
    };
    Some(format!("{what} {}. LaunchPilot reads local drives only", reasons.join(" or ")))
}

fn listed_libraries(steam_path: &Path) -> Vec<PathBuf> {
    let vdf_path = steam_path.join("steamapps").join("libraryfolders.vdf");
    let Ok(content) = crate::providers::read_text_capped(&vdf_path) else {
        return vec![steam_path.to_path_buf()];
    };
    let Some(root) = vdf::parse(&content) else {
        return vec![steam_path.to_path_buf()];
    };
    let Some(folders) = root.get("libraryfolders").and_then(|v| v.as_block()) else {
        return vec![steam_path.to_path_buf()];
    };

    let mut paths = Vec::new();
    for entry in folders.values() {
        if let Some(block) = entry.as_block() {
            if let Some(path) = block.get("path").and_then(|v| v.as_str()) {
                paths.push(PathBuf::from(path.replace('\\', "/")));
            }
        }
    }
    if paths.is_empty() {
        paths.push(steam_path.to_path_buf());
    }
    paths
}

/// The install folder a manifest's `installdir` names: a plain relative
/// folder under `<steamapps>\common`, or (old manifests, review R4 L4b) a
/// full path on a local drive. `..`, UNC, rooted and drive-relative values
/// are refused (review R11 L1), so a manifest cannot point a lookup outside
/// the library or at a network share.
pub fn game_dir(steamapps: &Path, installdir: &str) -> Option<PathBuf> {
    let dir = installdir.trim_end_matches(['\\', '/']);
    if crate::providers::is_local_drive_path(dir) {
        return Some(PathBuf::from(dir));
    }
    let rel = Path::new(dir);
    let plain = !dir.is_empty() && rel.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    plain.then(|| steamapps.join("common").join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlistable_library_leaves_a_stateless_marker() {
        let missing = std::env::temp_dir().join(format!("launchpilot_test_no_library_{}", std::process::id()));
        let found = super::scan_manifests(std::slice::from_ref(&missing));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].steamapps, missing.join("steamapps"));
        assert!(found[0].state.is_none());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("steamapps")).unwrap();
        dir
    }

    #[test]
    fn library_paths_fall_back_to_the_steam_folder_and_skip_shares() {
        let steam = temp("library_paths");
        let no_vdf = library_paths(&steam);
        let vdf = steam.join("steamapps").join("libraryfolders.vdf");
        std::fs::write(&vdf, "\"x\" { }").unwrap();
        let wrong_root = library_paths(&steam);
        let local = steam.join("Lib").to_string_lossy().replace('\\', "\\\\");
        std::fs::write(
            &vdf,
            format!("\"libraryfolders\" {{ \"0\" {{ \"path\" \"{local}\" }} \"1\" {{ \"path\" \"\\\\\\\\host\\\\share\" }} \"2\" {{ \"label\" \"\" }} }}"),
        )
        .unwrap();
        let listed = library_paths(&steam);
        let notice = skipped_libraries_notice(&steam);
        std::fs::remove_dir_all(&steam).unwrap();
        assert_eq!(
            notice.as_deref(),
            Some("1 Steam library is not shown: it is on a network share. LaunchPilot reads local drives only")
        );
        assert_eq!(
            skipped_notice(vec!["is b", "is a", "is b"]).as_deref(),
            Some("3 Steam libraries are not shown: each is a or is b. LaunchPilot reads local drives only")
        );
        assert_eq!(skipped_notice(vec![]), None);
        assert_eq!(no_vdf, vec![steam.clone()]);
        assert_eq!(wrong_root, vec![steam.clone()]);
        // The share is dropped; the local library is kept (in `/` spelling).
        assert_eq!(listed, vec![PathBuf::from(steam.join("Lib").to_string_lossy().replace('\\', "/"))]);
    }

    #[test]
    fn scan_manifests_reads_only_appmanifest_acf() {
        let lib = temp("scan_manifests");
        let apps = lib.join("steamapps");
        std::fs::write(apps.join("appmanifest_10.acf"), "\"AppState\" { \"appid\" \"10\" }").unwrap();
        std::fs::write(apps.join("appmanifest_11.acf"), "\"Other\" { }").unwrap();
        std::fs::write(apps.join("appmanifest_12.acf"), [0xFFu8, 0xFE]).unwrap();
        std::fs::write(apps.join("foo.acf"), "\"AppState\" { }").unwrap();
        std::fs::write(apps.join("appmanifest_13.txt"), "\"AppState\" { }").unwrap();
        let mut found = scan_manifests(std::slice::from_ref(&lib));
        std::fs::remove_dir_all(&lib).unwrap();
        found.sort_by(|a, b| a.file_appid.cmp(&b.file_appid));
        let ids: Vec<_> = found.iter().map(|m| (m.file_appid.as_str(), m.state.is_some())).collect();
        assert_eq!(ids, vec![("10", true), ("11", false), ("12", false)]);
        assert_eq!(found[0].get("appid"), Some("10"));
    }

    #[test]
    fn manifest_appid_must_match_its_file_name() {
        let lib = temp("appid_mismatch");
        let file = lib.join("steamapps").join("appmanifest_730.acf");
        std::fs::write(&file, "\"AppState\" { \"appid\" \"440\" \"name\" \"x\" }").unwrap();
        let found = scan_manifests(std::slice::from_ref(&lib));
        std::fs::remove_dir_all(&lib).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].state.is_none());
    }

    #[test]
    fn one_game_in_two_libraries_gives_the_newest_row() {
        let row = |id: &str, last_updated| Game {
            id: id.into(),
            last_updated,
            ..Game::default()
        };
        let rows = unique_rows(vec![row("730", Some(1)), row("440", None), row("730", Some(2)), row("730", None)]);
        let rows: Vec<_> = rows.iter().map(|g| (g.id.as_str(), g.last_updated)).collect();
        assert_eq!(rows, [("440", None), ("730", Some(2))]);
    }

    #[test]
    fn installdir_cannot_leave_the_common_folder() {
        let apps = Path::new("D:\\Lib\\steamapps");
        for bad in [
            "..\\..\\Windows",
            "..",
            ".",
            "",
            "\\\\h\\s\\x",
            "//h/s/x",
            "\\Windows",
            "C:Windows",
            "Game\\..\\..",
        ] {
            assert_eq!(game_dir(apps, bad), None, "{bad:?}");
        }
        assert_eq!(game_dir(apps, "Game"), Some(apps.join("common").join("Game")));
        assert_eq!(game_dir(apps, "Game\\"), Some(apps.join("common").join("Game")));
        // Old manifests store a full path; kept when it is on a local drive.
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let full = format!("{sys}\\Games\\Kept");
        assert_eq!(game_dir(apps, &full), Some(PathBuf::from(&full)));
    }
}
