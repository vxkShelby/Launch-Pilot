// Steam reference provider.
//
// Detection: SteamPath from HKCU\Software\Valve\Steam (written by the Steam
// client itself on every launch).
// Library discovery: <SteamPath>/steamapps/libraryfolders.vdf lists every
// library folder as a numbered block with a "path" key.
// Game enumeration: each library's steamapps/appmanifest_<appid>.acf holds
// one flat "AppState" block per installed game.
// Update detection: Steam's own "StateFlags" bitfield (values verified
// against a real install, not guessed):
//   1=Uninstalled 2=UpdateRequired 4=FullyInstalled 8=Encrypted 16=Locked
//   32=FilesMissing 64=AppRunning 128=FilesCorrupt
// The "actively downloading right now" bit is 1024, not the 256 this file
// previously assumed (an older, unverified guess) — corrected after a real
// user's live StateFlags dump showed every merely-queued pending update at
// StateFlags=6 (2|4) while the two games actually mid-download that moment
// both read 1030 (2|4|1024), confirmed live against Steam's own progress
// bars for those exact two titles (RoadCraft, War Thunder) on 2026-09-19.
// A game also carries "buildid" (installed) vs "TargetBuildID" (what Steam
// wants installed next); TargetBuildID is "0" when Steam hasn't queued one.
use super::{Game, LauncherProvider, UpdateStatus};
use crate::steam_common;
use crate::vdf;
use std::path::{Path, PathBuf};

const STATE_UPDATE_REQUIRED: u64 = 2;
const STATE_FULLY_INSTALLED: u64 = 4;
const STATE_UPDATE_RUNNING: u64 = 1024;

/// Steam appids that have an appmanifest but are not games, so they get no
/// row, no Launch button and no place in the pending count. Only ids seen on
/// the reference machine are listed. Other tools and applications keep their
/// row: `Game::not_a_game`, from Steam's app index, marks them.
///   228980 "Steamworks Common Redistributables" (installdir "Steamworks
///   Shared") — Steam's shared runtime installers (DirectX, VC++ ...).
/// Proton / Steam Linux Runtime / SDK appids were not present locally and
/// are deliberately not guessed here.
const NON_GAME_APPIDS: &[&str] = &["228980"];

/// Standalone so it can be unit-tested directly against raw StateFlags/
/// buildid combinations without needing a real manifest file on disk — this
/// exact decision has already shipped two real bugs (see file-top comment),
/// both caught only via a live user bug report, so it gets its own tests.
///
/// Bit 1024 means Steam is actively streaming bytes for this game right
/// now — checked before UpdateRequired (2), which every observed
/// mid-download game also carried (both bits set together: 1030 =
/// 1024|4|2). Real bug fixed here, reported by a user: an earlier version
/// of this check tested bit 256 instead, a guess that turned out wrong — a
/// live StateFlags dump from that user's own machine (see file-top comment)
/// never showed 256 anywhere, and showed 1024 set on exactly the two games
/// actively downloading at that moment (confirmed against Steam's own
/// progress bars for those two), with every other pending-but-queued game
/// at a plain 6.
fn derive_status(flags: u64, buildid: Option<&str>, target_buildid: Option<&str>) -> UpdateStatus {
    if flags & STATE_UPDATE_RUNNING != 0 {
        UpdateStatus::Updating
    } else if flags & STATE_UPDATE_REQUIRED != 0 {
        UpdateStatus::UpdateAvailable
    } else if let (Some(b), Some(t)) = (buildid, target_buildid) {
        if t != "0" && t != b {
            UpdateStatus::UpdateAvailable
        } else if flags & STATE_FULLY_INSTALLED != 0 {
            UpdateStatus::UpToDate
        } else {
            UpdateStatus::Unknown
        }
    } else if flags & STATE_FULLY_INSTALLED != 0 {
        UpdateStatus::UpToDate
    } else {
        UpdateStatus::Unknown
    }
}

/// Reads a manifest field as a number. Steam writes every value as a quoted
/// string; a missing or non-numeric key is `None`.
fn num(state: &std::collections::HashMap<String, vdf::Value>, key: &str) -> Option<u64> {
    state.get(key).and_then(|v| v.as_str()).and_then(|s| s.parse().ok())
}

