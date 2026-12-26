//! Text and ordering rules of the game list, ported from src/main.ts
//! (`buildSubLine`, `compareGames`, `applyFilters`, `updateSentText`, time
//! formatting). Pure, so they are unit-tested without a window.

use crate::prefs::SortMode;
use launchpilot_core::logic::{cmp_names, play_time_text, plural};
use launchpilot_core::providers::{Game, UpdateStatus};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, DATE_SHORTDATE, LOCALE_SDECIMAL, LOCALE_SSHORTDATE, TIME_NOSECONDS,
};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

pub const DETECT_ONLY: [&str; 2] = ["riot", "rockstar"];
pub const APPROX_SIZE_LAUNCHERS: [&str; 1] = ["ea"];
pub const PLAY_TIME_TIP: &str =
    "From Steam's own localconfig.vdf. Steam doesn't document the unit; LaunchPilot reads it as minutes, so this is rounded.";
pub const WORKSHOP_TIP: &str = "From Steam's appworkshop file: the installed version of these Workshop items differs from the latest one Steam has seen. Steam updates them itself; this does not change the game's status.";
pub const UNKNOWN_TIP: &str =
    "No reliable update info: the launcher doesn't expose it, or the online check failed. LaunchPilot won't guess.";

pub fn game_key(g: &Game) -> String {
    format!("{}:{}", g.launcher, g.id)
}

/// The key of the Steam row of a Ubisoft game that was found in Steam's own
/// manifest: both ids carry the same Steam app id.
pub fn steam_key(key: &str) -> Option<String> {
    Some(format!("steam:{}", key.strip_prefix("ubisoft:steam-")?))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StatusFilter {
    #[default]
    All,
    UpdateAvailable,
    Updating,
    UpToDate,
    Unknown,
}

impl StatusFilter {
    pub const CHOICES: [(StatusFilter, &'static str); 5] = [
        (StatusFilter::All, "All"),
        (StatusFilter::UpdateAvailable, "Update available"),
        (StatusFilter::Updating, "Updating"),
        (StatusFilter::UpToDate, "Up to date"),
        (StatusFilter::Unknown, "Unknown"),
    ];
}

/// The names the web app uses, also for launchers that gave no answer yet.
pub fn launcher_label(id: &str) -> &str {
    match id {
        "steam" => "Steam",
        "epic" => "Epic Games",
        "gog" => "GOG Galaxy",
        "ea" => "EA app",
        "ubisoft" => "Ubisoft Connect",
        "battlenet" => "Battle.net",
        "riot" => "Riot Client",
        "rockstar" => "Rockstar Games Launcher",
        "prismlauncher" => "PrismLauncher",
        "wargaming" => "Wargaming Game Center",
        "ageofthering" => "Age of the Ring",
        other => other,
    }
}

/// Ignored rows match only the "All" chip: they are out of the counts on purpose.
pub fn matches(g: &Game, launcher_name: &str, ignored: bool, query: &str, filter: StatusFilter) -> bool {
    if !query.is_empty()
        && !format!("{} {}", g.name, launcher_name)
            .to_lowercase()
            .contains(&query.to_lowercase())
    {
        return false;
    }
    match filter {
        StatusFilter::All => true,
        _ if ignored => false,
        StatusFilter::UpdateAvailable => g.status == UpdateStatus::UpdateAvailable,
        StatusFilter::Updating => g.status == UpdateStatus::Updating,
        StatusFilter::UpToDate => g.status == UpdateStatus::UpToDate,
        StatusFilter::Unknown => g.status == UpdateStatus::Unknown,
    }
}

/// What is going on first, then what waits, then the rest.
fn status_rank(s: UpdateStatus) -> u8 {
    match s {
        UpdateStatus::Updating => 0,
        UpdateStatus::UpdateAvailable => 1,
        UpdateStatus::Unknown | UpdateStatus::UpToDate => 2,
    }
}

/// None last; numbers descending.
fn cmp_null_last_desc(a: Option<u64>, b: Option<u64>) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a, b) {
        (None, None) => Equal,
        (None, _) => Greater,
        (_, None) => Less,
        (Some(a), Some(b)) => b.cmp(&a),
    }
}

