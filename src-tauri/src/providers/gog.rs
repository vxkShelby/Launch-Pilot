// GOG Galaxy provider.
//
// Detection + enumeration: HKLM\SOFTWARE\WOW6432Node\GOG.com\Games, one
// subkey per installed game — this is written by GOG's own installers and
// is present even without Galaxy running, which is why we use it instead of
// parsing galaxy-2.0.db (that file only exists once Galaxy itself has
// touched the game, and even then only holds cover-art metadata, not
// install/version state — confirmed by reading real open-source code that
// consumes it: github.com/beeradmoore/dlss-swapper's GOGLibrary.cs).
// Verified against a real local install: gameID, gameName, path, ver,
// BUILDID, dependsOn (empty string for a base game, non-empty for DLC,
// which we skip) all present as expected.
//
// Update status: REAL, live network check — no local field indicates
// whether a newer build exists, but GOG's own content-system API does:
// https://content-system.gog.com/products/<id>/os/windows/builds?generation=2
// returns every published Windows build for that product, newest first,
// each with a real build_id — no API key, no login, verified live against
// a real installed game on this machine (Celtic Kings - Rage of War,
// product 1207658762). The registry's own BUILDID value (also verified
// present) is the installed build; if it is an older public default-branch
// build, an update is available (see `status_against_default_branch` for the
// beta-branch case). This is the same public endpoint GOG's
// own gogdl downloader and Heroic Games Launcher use. Best-effort: any
// network failure (offline, GOG API down, unpublished/delisted product)
// just falls back to honest Unknown rather than blocking the dashboard.
// trigger_update deep-links into Galaxy via its own registered
// goggalaxy:// protocol, focused on the game's page.
use super::{Game, LauncherProvider, UpdateStatus};
use serde::Deserialize;

pub struct GogProvider;

const GAMES_KEY: &str = "SOFTWARE\\WOW6432Node\\GOG.com\\Games";

#[derive(Deserialize)]
struct BuildsResponse {
    items: Vec<BuildItem>,
}

/// Fields of one builds-endpoint item. Real response for product 1207658762
/// (fetched 2026-11-30): `{"total_count":3,"count":2,"has_private_branches":
/// true,"items":[{"build_id":"51034416826149239","branch":null,"public":true,
/// "version_name":"1.16",...},...]}` — `branch` is `null` for the default
/// branch; `total_count` > `count` with `has_private_branches` shows other
/// branches exist but are not listed. A named branch (beta) is never the
/// update target for a default-branch install.
#[derive(Deserialize)]
struct BuildItem {
    build_id: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default = "default_true")]
    public: bool,
}

fn default_true() -> bool {
    true
}

/// Newest default-branch, public build id (items are newest-first).
#[cfg(test)]
fn latest_default_branch_build(resp: BuildsResponse) -> Option<String> {
    default_branch_builds(resp).into_iter().next()
}

/// Public default-branch build ids, newest first.
fn default_branch_builds(resp: BuildsResponse) -> Vec<String> {
    resp.items
        .into_iter()
        .filter(|b| b.branch.is_none() && b.public)
        .map(|b| b.build_id)
        .collect()
}

/// Installed `BUILDID` against the default branch's builds (review L4). The
/// registry holds no branch name, so the branch is told only by where the
/// installed build appears: newest -> up to date; an older default-branch
/// build -> update available; not listed (a beta/private-branch build, or an
/// unpublished one) -> Unknown with a reason, never "update available".
fn status_against_default_branch(installed: Option<&str>, builds: Option<&[String]>) -> (UpdateStatus, Option<String>) {
    let Some(installed) = installed else {
        return (UpdateStatus::Unknown, Some("installed build id not found in the registry".into()));
    };
    let Some(builds) = builds else {
        return (UpdateStatus::Unknown, Some("GOG build list could not be fetched".into()));
    };
    match builds.iter().position(|b| b == installed) {
        Some(0) => (UpdateStatus::UpToDate, None),
        Some(_) => (UpdateStatus::UpdateAvailable, None),
        None if builds.is_empty() => (UpdateStatus::Unknown, Some("GOG lists no public build for this game".into())),
        None => (
            UpdateStatus::Unknown,
            Some("installed build is not a public default-branch build (beta branch?); its branch cannot be checked".into()),
        ),
    }
}

