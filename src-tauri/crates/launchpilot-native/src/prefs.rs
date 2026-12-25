//! What the web UI kept in localStorage (`lp.*` keys), persisted to
//! `%APPDATA%\LaunchPilot\ui.json` (preview: native-ui.json). A missing file
//! means defaults, like localStorage being empty; of a damaged one everything
//! readable is kept. The real app takes the web UI's values over once
//! (web_prefs.rs).

use launchpilot_core::logic::{parse_clock, HistoryEntry, IgnoredEntry, StoredSnapshot, MAX_HISTORY};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortMode {
    Name,
    #[default]
    Status,
    LastUpdated,
    LastPlayed,
    PlayTime,
    Size,
}

impl SortMode {
    pub const ALL: [(SortMode, &'static str); 6] = [
        (SortMode::Status, "Status, then last played"),
        (SortMode::Name, "Name"),
        (SortMode::LastUpdated, "Recently updated (Steam)"),
        (SortMode::LastPlayed, "Last played"),
        (SortMode::PlayTime, "Most played (Steam)"),
        (SortMode::Size, "Size"),
    ];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(m, _)| *m == self).map_or("Name", |(_, l)| l)
    }
}

/// How the games are laid out.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum GameLayout {
    #[default]
    Covers,
    List,
}

impl GameLayout {
    pub const ALL: [(GameLayout, &'static str); 2] = [(GameLayout::Covers, "Covers"), (GameLayout::List, "List")];
}

/// Same choices as the web UI (`REFRESH_CHOICES`, `ZOOM_STEPS`).
pub const REFRESH_CHOICES: [u32; 4] = [0, 15, 30, 60];
pub const TEXT_STEPS: [u32; 6] = [100, 110, 125, 150, 175, 200];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    pub theme: Theme,
    pub refresh_minutes: u32,
    /// Text size in percent, 100..=200.
    pub text_pct: u32,
    pub layout: GameLayout,
    pub sort: SortMode,
    /// Of the launchers in the sidebar.
    pub lane_order: Vec<String>,
    /// Launchers the user hid: not checked, listed or counted.
    pub hidden: BTreeSet<String>,
    /// key `launcher:gameId`.
    pub ignored: BTreeMap<String, IgnoredEntry>,
    pub last_seen: Option<StoredSnapshot>,
    /// What changed between checks, newest first.
    pub history: Vec<HistoryEntry>,
    /// Quiet hours: toasts are held from `quiet_from` until `quiet_to` ("HH:MM").
    pub quiet_on: bool,
    pub quiet_from: String,
    pub quiet_to: String,
    /// J and K move in the list; off leaves only the arrow keys.
    pub single_keys: bool,
    /// The introduction was closed once.
    pub intro_seen: bool,
    /// The web app's choices were taken over (web_prefs.rs).
    pub web_imported: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: Theme::System,
            refresh_minutes: 30,
            text_pct: 100,
            layout: GameLayout::Covers,
            sort: SortMode::Status,
            lane_order: Vec::new(),
            hidden: BTreeSet::new(),
            ignored: BTreeMap::new(),
            last_seen: None,
            history: Vec::new(),
            quiet_on: false,
            quiet_from: "22:00".into(),
            quiet_to: "08:00".into(),
            single_keys: true,
            intro_seen: false,
            web_imported: false,
        }
    }
}

impl Prefs {
    /// Out-of-range values from a hand-edited file are clamped, not trusted.
    pub fn sanitized(mut self) -> Self {
        self.text_pct = self.text_pct.clamp(100, 200);
        self.history.truncate(MAX_HISTORY);
        if !REFRESH_CHOICES.contains(&self.refresh_minutes) {
            self.refresh_minutes = 30;
        }
        // An unreadable time turns quiet hours off, as in the web app.
        if parse_clock(&self.quiet_from).is_none() || parse_clock(&self.quiet_to).is_none() {
            let d = Prefs::default();
            (self.quiet_on, self.quiet_from, self.quiet_to) = (d.quiet_on, d.quiet_from, d.quiet_to);
        }
        self
    }
}