/// Pure manifest -> `Game` step (no file I/O) so the field handling can be
/// tested against manifest-shaped text.
///
/// Pending-update numbers (`BytesToDownload`, `BytesDownloaded`,
/// `ScheduledAutoUpdate`) are only reported while the status is
/// `UpdateAvailable`/`Updating`: on every idle manifest checked on the
/// reference machine `BytesToDownload == BytesDownloaded` and non-zero, i.e.
/// the *previous* update's totals are left behind, so reading them
/// unconditionally would show a stale size on an up-to-date game.
/// Semantics are inferred from observed data, not from Valve documentation:
/// on the one live pending game seen (appid 730, StateFlags 6) these read
/// BytesToDownload=4869745696, BytesDownloaded=0 and a ScheduledAutoUpdate
/// in the future. Values mid-download (StateFlags 1030) were not observed
/// first-hand.
///
/// `LastPlayed` / `ScheduledAutoUpdate` are 0 when unset, which is reported
/// as `None` (not "never"/"now").
#[cfg(test)]
fn game_from_manifest(content: &str) -> Option<Game> {
    game_from_state(vdf::parse(content)?.get("AppState")?.as_block()?)
}

fn game_from_state(state: &std::collections::HashMap<String, vdf::Value>) -> Option<Game> {
    let id = state.get("appid")?.as_str()?.to_string();
    if NON_GAME_APPIDS.contains(&id.as_str()) {
        return None;
    }
    let name = state.get("name")?.as_str()?.to_string();
    let flags = num(state, "StateFlags").unwrap_or(0);
    let buildid = state.get("buildid").and_then(|v| v.as_str());
    let target_buildid = state.get("TargetBuildID").and_then(|v| v.as_str());

    let status = derive_status(flags, buildid, target_buildid);
    let pending = matches!(status, UpdateStatus::UpdateAvailable | UpdateStatus::Updating);
    let nonzero = |v: Option<u64>| v.filter(|n| *n != 0);
    let to_download = if pending { nonzero(num(state, "BytesToDownload")) } else { None };

    Some(Game {
        launcher: "steam",
        id,
        name,
        installed_build: buildid.map(String::from),
        status,
        size_bytes: num(state, "SizeOnDisk"),
        last_updated: num(state, "LastUpdated"),
        last_played: nonzero(num(state, "LastPlayed")),
        update_bytes_total: to_download,
        update_bytes_done: if to_download.is_some() {
            num(state, "BytesDownloaded")
        } else {
            None
        },
        update_scheduled: if pending {
            nonzero(num(state, "ScheduledAutoUpdate"))
        } else {
            None
        },
        latest_build: target_buildid
            .filter(|t| !t.is_empty() && *t != "0" && buildid.is_some_and(|b| b != *t))
            .map(String::from),
        ..Game::default()
    })
}

/// Joins the skipped-libraries text with a note that Steam is not running.
/// `running` empty = the process list could not be read: no note. No games:
/// no note either, there are no statuses for it to be about.
fn steam_notice(skipped: Option<String>, running: &std::collections::HashSet<String>, has_games: bool) -> Option<String> {
    let closed = has_games && !running.is_empty() && !running.contains("steam.exe");
    let note = closed.then(|| "Steam is not running: statuses come from what Steam last wrote to disk".to_string());
    match (skipped, note) {
        (Some(s), Some(n)) => Some(format!("{s}. {n}")),
        (s, n) => s.or(n),
    }
}

pub struct SteamProvider;

impl SteamProvider {
    fn steam_path(&self) -> Option<PathBuf> {
        steam_common::steam_path()
    }

    fn library_paths(&self, steam_path: &Path) -> Vec<PathBuf> {
        steam_common::library_paths(steam_path)
    }
}

/// `HKCU\Software\Valve\Steam\ActiveProcess\ActiveUser` (the signed-in
/// account id, which names the `userdata\<id>` folder). 0 = nobody signed in
/// (Steam closed or signed out).
fn active_user() -> Option<u32> {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Valve\\Steam\\ActiveProcess")
        .ok()?;
    key.get_value::<u32, _>("ActiveUser").ok().filter(|id| *id != 0)
}

