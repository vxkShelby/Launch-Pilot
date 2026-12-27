// Battle.net provider.
//
// Detection: HKLM\SOFTWARE\WOW6432Node\Blizzard Entertainment\Battle.net\
// Capabilities, verified against a real local install.
//
// Enumeration: the reference machine has two Blizzard games (Overwatch and
// StarCraft II), and their uninstall entries have the shape used here. The
// technique and the product table below come from Playnite's BattleNetLibrary (github.com/JosefNemec/
// PlayniteExtensions, source/Libraries/BattleNetLibrary), which does NOT
// parse Blizzard's internal Agent/product-db format. It scans the standard
// Windows uninstall registry for entries whose UninstallString matches
// `Battle\.net.*--uid=(.*?)\s`, then maps the captured product uid against
// a small static table of known Blizzard game ids (the other names in the
// table are Playnite's, not seen on this machine). Same technique as the EA
// provider.
//
// Live update-in-progress detection: REAL, verified live on this machine —
// %LOCALAPPDATA%\Battle.net\Logs\battle.net-<timestamp>.log contains lines
// like `D 2026-10-26 20:25:48.415683 [InstallInfo] {Main} Operation status
// changed: opType=Update oldStatus=Off newStatus=On agentUid=s2` (copied
// from this machine's real logs: the client's own self-update and a
// StarCraft II update). opType=Update + newStatus=On for a matching
// agentUid means actively updating right now. The same logs also have
// opType=Execute lines (e.g. `Execute ... newStatus=On agentUid=s2` for
// five minutes, then Off); these are NOT updates and are ignored. That
// Execute means "game running" is inferred, not verified.
//
// History: this matched the tag `[InstallManager]`, which the real
// "Operation status changed" lines never carry (they carry `[InstallInfo]`),
// so an update could never be detected from the current client's logs. The
// match is now on the message text and opType, not the tag, and the log
// picker only considers `battle.net-*.log` (libcef-*.log files sit in the
// same folder and could have been picked as "newest").
//
// Update status otherwise (v0.9.3, research report R1): the game's own
// `<InstallLocation>\.build.info` (pipe-separated, header
// `Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|...|Version!STRING:0|...|
// Product!STRING:0`, read on the reference machine for Overwatch and
// StarCraft II) gives the installed `Build Key` and `Version` of the
// `Active=1` row. Blizzard's public version table
// `https://<Branch>.version.battle.net/v2/products/<product>/versions`
// (https://wowdev.wiki/TACT) lists `BuildConfig`, `BuildId`, `VersionsName`
// per `Region`. Verified on the reference machine: for both games the local
// `Build Key` equals the remote `BuildConfig` of the same region, and the
// local `Version`'s last dot part equals the remote `BuildId`.
use super::{Game, LauncherProvider, UpdateStatus};
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

const UNINSTALL_KEYS: [&str; 2] = [
    "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
    "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
];

// Known Blizzard product uid -> display name, per Playnite's BattleNetLibrary.
// Only for an entry without a `DisplayName`; `prometheus` is named as Battle.net
// itself names it on the reference machine (registry and aggregate.json).
const KNOWN_PRODUCTS: &[(&str, &str)] = &[
    ("wow", "World of Warcraft"),
    ("wow_classic", "World of Warcraft Classic"),
    ("d3", "Diablo III"),
    ("d4", "Diablo IV"),
    ("fenris", "Diablo IV"),
    ("s1", "StarCraft"),
    ("s2", "StarCraft II"),
    ("prometheus", "Overwatch"),
    ("hero", "Heroes of the Storm"),
    ("hsb", "Hearthstone"),
    ("wlby", "Crash Bandicoot 4"),
    ("viper", "Call of Duty"),
    ("odin", "Call of Duty: Modern Warfare"),
    ("zeus", "Call of Duty: Black Ops Cold War"),
    ("fore", "Call of Duty: Vanguard"),
    ("lazr", "Call of Duty: Modern Warfare II"),
];

/// Rows of a Blizzard pipe table (`.build.info` or a `/versions` answer) as
/// column-name -> value maps. Header cells are `Name!TYPE:size`; `##` lines
/// are comments. A row whose cell count differs from the header is dropped.
fn parse_pipe_table(text: &str) -> Vec<std::collections::HashMap<String, String>> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("##"));
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let names: Vec<String> = header
        .split('|')
        .map(|h| h.split('!').next().unwrap_or("").trim().to_string())
        .collect();
    lines
        .map(|l| l.split('|').collect::<Vec<_>>())
        .filter(|cells| cells.len() == names.len())
        .map(|cells| names.iter().cloned().zip(cells.into_iter().map(|c| c.trim().to_string())).collect())
        .collect()
}