/// At most this many build lookups in flight at once. They all go to one
/// host, so an unbounded thread-per-game burst only added TLS handshakes.
const MAX_CONCURRENT_LOOKUPS: usize = 8;

/// GOG's `INSTALLDATE` value (`2025-10-20 22:19:49`) passed through only if
/// it has exactly that shape. It is machine-local wall-clock time with no
/// timezone: on the reference machine it reads ~1 minute after the game
/// folder's creation time shown in local time, not UTC. Hence it is exposed
/// as a string, not converted to an epoch.
fn valid_install_date(s: &str) -> Option<String> {
    let b = s.trim().as_bytes();
    let shape = b"dddd-dd-dd dd:dd:dd";
    let ok = b.len() == shape.len()
        && b.iter()
            .zip(shape)
            .all(|(c, p)| if *p == b'd' { c.is_ascii_digit() } else { c == p });
    ok.then(|| String::from_utf8_lossy(b).into_owned())
}

impl GogProvider {
    /// OUTBOUND REQUEST. Sends: one HTTPS GET to content-system.gog.com per
    /// installed GOG game, on every refresh, with that game's public GOG
    /// product id in the URL path (plus, as with any request, the user's IP
    /// address and reqwest's default headers). No account, cookie, token,
    /// machine id or other local data is sent.
    fn default_builds(client: &reqwest::blocking::Client, product_id: &str) -> Option<Vec<String>> {
        super::uri_safe_id(product_id).ok()?; // id goes into the URL path
        let url = format!("https://content-system.gog.com/products/{product_id}/os/windows/builds?generation=2");
        let resp: BuildsResponse = client.get(url).send().ok()?.error_for_status().ok()?.json().ok()?;
        Some(default_branch_builds(resp))
    }
}