fn path() -> Option<PathBuf> {
    Some(launchpilot_core::data_dir()?.join(crate::shell::PREFS_FILE))
}

/// The file could be neither read nor copied, so `save` must not replace it.
static LEAVE_FILE: AtomicBool = AtomicBool::new(false);

/// The preferences, and whether all of `text` was readable. A value this version
/// does not know (damage, a newer LaunchPilot) must not reset the others.
fn parse(text: &str) -> (Prefs, bool) {
    if let Ok(p) = serde_json::from_str(text) {
        return (p, true);
    }
    let fits = |key: &str, value: Value| {
        let alone: Map<_, _> = [(key.to_string(), value)].into_iter().collect();
        serde_json::from_value::<Prefs>(alone.into()).is_ok()
    };
    let mut all: Map<String, Value> = serde_json::from_str(text).unwrap_or_default();
    all.retain(|key, value| {
        if fits(key, value.clone()) {
            return true;
        }
        // One bad entry of a list does not cost the others either.
        match value {
            Value::Array(list) => list.retain(|v| fits(key, vec![v.clone()].into())),
            Value::Object(map) => map.retain(|k, v| fits(key, serde_json::json!({ k: v }))),
            _ => {}
        }
        fits(key, value.clone())
    });
    // A file was there, so the takeover is long done: again it would bring back old choices.
    all.entry("web_imported").or_insert(true.into());
    (serde_json::from_value(all.into()).unwrap_or_default(), false)
}

/// Also says whether the file may be replaced: yes if nothing would be lost.
fn load_from(path: &Path, log: impl Fn(String)) -> (Prefs, bool) {
    let mut tries = 0;
    let bytes = loop {
        tries += 1;
        match std::fs::read(path) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Prefs::default(), true),
            // A virus scanner may hold it for a moment.
            Err(_) if tries < 5 => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(e) => {
                log(format!(
                    "the preferences could not be read and are not saved until the next start: {e}"
                ));
                let p = Prefs {
                    intro_seen: true,
                    web_imported: true,
                    ..Default::default()
                };
                return (p, false);
            }
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let (p, whole) = parse(&text);
    if whole && matches!(text, std::borrow::Cow::Borrowed(_)) {
        return (p, true);
    }
    let copy = path.with_extension("json.bad");
    let copied = std::fs::copy(path, &copy);
    log(match &copied {
        Ok(_) => format!("a part of the preferences was not readable; the file as it was: {}", copy.display()),
        Err(e) => format!("a part of the preferences was not readable, and the file could not be copied: {e}"),
    });
    (p, copied.is_ok())
}

pub fn load() -> Prefs {
    let log = |line| launchpilot_core::log_crash(&format!("native: {line}"));
    let (mut p, may_replace) = path().map_or_else(|| (Prefs::default(), true), |path| load_from(&path, log));
    LEAVE_FILE.store(!may_replace, Ordering::Relaxed);
    if crate::shell::REAL_APP && !p.web_imported {
        crate::web_prefs::import(&mut p);
    }
    p.sanitized()
}