/// What the active `.build.info` row says about the installed build.
#[derive(Debug, PartialEq)]
struct LocalBuild {
    branch: String,
    build_key: String,
    version: Option<String>,
    product: Option<String>,
}

/// The active `.build.info` row for the game with uninstall uid `uid`.
///
/// One active row: that row (StarCraft II's and Overwatch's files on the
/// reference machine; Overwatch's uid `prometheus` differs from its
/// `Product=pro`, so the uid cannot be required here). Several active rows
/// (a folder shared by several products, e.g. World of Warcraft retail +
/// Classic, review R4 M1): only the row whose `Product` equals the uid;
/// none matching is an error, never the first row's answer.
fn local_build(build_info: &str, uid: &str) -> Result<LocalBuild, String> {
    const UNREADABLE: &str = ".build.info missing or unreadable";
    let rows = parse_pipe_table(build_info);
    let active: Vec<_> = rows.iter().filter(|r| r.get("Active").map(String::as_str) == Some("1")).collect();
    let row = match active.as_slice() {
        [] => return Err(UNREADABLE.into()),
        [only] => *only,
        many => *many
            .iter()
            .find(|r| r.get("Product").map(String::as_str) == Some(uid))
            .ok_or_else(|| format!("several products share this folder and none is \"{uid}\""))?,
    };
    let field = |k: &str| row.get(k).filter(|v| !v.is_empty()).cloned();
    Ok(LocalBuild {
        branch: field("Branch").ok_or(UNREADABLE)?,
        build_key: field("Build Key").ok_or(UNREADABLE)?,
        version: field("Version"),
        product: field("Product"),
    })
}

/// Last dot part of a Battle.net `Version` ("5.0.17.98745" -> 98745); equal
/// to the remote `BuildId` for both games checked on the reference machine.
fn build_number(version: &str) -> Option<u64> {
    version.rsplit('.').next()?.parse().ok()
}

/// Installed build vs the remote row of the same region.
///
/// Equal keys = up to date (observed for both installed games). A
/// DIFFERENT key has never been observed with an update pending, so it is
/// called "update available" only with ordered evidence: the remote
/// `BuildId` is greater than the installed build number. Anything else (no
/// row for the region, a lower or equal remote build, unparseable numbers) is
/// Unknown with a reason — never a guess. The third value is the row's
/// `VersionsName`, only when an update is available.
fn compare_build(local: &LocalBuild, versions: &str) -> (UpdateStatus, Option<String>, Option<String>) {
    let rows = parse_pipe_table(versions);
    let Some(remote) = rows
        .iter()
        .find(|r| r.get("Region").is_some_and(|reg| reg.eq_ignore_ascii_case(&local.branch)))
    else {
        return (
            UpdateStatus::Unknown,
            Some(format!("Blizzard's version list has no row for region \"{}\"", local.branch)),
            None,
        );
    };
    let Some(remote_key) = remote.get("BuildConfig").filter(|k| !k.is_empty()) else {
        return (UpdateStatus::Unknown, Some("Blizzard's version list has no build key".into()), None);
    };
    if remote_key.eq_ignore_ascii_case(&local.build_key) {
        return (UpdateStatus::UpToDate, None, None);
    }
    let installed = local.version.as_deref().and_then(build_number);
    let latest = remote.get("BuildId").and_then(|b| b.parse::<u64>().ok());
    match (installed, latest) {
        (Some(i), Some(l)) if l > i => (
            UpdateStatus::UpdateAvailable,
            None,
            remote.get("VersionsName").filter(|v| !v.is_empty()).cloned(),
        ),
        _ => (
            UpdateStatus::Unknown,
            Some("installed build differs from Blizzard's current build, but is not older by build number".into()),
            None,
        ),
    }
}