pub fn compare_games(a: &Game, b: &Game, sort: SortMode) -> std::cmp::Ordering {
    let r = match sort {
        SortMode::Name => std::cmp::Ordering::Equal,
        SortMode::Status => status_rank(a.status)
            .cmp(&status_rank(b.status))
            .then_with(|| cmp_null_last_desc(a.last_played, b.last_played)),
        // Only Steam reports last_updated; 0 is "no date", not 1970.
        SortMode::LastUpdated => {
            let date = |g: &Game| g.last_updated.filter(|t| *t > 0);
            cmp_null_last_desc(date(a), date(b))
        }
        SortMode::LastPlayed => cmp_null_last_desc(a.last_played, b.last_played),
        SortMode::PlayTime => cmp_null_last_desc(a.play_time_minutes, b.play_time_minutes),
        SortMode::Size => cmp_null_last_desc(a.size_bytes, b.size_bytes),
    };
    r.then_with(|| cmp_names(&a.name, &b.name))
}

/// Local calendar time of a unix timestamp: (year, month, day, hour, minute).
/// None for values Windows cannot convert (a corrupt manifest must not render
/// as a bogus date: callers skip it, like the web UI's `validDate`).
pub fn local_parts(unix_secs: u64) -> Option<(u16, u16, u16, u16, u16)> {
    let t = local_time(unix_secs)?;
    Some((t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute))
}

fn local_time(unix_secs: u64) -> Option<SYSTEMTIME> {
    // FILETIME = 100 ns ticks since 1601-01-01.
    let ticks = unix_secs.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: plain out-structs on the stack; a null time zone means the current one.
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        let ok = FileTimeToSystemTime(&ft, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0;
        ok.then_some(local)
    }
}

/// Null: the user's own. The picture on the website is drawn in English.
fn locale() -> *const u16 {
    #[cfg(test)]
    if std::env::var_os("LP_PUBLIC_SHOT").is_some() {
        return windows_sys::w!("en-US");
    }
    std::ptr::null()
}

