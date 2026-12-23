//! The egui window: per-launcher lanes, rows, refresh, settings, keyboard.
//! Behaviour follows src/main.ts v0.9.6; differences are marked `PORT:`.

use crate::prefs::{self, Prefs, SortMode, Theme, REFRESH_CHOICES, TEXT_STEPS};
use crate::refresh::{now_ms, Lane, LastGood, Refresher, PROVIDER_TIMEOUT};
use crate::shell::{Shell, ShellEvent, ShellParts};
use crate::view::{self, StatusFilter};
use eframe::egui::{self, Color32, Id, Key, Modifiers, RichText};
use launchpilot_core::commands::{self as core, ProviderResult};
use launchpilot_core::logic::{
    self, changes_text, count_pending, diff_pending, diff_snapshots, ignore_verdict, keep_failed_lanes, order_lanes, pending_label, plural,
    status_label, IgnoreVerdict, IgnoredEntry, PendingGame, SnapEntry, Snapshot, StoredSnapshot,
};
use launchpilot_core::providers::{Game, UpdateStatus};
use launchpilot_core::shell::{toast_body, tooltip, Settings};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod dialogs;
use dialogs::{Dialog, Loaded};

/// Same as `ACTION_TIMEOUT_MS` in main.ts.
const ACTION_TIMEOUT: Duration = Duration::from_secs(30);
/// Speak a changed filter once typing pauses (main.ts `sayFilter`).
const FILTER_SAY_DELAY: Duration = Duration::from_millis(500);
/// Secondary text per theme. egui's default (text colour at 60 % alpha) is
/// under 3:1; these are at least 4.5:1 on the panel (WCAG 1.4.3, tested below).
const WEAK_TEXT: [(egui::Theme, Color32); 2] = [
    (egui::Theme::Dark, Color32::from_gray(165)),
    (egui::Theme::Light, Color32::from_gray(85)),
];

pub type Fetch = Arc<dyn Fn(&str) -> Option<ProviderResult> + Send + Sync>;
pub type Action = Arc<dyn Fn(&str, &str, bool) -> Result<(), String> + Send + Sync>;

/// How the app gets its data and starts actions. Tests and `--demo` swap in
/// fakes, so nothing real is ever started from a test.
pub struct Backend {
    pub ids: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub fetch: Fetch,
    /// (launcher, game id, is_update) -> Ok / user-showable error.
    pub action: Action,
    /// False for tests and `--demo`: never overwrite the user's native-ui.json.
    pub persist: bool,
}

impl Backend {
    pub fn real() -> Self {
        Backend {
            ids: Arc::new(|| core::launcher_ids().into_iter().map(String::from).collect()),
            fetch: Arc::new(core::provider_data),
            action: Arc::new(|l, g, update| {
                if update {
                    core::trigger_update(l, g)
                } else {
                    core::launch_game(l, g)
                }
            }),
            persist: true,
        }
    }
}

/// What the window's owner (main.rs) should do next; see `take_window_request`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowRequest {
    Show,
    Hide,
    Quit,
}

/// What the user can see of the main window right now.
#[derive(Clone, Copy, Default, Debug)]
struct WindowState {
    /// Exists and is not hidden to the tray (it may be minimised).
    shown: bool,
    minimized: bool,
    focused: bool,
}

struct RowMsg {
    text: String,
    is_error: bool,
    until: Instant,
}

struct ActionDone {
    key: String,
    text: String,
    is_error: bool,
    refresh_later: bool,
}

#[derive(Default)]
pub struct Metrics {
    pub start: Option<Instant>,
    pub first_frame_ms: Option<u128>,
    pub first_pass_ms: Option<u128>,
    pub frames: u64,
    pub ui_time: Duration,
    pub rows_last_frame: usize,
}

pub struct App {
    backend: Backend,
    refresher: Refresher,
    pub prefs: Prefs,
    ids: Vec<String>,
    lanes: BTreeMap<String, Lane>,
    open_state: HashMap<String, bool>,
    query: String,
    filter: StatusFilter,
    settings_open: bool,
    /// Polite live region text (refresh results, failures, actions).
    status_line: String,
    changes_line: String,
    last_checked: Option<u64>,
    last_pass_started: Option<Instant>,
    first_pass_done: bool,
    ignored_missing: HashMap<String, u32>,
    known_pending: HashMap<String, BTreeSet<String>>,
    last_snapshot: Option<StoredSnapshot>,
    snapshot_from_earlier_session: bool,
    shell: Box<dyn Shell>,
    shell_rx: Receiver<ShellEvent>,
    /// The tray/notify opt-ins.
    settings: Settings,
    /// Read when Settings opens; the registry is the source of truth.
    autostart: bool,
    /// Why the last background setting could not be changed.
    shell_error: String,
    /// Text of the two quiet-hours fields while being edited; prefs change only
    /// once it is a valid time.
    quiet_edit: [String; 2],
    window: WindowState,
    window_request: Option<WindowRequest>,
    quitting: bool,
    /// Names found during quiet hours, toasted at the first check after they end.
    held_toasts: Vec<String>,
    /// Pending count the tray tooltip shows.
    tray_count: Option<usize>,
    row_msgs: HashMap<String, RowMsg>,
    busy_actions: BTreeSet<String>,
    action_tx: Sender<ActionDone>,
    action_rx: Receiver<ActionDone>,
    refresh_at: Option<Instant>,
    user_started: bool,
    /// The queued trailing pass was asked for by the user.
    queued_by_user: bool,
    pending_before: usize,
    /// Focus stops of the last frame (lane headers and rows), in screen order.
    stops: Vec<Id>,
    /// Every focusable widget in the list -> index of its lane header or row in
    /// `stops`: j/k work from there (or with nothing focused), nowhere else.
    list_ids: HashMap<Id, usize>,
    /// Matching rows and empty-state sentence of the last frame.
    filter_result: (usize, String),
    /// When to speak the filter result (typing has paused).
    say_filter_at: Option<Instant>,
    focus_search: bool,
    dialog: Option<Dialog>,
    /// Move focus into the Tools window that just opened.
    dialog_focus: bool,
    /// The Tools button, which gets focus back when a Tools window closes.
    tools_id: Option<Id>,
    load_tx: Sender<Loaded>,
    load_rx: Receiver<Loaded>,
    pub metrics: Metrics,
    /// `--exit-after-ms`: quit then, like Quit in the tray menu.
    pub exit_at: Option<Instant>,
    /// Called from worker threads when there is something for `tick`.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl App {
    pub fn new(backend: Backend, prefs: Prefs, shell: ShellParts, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let refresher = Refresher::new(backend.fetch.clone(), PROVIDER_TIMEOUT, wake.clone());
        let quiet_edit = [prefs.quiet_from.clone(), prefs.quiet_to.clone()];
        let (action_tx, action_rx) = channel();
        let (load_tx, load_rx) = channel();
        let mut app = App {
            backend,
            refresher,
            prefs,
            ids: Vec::new(),
            lanes: BTreeMap::new(),
            open_state: HashMap::new(),
            query: String::new(),
            filter: StatusFilter::All,
            settings_open: false,
            status_line: String::new(),
            changes_line: String::new(),
            last_checked: None,
            last_pass_started: None,
            first_pass_done: false,
            ignored_missing: HashMap::new(),
            known_pending: HashMap::new(),
            last_snapshot: None,
            snapshot_from_earlier_session: false,
            shell: shell.shell,
            shell_rx: shell.events,
            settings: shell.settings,
            autostart: false,
            shell_error: String::new(),
            quiet_edit,
            window: WindowState::default(),
            window_request: None,
            quitting: false,
            held_toasts: Vec::new(),
            tray_count: None,
            row_msgs: HashMap::new(),
            busy_actions: BTreeSet::new(),
            action_tx,
            action_rx,
            refresh_at: None,
            user_started: false,
            queued_by_user: false,
            pending_before: 0,
            stops: Vec::new(),
            list_ids: HashMap::new(),
            filter_result: (0, String::new()),
            say_filter_at: None,
            focus_search: false,
            dialog: None,
            dialog_focus: false,
            tools_id: None,
            load_tx,
            load_rx,
            metrics: Metrics {
                start: Some(Instant::now()),
                ..Default::default()
            },
            exit_at: None,
            wake,
        };
        if app.settings.tray {
            if let Err(e) = app.shell.show_tray(true, &tooltip(None)) {
                launchpilot_core::log_crash(&format!("native: tray: {e}"));
                app.shell_error =
                    format!("The tray icon could not be created: {e}. Closing the window closes LaunchPilot until it is there.");
            }
        }
        app.refresh(false);
        app
    }

    /// Puts `text` in the polite live region. The same text twice in a row still
    /// has to change the node, or a screen reader stays silent the second time.
    fn say(&mut self, text: impl Into<String>) {
        let mut text = text.into();
        if self.status_line == text {
            text.push('\u{a0}');
        }
        self.status_line = text;
    }

    fn save_prefs(&mut self) {
        if !self.backend.persist {
            return;
        }
        if let Err(e) = prefs::save(&self.prefs) {
            self.say(format!("Settings could not be saved: {e}"));
        }
    }

    fn label(&self, id: &str) -> String {
        match self.lanes.get(id) {
            Some(Lane::Ok { result, .. }) => result.name.to_string(),
            Some(Lane::Error { last: Some(l), .. }) => l.result.name.to_string(),
            Some(Lane::Error { name, .. }) => name.clone(),
            _ => id.to_string(),
        }
    }

    // ------------------------------------------------------------ refresh
    pub fn refresh(&mut self, user_started: bool) {
        if self.refresher.busy() {
            self.refresher.start_pass(&[]); // queues one trailing pass
            self.queued_by_user |= user_started;
            return;
        }
        self.ids = (self.backend.ids)();
        for id in &self.ids {
            self.lanes.entry(id.clone()).or_insert(Lane::Loading);
        }
        self.user_started = user_started;
        self.pending_before = self.pending_counts().0;
        if user_started {
            self.say("Refreshing launchers…");
        }
        self.last_pass_started = Some(Instant::now());
        self.refresher.start_pass(&self.ids);
    }