pub fn save(p: &Prefs) -> Result<(), String> {
    if LEAVE_FILE.load(Ordering::Relaxed) {
        return Err("the file with them could not be read at the start, so it is left as it is. Start LaunchPilot again.".into());
    }
    launchpilot_core::shell::write_json_atomic(&path().ok_or(launchpilot_core::shell::NO_APPDATA)?, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use launchpilot_core::logic::ChangeKind;

    /// `text` as a file: what is loaded, whether it may be replaced, and the copy.
    fn load_text(name: &str, text: &[u8]) -> (Prefs, bool, Option<Vec<u8>>) {
        let dir = std::env::temp_dir().join(format!("lp-prefs-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ui.json");
        std::fs::write(&file, text).unwrap();
        let (p, may_replace) = load_from(&file, |_| {});
        assert_eq!(std::fs::read(&file).unwrap(), text, "loading changes nothing");
        let copy = std::fs::read(dir.join("ui.json.bad")).ok();
        std::fs::remove_dir_all(&dir).unwrap();
        (p, may_replace, copy)
    }

    #[test]
    fn a_damaged_recent_changes_entry_costs_only_itself() {
        let text = br#"{"theme":"dark","hidden":["gog"],"ignored":{"steam:1":{"label":"A","build":"5"},"steam:2":7},
            "history":[{"at":1,"kind":"finished","name":"A"},{"at":2,"kind":"finished"},{"at":3,"kind":"sold","name":"B"}],
            "last_seen":{"at":"x"},"intro_seen":true,"web_imported":true}"#;
        let (p, may_replace, copy) = load_text("history", text);
        assert_eq!((p.theme, p.intro_seen, p.web_imported), (Theme::Dark, true, true));
        assert!(p.hidden.contains("gog") && p.last_seen.is_none());
        assert_eq!(p.ignored.keys().collect::<Vec<_>>(), ["steam:1"]);
        let history: Vec<_> = p.history.iter().map(|h| (h.at, h.kind, h.name.as_str())).collect();
        assert_eq!(history, [(1, ChangeKind::Finished, "A")]);
        assert!(may_replace);
        assert_eq!(copy.as_deref(), Some(&text[..]));
    }

    #[test]
    fn a_value_of_a_newer_version_costs_only_itself() {
        for (field, value) in [("theme", "sepia"), ("sort", "price"), ("layout", "shelf")] {
            let text = format!(r#"{{"{field}":"{value}","text_pct":150,"web_imported":false}}"#);
            let (p, _, copy) = load_text(field, text.as_bytes());
            let expected = Prefs {
                text_pct: 150,
                ..Default::default()
            };
            assert_eq!(p, expected);
            assert!(copy.is_some());
        }
    }

    #[test]
    fn a_truncated_file_is_copied_and_old_web_choices_do_not_come_back() {
        let whole = serde_json::to_vec_pretty(&Prefs::default()).unwrap();
        for text in [&whole[..whole.len() / 2], b"", b"\0\0\0\0"] {
            let (p, may_replace, copy) = load_text("cut", text);
            let expected = Prefs {
                web_imported: true,
                ..Default::default()
            };
            assert_eq!(p, expected);
            assert!(may_replace);
            assert_eq!(copy.as_deref(), Some(text));
        }
        // A good file needs no copy; a bad character costs no field.
        assert_eq!(load_text("good", &whole), (Prefs::default(), true, None));
        let (p, _, copy) = load_text("utf8", b"{\"theme\":\"dark\",\"lane_order\":[\"\xff\"]}");
        assert!(p.theme == Theme::Dark && copy.is_some());
    }

    #[test]
    fn a_file_that_cannot_be_read_or_copied_is_never_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("lp-prefs-locked-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ui.json.bad")).unwrap(); // a folder: the copy fails
        let file = dir.join("ui.json");
        assert_eq!(load_from(&file, |_| {}), (Prefs::default(), true), "no file yet");
        std::fs::write(&file, "{").unwrap();
        assert!(!load_from(&file, |_| {}).1);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let (p, may_replace) = load_from(&file, |_| {});
        assert!(!may_replace && p.web_imported && p.intro_seen);
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn garbage_and_out_of_range_values_fall_back_to_safe_defaults() {
        assert!(serde_json::from_str::<Prefs>("nope").is_err());
        let p: Prefs = serde_json::from_str(r#"{"text_pct": 900, "refresh_minutes": 7, "theme": "dark"}"#).unwrap();
        let p = p.sanitized();
        assert_eq!((p.text_pct, p.refresh_minutes, p.theme), (200, 30, Theme::Dark));
        let q: Prefs = serde_json::from_str(r#"{"quiet_on": true, "quiet_from": "25:00", "quiet_to": "07:00"}"#).unwrap();
        let q = q.sanitized();
        assert_eq!((q.quiet_on, q.quiet_from.as_str(), q.quiet_to.as_str()), (false, "22:00", "08:00"));
        let round: Prefs = serde_json::from_str(&serde_json::to_string(&Prefs::default()).unwrap()).unwrap();
        assert_eq!(round, Prefs::default());
    }
}
