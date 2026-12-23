//! The egui window: per-launcher lanes, rows, refresh, settings, keyboard.
//! Behaviour follows src/main.ts v0.9.6; differences are marked `PORT:`.

use crate::prefs::{self, Prefs, SortMode, Theme, REFRESH_CHOICES, TEXT_STEPS};
use crate::refresh::{now_ms, Lane, LastGood, Refresher, PROVIDER_TIMEOUT};
use crate::view::{self, StatusFilter};
use eframe::egui::{self, Color32, Id, Key, Modifiers, RichText};
use launchpilot_core::commands::{self as core, ProviderResult};
use launchpilot_core::logic::{
    self, changes_text, count_pending, diff_pending, diff_snapshots, ignore_verdict, keep_failed_lanes, order_lanes, pending_label, plural,
    status_label, IgnoreVerdict, IgnoredEntry, PendingGame, SnapEntry, Snapshot, StoredSnapshot,
};
use launchpilot_core::providers::{Game, UpdateStatus};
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
    /// Newly found updates of the last pass (P3: toasts).
    pub fresh_updates: Vec<String>,
    row_msgs: HashMap<String, RowMsg>,
    busy_actions: BTreeSet<String>,
    action_tx: Sender<ActionDone>,
    action_rx: Receiver<ActionDone>,
    refresh_at: Option<Instant>,
    user_started: bool,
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
    load_tx: Sender<Loaded>,
    load_rx: Receiver<Loaded>,
    pub metrics: Metrics,
    ctx: Option<egui::Context>,
}

impl App {
    pub fn new(backend: Backend, prefs: Prefs, ctx: Option<egui::Context>) -> Self {
        let wake_ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(c) = &wake_ctx {
                c.request_repaint();
            }
        });
        let refresher = Refresher::new(backend.fetch.clone(), PROVIDER_TIMEOUT, wake);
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
            fresh_updates: Vec::new(),
            row_msgs: HashMap::new(),
            busy_actions: BTreeSet::new(),
            action_tx,
            action_rx,
            refresh_at: None,
            user_started: false,
            pending_before: 0,
            stops: Vec::new(),
            list_ids: HashMap::new(),
            filter_result: (0, String::new()),
            say_filter_at: None,
            focus_search: false,
            dialog: None,
            load_tx,
            load_rx,
            metrics: Metrics {
                start: Some(Instant::now()),
                ..Default::default()
            },
            ctx,
        };
        app.refresh(false);
        app
    }

    fn save_prefs(&mut self) {
        if !self.backend.persist {
            return;
        }
        if let Err(e) = prefs::save(&self.prefs) {
            self.status_line = format!("Settings could not be saved: {e}");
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
        if self.refresher.running() {
            self.refresher.start_pass(&[]); // queues one trailing pass
            return;
        }
        self.ids = (self.backend.ids)();
        for id in &self.ids {
            self.lanes.entry(id.clone()).or_insert(Lane::Loading);
        }
        self.user_started = user_started;
        self.pending_before = self.pending_counts().0;
        if user_started {
            self.status_line = "Refreshing launchers…".into();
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
        let lane = lane.inherit_last(prev);
        // Speak a failed check once, not on every refresh that still fails.
        if let Lane::Error {
            message, retrying: false, ..
        } = &lane
        {
            let same = matches!(prev, Some(Lane::Error { message: m, .. }) if m == message);
            if !same {
                self.status_line = format!("{}: check failed: {message}", self.label(&id));
            }
        }
        self.lanes.insert(id, lane);
    }

    /// Poll workers, timers and action results. Called every frame (also while hidden).
    pub fn tick(&mut self) {
        let polled = self.refresher.poll();
        for (id, lane) in polled.lanes {
            self.set_lane(id, lane);
        }
        if polled.pass_done || polled.retry_done {
            self.finish_pass(polled.pass_done);
        }
        if polled.pass_done && self.refresher.take_queued() {
            self.refresh(false);
        }
        while let Ok(done) = self.action_rx.try_recv() {
            self.busy_actions.remove(&done.key);
            // Spoken once through the live status line, as the web app's showRowMsg → announce().
            self.status_line = done.text.clone();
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
        self.row_msgs.retain(|_, m| m.until > Instant::now());
        self.poll_dialogs();
        if self.say_filter_at.is_some_and(|t| Instant::now() >= t) {
            self.say_filter_at = None;
            self.status_line = logic::filter_announcement(self.filter_result.0, self.filtering(), &self.filter_result.1);
        }
        if self.refresh_at.is_some_and(|t| Instant::now() >= t) {
            self.refresh_at = None;
            self.refresh(false);
        }
        if self.prefs.refresh_minutes > 0 && !self.refresher.running() {
            let due = Duration::from_secs(u64::from(self.prefs.refresh_minutes) * 60);
            if self.last_pass_started.is_some_and(|t| t.elapsed() >= due) {
                self.refresh(false);
            }
        }
    }

    /// When the UI must wake up again without input (timeouts, timers, row messages).
    pub fn next_wake(&self) -> Duration {
        let mut d = Duration::from_secs(60);
        if let Some(t) = self.refresher.next_deadline() {
            d = d.min(t);
        }
        for t in [self.refresh_at, self.say_filter_at].into_iter().flatten() {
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
        // Notification baseline (toasts are P3; the baseline is kept now).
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
        self.fresh_updates = fresh;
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
            self.status_line = format!(
                "Refresh finished. {}, {}.{}",
                plural(games, "game"),
                if label.is_empty() { "no updates" } else { &label },
                if changed.is_empty() {
                    String::new()
                } else {
                    format!(" Changed: {changed}.")
                }
            );
        } else if !changed.is_empty() || available != self.pending_before {
            self.status_line = if changed.is_empty() {
                format!("{}.", if label.is_empty() { "No updates".into() } else { label })
            } else {
                format!("Changed: {changed}.")
            };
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
        let (tx, action, ctx) = (self.action_tx.clone(), self.backend.action.clone(), self.ctx.clone());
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
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(&launcher, &id, update)))
                .unwrap_or_else(|_| Err("internal error".into()));
            let _ = done_tx.send(r);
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
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    // ------------------------------------------------------------ UI
    pub fn apply_look(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.prefs.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
        });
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
        self.tick();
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
        ctx.request_repaint_after(self.next_wake());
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
                self.status_line = "Report copied to the clipboard.".into();
            }
            self.tools_menu(ui);
            let settings = ui.selectable_label(self.settings_open, "Settings");
            if settings.clicked() {
                self.settings_open = !self.settings_open;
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
        // Polite live region: AccessKit raises UIA LiveRegionChanged for it.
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
                        let b = retry_button(ui, *retrying, &name);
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
                    let b = retry_button(ui, retrying, &name);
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
        ui.horizontal_wrapped(|ui| {
            status_chip(ui, g);
            // The row's focus stop (j/k); its accessible name summarises the row.
            let row = ui.add(egui::Button::selectable(false, RichText::new(&g.name).strong()).frame(false));
            let summary = format!("{}, {}, {}", g.name, status_label(g.status), launcher_name);
            row.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, &summary));
            if row.gained_focus() {
                row.scroll_to_me(None);
            }
            stops.push(row.id);
            if ignored {
                ui.weak("Ignored").on_hover_text("Left out of the counts, notifications and Update all");
            }
            if let Some(s) = view::size_text(g) {
                ui.weak(s);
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
            }
            if !ignored && !stale && g.status == UpdateStatus::UpdateAvailable {
                let b = ui.button("Ignore").on_hover_text("Leave this update out of the counts, notifications and Update all. It ends when the game is next seen up to date or on a new build.");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Ignore this update of {}", g.name)));
                buttons.push(b.id);
                if b.clicked() {
                    self.prefs.ignored.insert(key.clone(), IgnoredEntry { label: format!("{} ({launcher_name})", g.name), build: g.installed_build.clone() });
                    self.status_line = format!("Ignoring this update of \"{}\". Restore it in the lane or in Settings.", g.name);
                    self.save_prefs();
                }
            }
            if ignored {
                let b = ui.button("Restore");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Stop ignoring {}", g.name)));
                buttons.push(b.id);
                if b.clicked() {
                    self.prefs.ignored.remove(&key);
                    self.save_prefs();
                }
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
    if ui.visuals().dark_mode {
        Color32::from_rgb(255, 140, 130)
    } else {
        Color32::from_rgb(170, 20, 20)
    }
}

fn retry_button(ui: &mut egui::Ui, retrying: bool, name: &str) -> egui::Response {
    let b = ui.add_enabled(!retrying, egui::Button::new(if retrying { "Retrying…" } else { "Retry" }));
    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !retrying, format!("Retry {name}")));
    b
}