    fn retry(&mut self, id: &str) {
        if self.refresher.retry(id) {
            if let Some(Lane::Error { retrying, .. }) = self.lanes.get_mut(id) {
                *retrying = true;
            }
        }
    }

    fn set_lane(&mut self, id: String, lane: Lane) {
        let prev = self.lanes.get(&id);
        let retried = matches!(prev, Some(Lane::Error { retrying: true, .. }));
        let same = matches!((prev, &lane), (Some(Lane::Error { message: a, .. }), Lane::Error { message: b, .. }) if a == b);
        let lane = lane.inherit_last(prev);
        let name = self.label(&id);
        match &lane {
            // A retry always gets a spoken result; a refresh speaks a failed check
            // once, not every time it still fails.
            Lane::Error { message, .. } if retried && same => self.say(format!("{name}: check failed again: {message}")),
            Lane::Error { message, .. } if !same => self.say(format!("{name}: check failed: {message}")),
            Lane::Ok { .. } if retried => self.say(format!("{name}: check worked.")),
            Lane::Absent if retried => self.say(format!("{name}: not found on this PC any more.")),
            _ => {}
        }
        self.lanes.insert(id, lane);
    }

    /// Poll workers, timers and action results. Called once per frame, also while
    /// the window is hidden or minimised (no `ui` call then).
    pub fn tick(&mut self) {
        let polled = self.refresher.poll();
        for (id, lane) in polled.lanes {
            self.set_lane(id, lane);
        }
        if polled.pass_done || polled.retry_done {
            self.finish_pass(polled.pass_done);
        }
        // A refresh asked for during a retry is queued too (review r7 M1).
        if (polled.pass_done || polled.retry_done) && self.refresher.take_queued() {
            let by_user = std::mem::take(&mut self.queued_by_user);
            self.refresh(by_user);
        }
        while let Ok(done) = self.action_rx.try_recv() {
            self.busy_actions.remove(&done.key);
            // Spoken once through the live status line, as the web app's showRowMsg → announce().
            self.say(done.text.clone());
            self.row_msgs.insert(
                done.key,
                RowMsg {
                    until: Instant::now()
                        + if done.is_error {
                            Duration::from_secs(30)
                        } else {
                            Duration::from_secs(15)
                        },
                    text: done.text,
                    is_error: done.is_error,
                },
            );
            if done.refresh_later {
                // Re-read a little later so the row shows what the launcher now reports.
                self.refresh_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        while let Ok(ev) = self.shell_rx.try_recv() {
            match ev {
                ShellEvent::Open => self.window_request = Some(WindowRequest::Show),
                ShellEvent::Toggle if self.window.shown && !self.window.minimized => self.window_request = Some(WindowRequest::Hide),
                ShellEvent::Toggle => self.window_request = Some(WindowRequest::Show),
                ShellEvent::Refresh => self.refresh(false),
                ShellEvent::Quit => self.window_request = Some(WindowRequest::Quit),
            }
        }
        self.row_msgs.retain(|_, m| m.until > Instant::now());
        self.poll_dialogs();
        if self.say_filter_at.is_some_and(|t| Instant::now() >= t) {
            self.say_filter_at = None;
            self.say(logic::filter_announcement(
                self.filter_result.0,
                self.filtering(),
                &self.filter_result.1,
            ));
        }
        if self.refresh_at.is_some_and(|t| Instant::now() >= t) {
            self.refresh_at = None;
            self.refresh(false);
        }
        if self.prefs.refresh_minutes > 0 && !self.refresher.busy() {
            let due = Duration::from_secs(u64::from(self.prefs.refresh_minutes) * 60);
            if self.last_pass_started.is_some_and(|t| t.elapsed() >= due) {
                self.refresh(false);
            }
        }
        // Also follows Ignore and Restore, not only refreshes.
        let pending = self.pending_counts().0;
        if self.first_pass_done && self.tray_count != Some(pending) {
            self.tray_count = Some(pending);
            self.shell.set_tooltip(&tooltip(Some(pending as u32)));
        }
        if self.exit_at.is_some_and(|t| Instant::now() >= t) {
            self.exit_at = None;
            self.window_request = Some(WindowRequest::Quit);
        }
    }

    // ------------------------------------------------- window, tray, toasts
    pub fn tray_exists(&self) -> bool {
        self.shell.tray_exists()
    }

    /// Removes the tray icon at exit; a leftover icon stays until hovered.
    pub fn remove_tray(&mut self) {
        let _ = self.shell.show_tray(false, "");
    }

    pub fn take_window_request(&mut self) -> Option<WindowRequest> {
        self.window_request.take()
    }

    /// Called once per frame with the window's state; returns what to do with it.
    /// Closing hides to the tray only with the opt-in on AND an icon that exists
    /// (never hide into a tray that failed to build).
    pub fn window_commands(&mut self, minimized: bool, focused: bool, close_requested: bool) -> Vec<egui::ViewportCommand> {
        use egui::ViewportCommand as C;
        self.window.minimized = minimized;
        self.window.focused = focused;
        let mut out = Vec::new();
        if close_requested && !self.quitting && self.settings.tray && self.shell.tray_exists() {
            out.push(C::CancelClose);
            self.window_request = Some(WindowRequest::Hide);
        }
        // eframe shows the window after its first painted frame and would undo an
        // earlier hide.
        if self.window_request == Some(WindowRequest::Hide) && self.metrics.frames == 0 {
            (self.wake)();
            return out;
        }
        match self.take_window_request() {
            Some(WindowRequest::Show) => {
                self.window.shown = true;
                out.extend([C::Visible(true), C::Minimized(false), C::Focus]);
            }
            Some(WindowRequest::Hide) => {
                self.window.shown = false;
                out.push(C::Visible(false));
            }
            Some(WindowRequest::Quit) => {
                self.quitting = true;
                self.remove_tray();
                out.push(C::Close);
            }
            None => {}
        }
        out
    }

    /// The window has just been created.
    pub fn window_opened(&mut self) {
        self.window.shown = true;
    }

    fn quiet_now(&self) -> bool {
        let clock = |s: &str| logic::parse_clock(s);
        match (
            self.prefs.quiet_on,
            self.shell.local_minutes(),
            clock(&self.prefs.quiet_from),
            clock(&self.prefs.quiet_to),
        ) {
            (true, Some(now), Some(from), Some(to)) => logic::in_quiet_hours(now, from, to),
            _ => false,
        }
    }

    /// One batched toast for newly found updates (main.ts `sendToasts`): not while
    /// the user is looking at the window, held back during quiet hours.
    fn send_toasts(&mut self, fresh: Vec<String>) {
        let w = self.window;
        if !self.settings.notify || (w.shown && !w.minimized && w.focused) {
            self.held_toasts.clear();
            return;
        }
        let mut names = std::mem::take(&mut self.held_toasts);
        let quiet = self.quiet_now();
        if !quiet {
            let still: BTreeSet<&str> = self
                .ok_results()
                .flat_map(|(_, r)| &r.games)
                .filter(|g| g.status == UpdateStatus::UpdateAvailable && !self.is_ignored(&view::game_key(g)))
                .map(|g| g.name.as_str())
                .collect();
            let (now, later): (Vec<_>, Vec<_>) = names.into_iter().partition(|n| still.contains(n.as_str()));
            names = now;
            // A missing name is only known to be done when every launcher was read;
            // its own check may be the one that failed.
            if !self.lanes.values().all(|l| matches!(l, Lane::Ok { .. } | Lane::Absent)) {
                self.held_toasts = later;
            }
        }
        for n in fresh {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        if quiet {
            self.held_toasts = names;
        } else if !names.is_empty() {
            if let Err(e) = self.shell.toast(&toast_body(&names)) {
                self.say(format!("The notification could not be shown: {e}"));
            }
        }
    }

    fn shell_result(&mut self, r: Result<(), String>) {
        self.shell_error = match r {
            Ok(()) => String::new(),
            Err(e) => format!("The setting was not changed: {e}"),
        };
        if !self.shell_error.is_empty() {
            self.say(self.shell_error.clone());
        }
    }

    /// Turns the tray opt-in on or off. A failed save undoes only a tray icon
    /// created by this call.
    fn set_tray(&mut self, on: bool) -> Result<(), String> {
        let created = on && !self.shell.tray_exists();
        if on {
            let tip = tooltip(self.tray_count.map(|n| n as u32));
            if let Err(e) = self.shell.show_tray(true, &tip) {
                self.remove_tray();
                return Err(format!("could not create the tray icon: {e}"));
            }
        }
        let next = Settings {
            tray: on,
            ..self.settings.clone()
        };
        if let Err(e) = self.shell.save_settings(&next) {
            if created {
                self.remove_tray();
            }
            return Err(e);
        }
        self.settings = next;
        if !on {
            self.remove_tray();
        }
        Ok(())
    }

    fn set_notify(&mut self, on: bool) -> Result<(), String> {
        let next = Settings {
            notify: on,
            ..self.settings.clone()
        };
        self.shell.save_settings(&next)?;
        self.settings = next;
        Ok(())
    }

    /// When the UI must wake up again without input (timeouts, timers, row messages).
    pub fn next_wake(&self) -> Duration {
        let mut d = Duration::from_secs(60);
        if let Some(t) = self.refresher.next_deadline() {
            d = d.min(t);
        }
        for t in [self.refresh_at, self.say_filter_at, self.exit_at].into_iter().flatten() {
            d = d.min(t.saturating_duration_since(Instant::now()));
        }
        if let Some(m) = self
            .row_msgs
            .values()
            .map(|m| m.until.saturating_duration_since(Instant::now()))
            .min()
        {
            d = d.min(m);
        }
        if self.prefs.refresh_minutes > 0 {
            if let Some(t) = self.last_pass_started {
                d = d.min((Duration::from_secs(u64::from(self.prefs.refresh_minutes) * 60)).saturating_sub(t.elapsed()));
            }
        }
        d.max(Duration::from_millis(50))
    }

    fn filtering(&self) -> bool {
        !self.query.trim().is_empty() || self.filter != StatusFilter::All
    }

    fn ok_results(&self) -> impl Iterator<Item = (&String, &ProviderResult)> {
        self.lanes.iter().filter_map(|(id, l)| match l {
            Lane::Ok { result, .. } => Some((id, result)),
            _ => None,
        })
    }

    fn is_ignored(&self, key: &str) -> bool {
        self.prefs.ignored.contains_key(key)
    }

    /// (update available, updating) over visible (non-ignored) games of good
    /// reads plus the last good list of failed lanes (review R4 L7).
    fn pending_counts(&self) -> (usize, usize) {
        let mut statuses = Vec::new();
        for lane in self.lanes.values() {
            let r = match lane {
                Lane::Ok { result, .. } => result,
                Lane::Error { last: Some(l), .. } => &l.result,
                _ => continue,
            };
            statuses.extend(r.games.iter().filter(|g| !self.is_ignored(&view::game_key(g))).map(|g| g.status));
        }
        count_pending(statuses)
    }

    fn finish_pass(&mut self, full_pass: bool) {
        self.prune_ignored();
        // Always diffed, so the baseline stays current with notifications off.
        let mut fresh = Vec::new();
        let ids: Vec<String> = self.ok_results().map(|(id, _)| id.clone()).collect();
        for id in ids {
            let Some(Lane::Ok { result, .. }) = self.lanes.get(&id) else {
                continue;
            };
            let keys: Vec<(String, String, UpdateStatus)> =
                result.games.iter().map(|g| (view::game_key(g), g.name.clone(), g.status)).collect();
            let games: Vec<PendingGame> = keys
                .iter()
                .map(|(k, n, s)| PendingGame {
                    key: k,
                    name: n,
                    status: *s,
                })
                .collect();
            let (next, f) = diff_pending(self.known_pending.get(&id), &games, |k| self.prefs.ignored.contains_key(k));
            self.known_pending.insert(id, next);
            fresh.extend(f);
        }
        self.send_toasts(fresh);
        if !full_pass {
            return;
        }
        self.first_pass_done = true;
        let now = now_ms();
        self.last_checked = Some(now);
        if self.metrics.first_pass_ms.is_none() {
            self.metrics.first_pass_ms = self.metrics.start.map(|s| s.elapsed().as_millis());
        }
        let changed = self.show_changes(now);
        let (available, updating) = self.pending_counts();
        let games = self
            .ok_results()
            .map(|(_, r)| r.games.iter().filter(|g| !self.is_ignored(&view::game_key(g))).count())
            .sum::<usize>();
        let label = pending_label(available, updating);
        if self.user_started {
            self.say(format!(
                "Refresh finished. {}, {}.{}",
                plural(games, "game"),
                if label.is_empty() { "no updates" } else { &label },
                if changed.is_empty() {
                    String::new()
                } else {
                    format!(" Changed: {changed}.")
                }
            ));
        } else if !changed.is_empty() || available != self.pending_before {
            self.say(if changed.is_empty() {
                format!("{}.", if label.is_empty() { "No updates".into() } else { label })
            } else {
                format!("Changed: {changed}.")
            });
        }
        self.user_started = false;
    }

    /// An ignore ends once a successful read shows the game up to date /
    /// updating / on a new build, or misses it twice (logic::ignore_verdict).
    fn prune_ignored(&mut self) {
        let mut changed = false;
        let keys: Vec<String> = self.prefs.ignored.keys().cloned().collect();
        for key in keys {
            let launcher = key.split_once(':').map_or("", |(l, _)| l).to_string();
            let Some(Lane::Ok { result, .. }) = self.lanes.get(&launcher) else {
                continue;
            };
            let game = result
                .games
                .iter()
                .find(|g| view::game_key(g) == key)
                .map(|g| (g.status, g.installed_build.clone()));
            let entry = &self.prefs.ignored[&key];
            let missed = self.ignored_missing.get(&key).copied().unwrap_or(0);
            match ignore_verdict(entry, game.as_ref().map(|(s, b)| (*s, b.as_deref())), missed) {
                IgnoreVerdict::Keep => {
                    self.ignored_missing.remove(&key);
                }
                IgnoreVerdict::Missing => {
                    self.ignored_missing.insert(key, missed + 1);
                }
                IgnoreVerdict::Drop => {
                    self.prefs.ignored.remove(&key);
                    self.ignored_missing.remove(&key);
                    changed = true;
                }
                IgnoreVerdict::DropNewBuild => {
                    self.prefs.ignored.remove(&key);
                    self.ignored_missing.remove(&key);
                    if let Some(set) = self.known_pending.get_mut(&launcher) {
                        set.remove(&key);
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.save_prefs();
        }
    }

    fn take_snapshot(&self, at: u64) -> StoredSnapshot {
        let mut ok = Vec::new();
        let mut games = Snapshot::new();
        for (id, r) in self.ok_results() {
            ok.push(id.clone());
            for g in &r.games {
                games.insert(
                    view::game_key(g),
                    SnapEntry {
                        name: g.name.clone(),
                        status: g.status,
                    },
                );
            }
        }
        StoredSnapshot { at, ok, games }
    }

    fn show_changes(&mut self, now: u64) -> String {
        if self.last_snapshot.is_none() {
            self.last_snapshot = self.prefs.last_seen.clone();
            self.snapshot_from_earlier_session = true;
        }
        let next = self.take_snapshot(now);
        let prev = self.last_snapshot.take();
        let stored = keep_failed_lanes(prev.as_ref(), next.clone());
        self.last_snapshot = Some(stored.clone());
        self.prefs.last_seen = Some(stored);
        let earlier = std::mem::take(&mut self.snapshot_from_earlier_session);
        self.save_prefs();
        let Some(prev) = prev else { return String::new() };
        let text = changes_text(&diff_snapshots(
            &prev.games,
            &next.games,
            |l| prev.ok.iter().any(|x| x == l) && next.ok.iter().any(|x| x == l),
            |k| self.prefs.ignored.contains_key(k),
        ));
        if !text.is_empty() {
            let when = view::format_time_ms(prev.at, now);
            self.changes_line = if earlier {
                format!("Since LaunchPilot's last check in an earlier session ({when}): {text}.")
            } else {
                format!("Since the previous check ({when}): {text}.")
            };
        }
        text
    }

    // ------------------------------------------------------------ actions
    fn run_action(&mut self, game: &Game, launcher_name: &str, update: bool) {
        let key = view::game_key(game);
        if !self.busy_actions.insert(key.clone()) {
            return;
        }
        let (tx, action, wake) = (self.action_tx.clone(), self.backend.action.clone(), self.wake.clone());
        let (launcher, id, name, ok_text) = (
            game.launcher.to_string(),
            game.id.clone(),
            game.name.clone(),
            view::update_sent_text(game, launcher_name),
        );
        // The action runs on its own thread; a call that never returns (an
        // unanswered UAC prompt) is reported after ACTION_TIMEOUT by a watchdog.
        let (done_tx, done_rx) = channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = done_tx.send(action(&launcher, &id, update));
        });
        std::thread::spawn(move || {
            let (text, is_error, refresh_later) = match done_rx.recv_timeout(ACTION_TIMEOUT) {
                Ok(Ok(())) if update => (ok_text, false, true),
                Ok(Ok(())) => (format!("Asked the launcher to start \"{name}\"."), false, false),
                Ok(Err(e)) => (format!("{} failed: {e}", if update { "Update" } else { "Launch" }), true, false),
                Err(_) => (
                    format!(
                        "{} failed: no answer after {} s (the launcher may still act on it)",
                        if update { "Update" } else { "Launch" },
                        ACTION_TIMEOUT.as_secs()
                    ),
                    true,
                    false,
                ),
            };
            let _ = tx.send(ActionDone {
                key,
                text,
                is_error,
                refresh_later,
            });
            wake();
        });
    }

    // ------------------------------------------------------------ UI
    pub fn apply_look(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.prefs.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
        });
        for (theme, color) in WEAK_TEXT {
            if ctx.style_of(theme).visuals.weak_text_color != Some(color) {
                ctx.style_mut_of(theme, |s| s.visuals.weak_text_color = Some(color));
            }
        }
        let z = self.prefs.text_pct as f32 / 100.0;
        if (ctx.zoom_factor() - z).abs() > f32::EPSILON {
            ctx.set_zoom_factor(z);
        }
    }

    fn step_text(&mut self, dir: i32) {
        let i = TEXT_STEPS.iter().position(|s| *s >= self.prefs.text_pct).unwrap_or(0) as i32;
        let next = if dir == 0 {
            0
        } else {
            (i + dir).clamp(0, TEXT_STEPS.len() as i32 - 1)
        };
        self.prefs.text_pct = TEXT_STEPS[next as usize];
        self.save_prefs();
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.text_edit_focused();
        let (refresh, find, bigger, smaller, reset) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::F5) || i.consume_key(Modifiers::COMMAND, Key::R),
                i.consume_key(Modifiers::COMMAND, Key::F),
                i.consume_key(Modifiers::COMMAND, Key::Equals) || i.consume_key(Modifiers::COMMAND, Key::Plus),
                i.consume_key(Modifiers::COMMAND, Key::Minus),
                i.consume_key(Modifiers::COMMAND, Key::Num0),
            )
        });
        if refresh {
            self.refresh(true);
        }
        if find {
            self.focus_search = true;
        }
        if bigger || smaller || reset {
            self.step_text(if reset {
                0
            } else if bigger {
                1
            } else {
                -1
            });
        }
        if typing || self.settings_open {
            return;
        }
        // j/k move between lane headers and rows, only with focus in the list or
        // on nothing (WCAG 2.1.4, main.ts listKeyApplies); egui's own focus
        // navigation handles the arrow keys (PORT: spatial, so arrows also stop
        // on buttons, unlike the web list which only stopped on rows/headers).
        let focused = ctx.memory(|m| m.focused());
        let cur = focused.and_then(|f| self.list_ids.get(&f).copied());
        if focused.is_some() && cur.is_none() {
            return;
        }
        let (down, up) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::J), i.consume_key(Modifiers::NONE, Key::K)));
        if (down || up) && !self.stops.is_empty() {
            let next = match cur {
                None if down => 0,
                None => self.stops.len() - 1,
                Some(i) if down => (i + 1).min(self.stops.len() - 1),
                Some(i) => i.saturating_sub(1),
            };
            let id = self.stops[next];
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let t0 = Instant::now();
        let ctx = ui.ctx().clone();
        self.apply_look(&ctx);
        self.handle_keys(&ctx);
        let compact = self.prefs.compact;
        if compact {
            ui.spacing_mut().item_spacing.y = 1.0;
        }

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        if self.settings_open {
            egui::Panel::right("settings").resizable(true).default_size(320.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.settings_ui(ui));
            });
        }
        let mut rows = 0;
        let mut stops = Vec::new();
        let mut list_ids = HashMap::new();
        egui::CentralPanel::default().show(ui, |ui| {
            if compact {
                ui.spacing_mut().item_spacing.y = 1.0;
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                rows = self.list_ui(ui, &mut stops, &mut list_ids);
            });
        });
        self.stops = stops;
        self.list_ids = list_ids;
        self.dialogs_ui(&ctx);

        let m = &mut self.metrics;
        m.frames += 1;
        m.rows_last_frame = rows;
        m.ui_time += t0.elapsed();
        if m.first_frame_ms.is_none() {
            m.first_frame_ms = m.start.map(|s| s.elapsed().as_millis());
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.heading("LaunchPilot");
            let busy = self.refresher.running();
            let label = if busy { "Refreshing…" } else { "Refresh" };
            let r = ui
                .add_enabled(!busy, egui::Button::new(label))
                .on_hover_text("Re-read every launcher (F5 or Ctrl+R)");
            if r.clicked() {
                self.refresh(true);
            }
            if ui
                .button("Copy report")
                .on_hover_text("Copy a Markdown table of every game to the clipboard")
                .clicked()
            {
                let lanes: Vec<(String, Vec<Game>)> = self.ok_results().map(|(_, r)| (r.name.to_string(), r.games.clone())).collect();
                let failed: Vec<String> = self
                    .ids
                    .iter()
                    .filter(|id| matches!(self.lanes.get(*id), Some(Lane::Error { .. })))
                    .map(|id| self.label(id))
                    .collect();
                let report = view::build_report(
                    &lanes,
                    &failed,
                    |g| self.is_ignored(&view::game_key(g)),
                    self.prefs.sort,
                    &view::format_time_ms(now_ms(), now_ms()),
                );
                ui.ctx().copy_text(report);
                self.say("Report copied to the clipboard.");
            }
            self.tools_menu(ui);
            let settings = ui.selectable_label(self.settings_open, "Settings");
            if settings.clicked() {
                self.settings_open = !self.settings_open;
                self.autostart = self.shell.autostart();
                self.quiet_edit = [self.prefs.quiet_from.clone(), self.prefs.quiet_to.clone()];
            }
            let (available, updating) = self.pending_counts();
            let games: usize = self.ok_results().map(|(_, r)| r.games.len()).sum();
            let label = pending_label(available, updating);
            ui.label(format!(
                "{} · {}",
                plural(games, "game"),
                if label.is_empty() { "no updates".to_string() } else { label }
            ));
            let checked = if busy {
                format!("Checking launchers {}/{}…", self.refresher.settled, self.refresher.total)
            } else {
                self.last_checked
                    .map(|t| format!("Last checked {}", view::rel_time(t, now_ms())))
                    .unwrap_or_default()
            };
            if !checked.is_empty() {
                ui.weak(checked);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search games (Ctrl+F)")
                    .desired_width(220.0),
            );
            search.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::SearchInput, true, "Search games"));
            let mut filter_changed = search.changed();
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            for (f, name) in StatusFilter::ALL {
                let r = ui.selectable_label(self.filter == f, name);
                let on = self.filter == f;
                r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, format!("Show {name}")));
                if r.clicked() {
                    self.filter = f;
                    filter_changed = true;
                }
            }
            if filter_changed {
                self.say_filter_at = Some(Instant::now() + FILTER_SAY_DELAY);
            }
            let before = self.prefs.sort;
            // from_label gives the combo its accessible name ("Sort").
            egui::ComboBox::from_label("Sort")
                .selected_text(self.prefs.sort.label())
                .show_ui(ui, |ui| {
                    for (m, name) in SortMode::ALL {
                        ui.selectable_value(&mut self.prefs.sort, m, name);
                    }
                });
            if before != self.prefs.sort {
                self.save_prefs();
            }
        });
        if !self.changes_line.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.changes_line);
                if ui.small_button("Dismiss").clicked() {
                    self.changes_line.clear();
                }
            });
        }
        // Polite live region. That accesskit_windows raises UIA LiveRegionChanged
        // for it is from its source, not observed with a screen reader.
        let status = ui.label(if self.status_line.is_empty() { " " } else { &self.status_line });
        ui.ctx()
            .accesskit_node_builder(status.id, |n| n.set_live(egui::accesskit::Live::Polite));
        ui.add_space(2.0);
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let mut dirty = false;
        ui.heading("Settings");
        ui.label("Theme");
        ui.horizontal(|ui| {
            for (t, name) in [(Theme::System, "System"), (Theme::Dark, "Dark"), (Theme::Light, "Light")] {
                dirty |= ui.radio_value(&mut self.prefs.theme, t, name).changed();
            }
        });
        egui::ComboBox::from_label("Refresh automatically")
            .selected_text(refresh_label(self.prefs.refresh_minutes))
            .show_ui(ui, |ui| {
                for m in REFRESH_CHOICES {
                    dirty |= ui.selectable_value(&mut self.prefs.refresh_minutes, m, refresh_label(m)).changed();
                }
            });
        ui.label("Text size (Ctrl+plus / Ctrl+minus / Ctrl+0)");
        ui.horizontal_wrapped(|ui| {
            for s in TEXT_STEPS {
                dirty |= ui.selectable_value(&mut self.prefs.text_pct, s, format!("{s} %")).changed();
            }
        });
        dirty |= ui.checkbox(&mut self.prefs.compact, "Compact rows").changed();
        dirty |= ui
            .checkbox(&mut self.prefs.urgent_first, "Launchers with updates or failed checks first")
            .changed();
        ui.separator();
        dirty |= self.background_ui(ui);
        ui.separator();
        ui.label("Ignored updates");
        ui.weak("An ignore covers the update that was pending when you clicked it. It ends once the game is seen up to date, updating or on a new build.");
        if self.prefs.ignored.is_empty() {
            ui.weak("None.");
        }
        let mut restore = None;
        for (key, e) in &self.prefs.ignored {
            ui.horizontal(|ui| {
                ui.label(&e.label);
                let r = ui.small_button("Restore");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Stop ignoring {}", e.label)));
                if r.clicked() {
                    restore = Some(key.clone());
                }
            });
        }
        if let Some(k) = restore {
            self.prefs.ignored.remove(&k);
            dirty = true;
        }
        ui.separator();
        if ui.button("Close settings").clicked() {
            self.settings_open = false;
        }
        if dirty {
            self.save_prefs();
        }
    }

    /// Tray, notifications, autostart and quiet hours. True if prefs changed.
    fn background_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut dirty = false;
        ui.label("In the background");
        let (mut tray, mut notify, mut autostart) = (self.settings.tray, self.settings.notify, self.autostart);
        if ui
            .checkbox(&mut tray, "Show tray icon and keep running in the tray when closed")
            .changed()
        {
            let r = self.set_tray(tray);
            self.shell_result(r);
        }
        if ui.checkbox(&mut notify, "Notify me when a new update is found").changed() {
            let r = self.set_notify(notify);
            self.shell_result(r);
        }
        if ui.checkbox(&mut autostart, "Start with Windows (minimized to tray)").changed() {
            let r = self.shell.set_autostart(autostart);
            self.autostart = self.shell.autostart();
            self.shell_result(r);
        }
        // Quiet hours only affect notifications: not offered while those are off.
        ui.add_enabled_ui(self.settings.notify, |ui| {
            dirty |= ui
                .checkbox(&mut self.prefs.quiet_on, "Quiet hours: no notifications between these times")
                .changed();
            ui.horizontal_wrapped(|ui| {
                let fields = [("Start", &mut self.prefs.quiet_from), ("End", &mut self.prefs.quiet_to)];
                for (text, (name, stored)) in self.quiet_edit.iter_mut().zip(fields) {
                    ui.label(name);
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(50.0).char_limit(5));
                    let enabled = ui.is_enabled();
                    r.widget_info(|| {
                        let mut i = egui::WidgetInfo::labeled(
                            egui::accesskit::Role::TextInput,
                            enabled,
                            format!("Quiet hours {}, HH:MM", name.to_lowercase()),
                        );
                        i.current_text_value = Some(text.clone());
                        i
                    });
                    if r.changed() && logic::parse_clock(text).is_some() {
                        *stored = text.clone();
                        dirty = true;
                    }
                }
            });
        });
        if self.quiet_edit.iter().any(|t| logic::parse_clock(t).is_none()) {
            let text = format!(
                "Enter times as HH:MM, for example 22:00. Until then {} to {} stays set.",
                self.prefs.quiet_from, self.prefs.quiet_to
            );
            ui.colored_label(error_color(ui), text);
        }
        ui.weak(
            "Notifications appear only while the window is hidden or unfocused. Quiet hours follow this PC's clock; an update found during them is notified at the first check after they end, if it is still pending. With the tray icon off, Start with Windows opens the normal window instead.",
        );
        if !self.shell_error.is_empty() {
            ui.colored_label(error_color(ui), &self.shell_error);
        }
        dirty
    }

    fn lane_rank(&self, id: &str) -> u8 {
        match self.lanes.get(id) {
            Some(Lane::Ok { result, .. })
                if result
                    .games
                    .iter()
                    .any(|g| logic::is_pending_status(g.status) && !self.is_ignored(&view::game_key(g))) =>
            {
                0
            }
            Some(Lane::Error { .. }) => 1,
            _ => 2,
        }
    }

    /// Returns the number of rows drawn.
    fn list_ui(&mut self, ui: &mut egui::Ui, stops: &mut Vec<Id>, list_ids: &mut HashMap<Id, usize>) -> usize {
        let shown: Vec<String> = self
            .ids
            .iter()
            .filter(|id| !matches!(self.lanes.get(*id), Some(Lane::Absent) | None))
            .cloned()
            .collect();
        let order = order_lanes(&shown, |id| self.lane_rank(id), &self.prefs.lane_order, self.prefs.urgent_first);
        let filtering = self.filtering();
        let query = self.query.trim().to_string();
        let mut rows = 0;
        let mut any_match = false;
        let mut matching = 0;
        for id in &order {
            let lane = self.lanes.get(id).cloned().unwrap_or(Lane::Loading);
            let (result, stale): (Option<ProviderResult>, Option<(String, LastGood)>) = match &lane {
                Lane::Ok { result, .. } => (Some(result.clone()), None),
                Lane::Error {
                    message, last: Some(l), ..
                } => (Some(l.result.clone()), Some((message.clone(), l.clone()))),
                _ => (None, None),
            };
            let name = self.label(id);
            let mut games: Vec<Game> = result.as_ref().map(|r| r.games.clone()).unwrap_or_default();
            games.sort_by(|a, b| view::compare_games(a, b, self.prefs.sort));
            let visible: Vec<&Game> = games
                .iter()
                .filter(|g| view::matches(g, &name, self.is_ignored(&view::game_key(g)), &query, self.filter))
                .collect();
            if filtering && visible.is_empty() {
                continue;
            }
            any_match = true;
            matching += visible.len();
            let (available, updating) = count_pending(games.iter().filter(|g| !self.is_ignored(&view::game_key(g))).map(|g| g.status));
            let mut header = name.clone();
            match &lane {
                Lane::Loading => header.push_str(" · checking…"),
                Lane::Ok { checked_at, .. } => {
                    let p = pending_label(available, updating);
                    header.push_str(&format!(
                        " · {} · data from {}",
                        if p.is_empty() { plural(games.len(), "game") } else { p },
                        view::format_time_ms(*checked_at, now_ms())
                    ));
                }
                Lane::Error { failed_at, last, .. } => {
                    header.push_str(&format!(" · check failed {}", view::format_time_ms(*failed_at, now_ms())));
                    if let Some(l) = last {
                        header.push_str(&format!(" · data from {}", view::format_time_ms(l.checked_at, now_ms())));
                    }
                }
                Lane::Absent => {}
            }
            let default_open = stale.is_some() || available + updating > 0 || matches!(lane, Lane::Error { .. });
            // Forced every frame: egui's own default_open is read only once, while the
            // lane is still Loading, so it would keep a lane with updates closed. The
            // default is fixed at the first real answer, so ignoring the last update
            // does not snap the lane shut under the user's pointer. PORT: the web app
            // recomputes this default on every render (main.ts renderLane).
            if !matches!(lane, Lane::Loading) {
                self.open_state.entry(id.clone()).or_insert(default_open);
            }
            let open = filtering || self.open_state.get(id).copied().unwrap_or(default_open);
            let hdr = egui::CollapsingHeader::new(RichText::new(header).strong())
                .id_salt(("lane", id.as_str()))
                .open(Some(open));
            // The header goes before its rows in the j/k order; its id is known after show().
            let at = stops.len();
            stops.push(Id::NULL);
            let resp = hdr.show(ui, |ui| {
                let mut n = 0;
                match &lane {
                    Lane::Loading => {
                        ui.weak("Checking…");
                    }
                    Lane::Error { message, retrying, last: None, .. } => {
                        ui.colored_label(error_color(ui), format!("Check failed: {message}"));
                        let b = retry_button(ui, *retrying, id, &name);
                        list_ids.insert(b.id, at);
                        if b.clicked() {
                            self.retry(id);
                        }
                    }
                    _ => {}
                }
                if let Some((message, _)) = &stale {
                    let retrying = matches!(lane, Lane::Error { retrying: true, .. });
                    ui.colored_label(
                        error_color(ui),
                        format!("Check failed: {message}. Showing the list from the last check that worked; statuses may be out of date and are left out of Update and Ignore."),
                    );
                    let b = retry_button(ui, retrying, id, &name);
                    list_ids.insert(b.id, at);
                    if b.clicked() {
                        self.retry(id);
                    }
                }
                if let Some(r) = &result {
                    if r.games.is_empty() {
                        ui.weak(if view::DETECT_ONLY.contains(&r.id) { "Launcher detected. LaunchPilot cannot list its games." } else { "No games installed." });
                    }
                    for g in &visible {
                        let ignored = self.is_ignored(&view::game_key(g));
                        self.row_ui(ui, g, r, &name, ignored, stale.is_some(), stops, list_ids);
                        n += 1;
                    }
                }
                n
            });
            stops[at] = resp.header_response.id;
            list_ids.insert(resp.header_response.id, at);
            rows += resp.body_returned.unwrap_or(0);
            if !filtering && resp.header_response.clicked() {
                self.open_state.insert(id.clone(), resp.openness < 0.5);
            }
        }
        let mut empty_text = String::new();
        if filtering && !any_match {
            empty_text = if query.is_empty() {
                "No games with this status.".to_string()
            } else {
                format!("No games match \"{query}\".")
            };
            ui.label(&empty_text);
        } else if self.first_pass_done && shown.is_empty() {
            ui.label(format!(
                "No supported launcher was found on this PC. LaunchPilot looked for: {}.",
                self.ids.join(", ")
            ));
            if ui.button("Look again").clicked() {
                self.refresh(true);
            }
        }
        self.filter_result = (matching, empty_text);
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn row_ui(
        &mut self,
        ui: &mut egui::Ui,
        g: &Game,
        r: &ProviderResult,
        launcher_name: &str,
        ignored: bool,
        stale: bool,
        stops: &mut Vec<Id>,
        list_ids: &mut HashMap<Id, usize>,
    ) {
        let key = view::game_key(g);
        let at = stops.len();
        let mut buttons: Vec<Id> = Vec::new();
        // egui keeps focus by widget id, and automatic ids are positional. Without
        // fixed ids, a refresh that adds or removes a row or a button would leave
        // focus on another game's Update or Launch (review r7 M2). So each row has
        // its own explicit id (`push_id` is not enough: it still mixes in the
        // position), and every optional widget below uses up one id when absent.
        let row_scope = egui::UiBuilder::new()
            .scope_id(Id::unique(("row", &key)))
            .layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true));
        ui.scope_builder(row_scope, |ui| {
            status_chip(ui, g);
            // The row's focus stop (j/k); its accessible name summarises the row.
            let row = ui.add(egui::Button::selectable(false, RichText::new(&g.name).strong()).frame(false));
            let summary = format!("{}, {}, {}", g.name, status_label(g.status), launcher_name);
            row.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, &summary));
            if row.gained_focus() {
                row.scroll_to_me(None);
            }
            stops.push(row.id);
            // `extend`: a label that breaks across lines would use more than one id.
            if ignored {
                ui.add(egui::Label::new(RichText::new("Ignored").weak()).extend()).on_hover_text("Left out of the counts and notifications");
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if let Some(s) = view::size_text(g) {
                ui.add(egui::Label::new(RichText::new(s).weak()).extend());
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            let busy = self.busy_actions.contains(&key);
            if !ignored && !stale && g.status == UpdateStatus::UpdateAvailable && r.can_update {
                let request = view::update_is_request(g.launcher);
                let b = ui.add_enabled(!busy, egui::Button::new(if request { "Update" } else { "Open launcher" }));
                let aria = if request { format!("Update {}: asks {launcher_name} to verify it", g.name) } else { format!("Open {launcher_name} to update {}", g.name) };
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !busy, &aria));
                buttons.push(b.id);
                if b.clicked() {
                    self.run_action(g, launcher_name, true);
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if !ignored && !stale && g.status == UpdateStatus::UpdateAvailable {
                let b = ui.button("Ignore").on_hover_text("Leave this update out of the counts and notifications. It ends when the game is next seen up to date or on a new build.");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Ignore this update of {}", g.name)));
                buttons.push(b.id);
                if b.clicked() {
                    self.prefs.ignored.insert(key.clone(), IgnoredEntry { label: format!("{} ({launcher_name})", g.name), build: g.installed_build.clone() });
                    self.say(format!("Ignoring this update of \"{}\". Restore it in the lane or in Settings.", g.name));
                    self.save_prefs();
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if ignored {
                let b = ui.button("Restore");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Stop ignoring {}", g.name)));
                buttons.push(b.id);
                if b.clicked() {
                    self.prefs.ignored.remove(&key);
                    self.save_prefs();
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if r.can_launch {
                let b = ui.add_enabled(!busy, egui::Button::new("Launch"));
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !busy, format!("Launch {}", g.name)));
                buttons.push(b.id);
                if b.clicked() {
                    self.run_action(g, launcher_name, false);
                }
            }
            // Enter on the row moves to its first button (web handleListKeys).
            if row.clicked() {
                if let Some(&b) = buttons.first() {
                    ui.ctx().memory_mut(|m| m.request_focus(b));
                }
            }
            list_ids.extend(buttons.iter().chain([&row.id]).map(|id| (*id, at)));
        });
        let parts = view::sub_line(g, r.can_update, now_ms() / 1000);
        if !parts.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(24.0);
                for (i, p) in parts.iter().enumerate() {
                    if i > 0 {
                        ui.weak("·");
                    }
                    let l = ui.weak(&p.text);
                    if let Some(t) = p.tip {
                        l.on_hover_text(t);
                    }
                }
            });
        }
        if let Some(why) = view::reason_line(g) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(24.0);
                ui.weak(why);
            });
        }
        if let Some(m) = self.row_msgs.get(&key) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(24.0);
                if m.is_error {
                    ui.colored_label(error_color(ui), &m.text);
                } else {
                    ui.label(&m.text);
                }
            });
        }
    }
}

