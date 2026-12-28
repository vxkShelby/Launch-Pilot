// PrismLauncher provider (open-source Minecraft launcher).
//
// Detection: %APPDATA%\PrismLauncher\prismlauncher.cfg exists — written on
// first run. Verified against a real local install.
// Enumeration: the config's [General] InstanceDir key (relative to
// %APPDATA%\PrismLauncher unless it's an absolute path) points at a folder
// of one subdirectory per instance, each with:
//   - instance.cfg: flat INI, `name=` and `lastLaunchTime=` (ms epoch)
//   - mmc-pack.json: real JSON, a "components" array; the entry with
//     uid "net.minecraft" carries the actual Minecraft version in
//     cachedVersion.
// Both verified directly against a real instance on this machine (schema is
// also just PrismLauncher's own documented format, since it's open source —
// nothing here is reverse-engineered guesswork).
//
// Update status, reworked per user feedback: comparing an instance's
// pinned Minecraft version against Mojang's latest release (the previous
// approach) was wrong — instances are DELIBERATELY pinned old for mod
// compatibility, so that comparison flagged nearly every real instance as
// "needs update" when nothing was actually wrong. Replaced with two real,
// separate checks instead:
//
// 1. The launcher APP itself: PrismLauncher is open source
//    (github.com/PrismLauncher/PrismLauncher), so its own version is real,
//    checkable data — verified live: the installed exe's own FileVersion
//    (Win32 VS_FIXEDFILEINFO via GetFileVersionInfoW, e.g. "11.1.0.0";
//    formerly a PowerShell call) compared against
//    GitHub's real releases API (api.github.com/repos/PrismLauncher/
//    PrismLauncher/releases/latest, tag_name "11.1.0" — fetched live, no
//    auth). Shown as a synthetic "PrismLauncher (app)" row alongside the
//    real instances. This is the ONE launcher in this app where a generic
//    "is the launcher itself outdated" check is honestly possible — every
//    other launcher here is closed-source with no public version feed
//    (investigated and confirmed NOT VIABLE for Steam/EA/Ubisoft/
//    Battle.net/Riot/GOG Galaxy/Wargaming/Age of the Ring), so this stays
//    PrismLauncher-only rather than a fabricated "coming soon" for others.
//
// 2. Per-instance mod updates: real IF the instance was imported as a
//    Modrinth modpack — Modrinth's own documented pack format
//    (modrinth.index.json) lists each mod file's real download URL, which
//    embeds a real project id + version id
//    (cdn.modrinth.com/data/<project>/versions/<version>/<file>). Modrinth's
//    public API (api.modrinth.com/v2/project/<id>/version, verified live
//    auth-free, e.g. fetching Sodium's real version list) can then say
//    whether a newer version exists per mod. CORROBORATED, not verified
//    end-to-end here: no instance on this machine actually has a
//    modrinth.index.json (the one real instance here was assembled by
//    hand, dropping jars into mods\ with zero version metadata) — the
//    parsing logic follows Modrinth's documented format, but the index
//    file's exact placement in a Prism-imported pack wasn't directly
//    observed. Honest Unknown whenever the file isn't found, which is
//    every hand-assembled instance (the common case) — no fabricated
//    per-mod status from jar filenames.
//
//    "Latest" is filtered to what the instance can actually run. Modrinth's
//    project-versions endpoint takes `loaders` and `game_versions` (JSON
//    array strings, e.g. `["fabric"]`) and `include_changelog`:
//    https://docs.modrinth.com/api/operations/getprojectversions/
//    The instance's loader and Minecraft version come from its own
//    mmc-pack.json components (see `InstanceTarget`). Verified live: Sodium
//    unfiltered -> newest is a NeoForge build for a newer Minecraft;
//    filtered to fabric + 1.20.1 -> `mc1.20.1-0.5.13-fabric`.
//    Observed on this machine: Prism keeps an imported pack's original index
//    at `<instance>/mrpack/modrinth.index.json`, but it is NOT read here
//    (only 44 of its 169 files were still in that instance's mods folder, so
//    it no longer describes what is installed).
use super::{Game, LauncherProvider, UpdateStatus};
use crate::ini;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Deserialize)]
struct MmcPack {
    components: Vec<MmcComponent>,
}

#[derive(Deserialize)]
struct MmcComponent {
    uid: String,
    #[serde(rename = "cachedVersion")]
    cached_version: Option<String>,
    version: Option<String>,
}

/// What an instance runs: the Minecraft version and (if any) mod loader, as
/// Modrinth names them. Read from mmc-pack.json component uids; the uids are
/// the ones Prism's own metadata index lists
/// (meta.prismlauncher.org/v1/index.json). Only Fabric is present in a real
/// instance on the reference machine; Quilt/Forge/NeoForge uids are from that
/// index, not from a local instance (unverified locally).
#[derive(Debug, PartialEq, Eq)]
struct InstanceTarget {
    minecraft: String,
    loader: Option<&'static str>,
}

fn loader_for_uid(uid: &str) -> Option<&'static str> {
    match uid {
        "net.fabricmc.fabric-loader" => Some("fabric"),
        "org.quiltmc.quilt-loader" => Some("quilt"),
        "net.minecraftforge" => Some("forge"),
        "net.neoforged" => Some("neoforge"),
        _ => None,
    }
}

