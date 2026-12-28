use crate::providers::{all_providers, redact_user_paths, running_process_names, Game, UpdateStatus};
use serde::{Deserialize, Serialize};

// Threading: every function here blocks (registry scans, PowerShell spawns,
// 4 s network timeouts). The app must call them off its UI thread, on its
// worker threads. Ids coming from a UI go through `is_safe_id` here.

/// Static id list — fast, no registry/network/process work — so the
/// frontend can draw a section per launcher immediately and fill each one
/// in as its own `provider_data` call resolves, instead of one big call
/// blocking the whole dashboard behind whichever provider is slowest
/// (GOG's network round-trip, a big Steam library, etc.).
pub fn launcher_ids() -> Vec<&'static str> {
    all_providers().iter().map(|p| p.id()).collect()
}

#[derive(Serialize, Clone, Debug)]
pub struct ProviderResult {
    pub id: &'static str,
    pub name: &'static str,
    pub games: Vec<Game>,
    /// `None` when the process list could not be read.
    pub running: Option<bool>,
    pub can_launch: bool,
    /// False when the launcher has no honest update trigger (Epic): the
    /// frontend should not offer an "Update" action for it.
    pub can_update: bool,
    /// Set when the launcher is installed but reading its game list failed
    /// (corrupt/locked config, ...). `games` is then empty and the frontend
    /// should show "check failed" with this text instead of "no games".
    /// `None` on success, including a successful empty list.
    pub error: Option<String>,
    /// Shown above a good, non-empty list: what is missing from it and why
    /// (Steam libraries on a network drive), or that it may be out of date (Epic).
    pub notice: Option<String>,
}

/// A small shell icon: `width * height` pixels, top-down rows, BGRA order as
/// GetDIBits returns them.
#[derive(Clone, Debug)]
pub struct IconPixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Reads the real icon Windows itself associates with a local exe/file
/// (the exact icon shown in Explorer/the taskbar for that file — via the
/// standard shell + GDI APIs) as BGRA pixels. No icon is
/// fabricated or guessed: this only ever runs against a path a provider
/// already resolved as its own real, verified client exe. Returns None on
/// any failure (missing file, API error) — the frontend just shows no icon.
#[cfg(windows)]
fn icon_pixels(path: &std::path::Path) -> Option<IconPixels> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    if !path.exists() {
        return None;
    }
    // Some providers build paths by joining a forward-slash-normalized
    // library root (steam.rs's library_paths) with backslash-separated
    // components — valid for std::fs, which accepts either separator, but
    // verified live that SHGetFileInfoW silently fails to resolve an icon
    // for a mixed-separator path ("X:/Steam\steamapps\..."). Normalizing
    // to backslashes only for this Win32 call fixed every Steam/Steam-
    // sourced-Ubisoft game that was failing.
    let normalized = path.to_string_lossy().replace('/', "\\");
    let wide: Vec<u16> = std::ffi::OsStr::new(&normalized).encode_wide().chain(std::iter::once(0)).collect();

    // SHGetFileInfoW wants COM initialised on the calling thread (Microsoft's
    // docs for it say so). These calls now run on pool threads, not the main
    // UI thread, so init here
    // and pair it with CoUninitialize when the guard drops.
    let _com = crate::providers::ComGuard::init();

    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let ok = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON,
        );
        if ok == 0 || info.hIcon.is_null() {
            return None;
        }

        let mut icon_info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(info.hIcon, &mut icon_info) == 0 {
            DestroyIcon(info.hIcon);
            return None;
        }

        let mut bmp: BITMAP = std::mem::zeroed();
        GetObjectW(
            icon_info.hbmColor as _,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bmp as *mut _ as *mut _,
        );
        let width = bmp.bmWidth;
        let height = bmp.bmHeight;
        if width <= 0 || height <= 0 {
            DeleteObject(icon_info.hbmColor as _);
            DeleteObject(icon_info.hbmMask as _);
            DestroyIcon(info.hIcon);
            return None;
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        bmi.bmiHeader.biHeight = -height; // request top-down rows
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        let hdc = GetDC(std::ptr::null_mut());
        let scanlines = GetDIBits(
            hdc,
            icon_info.hbmColor as _,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(std::ptr::null_mut(), hdc);
        DeleteObject(icon_info.hbmColor as _);
        DeleteObject(icon_info.hbmMask as _);
        DestroyIcon(info.hIcon);

        if scanlines == 0 {
            return None;
        }

        Some(IconPixels {
            width: width as u32,
            height: height as u32,
            bgra: pixels,
        })
    }
}