fn refresh_label(m: u32) -> String {
    if m == 0 {
        "Off".into()
    } else {
        format!("{m} minutes")
    }
}

fn error_color(ui: &egui::Ui) -> Color32 {
    error_text(ui.visuals().dark_mode)
}

fn error_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 140, 130)
    } else {
        Color32::from_rgb(170, 20, 20)
    }
}

fn retry_button(ui: &mut egui::Ui, retrying: bool, launcher: &str, name: &str) -> egui::Response {
    let scope = egui::UiBuilder::new().scope_id(Id::unique(("retry", launcher)));
    let b = ui
        .scope_builder(scope, |ui| {
            ui.add_enabled(!retrying, egui::Button::new(if retrying { "Retrying…" } else { "Retry" }))
        })
        .inner;
    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !retrying, format!("Retry {name}")));
    b
}

/// (fill, text) of a status chip, at least 4.5:1 in both themes (tested below).
fn chip_colors(status: UpdateStatus, dark: bool) -> (Color32, Color32) {
    match (status, dark) {
        (UpdateStatus::UpdateAvailable, false) => (Color32::from_rgb(255, 214, 153), Color32::from_rgb(90, 50, 0)),
        (UpdateStatus::UpdateAvailable, true) => (Color32::from_rgb(110, 70, 10), Color32::from_rgb(255, 224, 180)),
        (UpdateStatus::Updating, false) => (Color32::from_rgb(200, 222, 255), Color32::from_rgb(10, 50, 120)),
        (UpdateStatus::Updating, true) => (Color32::from_rgb(25, 60, 110), Color32::from_rgb(210, 228, 255)),
        (UpdateStatus::UpToDate, false) => (Color32::from_rgb(205, 238, 212), Color32::from_rgb(15, 80, 35)),
        (UpdateStatus::UpToDate, true) => (Color32::from_rgb(25, 80, 45), Color32::from_rgb(205, 240, 215)),
        (UpdateStatus::Unknown, false) => (Color32::from_rgb(228, 228, 232), Color32::from_rgb(55, 55, 60)),
        (UpdateStatus::Unknown, true) => (Color32::from_rgb(60, 60, 66), Color32::from_rgb(225, 225, 230)),
    }
}