fn instance_target(pack_json: &str) -> Option<InstanceTarget> {
    let pack: MmcPack = serde_json::from_str(pack_json).ok()?;
    let minecraft = pack
        .components
        .iter()
        .find(|c| c.uid == "net.minecraft")
        .and_then(|c| c.cached_version.clone().or_else(|| c.version.clone()))?;
    let loader = pack.components.iter().find_map(|c| loader_for_uid(&c.uid));
    Some(InstanceTarget { minecraft, loader })
}

/// Query for `GET /v2/project/{id}/version`. Mods are filtered by loader and
/// Minecraft version; other pack files (resource packs, shaders, datapacks
/// carry Modrinth loaders like `minecraft`/`iris`) by Minecraft version only.
/// A mod in an instance with no recognised loader cannot be filtered
/// honestly, so it yields `None` (the check becomes Unknown).
fn version_query(target: &InstanceTarget, is_mod: bool) -> Option<Vec<(&'static str, String)>> {
    let json = |v: &str| serde_json::to_string(&[v]).ok();
    let mut q = vec![
        ("game_versions", json(&target.minecraft)?),
        ("include_changelog", "false".to_string()),
    ];
    if is_mod {
        q.push(("loaders", json(target.loader?)?));
    }
    Some(q)
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
}

#[derive(Deserialize)]
struct ModrinthIndex {
    files: Vec<ModrinthFile>,
}

#[derive(Deserialize)]
struct ModrinthFile {
    #[serde(default)]
    path: String,
    downloads: Vec<String>,
}

#[derive(Deserialize)]
struct ModrinthVersion {
    id: String,
}

pub struct PrismLauncherProvider;

impl PrismLauncherProvider {
    fn config_dir(&self) -> Option<PathBuf> {
        let appdata = std::env::var("APPDATA").ok()?;
        Some(PathBuf::from(appdata).join("PrismLauncher"))
    }

    fn config_file(&self) -> Option<PathBuf> {
        Some(self.config_dir()?.join("prismlauncher.cfg"))
    }

    fn instances_dir(&self) -> Option<PathBuf> {
        let config_dir = self.config_dir()?;
        let content = super::read_text_capped(config_dir.join("prismlauncher.cfg")).ok()?;
        Some(Self::resolve_instances(&config_dir, &content))
    }

    /// `InstanceDir` from prismlauncher.cfg text (default `instances`),
    /// relative to the config folder unless absolute.
    fn resolve_instances(config_dir: &Path, cfg_text: &str) -> PathBuf {
        let cfg = ini::parse(cfg_text);
        // `join` keeps an absolute value as it is.
        config_dir.join(cfg.get("InstanceDir").map_or("instances", String::as_str))
    }

    fn instance_target(instance_path: &std::path::Path) -> Option<InstanceTarget> {
        instance_target(&super::read_text_capped(instance_path.join("mmc-pack.json")).ok()?)
    }

    /// The installed prismlauncher.exe, only if it exists: first the
    /// installer's own `InstallLocation` (HKCU\Software\Microsoft\Windows\
    /// CurrentVersion\Uninstall\PrismLauncher — verified on the reference
    /// machine), then the per-user installer default
    /// `%LOCALAPPDATA%\Programs\PrismLauncher`. Portable/scoop installs with
    /// neither give None: no app row, no icon, "Open" returns an error.
    fn exe_path(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        let from_registry = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PrismLauncher")
            .and_then(|k| k.get_value::<String, _>("InstallLocation"))
            .ok()
            .map(|dir| PathBuf::from(dir.trim().trim_matches('"')).join("prismlauncher.exe"));
        #[cfg(not(windows))]
        let from_registry: Option<PathBuf> = None;
        let default = std::env::var("LOCALAPPDATA")
            .ok()
            .map(|d| PathBuf::from(d).join("Programs\\PrismLauncher\\prismlauncher.exe"));
        [from_registry, default].into_iter().flatten().find(|p| p.is_file())
    }

