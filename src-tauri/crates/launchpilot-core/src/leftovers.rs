//! Report-only list of what uninstalled Steam games left behind (research
//! report R5, verified on the reference machine: 22 `common` folders, 5
//! shader caches and one `downloading\<appid>` with no manifest). Nothing
//! here deletes, moves or writes anything, and there is no delete command:
//! a folder without a manifest can be user data, a manual copy or a tool
//! (`Steam Controller Configs` is one of the 22), so the frontend should say
//! "no installed game points to this folder", not "junk".
use crate::steam_common;
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Leftover {
    /// `orphan_folder` | `orphan_shader_cache` | `stuck_download`.
    pub kind: &'static str,
    pub launcher: &'static str,
    /// Full path with the user-profile prefix replaced by `%USERPROFILE%`.
    pub path_display: String,
    /// Bytes under the folder; `None` when the bounded walk ran out of its
    /// file or time budget (never a partial sum).
    pub size_bytes: Option<u64>,
}

/// Size walk budget: stop counting a folder after this many entries.
const MAX_ENTRIES: usize = 20_000;
/// Total time budget for all size walks of one `find_leftovers` call.
const SIZE_BUDGET: Duration = Duration::from_secs(5);

/// What one `steamapps` folder holds that no manifest points to.
/// `installdirs` are lower-cased; `appids` come from the manifest file names.
fn orphans_in(
    steamapps: &Path,
    installdirs: &HashSet<String>,
    appids: &HashSet<String>,
    check_common: bool,
) -> Vec<(&'static str, PathBuf)> {
    let subdirs = |name: &str| -> Vec<PathBuf> {
        std::fs::read_dir(steamapps.join(name))
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    let file_name = |p: &Path| p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = Vec::new();
    if check_common {
        for dir in subdirs("common") {
            if !installdirs.contains(&file_name(&dir).to_lowercase()) {
                out.push(("orphan_folder", dir));
            }
        }
    }
    for (folder, kind) in [("shadercache", "orphan_shader_cache"), ("downloading", "stuck_download")] {
        for dir in subdirs(folder) {
            let name = file_name(&dir);
            // Only appid-named folders; anything else is not Steam's to judge.
            // Ids from 2^31 up are non-Steam shortcuts, which never have a
            // manifest (review R4 L4a).
            if name.parse::<u32>().is_ok_and(|id| id < 1 << 31) && !appids.contains(&name) {
                out.push((kind, dir));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// Lower-cased folder name of a manifest's `installdir`, which old manifests
/// store as a full path (review R4 L4b).
fn installdir_name(installdir: &str) -> Option<String> {
    Path::new(installdir.trim_end_matches(['\\', '/']))
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
}

/// Sum of file sizes under `dir`, or None once `MAX_ENTRIES` or `deadline`
/// is passed. Symlinks/junctions are not followed.
fn bounded_size(dir: &Path, deadline: Instant) -> Option<u64> {
    let mut total = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).ok()?.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES || Instant::now() > deadline {
                return None;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_type().is_symlink() {
                continue;
            } else if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Some(total)
}

/// Every manifest of this library names its install folder. One that could not be
/// read, or was cut off before `installdir`, may belong to any folder.
fn all_folders_known(manifests: &[steam_common::Manifest], steamapps: &Path) -> bool {
    let mut here = manifests.iter().filter(|m| m.steamapps == steamapps);
    here.all(|m| m.get("installdir").and_then(installdir_name).is_some())
}

/// Every Steam library on a local drive. Appids and install folders are
/// taken from ALL manifests (also non-game ones such as 228980), across all
/// libraries, so a folder is reported only when no manifest anywhere names
/// it. A library with a manifest that does not name its folder gets no
/// `orphan_folder` entries (its install folder is unknown).
pub fn find() -> Vec<Leftover> {
    let manifests = steam_common::manifests();
    let appids: HashSet<String> = manifests.iter().map(|m| m.file_appid.clone()).collect();
    let installdirs: HashSet<String> = manifests
        .iter()
        .filter_map(|m| m.get("installdir"))
        .filter_map(installdir_name)
        .collect();
    let libraries: Vec<PathBuf> = steam_common::steam_path()
        .map(|p| steam_common::library_paths(&p))
        .unwrap_or_default();
    let deadline = Instant::now() + SIZE_BUDGET;
    let mut out = Vec::new();
    for library in libraries
        .iter()
        .filter(|l| l.to_str().is_some_and(crate::providers::is_local_drive_path))
    {
        let steamapps = library.join("steamapps");
        for (kind, path) in orphans_in(&steamapps, &installdirs, &appids, all_folders_known(&manifests, &steamapps)) {
            out.push(Leftover {
                kind,
                launcher: "steam",
                path_display: crate::providers::redact_user_paths(&path.to_string_lossy().replace('/', "\\")),
                size_bytes: bounded_size(&path, deadline),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_leftovers_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folders_without_a_manifest_are_reported_by_kind() {
        let sa = temp("kinds");
        for d in [
            "common/Kept Game",
            "common/Gone Game",
            "shadercache/730",
            "shadercache/999",
            "shadercache/notanid",
            "shadercache/3000000000",
            "downloading/1465470",
            "downloading/730",
        ] {
            fs::create_dir_all(sa.join(d)).unwrap();
        }
        fs::write(sa.join("common/stray.txt"), b"x").unwrap(); // files are not folders
        let dirs: HashSet<String> = ["kept game".to_string()].into();
        let ids: HashSet<String> = ["730".to_string()].into();
        let found: Vec<(&str, String)> = orphans_in(&sa, &dirs, &ids, true)
            .into_iter()
            .map(|(k, p)| (k, p.strip_prefix(&sa).unwrap().to_string_lossy().replace('\\', "/")))
            .collect();
        let without_common: usize = orphans_in(&sa, &dirs, &ids, false).len();
        fs::remove_dir_all(&sa).unwrap();
        assert_eq!(
            found,
            vec![
                ("orphan_folder", "common/Gone Game".to_string()),
                ("stuck_download", "downloading/1465470".to_string()),
                ("orphan_shader_cache", "shadercache/999".to_string()),
            ]
        );
        assert_eq!(without_common, 2);
    }

    #[test]
    fn a_manifest_without_its_folder_name_makes_the_library_uncertain() {
        let manifest = |library: &str, text: &str| steam_common::Manifest {
            steamapps: library.into(),
            file_appid: "10".into(),
            state: crate::vdf::parse(text).and_then(|mut r| match r.remove("AppState")? {
                crate::vdf::Value::Block(b) => Some(b),
                _ => None,
            }),
        };
        let good = "\"AppState\" { \"appid\" \"10\" \"installdir\" \"Game\" }";
        let known = |text: &str| all_folders_known(&[manifest("a", good), manifest("a", text)], Path::new("a"));
        assert!(known(good));
        let cut = &good[..good.find("\"installdir").unwrap()];
        for bad in [cut, "\"AppState\" { \"installdir\" \"\" }", ""] {
            assert!(!known(bad), "{bad}");
        }
        // Another library is not affected.
        assert!(all_folders_known(&[manifest("a", good), manifest("b", cut)], Path::new("a")));
    }

    #[test]
    fn full_path_installdir_matches_its_folder() {
        assert_eq!(installdir_name("Kept Game").as_deref(), Some("kept game"));
        assert_eq!(installdir_name("D:\\Games\\Kept Game\\").as_deref(), Some("kept game"));
        assert_eq!(installdir_name("D:/Games/Kept Game").as_deref(), Some("kept game"));
        assert_eq!(installdir_name(""), None);
    }

    #[test]
    fn missing_steamapps_subfolders_give_nothing() {
        let sa = temp("empty");
        let found = orphans_in(&sa, &HashSet::new(), &HashSet::new(), true);
        fs::remove_dir_all(&sa).unwrap();
        assert!(found.is_empty());
    }

    #[test]
    fn size_walk_sums_files_and_gives_up_past_its_budget() {
        let d = temp("size");
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/one.bin"), vec![0u8; 100]).unwrap();
        fs::write(d.join("a/b/two.bin"), vec![0u8; 23]).unwrap();
        let sized = bounded_size(&d, Instant::now() + Duration::from_secs(10));
        let expired = bounded_size(&d, Instant::now() - Duration::from_millis(1));
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(sized, Some(123));
        assert_eq!(expired, None);
    }
}
