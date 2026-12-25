//! Pure UI rules ported from `src/logic.ts` (v0.9.6) so the native front end
//! shares one tested definition. Same semantics; the Node tests of
//! `src/logic.test.mjs` are ported at the bottom (`listKeyApplies` lives in the
//! native app's `handle_keys`, with a UI test there). Differences
//! from the TS version are marked `PORT:`.

use crate::providers::UpdateStatus;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn is_pending_status(s: UpdateStatus) -> bool {
    matches!(s, UpdateStatus::UpdateAvailable | UpdateStatus::Updating)
}

/// Case-insensitive name order. PORT: the web UI used `Intl.Collator()` (OS
/// locale); this is a plain lowercase compare, so accented names may sort
/// differently. shortcut: no ICU collation, upgrade with `icu_collator` if
/// users report odd order.
pub fn cmp_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

// ------------------------------------------------------------------ ignore
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct IgnoredEntry {
    pub label: String,
    pub build: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum IgnoreVerdict {
    /// still the ignored update
    Keep,
    /// game not listed on this read: keep it once (a drive may be unplugged)
    Missing,
    /// the ignored update is over
    Drop,
    /// a different installed build: over, and any update on it is a new one
    DropNewBuild,
}

/// An ignore covers the update that was pending when you clicked it. It ends
/// once a successful read shows the game up to date or updating, shows a
/// different installed build, or no longer lists the game on two successful
/// reads in a row. Unknown and failed reads keep it.
pub fn ignore_verdict(entry: &IgnoredEntry, game: Option<(UpdateStatus, Option<&str>)>, missed_before: u32) -> IgnoreVerdict {
    let Some((status, installed_build)) = game else {
        return if missed_before >= 1 {
            IgnoreVerdict::Drop
        } else {
            IgnoreVerdict::Missing
        };
    };
    if let (Some(e), Some(g)) = (entry.build.as_deref(), installed_build) {
        if e != g {
            return IgnoreVerdict::DropNewBuild;
        }
    }
    if matches!(status, UpdateStatus::UpToDate | UpdateStatus::Updating) {
        return IgnoreVerdict::Drop;
    }
    IgnoreVerdict::Keep
}

// ---------------------------------------------------------- notifications
pub struct PendingGame<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub status: UpdateStatus,
}

/// One launcher's new baseline and the names to notify about. Real
/// transitions only: update_available now, and not pending at the last good
/// read. Unknown keeps the previous known state. `prev` None = first good
/// read: only seeds, never notifies.
pub fn diff_pending(
    prev: Option<&BTreeSet<String>>,
    games: &[PendingGame],
    is_ignored: impl Fn(&str) -> bool,
) -> (BTreeSet<String>, Vec<String>) {
    let mut next = BTreeSet::new();
    let mut fresh = Vec::new();
    for g in games {
        let pending = is_pending_status(g.status);
        if pending || (g.status == UpdateStatus::Unknown && prev.is_some_and(|p| p.contains(g.key))) {
            next.insert(g.key.to_string());
        }
        if let Some(p) = prev {
            if g.status == UpdateStatus::UpdateAvailable && !p.contains(g.key) && !is_ignored(g.key) {
                fresh.push(g.name.to_string());
            }
        }
    }
    (next, fresh)
}

// ------------------------------------------------------------ what changed
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SnapEntry {
    pub name: String,
    pub status: UpdateStatus,
}

/// key `launcher:gameId` -> what one completed check read.
pub type Snapshot = BTreeMap<String, SnapEntry>;

#[derive(Debug, PartialEq, Default, Clone)]
pub struct Changes {
    pub new_updates: Vec<String>,
    pub finished: Vec<String>,
    pub new_games: Vec<String>,
}

fn launcher_of(key: &str) -> &str {
    key.split_once(':').map_or("", |(l, _)| l)
}

/// Only games of launchers read successfully both times are compared, so a
/// launcher that failed or was just installed does not show its whole library
/// as "new". Unknown on either side is not a change.
/// PORT: iterates in key order (the TS object kept insertion order), so names
/// inside one category may be listed in a different order.
pub fn diff_snapshots(prev: &Snapshot, next: &Snapshot, comparable: impl Fn(&str) -> bool, is_ignored: impl Fn(&str) -> bool) -> Changes {
    let mut out = Changes::default();
    for (key, g) in next {
        if !comparable(launcher_of(key)) {
            continue;
        }
        match prev.get(key) {
            None => out.new_games.push(g.name.clone()),
            Some(before) => {
                if before.status == UpdateStatus::UpToDate && g.status == UpdateStatus::UpdateAvailable && !is_ignored(key) {
                    out.new_updates.push(g.name.clone());
                } else if is_pending_status(before.status) && g.status == UpdateStatus::UpToDate {
                    out.finished.push(g.name.clone());
                }
            }
        }
    }
    out
}

/// One completed check as stored between sessions (`lastSeen`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StoredSnapshot {
    /// Unix milliseconds.
    pub at: u64,
    /// launchers read successfully in that check
    pub ok: Vec<String>,
    pub games: Snapshot,
}

/// What to store after a check: launchers that failed this time keep their
/// entries (and `ok` membership) from `prev` (review R4 M3).
pub fn keep_failed_lanes(prev: Option<&StoredSnapshot>, next: StoredSnapshot) -> StoredSnapshot {
    let Some(prev) = prev else { return next };
    let kept: Vec<String> = prev.ok.iter().filter(|l| !next.ok.contains(l)).cloned().collect();
    let mut games = next.games;
    for (key, g) in &prev.games {
        if kept.iter().any(|l| l == launcher_of(key)) {
            games.insert(key.clone(), g.clone());
        }
    }
    let mut ok = next.ok;
    ok.extend(kept);
    StoredSnapshot { at: next.at, ok, games }
}

