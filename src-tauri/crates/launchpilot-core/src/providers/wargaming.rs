// Wargaming.net Game Center provider (World of Tanks, World of Warships,
// World of Warplanes).
//
// Install location: Game Center writes its own install folder as plain text
// (no BOM, no newline) to %ProgramData%\Wargaming.net\GameCenter\data\
// wgc_path.dat — verified on the reference machine, where it reads
// "X:\Wargaming.net\GameCenter" and that folder holds wgc.exe and
// preferences.xml. The ProgramData folder itself only has `apps\` and
// `data\` there, so preferences.xml is NOT under ProgramData on that machine;
// the old ProgramData location is kept only as a fallback.
//
// Game discovery: <install>\preferences.xml, whose
// <games_manager><games><game><working_dir> entries list every game Game
// Center manages (verified: one entry, "X:\World_of_Tanks_EU").
//
// Update status: each game's own <working_dir>\game_info.xml has an
// "installed vs. available" pair per component under <part_versions> —
// `<version name="client" installed="2.4.2.24136" available="2.4.2.24136"/>`
// (verified live). Any differing pair = update available; every pair equal =
// up to date. No pair read, or an XML error (e.g. the file read while Game
// Center rewrites it) = Unknown, never "up to date".
use super::{Game, LauncherProvider, UpdateStatus};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::path::PathBuf;

pub struct WargamingProvider;

