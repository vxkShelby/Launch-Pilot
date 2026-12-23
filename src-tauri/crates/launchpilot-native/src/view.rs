//! Text and ordering rules of the game list, ported from src/main.ts
//! (`buildSubLine`, `compareGames`, `applyFilters`, `updateSentText`, time
//! formatting). Pure, so they are unit-tested without a window.

use crate::prefs::SortMode;
use launchpilot_core::logic::{cmp_names, format_size, play_time_text, plural};
use launchpilot_core::providers::{Game, UpdateStatus};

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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Pending,
    UpToDate,
    Unknown,
}

impl StatusFilter {
    pub const ALL: [(StatusFilter, &'static str); 4] = [
        (StatusFilter::All, "All"),
        (StatusFilter::Pending, "Needs update"),
        (StatusFilter::UpToDate, "Up to date"),
        (StatusFilter::Unknown, "Unknown"),
    ];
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
        StatusFilter::Pending => matches!(g.status, UpdateStatus::UpdateAvailable | UpdateStatus::Updating),
        StatusFilter::UpToDate => g.status == UpdateStatus::UpToDate,
        StatusFilter::Unknown => g.status == UpdateStatus::Unknown,
    }
}

fn status_rank(s: UpdateStatus) -> u8 {
    match s {
        UpdateStatus::UpdateAvailable => 0,
        UpdateStatus::Updating => 1,
        UpdateStatus::Unknown => 2,
        UpdateStatus::UpToDate => 3,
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
        SortMode::Status => status_rank(a.status).cmp(&status_rank(b.status)),
        SortMode::LastPlayed => cmp_null_last_desc(a.last_played, b.last_played),
        SortMode::PlayTime => cmp_null_last_desc(a.play_time_minutes, b.play_time_minutes),
        SortMode::Size => cmp_null_last_desc(a.size_bytes, b.size_bytes),
    };
    r.then_with(|| cmp_names(&a.name, &b.name))
}

/// Local calendar time of a unix timestamp: (year, month, day, hour, minute).
/// None for values Windows cannot convert (a corrupt manifest must not render
/// as a bogus date: callers skip it, like the web UI's `validDate`).
#[cfg(windows)]
pub fn local_parts(unix_secs: u64) -> Option<(u16, u16, u16, u16, u16)> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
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
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            return None;
        }
        Some((local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute))
    }
}

#[cfg(not(windows))]
pub fn local_parts(unix_secs: u64) -> Option<(u16, u16, u16, u16, u16)> {
    // UTC off Windows; shortcut: the native app targets Windows only.
    let days = unix_secs / 86_400;
    let secs = unix_secs % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    Some((y as u16, m as u16, d as u16, (secs / 3600) as u16, ((secs % 3600) / 60) as u16))
}

#[cfg(not(windows))]
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "22 Dec 2026". PORT: the web UI used the OS locale's medium date format.
pub fn format_date(unix_secs: u64) -> Option<String> {
    let (y, mo, d, _, _) = local_parts(unix_secs)?;
    Some(format!("{d} {} {y}", MONTHS.get(mo as usize - 1)?))
}

pub fn format_date_time(unix_secs: u64) -> Option<String> {
    let (_, _, _, h, mi) = local_parts(unix_secs)?;
    Some(format!("{} {h:02}:{mi:02}", format_date(unix_secs)?))
}

/// "14:05" today, else "22 Dec 2026 14:05" (web `formatTime`).
pub fn format_time_ms(ms: u64, now_ms: u64) -> String {
    let (s, n) = (ms / 1000, now_ms / 1000);
    match (local_parts(s), local_parts(n)) {
        (Some((y, mo, d, h, mi)), Some((ny, nmo, nd, _, _))) if (y, mo, d) == (ny, nmo, nd) => format!("{h:02}:{mi:02}"),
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
    if let Some(d) = g.last_updated.and_then(format_date) {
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
/// `lanes` = (launcher name, games) of good reads; `failed` = names of lanes whose check failed.
pub fn build_report(
    lanes: &[(String, Vec<Game>)],
    failed: &[String],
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
        "| Launcher | Game | Status | Size | Build | Last played | Last updated | Play time | Status note |".into(),
        "|---|---|---|---|---|---|---|---|---|".into(),
    ];
    let mut any_play_time = false;
    for (launcher, games) in lanes {
        let mut games = games.clone();
        games.sort_by(|a, b| compare_games(a, b, sort));
        for g in &games {
            any_play_time |= g.play_time_minutes.is_some();
            lines.push(format!(
                "| {} | {} | {}{} | {} | {} | {} | {} | {} | {} |",
                md_cell(launcher),
                md_cell(&g.name),
                launchpilot_core::logic::status_label(g.status),
                if is_ignored(g) { " (ignored)" } else { "" },
                size_text(g).unwrap_or_else(|| dash.into()),
                md_cell(g.installed_build.as_deref().unwrap_or(dash)),
                g.last_played.and_then(format_date).unwrap_or_else(|| dash.into()),
                g.last_updated.and_then(format_date).unwrap_or_else(|| dash.into()),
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
            |_| false,
            SortMode::Name,
            "now",
        );
        assert!(r.contains("| Steam | A\\|B \\*C\\* | Up to date | — | — |"), "{r}");
        assert!(r.contains("x\\_y"));
        assert!(r.ends_with("Not included (latest check failed): GOG Galaxy.\n"));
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
        assert!(matches(&g, "Steam", false, "counter", StatusFilter::Pending));
        assert!(
            matches(&g, "Steam", false, "steam", StatusFilter::All),
            "launcher name is searchable"
        );
        assert!(!matches(&g, "Steam", false, "", StatusFilter::UpToDate));
        assert!(!matches(&g, "Steam", true, "", StatusFilter::Pending));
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
        assert_eq!(v.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["a", "c", "b"]);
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
        assert!(format_date(1_795_929_385).is_some_and(|d| d.ends_with("2026") || d.ends_with("2027")));
        assert_eq!(format_date(u64::MAX), None);
    }

    #[test]
    fn update_messages_say_what_was_really_done() {
        let g = game("CS2", UpdateStatus::UpdateAvailable);
        assert!(update_sent_text(&g, "Steam").starts_with("Asked Steam to verify \"CS2\""));
        assert!(update_is_request("steam") && !update_is_request("gog"));
    }
}