/// Hidden launchers leave the stored check: shown again, they start afresh
/// instead of being compared with an old read.
pub fn without_launchers(s: &StoredSnapshot, hidden: impl Fn(&str) -> bool) -> StoredSnapshot {
    StoredSnapshot {
        at: s.at,
        ok: s.ok.iter().filter(|l| !hidden(l)).cloned().collect(),
        games: s
            .games
            .iter()
            .filter(|(k, _)| !hidden(launcher_of(k)))
            .map(|(k, g)| (k.clone(), g.clone()))
            .collect(),
    }
}

fn names(list: &[String], max: usize) -> String {
    let shown = list.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if list.len() > max {
        format!("{shown} and {} more", list.len() - max)
    } else {
        shown
    }
}

/// "" when nothing changed.
pub fn changes_text(c: &Changes) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    let mut parts = Vec::new();
    if !c.new_updates.is_empty() {
        parts.push(format!(
            "{} ({})",
            n(c.new_updates.len(), "new update", "new updates"),
            names(&c.new_updates, 3)
        ));
    }
    if !c.finished.is_empty() {
        parts.push(format!(
            "{} ({})",
            n(c.finished.len(), "update finished", "updates finished"),
            names(&c.finished, 3)
        ));
    }
    if !c.new_games.is_empty() {
        parts.push(format!(
            "{} ({})",
            n(c.new_games.len(), "new game", "new games"),
            names(&c.new_games, 3)
        ));
    }
    parts.join(" · ")
}

// ---------------------------------------------------------- change history
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    NewUpdates,
    Finished,
    NewGames,
}

/// One game of what `diff_snapshots` found.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    /// When the check that noticed it finished (ms), not when it happened.
    pub at: u64,
    pub kind: ChangeKind,
    pub name: String,
}

pub const MAX_HISTORY: usize = 200;

/// Newest first.
pub fn add_to_history(history: &mut Vec<HistoryEntry>, c: &Changes, at: u64) {
    let kinds = [
        (ChangeKind::NewUpdates, &c.new_updates),
        (ChangeKind::Finished, &c.finished),
        (ChangeKind::NewGames, &c.new_games),
    ];
    let new = kinds
        .into_iter()
        .flat_map(|(kind, names)| names.iter().map(move |n| HistoryEntry { at, kind, name: n.clone() }));
    history.splice(0..0, new.collect::<Vec<_>>());
    history.truncate(MAX_HISTORY);
}

// ------------------------------------------------------ Update all choices
/// Which games start ticked. A first opening ticks all. When the dialog comes
/// back because the list changed (`prev` = shown, chosen), what was unticked
/// stays so, and a new game is ticked only if nothing had been unticked.
pub fn initial_choice(keys: &[String], prev: Option<(&[String], &BTreeSet<String>)>) -> BTreeSet<String> {
    let Some((shown, chosen)) = prev else {
        return keys.iter().cloned().collect();
    };
    let had_all = shown.iter().all(|k| chosen.contains(k));
    let ticked = |k: &&String| chosen.contains(*k) || (had_all && !shown.contains(k));
    keys.iter().filter(ticked).cloned().collect()
}

// ---------------------------------------------------------------- overview
/// The Overview's numbers: counted from the games of the last check, nothing
/// derived beyond a sum. Bytes cover only the `*_known` games whose launcher
/// reports them. Waiting: the full download. Running: what is left.
#[derive(Default, Debug, PartialEq, Clone, Copy)]
pub struct OverviewCounts {
    pub available: usize,
    pub updating: usize,
    pub up_to_date: usize,
    pub unknown: usize,
    pub available_bytes: u64,
    pub available_known: usize,
    pub updating_bytes: u64,
    pub updating_known: usize,
}

pub fn overview_counts<'a>(games: impl IntoIterator<Item = &'a crate::providers::Game>) -> OverviewCounts {
    let mut c = OverviewCounts::default();
    for g in games {
        match (g.status, g.update_bytes_total) {
            (UpdateStatus::UpToDate, _) => c.up_to_date += 1,
            (UpdateStatus::Unknown, _) => c.unknown += 1,
            (UpdateStatus::Updating, total) => {
                c.updating += 1;
                if let (Some(total), Some(done)) = (total, g.update_bytes_done) {
                    c.updating_known += 1;
                    c.updating_bytes = c.updating_bytes.saturating_add(total.saturating_sub(done));
                }
            }
            (UpdateStatus::UpdateAvailable, total) => {
                c.available += 1;
                if let Some(total) = total {
                    c.available_known += 1;
                    c.available_bytes = c.available_bytes.saturating_add(total);
                }
            }
        }
    }
    c
}

/// Tiles layout, Up / Down: the stop in the next row on screen nearest to the
/// current one's left edge. `stops` = (left, top) in reading order; items of one
/// grid row share their top. Stays put at either end.
pub fn row_step(stops: &[(f32, f32)], i: usize, down: bool) -> usize {
    let cur = stops[i];
    let mut best = i;
    let mut j = i;
    loop {
        let next = if down { j + 1 } else { j.wrapping_sub(1) };
        let Some(s) = stops.get(next) else { return best };
        j = next;
        if (s.1 - cur.1).abs() < 1.0 {
            continue;
        }
        if best == i {
            best = j;
        } else if (s.1 - stops[best].1).abs() >= 1.0 {
            return best;
        } else if (s.0 - cur.0).abs() < (stops[best].0 - cur.0).abs() {
            best = j;
        }
    }
}