#[cfg(not(windows))]
fn icon_pixels(_path: &std::path::Path) -> Option<IconPixels> {
    None
}

/// The launcher client's own icon. Blocking (shell/GDI calls).
pub fn launcher_icon(launcher: &str) -> Option<IconPixels> {
    let provider = all_providers().into_iter().find(|p| p.id() == launcher)?;
    let path = provider.icon_source()?;
    icon_pixels(&path)
}

/// One game's icon. Blocking. Unsafe ids give None.
pub fn game_icon(launcher: &str, game_id: &str) -> Option<IconPixels> {
    if !is_safe_id(game_id) {
        return None;
    }
    let provider = all_providers().into_iter().find(|p| p.id() == launcher)?;
    let path = provider.game_icon_source(game_id)?;
    icon_pixels(&path)
}

/// None where nothing can be concluded: no process name to look for, or an empty
/// `running`, which means the list could not be read.
fn is_any_running(names: &[&str], running: &std::collections::HashSet<String>) -> Option<bool> {
    let known = !names.is_empty() && !running.is_empty();
    known.then(|| names.iter().any(|n| running.contains(&n.to_ascii_lowercase())))
}

/// At most `max` characters to show, without control characters, line breaks and
/// the marks that turn the direction of text.
fn plain_text(s: &str, max: usize) -> String {
    let hidden =
        |c: char| c.is_control() || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    s.chars().filter(|c| !hidden(*c)).take(max).collect()
}

/// Launcher files are untrusted: their texts are made short and plain here, for
/// every launcher. An id is never changed, since games are matched and started by
/// it; a game whose id no action would accept is left out.
fn clean(mut games: Vec<Game>) -> Vec<Game> {
    games.retain(|g| is_safe_id(&g.id));
    for g in &mut games {
        g.name = plain_text(&g.name, 200);
        for build in [&mut g.installed_build, &mut g.latest_build].into_iter().flatten() {
            *build = plain_text(build, 200);
        }
        // Longer: LaunchPilot's own sentences, with a build or tag in them.
        if let Some(reason) = &mut g.status_reason {
            *reason = plain_text(reason, 500);
        }
        if let Some((title, _)) = &mut g.cached_news {
            *title = plain_text(title, 200);
        }
    }
    games
}

/// Per-launcher detect() + list_games() + running-check, so a front end can
/// run one of these per launcher in parallel and render each as it finishes
/// rather than waiting for the slowest provider. None for an undetected
/// launcher (nothing installed). Blocking.
pub fn provider_data(launcher: &str) -> Option<ProviderResult> {
    let provider = all_providers().into_iter().find(|p| p.id() == launcher)?;
    if !provider.detect() {
        return None;
    }
    let is_running = if let Some(special) = provider.is_running() {
        Some(special)
    } else {
        is_any_running(provider.process_names(), &running_process_names())
    };
    // A failed read is reported, not swallowed: the frontend can tell
    // "installed, check failed" apart from "installed, zero games".
    let (mut games, mut error) = match provider.list_games() {
        Ok(games) => (clean(games), None),
        Err(e) => (Vec::new(), Some(redact_user_paths(&e))),
    };

    let mut notice = provider.notice(&games);
    // An empty list has no section to put the notice in; report it as the reason.
    if games.is_empty() && error.is_none() {
        error = notice.take();
    }

    for game in games
        .iter_mut()
        .filter(|g| g.status == UpdateStatus::Unknown && g.status_reason.is_none())
    {
        game.status_reason = permanent_unknown_reason(provider.id()).map(str::to_string);
    }
    Some(ProviderResult {
        id: provider.id(),
        name: provider.display_name(),
        games,
        running: is_running,
        can_launch: provider.supports_launch(),
        can_update: provider.supports_update(),
        error,
        notice,
    })
}

