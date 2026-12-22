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
    /// The `AppState` block; `None` when the file could not be read/parsed.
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
            let state = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|c| vdf::parse(&c))
                .and_then(|mut root| match root.remove("AppState") {
                    Some(vdf::Value::Block(b)) => Some(b),
                    _ => None,
                });
            out.push(Manifest {
                steamapps: steamapps.clone(),
                file_appid: appid.to_string(),
                state,
            });
        }
    }
    out
}

pub fn steam_path() -> Option<PathBuf> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let key = hkcu.open_subkey("Software\\Valve\\Steam").ok()?;
    let path: String = key.get_value("SteamPath").ok()?;
    Some(PathBuf::from(path.replace('/', "\\")))
}

pub fn library_paths(steam_path: &Path) -> Vec<PathBuf> {
    let vdf_path = steam_path.join("steamapps").join("libraryfolders.vdf");
    let Ok(content) = std::fs::read_to_string(&vdf_path) else {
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

#[cfg(test)]
mod tests {
    #[test]
    fn unlistable_library_leaves_a_stateless_marker() {
        let missing = std::env::temp_dir().join(format!("launchpilot_test_no_library_{}", std::process::id()));
        let found = super::scan_manifests(std::slice::from_ref(&missing));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].steamapps, missing.join("steamapps"));
        assert!(found[0].state.is_none());
    }
}