// -------------------------------------------------------------- lane order
/// rank 0 = has updates, 1 = check failed, 2 = the rest. With `urgent_first`
/// the rank wins; ties (or all, without it) follow the user's order, then the backend's.
pub fn order_lanes(ids: &[String], rank: impl Fn(&str) -> u8, user_order: &[String], urgent_first: bool) -> Vec<String> {
    let pos = |id: &str| {
        user_order
            .iter()
            .position(|u| u == id)
            .unwrap_or_else(|| user_order.len() + ids.iter().position(|i| i == id).unwrap_or(0))
    };
    let mut out = ids.to_vec();
    out.sort_by(|a, b| {
        let r = if urgent_first {
            rank(a).cmp(&rank(b))
        } else {
            std::cmp::Ordering::Equal
        };
        r.then_with(|| pos(a).cmp(&pos(b)))
    });
    out
}

/// Moves `id` one place up (-1) or down (1); returns the new order.
pub fn move_lane(order: &[String], id: &str, dir: i32) -> Vec<String> {
    let mut out = order.to_vec();
    if let Some(i) = out.iter().position(|x| x == id) {
        let j = i as i64 + dir as i64;
        if j >= 0 && (j as usize) < out.len() {
            out.swap(i, j as usize);
        }
    }
    out
}

// ------------------------------------------------------------- play time
/// Steam's `Playtime` unit (minutes) is inferred, not documented, so only
/// whole hours are shown, always as "about". 0 is a real value.
pub fn play_time_text(minutes: u64) -> String {
    if minutes == 0 {
        return "No play time recorded".into();
    }
    if minutes < 60 {
        return "Played under 1 h".into();
    }
    format!("Played about {} h", (minutes as f64 / 60.0).round() as u64)
}

// ------------------------------------------------------------- leftovers
const LEFTOVER_KIND_ORDER: [&str; 3] = ["orphan_folder", "orphan_shader_cache", "stuck_download"];

pub struct LeftoverGroup<'a> {
    pub launcher: &'a str,
    pub kind: &'a str,
    pub items: Vec<&'a crate::leftovers::Leftover>,
}

/// Groups per launcher (first-seen order), then per kind in a fixed order
/// (unknown kinds last, kept); paths sorted inside a group.
pub fn group_leftovers(list: &[crate::leftovers::Leftover]) -> Vec<LeftoverGroup<'_>> {
    let mut launchers: Vec<&str> = Vec::new();
    let mut groups: Vec<LeftoverGroup> = Vec::new();
    for l in list {
        if !launchers.contains(&l.launcher) {
            launchers.push(l.launcher);
        }
        match groups.iter_mut().find(|g| g.launcher == l.launcher && g.kind == l.kind) {
            Some(g) => g.items.push(l),
            None => groups.push(LeftoverGroup {
                launcher: l.launcher,
                kind: l.kind,
                items: vec![l],
            }),
        }
    }
    let kind_pos = |k: &str| {
        LEFTOVER_KIND_ORDER
            .iter()
            .position(|x| *x == k)
            .unwrap_or(LEFTOVER_KIND_ORDER.len())
    };
    let lpos = |l: &str| launchers.iter().position(|x| *x == l).unwrap_or(0);
    groups.sort_by(|a, b| {
        lpos(a.launcher)
            .cmp(&lpos(b.launcher))
            .then(kind_pos(a.kind).cmp(&kind_pos(b.kind)))
    });
    for g in &mut groups {
        g.items.sort_by(|a, b| cmp_names(&a.path_display, &b.path_display));
    }
    groups
}

// ------------------------------------------------------------ quiet hours
/// "HH:MM" -> minutes after midnight, else None.
pub fn parse_clock(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b.iter().enumerate().all(|(i, c)| i == 2 || c.is_ascii_digit()) {
        return None;
    }
    let h = s[..2].parse::<u32>().ok()?;
    let m = s[3..].parse::<u32>().ok()?;
    (h <= 23 && m <= 59).then_some(h * 60 + m)
}

/// Wall-clock minutes; `from` is inside, `to` is not; from > to crosses
/// midnight; from == to is empty.
pub fn in_quiet_hours(now: u32, from: u32, to: u32) -> bool {
    if from == to {
        return false;
    }
    if from < to {
        now >= from && now < to
    } else {
        now >= from || now < to
    }
}

// ------------------------------------------------------------- disk usage
#[derive(Debug, PartialEq)]
pub struct LauncherSize {
    pub launcher: String,
    pub bytes: u64,
    pub sized: usize,
    pub no_size: usize,
}

/// Sizes the launchers reported, per launcher. Games without a size are only
/// counted, never estimated. Sorted by known bytes, largest first.
pub fn size_by_launcher<'a>(games: impl IntoIterator<Item = (&'a str, Option<u64>)>) -> Vec<LauncherSize> {
    let mut m: Vec<LauncherSize> = Vec::new();
    for (launcher, size) in games {
        let i = match m.iter().position(|e| e.launcher == launcher) {
            Some(i) => i,
            None => {
                m.push(LauncherSize {
                    launcher: launcher.to_string(),
                    bytes: 0,
                    sized: 0,
                    no_size: 0,
                });
                m.len() - 1
            }
        };
        match size {
            None => m[i].no_size += 1,
            Some(b) => {
                m[i].bytes = m[i].bytes.saturating_add(b);
                m[i].sized += 1;
            }
        }
    }
    m.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| cmp_names(&a.launcher, &b.launcher)));
    m
}

// ------------------------------------------------- library export / compare
/// No paths, sizes or times: only what identifies a game and its build.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LibraryEntry {
    pub launcher: String,
    pub id: String,
    pub name: String,
    pub status: UpdateStatus,
    pub build: Option<String>,
}