/// Command-layer guard for ids coming from the frontend. Ids are whatever the
/// providers themselves emit — Prism instance folder names ("Modern
/// Industrialization Extra"), Wargaming folder names, registry subkey names —
/// so this is a deny-list of what is dangerous rather than an allow-list of
/// what looks tidy (an earlier allow-list rejected real ids with spaces and
/// the failure was silent in the UI). Rejected: path separators and drive
/// prefixes (`/ \ :`), characters invalid in Windows file names, control
/// characters including NUL, over-long ids, and anything that is only dots
/// and spaces (Windows strips trailing dots/spaces, so `".. "` and `"..."`
/// can resolve like `".."`). Empty stays allowed: it means "the launcher
/// itself" (the Open button).
///
/// Ids that end up inside a protocol URI (steam://, goggalaxy://,
/// com.epicgames.launcher://) are additionally held to the strict
/// `providers::uri_safe_id` shape by those providers, so loosening this
/// layer does not loosen what reaches a URI.
pub fn is_safe_id(id: &str) -> bool {
    if id.is_empty() {
        return true;
    }
    // Characters as Windows counts them: a folder name is a game id (Prism), and 255 of them must fit.
    if id.encode_utf16().count() > 256 {
        return false;
    }
    if id.trim_matches(|c| c == '.' || c == ' ').is_empty() {
        return false;
    }
    !id.chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn find_provider(launcher: &str) -> Result<Box<dyn crate::providers::LauncherProvider>, String> {
    all_providers()
        .into_iter()
        .find(|p| p.id() == launcher)
        .ok_or_else(|| format!("unknown launcher: {launcher}"))
}

/// Starts the launcher's own update path for one game (empty id = open the
/// launcher). Blocking. Errors are user-showable, profile path redacted.
pub fn trigger_update(launcher: &str, game_id: &str) -> Result<(), String> {
    if !is_safe_id(game_id) {
        return Err(format!("invalid game id: {game_id:?}"));
    }
    find_provider(launcher)?.trigger_update(game_id).map_err(|e| redact_user_paths(&e))
}

/// Starts a game through its launcher. Blocking. Same error rules as above.
pub fn launch_game(launcher: &str, game_id: &str) -> Result<(), String> {
    if !is_safe_id(game_id) {
        return Err(format!("invalid game id: {game_id:?}"));
    }
    find_provider(launcher)?.launch(game_id).map_err(|e| redact_user_paths(&e))
}

// ---------------------------------------------------------------- free space
/// One pending game as the frontend knows it. `bytes` is the launcher-reported
/// download size (`update_bytes_total`), `None` when it has none.
#[derive(Deserialize, Clone, Debug)]
pub struct PendingItem {
    pub launcher: String,
    pub game_id: String,
    pub bytes: Option<u64>,
}

/// Pending downloads that land on one drive.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct DriveSpace {
    /// `"D:"`.
    pub drive: String,
    /// Sum of the known download sizes for games on this drive.
    pub required_bytes: u64,
    /// Games on this drive whose size is unknown (not in `required_bytes`).
    pub unknown_size: usize,
    pub games: usize,
    /// Free bytes available to the current user; `None` if the OS call failed.
    pub free_bytes: Option<u64>,
}

#[derive(Serialize, Debug)]
pub struct SpaceReport {
    pub drives: Vec<DriveSpace>,
    /// Games whose download drive is not known (non-Steam launchers, UNC
    /// libraries, game not found). They are not part of any drive total.
    pub unplaced: usize,
}

/// `"X:/Steam"` / `"d:\\SteamLibrary"` -> `"X:"` / `"D:"`. UNC and relative
/// paths -> None.
fn drive_of(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let letter = chars.next().filter(|c| c.is_ascii_alphabetic())?;
    (chars.next() == Some(':')).then(|| format!("{}:", letter.to_ascii_uppercase()))
}

/// Groups `(drive, bytes)` pairs by drive, sorted by drive letter. Pairs with
/// no drive count toward the returned `unplaced`. Free space is filled in
/// separately so this stays pure.
fn group_by_drive(items: &[(Option<String>, Option<u64>)]) -> (Vec<DriveSpace>, usize) {
    let mut drives: Vec<DriveSpace> = Vec::new();
    let mut unplaced = 0;
    for (drive, bytes) in items {
        let Some(drive) = drive else {
            unplaced += 1;
            continue;
        };
        let at = match drives.iter().position(|d| &d.drive == drive) {
            Some(i) => i,
            None => {
                drives.push(DriveSpace {
                    drive: drive.clone(),
                    required_bytes: 0,
                    unknown_size: 0,
                    games: 0,
                    free_bytes: None,
                });
                drives.len() - 1
            }
        };
        let d = &mut drives[at];
        d.games += 1;
        match bytes {
            Some(b) => d.required_bytes = d.required_bytes.saturating_add(*b),
            None => d.unknown_size += 1,
        }
    }
    drives.sort_by(|a, b| a.drive.cmp(&b.drive));
    (drives, unplaced)
}

/// `GetDiskFreeSpaceExW` (lpFreeBytesAvailableToCaller) for `"D:"`.
/// https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdiskfreespaceexw
#[cfg(windows)]
fn free_bytes_on(drive: &str) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root: Vec<u16> = format!("{drive}\\").encode_utf16().chain(std::iter::once(0)).collect();
    let mut free: u64 = 0;
    // SAFETY: `root` is NUL-terminated and outlives the call; the two unused
    // out-pointers are documented as optional (null).
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_bytes_on(_drive: &str) -> Option<u64> {
    None
}