fn status_chip(ui: &mut egui::Ui, g: &Game) {
    let (fill, text) = chip_colors(g.status, ui.visuals().dark_mode);
    let tip = g.status_reason.clone().unwrap_or_else(|| {
        if g.status == UpdateStatus::Unknown {
            view::UNKNOWN_TIP.into()
        } else {
            String::new()
        }
    });
    let r = egui::Frame::new()
        .fill(fill)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(RichText::new(status_label(g.status)).color(text).small()))
        .inner;
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
}

#[cfg(test)]
mod ui_tests {
    //! Headless egui_kittest tests: they query the same AccessKit tree a
    //! screen reader gets. The backend is fake, so nothing is ever started.
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    use std::sync::Mutex;

    fn fake(calls: Arc<Mutex<Vec<String>>>) -> Backend {
        let game = |id: &str, name: &str, status| Game {
            launcher: "steam",
            id: id.into(),
            name: name.into(),
            status,
            installed_build: Some("1".into()),
            ..Default::default()
        };
        let games = vec![
            game("730", "Counter-Strike 2", UpdateStatus::UpdateAvailable),
            game("570", "Dota 2", UpdateStatus::UpToDate),
        ];
        Backend {
            ids: Arc::new(|| vec!["steam".into(), "epic".into(), "gog".into()]),
            fetch: Arc::new(move |id: &str| match id {
                "steam" => Some(ProviderResult {
                    id: "steam",
                    name: "Steam",
                    games: games.clone(),
                    running: false,
                    can_launch: true,
                    can_update: true,
                    error: None,
                    notice: None,
                }),
                "gog" => Some(ProviderResult {
                    id: "gog",
                    name: "GOG Galaxy",
                    games: vec![],
                    running: false,
                    can_launch: true,
                    can_update: true,
                    error: Some("config locked".into()),
                    notice: None,
                }),
                _ => None,
            }),
            action: Arc::new(move |l, g, update| {
                calls.lock().unwrap().push(format!("{l}:{g}:{update}"));
                Ok(())
            }),
            persist: false,
        }
    }