pub const LIBRARY_FORMAT: &str = "launchpilot-library";
pub const MAX_LIBRARY_CHARS: usize = 2_000_000;
const MAX_LIBRARY_GAMES: usize = 20_000;
const MAX_FIELD_CHARS: usize = 512;

/// Same JSON as the web UI's `JSON.stringify(.., null, 1)` (one-space indent).
pub fn library_json(games: &[LibraryEntry]) -> String {
    #[derive(Serialize)]
    struct Doc<'a> {
        format: &'static str,
        version: u32,
        games: &'a [LibraryEntry],
    }
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    let doc = Doc {
        format: LIBRARY_FORMAT,
        version: 1,
        games,
    };
    // Serialising plain strings/enums into a Vec cannot fail.
    doc.serialize(&mut ser).expect("library json");
    String::from_utf8(out).unwrap_or_default()
}

/// JS `string.length` (UTF-16 units), so the limits match the web UI.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Pasted text is untrusted: size-capped, every field type- and
/// length-checked. Returns the entries or a message for the user.
pub fn parse_library(text: &str) -> Result<Vec<LibraryEntry>, String> {
    if js_len(text) > MAX_LIBRARY_CHARS {
        return Err(format!(
            "That is more than {} MB of text; a LaunchPilot library is much smaller.",
            MAX_LIBRARY_CHARS / 1_000_000
        ));
    }
    let data: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| "That is not valid JSON. Paste the whole text from Copy library as JSON on the other PC.".to_string())?;
    let games = match (
        data.get("format").and_then(|f| f.as_str()),
        data.get("games").and_then(|g| g.as_array()),
    ) {
        (Some(LIBRARY_FORMAT), Some(g)) if data.is_object() => g,
        _ => return Err("That JSON is not a LaunchPilot library.".into()),
    };
    if games.len() > MAX_LIBRARY_GAMES {
        return Err(format!("Too many games (more than {MAX_LIBRARY_GAMES})."));
    }
    let field = |e: &serde_json::Value, k: &str| -> Option<String> {
        e.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && js_len(s) <= MAX_FIELD_CHARS)
            .map(str::to_string)
    };
    let mut out = Vec::with_capacity(games.len());
    for e in games {
        let n = out.len() + 1;
        if ["launcher", "id", "name"]
            .iter()
            .any(|k| e.get(k).and_then(|v| v.as_str()).is_some_and(|s| js_len(s) > MAX_FIELD_CHARS))
        {
            return Err(format!("Entry {n} has a launcher, id or name that is too long."));
        }
        let (Some(launcher), Some(id), Some(name)) = (field(e, "launcher"), field(e, "id"), field(e, "name")) else {
            return Err(format!("Entry {n} is missing its launcher, id or name."));
        };
        let build = match e.get("build") {
            None | Some(serde_json::Value::Null) => None,
            Some(_) => Some(field(e, "build").ok_or_else(|| format!("Entry {n} has an unreadable build."))?),
        };
        let status = e
            .get("status")
            .cloned()
            .and_then(|s| serde_json::from_value::<UpdateStatus>(s).ok())
            .unwrap_or(UpdateStatus::Unknown);
        out.push(LibraryEntry {
            launcher,
            id,
            name,
            status,
            build,
        });
    }
    Ok(out)
}

#[derive(Debug, Default)]
pub struct LibraryDiff {
    pub only_here: Vec<LibraryEntry>,
    pub only_there: Vec<LibraryEntry>,
    pub builds: Vec<(LibraryEntry, LibraryEntry)>,
}

/// Keyed on launcher + id. A build difference needs a build on both sides.
pub fn compare_libraries(here: &[LibraryEntry], there: &[LibraryEntry]) -> LibraryDiff {
    let key = |g: &LibraryEntry| (g.launcher.clone(), g.id.clone());
    let theirs: HashMap<_, &LibraryEntry> = there.iter().map(|g| (key(g), g)).collect();
    let mine: std::collections::HashSet<_> = here.iter().map(key).collect();
    let mut d = LibraryDiff::default();
    for g in here {
        match theirs.get(&key(g)) {
            None => d.only_here.push(g.clone()),
            Some(t) => {
                if let (Some(a), Some(b)) = (&g.build, &t.build) {
                    if a != b {
                        d.builds.push((g.clone(), (*t).clone()));
                    }
                }
            }
        }
    }
    for g in there {
        // `theirs` keeps the last entry of a repeated key; so does this list.
        if !mine.contains(&key(g)) && std::ptr::eq(theirs[&key(g)], g) {
            d.only_there.push(g.clone());
        }
    }
    d.only_here.sort_by(|a, b| cmp_names(&a.name, &b.name));
    d.only_there.sort_by(|a, b| cmp_names(&a.name, &b.name));
    d.builds.sort_by(|a, b| cmp_names(&a.0.name, &b.0.name));
    d
}

/// WCAG 2.1.4: single-letter J/K can be switched off in Settings (`single_keys`) and act only with
/// focus in the list or on nothing; the arrows only inside the list (web `listKeyApplies`).
pub fn list_key_applies(letter: bool, in_list: bool, no_focus: bool, single_keys: bool) -> bool {
    if letter {
        single_keys && (in_list || no_focus)
    } else {
        in_list
    }
}

// ----------------------------------------------------------------- filter
/// Spoken after the user changes the filter. `empty_text` is the visible
/// empty-state sentence, if any.
pub fn filter_announcement(shown: usize, filtering: bool, empty_text: &str) -> String {
    if !empty_text.is_empty() {
        empty_text.into()
    } else if !filtering {
        "Filter cleared, all games shown.".into()
    } else {
        format!("{} shown.", plural(shown, "game"))
    }
}