/// Product codes and regions go into a URL host/path: lowercase ASCII
/// letters, digits and `_` only.
fn is_plain_code(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// OUTBOUND REQUEST. Sends: one HTTPS GET per installed Battle.net game
/// (per region/product pair; at most once per 10 minutes each, see
/// `versions_cached`) to `https://<region>.version.battle.net/v2/products/
/// <product>/versions` — the region (from `.build.info` `Branch`, e.g. "eu")
/// in the host name and the public product code (e.g. "s2", "pro") in the
/// path, plus reqwest's default headers and the user's IP address. No
/// account, install id, version or path is sent. 4 s timeout; failure ->
/// the cached answer if it is under 6 hours old, else Unknown.
fn fetch_versions(client: &reqwest::blocking::Client, region: &str, product: &str) -> Result<String, String> {
    if !is_plain_code(region) || !is_plain_code(product) {
        return Err("unexpected region/product code in .build.info".into());
    }
    let url = format!("https://{region}.version.battle.net/v2/products/{product}/versions");
    let resp = client.get(url).send().map_err(|e| {
        if e.is_timeout() {
            "Blizzard version check timed out"
        } else {
            "Blizzard version check failed (network)"
        }
        .to_string()
    })?;
    let code = resp.status().as_u16();
    let resp = resp
        .error_for_status()
        .map_err(|_| format!("Blizzard version check answered HTTP {code}"))?;
    let body = super::read_body(resp).ok_or("Blizzard version answer unreadable")?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// A cached answer younger than this is used without asking again.
const VERSIONS_FRESH: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// When Blizzard cannot be reached, a cached answer up to this old is used
/// (and said to be old); an older one is never used.
const VERSIONS_STALE_MAX: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

pub(super) type VersionsCache<T = String> = std::sync::Mutex<std::collections::BTreeMap<String, (std::time::Instant, T)>>;

/// Last good answer per key: `/versions` text per "region/product" here
/// (research report R4, F2), the build list per product id in gog.rs (review
/// R11 L3). Returns the answer and, when it is a stale fallback, its age. The
/// lock is never held during the request.
pub(super) fn versions_cached<T: Clone>(
    cache: &VersionsCache<T>,
    key: &str,
    fetch: impl FnOnce() -> Result<T, String>,
) -> Result<(T, Option<std::time::Duration>), String> {
    let cached = || cache.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned();
    if let Some((at, text)) = cached() {
        if at.elapsed() < VERSIONS_FRESH {
            return Ok((text, None));
        }
    }
    match fetch() {
        Ok(text) => {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.to_string(), (std::time::Instant::now(), text.clone()));
            Ok((text, None))
        }
        Err(e) => match cached() {
            Some((at, text)) if at.elapsed() < VERSIONS_STALE_MAX => Ok((text, Some(at.elapsed()))),
            _ => Err(e),
        },
    }
}

pub(super) fn age_text(age: std::time::Duration) -> String {
    let minutes = age.as_secs() / 60;
    if minutes < 120 {
        format!("{minutes} min")
    } else {
        format!("{} h", minutes / 60)
    }
}

/// Product code -> unix seconds of the last play, from the Battle.net Agent's
/// `aggregate.json` (`installed[].product_id`, `last_played_timestamp` in
/// milliseconds; read on the reference machine for both games). Not documented;
/// 0 and entries of another shape are skipped. Whether the time is the start or
/// the end of the session is not known.
///
/// Its `launch_uri` (`battlenet://game/<product>`) is not used: whether the
/// client starts the game or only shows its page was never seen, so there is no
/// Launch button.
fn last_played(json: &str) -> std::collections::HashMap<String, u64> {
    let root: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let entry = |e: &serde_json::Value| {
        let seconds = e.get("last_played_timestamp")?.as_u64()? / 1000;
        (seconds > 0).then_some((e.get("product_id")?.as_str()?.to_string(), seconds))
    };
    let installed = root.get("installed").and_then(|i| i.as_array());
    installed.into_iter().flatten().filter_map(entry).collect()
}

/// `last_played` of this PC; empty when the file is missing or unreadable.
fn read_last_played() -> std::collections::HashMap<String, u64> {
    std::env::var("ProgramData")
        .ok()
        .and_then(|dir| super::read_text_capped(std::path::Path::new(&dir).join("Battle.net\\Agent\\aggregate.json")).ok())
        .map(|json| last_played(&json))
        .unwrap_or_default()
}

/// The product code of an installed game: `Product` of its `.build.info`, else
/// the uninstall uid (Overwatch: uid `prometheus`, product `pro`).
fn product_code(install_dir: Option<&str>, uid: &str) -> String {
    install_dir
        .filter(|d| super::is_local_drive_path(d))
        .and_then(|d| super::read_text_capped(std::path::Path::new(d).join(".build.info")).ok())
        .and_then(|text| local_build(&text, uid).ok()?.product)
        .unwrap_or_else(|| uid.to_string())
}

/// (status, installed version, status reason, version an update leads to) for
/// one install folder: read `.build.info`, ask Blizzard.
fn update_status(
    client: Option<&reqwest::blocking::Client>,
    install_dir: Option<&str>,
    uid: &str,
) -> (UpdateStatus, Option<String>, Option<String>, Option<String>) {
    let Some(dir) = install_dir.filter(|d| super::is_local_drive_path(d)) else {
        return (
            UpdateStatus::Unknown,
            None,
            Some("install folder not known (or not on a local drive)".into()),
            None,
        );
    };
    let local = match super::read_text_capped(std::path::Path::new(dir).join(".build.info")) {
        Ok(text) => local_build(&text, uid),
        Err(_) => Err(".build.info missing or unreadable".into()),
    };
    let local = match local {
        Ok(l) => l,
        Err(e) => return (UpdateStatus::Unknown, None, Some(e), None),
    };
    let version = local.version.clone();
    // `Product` is empty in StarCraft II's file; its uninstall uid (`s2`)
    // is the product code there. Overwatch's uid `prometheus` is not a
    // product code, but its file carries `Product=pro`.
    let product = local.product.clone().unwrap_or_else(|| uid.to_string());
    let Some(client) = client else {
        return (UpdateStatus::Unknown, version, Some("HTTP client could not start".into()), None);
    };
    static CACHE: VersionsCache = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let key = format!("{}/{product}", local.branch);
    let mut fetch_error = None;
    let answer = versions_cached(&CACHE, &key, || {
        fetch_versions(client, &local.branch, &product).inspect_err(|e| fetch_error = Some(e.clone()))
    });
    match answer {
        Ok((text, None)) => {
            let (status, reason, latest) = compare_build(&local, &text);
            (status, version, reason, latest)
        }
        Ok((text, Some(age))) => {
            let (status, reason, latest) = compare_build(&local, &text);
            let stale = format!(
                "{}; compared with Blizzard's answer from {} ago",
                fetch_error.as_deref().unwrap_or("Blizzard could not be reached"),
                age_text(age)
            );
            let reason = match reason {
                Some(r) => format!("{r} ({stale})"),
                None => stale,
            };
            (status, version, Some(reason), latest)
        }
        Err(e) => (UpdateStatus::Unknown, version, Some(e), None),
    }
}

/// `battle.net-<timestamp>.log` only; the folder also holds `libcef-*.log`.
fn is_client_log(file_name: &str) -> bool {
    file_name.starts_with("battle.net-") && file_name.ends_with(".log")
}

pub struct BattleNetProvider;

impl BattleNetProvider {
    fn logs_dir() -> Option<std::path::PathBuf> {
        let local_appdata = std::env::var("LOCALAPPDATA").ok()?;
        Some(std::path::PathBuf::from(local_appdata).join("Battle.net\\Logs"))
    }

    /// Reads the newest log file's full contents once. Returns None if the
    /// logs directory, newest file, or its contents can't be found/read —
    /// callers fall back to the same honest Unknown a per-game read failure
    /// used to produce.
    ///
    /// Previously this read (and rescanned) the newest log file separately
    /// for every installed game via a since-removed `is_updating(uid)`
    /// method — for N games that meant N re-reads of the same (potentially
    /// large) file in one `list_games()` call. Read once, reuse for every
    /// game's lookup instead.
    ///
    /// Note: despite the old comment claiming this "only scans the newest
    /// file's tail", the code has always read the newest file's entire
    /// contents into a String — this doc now matches that actual behavior.
    /// A log over `MAX_EXTERNAL_FILE` (8 MiB) is not read (review R11 L2).
    fn latest_log_content() -> Option<String> {
        let dir = Self::logs_dir()?;
        let entries = std::fs::read_dir(&dir).ok()?;
        let latest = entries
            .flatten()
            .filter(|e| is_client_log(&e.file_name().to_string_lossy()))
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
        super::read_text_capped(latest.path()).ok()
    }

    /// True if the most recent line for this agent_uid, within already-read
    /// log content, shows an update currently running. Same matching logic
    /// the old per-game `is_updating` used (substring marker, most recent
    /// matching line wins) — now runs in memory against content read once
    /// per `list_games()` call instead of once per game.
    fn is_updating(content: &str, agent_uid: &str) -> bool {
        let marker = format!("agentUid={agent_uid}");
        content
            .lines()
            .rev()
            // Whole-token match: a substring test would let `agentUid=wow`
            // also match `agentUid=wow_classic`. Only opType=Update counts:
            // Execute lines are not updates.
            .find(|line| {
                line.contains("Operation status changed:")
                    && line.split_whitespace().any(|t| t == marker)
                    && line.split_whitespace().any(|t| t == "opType=Update")
            })
            .is_some_and(|line| line.split_whitespace().any(|t| t == "newStatus=On"))
    }
}

impl LauncherProvider for BattleNetProvider {
    fn id(&self) -> &'static str {
        "battlenet"
    }

    fn display_name(&self) -> &'static str {
        "Battle.net"
    }

    fn detect(&self) -> bool {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        hklm.open_subkey("SOFTWARE\\WOW6432Node\\Blizzard Entertainment\\Battle.net\\Capabilities")
            .is_ok()
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let mut games = Vec::new();
        // Read the newest log once up front rather than once per installed
        // game — see latest_log_content's doc comment.
        let log_content = Self::latest_log_content();
        // Staleness guard: the log only records status *changes*, so if
        // Battle.net exits or crashes mid-update the last line for the game
        // stays `newStatus=On` forever. An update can only be running while
        // the client process is alive, so without it the log is ignored.
        let client_running = super::running_process_names().contains("battle.net.exe");
        // (game, install folder) — status filled in below, concurrently.
        let mut found: Vec<(Game, Option<String>)> = Vec::new();

        for uninstall_path in UNINSTALL_KEYS {
            let Ok(uninstall_key) = hklm.open_subkey(uninstall_path) else {
                continue;
            };
            for subkey_name in uninstall_key.enum_keys().flatten() {
                let Ok(entry) = uninstall_key.open_subkey(&subkey_name) else {
                    continue;
                };
                let uninstall_string: String = entry.get_value("UninstallString").unwrap_or_default();
                let Some(uid) = uid_of(&uninstall_string) else {
                    continue;
                };
                let name = product_name(uid, entry.get_value::<String, _>("DisplayName").ok());
                let version: Option<String> = entry.get_value::<String, _>("DisplayVersion").ok().filter(|v| !v.trim().is_empty());
                let install_dir: Option<String> = entry.get_value("InstallLocation").ok();

                found.push((
                    Game {
                        launcher: "battlenet",
                        id: uid.to_string(),
                        name,
                        installed_build: version,
                        status: if client_running && log_content.as_deref().is_some_and(|c| Self::is_updating(c, uid)) {
                            UpdateStatus::Updating
                        } else {
                            UpdateStatus::Unknown
                        },
                        ..Game::default()
                    },
                    install_dir,
                ));
            }
        }

        let client = super::http_client();
        // Few games per machine: one thread each, like GOG's lookups.
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = found
                .iter()
                .map(|(game, dir)| scope.spawn(move || update_status(client, dir.as_deref(), &game.id)))
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or((UpdateStatus::Unknown, None, Some("version check failed".into()), None))
                })
                .collect()
        });
        let played = read_last_played();
        for ((mut game, dir), (status, version, reason, latest)) in found.into_iter().zip(results) {
            game.installed_build = version.or(game.installed_build);
            game.last_played = played.get(&product_code(dir.as_deref(), &game.id)).copied();
            // A live "updating" from the client log outranks the table; the
            // log does not name the version, so none is given then.
            if game.status != UpdateStatus::Updating {
                game.status = status;
                game.status_reason = reason;
                game.latest_build = latest;
            }
            games.push(game);
        }
        Ok(games)
    }

    // Verified live: the Capabilities registry key's own ApplicationIcon
    // value on this machine points at "...\Battle.net\Battle.net.exe".
    fn process_names(&self) -> &'static [&'static str] {
        &["Battle.net.exe"]
    }

    fn icon_source(&self) -> Option<std::path::PathBuf> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let icon_value: String = hklm
            .open_subkey("SOFTWARE\\WOW6432Node\\Blizzard Entertainment\\Battle.net\\Capabilities")
            .ok()?
            .get_value("ApplicationIcon")
            .ok()?;
        // Real value looks like "X:\Battle.net\Battle.net.exe,0" — the
        // icon-index suffix isn't a valid path component.
        let path = icon_value.rsplit_once(',').map(|(p, _)| p).unwrap_or(&icon_value);
        Some(std::path::PathBuf::from(path))
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        super::open_uri("battlenet://")
    }
}