/// Status chip. Colours keep at least 4.5:1 text contrast on their fill in
/// both themes (UNVERIFIED by a contrast tool; picked from the web palette).
fn status_chip(ui: &mut egui::Ui, g: &Game) {
    let dark = ui.visuals().dark_mode;
    let (fill, text) = match (g.status, dark) {
        (UpdateStatus::UpdateAvailable, false) => (Color32::from_rgb(255, 214, 153), Color32::from_rgb(90, 50, 0)),
        (UpdateStatus::UpdateAvailable, true) => (Color32::from_rgb(110, 70, 10), Color32::from_rgb(255, 224, 180)),
        (UpdateStatus::Updating, false) => (Color32::from_rgb(200, 222, 255), Color32::from_rgb(10, 50, 120)),
        (UpdateStatus::Updating, true) => (Color32::from_rgb(25, 60, 110), Color32::from_rgb(210, 228, 255)),
        (UpdateStatus::UpToDate, false) => (Color32::from_rgb(205, 238, 212), Color32::from_rgb(15, 80, 35)),
        (UpdateStatus::UpToDate, true) => (Color32::from_rgb(25, 80, 45), Color32::from_rgb(205, 240, 215)),
        (UpdateStatus::Unknown, false) => (Color32::from_rgb(228, 228, 232), Color32::from_rgb(55, 55, 60)),
        (UpdateStatus::Unknown, true) => (Color32::from_rgb(60, 60, 66), Color32::from_rgb(225, 225, 230)),
    };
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
                }),
                "gog" => Some(ProviderResult {
                    id: "gog",
                    name: "GOG Galaxy",
                    games: vec![],
                    running: false,
                    can_launch: true,
                    can_update: true,
                    error: Some("config locked".into()),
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
        let app = App::new(fake(calls), Prefs::default(), None);
        let mut h = Harness::new_ui_state(|ui, app: &mut App| app.ui(ui), app);
        for _ in 0..200 {
            h.run_steps(1);
            if h.state().first_pass_done {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(h.state().first_pass_done, "fake refresh did not finish");
        h.run();
        h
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