/// Account whose play time is shown: the signed-in one, else (Steam closed,
/// review R4 M4) the `userdata\<id>` whose `config\localconfig.vdf` was
/// written last. Checked read-only on the reference machine (3 accounts,
/// Steam running): the newest localconfig.vdf belonged to `ActiveUser`.
/// `loginusers.vdf` is not used: it carries account names, and its
/// `MostRecent` key was absent there (only `timestamp`).
fn play_time_user(steam_path: &Path) -> Option<u32> {
    active_user().or_else(|| {
        let folders = std::fs::read_dir(steam_path.join("userdata")).ok()?.flatten().filter_map(|e| {
            let modified = e
                .path()
                .join("config\\localconfig.vdf")
                .metadata()
                .and_then(|m| m.modified())
                .ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), modified))
        });
        newest_user(folders)
    })
}

/// Numeric folder name with the newest time; non-account folders (`0`,
/// `ac`, ...) are skipped.
fn newest_user(folders: impl Iterator<Item = (String, std::time::SystemTime)>) -> Option<u32> {
    folders
        .filter_map(|(name, t)| Some((name.parse::<u32>().ok().filter(|id| *id != 0)?, t)))
        .max_by_key(|(_, t)| *t)
        .map(|(id, _)| id)
}

/// Case-insensitive key lookup: Steam writes `Apps` / `apps`, `Playtime` /
/// `playTime` depending on client version.
fn get_ci<'a>(map: &'a std::collections::HashMap<String, vdf::Value>, key: &str) -> Option<&'a vdf::Value> {
    map.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

/// appid -> `Playtime` from localconfig.vdf
/// (`UserLocalConfigStore/Software/Valve/Steam/Apps/<appid>/Playtime`,
/// verified on the reference machine). Only the `Apps` subtree is read; the
/// rest of the file (friends, account data) is never used. Unit: minutes,
/// INFERRED (see `Game::play_time_minutes`).
fn playtimes_from_localconfig(content: &str) -> std::collections::HashMap<String, u64> {
    let root = vdf::parse(content).unwrap_or_default();
    let apps = ["UserLocalConfigStore", "Software", "Valve", "Steam", "Apps"]
        .iter()
        .try_fold(&root, |map, key| get_ci(map, key)?.as_block());
    apps.map(|apps| {
        apps.iter()
            .filter_map(|(appid, v)| Some((appid.clone(), get_ci(v.as_block()?, "Playtime")?.as_str()?.parse().ok()?)))
            .collect()
    })
    .unwrap_or_default()
}

/// Workshop items with an update Steam knows about: entries of
/// `AppWorkshop/WorkshopItemDetails` whose `manifest` and `latest_manifest`
/// are both present and differ. `None` when the file has no such block.
/// UNOBSERVED pending state: on the reference machine all 416 items matched
/// and every `NeedsUpdate` was 0, so the "differs" case is inferred from the
/// key names. Steam refreshes `latest_manifest` only when it checks.
fn workshop_pending(content: &str) -> Option<u32> {
    let root = vdf::parse(content)?;
    let details = get_ci(root.get("AppWorkshop")?.as_block()?, "WorkshopItemDetails")?.as_block()?;
    let differs = |item: &vdf::Value| -> Option<bool> {
        let b = item.as_block()?;
        Some(get_ci(b, "manifest")?.as_str()? != get_ci(b, "latest_manifest")?.as_str()?)
    };
    Some(details.values().filter(|v| differs(v) == Some(true)).count() as u32)
}

/// Title and unix time of the newest update post in Steam's own news cache,
/// `userdata\<account>\config\librarycache\<appid>.json`: a list of `[key, {data}]`
/// pairs, of which `activityfeed` holds the posts. Steam writes the file (seen,
/// not documented), so the post can be old and need not be about the update that
/// waits. The event types are the ones seen there as "Small Update / Patch
/// Notes", "Regular Update" and "Major Update".
fn cached_news(json: &str) -> Option<(String, u64)> {
    const UPDATE_POSTS: std::ops::RangeInclusive<u64> = 12..=14;
    const MAX_TITLE: usize = 160;
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let feed = root.as_array()?.iter().find(|pair| pair[0] == "activityfeed")?;
    let post = |entry: &serde_json::Value| {
        let details = &entry["details"];
        details["eType"].as_u64().filter(|t| UPDATE_POSTS.contains(t))?;
        let time = details["rtPostTime"].as_u64().filter(|t| *t > 0)?;
        let title: String = details["strTitle"]
            .as_str()?
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TITLE)
            .collect();
        (!title.trim().is_empty()).then(|| (title.trim().to_string(), time))
    };
    feed[1]["data"].as_array()?.iter().filter_map(post).max_by_key(|(_, time)| *time)
}