/// Date or time as the user set it in Windows (short date, time without seconds).
fn locale_text(unix_secs: u64, time: bool) -> Option<String> {
    let t = local_time(unix_secs)?;
    let mut buf = [0u16; 128];
    let len = buf.len() as i32;
    // SAFETY: null locale = the user's; `t` and `buf` outlive the call, `len` is the size of `buf`.
    let n = unsafe {
        if time {
            GetTimeFormatEx(locale(), TIME_NOSECONDS, &t, std::ptr::null(), buf.as_mut_ptr(), len)
        } else {
            GetDateFormatEx(
                locale(),
                DATE_SHORTDATE,
                &t,
                std::ptr::null(),
                buf.as_mut_ptr(),
                len,
                std::ptr::null(),
            )
        }
    };
    // `n` counts the closing NUL; 0 = failed.
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// The user's short date. Cached: every row asks for its dates in every frame.
pub fn format_date(unix_secs: u64) -> Option<String> {
    thread_local!(static SEEN: RefCell<HashMap<u64, Option<String>>> = RefCell::default());
    SEEN.with_borrow_mut(|m| m.entry(unix_secs).or_insert_with(|| locale_text(unix_secs, false)).clone())
}

/// The user's short date without the year: "d. M. yyyy" gives "d. M.".
fn without_year(pattern: &str) -> &str {
    let separator = |c: char| !c.is_alphabetic();
    match pattern.strip_prefix(['y', 'Y']) {
        Some(rest) => rest.trim_start_matches(['y', 'Y']).trim_start_matches(separator),
        None => {
            let day_and_month = pattern.trim_end_matches(separator).trim_end_matches(['y', 'Y']);
            day_and_month.trim_end_matches(|c: char| separator(c) && c != '.')
        }
    }
}

/// The date as short as it is clear: without the year while it is this one.
pub fn format_day(unix_secs: u64, now_secs: u64) -> Option<String> {
    thread_local!(static SEEN: RefCell<HashMap<u64, Option<String>>> = RefCell::default());
    if local_parts(unix_secs)?.0 != local_parts(now_secs)?.0 {
        return format_date(unix_secs);
    }
    SEEN.with_borrow_mut(|m| m.entry(unix_secs).or_insert_with(|| day_text(unix_secs)).clone())
}

fn day_text(unix_secs: u64) -> Option<String> {
    let t = local_time(unix_secs)?;
    let mut buf = [0u16; 128];
    // SAFETY: null locale = the user's; the length is the size of `buf`.
    let n = unsafe { GetLocaleInfoEx(locale(), LOCALE_SSHORTDATE, buf.as_mut_ptr(), buf.len() as i32) };
    let pattern = String::from_utf16_lossy(buf.get(..usize::try_from(n - 1).ok()?)?);
    let pattern: Vec<u16> = without_year(&pattern).encode_utf16().chain([0]).collect();
    // SAFETY: `pattern` ends with a NUL; everything outlives the call, the length is the size of `buf`.
    let n = unsafe {
        let (len, null) = (buf.len() as i32, std::ptr::null());
        GetDateFormatEx(null, 0, &t, pattern.as_ptr(), buf.as_mut_ptr(), len, null)
    };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

pub fn format_date_time(unix_secs: u64) -> Option<String> {
    Some(format!("{} {}", format_date(unix_secs)?, locale_text(unix_secs, true)?))
}

/// `logic::format_size` with the decimal separator set in Windows.
pub fn format_size(bytes: Option<u64>) -> String {
    static SEPARATOR: OnceLock<String> = OnceLock::new();
    let sep = SEPARATOR.get_or_init(|| {
        let mut buf = [0u16; 8];
        // SAFETY: null locale = the user's; the length is the size of `buf`.
        let n = unsafe { GetLocaleInfoEx(locale(), LOCALE_SDECIMAL, buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            String::from_utf16_lossy(&buf[..n as usize - 1])
        } else {
            ".".into()
        }
    });
    launchpilot_core::logic::format_size(bytes).replace('.', sep)
}

/// Only the time today, else date and time (web `formatTime`).
pub fn format_time_ms(ms: u64, now_ms: u64) -> String {
    let (s, n) = (ms / 1000, now_ms / 1000);
    match (local_parts(s), local_parts(n)) {
        (Some((y, mo, d, _, _)), Some((ny, nmo, nd, _, _))) if (y, mo, d) == (ny, nmo, nd) => locale_text(s, true).unwrap_or_default(),
        _ => format_date_time(s).unwrap_or_default(),
    }
}

/// "just now", "5 minutes ago", "3 hours ago", "2 days ago" (web `relTime`, English).
pub fn rel_time(ms: u64, now_ms: u64) -> String {
    let min = ((now_ms.saturating_sub(ms)) as f64 / 60_000.0).round() as u64;
    if min < 1 {
        return "just now".into();
    }
    if min < 60 {
        return format!("{} ago", plural(min as usize, "minute"));
    }
    let h = (min as f64 / 60.0).round() as u64;
    if h < 48 {
        format!("{} ago", plural(h as usize, "hour"))
    } else {
        format!("{} ago", plural((h as f64 / 24.0).round() as usize, "day"))
    }
}

/// `install_date` is machine-local "YYYY-MM-DD HH:MM:SS" with no timezone:
/// shown as-is (date part), never converted.
pub fn format_install_date(s: &str) -> &str {
    let b = s.as_bytes();
    let looks_dated =
        b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && b[..10].iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if looks_dated {
        &s[..10]
    } else {
        s
    }
}

/// One piece of a row's second line; `tip` is a tooltip.
pub struct Part {
    pub text: String,
    pub tip: Option<&'static str>,
}

fn part(text: String) -> Part {
    Part { text, tip: None }
}

/// The row's second line (web `buildSubLine`), joined with " · " by the caller.
pub fn sub_line(g: &Game, can_update: bool, now_secs: u64) -> Vec<Part> {
    let mut parts = Vec::new();
    let pending = matches!(g.status, UpdateStatus::UpdateAvailable | UpdateStatus::Updating);
    if pending {
        match (g.status, g.update_bytes_total, g.update_bytes_done) {
            (UpdateStatus::Updating, Some(total), Some(done)) => {
                let pct = if total > 0 {
                    ((done as f64 / total as f64) * 100.0).floor().min(100.0) as u64
                } else {
                    0
                };
                parts.push(part(format!(
                    "{} of {} ({pct}%)",
                    format_size(Some(done)),
                    format_size(Some(total))
                )));
            }
            (UpdateStatus::Updating, Some(total), None) => parts.push(part(format!("Download size {}", format_size(Some(total))))),
            (_, Some(total), _) => parts.push(part(format!("{} to download", format_size(Some(total))))),
            _ => {}
        }
        if let Some(when) = g.update_scheduled.and_then(|s| format_date_time(s).map(|t| (s, t))) {
            let past = when.0 < now_secs;
            parts.push(Part {
                text: format!("{} {}", if past { "Was scheduled for" } else { "Scheduled" }, when.1),
                tip: Some(if past {
                    "The time the launcher had planned for this update has passed"
                } else {
                    "When the launcher plans to start this update"
                }),
            });
        }
        if g.status == UpdateStatus::UpdateAvailable && !can_update {
            parts.push(part("Start this update from the launcher itself".into()));
        }
    }
    if let Some(b) = &g.installed_build {
        parts.push(part(format!("Build {b}")));
    }
    if let Some(b) = &g.latest_build {
        parts.push(part(format!("Update to {b}")));
    }
    if let Some(d) = g.last_updated.filter(|t| *t > 0).and_then(format_date) {
        parts.push(part(format!("Updated {d}")));
    }
    if let Some(d) = g.last_played.and_then(format_date) {
        parts.push(part(format!("Last played {d}")));
    }
    if let Some(d) = &g.install_date {
        parts.push(part(format!("Installed {}", format_install_date(d))));
    }
    if let Some(m) = g.play_time_minutes {
        parts.push(Part {
            text: play_time_text(m),
            tip: Some(PLAY_TIME_TIP),
        });
    }
    if let Some(n) = g.workshop_pending.filter(|n| *n > 0) {
        parts.push(Part {
            text: format!("{} not on the latest version", plural(n as usize, "Workshop item")),
            tip: Some(WORKSHOP_TIP),
        });
    }
    parts
}

/// Part of a running download that is done.
pub fn part_done(g: &Game) -> Option<f32> {
    match (g.status, g.update_bytes_total, g.update_bytes_done) {
        (UpdateStatus::Updating, Some(total), Some(done)) if total > 0 => Some((done as f32 / total as f32).min(1.0)),
        _ => None,
    }
}

/// "41 %"
pub fn percent(g: &Game) -> Option<String> {
    part_done(g).map(|p| format!("{} %", (p * 100.0).floor()))
}

pub fn bytes_left(g: &Game) -> Option<u64> {
    Some(g.update_bytes_total?.saturating_sub(g.update_bytes_done?))
}

/// The most useful thing known about a waiting update, in a few words.
pub fn update_note(g: &Game, can_update: bool, now_secs: u64) -> String {
    if let Some(total) = g.update_bytes_total {
        return format_size(Some(total));
    }
    if let Some(when) = g.update_scheduled {
        if let (Some(day), Some(time)) = (format_day(when, now_secs), locale_text(when, true)) {
            let word = if when < now_secs { "Was scheduled" } else { "Scheduled" };
            return format!("{word} {day}, {time}");
        }
    }
    if can_update {
        "Size not reported".into()
    } else {
        "Start from the launcher".into()
    }
}

/// The same note in fewer and fewer words, for narrow places.
pub fn shorter_notes(note: String) -> Vec<String> {
    let mut all = Vec::new();
    for (long, short) in [("Was scheduled ", "Was due "), ("Scheduled ", "Due ")] {
        if let Some(when) = note.strip_prefix(long) {
            all.extend([format!("{short}{when}"), when.into()]);
            all.extend(when.split(", ").next().map(String::from));
        }
    }
    if note == "Size not reported" {
        all.extend(["Size unknown".into(), "Size ?".into()]);
    }
    all.insert(0, note);
    all
}

/// `Why unknown: …` / `Note: …` line under a row.
pub fn reason_line(g: &Game) -> Option<String> {
    let r = g.status_reason.as_deref()?;
    Some(if g.status == UpdateStatus::Unknown {
        format!("Why unknown: {r}")
    } else {
        format!("Note: {r}")
    })
}

pub fn size_text(g: &Game) -> Option<String> {
    let approx = APPROX_SIZE_LAUNCHERS.contains(&g.launcher);
    g.size_bytes
        .map(|b| format!("{}{}", if approx { "approx. " } else { "" }, format_size(Some(b))))
}

/// Only Steam takes a per-game request; GOG opens the game's page; the rest
/// only open the launcher (web `UPDATE_KIND`).
pub fn update_is_request(launcher: &str) -> bool {
    launcher == "steam"
}

/// Message after a successful trigger_update: says only what was really done.
pub fn update_sent_text(g: &Game, launcher_name: &str) -> String {
    match g.launcher {
        "steam" => format!(
            "Asked {launcher_name} to verify \"{}\". What it downloads is up to {launcher_name}.",
            g.name
        ),
        "gog" => format!("Opened \"{}\" in {launcher_name}. Start the update there.", g.name),
        _ => format!("Opened {launcher_name}. Update \"{}\" there.", g.name),
    }
}

/// Names come from launcher manifests: keep them one plain Markdown table cell.
fn md_cell(s: &str) -> String {
    let flat = s.split(['\r', '\n']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(flat.len());
    for c in flat.chars() {
        if matches!(c, '\\' | '|' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// "Copy report": Markdown table of every game of the lanes read OK (web `buildReport`).
/// `lanes` = (launcher name, games) of good reads; `failed` = names of lanes whose check failed;
/// `hidden` = names of the launchers the user hid.
pub fn build_report(
    lanes: &[(String, Vec<Game>)],
    failed: &[String],
    hidden: &[String],
    is_ignored: impl Fn(&Game) -> bool,
    sort: SortMode,
    generated: &str,
) -> String {
    let dash = "—";
    let total: usize = lanes.iter().map(|(_, g)| g.len()).sum();
    let mut lines = vec![
        "# LaunchPilot library report".to_string(),
        String::new(),
        format!("Generated {generated}. {}.", plural(total, "game")),
        String::new(),
        "| Launcher | Game | Status | Size | Build | Update to | Last played | Last updated | Play time | Status note |".into(),
        "|---|---|---|---|---|---|---|---|---|---|".into(),
    ];
    let mut any_play_time = false;
    for (launcher, games) in lanes {
        let mut games = games.clone();
        games.sort_by(|a, b| compare_games(a, b, sort));
        for g in &games {
            any_play_time |= g.play_time_minutes.is_some();
            lines.push(format!(
                "| {} | {} | {}{} | {} | {} | {} | {} | {} | {} | {} |",
                md_cell(launcher),
                md_cell(&g.name),
                launchpilot_core::logic::status_label(g.status),
                if is_ignored(g) { " (ignored)" } else { "" },
                size_text(g).unwrap_or_else(|| dash.into()),
                md_cell(g.installed_build.as_deref().unwrap_or(dash)),
                md_cell(g.latest_build.as_deref().unwrap_or(dash)),
                g.last_played.and_then(format_date).unwrap_or_else(|| dash.into()),
                g.last_updated
                    .filter(|t| *t > 0)
                    .and_then(format_date)
                    .unwrap_or_else(|| dash.into()),
                g.play_time_minutes.map(play_time_text).unwrap_or_else(|| dash.into()),
                g.status_reason.as_deref().map(md_cell).unwrap_or_else(|| dash.into()),
            ));
        }
    }
    if any_play_time {
        lines.extend([
            String::new(),
            "Play time is read from Steam's localconfig.vdf; its unit (minutes) is inferred, so it is rounded.".into(),
        ]);
    }
    if !failed.is_empty() {
        lines.extend([String::new(), format!("Not included (latest check failed): {}.", failed.join(", "))]);
    }
    if !hidden.is_empty() {
        lines.extend([
            String::new(),
            format!("Not included (hidden in LaunchPilot, not checked): {}.", hidden.join(", ")),
        ]);
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_cells_cannot_break_the_markdown_table() {
        let mut g = game("A|B\n*C*", UpdateStatus::UpToDate);
        g.status_reason = Some("x_y".into());
        let r = build_report(
            &[("Steam".into(), vec![g])],
            &["GOG Galaxy".into()],
            &["Epic Games".into()],
            |_| false,
            SortMode::Name,
            "now",
        );
        assert!(r.contains("| Steam | A\\|B \\*C\\* | Up to date | — | — |"), "{r}");
        assert!(r.contains("x\\_y"));
        assert!(r.contains("Not included (latest check failed): GOG Galaxy.\n"));
        assert!(r.ends_with("Not included (hidden in LaunchPilot, not checked): Epic Games.\n"));
    }

    use super::*;

    fn game(name: &str, status: UpdateStatus) -> Game {
        Game {
            launcher: "steam",
            id: "1".into(),
            name: name.into(),
            status,
            ..Default::default()
        }
    }

    #[test]
    fn filters_follow_the_web_chips_and_ignored_rows_match_only_all() {
        let g = game("Counter-Strike 2", UpdateStatus::UpdateAvailable);
        assert!(matches(&g, "Steam", false, "counter", StatusFilter::UpdateAvailable));
        assert!(
            matches(&g, "Steam", false, "steam", StatusFilter::All),
            "launcher name is searchable"
        );
        assert!(matches(&g, "Steam", false, "", StatusFilter::UpdateAvailable));
        assert!(!matches(&g, "Steam", false, "", StatusFilter::Updating));
        assert!(!matches(&g, "Steam", false, "", StatusFilter::UpToDate));
        assert!(!matches(&g, "Steam", true, "", StatusFilter::UpdateAvailable));
        assert!(matches(&g, "Steam", true, "", StatusFilter::All));
    }

    #[test]
    fn sort_puts_missing_values_last_then_names() {
        let mut a = game("b", UpdateStatus::UpToDate);
        a.size_bytes = Some(5);
        let b = game("a", UpdateStatus::UpdateAvailable);
        let mut c = game("c", UpdateStatus::Unknown);
        c.size_bytes = Some(9);
        let mut v = [a, b, c];
        v.sort_by(|x, y| compare_games(x, y, SortMode::Size));
        assert_eq!(v.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        v.sort_by(|x, y| compare_games(x, y, SortMode::Status));
        assert_eq!(v.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        v[2].last_played = Some(1);
        v.sort_by(|x, y| compare_games(x, y, SortMode::Status));
        assert_eq!(v.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["a", "c", "b"]);
    }

    #[test]
    fn a_short_date_leaves_only_the_year_out() {
        for (pattern, short) in [
            ("d. M. yyyy", "d. M."),
            ("dd.MM.yyyy", "dd.MM."),
            ("M/d/yyyy", "M/d"),
            ("yyyy-MM-dd", "MM-dd"),
            ("yyyy. MM. dd.", "MM. dd."),
            ("dd/MM/yy", "dd/MM"),
        ] {
            assert_eq!(without_year(pattern), short);
        }
        let (then, now) = (1_795_929_385, 1_796_000_000);
        assert!(format_day(then, now).unwrap().len() < format_date(then).unwrap().len());
        assert_eq!(format_day(then, now + 400 * 86_400), format_date(then));
    }

    #[test]
    fn the_note_on_an_update_says_the_most_useful_thing_known() {
        let mut g = game("X", UpdateStatus::UpdateAvailable);
        assert_eq!(update_note(&g, true, 0), "Size not reported");
        assert_eq!(update_note(&g, false, 0), "Start from the launcher");
        assert_eq!(shorter_notes(update_note(&g, true, 0)).last().unwrap(), "Size ?");
        assert_eq!(
            shorter_notes("Was scheduled 26. 12., 4:11".into())[1..],
            ["Was due 26. 12., 4:11", "26. 12., 4:11", "26. 12."]
        );
        assert_eq!(shorter_notes("2 KB".into()), ["2 KB"]);
        g.update_scheduled = Some(1_795_929_385);
        assert!(update_note(&g, true, 0).starts_with("Scheduled "));
        assert!(update_note(&g, true, 1_796_000_000).starts_with("Was scheduled "));
        g.update_bytes_total = Some(2048);
        assert_eq!(update_note(&g, true, 0), "2 KB");
        g.status = UpdateStatus::Updating;
        g.update_bytes_done = Some(1024);
        assert_eq!((percent(&g), bytes_left(&g)), (Some("50 %".into()), Some(1024)));
    }

    #[test]
    fn sub_line_states_only_what_the_launcher_reported() {
        let mut g = game("CS2", UpdateStatus::Updating);
        g.update_bytes_total = Some(2048);
        g.update_bytes_done = Some(1024);
        g.installed_build = Some("42".into());
        g.play_time_minutes = Some(0);
        g.workshop_pending = Some(0);
        let text: Vec<String> = sub_line(&g, true, 0).into_iter().map(|p| p.text).collect();
        assert_eq!(text, ["1 KB of 2 KB (50%)", "Build 42", "No play time recorded"]);
        g.update_bytes_done = None;
        assert_eq!(sub_line(&g, true, 0)[0].text, "Download size 2 KB");
        assert_eq!((percent(&g), part_done(&g), bytes_left(&g)), (None, None, None));
        let mut e = game("X", UpdateStatus::UpdateAvailable);
        e.launcher = "epic";
        assert_eq!(sub_line(&e, false, 0)[0].text, "Start this update from the launcher itself");
    }

    #[test]
    fn install_date_is_shown_as_written() {
        assert_eq!(format_install_date("2025-10-20 22:19:49"), "2025-10-20");
        assert_eq!(format_install_date("garbage"), "garbage");
    }

    #[test]
    fn relative_time_words() {
        assert_eq!(rel_time(0, 20_000), "just now");
        assert_eq!(rel_time(0, 60_000), "1 minute ago");
        assert_eq!(rel_time(0, 3 * 3_600_000), "3 hours ago");
        assert_eq!(rel_time(0, 72 * 3_600_000), "3 days ago");
    }

    #[test]
    fn dates_convert_and_absurd_values_are_skipped() {
        assert!(format_date(1_795_929_385).is_some_and(|d| d.contains("26")));
        assert_eq!(format_date(u64::MAX), None);
    }

    #[test]
    fn update_messages_say_what_was_really_done() {
        let g = game("CS2", UpdateStatus::UpdateAvailable);
        assert!(update_sent_text(&g, "Steam").starts_with("Asked Steam to verify \"CS2\""));
        assert!(update_is_request("steam") && !update_is_request("gog"));
    }

    #[test]
    fn recently_updated_is_newest_first_and_no_date_goes_last_by_name() {
        let dated = |name: &str, t: Option<u64>| Game {
            last_updated: t,
            ..game(name, UpdateStatus::UpToDate)
        };
        let mut v = [
            dated("Zed", None),
            dated("Old", Some(100)),
            dated("Never", Some(0)),
            dated("New", Some(300)),
            dated("Alpha", None),
            dated("Also new", Some(300)),
        ];
        v.sort_by(|a, b| compare_games(a, b, SortMode::LastUpdated));
        let names: Vec<_> = v.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Also new", "New", "Old", "Alpha", "Never", "Zed"]);
        // 0 is no date: it must not show as 1970.
        assert!(sub_line(&dated("Never", Some(0)), true, 0).is_empty());
    }

    #[test]
    fn sizes_and_times_use_the_windows_format() {
        let s = format_size(Some(28_207_251_456));
        assert!(s.starts_with("26") && s.ends_with("3 GB"), "{s}");
        assert!(format_date_time(1_795_929_385).unwrap().len() > format_date(1_795_929_385).unwrap().len());
    }
}