/// Contents of `wgc_path.dat` -> install dir. Tolerates a BOM, NULs and
/// trailing whitespace; empty -> None.
fn install_dir_from_dat(raw: &str) -> Option<PathBuf> {
    let s = raw
        .trim_start_matches('\u{feff}')
        .trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// preferences.xml is writable by every local account on the reference
/// machine, so its `<working_dir>` values are only opened on a local drive:
/// a `\\host\share` value would otherwise make every refresh connect to SMB
/// (review M1).
fn local_dirs(dirs: Vec<String>) -> Vec<String> {
    dirs.into_iter().filter(|d| super::is_local_drive_path(d)).collect()
}

/// `<dir>\wgc.exe`, only when `dir` is on a local drive and the file exists
/// (review L3: the exe that Open/Update start never comes from a share).
fn client_exe_in(dir: &std::path::Path) -> Option<PathBuf> {
    dir.to_str().filter(|d| super::is_local_drive_path(d))?;
    Some(dir.join("wgc.exe")).filter(|p| p.is_file())
}

/// `wgc.exe` from the `wgc://` handler command (`"X:\...\wgc.exe" "%1"`):
/// named `wgc.exe`, on a local drive, and existing; anything else is None.
fn client_exe_from_command(command: &str) -> Option<PathBuf> {
    let exe = super::epic::exe_from_command(command)?;
    exe.file_name()?.to_str()?.eq_ignore_ascii_case("wgc.exe").then_some(())?;
    client_exe_in(exe.parent()?)
}

/// Text of one XML reference (`amp`, `#38`, ...) as a string.
fn resolve_ref(name: &str) -> String {
    quick_xml::escape::unescape(&format!("&{name};"))
        .map(|c| c.into_owned())
        .unwrap_or_default()
}

/// `<games><game><working_dir>` texts from preferences.xml, entities decoded.
fn parse_working_dirs(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut dirs = Vec::new();
    let mut in_games = false;
    let mut current: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.local_name().as_ref() == "games" => in_games = true,
            Ok(Event::End(e)) if e.local_name().as_ref() == "games" => in_games = false,
            Ok(Event::Start(e)) if in_games && e.local_name().as_ref() == "working_dir" => current = Some(String::new()),
            Ok(Event::Text(t)) => {
                if let Some(c) = current.as_mut() {
                    c.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if let Some(c) = current.as_mut() {
                    c.push_str(&resolve_ref(&r));
                }
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == "working_dir" => {
                if let Some(dir) = current.take().filter(|d| !d.trim().is_empty()) {
                    dirs.push(dir.trim().to_string());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    dirs
}

/// Folder name of a game's working_dir ("D:\World_of_Tanks_EU" -> "World of Tanks EU").
fn folder_name(working_dir: &str) -> String {
    PathBuf::from(working_dir)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("game")
        .replace('_', " ")
}

/// game_info.xml -> Game. Pure, so the Unknown-vs-UpToDate rule is testable.
fn parse_game_info(xml: &str, working_dir: &str) -> Game {
    let mut reader = Reader::from_str(xml);
    let mut id = None;
    let mut version_name = None;
    let mut compared = 0usize;
    let mut differs = false;
    let mut clean_eof = false;
    // Open elements; a file cut off mid-write ends at EOF with this > 0.
    let mut depth = 0i32;
    let mut current_tag: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                depth += 1;
                current_tag = Some(e.local_name().as_ref().to_string());
            }
            Ok(Event::Text(t)) => match current_tag.as_deref() {
                Some("id") => id = Some(t.trim().to_string()),
                Some("version_name") => version_name = Some(t.trim().to_string()),
                _ => {}
            },
            Ok(Event::Empty(e)) if e.local_name().as_ref() == "version" => {
                let mut installed = None;
                let mut available = None;
                for attr in e.attributes().flatten() {
                    match attr.key.as_ref() {
                        "installed" => installed = Some(attr.value.into_owned()),
                        "available" => available = Some(attr.value.into_owned()),
                        _ => {}
                    }
                }
                if let (Some(i), Some(a)) = (installed, available) {
                    compared += 1;
                    differs |= i != a;
                }
            }
            Ok(Event::End(_)) => {
                depth -= 1;
                current_tag = None;
            }
            Ok(Event::Eof) => {
                clean_eof = depth == 0;
                break;
            }
            Err(_) => break,
            _ => {}
        }
    }

    let status = if !clean_eof || compared == 0 {
        UpdateStatus::Unknown
    } else if differs {
        UpdateStatus::UpdateAvailable
    } else {
        UpdateStatus::UpToDate
    };
    let status_reason = if !clean_eof {
        Some("Game Center's game_info.xml is cut off or invalid (it may be rewriting it); try Refresh again".to_string())
    } else if compared == 0 {
        Some("game_info.xml lists no installed and available version to compare".to_string())
    } else {
        None
    };
    let folder = folder_name(working_dir);
    Game {
        launcher: "wargaming",
        id: id.filter(|s| !s.is_empty()).unwrap_or_else(|| folder.clone()),
        name: folder,
        installed_build: version_name.filter(|s| !s.is_empty()),
        status,
        status_reason,
        ..Game::default()
    }
}

/// game_info.xml read result -> Game. A missing file is no game; any other
/// read error keeps the row, Unknown, and says why.
fn game_from_read(content: std::io::Result<String>, working_dir: &str) -> Option<Game> {
    match content {
        Ok(text) => Some(parse_game_info(&text, working_dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            let folder = folder_name(working_dir);
            Some(Game {
                launcher: "wargaming",
                id: folder.clone(),
                name: folder,
                status: UpdateStatus::Unknown,
                status_reason: Some("game_info.xml could not be read".to_string()),
                ..Game::default()
            })
        }
    }
}

impl WargamingProvider {
    /// Game Center's install folder from `data\wgc_path.dat`.
    fn install_dir() -> Option<PathBuf> {
        let program_data = std::env::var("ProgramData").ok()?;
        let dat = PathBuf::from(program_data).join("Wargaming.net\\GameCenter\\data\\wgc_path.dat");
        // A path read from a data file is only trusted on a local drive (no UNC / network share).
        install_dir_from_dat(&super::read_text_capped(dat).ok()?).filter(|d| d.to_str().is_some_and(super::is_local_drive_path))
    }

    /// `<install>\preferences.xml`, else the older ProgramData location.
    fn preferences_path() -> Option<PathBuf> {
        if let Some(p) = Self::install_dir().map(|d| d.join("preferences.xml")).filter(|p| p.is_file()) {
            return Some(p);
        }
        let program_data = std::env::var("ProgramData").ok()?;
        Some(PathBuf::from(program_data).join("Wargaming.net\\GameCenter\\preferences.xml")).filter(|p| p.is_file())
    }

    fn read_game_info(working_dir: &str) -> Option<Game> {
        game_from_read(
            super::read_text_capped(PathBuf::from(working_dir).join("game_info.xml")),
            working_dir,
        )
    }

    /// The exe Open/Update start: the `wgc://` handler in HKCR, else the old
    /// drive-letter scan for `<drive>:\Wargaming.net\GameCenter\wgc.exe`
    /// (fixed drives first; on a removable one it is not started, R11 M1). Never from wgc_path.dat, which any local
    /// account can write (review L3); that file is only read for data.
    /// The bool is true for the registry handler (may get the UAC hand-off).
    fn find_client_exe() -> Option<(PathBuf, bool)> {
        let hkcr = winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT);
        let command: Option<String> = hkcr.open_subkey("wgc\\shell\\open\\command").and_then(|k| k.get_value("")).ok();
        if let Some(exe) = command.as_deref().and_then(client_exe_from_command) {
            return Some((exe, true));
        }
        super::drive_letters_fixed_first()
            .into_iter()
            .map(|drive| PathBuf::from(format!("{drive}:\\Wargaming.net\\GameCenter\\wgc.exe")))
            .find(|p| p.exists())
            .map(|p| (p, false))
    }
}

/// Only Game Center rewrites `game_info.xml`. `running` empty = the process list
/// could not be read: no note.
fn closed_notice(running: &std::collections::HashSet<String>, has_games: bool) -> Option<String> {
    let closed = has_games && !running.is_empty() && !running.contains("wgc.exe");
    closed.then(|| "Wargaming Game Center is not running: statuses come from what it last wrote to disk".to_string())
}

impl LauncherProvider for WargamingProvider {
    fn id(&self) -> &'static str {
        "wargaming"
    }

    fn display_name(&self) -> &'static str {
        "Wargaming Game Center"
    }

    fn detect(&self) -> bool {
        Self::preferences_path().is_some()
    }

    fn list_games(&self) -> Result<Vec<Game>, String> {
        let path = Self::preferences_path().ok_or("Wargaming Game Center preferences.xml not found")?;
        let content = super::read_text_capped(&path).map_err(|e| e.to_string())?;
        Ok(local_dirs(parse_working_dirs(&content))
            .iter()
            .filter_map(|dir| Self::read_game_info(dir))
            .collect())
    }

    fn notice(&self, games: &[Game]) -> Option<String> {
        closed_notice(&super::running_process_names(), !games.is_empty())
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        match Self::find_client_exe().ok_or("Wargaming Game Center executable not found")? {
            (exe, true) => super::spawn_exe(&exe, None),
            // Found by a drive-root guess: owner/permission check, no UAC hand-off.
            (exe, false) => super::spawn_plantable_exe(&exe),
        }
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["wgc.exe"]
    }

    fn icon_source(&self) -> Option<PathBuf> {
        Self::find_client_exe()
            .filter(|(exe, registered)| *registered || super::not_fixed_reason(exe).is_none())
            .map(|(exe, _)| exe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape of the reference machine's preferences.xml `<games_manager>`
    /// block (other sections and values trimmed; path made generic).
    const PREFERENCES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<protocol name="preferences" version="2.16"><application/>
<games_manager><games><game><working_dir>D:\World_of_Tanks_EU</working_dir><auto_update>true</auto_update></game></games><game_update_interval>7200000</game_update_interval><current_game>D:\World_of_Tanks_EU</current_game><selectedGames><WOT>D:\World_of_Tanks_EU</WOT></selectedGames></games_manager></protocol>"#;

    /// Shape of the reference machine's World of Tanks game_info.xml.
    fn game_info(parts: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<protocol name="game_info" version="2.16" wgc_publisher_id="wargaming">
    <game>
        <id>WOT.EU.PRODUCTION</id>
        <installed>true</installed>
        <version_name>2.4.2.5524</version_name>
        <update_urls><value>https://example.invalid/</value></update_urls>
        <corrupt_parts/>
        <part_versions>{parts}
        </part_versions>
        <parameters><value name="preinstall_balloon_shown">false</value></parameters>
        <dlc/>
    </game>
</protocol>"#
        )
    }

    const EQUAL_PARTS: &str = r#"
            <version name="client" installed="2.4.2.24136" available="2.4.2.24136"/>
            <version name="hdcontent" installed="2.4.2.24136" available="2.4.2.24136"/>
            <version name="locale" installed="2.4.2.2665505" available="2.4.2.2665505"/>"#;

    #[test]
    fn a_closed_game_center_is_mentioned_only_when_that_is_certain() {
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        assert!(closed_notice(&set(&["explorer.exe"]), true).unwrap().contains("not running"));
        assert_eq!(closed_notice(&set(&["wgc.exe"]), true), None);
        assert_eq!(closed_notice(&set(&[]), true), None);
        assert_eq!(closed_notice(&set(&["explorer.exe"]), false), None);
    }

    #[test]
    fn wgc_path_dat_is_read_as_the_install_dir() {
        assert_eq!(
            install_dir_from_dat("X:\\Wargaming.net\\GameCenter"),
            Some(PathBuf::from("X:\\Wargaming.net\\GameCenter"))
        );
        assert_eq!(install_dir_from_dat("\u{feff}C:\\WGC\r\n\0"), Some(PathBuf::from("C:\\WGC")));
        assert_eq!(install_dir_from_dat("  \r\n"), None);
    }

    #[test]
    fn preferences_working_dirs_come_only_from_games() {
        assert_eq!(parse_working_dirs(PREFERENCES), vec!["D:\\World_of_Tanks_EU".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn working_dirs_on_shares_or_relative_paths_are_dropped() {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let local = format!("{sys}\\World_of_Tanks_EU");
        let dirs = vec![
            local.clone(),
            "\\\\host\\share\\x".to_string(),
            "\\\\?\\C:\\x".to_string(),
            "relative\\x".to_string(),
        ];
        assert_eq!(local_dirs(dirs), vec![local]);
    }

    #[cfg(windows)]
    #[test]
    fn client_exe_only_from_an_existing_local_dir() {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_wgc_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(client_exe_in(&dir), None); // no wgc.exe yet
        std::fs::write(dir.join("wgc.exe"), b"").unwrap();
        let found = client_exe_in(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(dir.join("wgc.exe")));
        assert_eq!(client_exe_in(std::path::Path::new("\\\\host\\share\\GameCenter")), None);
    }

    #[cfg(windows)]
    #[test]
    fn client_exe_from_handler_command_must_be_an_existing_local_wgc_exe() {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_wgccmd_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("wgc.exe"), b"").unwrap();
        std::fs::write(dir.join("other.exe"), b"").unwrap();
        let quoted = client_exe_from_command(&format!("\"{}\" \"%1\"", dir.join("wgc.exe").display()));
        let other = client_exe_from_command(&format!("\"{}\" \"%1\"", dir.join("other.exe").display()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(quoted, Some(dir.join("wgc.exe")));
        assert_eq!(other, None);
        assert_eq!(client_exe_from_command("\"\\\\host\\share\\wgc.exe\" \"%1\""), None);
        assert_eq!(client_exe_from_command(""), None);
    }

    #[test]
    fn working_dir_entities_are_decoded() {
        let xml = "<games_manager><games><game><working_dir>D:\\Tanks &amp; Ships&#33;</working_dir></game></games></games_manager>";
        assert_eq!(parse_working_dirs(xml), vec!["D:\\Tanks & Ships!".to_string()]);
    }

    #[test]
    fn equal_pairs_are_up_to_date() {
        let g = parse_game_info(&game_info(EQUAL_PARTS), "D:\\World_of_Tanks_EU");
        assert_eq!(g.status, UpdateStatus::UpToDate);
        assert_eq!(g.id, "WOT.EU.PRODUCTION");
        assert_eq!(g.name, "World of Tanks EU");
        assert_eq!(g.installed_build.as_deref(), Some("2.4.2.5524"));
    }

    #[test]
    fn a_differing_pair_is_update_available() {
        let parts = r#"<version name="client" installed="2.4.2.24136" available="2.5.0.100"/>"#;
        assert_eq!(parse_game_info(&game_info(parts), "D:\\W").status, UpdateStatus::UpdateAvailable);
    }

    #[test]
    fn no_version_pairs_is_unknown_not_up_to_date() {
        assert_eq!(parse_game_info(&game_info(""), "D:\\W").status, UpdateStatus::Unknown);
        // Pair with one attribute missing does not count as compared.
        let half = r#"<version name="client" installed="1"/>"#;
        assert_eq!(parse_game_info(&game_info(half), "D:\\W").status, UpdateStatus::Unknown);
    }

    #[test]
    fn truncated_or_broken_xml_is_unknown() {
        let full = game_info(EQUAL_PARTS);
        // Cut mid-way through, as if read while Game Center rewrites it.
        let cut = &full[..full.find("</part_versions>").unwrap()];
        assert_eq!(parse_game_info(cut, "D:\\W").status, UpdateStatus::Unknown);
        let broken = format!("{cut}<<<");
        assert_eq!(parse_game_info(&broken, "D:\\W").status, UpdateStatus::Unknown);
    }

    #[test]
    fn unknown_status_says_why() {
        let full = game_info(EQUAL_PARTS);
        let cut = &full[..full.find("</part_versions>").unwrap()];
        assert!(parse_game_info(cut, "D:\\W").status_reason.unwrap().contains("cut off"));
        assert!(parse_game_info(&game_info(""), "D:\\W")
            .status_reason
            .unwrap()
            .contains("no installed and available"));
        assert_eq!(parse_game_info(&game_info(EQUAL_PARTS), "D:\\W").status_reason, None);
    }

    #[cfg(windows)]
    #[test]
    fn an_unreadable_game_info_keeps_the_row() {
        let g = game_from_read(Err(std::io::ErrorKind::PermissionDenied.into()), r"D:\World_of_Tanks_EU").unwrap();
        assert_eq!(g.status, UpdateStatus::Unknown);
        assert_eq!(g.name, "World of Tanks EU");
        assert!(game_from_read(Err(std::io::ErrorKind::NotFound.into()), r"D:\World_of_Tanks_EU").is_none());
    }
}