// ------------------------------------------------------------ formatting
/// 1024-based size with B/KB/MB/GB/TB; one decimal from GB up.
/// PORT: the web UI used the OS locale's decimal separator; this always uses ".".
pub fn format_size(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else { return "—".into() };
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut u = 0;
    while value >= 1024.0 && u < UNITS.len() - 1 {
        value /= 1024.0;
        u += 1;
    }
    let decimals = if u >= 3 { 1 } else { 0 };
    // Ties go up, as `toFixed` does in the web app; `{:.n}` alone would round them to even.
    let round = |v: f64, decimals: i32| {
        let f = 10f64.powi(decimals);
        (v * f).round() / f
    };
    // Rounding must not produce "1024.0 GB": bump the unit instead.
    if u < UNITS.len() - 1 && round(value, decimals) >= 1024.0 {
        value /= 1024.0;
        u += 1;
    }
    let decimals = if u >= 3 { 1 } else { 0 };
    format!("{:.*} {}", decimals as usize, round(value, decimals), UNITS[u])
}

pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {}{}", one, if n == 1 { "" } else { "s" })
}

/// Counts for the lane badge, header and tray: (update available, updating).
pub fn count_pending(statuses: impl IntoIterator<Item = UpdateStatus>) -> (usize, usize) {
    statuses.into_iter().fold((0, 0), |(a, u), s| match s {
        UpdateStatus::UpdateAvailable => (a + 1, u),
        UpdateStatus::Updating => (a, u + 1),
        _ => (a, u),
    })
}

/// "3 updates · 1 updating", "" when nothing is pending.
pub fn pending_label(available: usize, updating: usize) -> String {
    let mut parts = Vec::new();
    if available > 0 {
        parts.push(plural(available, "update"));
    }
    if updating > 0 {
        parts.push(format!("{updating} updating"));
    }
    parts.join(" · ")
}