    fn harness(calls: Arc<Mutex<Vec<String>>>) -> Harness<'static, App> {
        harness_with(fake(calls))
    }

    fn harness_with(backend: Backend) -> Harness<'static, App> {
        harness_shell(backend, Prefs::default(), Settings::default()).0
    }

    /// What the fake desktop saw and how it should behave. Nothing real is
    /// touched: no tray, no toast, no registry, no settings.json.
    #[derive(Default)]
    struct Desk {
        tray: bool,
        tooltip: String,
        toasts: Vec<String>,
        saved: Vec<Settings>,
        autostart: bool,
        minutes: u32,
        /// The taskbar refuses the icon; it stays pending until removed.
        fail_tray: bool,
        pending_icon: bool,
        fail_save: bool,
    }

    struct FakeShell(Arc<Mutex<Desk>>);

    impl Shell for FakeShell {
        fn show_tray(&mut self, on: bool, tooltip: &str) -> Result<(), String> {
            let mut d = self.0.lock().unwrap();
            d.pending_icon = on && d.fail_tray;
            if d.pending_icon {
                return Err("no taskbar".into());
            }
            d.tray = on;
            d.tooltip = tooltip.into();
            Ok(())
        }
        fn tray_exists(&self) -> bool {
            self.0.lock().unwrap().tray
        }
        fn set_tooltip(&mut self, tooltip: &str) {
            self.0.lock().unwrap().tooltip = tooltip.into();
        }
        fn toast(&mut self, body: &str) -> Result<(), String> {
            self.0.lock().unwrap().toasts.push(body.into());
            Ok(())
        }
        fn save_settings(&mut self, s: &Settings) -> Result<(), String> {
            let mut d = self.0.lock().unwrap();
            if d.fail_save {
                return Err("disk full".into());
            }
            d.saved.push(s.clone());
            Ok(())
        }
        fn autostart(&self) -> bool {
            self.0.lock().unwrap().autostart
        }
        fn set_autostart(&mut self, on: bool) -> Result<(), String> {
            self.0.lock().unwrap().autostart = on;
            Ok(())
        }
        fn local_minutes(&self) -> Option<u32> {
            Some(self.0.lock().unwrap().minutes)
        }
    }

    type DeskRef = Arc<Mutex<Desk>>;

    fn harness_shell(backend: Backend, prefs: Prefs, settings: Settings) -> (Harness<'static, App>, DeskRef, Sender<ShellEvent>) {
        harness_desk(backend, prefs, settings, Desk::default())
    }

    fn harness_desk(
        backend: Backend,
        prefs: Prefs,
        settings: Settings,
        desk: Desk,
    ) -> (Harness<'static, App>, DeskRef, Sender<ShellEvent>) {
        let desk = Arc::new(Mutex::new(desk));
        let (tx, events) = channel();
        let shell = ShellParts {
            shell: Box::new(FakeShell(desk.clone())),
            settings,
            events,
        };
        let app = App::new(backend, prefs, shell, Arc::new(|| {}));
        // Same order as eframe: logic (tick), then ui.
        let mut h = Harness::new_ui_state(
            |ui, app: &mut App| {
                app.tick();
                app.ui(ui);
            },
            app,
        );
        for _ in 0..200 {
            h.run_steps(1);
            if h.state().first_pass_done {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(h.state().first_pass_done, "fake refresh did not finish");
        h.run();
        (h, desk, tx)
    }

    /// Steps the UI until `done`, for results that arrive from worker threads.
    fn until(h: &mut Harness<'static, App>, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..400 {
            h.run_steps(1);
            if done(h.state()) {
                h.run();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    /// WCAG 2.x contrast ratio of two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f64 {
        let lum = |c: Color32| {
            let f = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_colours_reach_wcag_aa_on_their_backgrounds() {
        for (theme, weak) in WEAK_TEXT {
            let v = theme.default_visuals();
            for bg in [v.panel_fill, v.window_fill, v.extreme_bg_color] {
                assert!(contrast(weak, bg) >= 4.5, "weak text {theme:?} on {bg:?}: {}", contrast(weak, bg));
                assert!(contrast(error_text(v.dark_mode), bg) >= 4.5, "error text {theme:?} on {bg:?}");
            }
            for s in [
                UpdateStatus::UpdateAvailable,
                UpdateStatus::Updating,
                UpdateStatus::UpToDate,
                UpdateStatus::Unknown,
            ] {
                let (fill, text) = chip_colors(s, v.dark_mode);
                assert!(contrast(text, fill) >= 4.5, "chip {s:?} {theme:?}");
            }
        }
        // The app really uses them.
        let h = harness(Arc::default());
        for (theme, weak) in WEAK_TEXT {
            assert_eq!(h.ctx.style_of(theme).visuals.weak_text_color(), weak);
        }
    }

    type Games = Arc<Mutex<Vec<(&'static str, UpdateStatus)>>>;

    /// One Steam lane whose games the test changes between refreshes.
    fn changing(games: Games) -> Backend {
        Backend {
            ids: Arc::new(|| vec!["steam".into()]),
            fetch: Arc::new(move |_| {
                let list = games
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(n, s)| Game {
                        launcher: "steam",
                        id: n.to_string(),
                        name: n.to_string(),
                        status: *s,
                        ..Default::default()
                    })
                    .collect();
                Some(ProviderResult {
                    id: "steam",
                    name: "Steam",
                    games: list,
                    running: false,
                    can_launch: true,
                    can_update: true,
                    error: None,
                    notice: None,
                })
            }),
            action: Arc::new(|_, _, _| panic!("no action may start")),
            persist: false,
        }
    }

    fn refresh_and_wait(h: &mut Harness<'static, App>) {
        h.state_mut().refresh(false);
        until(h, "the refresh", |a| !a.refresher.busy());
    }

    /// Review r7 M2: a refresh must never leave focus on another game's button.
    #[test]
    fn focus_stays_on_the_same_games_button_when_the_list_changes() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("B", UpdateAvailable), ("C", UpToDate), ("D", UpToDate)]));
        let mut h = harness_with(changing(games.clone()));
        h.get_by_label("Launch C").focus();
        h.run();
        assert!(h.get_by_label("Launch C").is_focused());
        // B loses its Update and Ignore buttons, C gains them, A appears above.
        *games.lock().unwrap() = vec![("A", UpToDate), ("B", UpToDate), ("C", UpdateAvailable), ("D", UpToDate)];
        refresh_and_wait(&mut h);
        h.get_by_label("Launch A");
        assert!(h.get_by_label("Launch C").is_focused());
        // The focused game itself goes away: focus is dropped, not handed on.
        *games.lock().unwrap() = vec![("A", UpToDate), ("B", UpToDate), ("D", UpToDate)];
        refresh_and_wait(&mut h);
        assert!(h.query_by_label("Launch C").is_none());
        assert_eq!(h.ctx.memory(|m| m.focused()), None);
    }

    /// Review r7 M1: F5 while a lane retry is in flight runs once the retry is done.
    #[test]
    fn a_refresh_during_a_retry_is_not_lost_and_the_retry_result_is_spoken() {
        let (release, gate) = channel::<()>();
        let gate = Mutex::new(gate);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        let backend = Backend {
            ids: Arc::new(|| vec!["gog".into()]),
            fetch: Arc::new(move |_| {
                // Only the second read (the retry) waits for the test.
                if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                    gate.lock().unwrap().recv().unwrap();
                }
                Some(ProviderResult {
                    id: "gog",
                    name: "GOG Galaxy",
                    games: vec![],
                    running: false,
                    can_launch: true,
                    can_update: true,
                    error: Some("config locked".into()),
                    notice: None,
                })
            }),
            action: Arc::new(|_, _, _| panic!("no action may start")),
            persist: false,
        };
        let mut h = harness_with(backend);
        h.get_by_label("Retry GOG Galaxy").click();
        h.run();
        assert!(h.state().refresher.busy());
        h.key_press(Key::F5);
        h.run();
        assert!(!h.state().status_line.contains("Refreshing"), "nothing is being refreshed yet");
        let before = h.state().last_pass_started;
        release.send(()).unwrap();
        until(&mut h, "the queued pass", |a| !a.refresher.busy() && a.last_pass_started != before);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3, "first pass, retry, queued pass");
        assert!(h.state().status_line.starts_with("Refresh finished."), "{}", h.state().status_line);
        // A retry alone: the unchanged error is still spoken.
        h.get_by_label("Retry GOG Galaxy").click();
        h.run_steps(2);
        until(&mut h, "the retry", |a| !a.refresher.busy());
        assert_eq!(h.state().status_line, "GOG Galaxy: check failed again: config locked");
    }

    #[test]
    fn the_same_message_twice_still_changes_the_live_region() {
        let mut h = harness(Arc::default());
        h.state_mut().say("Report copied to the clipboard.");
        let first = h.state().status_line.clone();
        h.state_mut().say("Report copied to the clipboard.");
        assert_ne!(h.state().status_line, first);
        assert_eq!(h.state().status_line.trim(), first);
    }

    #[test]
    fn a_tools_window_is_announced_takes_focus_and_escape_returns_it() {
        let mut h = harness(Arc::default());
        h.get_by_label("Tools").click();
        h.run();
        h.get_by_label("Compare libraries…").click();
        h.run();
        assert!(h.state().status_line.contains("Compare libraries"), "{}", h.state().status_line);
        assert!(h.get_by_label("Library JSON from the other PC").is_focused());
        h.get_by_label("Library JSON from the other PC").type_text("nope");
        h.run();
        h.get_by_label("Compare").click();
        h.run();
        assert!(h.state().status_line.contains("not valid JSON"), "{}", h.state().status_line);
        h.key_press(Key::Escape);
        h.run();
        assert!(h.state().dialog.is_none());
        assert!(h.get_by_label("Tools").is_focused());
    }

    const NOTIFY: Settings = Settings { tray: true, notify: true };

    #[test]
    fn background_settings_have_names_and_change_only_what_was_saved() {
        let (mut h, desk, _tx) = harness_shell(fake(Arc::default()), Prefs::default(), Settings::default());
        h.get_by_label("Settings").click();
        h.run();
        let tray = "Show tray icon and keep running in the tray when closed";
        h.get_by_label(tray).click();
        h.run();
        assert!(desk.lock().unwrap().tray);
        assert_eq!(desk.lock().unwrap().saved, [Settings { tray: true, notify: false }]);
        // The tooltip starts from the real count, not from "unknown".
        assert_eq!(desk.lock().unwrap().tooltip, "LaunchPilot - 1 update available");
        h.get_by_label("Start with Windows (minimized to tray)").click();
        h.run();
        assert!(desk.lock().unwrap().autostart && h.state().autostart);
        h.get_by_label(tray).click();
        h.run();
        assert!(!desk.lock().unwrap().tray && !h.state().settings.tray);
        // A failed save leaves no icon behind and says why.
        desk.lock().unwrap().fail_save = true;
        h.get_by_label(tray).click();
        h.run();
        assert!(!desk.lock().unwrap().tray && !h.state().settings.tray);
        assert!(h.state().status_line.contains("disk full"));
        // A tray that cannot be built is not saved as on.
        desk.lock().unwrap().fail_save = false;
        desk.lock().unwrap().fail_tray = true;
        h.get_by_label(tray).click();
        h.run();
        assert!(!h.state().settings.tray);
        assert!(h.state().shell_error.contains("no taskbar"));
        assert!(
            !desk.lock().unwrap().pending_icon,
            "no icon may appear later for a setting that is off"
        );
        assert_eq!(desk.lock().unwrap().saved.len(), 2);
    }

    #[test]
    fn quiet_hours_need_notifications_and_a_valid_time() {
        let (mut h, _desk, _tx) = harness_shell(fake(Arc::default()), Prefs::default(), Settings::default());
        h.get_by_label("Settings").click();
        h.run();
        let quiet = "Quiet hours: no notifications between these times";
        h.get_by_label(quiet).click();
        h.run();
        assert!(!h.state().prefs.quiet_on, "disabled while notifications are off");
        h.get_by_label("Notify me when a new update is found").click();
        h.run();
        h.get_by_label(quiet).click();
        h.run();
        assert!(h.state().prefs.quiet_on);
        let field = "Quiet hours start, HH:MM";
        h.get_by_label(field).focus();
        h.run();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run();
        h.get_by_label(field).type_text("7:1");
        h.run();
        h.get_by_label_contains("Enter times as HH:MM");
        assert_eq!(h.state().prefs.quiet_from, "22:00", "an unfinished time is not stored");
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run();
        h.get_by_label(field).type_text("21:30");
        h.run();
        assert_eq!(h.state().prefs.quiet_from, "21:30");
        assert!(h.query_by_label_contains("Enter times as HH:MM").is_none());
    }

    #[test]
    fn closing_hides_only_into_a_tray_that_exists_and_quit_really_quits() {
        use egui::ViewportCommand as C;
        let (mut h, desk, tx) = harness_shell(fake(Arc::default()), Prefs::default(), NOTIFY);
        let app = h.state_mut();
        app.window_opened();
        assert_eq!(app.window_commands(false, true, false), []);
        assert_eq!(app.window_commands(false, true, true), [C::CancelClose, C::Visible(false)]);
        assert!(!app.window.shown);
        tx.send(ShellEvent::Toggle).unwrap();
        app.tick();
        assert_eq!(
            app.window_commands(false, false, false),
            [C::Visible(true), C::Minimized(false), C::Focus]
        );
        tx.send(ShellEvent::Toggle).unwrap();
        app.tick();
        assert_eq!(app.window_commands(false, true, false), [C::Visible(false)]);
        // The icon could not be created (or is off): closing closes.
        desk.lock().unwrap().tray = false;
        assert_eq!(app.window_commands(false, true, true), []);
        desk.lock().unwrap().tray = true;
        tx.send(ShellEvent::Quit).unwrap();
        app.tick();
        assert_eq!(app.window_commands(false, false, false), [C::Close]);
        assert!(!desk.lock().unwrap().tray, "no icon left behind");
        assert_eq!(app.window_commands(false, false, true), [], "Quit is not turned into hide");
    }

    #[test]
    fn a_refused_tray_icon_at_start_never_hides_the_window() {
        let desk = Desk {
            fail_tray: true,
            ..Default::default()
        };
        let (mut h, desk, _tx) = harness_desk(fake(Arc::default()), Prefs::default(), NOTIFY, desk);
        let app = h.state_mut();
        assert!(!app.tray_exists(), "main.rs opens the window for --minimized");
        app.window_opened();
        assert_eq!(app.window_commands(false, true, true), [], "closing closes, it does not hide");
        assert!(app.window.shown && app.shell_error.contains("no taskbar"));
        // The taskbar came up later and took the pending icon.
        assert!(desk.lock().unwrap().pending_icon);
        desk.lock().unwrap().tray = true;
        assert_eq!(app.window_commands(false, true, true).len(), 2);
        assert!(!app.window.shown);
    }

    #[test]
    fn a_hide_before_the_first_painted_frame_waits_for_it() {
        let (mut h, _desk, _tx) = harness_shell(fake(Arc::default()), Prefs::default(), NOTIFY);
        let app = h.state_mut();
        app.window_opened();
        app.window_request = Some(WindowRequest::Hide);
        app.metrics.frames = 0;
        assert_eq!(app.window_commands(false, true, false), []);
        assert!(app.window.shown);
        app.metrics.frames = 1;
        assert_eq!(app.window_commands(false, true, false), [egui::ViewportCommand::Visible(false)]);
    }

    #[test]
    fn exit_after_quits_even_with_the_tray_on() {
        use egui::ViewportCommand as C;
        let (mut h, desk, _tx) = harness_shell(fake(Arc::default()), Prefs::default(), NOTIFY);
        let app = h.state_mut();
        app.window_opened();
        app.exit_at = Some(Instant::now() + Duration::from_secs(3600));
        app.tick();
        assert_eq!(app.window_commands(false, true, false), []);
        app.exit_at = Some(Instant::now());
        assert!(app.next_wake() <= Duration::from_millis(50));
        app.tick();
        assert_eq!(app.window_commands(false, true, false), [C::Close]);
        assert_eq!(app.window_commands(false, true, true), [], "not turned into hide");
        assert!(!desk.lock().unwrap().tray);
    }

    #[test]
    fn a_minimized_window_is_opened_by_a_tray_click_not_hidden() {
        let (mut h, _desk, tx) = harness_shell(fake(Arc::default()), Prefs::default(), NOTIFY);
        let app = h.state_mut();
        app.window_opened();
        app.window_commands(true, false, false);
        tx.send(ShellEvent::Toggle).unwrap();
        app.tick();
        assert_eq!(app.take_window_request(), Some(WindowRequest::Show));
    }

    /// Harness whose window is hidden in the tray, with notifications on.
    fn hidden(games: &Games, prefs: Prefs, settings: Settings) -> (Harness<'static, App>, DeskRef) {
        let (h, desk, _tx) = harness_shell(changing(games.clone()), prefs, settings);
        (h, desk)
    }

    #[test]
    fn a_toast_names_only_updates_new_since_the_first_check() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpdateAvailable), ("B", UpToDate)]));
        let (mut h, desk) = hidden(&games, Prefs::default(), NOTIFY);
        assert!(desk.lock().unwrap().toasts.is_empty(), "starting the app never notifies");
        games.lock().unwrap()[1].1 = UpdateAvailable;
        refresh_and_wait(&mut h);
        refresh_and_wait(&mut h);
        assert_eq!(desk.lock().unwrap().toasts, ["B: update available"], "once, not on every refresh");
        assert_eq!(desk.lock().unwrap().tooltip, "LaunchPilot - 2 updates available");
    }

    #[test]
    fn no_toast_while_looking_at_the_window_or_with_notifications_off() {
        use UpdateStatus::*;
        for (settings, minimized, focused, expected) in [
            (NOTIFY, false, true, 0),
            (NOTIFY, false, false, 1),
            (NOTIFY, true, true, 1),
            (Settings { tray: true, notify: false }, false, false, 0),
        ] {
            let games: Games = Arc::new(Mutex::new(vec![("A", UpToDate)]));
            let (mut h, desk) = hidden(&games, Prefs::default(), settings);
            h.state_mut().window_opened();
            h.state_mut().window_commands(minimized, focused, false);
            games.lock().unwrap()[0].1 = UpdateAvailable;
            refresh_and_wait(&mut h);
            assert_eq!(
                desk.lock().unwrap().toasts.len(),
                expected,
                "minimized {minimized}, focused {focused}"
            );
        }
    }

    #[test]
    fn quiet_hours_hold_toasts_until_they_end_and_drop_what_is_no_longer_pending() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpToDate), ("B", UpToDate)]));
        let (mut h, desk) = hidden(
            &games,
            Prefs {
                quiet_on: true,
                ..Default::default()
            },
            NOTIFY,
        );
        desk.lock().unwrap().minutes = 23 * 60; // inside 22:00 to 08:00
        *games.lock().unwrap() = vec![("A", UpdateAvailable), ("B", UpdateAvailable)];
        refresh_and_wait(&mut h);
        assert!(desk.lock().unwrap().toasts.is_empty());
        games.lock().unwrap()[0].1 = UpToDate; // A was updated during the night
        desk.lock().unwrap().minutes = 8 * 60;
        refresh_and_wait(&mut h);
        assert_eq!(desk.lock().unwrap().toasts, ["B: update available"]);
        refresh_and_wait(&mut h);
        assert_eq!(desk.lock().unwrap().toasts.len(), 1);
    }

    #[test]
    fn a_held_toast_survives_a_failed_check_of_its_launcher() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpToDate)]));
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (inner, failing) = (changing(games.clone()), fail.clone());
        let fetch = inner.fetch.clone();
        let backend = Backend {
            // Epic is not installed: an absent launcher is no failed check.
            ids: Arc::new(|| vec!["steam".into(), "epic".into()]),
            fetch: Arc::new(move |id: &str| {
                let mut r = (id == "steam").then(|| fetch(id)).flatten()?;
                if failing.load(std::sync::atomic::Ordering::SeqCst) {
                    r.error = Some("config locked".into());
                }
                Some(r)
            }),
            ..inner
        };
        let quiet = Prefs {
            quiet_on: true,
            ..Default::default()
        };
        let (mut h, desk, _tx) = harness_shell(backend, quiet, NOTIFY);
        desk.lock().unwrap().minutes = 23 * 60;
        games.lock().unwrap()[0].1 = UpdateAvailable;
        refresh_and_wait(&mut h);
        // Quiet hours end, but this check fails.
        desk.lock().unwrap().minutes = 9 * 60;
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        refresh_and_wait(&mut h);
        assert!(desk.lock().unwrap().toasts.is_empty());
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        refresh_and_wait(&mut h);
        assert_eq!(desk.lock().unwrap().toasts, ["A: update available"]);
        assert!(h.state().held_toasts.is_empty());
    }

    #[test]
    fn tray_refresh_starts_a_pass_and_never_an_action() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let (mut h, _desk, tx) = harness_shell(fake(calls.clone()), Prefs::default(), NOTIFY);
        let before = h.state().last_pass_started;
        tx.send(ShellEvent::Refresh).unwrap();
        until(&mut h, "the tray refresh", |a| a.last_pass_started != before && !a.refresher.busy());
        assert_eq!(h.state().window_request, None, "the window stays as it is");
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn rows_buttons_and_failures_are_in_the_accessibility_tree() {
        let h = harness(Arc::default());
        h.get_by_label("Counter-Strike 2, Update available, Steam");
        h.get_by_label("Update Counter-Strike 2: asks Steam to verify it");
        h.get_by_label("Ignore this update of Counter-Strike 2");
        h.get_by_label("Launch Dota 2");
        h.get_by_label_contains("Check failed: config locked");
        h.get_by_label("Retry GOG Galaxy");
        assert!(h.query_by_label_contains("Epic").is_none(), "an absent launcher has no lane");
    }

    #[test]
    fn update_click_goes_through_the_backend_once_and_reports_what_was_done() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut h = harness(calls.clone());
        h.get_by_label("Update Counter-Strike 2: asks Steam to verify it").click();
        for _ in 0..100 {
            h.run_steps(1);
            if h.query_all_by_label_contains("Asked Steam to verify").next().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*calls.lock().unwrap(), ["steam:730:true"]);
        // Shown under the row and spoken once via the polite live status line
        // (accesskit_windows maps Live::Polite to UIA LiveSetting).
        use egui_kittest::kittest::NodeT;
        let live: Vec<_> = h
            .get_all_by_label_contains("Asked Steam to verify \"Counter-Strike 2\"")
            .map(|n| n.accesskit_node().live())
            .collect();
        assert_eq!(live.len(), 2, "row message + status line");
        assert!(live.contains(&egui::accesskit::Live::Polite), "{live:?}");
    }

    #[test]
    fn ignore_moves_the_update_out_of_the_counts_and_restore_brings_it_back() {
        let mut h = harness(Arc::default());
        h.get_by_label("2 games · 1 update");
        h.get_by_label("Ignore this update of Counter-Strike 2").click();
        h.run();
        assert!(h.state().prefs.ignored.contains_key("steam:730"));
        h.get_by_label("2 games · no updates");
        h.get_by_label("Stop ignoring Counter-Strike 2").click();
        h.run();
        assert!(h.state().prefs.ignored.is_empty());
    }

    #[test]
    fn search_and_status_chips_filter_rows() {
        let mut h = harness(Arc::default());
        h.get_by_label("Show Up to date").click();
        h.run();
        assert!(h.query_by_label("Counter-Strike 2, Update available, Steam").is_none());
        h.get_by_label("Dota 2, Up to date, Steam");
        h.get_by_label("Show All").click();
        h.get_by_label("Search games").focus();
        h.run();
        h.get_by_label("Search games").type_text("dota");
        h.run();
        assert!(h.query_by_label("Counter-Strike 2, Update available, Steam").is_none());
    }

    #[test]
    fn j_and_k_move_focus_between_lane_headers_and_rows() {
        let mut h = harness(Arc::default());
        h.key_press(Key::J);
        h.run();
        h.key_press(Key::J);
        h.run();
        let focused = h.state().stops.iter().position(|id| h.ctx.memory(|m| m.focused()) == Some(*id));
        assert_eq!(focused, Some(1), "second stop (first row) has focus");
        h.key_press(Key::K);
        h.run();
        let focused = h.state().stops.iter().position(|id| h.ctx.memory(|m| m.focused()) == Some(*id));
        assert_eq!(focused, Some(0));
        // From a button inside a row, j moves on from that row.
        h.get_by_label("Launch Counter-Strike 2").focus();
        h.run();
        h.key_press(Key::J);
        h.run();
        let dota = h.get_by_label("Dota 2, Up to date, Steam");
        assert!(dota.is_focused());
        // Focus on a toolbar control: single letters do nothing (WCAG 2.1.4).
        h.get_by_label("Copy report").focus();
        h.run();
        h.key_press(Key::J);
        h.run();
        assert!(h.get_by_label("Copy report").is_focused());
    }

    #[test]
    fn a_changed_filter_is_spoken_after_typing_pauses() {
        let mut h = harness(Arc::default());
        h.get_by_label("Show Up to date").click();
        h.run();
        assert!(h.query_by_label("1 game shown.").is_none(), "not before the pause");
        std::thread::sleep(FILTER_SAY_DELAY);
        h.run_steps(2);
        h.get_by_label("1 game shown.");
    }

    #[test]
    fn text_size_steps_stay_between_100_and_200_percent() {
        let mut h = harness(Arc::default());
        for _ in 0..10 {
            h.key_press_modifiers(Modifiers::COMMAND, Key::Equals);
            h.run();
        }
        assert_eq!(h.state().prefs.text_pct, 200);
        h.key_press_modifiers(Modifiers::COMMAND, Key::Num0);
        h.run();
        assert_eq!(h.state().prefs.text_pct, 100);
    }
}