/// Product uid from a Battle.net game's `UninstallString`. `battle.net` is the
/// client's own uninstaller entry (verified live: "Blizzard Uninstaller.exe"
/// --uid=battle.net --displayname="Battle.net"), not a game.
fn uid_of(uninstall_string: &str) -> Option<&str> {
    if !uninstall_string.contains("Battle.net") {
        return None;
    }
    let rest = uninstall_string.split("--uid=").nth(1)?;
    let uid = rest.split(char::is_whitespace).next()?;
    (!uid.is_empty() && uid != "battle.net").then_some(uid)
}

/// The uninstall key's own `DisplayName` (present for both games of the
/// reference machine), then the known product table, then the raw uid.
fn product_name(uid: &str, display_name: Option<String>) -> String {
    display_name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| KNOWN_PRODUCTS.iter().find(|(id, _)| *id == uid).map(|(_, n)| n.to_string()))
        .unwrap_or_else(|| uid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header copied from the reference machine's StarCraft II `.build.info`;
    /// row values shortened/sanitized (keys, version, region kept, CDN cells
    /// replaced) and `Product` empty as in the real file.
    const BUILD_INFO_S2: &str = "Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|CDN Key!HEX:16|Install Key!HEX:16|IM Size!DEC:4|CDN Path!STRING:0|CDN Hosts!STRING:0|CDN Servers!STRING:0|Tags!STRING:0|Armadillo!STRING:0|Last Activated!STRING:0|Version!STRING:0|KeyRing!HEX:16|Product!STRING:0\neu|1|7a5f5cc89bdea88ce578d43e6834dd26|de36748846d0782e2463277e452e8e1b|||tpr/sc2|cdn.example|http://cdn.example/|Windows enUS|||5.0.17.98745||\n";

    /// Shape of `https://eu.version.battle.net/v2/products/s2/versions`
    /// (fetched on the reference machine; ProductConfig cut).
    fn versions(eu_key: &str, eu_build: &str) -> String {
        format!(
            "Region!STRING:0|BuildConfig!HEX:16|CDNConfig!HEX:16|KeyRing!HEX:16|BuildId!DEC:4|VersionsName!String:0|ProductConfig!HEX:16\n## seqn = 4151938\nus|7a5f5cc89bdea88ce578d43e6834dd26|de36748846d0782e2463277e452e8e1b||98745|5.0.17.98745|x\neu|{eu_key}|de36748846d0782e2463277e452e8e1b||{eu_build}|5.0.17.{eu_build}|x\ncn|8453c2f1c98b955334c7284215429c36|de36748846d0782e2463277e452e8e1b||93333|5.0.14.93333|x\n"
        )
    }

    #[test]
    fn build_info_active_row_is_read() {
        let l = local_build(BUILD_INFO_S2, "s2").unwrap();
        assert_eq!(l.branch, "eu");
        assert_eq!(l.build_key, "7a5f5cc89bdea88ce578d43e6834dd26");
        assert_eq!(l.version.as_deref(), Some("5.0.17.98745"));
        assert_eq!(l.product, None); // empty in the real StarCraft II file
        assert!(local_build(&BUILD_INFO_S2.replace("|1|7a5f", "|0|7a5f"), "s2").is_err());
        assert!(local_build("", "s2").is_err());
    }

    #[test]
    fn equal_build_key_for_the_region_is_up_to_date() {
        let l = local_build(BUILD_INFO_S2, "s2").unwrap();
        assert_eq!(
            compare_build(&l, &versions("7a5f5cc89bdea88ce578d43e6834dd26", "98745")),
            (UpdateStatus::UpToDate, None, None)
        );
    }

    #[test]
    fn different_key_needs_a_higher_remote_build_number() {
        let l = local_build(BUILD_INFO_S2, "s2").unwrap();
        let newer = versions("ffff", "99000");
        assert_eq!(
            compare_build(&l, &newer),
            (UpdateStatus::UpdateAvailable, None, Some("5.0.17.99000".into()))
        );
        // An empty VersionsName: still an update, without a version.
        assert_eq!(
            compare_build(&l, &newer.replace("5.0.17.99000", "")),
            (UpdateStatus::UpdateAvailable, None, None)
        );
        // Different key but not a newer build: no guess.
        let (s, why, latest) = compare_build(&l, &versions("ffff", "98745"));
        assert_eq!(s, UpdateStatus::Unknown);
        assert!(why.is_some());
        assert_eq!(latest, None);
        assert_eq!(compare_build(&l, &versions("ffff", "90000")).0, UpdateStatus::Unknown);
    }

    #[test]
    fn missing_region_row_or_garbage_answer_is_unknown() {
        let mut l = local_build(BUILD_INFO_S2, "s2").unwrap();
        l.branch = "xx".into();
        assert_eq!(
            compare_build(&l, &versions("7a5f5cc89bdea88ce578d43e6834dd26", "98745")).0,
            UpdateStatus::Unknown
        );
        let l = local_build(BUILD_INFO_S2, "s2").unwrap();
        assert_eq!(compare_build(&l, "<html>error</html>").0, UpdateStatus::Unknown);
    }

    /// Shape of a World of Warcraft root shared by several products (review
    /// R4 M1; no WoW install on the reference machine, so the rows are made
    /// up from the S2 header with one active row per product).
    fn build_info_wow() -> String {
        let header = BUILD_INFO_S2.lines().next().unwrap();
        format!(
            "{header}\neu|1|aaaa0000aaaa0000aaaa0000aaaa0000|c|||tpr/wow|h|s|t|||1.15.5.57979||wow_classic\neu|1|bbbb0000bbbb0000bbbb0000bbbb0000|c|||tpr/wow|h|s|t|||11.0.7.58046||wow\neu|0|cccc0000cccc0000cccc0000cccc0000|c|||tpr/wow|h|s|t|||11.1.0.58200||wowt\n"
        )
    }

    #[test]
    fn shared_folder_picks_the_row_of_this_product() {
        let wow = build_info_wow();
        let retail = local_build(&wow, "wow").unwrap();
        assert_eq!(retail.build_key, "bbbb0000bbbb0000bbbb0000bbbb0000");
        assert_eq!(retail.product.as_deref(), Some("wow"));
        let classic = local_build(&wow, "wow_classic").unwrap();
        assert_eq!(classic.version.as_deref(), Some("1.15.5.57979"));
        // Several active rows and none for this uid: no guess.
        let err = local_build(&wow, "wow_classic_era").unwrap_err();
        assert!(err.contains("several products"), "{err}");
        // A single active row is still used whatever its Product (Overwatch:
        // uid `prometheus`, `Product=pro`).
        let pro = BUILD_INFO_S2.replace("5.0.17.98745||", "2.26.0.1.156318||pro");
        assert_eq!(local_build(&pro, "prometheus").unwrap().product.as_deref(), Some("pro"));
    }

    #[test]
    fn uid_comes_from_the_uninstall_string() {
        let cmd = |args: &str| format!("\"C:\\ProgramData\\Battle.net\\Agent\\Blizzard Uninstaller.exe\" --lang=enUS {args}");
        assert_eq!(uid_of(&cmd("--uid=s2 --displayname=\"StarCraft II\"")), Some("s2"));
        assert_eq!(uid_of(&cmd("--uid=s2")), Some("s2"));
        for none in [
            "--uid=battle.net --displayname=\"Battle.net\"",
            "--uid=",
            "--uid= --displayname=x",
            "--displayname=x",
        ] {
            assert_eq!(uid_of(&cmd(none)), None, "{none}");
        }
        assert_eq!(uid_of("\"C:\\Other\\uninstall.exe\" --uid=s2"), None);
    }

    #[test]
    fn fresh_cached_answer_makes_no_request() {
        let cache: VersionsCache = VersionsCache::default();
        assert_eq!(versions_cached(&cache, "eu/s2", || Ok("A".into())), Ok(("A".into(), None)));
        let answer = versions_cached(&cache, "eu/s2", || panic!("must not ask again"));
        assert_eq!(answer, Ok(("A".into(), None)));
        // Another key is asked.
        assert_eq!(versions_cached(&cache, "us/s2", || Err("down".into())), Err("down".into()));
    }

    #[test]
    fn failed_request_falls_back_to_a_stale_answer_up_to_six_hours() {
        use std::time::{Duration, Instant};
        let cache: VersionsCache = VersionsCache::default();
        let ago = |s: u64| Instant::now().checked_sub(Duration::from_secs(s)).unwrap();
        cache.lock().unwrap().insert("eu/s2".into(), (ago(3600), "OLD".into()));
        let (text, age) = versions_cached(&cache, "eu/s2", || Err("timed out".into())).unwrap();
        assert_eq!(text, "OLD");
        assert!(age.unwrap() >= Duration::from_secs(3600));
        // A successful request replaces the stale entry.
        assert_eq!(versions_cached(&cache, "eu/s2", || Ok("NEW".into())), Ok(("NEW".into(), None)));
        // Older than 6 h: never used.
        cache.lock().unwrap().insert("eu/s2".into(), (ago(6 * 3600 + 60), "OLD".into()));
        assert_eq!(
            versions_cached(&cache, "eu/s2", || Err("timed out".into())),
            Err("timed out".into())
        );
        assert_eq!(age_text(Duration::from_secs(25 * 60)), "25 min");
        assert_eq!(age_text(Duration::from_secs(5 * 3600)), "5 h");
    }

    #[test]
    fn only_plain_codes_reach_the_url() {
        assert!(is_plain_code("s2") && is_plain_code("pro") && is_plain_code("wow_classic") && is_plain_code("eu"));
        for bad in ["", "eu.evil.com", "a/b", "S2", "a b", "x?y"] {
            assert!(!is_plain_code(bad), "{bad:?}");
        }
    }

    #[test]
    fn last_played_comes_from_the_agents_file() {
        // Shape of the real file, made-up products and times.
        let json = r#"{"installed":[
            {"icon_index":0,"last_played_timestamp":1700000000999,"launch_uri":"battlenet://game/aa","name":"A","product_id":"aa"},
            {"last_played_timestamp":0,"product_id":"never"},
            {"last_played_timestamp":"1700000000000","product_id":"text"},
            {"last_played_timestamp":-5,"product_id":"negative"},
            {"last_played_timestamp":1700000000000},
            7]}"#;
        assert_eq!(last_played(json), [("aa".to_string(), 1_700_000_000)].into());
        for bad in ["", "{", "[]", "null", r#"{"installed":{}}"#, &json[..json.len() / 2]] {
            assert!(last_played(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn product_code_prefers_the_build_info_over_the_uid() {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_bnet_product_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        assert_eq!(product_code(Some(&path), "prometheus"), "prometheus");
        std::fs::write(dir.join(".build.info"), BUILD_INFO_S2.replace("98745||", "98745||pro")).unwrap();
        let product = product_code(Some(&path), "prometheus");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(product, "pro");
        assert_eq!(product_code(None, "s2"), "s2");
    }

    /// Prints how many games got a date, no names.
    #[test]
    #[ignore = "reads the Battle.net installed on this PC"]
    fn installed_games_have_a_last_played_date() {
        let played = read_last_played();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let (mut games, mut dated) = (0, 0);
        for root in UNINSTALL_KEYS.iter().filter_map(|k| hklm.open_subkey(k).ok()) {
            for entry in root.enum_keys().flatten().filter_map(|k| root.open_subkey(k).ok()) {
                let uninstall: String = entry.get_value("UninstallString").unwrap_or_default();
                let Some(uid) = uid_of(&uninstall) else { continue };
                let dir: Option<String> = entry.get_value("InstallLocation").ok();
                games += 1;
                dated += usize::from(played.contains_key(&product_code(dir.as_deref(), uid)));
            }
        }
        eprintln!("PLAYED battlenet {dated} of {games}, {} in the file", played.len());
        assert_eq!(dated, games);
    }

    #[test]
    fn the_launchers_own_name_comes_before_the_table_and_the_raw_uid() {
        assert_eq!(product_name("s2", Some("Its Own Name".into())), "Its Own Name");
        assert_eq!(product_name("s2", Some("  ".into())), "StarCraft II");
        assert_eq!(product_name("s2", None), "StarCraft II");
        assert_eq!(product_name("zz_new", Some("New Game".into())), "New Game");
        assert_eq!(product_name("zz_new", Some("  ".into())), "zz_new");
        assert_eq!(product_name("zz_new", None), "zz_new");
    }

    // Line shape copied from this machine's real battle.net-*.log.
    fn line_op(op: &str, status: &str, uid: &str) -> String {
        format!("D 2026-10-26 20:25:48.415683 [InstallInfo] {{Main}} Operation status changed: opType={op} oldStatus=Off newStatus={status} agentUid={uid}")
    }
    fn line(status: &str, uid: &str) -> String {
        line_op("Update", status, uid)
    }

    #[test]
    fn real_log_line_shape_is_recognised() {
        let real = "D 2026-10-26 20:25:48.415683 [InstallInfo] {Main} Operation status changed: opType=Update oldStatus=Off newStatus=On agentUid=s2";
        assert!(BattleNetProvider::is_updating(real, "s2"));
    }

    #[test]
    fn execute_operations_are_not_updates() {
        // Real log: `opType=Execute ... newStatus=On agentUid=s2` lasted 5 minutes.
        assert!(!BattleNetProvider::is_updating(&line_op("Execute", "On", "s2"), "s2"));
        // An Execute line after an Update-On does not end the update.
        let log = format!("{}\n{}\n", line("On", "s2"), line_op("Execute", "Off", "s2"));
        assert!(BattleNetProvider::is_updating(&log, "s2"));
    }

    #[test]
    fn pending_is_not_updating() {
        assert!(!BattleNetProvider::is_updating(&line("Pending", "s2"), "s2"));
    }

    #[test]
    fn only_client_logs_are_candidates() {
        assert!(is_client_log("battle.net-20261026T203600.443848.log"));
        assert!(!is_client_log("libcef-20261026T203604.521014.log"));
        assert!(!is_client_log("battle.net-20261026T203600.443848.log.old"));
    }

    #[test]
    fn latest_status_line_for_the_uid_decides() {
        let log = format!("{}\n{}\n", line("On", "wow"), line("Off", "wow"));
        assert!(!BattleNetProvider::is_updating(&log, "wow"));
        let log = format!("{}\n{}\n", line("Off", "wow"), line("On", "wow"));
        assert!(BattleNetProvider::is_updating(&log, "wow"));
    }

    #[test]
    fn uid_that_is_a_prefix_of_another_uid_does_not_match() {
        assert!(!BattleNetProvider::is_updating(&line("On", "wow_classic"), "wow"));
        assert!(BattleNetProvider::is_updating(&line("On", "wow_classic"), "wow_classic"));
    }

    #[test]
    fn other_games_lines_are_ignored() {
        assert!(!BattleNetProvider::is_updating(&line("On", "d3"), "wow"));
    }
}