impl LauncherProvider for GogProvider {
    fn id(&self) -> &'static str {
        "gog"
    }

    fn display_name(&self) -> &'static str {
        "GOG Galaxy"
    }

    fn detect(&self) -> bool {
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        hklm.open_subkey(GAMES_KEY).is_ok()
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let games_key = hklm.open_subkey(GAMES_KEY).map_err(|_| "GOG Galaxy not installed")?;

        struct Entry {
            id: String,
            name: String,
            version: Option<String>,
            build_id: Option<String>,
            install_date: Option<String>,
        }

        let mut entries = Vec::new();
        for subkey_name in games_key.enum_keys().flatten() {
            let Ok(game_key) = games_key.open_subkey(&subkey_name) else {
                continue;
            };

            let depends_on: String = game_key.get_value("dependsOn").unwrap_or_default();
            if !depends_on.is_empty() {
                continue; // DLC entry, not a standalone game
            }

            let Ok(id) = game_key.get_value::<String, _>("gameID") else {
                continue;
            };
            let Ok(name) = game_key.get_value::<String, _>("gameName") else {
                continue;
            };

            // Real bug report: a game the user removed still showed up here.
            // GOG's own uninstaller is supposed to delete this whole subkey,
            // but doesn't always (a manually-deleted install folder, or an
            // interrupted uninstall, leaves the registry key behind) — this
            // key alone was never proof the game is still actually there.
            // `path` is the same real per-game field `game_icon_source`
            // already trusts for the exe; skip the entry if that folder is
            // gone rather than reporting an install that no longer exists.
            let path: String = game_key.get_value("path").unwrap_or_default();
            if !path.is_empty() && !std::path::Path::new(&path).exists() {
                continue;
            }

            let version: Option<String> = game_key.get_value("ver").ok();
            let build_id: Option<String> = game_key.get_value("BUILDID").ok();
            let install_date = game_key
                .get_value::<String, _>("INSTALLDATE")
                .ok()
                .and_then(|s| valid_install_date(&s));
            entries.push(Entry {
                id,
                name,
                version,
                build_id,
                install_date,
            });
        }

        // Each entry's latest-build lookup is its own network round-trip
        // (up to the 4s timeout), so they run concurrently — but in bounded
        // batches over ONE shared client (one TLS config + connection pool)
        // rather than a thread and a fresh client per game.
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(4))
            .connect_timeout(std::time::Duration::from_secs(2))
            .build()
            .ok();
        let mut latest: Vec<Option<Vec<String>>> = Vec::with_capacity(entries.len());
        for batch in entries.chunks(MAX_CONCURRENT_LOOKUPS) {
            let results: Vec<Option<Vec<String>>> = std::thread::scope(|scope| {
                let handles: Vec<_> = batch
                    .iter()
                    .map(|entry| {
                        let client = client.as_ref();
                        scope.spawn(move || client.and_then(|c| Self::default_builds(c, &entry.id)))
                    })
                    .collect();
                // A panicked lookup becomes "unknown", never a missing game.
                handles.into_iter().map(|h| h.join().unwrap_or(None)).collect()
            });
            latest.extend(results);
        }

        let games = entries
            .into_iter()
            .zip(latest)
            .map(|(entry, builds)| {
                let (status, status_reason) = status_against_default_branch(entry.build_id.as_deref(), builds.as_deref());
                Game {
                    launcher: "gog",
                    status,
                    status_reason,
                    id: entry.id,
                    name: entry.name,
                    installed_build: entry.version,
                    install_date: entry.install_date,
                    ..Game::default()
                }
            })
            .collect();
        Ok(games)
    }

    // NOT verified locally — GOG Galaxy client itself isn't installed on
    // this machine (only game registry entries are). CORROBORATED: the
    // client's own installer and multiple open-source tools that detect it
    // running (e.g. Heroic Games Launcher's Windows process checks) use
    // "GalaxyClient.exe" as its process/image name.
    fn process_names(&self) -> &'static [&'static str] {
        &["GalaxyClient.exe"]
    }

    // Real, verified live: HKLM\...\GOG.com\GalaxyClient\paths\client (the
    // install dir, "X:\GOG Galaxy") plus \GalaxyClient\clientExecutable
    // ("GalaxyClient.exe") combine into the real exe path — confirmed to
    // exist on disk on this machine. detect()/list_games() intentionally
    // don't rely on this key (it's separate from the per-game Games key
    // they use, and this project's own docs note the Galaxy client itself
    // wasn't otherwise verified installed) — but the registry key is real
    // regardless, so it's fine to use just for the icon.
    fn icon_source(&self) -> Option<std::path::PathBuf> {
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let key = hklm.open_subkey("SOFTWARE\\WOW6432Node\\GOG.com\\GalaxyClient").ok()?;
        let exe_name: String = key.get_value("clientExecutable").ok()?;
        let client_dir: String = key.open_subkey("paths").ok()?.get_value("client").ok()?;
        Some(std::path::PathBuf::from(client_dir).join(exe_name))
    }

    fn trigger_update(&self, game_id: &str) -> Result<(), String> {
        // Empty id = launcher-level "Open": start the Galaxy client itself
        // (path from the registry value `icon_source` already uses).
        if game_id.is_empty() {
            let exe = self.icon_source().ok_or("GOG Galaxy client not found")?;
            return super::spawn_exe(&exe, None);
        }
        let id = super::uri_safe_id(game_id)?;
        super::open_uri(&format!("goggalaxy://openGameView/{id}"))
    }

    // GOG's own per-game registry entry has a real, exact `exe` value
    // (verified live: "X:\GOG Galaxy\Games\Celtic Kings\Celtic Kings.exe")
    // — no heuristic needed, unlike providers that only know an install
    // folder.
    // Same staleness class `list_games` already guards against for the
    // install `path` value: a registry `exe` value can outlive the actual
    // file (interrupted uninstall, manually deleted install). A stale icon
    // path is harmless on its own (extract_icon_data_uri already checks
    // existence), but this path is also what `launch()` spawns — checking
    // here means a stale entry fails the same honest way in both places
    // instead of relying on Command::spawn's own error.
    fn game_icon_source(&self, game_id: &str) -> Option<std::path::PathBuf> {
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let exe: String = hklm.open_subkey(GAMES_KEY).ok()?.open_subkey(game_id).ok()?.get_value("exe").ok()?;
        let path = std::path::PathBuf::from(exe);
        if !path.exists() {
            return None;
        }
        Some(path)
    }

    // Same real exe path already resolved for the game's icon — no separate
    // launch-target heuristic.
    // Working directory: the registry's own `workingDir` value (present next
    // to `exe`; "X:\GOG Galaxy\Games\Celtic Kings" on the reference machine),
    // falling back to the exe's folder.
    fn launch(&self, game_id: &str) -> Result<(), String> {
        let path = self.game_icon_source(game_id).ok_or("no verified exe path for this game")?;
        let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let working_dir: Option<String> = hklm
            .open_subkey(GAMES_KEY)
            .ok()
            .and_then(|k| k.open_subkey(game_id).ok())
            .and_then(|k| k.get_value("workingDir").ok());
        super::spawn_exe(&path, working_dir.as_deref().filter(|d| !d.is_empty()).map(std::path::Path::new))
    }

    fn supports_launch(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(installed: Option<&str>, builds: Option<&[&str]>) -> UpdateStatus {
        let builds: Option<Vec<String>> = builds.map(|b| b.iter().map(|s| s.to_string()).collect());
        status_against_default_branch(installed, builds.as_deref()).0
    }

    #[test]
    fn older_default_branch_build_reports_update_available() {
        assert_eq!(status(Some("100"), Some(&["101", "100"])), UpdateStatus::UpdateAvailable);
    }

    #[test]
    fn newest_default_branch_build_is_up_to_date() {
        assert_eq!(status(Some("101"), Some(&["101", "100"])), UpdateStatus::UpToDate);
    }

    #[test]
    fn beta_build_not_on_the_default_branch_is_unknown_with_a_reason() {
        assert_eq!(status(Some("999"), Some(&["101", "100"])), UpdateStatus::Unknown);
        assert!(status_against_default_branch(Some("999"), Some(&["101".to_string()]))
            .1
            .unwrap()
            .contains("beta"));
    }

    #[test]
    fn missing_installed_or_latest_build_is_unknown() {
        assert_eq!(status(None, Some(&["101"])), UpdateStatus::Unknown);
        assert_eq!(status(Some("100"), None), UpdateStatus::Unknown);
        assert_eq!(status(None, None), UpdateStatus::Unknown);
        assert_eq!(status(Some("100"), Some(&[])), UpdateStatus::Unknown);
    }

    fn builds(json: &str) -> BuildsResponse {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn real_response_shape_picks_newest_default_branch_build() {
        // Trimmed real response for product 1207658762.
        let real = r#"{"total_count":3,"count":2,"items":[
            {"build_id":"51034416826149239","product_id":"1207658762","os":"windows","branch":null,"version_name":"1.16","tags":["csb_10_3_0_w_2"],"public":true,"date_published":"2018-03-13T12:35:59+0000","generation":2},
            {"build_id":"1411","product_id":"1207658762","os":"windows","branch":null,"version_name":"","tags":[],"public":true,"date_published":"2015-01-04T23:27:17+0000","generation":1,"legacy_build_id":26785637}],
            "has_private_branches":true}"#;
        assert_eq!(latest_default_branch_build(builds(real)), Some("51034416826149239".to_string()));
    }

    #[test]
    fn newer_beta_branch_build_is_not_the_update_target() {
        // Same shape with a newer item on a named branch in front.
        let json = r#"{"items":[
            {"build_id":"999","branch":"beta","public":true},
            {"build_id":"500","branch":null,"public":false},
            {"build_id":"100","branch":null,"public":true}]}"#;
        assert_eq!(latest_default_branch_build(builds(json)), Some("100".to_string()));
        assert_eq!(
            latest_default_branch_build(builds(r#"{"items":[{"build_id":"9","branch":"beta"}]}"#)),
            None
        );
    }

    #[test]
    fn install_date_passes_only_the_observed_shape() {
        assert_eq!(valid_install_date("2025-10-20 22:19:49"), Some("2025-10-20 22:19:49".to_string()));
        assert_eq!(valid_install_date(" 2025-10-20 22:19:49 "), Some("2025-10-20 22:19:49".to_string()));
        for bad in [
            "",
            "2025-10-20",
            "20.10.2025 22:19:49",
            "2025-10-20T22:19:49",
            "abcd-ef-gh ii:jj:kk",
        ] {
            assert_eq!(valid_install_date(bad), None, "{bad:?}");
        }
    }
}