/// For the Update-all confirmation: where will the pending downloads land and
/// how much room is there. Only launchers that report an install root
/// (Steam) are placed on a drive; everything else is `unplaced`. Blocking.
pub fn update_space(items: &[PendingItem]) -> SpaceReport {
    let providers = all_providers();
    let placed: Vec<(Option<String>, Option<u64>)> = items
        .iter()
        .map(|item| {
            let drive = is_safe_id(&item.game_id)
                .then(|| providers.iter().find(|p| p.id() == item.launcher))
                .flatten()
                .and_then(|p| p.install_root(&item.game_id))
                .and_then(|root| drive_of(&root.to_string_lossy()));
            (drive, item.bytes)
        })
        .collect();
    let (mut drives, unplaced) = group_by_drive(&placed);
    for d in &mut drives {
        d.free_bytes = free_bytes_on(&d.drive);
    }
    SpaceReport { drives, unplaced }
}

/// Why a launcher's rows are always Unknown when the provider gave no reason of its own. Only launchers
/// whose local files carry no update information LaunchPilot can read; others must explain themselves.
fn permanent_unknown_reason(id: &str) -> Option<&'static str> {
    match id {
        "epic" => Some("Epic's local files do not say whether a newer version exists, and LaunchPilot does not call Epic's servers"),
        "ea" => Some("The EA app's local files do not say whether a newer version exists"),
        "ubisoft" => Some("Ubisoft Connect's local files do not say whether a newer version exists"),
        "ageofthering" => Some("This launcher keeps no update information LaunchPilot can read"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_is_called_not_running_only_when_it_was_looked_for() {
        let some = ["steam.exe".to_string()].into();
        assert_eq!(is_any_running(&["Steam.exe"], &some), Some(true));
        assert_eq!(is_any_running(&["Other.exe"], &some), Some(false));
        assert_eq!(is_any_running(&[], &some), None, "no name to look for");
        assert_eq!(is_any_running(&["Steam.exe"], &Default::default()), None, "no list");
    }

    #[test]
    fn launcher_texts_are_made_plain_and_ids_are_kept_or_refused() {
        let game = |id: &str, name: &str| Game {
            id: id.into(),
            name: name.into(),
            installed_build: Some("1\n2".into()),
            status_reason: Some("r".repeat(9999)),
            ..Game::default()
        };
        let cleaned = clean(vec![
            game("Mundo Cúbico", "Pokémon™\r\n \u{202e}龍\u{2066}\u{200f}\u{2028}\0"),
            game("a\nb", "x"),
            game(&"9".repeat(257), "x"),
            game("730", &"é".repeat(9999)),
        ]);
        let ids: Vec<_> = cleaned.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["Mundo Cúbico", "730"]);
        assert_eq!(cleaned[0].name, "Pokémon™ 龍");
        assert_eq!(cleaned[0].installed_build.as_deref(), Some("12"));
        assert_eq!(cleaned[0].status_reason.as_ref().unwrap().len(), 500);
        assert_eq!(cleaned[1].name, "é".repeat(200));
    }

    #[test]
    fn permanent_unknown_reasons_cover_only_launchers_without_update_data() {
        for id in ["epic", "ea", "ubisoft", "ageofthering"] {
            assert!(permanent_unknown_reason(id).is_some(), "{id}");
        }
        for id in ["steam", "gog", "battlenet", "prismlauncher", "wargaming"] {
            assert!(permanent_unknown_reason(id).is_none(), "{id}");
        }
    }

    #[test]
    fn drive_of_takes_the_letter_from_steam_style_paths() {
        assert_eq!(drive_of("X:/Steam"), Some("X:".to_string()));
        assert_eq!(drive_of("d:\\SteamLibrary"), Some("D:".to_string()));
        assert_eq!(drive_of("C:"), Some("C:".to_string()));
    }

    #[test]
    fn drive_of_rejects_unc_relative_and_empty() {
        assert_eq!(drive_of("\\\\server\\share"), None);
        assert_eq!(drive_of("Steam/lib"), None);
        assert_eq!(drive_of("1:/x"), None);
        assert_eq!(drive_of(""), None);
    }

    #[test]
    fn grouping_sums_known_sizes_counts_unknown_and_unplaced() {
        let d = |s: &str| Some(s.to_string());
        let items = [
            (d("X:"), Some(100)),
            (d("D:"), Some(5)),
            (d("X:"), None),
            (d("X:"), Some(50)),
            (None, Some(7)),
            (None, None),
        ];
        let (drives, unplaced) = group_by_drive(&items);
        assert_eq!(unplaced, 2);
        assert_eq!(
            drives,
            vec![
                DriveSpace {
                    drive: "D:".into(),
                    required_bytes: 5,
                    unknown_size: 0,
                    games: 1,
                    free_bytes: None
                },
                DriveSpace {
                    drive: "X:".into(),
                    required_bytes: 150,
                    unknown_size: 1,
                    games: 3,
                    free_bytes: None
                },
            ]
        );
    }

    #[test]
    fn grouping_nothing_is_empty() {
        let (drives, unplaced) = group_by_drive(&[]);
        assert!(drives.is_empty());
        assert_eq!(unplaced, 0);
    }

    #[test]
    fn grouping_does_not_overflow_on_huge_sizes() {
        let d = Some("X:".to_string());
        let (drives, _) = group_by_drive(&[(d.clone(), Some(u64::MAX)), (d, Some(10))]);
        assert_eq!(drives[0].required_bytes, u64::MAX);
    }

    #[cfg(windows)]
    #[test]
    fn free_bytes_on_the_system_drive_is_readable() {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        assert!(free_bytes_on(&sys).is_some_and(|b| b > 0));
    }

    #[test]
    fn empty_string_is_safe() {
        assert!(is_safe_id(""));
    }

    #[test]
    fn alphanumerics_and_allowed_punctuation_are_safe() {
        assert!(is_safe_id("12345"));
        assert!(is_safe_id("steam-76561198000000000"));
        assert!(is_safe_id("some_id.v2"));
    }

    #[test]
    fn exact_dot_and_dotdot_are_rejected() {
        assert!(!is_safe_id("."));
        assert!(!is_safe_id(".."));
    }

    #[test]
    fn dot_and_dotdot_embedded_in_a_longer_id_are_still_safe() {
        // Only ids made purely of dots/spaces are path-traversal special —
        // a longer id with real characters is not.
        assert!(is_safe_id("..foo"));
        assert!(is_safe_id("a.b..c"));
    }

    #[test]
    fn ids_every_provider_really_emits_are_accepted() {
        // Prism: instance folder name, verified on the reference machine.
        assert!(is_safe_id("Modern Industrialization Extra"));
        assert!(is_safe_id("1.21.11"));
        // Prism synthetic app row, Wargaming folder-name fallback, Ubisoft/EA/GOG/Epic/Steam shapes.
        assert!(is_safe_id("__self__"));
        assert!(is_safe_id("World of Tanks EU"));
        assert!(is_safe_id("steam-730"));
        assert!(is_safe_id("1207658762"));
        assert!(is_safe_id("0449f415f5404df093b8d67c31940024"));
        assert!(is_safe_id("FabPlugin_5.8"));
        assert!(is_safe_id("{3A2F1C4E-0000-0000-0000-000000000000}"));
        assert!(is_safe_id("wow_classic"));
        assert!(is_safe_id("league_of_legends.na1"));
        // Non-ASCII folder names are legitimate on Windows.
        assert!(is_safe_id("Mundo Cúbico"));
    }

    #[test]
    fn traversal_separators_and_drive_prefixes_are_rejected() {
        for id in [
            ".",
            "..",
            "...",
            " . ",
            ".. ",
            "../x",
            "..\\x",
            "a/b",
            "a\\b",
            "/abs",
            "\\\\server\\share",
            "C:",
            "C:\\x",
            "C:x",
            "a:b",
            "a\0b",
            "\0",
            "a\nb",
            "a\tb",
        ] {
            assert!(!is_safe_id(id), "expected {id:?} to be rejected");
        }
    }

    #[test]
    fn characters_invalid_in_windows_names_are_rejected() {
        for id in ["a*b", "a?b", "a\"b", "a<b", "a>b", "a|b"] {
            assert!(!is_safe_id(id), "expected {id:?} to be rejected");
        }
    }

    #[test]
    fn overlong_ids_are_rejected() {
        assert!(is_safe_id(&"a".repeat(256)));
        assert!(!is_safe_id(&"a".repeat(257)));
    }

    #[cfg(windows)]
    #[test]
    fn icon_extraction_works_off_the_main_thread() {
        // Real check of the async-command change: icon extraction now runs on
        // pool threads, so prove it still yields a real icon from one.
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let exe = std::path::PathBuf::from(system_root).join("System32\\notepad.exe");
        if !exe.exists() {
            return;
        }
        let icon = std::thread::spawn(move || icon_pixels(&exe)).join().unwrap().unwrap();
        assert!(icon.width > 0 && icon.bgra.len() == (icon.width * icon.height * 4) as usize);
    }
}
