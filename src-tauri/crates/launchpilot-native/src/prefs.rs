//! What the web UI kept in localStorage (`lp.*` keys), persisted to
//! `%APPDATA%\LaunchPilot\ui.json` (preview: native-ui.json). A missing or
//! corrupt file means defaults, like localStorage being empty. The real app
//! takes the web UI's values over once (web_prefs.rs).

use launchpilot_core::logic::{parse_clock, HistoryEntry, IgnoredEntry, StoredSnapshot, MAX_HISTORY};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
    #[default]
    Name,
    Status,
    LastUpdated,
    LastPlayed,
    PlayTime,
    Size,
}

impl SortMode {
    pub const ALL: [(SortMode, &'static str); 6] = [
        (SortMode::Name, "Name"),
        (SortMode::Status, "Status"),
        (SortMode::LastUpdated, "Recently updated (Steam)"),
        (SortMode::LastPlayed, "Last played"),
        (SortMode::PlayTime, "Most played (Steam)"),
        (SortMode::Size, "Size"),
    ];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(m, _)| *m == self).map_or("Name", |(_, l)| l)
    }
}

/// How the game list is laid out.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
    Tiles,
}

impl Density {
    pub const ALL: [(Density, &'static str); 3] = [
        (Density::Comfortable, "Comfortable rows"),
        (Density::Compact, "Compact rows"),
        (Density::Tiles, "Tiles"),
    ];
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
    pub density: Density,
    /// Read from files older than `density`, never written.
    #[serde(skip_serializing)]
    pub compact: bool,
    pub sort: SortMode,
    pub urgent_first: bool,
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
            density: Density::Comfortable,
            compact: false,
            sort: SortMode::Name,
            urgent_first: true,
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
        if std::mem::take(&mut self.compact) && self.density == Density::Comfortable {
            self.density = Density::Compact;
        }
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

fn path() -> Option<std::path::PathBuf> {
    Some(launchpilot_core::data_dir()?.join(crate::shell::PREFS_FILE))
}

pub fn load() -> Prefs {
    let mut p = path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Prefs>(&s).ok())
        .unwrap_or_default();
    if crate::shell::REAL_APP && !p.web_imported {
        crate::web_prefs::import(&mut p);
    }
    p.sanitized()
}

pub fn save(p: &Prefs) -> Result<(), String> {
    launchpilot_core::shell::write_json_atomic(&path().ok_or(launchpilot_core::shell::NO_APPDATA)?, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbage_and_out_of_range_values_fall_back_to_safe_defaults() {
        assert!(serde_json::from_str::<Prefs>("nope").is_err());
        let p: Prefs = serde_json::from_str(r#"{"text_pct": 900, "refresh_minutes": 7, "theme": "dark"}"#).unwrap();
        let p = p.sanitized();
        assert_eq!((p.text_pct, p.refresh_minutes, p.theme), (200, 30, Theme::Dark));
        let q: Prefs = serde_json::from_str(r#"{"quiet_on": true, "quiet_from": "25:00", "quiet_to": "07:00"}"#).unwrap();
        let q = q.sanitized();
        assert_eq!((q.quiet_on, q.quiet_from.as_str(), q.quiet_to.as_str()), (false, "22:00", "08:00"));
        let old: Prefs = serde_json::from_str(r#"{"compact": true}"#).unwrap();
        assert_eq!(old.sanitized().density, Density::Compact);
        let round: Prefs = serde_json::from_str(&serde_json::to_string(&Prefs::default()).unwrap()).unwrap();
        assert_eq!(round, Prefs::default());
    }
}