/// Opens the game's news page on Steam's website in the default browser.
pub fn open_news(game_id: &str) -> Result<(), String> {
    super::shell_execute(&news_url(game_id)?, None).map_err(|e| format!("could not open the browser: {e}"))
}

fn news_url(game_id: &str) -> Result<String, String> {
    let id: u32 = game_id.parse().map_err(|_| "invalid game id")?;
    Ok(format!("https://store.steampowered.com/news/app/{id}"))
}

impl LauncherProvider for SteamProvider {
    fn id(&self) -> &'static str {
        "steam"
    }

    fn display_name(&self) -> &'static str {
        "Steam"
    }

    fn detect(&self) -> bool {
        self.steam_path().is_some_and(|p| p.join("steam.exe").exists())
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let steam_path = self.steam_path().ok_or("Steam not installed")?;
        let config = play_time_user(&steam_path).map(|id| steam_path.join(format!("userdata\\{id}\\config")));
        let playtimes = config
            .as_ref()
            .and_then(|c| super::read_text_capped(c.join("localconfig.vdf")).ok())
            .map(|c| playtimes_from_localconfig(&c))
            .unwrap_or_default();
        let rows = steam_common::manifests()
            .iter()
            .filter_map(|m| Some((m, game_from_state(m.state.as_ref()?)?)))
            .map(|(m, mut g)| {
                g.play_time_minutes = playtimes.get(&g.id).copied();
                // file_appid comes from a file name, like below.
                g.cached_news = config
                    .as_ref()
                    .and_then(|c| super::read_text_capped(c.join("librarycache").join(format!("{}.json", m.file_appid))).ok())
                    .and_then(|json| cached_news(&json));
                g.not_a_game = steam_common::is_not_a_game(&steam_path, &g.id);
                // Same library as the manifest; file_appid comes from a file name, so it holds no path separator.
                g.workshop_pending =
                    super::read_text_capped(m.steamapps.join("workshop").join(format!("appworkshop_{}.acf", m.file_appid)))
                        .ok()
                        .and_then(|c| workshop_pending(&c));
                g
            })
            .collect();
        Ok(steam_common::unique_rows(rows))
    }

    fn notice(&self, games: &[Game]) -> Option<String> {
        let skipped = steam_common::skipped_libraries_notice(&self.steam_path()?);
        steam_notice(skipped, &super::running_process_names(), !games.is_empty())
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["steam.exe"]
    }

    fn icon_source(&self) -> Option<PathBuf> {
        Some(self.steam_path()?.join("steam.exe"))
    }

    // Steam's own manifest gives an installdir but never a launch exe
    // (that lives in localconfig.vdf's launch options, a much messier
    // per-user file) — same disclosed "matching/largest exe" heuristic
    // used for Ubisoft, applied to the real install folder.
    fn game_icon_source(&self, game_id: &str) -> Option<PathBuf> {
        let steam_path = self.steam_path()?;
        for library in self.library_paths(&steam_path) {
            let manifest = library.join("steamapps").join(format!("appmanifest_{game_id}.acf"));
            let Ok(content) = super::read_text_capped(&manifest) else {
                continue;
            };
            let Some(root) = crate::vdf::parse(&content) else {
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
            let Some(game_dir) = steam_common::game_dir(&library.join("steamapps"), installdir) else {
                continue;
            };
            if let Some(exe) = super::find_main_exe(&game_dir) {
                return Some(exe);
            }
        }
        None
    }

    /// The library folder whose `steamappsppmanifest_<id>.acf` exists:
    /// Steam downloads the update into that same library's `steamapps`.
    fn install_root(&self, game_id: &str) -> Option<PathBuf> {
        super::uri_safe_id(game_id).ok()?;
        let steam_path = self.steam_path()?;
        self.library_paths(&steam_path)
            .into_iter()
            .find(|lib| lib.join("steamapps").join(format!("appmanifest_{game_id}.acf")).is_file())
    }

    fn trigger_update(&self, game_id: &str) -> Result<(), String> {
        // Empty id = the launcher-level "Open" button: start the Steam client
        // itself (the exe detect() already checks for) instead of opening a
        // meaningless steam://validate/ URI.
        if game_id.is_empty() {
            let exe = self.steam_path().ok_or("Steam not installed")?.join("steam.exe");
            return super::spawn_exe(&exe, None);
        }
        // No public "force update" API exists for Steam. steam://validate
        // is Valve's own documented mechanism for re-verifying a game's
        // files, which re-downloads anything missing or out of date.
        super::open_uri(&validate_uri(game_id)?)
    }

    // steam://rungameid/<appid> is Valve's own documented protocol — the
    // exact mechanism Steam's own store-page "Play" button uses, so Steam
    // itself resolves the real launch target instead of LaunchPilot
    // guessing one. This replaces an earlier exe-spawn approach (via
    // game_icon_source/find_main_exe) that crashed live on this machine:
    // 3DMark's manifest carries "InstallScripts" (Steam's signal for a
    // custom install wrapper) and has no single main exe, so the heuristic
    // picked a Steam-invoked setup stub (SystemInfoSetupAssistant.exe) that
    // crashes with STATUS_ACCESS_VIOLATION (0xC0000005) run standalone.
    // rungameid hands the problem to Steam, which already knows how to
    // launch any of its games correctly — install-script/multi-exe games
    // included — so no InstallScripts guard is needed here anymore. Same
    // `open_uri` (ShellExecuteW) protocol-URI pattern used by trigger_update.
    fn launch(&self, game_id: &str) -> Result<(), String> {
        super::open_uri(&run_uri(game_id)?)
    }

    fn supports_launch(&self) -> bool {
        true
    }
}

