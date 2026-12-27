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
use super::battlenet::{age_text, versions_cached, VersionsCache};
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
#[derive(Deserialize, Clone, Debug, PartialEq)]
struct BuildItem {
    build_id: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default = "default_true")]
    public: bool,
    /// Empty on old builds.
    #[serde(default)]
    version_name: Option<String>,
    /// `2018-03-13T12:35:59+0000`
    #[serde(default)]
    date_published: Option<String>,
}

impl BuildItem {
    /// "1.16 (2018-03-13)": the version name, else the build id, then the
    /// publish date (as GOG gives it) when it has the observed shape.
    fn label(&self) -> String {
        let version = self.version_name.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let name = version.unwrap_or(&self.build_id);
        let date = self.date_published.as_deref().and_then(|d| d.get(..19));
        match date.and_then(|d| valid_install_date(&d.replace('T', " "))) {
            Some(d) => format!("{name} ({})", &d[..10]),
            None => name.to_string(),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Newest default-branch, public build id (items are newest-first).
#[cfg(test)]
fn latest_default_branch_build(resp: BuildsResponse) -> Option<String> {
    default_branch_builds(resp).into_iter().next().map(|b| b.build_id)
}

/// Public default-branch builds, newest first.
fn default_branch_builds(resp: BuildsResponse) -> Vec<BuildItem> {
    resp.items.into_iter().filter(|b| b.branch.is_none() && b.public).collect()
}

/// Installed `BUILDID` against the default branch's builds (review L4). The
/// registry holds no branch name, so the branch is told only by where the
/// installed build appears: newest -> up to date; an older default-branch
/// build -> update available; not listed (a beta/private-branch build, or an
/// unpublished one) -> Unknown with a reason, never "update available".
fn status_against_default_branch(installed: Option<&str>, builds: Option<&[BuildItem]>) -> (UpdateStatus, Option<String>) {
    let Some(installed) = installed else {
        return (UpdateStatus::Unknown, Some("installed build id not found in the registry".into()));
    };
    let Some(builds) = builds else {
        return (UpdateStatus::Unknown, Some("GOG build list could not be fetched".into()));
    };
    match builds.iter().position(|b| b.build_id == installed) {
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

/// Why a lookup gave no build list.
#[derive(Debug)]
enum LookupError {
    /// No answer from the server (offline, dead route, timeout).
    NoAnswer,
    /// The server answered with something unusable (e.g. a delisted product).
    BadAnswer,
}

/// A build list and, when it is an old answer used because asking again
/// failed, its age. `None` = no list.
type BuildsAnswer = Option<(Vec<BuildItem>, Option<std::time::Duration>)>;

/// Build list per product id, in order. Good answers are reused like
/// Battle.net's (10 minutes, up to 6 hours when GOG cannot be reached). Once
/// every request of a batch went unanswered, the rest is not asked in this
/// refresh (review R11 L3); cached answers are still used.
fn lookup_builds(
    ids: &[&str],
    cache: &VersionsCache<Vec<BuildItem>>,
    fetch: impl Fn(&str) -> Result<Vec<BuildItem>, LookupError> + Sync,
) -> Vec<BuildsAnswer> {
    let mut out = Vec::with_capacity(ids.len());
    let mut offline = false;
    let fetch = &fetch;
    for batch in ids.chunks(MAX_CONCURRENT_LOOKUPS) {
        // (answer, whether the server answered; None = not asked)
        let results: Vec<(BuildsAnswer, Option<bool>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .iter()
                .map(|id| {
                    scope.spawn(move || {
                        let mut answered = None;
                        let builds = versions_cached(cache, id, || {
                            if offline {
                                return Err(String::new());
                            }
                            let result = fetch(id);
                            answered = Some(!matches!(result, Err(LookupError::NoAnswer)));
                            result.map_err(|e| format!("{e:?}"))
                        });
                        (builds.ok(), answered)
                    })
                })
                .collect();
            // A panicked lookup becomes "unknown", never a missing game.
            handles.into_iter().map(|h| h.join().unwrap_or((None, None))).collect()
        });
        let any = |state| results.iter().any(|(_, answered)| *answered == Some(state));
        offline |= any(false) && !any(true);
        out.extend(results.into_iter().map(|(builds, _)| builds));
    }
    out
}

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
    /// installed GOG game with that game's public GOG product id in the URL
    /// path, on a refresh, unless a good answer under 10 minutes old is kept
    /// in memory (plus, as with any request, the user's IP
    /// address and reqwest's default headers). No account, cookie, token,
    /// machine id or other local data is sent.
    fn default_builds(client: &reqwest::blocking::Client, product_id: &str) -> Result<Vec<BuildItem>, LookupError> {
        super::uri_safe_id(product_id).map_err(|_| LookupError::BadAnswer)?; // id goes into the URL path
        let url = format!("https://content-system.gog.com/products/{product_id}/os/windows/builds?generation=2");
        let resp = client.get(url).send().map_err(|_| LookupError::NoAnswer)?;
        let body = resp
            .error_for_status()
            .ok()
            .and_then(super::read_body)
            .ok_or(LookupError::BadAnswer)?;
        let builds: BuildsResponse = serde_json::from_slice(&body).map_err(|_| LookupError::BadAnswer)?;
        Ok(default_branch_builds(builds))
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
        // rather than a thread and a fresh client per game (process-wide,
        // shared with Battle.net).
        let client = super::http_client();
        static CACHE: VersionsCache<Vec<BuildItem>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        let latest = lookup_builds(&ids, &CACHE, |id| Self::default_builds(client.ok_or(LookupError::NoAnswer)?, id));

        let games = entries
            .into_iter()
            .zip(latest)
            .map(|(entry, builds)| {
                let list = builds.as_ref().map(|(b, _)| b.as_slice());
                let (status, mut status_reason) = status_against_default_branch(entry.build_id.as_deref(), list);
                if let Some((_, Some(age))) = &builds {
                    let stale = format!("GOG check failed; compared with GOG's answer from {} ago", age_text(*age));
                    status_reason = Some(status_reason.map_or(stale.clone(), |r| format!("{r} ({stale})")));
                }
                Game {
                    launcher: "gog",
                    status,
                    status_reason,
                    id: entry.id,
                    name: entry.name,
                    installed_build: entry.version,
                    latest_build: list
                        .filter(|_| status == UpdateStatus::UpdateAvailable)
                        .and_then(|b| b.first())
                        .map(BuildItem::label),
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

    fn item(id: &str) -> BuildItem {
        BuildItem {
            build_id: id.to_string(),
            branch: None,
            public: true,
            version_name: Some(format!("v{id}")),
            date_published: None,
        }
    }

    fn status(installed: Option<&str>, builds: Option<&[&str]>) -> UpdateStatus {
        let builds: Option<Vec<BuildItem>> = builds.map(|b| b.iter().map(|s| item(s)).collect());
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
        assert!(status_against_default_branch(Some("999"), Some(&[item("101")]))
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
        let labels: Vec<String> = default_branch_builds(builds(real)).iter().map(BuildItem::label).collect();
        assert_eq!(labels, ["1.16 (2018-03-13)", "1411 (2015-01-04)"]); // no version name: the build id
    }

    #[test]
    fn missing_or_odd_label_fields_do_not_break_the_list() {
        let json = r#"{"items":[
            {"build_id":"3","version_name":null,"date_published":null},
            {"build_id":"2","version_name":" 1.2 ","date_published":"13 March 2018, noon"},
            {"build_id":"1"}]}"#;
        let labels: Vec<String> = default_branch_builds(builds(json)).iter().map(BuildItem::label).collect();
        assert_eq!(labels, ["3", "1.2", "1"]);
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

    /// Runs `lookup_builds` and returns the answers and the ids asked for.
    fn lookup(
        ids: &[&str],
        cache: &VersionsCache<Vec<BuildItem>>,
        answer: impl Fn(&str) -> Result<Vec<BuildItem>, LookupError> + Sync,
    ) -> (Vec<BuildsAnswer>, usize) {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let answers = lookup_builds(ids, cache, |id| {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            answer(id)
        });
        (answers, asked.into_inner())
    }

    #[test]
    fn offline_lookups_stop_after_the_first_batch_and_still_use_the_cache() {
        use std::time::{Duration, Instant};
        let ids: Vec<String> = (0..30).map(|i| i.to_string()).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let cache: VersionsCache<Vec<BuildItem>> = VersionsCache::default();
        let hour_ago = Instant::now().checked_sub(Duration::from_secs(3600)).unwrap();
        cache.lock().unwrap().insert("29".into(), (hour_ago, vec![item("old")]));
        let (answers, asked) = lookup(&ids, &cache, |_| Err(LookupError::NoAnswer));
        assert_eq!((answers.len(), asked), (30, MAX_CONCURRENT_LOOKUPS));
        assert!(answers[..29].iter().all(Option::is_none));
        let (builds, age) = answers[29].clone().unwrap();
        assert_eq!(builds[0].label(), "vold"); // a cached answer keeps the version name
        assert!(age.unwrap() >= Duration::from_secs(3600));
    }

    #[test]
    fn unusable_answers_do_not_stop_the_other_lookups() {
        let ids: Vec<String> = (0..20).map(|i| i.to_string()).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let cache = VersionsCache::default();
        let (answers, asked) = lookup(&ids, &cache, |id| match id.parse::<u32>().unwrap() {
            0..8 => Err(LookupError::BadAnswer), // a whole batch of delisted games
            8 => Err(LookupError::NoAnswer),     // one timeout among good answers
            _ => Ok(vec![item(id)]),
        });
        assert_eq!(asked, 20);
        assert_eq!(answers[19], Some((vec![item("19")], None)));
        // Good answers are kept, failures are asked again.
        assert_eq!(lookup(&ids, &cache, |_| Err(LookupError::BadAnswer)).1, 9);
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