pub fn status_label(s: UpdateStatus) -> &'static str {
    match s {
        UpdateStatus::UpToDate => "Up to date",
        UpdateStatus::UpdateAvailable => "Update available",
        UpdateStatus::Updating => "Updating…",
        UpdateStatus::Unknown => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UpdateStatus::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn quiet_hours_plain_range_across_midnight_and_empty() {
        assert_eq!(parse_clock("22:00"), Some(1320));
        assert_eq!(parse_clock("07:05"), Some(425));
        for bad in ["24:00", "7:05", "12:60", "", "12:00:00", "+1:00", "1a:00"] {
            assert_eq!(parse_clock(bad), None, "{bad}");
        }
        assert!(in_quiet_hours(540, 540, 1020));
        assert!(in_quiet_hours(1019, 540, 1020));
        assert!(!in_quiet_hours(1020, 540, 1020));
        assert!(!in_quiet_hours(100, 540, 1020));
        assert!(in_quiet_hours(1320, 1320, 480));
        assert!(in_quiet_hours(1439, 1320, 480));
        assert!(in_quiet_hours(0, 1320, 480));
        assert!(in_quiet_hours(479, 1320, 480));
        assert!(!in_quiet_hours(480, 1320, 480));
        assert!(!in_quiet_hours(720, 1320, 480));
        assert!(!in_quiet_hours(600, 600, 600));
    }

    #[test]
    fn disk_usage_known_sizes_summed_unknown_only_counted() {
        let r = size_by_launcher([
            ("steam", Some(10)),
            ("battlenet", None),
            ("steam", Some(5)),
            ("steam", None),
            ("ea", Some(20)),
        ]);
        let e = |l: &str, bytes, sized, no_size| LauncherSize {
            launcher: l.into(),
            bytes,
            sized,
            no_size,
        };
        assert_eq!(r, vec![e("ea", 20, 1, 0), e("steam", 15, 2, 1), e("battlenet", 0, 0, 1)]);
    }

    fn le(launcher: &str, id: &str, name: &str, build: Option<&str>) -> LibraryEntry {
        LibraryEntry {
            launcher: launcher.into(),
            id: id.into(),
            name: name.into(),
            status: UpToDate,
            build: build.map(Into::into),
        }
    }

    #[test]
    fn library_export_only_identity_fields_and_round_trips() {
        let text = library_json(&[le("steam", "730", "CS2", Some("1"))]);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&String> = v["games"][0].as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 5);
        assert!(!text.contains("size_bytes") && !text.contains("last_played") && !text.contains("\\\\"));
        assert!(text.starts_with("{\n \"format\""), "one-space indent like JSON.stringify(.., 1)");
        assert_eq!(parse_library(&text).unwrap(), vec![le("steam", "730", "CS2", Some("1"))]);
    }

    #[test]
    fn library_import_rejects_untrusted_text_with_a_reason() {
        for bad in [
            "",
            "nope",
            "[]",
            "{}",
            r#"{"format":"x","games":[]}"#,
            r#"{"format":"launchpilot-library","games":[{"id":"1"}]}"#,
            r#"{"format":"launchpilot-library","games":[{"launcher":"s","id":"1","name":"A","build":5}]}"#,
            r#"{"format":"launchpilot-library","games":[null]}"#,
        ] {
            assert!(parse_library(bad).is_err(), "{bad}");
        }
        assert!(parse_library(&" ".repeat(MAX_LIBRARY_CHARS + 1)).is_err());
        let long = format!(
            r#"{{"format":"launchpilot-library","games":[{{"launcher":"s","id":"1","name":"{}"}}]}}"#,
            "x".repeat(600)
        );
        assert!(parse_library(&long).unwrap_err().contains("too long"));
        let ok =
            parse_library(r#"{"format":"launchpilot-library","games":[{"launcher":"s","id":"1","name":"<img src=x>","status":"pwned"}]}"#)
                .unwrap();
        assert_eq!(
            ok,
            vec![LibraryEntry {
                launcher: "s".into(),
                id: "1".into(),
                name: "<img src=x>".into(),
                status: Unknown,
                build: None
            }]
        );
    }

    #[test]
    fn filter_announcement_empty_text_wins_then_count_then_cleared() {
        assert_eq!(filter_announcement(0, true, "No games match \"zz\"."), "No games match \"zz\".");
        assert_eq!(filter_announcement(1, true, ""), "1 game shown.");
        assert_eq!(filter_announcement(12, true, ""), "12 games shown.");
        assert_eq!(filter_announcement(40, false, ""), "Filter cleared, all games shown.");
    }

    #[test]
    fn library_compare_only_here_only_there_builds() {
        let here = [
            le("steam", "1", "B", Some("10")),
            le("steam", "2", "A", Some("5")),
            le("epic", "x", "C", None),
            le("gog", "g", "D", Some("1")),
        ];
        let there = [
            le("steam", "1", "B", Some("11")),
            le("steam", "3", "Z", None),
            le("epic", "x", "C", Some("9")),
            le("gog", "g", "D", Some("1")),
        ];
        let c = compare_libraries(&here, &there);
        assert_eq!(c.only_here.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["A"]);
        assert_eq!(c.only_there.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Z"]);
        let b: Vec<String> = c
            .builds
            .iter()
            .map(|(h, t)| format!("{}:{}>{}", h.name, h.build.as_deref().unwrap(), t.build.as_deref().unwrap()))
            .collect();
        assert_eq!(b, ["B:10>11"]);
    }

    #[test]
    fn play_time_whole_hours_about_zero_is_real() {
        assert_eq!(play_time_text(41045), "Played about 684 h");
        assert_eq!(play_time_text(90), "Played about 2 h");
        assert_eq!(play_time_text(59), "Played under 1 h");
        assert_eq!(play_time_text(0), "No play time recorded");
    }

    #[test]
    fn leftovers_grouped_per_launcher_fixed_kind_order_unknown_last() {
        use crate::leftovers::Leftover;
        let l = |kind: &'static str, path: &str, launcher: &'static str| Leftover {
            kind,
            launcher,
            path_display: path.into(),
            size_bytes: None,
        };
        let list = [
            l("stuck_download", "D:\\b", "steam"),
            l("weird", "X", "steam"),
            l("orphan_folder", "D:\\z", "steam"),
            l("orphan_folder", "C:\\a", "steam"),
            l("orphan_folder", "E", "other"),
        ];
        let groups = group_leftovers(&list);
        let order: Vec<String> = groups.iter().map(|g| format!("{}/{}", g.launcher, g.kind)).collect();
        assert_eq!(
            order,
            ["steam/orphan_folder", "steam/stuck_download", "steam/weird", "other/orphan_folder"]
        );
        assert_eq!(
            groups[0].items.iter().map(|i| i.path_display.as_str()).collect::<Vec<_>>(),
            ["C:\\a", "D:\\z"]
        );
        assert!(group_leftovers(&[]).is_empty());
    }

    fn entry() -> IgnoredEntry {
        IgnoredEntry {
            label: "A (Steam)".into(),
            build: Some("1".into()),
        }
    }

    #[test]
    fn ignore_kept_while_same_update_pending_or_unknown() {
        assert_eq!(ignore_verdict(&entry(), Some((UpdateAvailable, Some("1"))), 0), IgnoreVerdict::Keep);
        assert_eq!(ignore_verdict(&entry(), Some((Unknown, Some("1"))), 0), IgnoreVerdict::Keep);
        let no_build = IgnoredEntry {
            label: "x".into(),
            build: None,
        };
        assert_eq!(
            ignore_verdict(&no_build, Some((UpdateAvailable, Some("9"))), 0),
            IgnoreVerdict::Keep
        );
    }

    #[test]
    fn ignore_ends_on_up_to_date_updating_new_build() {
        assert_eq!(ignore_verdict(&entry(), Some((UpToDate, Some("1"))), 0), IgnoreVerdict::Drop);
        assert_eq!(ignore_verdict(&entry(), Some((Updating, Some("1"))), 0), IgnoreVerdict::Drop);
        assert_eq!(
            ignore_verdict(&entry(), Some((UpdateAvailable, Some("2"))), 0),
            IgnoreVerdict::DropNewBuild
        );
    }

    #[test]
    fn ignore_missing_game_must_be_missing_twice() {
        assert_eq!(ignore_verdict(&entry(), None, 0), IgnoreVerdict::Missing);
        assert_eq!(ignore_verdict(&entry(), None, 1), IgnoreVerdict::Drop);
    }

    fn pg(status: UpdateStatus) -> [PendingGame<'static>; 1] {
        [PendingGame {
            key: "s:1",
            name: "A",
            status,
        }]
    }

    #[test]
    fn baseline_first_read_seeds_only_real_transition_notifies_once() {
        let (first, fresh) = diff_pending(None, &pg(UpdateAvailable), |_| false);
        assert!(fresh.is_empty());
        assert!(first.contains("s:1"));
        assert!(diff_pending(Some(&first), &pg(UpdateAvailable), |_| false).1.is_empty());
        assert_eq!(diff_pending(Some(&BTreeSet::new()), &pg(UpdateAvailable), |_| false).1, ["A"]);
        assert!(diff_pending(Some(&BTreeSet::new()), &pg(UpdateAvailable), |_| true).1.is_empty());
    }

    #[test]
    fn baseline_unknown_keeps_previous_state() {
        let prev: BTreeSet<String> = ["s:1".to_string()].into();
        let (blip, _) = diff_pending(Some(&prev), &pg(Unknown), |_| false);
        assert!(blip.contains("s:1"));
        assert!(diff_pending(Some(&blip), &pg(UpdateAvailable), |_| false).1.is_empty());
    }

    #[test]
    fn baseline_ignore_ending_on_new_build_notifies_once_key_leaves() {
        let mut prev: BTreeSet<String> = ["s:1".to_string()].into();
        prev.remove("s:1");
        assert_eq!(diff_pending(Some(&prev), &pg(UpdateAvailable), |_| false).1, ["A"]);
    }

    fn snap(v: &[(&str, &str, UpdateStatus)]) -> Snapshot {
        v.iter()
            .map(|(k, n, st)| {
                (
                    k.to_string(),
                    SnapEntry {
                        name: n.to_string(),
                        status: *st,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn changes_new_update_finished_new_game_unknown_and_failed_ignored() {
        let prev = snap(&[
            ("s:1", "A", UpToDate),
            ("s:2", "B", UpdateAvailable),
            ("s:3", "C", Unknown),
            ("s:5", "E", Updating),
            ("g:1", "G", UpToDate),
        ]);
        let next = snap(&[
            ("s:1", "A", UpdateAvailable),
            ("s:2", "B", UpToDate),
            ("s:3", "C", UpdateAvailable),
            ("s:4", "D", UpToDate),
            ("s:5", "E", UpdateAvailable),
            ("g:1", "G", UpdateAvailable),
            ("g:2", "H", UpToDate),
        ]);
        let c = diff_snapshots(&prev, &next, |l| l == "s", |_| false);
        assert_eq!(
            c,
            Changes {
                new_updates: s(&["A"]),
                finished: s(&["B"]),
                new_games: s(&["D"])
            }
        );
        assert_eq!(changes_text(&c), "1 new update (A) · 1 update finished (B) · 1 new game (D)");
        assert!(diff_snapshots(&prev, &next, |l| l == "s", |k| k == "s:1").new_updates.is_empty());
        assert_eq!(changes_text(&Changes::default()), "");
        let many = Changes {
            new_updates: s(&["a", "b", "c", "d", "e"]),
            ..Default::default()
        };
        assert_eq!(changes_text(&many), "5 new updates (a, b, c and 2 more)");
    }

    #[test]
    fn lane_order_urgency_then_user_then_backend() {
        let ids = s(&["steam", "epic", "gog", "ea"]);
        let rank = |id: &str| match id {
            "gog" => 0,
            "ea" => 1,
            _ => 2,
        };
        assert_eq!(order_lanes(&ids, rank, &[], true), s(&["gog", "ea", "steam", "epic"]));
        assert_eq!(
            order_lanes(&ids, rank, &s(&["epic", "steam"]), true),
            s(&["gog", "ea", "epic", "steam"])
        );
        assert_eq!(
            order_lanes(&ids, rank, &s(&["epic", "steam"]), false),
            s(&["epic", "steam", "gog", "ea"])
        );
    }

    #[test]
    fn move_lane_swaps_and_stops_at_ends() {
        assert_eq!(move_lane(&s(&["a", "b", "c"]), "b", -1), s(&["b", "a", "c"]));
        assert_eq!(move_lane(&s(&["a", "b", "c"]), "c", 1), s(&["a", "b", "c"]));
        assert_eq!(move_lane(&s(&["a", "b", "c"]), "x", 1), s(&["a", "b", "c"]));
    }

    #[test]
    fn failed_check_keeps_last_good_baseline_r4_m3() {
        let p1 = StoredSnapshot {
            at: 1,
            ok: s(&["steam", "gog"]),
            games: snap(&[("steam:a", "A", UpToDate), ("gog:g", "A", UpToDate)]),
        };
        let p2 = keep_failed_lanes(
            Some(&p1),
            StoredSnapshot {
                at: 2,
                ok: s(&["gog"]),
                games: snap(&[("gog:g", "A", UpToDate)]),
            },
        );
        let mut ok = p2.ok.clone();
        ok.sort();
        assert_eq!(ok, s(&["gog", "steam"]));
        assert_eq!(p2.at, 2);
        assert_eq!(p2.games["steam:a"].status, UpToDate);
        let p3 = StoredSnapshot {
            at: 3,
            ok: s(&["steam", "gog"]),
            games: snap(&[("steam:a", "A", UpdateAvailable), ("gog:g", "A", UpToDate)]),
        };
        let c = diff_snapshots(
            &p2.games,
            &p3.games,
            |l| p2.ok.iter().any(|x| x == l) && p3.ok.iter().any(|x| x == l),
            |_| false,
        );
        assert_eq!(c.new_updates, s(&["A"]));
        assert!(keep_failed_lanes(
            Some(&p2),
            StoredSnapshot {
                at: 4,
                ok: s(&["steam", "gog"]),
                games: Snapshot::new()
            }
        )
        .games
        .is_empty());
        assert_eq!(keep_failed_lanes(None, p3.clone()), p3);
    }

    #[test]
    fn size_formatting_bumps_the_unit_instead_of_1024() {
        assert_eq!(format_size(None), "—");
        assert_eq!(format_size(Some(0)), "0 B");
        assert_eq!(format_size(Some(1536)), "2 KB");
        assert_eq!(format_size(Some(2560)), "3 KB");
        assert_eq!(format_size(Some(1024 * 1024 * 1024 * 5 / 4)), "1.3 GB");
        assert_eq!(format_size(Some(28_207_251_456)), "26.3 GB");
        assert_eq!(format_size(Some(1024 * 1024 * 1024 - 1)), "1.0 GB");
        assert_eq!(pending_label(2, 1), "2 updates · 1 updating");
        assert_eq!(pending_label(0, 0), "");
    }

    #[test]
    fn list_keys_are_scoped_and_letters_can_be_switched_off() {
        assert!(list_key_applies(true, true, false, true) && list_key_applies(true, false, true, true));
        assert!(!list_key_applies(true, false, false, true), "focus on a toolbar control");
        assert!(list_key_applies(false, true, false, true) && !list_key_applies(false, false, true, true));
        assert!(!list_key_applies(true, true, false, false) && !list_key_applies(true, false, true, false));
        assert!(list_key_applies(false, true, false, false), "the arrows stay");
    }

    #[test]
    fn a_repeated_library_entry_counts_once_and_the_last_one_wins() {
        let e = |name: &str| LibraryEntry {
            launcher: "steam".into(),
            id: "1".into(),
            name: name.into(),
            status: UpdateStatus::Unknown,
            build: None,
        };
        let d = compare_libraries(&[], &[e("old"), e("new")]);
        assert_eq!(d.only_there.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["new"]);
    }

    fn history_names(h: &[HistoryEntry]) -> Vec<(u64, ChangeKind, &str)> {
        h.iter().map(|e| (e.at, e.kind, e.name.as_str())).collect()
    }

    #[test]
    fn history_is_newest_first_and_capped() {
        let v = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut h = Vec::new();
        let c = Changes {
            new_updates: v(&["A"]),
            new_games: v(&["B"]),
            ..Default::default()
        };
        add_to_history(&mut h, &c, 10);
        add_to_history(
            &mut h,
            &Changes {
                finished: v(&["A"]),
                ..Default::default()
            },
            20,
        );
        assert_eq!(
            history_names(&h),
            [
                (20, ChangeKind::Finished, "A"),
                (10, ChangeKind::NewUpdates, "A"),
                (10, ChangeKind::NewGames, "B")
            ]
        );
        let many = (0..MAX_HISTORY + 5).map(|i| format!("G{i}")).collect();
        add_to_history(
            &mut h,
            &Changes {
                new_games: many,
                ..Default::default()
            },
            30,
        );
        assert_eq!((h.len(), h[0].name.as_str()), (MAX_HISTORY, "G0"));
    }

    #[test]
    fn a_hidden_launcher_leaves_the_stored_check_so_showing_it_again_reports_nothing() {
        let g = |status| SnapEntry { name: "A".into(), status };
        let snap = |at, games: &[(&str, UpdateStatus)]| StoredSnapshot {
            at,
            ok: games.iter().map(|(k, _)| launcher_of(k).to_string()).collect(),
            games: games.iter().map(|(k, s)| (k.to_string(), g(*s))).collect(),
        };
        let prev = snap(1, &[("steam:1", UpdateStatus::UpToDate), ("gog:1", UpdateStatus::UpToDate)]);
        let p = without_launchers(&prev, |l| l == "gog");
        assert_eq!(p, snap(1, &[("steam:1", UpdateStatus::UpToDate)]));
        // Hidden during one check, back in the next one with an update waiting.
        let kept = keep_failed_lanes(Some(&p), snap(2, &[("steam:1", UpdateStatus::UpToDate)]));
        let next = snap(3, &[("steam:1", UpdateStatus::UpToDate), ("gog:1", UpdateStatus::UpdateAvailable)]);
        let c = diff_snapshots(&kept.games, &next.games, |l| kept.ok.iter().any(|x| x == l), |_| false);
        assert_eq!(changes_text(&c), "");
    }

    #[test]
    fn a_reopened_update_all_keeps_what_was_unticked() {
        let v = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let set = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let ab = v(&["a", "b"]);
        assert_eq!(initial_choice(&ab, None), set(&["a", "b"]));
        // Nothing was unticked: a new game is ticked too.
        assert_eq!(
            initial_choice(&v(&["a", "b", "c"]), Some((&ab, &set(&["a", "b"])))),
            set(&["a", "b", "c"])
        );
        // A hand-picked choice never grows, and a game that is gone leaves it.
        assert_eq!(initial_choice(&v(&["a", "b", "c"]), Some((&ab, &set(&["a"])))), set(&["a"]));
        assert_eq!(initial_choice(&v(&["b", "c"]), Some((&ab, &set(&["a"])))), set(&[]));
    }

    #[test]
    fn overview_counts_sum_only_reported_sizes() {
        use UpdateStatus::*;
        let g = |status, update_bytes_total, update_bytes_done| crate::providers::Game {
            status,
            update_bytes_total,
            update_bytes_done,
            ..Default::default()
        };
        let games = [
            g(UpdateAvailable, Some(1000), None),
            g(UpdateAvailable, None, None),
            g(Updating, Some(500), Some(200)),
            g(Updating, Some(100), Some(400)),
            g(Updating, Some(700), None),
            g(UpToDate, Some(999), None),
            g(Unknown, None, None),
        ];
        let c = OverviewCounts {
            available: 2,
            updating: 3,
            up_to_date: 1,
            unknown: 1,
            available_bytes: 1000,
            available_known: 1,
            updating_bytes: 300,
            updating_known: 2,
        };
        assert_eq!(overview_counts(&games), c);
        assert_eq!(overview_counts([]), OverviewCounts::default());
    }

    #[test]
    fn up_and_down_keep_the_column_in_a_grid_of_tiles() {
        // header, three tiles, two tiles, header
        let s = [(0., 0.), (0., 40.), (300., 40.), (600., 40.), (0., 200.), (300., 200.), (0., 360.)];
        for (i, down, want) in [
            (0, true, 1),
            (2, true, 5),
            (3, true, 5), // shorter row: its nearest tile
            (4, true, 6),
            (5, false, 2),
            (6, false, 4),
            (0, false, 0),
            (6, true, 6),
        ] {
            assert_eq!(row_step(&s, i, down), want, "{i} {down}");
        }
    }
}