/// `steam://validate/<appid>` for Update; the id must pass `uri_safe_id`.
pub fn validate_uri(game_id: &str) -> Result<String, String> {
    Ok(format!("steam://validate/{}", super::uri_safe_id(game_id)?))
}

/// `steam://rungameid/<appid>` for Launch; the id must pass `uri_safe_id`.
pub fn run_uri(game_id: &str) -> Result<String, String> {
    Ok(format!("steam://rungameid/{}", super::uri_safe_id(game_id)?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_and_launch_uris_are_built_only_from_safe_ids() {
        assert_eq!(super::validate_uri("730").unwrap(), "steam://validate/730");
        assert_eq!(super::run_uri("730").unwrap(), "steam://rungameid/730");
        for bad in ["730/../x", "7 30", "", "730?x=1"] {
            assert!(super::validate_uri(bad).is_err(), "{bad}");
            assert!(super::run_uri(bad).is_err(), "{bad}");
        }
    }

    use super::*;

    /// Manifest-shaped fixture: field names, order and tab layout copied
    /// from real appmanifest files on the reference machine. The numbers in
    /// the pending test are the ones read from appid 730 (StateFlags 6).
    /// The mid-download test (flags 1030) reuses the shape with invented
    /// progress numbers — synthetic, there only to exercise the parser.
    fn manifest(flags: u32, buildid: u64, target: u64, to_dl: u64, dl: u64, sched: u64, last_played: u64) -> String {
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"730\"\n\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"LastUpdated\"\t\t\"1794469273\"\n\t\"LastPlayed\"\t\t\"{last_played}\"\n\t\"SizeOnDisk\"\t\t\"15014558867\"\n\t\"buildid\"\t\t\"{buildid}\"\n\t\"BytesToDownload\"\t\t\"{to_dl}\"\n\t\"BytesDownloaded\"\t\t\"{dl}\"\n\t\"TargetBuildID\"\t\t\"{target}\"\n\t\"ScheduledAutoUpdate\"\t\t\"{sched}\"\n}}\n"
        )
    }

    #[test]
    fn pending_manifest_exposes_download_size_and_schedule() {
        let g = game_from_manifest(&manifest(6, 26598758, 26748068, 4869745696, 0, 1795929385, 1793305048)).unwrap();
        assert_eq!(g.status, UpdateStatus::UpdateAvailable);
        assert_eq!(g.update_bytes_total, Some(4869745696));
        assert_eq!(g.update_bytes_done, Some(0));
        assert_eq!(g.update_scheduled, Some(1795929385));
        assert_eq!(g.last_played, Some(1793305048));
        assert_eq!(g.last_updated, Some(1794469273));
        assert_eq!(g.size_bytes, Some(15014558867));
    }

    #[test]
    fn latest_build_is_the_target_only_when_it_differs() {
        let latest = |build, target| game_from_manifest(&manifest(6, build, target, 0, 0, 0, 0)).unwrap().latest_build;
        assert_eq!(latest(26598758, 26748068).as_deref(), Some("26748068"));
        assert_eq!(latest(5, 5), None);
        assert_eq!(latest(5, 0), None); // "0" = nothing queued
        let no_installed = manifest(6, 5, 7, 0, 0, 0, 0).replace("\"buildid\"", "\"other\"");
        assert_eq!(game_from_manifest(&no_installed).unwrap().latest_build, None);
    }

    #[test]
    fn steam_closed_note_joins_the_skipped_libraries_notice() {
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<std::collections::HashSet<_>>();
        let (closed, open, unreadable) = (set(&["explorer.exe", "steamwebhelper.exe"]), set(&["steam.exe"]), set(&[]));
        let skipped = || Some("1 Steam library is not shown".to_string());
        let note = "Steam is not running: statuses come from what Steam last wrote to disk";
        assert_eq!(steam_notice(None, &closed, true).as_deref(), Some(note));
        assert_eq!(
            steam_notice(skipped(), &closed, true),
            Some(format!("1 Steam library is not shown. {note}"))
        );
        for running in [&open, &unreadable] {
            assert_eq!(steam_notice(None, running, true), None);
            assert_eq!(steam_notice(skipped(), running, true), skipped());
        }
        // An empty list shows the notice as "Check failed": a closed Steam is not a failure.
        assert_eq!(steam_notice(None, &closed, false), None);
        assert_eq!(steam_notice(skipped(), &closed, false), skipped());
    }

    #[test]
    fn mid_download_manifest_reports_progress() {
        let g = game_from_manifest(&manifest(1030, 100, 101, 5000, 1200, 0, 0)).unwrap();
        assert_eq!(g.status, UpdateStatus::Updating);
        assert_eq!(g.update_bytes_total, Some(5000));
        assert_eq!(g.update_bytes_done, Some(1200));
        assert_eq!(g.update_scheduled, None); // 0 = nothing scheduled
        assert_eq!(g.last_played, None); // 0 = unset, not "never played"
    }

    #[test]
    fn idle_manifest_hides_leftover_update_numbers() {
        // Real idle manifests keep BytesToDownload == BytesDownloaded from the
        // previous update; they must not surface on an up-to-date game.
        let g = game_from_manifest(&manifest(4, 26504054, 26504054, 3444272, 3444272, 0, 1752520007)).unwrap();
        assert_eq!(g.status, UpdateStatus::UpToDate);
        assert_eq!(g.update_bytes_total, None);
        assert_eq!(g.update_bytes_done, None);
        assert_eq!(g.update_scheduled, None);
        assert_eq!(g.last_played, Some(1752520007));
    }

    #[test]
    fn pending_with_zero_bytes_to_download_reports_no_size() {
        let g = game_from_manifest(&manifest(6, 1, 2, 0, 0, 0, 0)).unwrap();
        assert_eq!(g.status, UpdateStatus::UpdateAvailable);
        assert_eq!(g.update_bytes_total, None);
        assert_eq!(g.update_bytes_done, None);
    }

    #[test]
    fn steamworks_redistributables_manifest_is_not_a_game() {
        // Head of the reference machine's appmanifest_228980.acf.
        let redist = "\"AppState\"\n{\n\t\"appid\"\t\t\"228980\"\n\t\"universe\"\t\t\"1\"\n\t\"name\"\t\t\"Steamworks Common Redistributables\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Steamworks Shared\"\n\t\"buildid\"\t\t\"24098430\"\n\t\"TargetBuildID\"\t\t\"24098430\"\n}\n";
        assert!(game_from_manifest(redist).is_none());
        assert!(game_from_manifest(&manifest(4, 1, 1, 0, 0, 0, 0)).is_some());
    }

    /// Shape of the reference machine's localconfig.vdf (other sections and
    /// timestamps trimmed/made up; the 730 Playtime value is the real one).
    const LOCALCONFIG: &str = "\"UserLocalConfigStore\"\n{\n\t\"Friends\"\n\t{\n\t\t\"Apps\"\t\"x\"\n\t}\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"Apps\"\n\t\t\t\t{\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1789462711\"\n\t\t\t\t\t\t\"Playtime\"\t\t\"41045\"\n\t\t\t\t\t\t\"cloud\"\n\t\t\t\t\t\t{\n\t\t\t\t\t\t\t\"last_sync_state\"\t\t\"synchronized\"\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n\t\t\t\t\t\"440\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"playTime\"\t\t\"12\"\n\t\t\t\t\t}\n\t\t\t\t\t\"570\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";

    #[test]
    fn playtime_is_read_from_the_apps_subtree_only() {
        let p = playtimes_from_localconfig(LOCALCONFIG);
        assert_eq!(p.get("730"), Some(&41045));
        assert_eq!(p.get("440"), Some(&12)); // `playTime` spelling
        assert_eq!(p.get("570"), None); // no Playtime key: no value, not 0
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn broken_or_foreign_localconfig_gives_no_playtimes() {
        assert!(playtimes_from_localconfig("").is_empty());
        assert!(playtimes_from_localconfig("\"UserLocalConfigStore\"\n{\n\t\"Software\"\t\"x\"\n}\n").is_empty());
        assert!(playtimes_from_localconfig("\"a\" \"unterminated").is_empty());
    }

    #[test]
    fn steam_closed_uses_the_newest_localconfig_account() {
        use std::time::{Duration, SystemTime};
        let t = |s: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        let folders = [("111", t(10)), ("222", t(30)), ("ac", t(99)), ("0", t(99)), ("333", t(20))];
        assert_eq!(newest_user(folders.iter().map(|(n, t)| (n.to_string(), *t))), Some(222));
        assert_eq!(newest_user(std::iter::empty()), None);
    }

    /// Shape of the reference machine's appworkshop_252950.acf (item ids,
    /// manifests and the `subscribedby` account id replaced). The real file
    /// had every manifest == latest_manifest; item "2" is edited to differ
    /// (synthetic: that state was never observed).
    fn workshop(second_latest: &str) -> String {
        format!(
            "\"AppWorkshop\"\n{{\n\t\"appid\"\t\t\"252950\"\n\t\"SizeOnDisk\"\t\t\"89840770\"\n\t\"NeedsUpdate\"\t\t\"0\"\n\t\"NeedsDownload\"\t\t\"0\"\n\t\"TimeLastUpdated\"\t\t\"1797835277\"\n\t\"WorkshopItemsInstalled\"\n\t{{\n\t\t\"1\"\n\t\t{{\n\t\t\t\"size\"\t\t\"22361141\"\n\t\t\t\"timeupdated\"\t\t\"1481470837\"\n\t\t\t\"manifest\"\t\t\"111\"\n\t\t}}\n\t}}\n\t\"WorkshopItemDetails\"\n\t{{\n\t\t\"1\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"111\"\n\t\t\t\"timeupdated\"\t\t\"1481470837\"\n\t\t\t\"timetouched\"\t\t\"0\"\n\t\t\t\"subscribedby\"\t\t\"1\"\n\t\t\t\"latest_timeupdated\"\t\t\"1481470837\"\n\t\t\t\"latest_manifest\"\t\t\"111\"\n\t\t}}\n\t\t\"2\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"222\"\n\t\t\t\"timeupdated\"\t\t\"1555545984\"\n\t\t\t\"subscribedby\"\t\t\"1\"\n\t\t\t\"latest_timeupdated\"\t\t\"1555545984\"\n\t\t\t\"latest_manifest\"\t\t\"{second_latest}\"\n\t\t}}\n\t\t\"3\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"333\"\n\t\t}}\n\t}}\n}}\n"
        )
    }

    #[test]
    fn workshop_counts_items_whose_manifest_differs_from_latest() {
        assert_eq!(workshop_pending(&workshop("222")), Some(0)); // the observed state
        assert_eq!(workshop_pending(&workshop("999")), Some(1));
        // Item "3" has no latest_manifest: not counted either way.
        let empty = "\"AppWorkshop\"\n{\n\t\"appid\"\t\t\"1066890\"\n\t\"WorkshopItemsInstalled\"\n\t{\n\t}\n\t\"WorkshopItemDetails\"\n\t{\n\t}\n}\n";
        assert_eq!(workshop_pending(empty), Some(0));
        assert_eq!(workshop_pending(""), None);
        assert_eq!(workshop_pending("\"AppWorkshop\"\n{\n\t\"appid\"\t\t\"1\"\n}\n"), None);
    }

    #[test]
    fn cached_news_is_the_newest_update_post() {
        // Shape of the real files, posts made up.
        let post = |kind: u32, time: &str, title: &str| {
            format!(r#"{{"usernews":"","details":{{"gid":"1","eType":{kind},"rtPostTime":{time},"strTitle":"{title}"}}}}"#)
        };
        let feed = |posts: &[String]| {
            format!(
                r#"[["badge",{{"version":1,"data":{{}}}}],["activityfeed",{{"version":4,"data":[{}]}}]]"#,
                posts.join(",")
            )
        };
        let json = feed(&[
            post(12, "100", "Old patch"),
            post(13, "300", " Patch\\n 2 "),
            post(14, "200", "Big one"),
            post(28, "900", "Only news"),
            post(12, "0", "No date"),
            post(12, r#""950""#, "Date as text"),
            post(12, "960", ""),
            r#"{"usernews":""}"#.into(),
            "5".into(),
        ]);
        assert_eq!(cached_news(&json), Some(("Patch 2".into(), 300)));
        let long = feed(&[post(12, "1", &"\u{e9}".repeat(5000))]);
        assert_eq!(cached_news(&long).unwrap().0.chars().count(), 160);
        for cut in 0..json.len() {
            assert_eq!(cached_news(&json[..cut]), None);
        }
        let empty = feed(&[]);
        for none in [empty.as_str(), "[]", "{}", "[1,[],[\"activityfeed\"]]", r#"{"nVersion":1}"#] {
            assert_eq!(cached_news(none), None, "{none}");
        }
    }

    #[test]
    fn the_news_address_is_built_only_from_a_number() {
        assert_eq!(news_url("10").unwrap(), "https://store.steampowered.com/news/app/10");
        for bad in ["", "10/../x", "10?x", "a", "-1", "99999999999"] {
            assert!(news_url(bad).is_err(), "{bad}");
        }
    }

    /// Prints counts, no names.
    #[test]
    #[ignore = "reads the Steam installed on this PC"]
    fn cached_news_of_the_installed_steam_games() {
        let games = SteamProvider.list_games().unwrap();
        let news: Vec<u64> = games.iter().filter_map(|g| Some(g.cached_news.as_ref()?.1)).collect();
        let tools = games.iter().filter(|g| g.not_a_game).count();
        eprintln!(
            "NEWS {} of {} games, times {:?}..{:?}, {tools} not games",
            news.len(),
            games.len(),
            news.iter().min(),
            news.iter().max()
        );
        assert!(!news.is_empty());
    }

    #[test]
    fn manifest_without_appstate_is_rejected() {
        assert!(game_from_manifest("\"Other\"\n{\n}\n").is_none());
    }

    #[test]
    fn actively_downloading_flags_report_updating() {
        // Real observed case from the bug history: 1024|4|2, both games
        // actively mid-download the moment this was captured live.
        assert_eq!(derive_status(1030, None, None), UpdateStatus::Updating);
    }

    #[test]
    fn queued_only_flags_report_update_available() {
        // 2|4: UpdateRequired set but not yet actively downloading.
        assert_eq!(derive_status(6, None, None), UpdateStatus::UpdateAvailable);
    }

    #[test]
    fn buildid_mismatch_reports_update_available_independent_of_flags() {
        // UpdateRequired bit (2) not set at all here — only the buildid
        // path should catch this.
        assert_eq!(derive_status(4, Some("5"), Some("7")), UpdateStatus::UpdateAvailable);
    }

    #[test]
    fn target_buildid_zero_means_no_pending_build_reports_up_to_date() {
        // TargetBuildID "0" is Steam's own way of saying "nothing queued".
        assert_eq!(derive_status(4, Some("5"), Some("0")), UpdateStatus::UpToDate);
    }

    #[test]
    fn no_flags_and_no_buildid_info_is_unknown() {
        assert_eq!(derive_status(0, None, None), UpdateStatus::Unknown);
    }

    #[test]
    fn matching_buildids_with_fully_installed_flag_report_up_to_date() {
        assert_eq!(derive_status(4, Some("5"), Some("5")), UpdateStatus::UpToDate);
    }
}