    /// The exe's fixed file version (`VS_FIXEDFILEINFO.dwFileVersionMS/LS`,
    /// e.g. "12.0.0.0") via GetFileVersionInfoW / VerQueryValueW("\\") —
    /// no PowerShell child, so a slow PowerShell start can no longer make the
    /// version Unknown (review M2).
    /// https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew
    #[cfg(windows)]
    fn installed_version(exe: &Path) -> Option<String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
        let path: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let root: Vec<u16> = "\\".encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: NUL-terminated UTF-16 strings and a buffer of exactly the
        // size the API asked for, all outliving the calls. VerQueryValueW
        // returns a pointer into `buf`; it is checked for null and length
        // before an unaligned read of the documented struct.
        unsafe {
            let size = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if GetFileVersionInfoW(path.as_ptr(), 0, size, buf.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let mut info: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            if VerQueryValueW(buf.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) == 0
                || info.is_null()
                || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
            {
                return None;
            }
            let fixed = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
            // Documented signature value of a valid VS_FIXEDFILEINFO.
            if fixed.dwSignature != 0xFEEF_04BD {
                return None;
            }
            let (ms, ls) = (fixed.dwFileVersionMS, fixed.dwFileVersionLS);
            Some(format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF))
        }
    }

    #[cfg(not(windows))]
    fn installed_version(_exe: &Path) -> Option<String> {
        None
    }

    /// OUTBOUND REQUEST. Sends: an HTTPS GET to api.github.com
    /// (`/repos/PrismLauncher/PrismLauncher/releases/latest`, User-Agent
    /// "LaunchPilot"), at most once per 6 h while Prism is detected (plus one
    /// retry after a failure). Nothing about the user's instances, mods or
    /// files is sent — only the user's IP address and standard headers.
    fn fetch_latest_release_tag() -> Result<String, String> {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(10))
            .user_agent("LaunchPilot")
            .build()
            .map_err(|_| "HTTP client could not start".to_string())?;
        let once = || -> Result<String, String> {
            let resp = client
                .get("https://api.github.com/repos/PrismLauncher/PrismLauncher/releases/latest")
                .send()
                .map_err(|e| {
                    if e.is_timeout() {
                        "GitHub release check timed out"
                    } else {
                        "GitHub release check failed (network)"
                    }
                    .to_string()
                })?;
            let code = resp.status().as_u16();
            if code == 403 || code == 429 {
                return Err(format!("GitHub refused the check (HTTP {code}, usually the hourly rate limit)"));
            }
            let resp = resp.error_for_status().map_err(|_| format!("GitHub answered HTTP {code}"))?;
            super::read_body(resp)
                .and_then(|b| serde_json::from_slice::<GithubRelease>(&b).ok())
                .map(|r| r.tag_name)
                .ok_or_else(|| "GitHub release answer unreadable".to_string())
        };
        once().or_else(|e| {
            if e.contains("rate limit") {
                return Err(e); // a retry would only spend more of the quota
            }
            std::thread::sleep(Duration::from_millis(500));
            once()
        })
    }

    /// Latest release tag, cached in memory for 6 h; a failed fetch falls
    /// back to the last good tag (any age) with a note saying so.
    fn latest_release_tag() -> Result<(String, Option<String>), String> {
        static LATEST: std::sync::Mutex<Option<(std::time::Instant, String)>> = std::sync::Mutex::new(None);
        latest_tag_with_cache(&LATEST, Self::fetch_latest_release_tag)
    }

    /// Compares only the first three numeric components (major.minor.patch)
    /// since the exe's FileVersion carries a trailing build/revision field
    /// ("11.1.0.0") that the GitHub tag ("11.1.0") doesn't — verified live
    /// these represent the same real release.
    #[cfg(test)]
    fn version_triplet(s: &str) -> Vec<u32> {
        s.trim_start_matches('v')
            .split('.')
            .take(3)
            .filter_map(|p| p.parse().ok())
            .collect()
    }

    /// `[major, minor, patch]` from 2 to 4 numeric parts: a missing patch is
    /// 0 (Prism tagged `9.4`, `5.0` ... as two parts — review L9), a 4th
    /// FileVersion field is ignored. Anything else (`-beta` suffix, text,
    /// 1 or 5+ parts) is None.
    fn strict_triplet(s: &str) -> Option<[u32; 3]> {
        let parts: Vec<&str> = s.trim().trim_start_matches('v').split('.').collect();
        if !(2..=4).contains(&parts.len()) {
            return None;
        }
        let n = |p: &str| p.parse::<u32>().ok();
        Some([n(parts[0])?, n(parts[1])?, parts.get(2).map_or(Some(0), |p| n(p))?])
    }

    /// Update only when installed < latest; equal or newer (a dev build) is
    /// up to date; any unparseable version is Unknown.
    fn compare_app_versions(installed: Option<&str>, latest: Option<&str>) -> UpdateStatus {
        match (installed.and_then(Self::strict_triplet), latest.and_then(Self::strict_triplet)) {
            (Some(i), Some(l)) if i < l => UpdateStatus::UpdateAvailable,
            (Some(_), Some(_)) => UpdateStatus::UpToDate,
            _ => UpdateStatus::Unknown,
        }
    }

    /// (installed version, status, reason). The reason explains every
    /// Unknown, and also says when a stale cached release tag was used.
    fn app_update_status(exe: &Path) -> (Option<String>, UpdateStatus, Option<String>) {
        let Some(installed) = Self::installed_version(exe) else {
            return (
                None,
                UpdateStatus::Unknown,
                Some("installed version unreadable (prismlauncher.exe has no file version)".into()),
            );
        };
        match Self::latest_release_tag() {
            Err(e) => (Some(installed), UpdateStatus::Unknown, Some(e)),
            Ok((latest, note)) => {
                let status = Self::compare_app_versions(Some(installed.as_str()), Some(latest.as_str()));
                let reason = if status == UpdateStatus::Unknown {
                    Some(format!(
                        "versions not comparable: installed {installed}, latest release tag {latest}"
                    ))
                } else {
                    note
                };
                (Some(installed), status, reason)
            }
        }
    }

    /// Modrinth's documented pack-file download URL shape:
    /// cdn.modrinth.com/data/<project_id>/versions/<version_id>/<filename>
    ///
    /// Security-review finding, fixed: this file's own `downloads` URL comes
    /// from a `modrinth.index.json` the user imported — third-party content,
    /// not something LaunchPilot produced — and the extracted ids used to be
    /// spliced verbatim into a new request URL with no format check. A
    /// crafted index file could put `/`, `..`, or `?`/`#` into what's
    /// supposed to be a plain project/version id, redirecting the outgoing
    /// request's path/query within api.modrinth.com (the host itself is
    /// hardcoded, so this was never cross-host SSRF). Real Modrinth ids are
    /// short alphanumeric/`-`/`_` slugs or base62 ids, so reject anything
    /// else here rather than trusting the split result.
    fn is_valid_modrinth_id(s: &str) -> bool {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    }

    fn parse_modrinth_url(url: &str) -> Option<(String, String)> {
        // At the start only: the host inside another URL's path is not Modrinth's file.
        let after = url.strip_prefix("https://cdn.modrinth.com/data/")?;
        let mut parts = after.split('/');
        let project_id = parts.next()?.to_string();
        if parts.next()? != "versions" {
            return None;
        }
        let version_id = parts.next()?.to_string();
        if !Self::is_valid_modrinth_id(&project_id) || !Self::is_valid_modrinth_id(&version_id) {
            return None;
        }
        Some((project_id, version_id))
    }

    fn find_modrinth_index(instance_path: &Path) -> Option<PathBuf> {
        for candidate in [
            "modrinth.index.json",
            "minecraft/modrinth.index.json",
            ".minecraft/modrinth.index.json",
        ] {
            let p = instance_path.join(candidate);
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    /// OUTBOUND REQUEST. Sends: one HTTPS GET to api.modrinth.com per distinct
    /// file listed in an instance's modrinth.index.json (at most 500 per
    /// instance) on a refresh; only a good answer is reused for 6 h per project
    /// and query (a failed or empty one is asked again next time), with
    /// that file's public Modrinth project id in the URL path and the
    /// instance's Minecraft version and loader as query parameters
    /// (User-Agent "LaunchPilot", plus the user's IP address). No instance
    /// name, file path, account or machine id is sent.
    ///
    /// Checks one mod's latest Modrinth version against the version it was
    /// pinned to in the pack index. None means the request failed (network,
    /// bad response); `Some(None)` means Modrinth answered but the two cannot
    /// be compared (see `pinned_is_outdated`).
    fn check_one_mod(
        client: &reqwest::blocking::Client,
        target: &InstanceTarget,
        project_id: &str,
        version_id: &str,
        is_mod: bool,
    ) -> Option<Option<bool>> {
        let query = version_query(target, is_mod)?;
        let key = (project_id.to_string(), query.clone());
        let ids = cached_latest(modrinth_cache(), key, || {
            let resp = client
                .get(format!("https://api.modrinth.com/v2/project/{project_id}/version"))
                .query(&query)
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
            let versions: Vec<ModrinthVersion> = serde_json::from_slice(&super::read_body(resp)?).ok()?;
            // Empty after filtering means even the pinned file doesn't match the
            // instance's loader/version: nothing to compare against, so Unknown,
            // not "up to date".
            (!versions.is_empty()).then(|| versions.into_iter().map(|v| v.id).collect())
        })?;
        Some(pinned_is_outdated(&ids, version_id))
    }

    /// Same three-way logic the old sequential loop used — UpdateAvailable
    /// if any mod needs one, else UpToDate if at least one was successfully
    /// checked, else Unknown — but fans the per-mod network calls out
    /// concurrently (same `thread::scope` + `scope.spawn` + `.join()`
    /// pattern gog.rs already uses for its own one-call-per-item problem)
    /// instead of making them one at a time.
    fn mod_update_status(instance_path: &Path, target: Option<&InstanceTarget>) -> (UpdateStatus, Option<String>) {
        let unknown = |why: &str| (UpdateStatus::Unknown, Some(why.to_string()));
        let Some(target) = target else {
            return unknown("instance has no readable mmc-pack.json (Minecraft version unknown)");
        };
        let Some(index_path) = Self::find_modrinth_index(instance_path) else {
            return unknown("mod updates are checked only for imported Modrinth packs (no current modrinth.index.json in the instance; the original pack index under mrpack\\ is not used)");
        };
        let Some(index) = super::read_text_capped(&index_path)
            .ok()
            .and_then(|c| serde_json::from_str::<ModrinthIndex>(&c).ok())
        else {
            return unknown("modrinth.index.json is unreadable");
        };
        let Ok(client) = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .user_agent("LaunchPilot")
            .build()
        else {
            return unknown("HTTP client could not start");
        };

        let (checks, capped) = checks_from_index(&index);

        // Bounded batches instead of one thread + request per mod at once:
        // a large pack used to fire hundreds of simultaneous requests, which
        // a rate limiter answers with errors (counted as failed checks).
        let mut results: Vec<Option<bool>> = Vec::with_capacity(checks.len());
        for batch in checks.chunks(MAX_CONCURRENT_MOD_CHECKS) {
            let batch_results: Vec<Option<Option<bool>>> = std::thread::scope(|scope| {
                let handles: Vec<_> = batch
                    .iter()
                    .map(|(project_id, version_id, is_mod)| {
                        scope.spawn(|| Self::check_one_mod(&client, target, project_id, version_id, *is_mod))
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap_or(None)).collect()
            });
            let all_failed = batch_results.iter().all(Option::is_none);
            results.extend(batch_results.into_iter().map(Option::flatten));
            // A whole batch failing means Modrinth is unreachable: stop
            // instead of waiting out every remaining batch (review L5).
            if all_failed {
                break;
            }
        }
        // Unchecked files (after an early stop) count as failed checks.
        results.resize(checks.len(), None);
        let status = match status_from_mod_checks(&results) {
            // Files past the cap were never checked, so "up to date" is not known.
            UpdateStatus::UpToDate if capped => UpdateStatus::Unknown,
            s => s,
        };
        let failed = results.iter().filter(|r| r.is_none()).count();
        let mut reason = match status {
            UpdateStatus::Unknown if results.is_empty() => Some("the pack index lists no Modrinth files".to_string()),
            UpdateStatus::Unknown if failed > 0 => Some(format!("{failed} of {} Modrinth files could not be checked", results.len())),
            _ => None,
        };
        if capped {
            let note = format!("only the first {MAX_MOD_CHECKS} Modrinth files of the pack index were checked");
            reason = Some(match reason {
                Some(r) => format!("{r}; {note}"),
                None => note,
            });
        }
        (status, reason)
    }
}

/// At most this many distinct Modrinth files are checked per instance; a
/// crafted or huge pack index cannot turn one refresh into thousands of
/// requests (review R11 M2).
const MAX_MOD_CHECKS: usize = 500;

/// `(project, version, is_mod)` per Modrinth file of the index, sorted,
/// de-duplicated and capped at `MAX_MOD_CHECKS`; the bool is true when the
/// cap cut entries off.
fn checks_from_index(index: &ModrinthIndex) -> (Vec<(String, String, bool)>, bool) {
    let mut checks: Vec<(String, String, bool)> = index
        .files
        .iter()
        .filter_map(|file| {
            let (project, version) = PrismLauncherProvider::parse_modrinth_url(file.downloads.first()?)?;
            Some((project, version, file.path.starts_with("mods/")))
        })
        .collect();
    checks.sort();
    checks.dedup();
    let capped = checks.len() > MAX_MOD_CHECKS;
    checks.truncate(MAX_MOD_CHECKS);
    (checks, capped)
}

/// Cache key: project id plus the exact query (Minecraft version, loader).
type ModrinthKey = (String, Vec<(&'static str, String)>);
type ModrinthCache = std::sync::Mutex<std::collections::HashMap<ModrinthKey, (std::time::Instant, Vec<String>)>>;

/// Modrinth version ids (newest first) per project and query, shared by all instances.
fn modrinth_cache() -> &'static ModrinthCache {
    static CACHE: std::sync::OnceLock<ModrinthCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// A successful lookup younger than `TAG_FRESH_FOR` (6 h, like the release
/// tag) is reused without a request; failures are not cached. The lock is not
/// held while `fetch` runs, so parallel checks stay parallel.
fn cached_latest(cache: &ModrinthCache, key: ModrinthKey, fetch: impl FnOnce() -> Option<Vec<String>>) -> Option<Vec<String>> {
    {
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (at, _)| at.elapsed() < TAG_FRESH_FOR);
        if let Some((_, latest)) = map.get(&key) {
            return Some(latest.clone());
        }
    }
    let latest = fetch()?;
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (std::time::Instant::now(), latest.clone()));
    Some(latest)
}

/// `ids` are the versions fitting the instance, newest first. A pinned version
/// missing from them (tagged for another game version or loader, or removed)
/// has no known order against them, so that is unknown, not "outdated".
fn pinned_is_outdated(ids: &[String], pinned: &str) -> Option<bool> {
    ids.iter().any(|id| id == pinned).then(|| ids[0] != pinned)
}

/// At most this many Modrinth requests in flight at once per instance.
const MAX_CONCURRENT_MOD_CHECKS: usize = 8;

/// Combines per-mod results (`Some(true)` = newer version exists,
/// `Some(false)` = current, `None` = could not be checked). A confirmed newer
/// version is a real finding even if other checks failed. "Up to date" is
/// claimed only when EVERY mod was checked successfully — one success among
/// many failures proves nothing about the rest, so that is `Unknown`.
fn status_from_mod_checks(results: &[Option<bool>]) -> UpdateStatus {
    if results.contains(&Some(true)) {
        UpdateStatus::UpdateAvailable
    } else if !results.is_empty() && results.iter().all(|r| *r == Some(false)) {
        UpdateStatus::UpToDate
    } else {
        UpdateStatus::Unknown
    }
}

/// A good release tag is reused without a request for this long.
const TAG_FRESH_FOR: Duration = Duration::from_secs(6 * 3600);

/// Cache rule for the GitHub release tag (review M2): a tag younger than 6 h
/// is used as is; otherwise `fetch` runs, and if it fails the last good tag
/// (any age) is returned with a note saying how old it is. No cached tag and
/// a failed fetch -> the fetch's reason.
fn latest_tag_with_cache(
    cache: &std::sync::Mutex<Option<(std::time::Instant, String)>>,
    fetch: impl FnOnce() -> Result<String, String>,
) -> Result<(String, Option<String>), String> {
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, tag)) = guard.as_ref() {
        if at.elapsed() < TAG_FRESH_FOR {
            return Ok((tag.clone(), None));
        }
    }
    match fetch() {
        Ok(tag) => {
            *guard = Some((std::time::Instant::now(), tag.clone()));
            Ok((tag, None))
        }
        Err(e) => match guard.as_ref() {
            Some((at, tag)) => Ok((
                tag.clone(),
                Some(format!(
                    "{e}; compared with the release tag checked {} h ago",
                    at.elapsed().as_secs() / 3600
                )),
            )),
            None => Err(e),
        },
    }
}

impl LauncherProvider for PrismLauncherProvider {
    fn id(&self) -> &'static str {
        "prismlauncher"
    }

    fn display_name(&self) -> &'static str {
        "PrismLauncher"
    }

    fn detect(&self) -> bool {
        self.config_file().is_some_and(|p| p.exists())
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let dir = self.instances_dir().ok_or("PrismLauncher not configured")?;
        let mut games = Vec::new();

        // App row only when the installed exe was found (see exe_path).
        if let Some(exe) = self.exe_path() {
            let (app_version, app_status, reason) = Self::app_update_status(&exe);
            games.push(Game {
                launcher: "prismlauncher",
                id: "__self__".to_string(),
                name: "PrismLauncher (app)".to_string(),
                installed_build: app_version,
                status: app_status,
                status_reason: reason,
                ..Game::default()
            });
        }

        // An unreadable instances folder keeps the app row (review L6); with
        // no app row it is reported as a failed read, not "no games".
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return if games.is_empty() {
                Err("PrismLauncher instances folder is not readable".to_string())
            } else {
                Ok(games)
            };
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let cfg_path = path.join("instance.cfg");
            let Ok(content) = super::read_text_capped(&cfg_path) else {
                continue;
            };
            let cfg = ini::parse(&content);
            let dir_name = path.file_name().and_then(|f| f.to_str()).unwrap_or("instance").to_string();
            let name = cfg.get("name").cloned().unwrap_or_else(|| dir_name.clone());
            let last_played_ms: Option<u64> = cfg.get("lastLaunchTime").and_then(|s| s.parse().ok());
            let target = Self::instance_target(&path);
            let installed_version = target.as_ref().map(|t| t.minecraft.clone());
            let (status, status_reason) = Self::mod_update_status(&path, target.as_ref());

            games.push(Game {
                launcher: "prismlauncher",
                id: dir_name,
                name,
                installed_build: installed_version,
                status,
                status_reason,
                // lastLaunchTime is set to "now" (ms since epoch) each time the
                // instance starts — BaseInstance::setRunning in
                // PrismLauncher's launcher/BaseInstance.cpp (read from the
                // source this session). 0 = never launched (the setting's
                // default), reported as None. Previously this value was
                // mislabelled `last_updated`; that field is no longer set here.
                last_played: last_played_ms.filter(|ms| *ms != 0).map(|ms| ms / 1000),
                ..Game::default()
            });
        }
        Ok(games)
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["prismlauncher.exe"]
    }

    fn icon_source(&self) -> Option<PathBuf> {
        self.exe_path()
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        let exe = self.exe_path().ok_or("PrismLauncher executable not found")?;
        super::spawn_exe(&exe, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FABRIC_PACK: &str = r#"{"components":[
        {"cachedVersion":"3.3.1","uid":"org.lwjgl3","version":"3.3.1"},
        {"cachedVersion":"1.20.1","uid":"net.minecraft","version":"1.20.1"},
        {"cachedVersion":"1.20.1","uid":"net.fabricmc.intermediary","version":"1.20.1"},
        {"cachedVersion":"0.19.5","uid":"net.fabricmc.fabric-loader","version":"0.19.5"}],"formatVersion":1}"#;

    #[test]
    fn instance_target_reads_fabric_and_minecraft_version() {
        assert_eq!(
            instance_target(FABRIC_PACK),
            Some(InstanceTarget {
                minecraft: "1.20.1".to_string(),
                loader: Some("fabric")
            })
        );
    }

    #[test]
    fn instance_target_maps_other_loader_uids_and_vanilla() {
        let pack = |uid: &str| format!(r#"{{"components":[{{"cachedVersion":"1.21","uid":"net.minecraft"}},{{"uid":"{uid}"}}]}}"#);
        assert_eq!(instance_target(&pack("org.quiltmc.quilt-loader")).unwrap().loader, Some("quilt"));
        assert_eq!(instance_target(&pack("net.minecraftforge")).unwrap().loader, Some("forge"));
        assert_eq!(instance_target(&pack("net.neoforged")).unwrap().loader, Some("neoforge"));
        assert_eq!(instance_target(&pack("org.lwjgl3")).unwrap().loader, None);
    }

    #[test]
    fn instance_target_falls_back_to_version_and_rejects_missing_minecraft() {
        let pinned = r#"{"components":[{"uid":"net.minecraft","version":"1.19.4"}]}"#;
        assert_eq!(instance_target(pinned).unwrap().minecraft, "1.19.4");
        assert_eq!(instance_target(r#"{"components":[]}"#), None);
        assert_eq!(instance_target("not json"), None);
    }

    #[test]
    fn instances_dir_relative_and_absolute() {
        let config = Path::new("C:\\cfg");
        let dir = |text: &str| PrismLauncherProvider::resolve_instances(config, text);
        assert_eq!(dir("[General]\nInstanceDir=packs\n"), PathBuf::from("C:\\cfg\\packs"));
        assert_eq!(dir("[General]\nInstanceDir=\"D:\\\\MC; inst\"\n"), PathBuf::from("D:\\MC; inst"));
        assert_eq!(dir("[General]\nOther=1\n"), PathBuf::from("C:\\cfg\\instances"));
    }

    #[test]
    fn version_query_filters_mods_by_loader_and_game_version() {
        let t = instance_target(FABRIC_PACK).unwrap();
        let q = version_query(&t, true).unwrap();
        assert!(q.contains(&("loaders", r#"["fabric"]"#.to_string())));
        assert!(q.contains(&("game_versions", r#"["1.20.1"]"#.to_string())));
        assert!(q.contains(&("include_changelog", "false".to_string())));
    }

    #[test]
    fn version_query_non_mod_files_skip_the_loader_filter() {
        let t = instance_target(FABRIC_PACK).unwrap();
        let q = version_query(&t, false).unwrap();
        assert!(q.iter().all(|(k, _)| *k != "loaders"));
        assert!(q.iter().any(|(k, _)| *k == "game_versions"));
    }

    #[test]
    fn version_query_mod_without_known_loader_cannot_be_filtered() {
        let t = InstanceTarget {
            minecraft: "1.20.1".to_string(),
            loader: None,
        };
        assert_eq!(version_query(&t, true), None);
        assert!(version_query(&t, false).is_some());
    }

    #[test]
    fn version_query_escapes_odd_minecraft_version_strings() {
        let t = InstanceTarget {
            minecraft: "1.14 \"x\"".to_string(),
            loader: Some("fabric"),
        };
        let q = version_query(&t, false).unwrap();
        assert_eq!(q[0].1, r#"["1.14 \"x\""]"#);
    }

    #[test]
    fn mod_checks_all_current_is_up_to_date() {
        assert_eq!(status_from_mod_checks(&[Some(false), Some(false)]), UpdateStatus::UpToDate);
    }

    #[test]
    fn mod_checks_partial_failure_is_unknown_not_up_to_date() {
        // The bug: 1 success among failures used to report "Up to date".
        assert_eq!(status_from_mod_checks(&[Some(false), None, None]), UpdateStatus::Unknown);
    }

    #[test]
    fn mod_checks_a_confirmed_newer_version_wins_even_with_failures() {
        assert_eq!(
            status_from_mod_checks(&[None, Some(true), Some(false)]),
            UpdateStatus::UpdateAvailable
        );
    }

    #[test]
    fn mod_checks_empty_or_all_failed_is_unknown() {
        assert_eq!(status_from_mod_checks(&[]), UpdateStatus::Unknown);
        assert_eq!(status_from_mod_checks(&[None, None]), UpdateStatus::Unknown);
    }

    #[test]
    fn version_triplet_ignores_trailing_build_revision() {
        // The whole reason this function exists: the exe's own FileVersion
        // carries a 4th component the GitHub tag doesn't, but both mean the
        // same release.
        assert_eq!(
            PrismLauncherProvider::version_triplet("11.1.0.0"),
            PrismLauncherProvider::version_triplet("11.1.0")
        );
    }

    #[test]
    fn app_version_compare_is_ordered_not_inequality() {
        let c = PrismLauncherProvider::compare_app_versions;
        assert_eq!(c(Some("11.1.0.0"), Some("11.1.0")), UpdateStatus::UpToDate);
        assert_eq!(c(Some("11.0.2.0"), Some("11.1.0")), UpdateStatus::UpdateAvailable);
        assert_eq!(c(Some("9.4.0.0"), Some("10.0.0")), UpdateStatus::UpdateAvailable);
        // Installed build newer than the latest release (dev build).
        assert_eq!(c(Some("11.2.0.0"), Some("11.1.0")), UpdateStatus::UpToDate);
        // Unknown formats never become "update available".
        assert_eq!(c(Some("11.1.0.0"), Some("nightly")), UpdateStatus::Unknown);
        assert_eq!(c(Some("11.1.0.0"), Some("11.2.0-beta")), UpdateStatus::Unknown);
        assert_eq!(c(None, Some("11.1.0")), UpdateStatus::Unknown);
    }

    #[test]
    fn two_part_tags_compare_with_a_zero_patch() {
        let c = PrismLauncherProvider::compare_app_versions;
        assert_eq!(c(Some("11.1"), Some("11.1.0")), UpdateStatus::UpToDate);
        assert_eq!(c(Some("12.0.0.0"), Some("13.0")), UpdateStatus::UpdateAvailable);
        assert_eq!(c(Some("9.4.0.0"), Some("9.4")), UpdateStatus::UpToDate);
        assert_eq!(c(Some("12"), Some("13.0")), UpdateStatus::Unknown);
        assert_eq!(c(Some("1.2.3.4.5"), Some("13.0")), UpdateStatus::Unknown);
    }

    #[test]
    fn release_tag_cache_fresh_stale_and_empty() {
        use std::sync::Mutex;
        use std::time::Instant;
        let fail = || Err::<String, String>("GitHub release check timed out".into());
        // Empty cache + failure: the failure reason, no invented tag.
        let empty = Mutex::new(None);
        assert_eq!(latest_tag_with_cache(&empty, fail), Err("GitHub release check timed out".into()));
        // Success fills the cache; a fresh cache is used without fetching.
        assert_eq!(latest_tag_with_cache(&empty, || Ok("12.0.0".into())), Ok(("12.0.0".into(), None)));
        assert_eq!(
            latest_tag_with_cache(&empty, || panic!("must not fetch")),
            Ok(("12.0.0".into(), None))
        );
        // Stale cache + failure: the old tag, with a note.
        let Some(old) = Instant::now().checked_sub(TAG_FRESH_FOR + Duration::from_secs(3600)) else {
            return;
        };
        let stale = Mutex::new(Some((old, "11.1.0".to_string())));
        let (tag, note) = latest_tag_with_cache(&stale, fail).unwrap();
        assert_eq!(tag, "11.1.0");
        assert!(note.unwrap().contains("checked 7 h ago"));
    }

    #[cfg(windows)]
    #[test]
    fn installed_version_reads_a_real_exe_file_version() {
        let exe =
            std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32\\notepad.exe");
        if !exe.exists() {
            return;
        }
        let v = PrismLauncherProvider::installed_version(&exe).unwrap();
        assert_eq!(v.split('.').filter(|p| p.parse::<u32>().is_ok()).count(), 4, "{v}");
        assert_eq!(
            PrismLauncherProvider::installed_version(std::path::Path::new("C:\\no\\such.exe")),
            None
        );
    }

    #[test]
    fn version_triplet_strips_leading_v() {
        assert_eq!(PrismLauncherProvider::version_triplet("v11.1.0"), vec![11, 1, 0]);
    }

    #[test]
    fn version_triplet_empty_string_does_not_panic() {
        assert_eq!(PrismLauncherProvider::version_triplet(""), Vec::<u32>::new());
    }

    #[test]
    fn version_triplet_two_components_does_not_panic() {
        assert_eq!(PrismLauncherProvider::version_triplet("11.1"), vec![11, 1]);
    }

    #[test]
    fn parse_modrinth_url_extracts_project_and_version_id() {
        let url = "https://cdn.modrinth.com/data/AANobbMI/versions/abc123/sodium.jar";
        assert_eq!(
            PrismLauncherProvider::parse_modrinth_url(url),
            Some(("AANobbMI".to_string(), "abc123".to_string()))
        );
    }

    #[test]
    fn parse_modrinth_url_of_another_host_returns_none() {
        let url = "https://example.com/cdn.modrinth.com/data/AANobbMI/versions/abc123/sodium.jar";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    #[test]
    fn parse_modrinth_url_missing_versions_segment_returns_none() {
        let url = "https://cdn.modrinth.com/data/AANobbMI/abc123/sodium.jar";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    #[test]
    fn parse_modrinth_url_without_the_data_host_path_returns_none() {
        let url = "https://example.com/not-modrinth-at-all";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    #[test]
    fn parse_modrinth_url_rejects_traversal_in_project_id() {
        // Security-fix regression: ".." in the id slot must not slip through.
        let url = "https://cdn.modrinth.com/data/../versions/abc123/sodium.jar";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    #[test]
    fn parse_modrinth_url_rejects_query_injection_in_version_id() {
        let url = "https://cdn.modrinth.com/data/AANobbMI/versions/abc?evil=1/sodium.jar";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    #[test]
    fn parse_modrinth_url_rejects_path_separator_smuggled_via_encoding_attempt() {
        // A slash can't literally land inside one path segment, but a
        // segment that's nothing but disallowed characters (e.g. an
        // accidental double-slash producing an empty id) must still fail
        // closed rather than be treated as valid.
        let url = "https://cdn.modrinth.com/data//versions/abc123/sodium.jar";
        assert_eq!(PrismLauncherProvider::parse_modrinth_url(url), None);
    }

    fn file(path: &str, url: &str) -> ModrinthFile {
        ModrinthFile {
            path: path.to_string(),
            downloads: vec![url.to_string()],
        }
    }

    #[test]
    fn mod_checks_are_deduplicated_and_capped() {
        let mut files: Vec<ModrinthFile> = (0..1500)
            .map(|_| file("mods/same.jar", "https://cdn.modrinth.com/data/AAAA/versions/v1/same.jar"))
            .collect();
        files.extend((0..600).map(|i| file("mods/m.jar", &format!("https://cdn.modrinth.com/data/P{i:04}/versions/v1/m.jar"))));
        files.push(ModrinthFile {
            path: "mods/none.jar".into(),
            downloads: vec![],
        });
        files.push(file("mods/other.jar", "https://example.com/data/BBBB/versions/v1/x.jar"));
        let (checks, capped) = checks_from_index(&ModrinthIndex { files });
        assert!(capped);
        assert_eq!(checks.len(), MAX_MOD_CHECKS);
        assert_eq!(checks.iter().filter(|c| c.0 == "AAAA").count(), 1);
        assert!(checks.iter().all(|c| c.0 != "BBBB"));

        let small = ModrinthIndex {
            files: vec![
                file("mods/a.jar", "https://cdn.modrinth.com/data/AAAA/versions/v1/a.jar"),
                file("mods/a.jar", "https://cdn.modrinth.com/data/AAAA/versions/v1/a.jar"),
            ],
        };
        assert_eq!(checks_from_index(&small), (vec![("AAAA".into(), "v1".into(), true)], false));
    }

    #[test]
    fn modrinth_lookups_are_cached_on_success_only() {
        let cache = ModrinthCache::default();
        let key = || ("AAAA".to_string(), vec![("game_versions", "[\"1.20.1\"]".to_string())]);
        let calls = std::cell::Cell::new(0);
        let fail = || {
            calls.set(calls.get() + 1);
            None
        };
        assert_eq!(cached_latest(&cache, key(), fail), None);
        assert_eq!(cached_latest(&cache, key(), fail), None);
        assert_eq!(calls.get(), 2, "a failure is not cached");
        let ok = || {
            calls.set(calls.get() + 1);
            Some(vec!["v2".to_string()])
        };
        assert_eq!(cached_latest(&cache, key(), ok), Some(vec!["v2".to_string()]));
        assert_eq!(cached_latest(&cache, key(), ok), Some(vec!["v2".to_string()]));
        assert_eq!(calls.get(), 3, "a success is reused");
    }

    #[test]
    fn a_pinned_version_missing_from_the_list_is_unknown() {
        let ids = ["v2".to_string(), "v1".to_string()];
        assert_eq!(pinned_is_outdated(&ids, "v1"), Some(true));
        assert_eq!(pinned_is_outdated(&ids, "v2"), Some(false));
        assert_eq!(pinned_is_outdated(&ids, "v0"), None);
    }
}
