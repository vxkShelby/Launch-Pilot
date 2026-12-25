//! The egui window: per-launcher lanes, rows, refresh, settings, keyboard.
//! Behaviour follows src/main.ts v0.9.7; differences are marked `PORT:`.

use crate::contrast::{self, Palette};
use crate::prefs::{self, Prefs, SortMode, Theme, REFRESH_CHOICES, TEXT_STEPS};
use crate::refresh::{now_ms, Lane, Refresher, PROVIDER_TIMEOUT};
use crate::shell::{Shell, ShellEvent, ShellParts};
use crate::view::{self, StatusFilter};
use eframe::egui::{self, Color32, Id, Key, Modifiers, RichText};
use launchpilot_core::commands::{self as core, IconPixels, PendingItem, ProviderResult, SpaceReport};
use launchpilot_core::leftovers::Leftover;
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
mod list;
mod self_update;
mod update_all;
use dialogs::{Dialog, Loaded};
use list::{DrawnRow, Icons, Stops};
use self_update::{CheckUpdate, InstallUpdate, SelfUpdate};
use update_all::{AllMsg, UpdateAll};

/// Same as `ACTION_TIMEOUT_MS` in main.ts.
const ACTION_TIMEOUT: Duration = Duration::from_secs(30);
/// Speak a changed filter once typing pauses (main.ts `sayFilter`).
const FILTER_SAY_DELAY: Duration = Duration::from_millis(500);
/// How long a message stays in the live region (web `announce`).
const SAID_FOR: Duration = Duration::from_secs(10);
/// Lanes and rows stay still this long after input in the list, and this long
/// after the pointer last moved over it (web `REORDER_QUIET_MS`, `POINTER_HOLD_MS`).
const INPUT_HOLD: Duration = Duration::from_secs(1);
const POINTER_HOLD: Duration = Duration::from_secs(15);
/// Toasts held back by quiet hours are looked at again this often.
const HELD_TOASTS_EVERY: Duration = Duration::from_secs(60);
/// Secondary text per theme. egui's default (text colour at 60 % alpha) is
/// under 3:1; these are at least 4.5:1 on the panel (WCAG 1.4.3, tested below).
const WEAK_TEXT: [(egui::Theme, Color32); 2] = [
    (egui::Theme::Dark, Color32::from_gray(165)),
    (egui::Theme::Light, Color32::from_gray(85)),
];

pub type Fetch = Arc<dyn Fn(&str) -> Option<ProviderResult> + Send + Sync>;
pub type Action = Arc<dyn Fn(&str, &str, bool) -> Result<(), String> + Send + Sync>;

pub type ReadIcon = Arc<dyn Fn(&str, Option<&str>) -> Option<IconPixels> + Send + Sync>;
pub type Space = Arc<dyn Fn(&[PendingItem]) -> SpaceReport + Send + Sync>;

/// How the app gets its data and starts actions. Tests and `--demo` swap in
/// fakes, so nothing real is ever started from a test.
pub struct Backend {
    pub ids: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub fetch: Fetch,
    /// (launcher, game id, is_update) -> Ok / user-showable error.
    pub action: Action,
    /// (launcher, game id or None for the launcher itself).
    pub icon: ReadIcon,
    pub space: Space,
    pub leftovers: Arc<dyn Fn() -> Vec<Leftover> + Send + Sync>,
    /// Is there a newer LaunchPilot?
    pub check_update: CheckUpdate,
    /// `None`: this build only tells about it.
    pub install: Option<InstallUpdate>,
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
            icon: Arc::new(|l, g| g.map_or_else(|| core::launcher_icon(l), |g| core::game_icon(l, g))),
            space: Arc::new(core::update_space),
            leftovers: Arc::new(launchpilot_core::leftovers::find),
            check_update: Arc::new(crate::updater::check),
            install: self_update::real_install(),
            persist: true,
        }
    }

    /// Reads and starts nothing; the base of `--demo` and of the tests.
    pub fn offline() -> Self {
        Backend {
            ids: Arc::new(Vec::new),
            fetch: Arc::new(|_| None),
            action: Arc::new(|_, _, _| Ok(())),
            icon: Arc::new(|_, _| None),
            space: Arc::new(|_| SpaceReport {
                drives: Vec::new(),
                unplaced: 0,
            }),
            leftovers: Arc::new(Vec::new),
            check_update: Arc::new(|| Ok(None)),
            install: None,
            persist: false,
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

/// One message of the live region.
struct Said {
    /// Its own id, so the same sentence twice is spoken twice.
    n: u64,
    text: String,
    until: Instant,
}

/// What a button asks a launcher to do.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Update,
    Launch,
    /// Open a launcher whose games are not listed.
    Open,
}

struct ActionDone {
    key: String,
    /// Empty: worked, nothing to say (the game or launcher is starting).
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
    /// What the list shows: `lanes`, except for answers held back in `unpainted`
    /// while the user points at or types in the list.
    shown: BTreeMap<String, Lane>,
    shown_order: Vec<String>,
    unpainted: BTreeSet<String>,
    /// Game key -> how its row was last drawn.
    drawn_rows: HashMap<String, DrawnRow>,
    drawn_compact: bool,
    list_input_at: Option<Instant>,
    list_pointer_at: Option<Instant>,
    list_rect: egui::Rect,
    /// Launchers read successfully since the last `prune_ignored`.
    fresh_reads: BTreeSet<String>,
    open_state: HashMap<String, bool>,
    /// Open state of a lane's "up to date" part, once the user chose.
    rest_open: HashMap<String, bool>,
    icons: Icons,
    query: String,
    filter: StatusFilter,
    /// Polite live region: every message is its own line, so none replaces
    /// one that is still waiting to be spoken.
    said: Vec<Said>,
    said_count: u64,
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
    toasts_checked: Instant,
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
    /// Lane headers and rows of the last frame, for the list keys.
    stops: Stops,
    /// Focus the first button of this game's row, else its lane header
    /// (launcher, game key), in the next frame.
    focus_next: Option<(String, String)>,
    focus_now: Option<(String, String)>,
    /// Focus of the last frame, to scroll to it when it moves.
    last_focus: Option<Id>,
    /// Matching rows and empty-state sentence of the last frame.
    filter_result: (usize, String),
    /// When to speak the filter result (typing has paused).
    say_filter_at: Option<Instant>,
    focus_search: bool,
    search_focused: bool,
    refresh_btn: Option<Id>,
    settings_btn: Option<Id>,
    update_all_btn: Option<Id>,
    dialog: Option<Dialog>,
    /// The dialog that Update all from the tray covered.
    under: Option<Dialog>,
    /// Counts opened dialogs: a late answer must not fill a newer one.
    dialog_seq: u64,
    load_deadline: Option<Instant>,
    /// Name of the control that gets focus in the open dialog.
    dialog_focus: Option<&'static str>,
    /// Gets focus back when the last dialog closes.
    return_to: Option<Id>,
    /// Gets focus as soon as egui has let go of the closed dialog.
    focus_back: Option<Id>,
    /// Buttons under the scrolling part of the dialog.
    dialog_actions: Vec<Id>,
    /// Text pasted into "Compare with another PC".
    compare_text: String,
    update_all: Option<UpdateAll>,
    self_update: SelfUpdate,
    all_tx: Sender<AllMsg>,
    all_rx: Receiver<AllMsg>,
    load_tx: Sender<(u64, Loaded)>,
    load_rx: Receiver<(u64, Loaded)>,
    pub metrics: Metrics,
    /// The Windows contrast theme in use, if any; main.rs keeps it current.
    pub contrast: contrast::Current,
    /// What `apply_look` last set.
    look: Option<Option<Palette>>,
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
        let (all_tx, all_rx) = channel();
        let icons = Icons::new(backend.icon.clone(), wake.clone());
        let mut app = App {
            backend,
            refresher,
            prefs,
            ids: Vec::new(),
            lanes: BTreeMap::new(),
            shown: BTreeMap::new(),
            shown_order: Vec::new(),
            unpainted: BTreeSet::new(),
            drawn_rows: HashMap::new(),
            drawn_compact: false,
            list_input_at: None,
            list_pointer_at: None,
            list_rect: egui::Rect::NOTHING,
            fresh_reads: BTreeSet::new(),
            open_state: HashMap::new(),
            rest_open: HashMap::new(),
            icons,
            query: String::new(),
            filter: StatusFilter::All,
            said: Vec::new(),
            said_count: 0,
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
            toasts_checked: Instant::now(),
            tray_count: None,
            row_msgs: HashMap::new(),
            busy_actions: BTreeSet::new(),
            action_tx,
            action_rx,
            refresh_at: None,
            user_started: false,
            queued_by_user: false,
            pending_before: 0,
            stops: Stops::default(),
            focus_next: None,
            focus_now: None,
            last_focus: None,
            filter_result: (0, String::new()),
            say_filter_at: None,
            focus_search: false,
            search_focused: false,
            refresh_btn: None,
            settings_btn: None,
            update_all_btn: None,
            dialog: None,
            under: None,
            dialog_seq: 0,
            load_deadline: None,
            dialog_focus: None,
            return_to: None,
            focus_back: None,
            dialog_actions: Vec::new(),
            compare_text: String::new(),
            update_all: None,
            self_update: SelfUpdate::default(),
            all_tx,
            all_rx,
            load_tx,
            load_rx,
            metrics: Metrics {
                start: Some(Instant::now()),
                ..Default::default()
            },
            contrast: Default::default(),
            look: None,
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
        app.check_self_update();
        app
    }

    /// Puts `text` in the polite live region for a while.
    fn say(&mut self, text: impl Into<String>) {
        self.say_for(text, SAID_FOR);
    }

    fn say_for(&mut self, text: impl Into<String>, time: Duration) {
        self.said_count += 1;
        self.said.push(Said {
            n: self.said_count,
            text: text.into(),
            until: Instant::now() + time,
        });
    }

    /// Draws the messages: in the open dialog, else in the bottom bar. Each keeps
    /// its id in both places. That accesskit_windows raises UIA LiveRegionChanged
    /// for a new one is from its source, not observed with a screen reader.
    fn said_ui(&self, ui: &mut egui::Ui) {
        for m in &self.said {
            let scope = egui::UiBuilder::new().scope_id(Id::unique(("said", m.n)));
            ui.scope_builder(scope, |ui| live_label(ui, &m.text));
        }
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
        let known = view::launcher_label(id);
        match self.lanes.get(id) {
            _ if known != id => known.into(),
            Some(Lane::Error { name, last: None, .. }) => name.clone(),
            Some(l) => l.result().map_or(id, |r| r.name).into(),
            None => id.into(),
        }
    }

    fn failed_names(&self) -> Vec<String> {
        let failed = |id: &&String| matches!(self.lanes.get(*id), Some(Lane::Error { .. }));
        self.ids.iter().filter(failed).map(|id| self.label(id)).collect()
    }

    // ------------------------------------------------------------ refresh
    pub fn refresh(&mut self, user_started: bool) {
        if self.update_all.is_some() {
            return; // it refreshes when it has finished
        }
        if self.refresher.busy() {
            self.refresher.start_pass(&[]); // queues one trailing pass
            self.queued_by_user |= user_started;
            return;
        }
        self.ids = (self.backend.ids)();
        for id in &self.ids {
            self.lanes.entry(id.clone()).or_insert(Lane::Loading);
            self.shown.entry(id.clone()).or_insert(Lane::Loading);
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
            self.paint(id);
        }
    }

    fn set_lane(&mut self, id: String, lane: Lane) {
        let prev = self.lanes.get(&id);
        let first = matches!(prev, None | Some(Lane::Loading));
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
        // A refresh result waits while the user is in the list; an answer to the
        // user's own retry, or the first one, does not.
        let hold = !retried && !first && !self.hold().is_zero();
        let mut lane = lane;
        if let Some(r) = lane.result_mut() {
            r.games.sort_by(|a, b| view::compare_games(a, b, self.prefs.sort));
        }
        if matches!(lane, Lane::Ok { .. }) {
            self.fresh_reads.insert(id.clone());
        }
        self.lanes.insert(id.clone(), lane);
        if hold {
            self.unpainted.insert(id);
        } else {
            self.paint(&id);
        }
    }

    /// How long lanes and rows must still stay where they are.
    fn hold(&self) -> Duration {
        let left = |t: Option<Instant>, d: Duration| t.map_or(Duration::ZERO, |t| d.saturating_sub(t.elapsed()));
        left(self.list_input_at, INPUT_HOLD).max(left(self.list_pointer_at, POINTER_HOLD))
    }

    fn paint(&mut self, id: &str) {
        self.unpainted.remove(id);
        if let Some(l) = self.lanes.get(id) {
            self.shown.insert(id.to_string(), l.clone());
        }
    }

    fn sort_games(&mut self) {
        for l in self.lanes.values_mut().chain(self.shown.values_mut()) {
            if let Some(r) = l.result_mut() {
                r.games.sort_by(|a, b| view::compare_games(a, b, self.prefs.sort));
            }
        }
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
            if done.text.is_empty() {
                continue;
            }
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
                ShellEvent::UpdateAll => {
                    self.window_request = Some(WindowRequest::Show);
                    self.update_all_from_tray();
                }
                ShellEvent::Quit => self.window_request = Some(WindowRequest::Quit),
            }
        }
        self.row_msgs.retain(|_, m| m.until > Instant::now());
        self.said.retain(|m| m.until > Instant::now());
        self.poll_dialogs();
        self.poll_update_all();
        self.poll_self_update();
        if !self.held_toasts.is_empty() && self.toasts_checked.elapsed() >= HELD_TOASTS_EVERY {
            self.send_toasts(Vec::new());
        }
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
                self.check_self_update();
            }
        }
        // Also follows Ignore and Restore, not only refreshes.
        let pending = self.tray_pending();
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
        self.toasts_checked = Instant::now();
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
        for t in self.said.iter().map(|m| m.until).chain(self.load_deadline) {
            d = d.min(t.saturating_duration_since(Instant::now()));
        }
        let hold = self.hold();
        if !hold.is_zero() {
            d = d.min(hold + Duration::from_millis(20));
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

    /// Games that are not ignored, of the launchers read successfully.
    fn visible_games(&self) -> impl Iterator<Item = &Game> {
        self.ok_results()
            .flat_map(|(_, r)| &r.games)
            .filter(|g| !self.is_ignored(&view::game_key(g)))
    }

    /// (update available, updating) over `visible_games`.
    fn pending_counts(&self) -> (usize, usize) {
        count_pending(self.visible_games().map(|g| g.status))
    }

    /// The tray also counts the last good list of launchers whose check failed (review R4 L7).
    fn tray_pending(&self) -> usize {
        self.lanes
            .values()
            .filter_map(Lane::result)
            .flat_map(|r| &r.games)
            .filter(|g| g.status == UpdateStatus::UpdateAvailable && !self.is_ignored(&view::game_key(g)))
            .count()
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
        let games = self.visible_games().count();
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
            // Only a new read counts: a retry of another launcher is not one (review r7 L7).
            if !self.fresh_reads.contains(&launcher) {
                continue;
            }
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
        self.fresh_reads.clear();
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
    fn run_action(&mut self, game: &Game, launcher_name: &str, ask: Ask) {
        let key = view::game_key(game);
        if !self.busy_actions.insert(key.clone()) {
            return;
        }
        let (tx, action, wake) = (self.action_tx.clone(), self.backend.action.clone(), self.wake.clone());
        let (launcher, id, ok_text) = (
            game.launcher.to_string(),
            game.id.clone(),
            view::update_sent_text(game, launcher_name),
        );
        let failed = match ask {
            Ask::Update => "Update",
            Ask::Launch => "Launch",
            Ask::Open => "Open",
        };
        let done = move |key, r: Result<(), String>| ActionDone {
            key,
            is_error: r.is_err(),
            refresh_later: ask == Ask::Update && r.is_ok(),
            text: match r {
                Ok(()) if ask == Ask::Update => ok_text.clone(),
                Ok(()) => String::new(),
                Err(e) => format!("{failed} failed: {e}"),
            },
        };
        let (worker, worker_key) = (done.clone(), key.clone());
        let started = spawn(move || {
            let r = act(&action, &launcher, &id, ask != Ask::Launch);
            let _ = tx.send(worker(worker_key, r));
            wake();
        });
        if let Err(e) = started {
            let _ = self.action_tx.send(done(key, Err(e)));
        }
    }

    // ------------------------------------------------------------ UI
    pub fn apply_look(&mut self, ctx: &egui::Context) {
        ctx.set_theme(match self.prefs.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
        });
        let contrast = self.contrast.lock().map_or(None, |c| *c);
        if self.look != Some(contrast) {
            self.look = Some(contrast);
            contrast::set(ctx, contrast);
            ctx.request_repaint(); // this frame's `Ui` still has the old style
            for (theme, weak) in WEAK_TEXT {
                ctx.style_mut_of(theme, |s| {
                    s.spacing.scroll = Default::default();
                    if let Some(p) = contrast {
                        s.visuals = p.visuals();
                        // The scroll bar must not fade into the background.
                        s.spacing.scroll.dormant_handle_opacity = 1.0;
                        s.spacing.scroll.active_handle_opacity = 1.0;
                        s.spacing.scroll.interact_handle_opacity = 1.0;
                    } else {
                        s.visuals = theme.default_visuals();
                        s.visuals.weak_text_color = Some(weak);
                    }
                });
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
        self.say(format!("Text size {}%", self.prefs.text_pct));
        self.save_prefs();
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.text_edit_focused();
        let modal = self.dialog.is_some();
        let popup = egui::Popup::is_any_open(ctx);
        let (refresh, find, zoom, reset, escape) = ctx.input_mut(|i| {
            // A held key acts once: egui takes every repeat for a new press, and
            // focus may be on another button (Launch, Continue) by then.
            i.events.retain(|e| {
                let egui::Event::Key {
                    key,
                    repeat: true,
                    pressed: true,
                    modifiers,
                    ..
                } = e
                else {
                    return true;
                };
                match key {
                    Key::F5 => false,
                    Key::R => !modifiers.command,
                    Key::Enter | Key::Space => typing,
                    _ => true,
                }
            });
            let wheel: f32 = i
                .events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { delta, modifiers, .. } if modifiers.command => delta.y,
                    _ => 0.0,
                })
                .sum();
            let bigger = i.consume_key(Modifiers::COMMAND, Key::Equals) || i.consume_key(Modifiers::COMMAND, Key::Plus) || wheel > 0.0;
            let smaller = i.consume_key(Modifiers::COMMAND, Key::Minus) || wheel < 0.0;
            (
                i.consume_key(Modifiers::NONE, Key::F5) || i.consume_key(Modifiers::COMMAND, Key::R),
                i.consume_key(Modifiers::COMMAND, Key::F),
                i32::from(bigger) - i32::from(smaller),
                i.consume_key(Modifiers::COMMAND, Key::Num0),
                !modal && !popup && i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if zoom != 0 || reset {
            self.step_text(if reset { 0 } else { zoom });
        }
        if modal {
            return;
        }
        if refresh {
            self.refresh(true);
        }
        if find {
            self.focus_search = true;
        }
        if escape && !self.query.is_empty() {
            self.query.clear();
            self.say_filter_at = Some(Instant::now() + FILTER_SAY_DELAY);
            // Escape also took the focus out of the box.
            self.focus_search |= self.search_focused;
        }
        if typing || popup {
            return;
        }
        let focused = ctx.memory(|m| m.focused());
        let at = focused.and_then(|f| self.stops.at.get(&f).copied());
        if let (Some(f), Some(_)) = (focused, at) {
            // Else egui moves focus to the widget above or below, a button too.
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    f,
                    egui::EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        let applies = |letter| logic::list_key_applies(letter, at.is_some(), focused.is_none(), self.prefs.single_keys);
        let (letters, arrows) = (applies(true), applies(false));
        let (down, up) = ctx.input_mut(|i| {
            let mut key =
                |letter, arrow| (letters && i.consume_key(Modifiers::NONE, letter)) || (arrows && i.consume_key(Modifiers::NONE, arrow));
            (key(Key::J, Key::ArrowDown), key(Key::K, Key::ArrowUp))
        });
        let last = self.stops.order.len().saturating_sub(1);
        if (down || up) && !self.stops.order.is_empty() {
            let next = match at.flatten() {
                None if down => 0,
                None => last,
                Some(i) if down => (i + 1).min(last),
                Some(i) => i.saturating_sub(1),
            };
            let id = self.stops.order[next];
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    /// Notes input in the list (see `hold`).
    fn watch_list_input(&mut self, ctx: &egui::Context) {
        let in_list = ctx.memory(|m| m.focused()).is_some_and(|f| self.stops.at.contains_key(&f));
        let (over, moved, pressed, key) = ctx.input(|i| {
            let key = i
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if *key != Key::F5 && !modifiers.command));
            (
                i.pointer.hover_pos().is_some_and(|p| self.list_rect.contains(p)),
                i.pointer.delta() != egui::Vec2::ZERO,
                i.pointer.any_pressed(),
                key,
            )
        });
        let over = over && self.dialog.is_none();
        if (over && pressed) || (in_list && key) {
            self.list_input_at = Some(Instant::now());
        }
        if !over {
            self.list_pointer_at = None;
        } else if moved || self.list_pointer_at.is_none() {
            self.list_pointer_at = Some(Instant::now());
        }
    }

    /// Scrolls to the focused widget when focus has just moved into this scroll area.
    fn follow_focus(&mut self, ui: &mut egui::Ui, inside: impl Fn(&Self, Id) -> bool) {
        let focused = ui.memory(|m| m.focused());
        if focused == self.last_focus {
            return;
        }
        self.last_focus = focused;
        if let Some(r) = focused.filter(|f| inside(self, *f)).and_then(|f| ui.ctx().read_response(f)) {
            ui.scroll_to_rect(r.rect, None);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let t0 = Instant::now();
        let ctx = ui.ctx().clone();
        self.apply_look(&ctx);
        self.watch_list_input(&ctx);
        self.handle_keys(&ctx);
        self.icons.poll(&ctx);
        if self.hold().is_zero() {
            for id in std::mem::take(&mut self.unpainted) {
                self.paint(&id);
            }
            self.shown_order = order_lanes(&self.ids, |id| self.lane_rank(id), &self.prefs.lane_order, self.prefs.urgent_first);
        }
        self.focus_now = self.focus_next.take();
        // For one more frame egui drops focus from everything outside the closed dialog.
        if self.focus_back.is_some() && self.dialog.is_none() {
            if ctx.memory(|m| m.top_modal_layer().is_none()) {
                ctx.memory_mut(|m| m.request_focus(self.focus_back.take().unwrap()));
            } else {
                ctx.request_repaint();
            }
        }
        let modal = self.dialog.is_some();
        if modal {
            // egui keeps pointer and keyboard inside the dialog; this also takes
            // everything behind it away from screen readers (an inert background).
            ctx.accesskit_node_builder(ui.unique_id(), |n| n.set_hidden());
        }
        let compact = self.prefs.compact;
        if self.drawn_compact != compact {
            self.drawn_compact = compact;
            self.drawn_rows.clear();
        }
        if compact {
            ui.spacing_mut().item_spacing.y = 1.0;
        }

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        let mut rows = 0;
        self.list_rect = egui::CentralPanel::default()
            .show(ui, |ui| {
                if compact {
                    ui.spacing_mut().item_spacing.y = 1.0;
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    rows = self.list_ui(ui);
                    if !modal {
                        self.follow_focus(ui, |a, id| a.stops.at.contains_key(&id));
                    }
                });
            })
            .response
            .rect;
        self.dialogs_ui(&ctx);
        focus_ring(&ctx);
        if self.focus_next.is_some() {
            ctx.request_repaint();
        }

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
            ui.weak(concat!("v", env!("CARGO_PKG_VERSION"), " (native preview)"));
            self.stats_ui(ui);
            // Every optional widget uses up one automatic id when absent, so the
            // ids (and the focus) of the others do not move.
            let updatable = self.updatable().count();
            if updatable > 0 || self.update_all.is_some() {
                let (text, name) = match &self.update_all {
                    Some(u) => (u.progress(), u.progress()),
                    None => (
                        format!("Update all ({updatable})"),
                        format!("Update all, {}", plural(updatable, "game")),
                    ),
                };
                let idle = self.update_all.is_none() && !self.self_update.installing;
                let b = add_button(ui, idle, egui::Button::new(text));
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, &name));
                self.update_all_btn = Some(b.id);
                if b.clicked() {
                    self.confirm_update_all("");
                }
            } else {
                ui.skip_ahead_auto_ids(1);
                // Focus must not disappear with the button.
                if let (Some(gone), Some(refresh)) = (self.update_all_btn.take(), self.refresh_btn) {
                    ui.memory_mut(|m| {
                        if m.focused() == Some(gone) {
                            m.request_focus(refresh);
                        }
                    });
                }
            }
            // Always enabled: a press during a check queues one more.
            let refresh = ui.button("Refresh").on_hover_text("Re-read every launcher (F5 or Ctrl+R)");
            self.refresh_btn = Some(refresh.id);
            if refresh.clicked() {
                self.refresh(true);
            }
            let settings = ui.button("Settings");
            self.settings_btn = Some(settings.id);
            if settings.clicked() {
                self.return_to = Some(settings.id);
                self.open_settings("first");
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
            self.search_focused = search.has_focus();
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
                use egui::text::{CCursor, CCursorRange};
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), search.id).unwrap_or_default();
                let all = CCursorRange::two(CCursor::new(0), CCursor::new(self.query.chars().count()));
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), search.id);
            }
            for (f, name) in StatusFilter::ALL {
                let on = self.filter == f;
                let r = ui.selectable_label(on, name);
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
                self.sort_games();
                self.save_prefs();
            }
            if ui
                .button("Copy report")
                .on_hover_text("Copy a text report of the list below to the clipboard")
                .clicked()
            {
                self.copy_report(ui.ctx());
            }
        });
        self.self_update_ui(ui);
        if !self.changes_line.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.changes_line);
                let b = ui.small_button("Dismiss");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Dismiss the list of changes"));
                if b.clicked() {
                    self.changes_line.clear();
                    if let Some(id) = self.refresh_btn {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
            });
        }
        ui.add_space(2.0);
    }

    /// "12 games · 3 updates · 1 ignored"; only the pending part is coloured.
    fn stats_ui(&self, ui: &mut egui::Ui) {
        let games = self.visible_games().count();
        let ignored = self.ok_results().map(|(_, r)| r.games.len()).sum::<usize>() - games;
        let (available, updating) = self.pending_counts();
        let pending = pending_label(available, updating);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let mut job = egui::text::LayoutJob::default();
        let mut add = |text: &str, color| job.append(text, 0.0, egui::TextFormat::simple(font.clone(), color));
        let plain = ui.visuals().text_color();
        add(&format!("{} · ", plural(games, "game")), plain);
        let amber = if available > 0 { pending_color(ui) } else { plain };
        add(if pending.is_empty() { "no updates" } else { &pending }, amber);
        if ignored > 0 {
            add(&format!(" · {ignored} ignored"), plain);
        }
        ui.label(job);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        if self.dialog.is_none() {
            self.said_ui(ui);
        }
        ui.horizontal_wrapped(|ui| {
            if self.refresher.running() {
                ui.weak(format!("Checking launchers {}/{}…", self.refresher.settled, self.refresher.total));
            } else if let Some(t) = self.last_checked {
                let failed = self.failed_names();
                let failed = if failed.is_empty() {
                    String::new()
                } else {
                    format!(" · check failed: {}", failed.join(", "))
                };
                let exact = view::format_date_time(t / 1000).unwrap_or_default();
                ui.weak(format!("Last checked {}{failed}", view::rel_time(t, now_ms())))
                    .on_hover_text(format!("Last check finished {exact}"));
            }
            let letters = if self.prefs.single_keys { "J/K or " } else { "" };
            ui.weak(format!(
                "{letters}Up/Down move · Enter open · Ctrl+F filter · F5 refresh · Ctrl+/- text size"
            ));
        });
    }

    fn copy_report(&mut self, ctx: &egui::Context) {
        let lanes: Vec<(String, Vec<Game>)> = self.ok_results().map(|(id, r)| (self.label(id), r.games.clone())).collect();
        if lanes.iter().all(|(_, g)| g.is_empty()) {
            self.say("Nothing to copy yet.");
            return;
        }
        let report = view::build_report(
            &lanes,
            &self.failed_names(),
            |g| self.is_ignored(&view::game_key(g)),
            self.prefs.sort,
            &view::format_date_time(now_ms() / 1000).unwrap_or_default(),
        );
        // PORT: egui does not say whether the clipboard took the text.
        ctx.copy_text(report);
        self.say("Library report copied to the clipboard.");
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let mut dirty = false;
        let refresh = egui::ComboBox::from_label("Auto-refresh every")
            .selected_text(refresh_label(self.prefs.refresh_minutes))
            .show_ui(ui, |ui| {
                for m in REFRESH_CHOICES {
                    dirty |= ui.selectable_value(&mut self.prefs.refresh_minutes, m, refresh_label(m)).changed();
                }
            });
        self.dialog_wants_focus(&refresh.response, "first");
        ui.horizontal_wrapped(|ui| {
            ui.label("Theme");
            for (t, name) in [(Theme::System, "System"), (Theme::Dark, "Dark"), (Theme::Light, "Light")] {
                dirty |= ui.radio_value(&mut self.prefs.theme, t, name).changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Text size");
            for s in TEXT_STEPS {
                dirty |= ui.selectable_value(&mut self.prefs.text_pct, s, format!("{s} %")).changed();
            }
        });
        dirty |= ui.checkbox(&mut self.prefs.compact, "Compact rows").changed();

        section(ui, "Launcher order");
        dirty |= ui
            .checkbox(
                &mut self.prefs.urgent_first,
                "Keep launchers with updates, then failed checks, at the top",
            )
            .changed();
        dirty |= self.order_ui(ui);

        section(ui, "Background");
        ui.weak("All off by default. These options send nothing anywhere: notifications are local Windows toasts and these choices are stored on this PC only.");
        dirty |= self.background_ui(ui);

        section(ui, "Ignored updates");
        ui.weak("An ignore covers the update that was pending when you clicked it. It ends by itself when LaunchPilot next sees the game up to date, updating or on a different installed build, or when two checks in a row no longer list the game, so a later update shows up again.");
        if self.prefs.ignored.is_empty() {
            ui.weak("Nothing ignored.");
        }
        let mut restore = None;
        let mut buttons = Vec::new();
        for (key, e) in &self.prefs.ignored {
            ui.scope_builder(line(ui, Id::unique(("restore", key))), |ui| {
                ui.label(&e.label);
                let r = ui.small_button("Restore");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Restore {}", e.label)));
                buttons.push(r.id);
                if r.clicked() {
                    restore = Some((key.clone(), buttons.len() - 1));
                }
            });
        }
        if let Some((k, i)) = restore {
            self.prefs.ignored.remove(&k);
            dirty = true;
            // The next Restore button, else the one before, else Close.
            match buttons.get(i + 1).or(i.checked_sub(1).and_then(|i| buttons.get(i))) {
                Some(id) => ui.memory_mut(|m| m.request_focus(*id)),
                None => self.dialog_focus = Some("close"),
            }
        }

        section(ui, "Library");
        ui.weak("Built from the last check; nothing is sent anywhere. The JSON holds launcher, game id, name, status and build only: no folder paths, sizes or play times.");
        ui.horizontal_wrapped(|ui| {
            let disk = ui.button("Disk usage…");
            self.dialog_wants_focus(&disk, "disk");
            if disk.clicked() {
                self.open_disk();
            }
            if ui.button("Copy library as JSON").clicked() {
                self.copy_library(ui.ctx());
            }
            let compare = ui.button("Compare with another PC…");
            self.dialog_wants_focus(&compare, "compare");
            if compare.clicked() {
                self.open_dialog(Dialog::Compare(None), "first");
            }
        });

        section(ui, "Leftover folders");
        ui.weak("Lists folders in your Steam libraries that no installed game points to, with their size. It only lists them: LaunchPilot never deletes anything.");
        let leftovers = ui.button("Find leftover folders…");
        self.dialog_wants_focus(&leftovers, "leftovers");
        if leftovers.clicked() {
            self.open_leftovers();
        }

        section(ui, "Network and privacy");
        ui.weak(dialogs::NETWORK_TEXT);

        section(ui, "Keyboard shortcuts");
        dirty |= ui.checkbox(&mut self.prefs.single_keys, "Single-key shortcuts").changed();
        ui.weak("Off: J and K do nothing. The arrow keys still work once focus is in the list (Tab gets there).");
        let list_keys = if self.prefs.single_keys {
            "J / K or Down / Up: next / previous launcher or game, with focus in the list (J / K also when nothing has focus)"
        } else {
            "Down / Up: next / previous launcher or game, with focus in the list"
        };
        for line in [
            "Ctrl+F: focus the filter box",
            "F5 or Ctrl+R: refresh now",
            "Ctrl+Plus / Ctrl+Minus / Ctrl+0: larger / smaller / normal text",
            "Ctrl+mouse wheel: larger / smaller text",
            list_keys,
            "Enter: open or close a launcher; on a game, move to its buttons",
            "Esc: close a dialog, or clear the filter",
        ] {
            ui.label(format!("• {line}"));
        }
        if ui.button("Show the introduction again").clicked() {
            self.open_intro();
        }
        if dirty {
            self.save_prefs();
        }
    }

    /// Up / Down buttons for the launcher order. True if it changed.
    fn order_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let saved = &self.prefs.lane_order;
        let known = saved.iter().filter(|id| self.ids.contains(id));
        let order: Vec<String> = known.chain(self.ids.iter().filter(|id| !saved.contains(id))).cloned().collect();
        let mut moved = None;
        for (i, id) in order.iter().enumerate() {
            let name = self.label(id);
            ui.scope_builder(line(ui, Id::unique(("order", id))), |ui| {
                let button = |ui: &mut egui::Ui, text: &str, dir: i32, on: bool| {
                    let b = add_button(ui, on, egui::Button::new(text).small());
                    let label = format!("Move {name} {}", text.to_lowercase());
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, on, &label));
                    (b.clicked().then_some(dir), b.id)
                };
                let (up, up_id) = button(ui, "Up", -1, i > 0);
                let (down, down_id) = button(ui, "Down", 1, i + 1 < order.len());
                ui.label(&name);
                if let Some(dir) = up.or(down) {
                    moved = Some((id.clone(), dir));
                    // At an end this button is disabled now: go on with its partner.
                    let at = i as i32 + dir;
                    if at == 0 || at + 1 == order.len() as i32 {
                        let partner = if dir < 0 { down_id } else { up_id };
                        ui.memory_mut(|m| m.request_focus(partner));
                    }
                }
            });
        }
        let Some((id, dir)) = moved else { return false };
        self.prefs.lane_order = logic::move_lane(&order, &id, dir);
        self.say(format!("{} moved {}", self.label(&id), if dir < 0 { "up" } else { "down" }));
        true
    }

    /// Tray, notifications, autostart and quiet hours. True if prefs changed.
    fn background_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut dirty = false;
        let (mut tray, mut notify, mut autostart) = (self.settings.tray, self.settings.notify, self.autostart);
        if ui
            .checkbox(&mut tray, "Show tray icon & keep running in tray when closed")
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
            if let Some(p) = contrast::of(ui.ctx()).filter(|_| !ui.is_enabled()) {
                p.gray_out(ui.visuals_mut());
            }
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
            "No notification is shown while the window is visible and focused. Quiet hours follow this PC's clock; an update found during them is notified when they end, if it is still pending. They can be set only while \"Notify me\" is on. With the tray icon off, Start with Windows opens the normal window instead.",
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
}

fn refresh_label(m: u32) -> String {
    if m == 0 {
        "Off".into()
    } else {
        format!("{m} minutes")
    }
}

/// Like `ui.horizontal_wrapped`, with a fixed id. Without the height egui would
/// centre the widgets in all the space that is left.
fn line(ui: &egui::Ui, id: Id) -> egui::UiBuilder {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    egui::UiBuilder::new()
        .scope_id(id)
        .max_rect(egui::Rect::from_min_size(ui.available_rect_before_wrap().min, size))
        .layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true))
}

/// A label that a screen reader speaks when it appears or changes.
fn live_label(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    let l = ui.label(text);
    ui.ctx().accesskit_node_builder(l.id, |n| n.set_live(egui::accesskit::Live::Polite));
}

/// egui gives only widgets a position in the accessibility tree, not groups.
fn node_bounds(r: egui::Rect) -> egui::accesskit::Rect {
    egui::accesskit::Rect::new(r.left().into(), r.top().into(), r.right().into(), r.bottom().into())
}

/// Section heading of the Settings dialog.
fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(12.0);
    ui.separator();
    let r = ui.strong(text);
    ui.ctx()
        .accesskit_node_builder(r.id, |n| n.set_role(egui::accesskit::Role::Heading));
}

/// `std::thread::spawn` ends the process when Windows refuses a thread.
fn spawn(f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .spawn(f)
        .map(drop)
        .map_err(|e| format!("could not start a worker thread: {e}"))
}

/// Asks a launcher and waits for the answer, but not forever: a call behind an
/// unanswered UAC prompt never returns. Call from a worker thread.
fn act(action: &Action, launcher: &str, game_id: &str, update: bool) -> Result<(), String> {
    let (tx, rx) = channel();
    let (action, launcher, game_id) = (action.clone(), launcher.to_string(), game_id.to_string());
    spawn(move || {
        let _ = tx.send(action(&launcher, &game_id, update));
    })?;
    rx.recv_timeout(ACTION_TIMEOUT).unwrap_or_else(|_| {
        Err(format!(
            "no answer after {} s (the launcher may still act on it)",
            ACTION_TIMEOUT.as_secs()
        ))
    })
}

/// `ui.add_enabled` that shows a disabled button in GrayText in a contrast theme.
fn add_button(ui: &mut egui::Ui, enabled: bool, button: egui::Button<'_>) -> egui::Response {
    let Some(p) = contrast::of(ui.ctx()).filter(|_| !enabled) else {
        return ui.add_enabled(enabled, button);
    };
    let before = ui.visuals().clone();
    p.gray_out(ui.visuals_mut());
    let r = ui.add_enabled(false, button);
    *ui.visuals_mut() = before;
    r
}

/// In a contrast theme the focused control gets a ring of its own: frameless
/// rows and headers would otherwise show no focus at all there.
fn focus_ring(ctx: &egui::Context) {
    let Some(p) = contrast::of(ctx) else { return };
    let focused = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id));
    if let Some(r) = focused.filter(|r| r.interact_rect.is_positive()) {
        ctx.layer_painter(r.layer_id).rect_stroke(
            r.interact_rect.expand(2.0),
            0.0,
            egui::Stroke::new(2.0, p.window_text),
            egui::StrokeKind::Outside,
        );
    }
}

/// Colour of "3 updates" in the toolbar and lane headers.
fn pending_color(ui: &egui::Ui) -> Color32 {
    contrast::of(ui.ctx()).map_or_else(|| pending_text(ui.visuals().dark_mode), |p| p.window_text)
}

fn pending_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 200, 110)
    } else {
        Color32::from_rgb(130, 70, 0)
    }
}

fn error_color(ui: &egui::Ui) -> Color32 {
    contrast::of(ui.ctx()).map_or_else(|| error_text(ui.visuals().dark_mode), |p| p.window_text)
}

fn error_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 140, 130)
    } else {
        Color32::from_rgb(170, 20, 20)
    }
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
    // In a contrast theme the words alone tell the statuses apart.
    let ((fill, text), border) = match contrast::of(ui.ctx()) {
        Some(p) => ((p.window, p.window_text), egui::Stroke::new(1.0, p.window_text)),
        None => (chip_colors(g.status, ui.visuals().dark_mode), egui::Stroke::NONE),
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
        .stroke(border)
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
                    running: Some(false),
                    can_launch: true,
                    can_update: true,
                    error: None,
                    notice: None,
                }),
                "gog" => Some(ProviderResult {
                    id: "gog",
                    name: "GOG Galaxy",
                    games: vec![],
                    running: Some(false),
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
            ..Backend::offline()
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
        let mut app = App::new(backend, prefs, shell, Arc::new(|| {}));
        // Most tests are about rows, so the "up to date" part starts open.
        app.rest_open.insert("steam".into(), true);
        // Same order as eframe: logic (tick), then ui.
        let mut h = Harness::new_ui_state(
            |ui, app: &mut App| {
                app.tick();
                app.ui(ui);
            },
            app,
        );
        // Long, for a busy PC.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !h.state().first_pass_done && Instant::now() < deadline {
            h.run_steps(1);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(h.state().first_pass_done, "fake refresh did not finish");
        h.run();
        (h, desk, tx)
    }

    fn last_said(h: &Harness<'static, App>) -> String {
        h.state().said.last().map_or(String::new(), |m| m.text.clone())
    }

    /// The texts of the live region, joined.
    fn all_said(h: &Harness<'static, App>) -> String {
        h.state().said.iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join("|")
    }

    /// Focus it and press Enter; also for controls that are scrolled out of view.
    fn press(h: &mut Harness<'static, App>, label: &str) {
        h.get_by_label(label).focus();
        h.run();
        h.key_press(Key::Enter);
        h.run();
    }

    /// The node or one around it is hidden: screen readers skip it.
    fn hidden_from_readers(h: &Harness<'static, App>, label: &str) -> bool {
        use egui_kittest::kittest::NodeT;
        let node = h.get_by_label(label);
        let mut n = Some(node.accesskit_node());
        while let Some(x) = n {
            if x.is_hidden() {
                return true;
            }
            n = x.parent();
        }
        false
    }

    fn click(h: &mut Harness<'static, App>, label: &str) {
        h.get_by_label(label).click();
        h.run();
    }

    /// Steps the UI until `done`, for results that arrive from worker threads.
    fn until(h: &mut Harness<'static, App>, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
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
                assert!(contrast(pending_text(v.dark_mode), bg) >= 4.5, "pending text {theme:?} on {bg:?}");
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
                    running: Some(false),
                    can_launch: true,
                    can_update: true,
                    error: None,
                    notice: None,
                })
            }),
            action: Arc::new(|_, _, _| panic!("no action may start")),
            ..Backend::offline()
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
                    running: Some(false),
                    can_launch: true,
                    can_update: true,
                    error: Some("config locked".into()),
                    notice: None,
                })
            }),
            action: Arc::new(|_, _, _| panic!("no action may start")),
            ..Backend::offline()
        };
        let mut h = harness_with(backend);
        h.get_by_label("Retry GOG Galaxy").click();
        h.run();
        assert!(h.state().refresher.busy());
        h.key_press(Key::F5);
        h.run();
        assert!(!all_said(&h).contains("Refreshing"), "nothing is being refreshed yet");
        let before = h.state().last_pass_started;
        release.send(()).unwrap();
        until(&mut h, "the queued pass", |a| !a.refresher.busy() && a.last_pass_started != before);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3, "first pass, retry, queued pass");
        assert!(last_said(&h).starts_with("Refresh finished."), "{}", last_said(&h));
        // A retry alone: the unchanged error is still spoken.
        h.get_by_label("Retry GOG Galaxy").click();
        h.run_steps(2);
        until(&mut h, "the retry", |a| !a.refresher.busy());
        assert_eq!(last_said(&h), "GOG Galaxy: check failed again: config locked");
    }

    #[test]
    fn messages_queue_up_and_clear_themselves() {
        let mut h = harness(Arc::default());
        h.state_mut().said.clear();
        for text in ["Same", "Same", "Other"] {
            h.state_mut().say(text);
        }
        h.run();
        // The second one is a new live node, and none replaced another.
        assert_eq!(h.get_all_by_label("Same").count(), 2);
        h.get_by_label("Other");
        for m in &mut h.state_mut().said {
            m.until = Instant::now();
        }
        h.run();
        assert!(h.query_by_label("Other").is_none());
    }

    /// Everything behind an open dialog is gone for keyboard and screen readers.
    #[test]
    fn a_dialog_is_modal_and_escape_gives_the_focus_back() {
        let mut h = harness(Arc::default());
        click(&mut h, "Settings");
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Settings");
        assert!(h.get_by_label("Auto-refresh every").is_focused());
        assert!(hidden_from_readers(&h, "Copy report") && hidden_from_readers(&h, "Launch Dota 2"));
        assert!(!hidden_from_readers(&h, "Auto-refresh every"));
        // Tab goes round inside; the list keys and shortcuts do nothing.
        let layer = h.ctx.memory(|m| m.top_modal_layer()).unwrap();
        for _ in 0..60 {
            h.key_press(Key::Tab);
            h.run();
            let f = h.ctx.memory(|m| m.focused()).expect("focus stays somewhere");
            assert_eq!(h.ctx.read_response(f).unwrap().layer_id, layer);
        }
        let before = h.state().last_pass_started;
        h.key_press(Key::F5);
        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run();
        assert_eq!(h.state().last_pass_started, before);
        // Messages are spoken from inside the dialog.
        h.state_mut().say("Said meanwhile");
        h.run();
        h.get_by_label("Said meanwhile");
        h.key_press(Key::Escape);
        h.run();
        assert!(h.state().dialog.is_none());
        assert!(h.get_by_label("Settings").is_focused());
        h.get_by_label("Said meanwhile");
    }

    #[test]
    fn dialogs_opened_from_settings_go_back_to_their_button() {
        let mut h = harness(Arc::default());
        click(&mut h, "Settings");
        for (button, title, inside) in [
            ("Disk usage…", "Disk usage", "Close"),
            (
                "Compare with another PC…",
                "Compare with another PC",
                "Library JSON from the other PC",
            ),
            ("Find leftover folders…", "Leftover folders", "Close"),
        ] {
            // Not click(): most of Settings is scrolled out of view.
            h.get_by_label(button).focus();
            h.run();
            h.key_press(Key::Enter);
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Dialog, title);
            let focused = h.ctx.memory(|m| m.focused()).unwrap();
            let name = h.get_all_by_label(inside).any(|n| {
                use egui_kittest::kittest::NodeT;
                n.accesskit_node().is_focused()
            });
            assert!(name, "{title}: focus is on {focused:?}");
            h.key_press(Key::Escape);
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Settings");
            assert!(h.get_by_label(button).is_focused(), "{button}");
        }
    }

    #[test]
    fn compare_explains_bad_input_and_keeps_a_huge_paste_out_of_the_text_field() {
        let mut h = harness(Arc::default());
        h.state_mut().open_dialog(Dialog::Compare(None), "first");
        h.run();
        let field = "Library JSON from the other PC";
        h.get_all_by_label(field).last().unwrap().type_text("nope");
        h.run();
        click(&mut h, "Compare");
        h.get_by_label_contains("not valid JSON");
        h.event(egui::Event::Paste("x".repeat(logic::MAX_LIBRARY_CHARS + 1)));
        h.run();
        assert!(h.query_by_label(field).is_none());
        assert!(h.get_by_label("Compare").is_focused());
        h.key_press(Key::Enter);
        h.run();
        h.get_by_label_contains("more than 2 MB");
        h.state_mut().compare_text = r#"{"format":"launchpilot-library","version":1,"games":[{"launcher":"steam","id":"730","name":"Counter-Strike 2","status":"up_to_date","build":"2"},{"launcher":"epic","id":"x","name":"Fortnite"}]}"#.into();
        h.run();
        click(&mut h, "Compare");
        h.get_by_label("Counter-Strike 2 (Steam): 1 here, 2 there");
        h.get_by_label("Fortnite (Epic Games)");
        h.get_by_label("Dota 2 (Steam)");
    }

    #[test]
    fn leftovers_report_a_failure_and_drop_a_late_answer() {
        let backend = Backend {
            leftovers: Arc::new(|| {
                std::thread::sleep(Duration::from_millis(200));
                Vec::new()
            }),
            ..fake(Arc::default())
        };
        let mut h = harness_with(backend);
        h.state_mut().open_leftovers();
        h.run_steps(2);
        h.state_mut().load_deadline = Some(Instant::now());
        h.run();
        h.get_by_label("Could not look for leftovers: timed out after 30 s");
        std::thread::sleep(Duration::from_millis(300));
        h.run();
        assert!(matches!(h.state().dialog, Some(Dialog::Leftovers(Some(Err(_))))));
        h.state_mut().open_leftovers();
        until(&mut h, "the search", |a| matches!(a.dialog, Some(Dialog::Leftovers(Some(Ok(_))))));
        h.get_by_label_contains("Nothing found.");
    }

    #[test]
    fn the_introduction_starts_on_its_title_and_a_held_enter_does_not_close_it() {
        let mut h = harness(Arc::default());
        click(&mut h, "Settings");
        h.get_by_label("Show the introduction again").focus();
        h.run();
        h.key_down(Key::Enter);
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Welcome to LaunchPilot");
        for _ in 0..5 {
            h.key_down(Key::Enter); // auto-repeat
            h.run();
        }
        assert!(matches!(h.state().dialog, Some(Dialog::Intro)));
        assert!(!h.state().prefs.intro_seen);
        h.key_up(Key::Enter);
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert!(h.state().dialog.is_none() && h.state().prefs.intro_seen);
        assert!(h.get_by_label("Settings").is_focused());
    }

    #[test]
    fn enter_held_on_a_row_does_not_press_its_first_button() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut h = harness(calls.clone());
        h.get_by_label("Dota 2, Up to date, Steam").focus();
        h.run();
        for _ in 0..5 {
            h.key_down(Key::Enter);
            h.run();
        }
        assert!(h.get_by_label("Launch Dota 2").is_focused());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn launcher_order_moves_are_spoken_and_keep_the_focus() {
        let mut h = harness(Arc::default());
        click(&mut h, "Settings");
        h.get_by_label("Move Epic Games up").focus();
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(h.state().prefs.lane_order, ["epic", "steam", "gog"]);
        assert_eq!(last_said(&h), "Epic Games moved up");
        // Up is disabled at the top; focus goes to Down.
        assert!(h.get_by_label("Move Epic Games down").is_focused());
    }

    /// Steam, GOG (its page) and EA (only opened), each with an update.
    fn updates(calls: Arc<Mutex<Vec<String>>>, ea_fails: bool) -> Backend {
        Backend {
            ids: Arc::new(|| ["steam", "gog", "ea"].map(String::from).to_vec()),
            fetch: Arc::new(|id: &str| {
                let id = ["steam", "gog", "ea"].into_iter().find(|x| *x == id)?;
                let game = |n: &str| Game {
                    launcher: id,
                    id: n.into(),
                    name: format!("{id} {n}"),
                    status: UpdateStatus::UpdateAvailable,
                    update_bytes_total: (id == "steam").then_some(1024),
                    ..Default::default()
                };
                Some(ProviderResult {
                    id,
                    name: id,
                    games: vec![game("1"), game("2")],
                    running: Some(false),
                    can_launch: false,
                    can_update: true,
                    error: None,
                    notice: None,
                })
            }),
            action: Arc::new(move |l, g, update| {
                calls.lock().unwrap().push(format!("{l}:{g}:{update}"));
                if ea_fails && l == "ea" {
                    Err("not found".into())
                } else {
                    Ok(())
                }
            }),
            space: Arc::new(|items| SpaceReport {
                drives: vec![core::DriveSpace {
                    drive: "D:".into(),
                    required_bytes: 2048,
                    unknown_size: 0,
                    games: 2,
                    free_bytes: Some(1024),
                }],
                unplaced: items.len() - 2,
            }),
            ..Backend::offline()
        }
    }

    #[test]
    fn update_all_asks_first_and_opens_each_launcher_only_once() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut h = harness_with(updates(calls.clone(), true));
        h.state_mut().prefs.ignored.insert(
            "steam:2".into(),
            IgnoredEntry {
                label: "steam 2".into(),
                build: None,
            },
        );
        h.run();
        click(&mut h, "Update all, 5 games");
        until(&mut h, "free space", |a| {
            matches!(a.dialog, Some(Dialog::UpdateAll { space: Some(_), .. }))
        });
        h.get_by_label("Send 1 request and open 2 launchers for 5 games?");
        h.get_by_label_contains("Steam: 1 game. LaunchPilot asks Steam to verify each one");
        h.get_by_label_contains("EA app: 2 games. LaunchPilot only opens EA app; you start the updates there.");
        h.get_by_label("Known download size: 1 KB (1 of 5 games); size unknown for 4 games.");
        h.get_by_label_contains("Not enough free space: D: needs at least 2 KB but has 1 KB free");
        assert!(h.get_by_label("Cancel").is_focused(), "the safe button has focus");
        h.key_press(Key::Enter);
        h.run();
        assert!(h.state().dialog.is_none() && calls.lock().unwrap().is_empty());
        assert!(h.get_by_label("Update all, 5 games").is_focused());
        click(&mut h, "Update all, 5 games");
        let before = h.state().last_pass_started;
        press(&mut h, "Send and open"); // not a click: the free space line may still move it
        until(&mut h, "Update all", |a| {
            a.update_all.is_none() && a.last_pass_started != before && !a.refresher.busy()
        });
        assert_eq!(*calls.lock().unwrap(), ["steam:1:true", "gog::true", "ea::true"]);
        let said = all_said(&h);
        assert!(
            said.contains("Requests sent for 1 game; opened GOG Galaxy: start those updates there; 2 failed (EA app: not found; the other reasons are on their rows). Statuses below come from the launchers."),
            "{said}"
        );
        assert_eq!(h.state().row_msgs["gog:2"].text, "Opened GOG Galaxy. Update \"gog 2\" there.");
        assert!(h.state().row_msgs["ea:1"].is_error);
        assert!(!h.state().row_msgs.contains_key("steam:2"), "ignored");
    }

    #[test]
    fn update_all_asks_again_when_the_list_changed_meanwhile() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpdateAvailable), ("B", UpToDate)]));
        let mut h = harness_with(changing(games.clone())); // any action panics
        click(&mut h, "Update all, 1 game");
        games.lock().unwrap()[1].1 = UpdateAvailable;
        refresh_and_wait(&mut h);
        click(&mut h, "Send requests");
        h.get_by_label("The list changed after this dialog opened. Send 2 requests for 2 games?");
        games.lock().unwrap().clear();
        refresh_and_wait(&mut h);
        click(&mut h, "Send requests");
        assert!(h.state().dialog.is_none() && h.state().update_all.is_none());
        assert!(last_said(&h).starts_with("Nothing left to update"));
    }

    #[test]
    fn update_all_from_the_tray_only_opens_the_confirmation() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let (mut h, _desk, tx) = harness_shell(fake(calls.clone()), Prefs::default(), NOTIFY);
        click(&mut h, "Settings");
        tx.send(ShellEvent::UpdateAll).unwrap();
        h.run();
        assert_eq!(h.state().window_request, Some(WindowRequest::Show));
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Update all?");
        h.key_press(Key::Escape);
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Settings");
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_up_to_date_part_starts_closed_below_pending_updates() {
        let mut h = harness(Arc::default());
        h.state_mut().rest_open.clear();
        h.run();
        assert!(h.query_by_label("Dota 2, Up to date, Steam").is_none());
        h.get_by_label("Counter-Strike 2, Update available, Steam");
        click(&mut h, "1 up to date");
        h.get_by_label("Dota 2, Up to date, Steam");
        assert!(h.state().rest_open["steam"]);
        // A filter opens it for its matches, without changing the choice.
        click(&mut h, "1 up to date");
        click(&mut h, "Show Up to date");
        h.get_by_label("Dota 2, Up to date, Steam");
        assert!(!h.state().rest_open["steam"]);
    }

    #[test]
    fn launchers_without_games_can_be_opened_and_missing_ones_are_named() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let base = fake(calls.clone());
        let fetch = base.fetch.clone();
        let backend = Backend {
            ids: Arc::new(|| ["steam", "epic", "riot"].map(String::from).to_vec()),
            fetch: Arc::new(move |id: &str| {
                let mut r = fetch("steam")?;
                match id {
                    "steam" => r.notice = Some("Libraries on network drives are not read.".into()),
                    "riot" => (r.id, r.name, r.games) = ("riot", "Riot Client", vec![]),
                    _ => return None,
                }
                Some(r)
            }),
            ..base
        };
        let mut h = harness_with(backend);
        h.get_by_label("Libraries on network drives are not read.");
        h.get_by_label("detected; LaunchPilot can't read this launcher's game list");
        click(&mut h, "Open Riot Client");
        until(&mut h, "the action", |a| a.busy_actions.is_empty());
        assert_eq!(*calls.lock().unwrap(), ["riot::true"]);
        click(&mut h, "Not found on this PC (1)");
        h.get_by_label_contains("Epic Games. LaunchPilot looked for");
    }

    #[test]
    fn icons_are_read_once_and_only_for_rows_that_are_shown() {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = asked.clone();
        let backend = Backend {
            icon: Arc::new(move |l, g| {
                seen.lock().unwrap().push(format!("{l}:{}", g.unwrap_or("-")));
                Some(IconPixels {
                    width: 1,
                    height: 1,
                    bgra: vec![0, 0, 255, 0],
                })
            }),
            ..fake(Arc::default())
        };
        let mut h = harness_with(backend);
        h.state_mut().rest_open.clear();
        until(&mut h, "icons", |_| asked.lock().unwrap().len() >= 2);
        let before = asked.lock().unwrap().clone();
        assert!(before.contains(&"steam:-".to_string()) && before.contains(&"steam:730".to_string()));
        h.run();
        let now = asked.lock().unwrap().clone();
        assert_eq!(now.iter().collect::<BTreeSet<_>>().len(), now.len(), "asked twice: {now:?}");
    }

    /// Rows must not move under the pointer or while the keyboard is in the list.
    #[test]
    fn a_refresh_waits_while_the_user_is_in_the_list() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("B", UpToDate)]));
        let mut h = harness_with(changing(games.clone()));
        h.state_mut().open_state.insert("steam".into(), true);
        h.run();
        h.get_by_label("Launch B").hover();
        h.run();
        *games.lock().unwrap() = vec![("A", UpToDate), ("B", UpToDate)];
        refresh_and_wait(&mut h);
        assert!(h.query_by_label("Launch A").is_none());
        assert!(h.state().next_wake() <= POINTER_HOLD);
        h.event(egui::Event::PointerGone);
        h.run();
        h.get_by_label("Launch A");
    }

    #[test]
    fn escape_clears_the_filter_and_keeps_the_focus_in_the_box() {
        let mut h = harness(Arc::default());
        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run();
        h.get_by_label("Search games").type_text("dota");
        h.run();
        assert!(h.query_by_label("Launch Counter-Strike 2").is_none());
        h.key_press(Key::Escape);
        h.run();
        assert_eq!(h.state().query, "");
        assert!(h.get_by_label("Search games").is_focused());
        h.get_by_label("Launch Counter-Strike 2");
    }

    #[test]
    fn ignoring_moves_focus_to_the_next_row_and_restoring_keeps_it() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpdateAvailable), ("B", UpdateAvailable)]));
        let mut h = harness_with(changing(games));
        for (name, then) in [("A", "Update B: asks Steam to verify it"), ("B", "")] {
            h.get_by_label(&format!("Ignore this update of {name}")).focus();
            h.run();
            h.key_press(Key::Enter);
            h.run();
            if then.is_empty() {
                assert!(h.get_by_label_contains("Steam\n").is_focused(), "no row left: the lane header");
            } else {
                assert!(h.get_by_label(then).is_focused());
            }
        }
        h.get_by_label("Restore A: stop ignoring its update").focus();
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert!(h.get_by_label("Update A: asks Steam to verify it").is_focused());
    }

    /// Review r7 L7: "missing in two checks" means two checks of that launcher.
    #[test]
    fn a_retry_of_another_launcher_does_not_end_an_ignore() {
        let ignored = [(
            "steam:gone".to_string(),
            IgnoredEntry {
                label: "Gone".into(),
                build: None,
            },
        )];
        let prefs = Prefs {
            ignored: ignored.into(),
            ..Default::default()
        };
        let (mut h, _desk, _tx) = harness_shell(fake(Arc::default()), prefs, Settings::default());
        for _ in 0..3 {
            click(&mut h, "Retry GOG Galaxy");
            until(&mut h, "the retry", |a| !a.refresher.busy());
        }
        assert!(h.state().prefs.ignored.contains_key("steam:gone"));
        refresh_and_wait(&mut h);
        assert!(!h.state().prefs.ignored.contains_key("steam:gone"));
    }

    const NOTIFY: Settings = Settings { tray: true, notify: true };

    #[test]
    fn background_settings_have_names_and_change_only_what_was_saved() {
        let (mut h, desk, _tx) = harness_shell(fake(Arc::default()), Prefs::default(), Settings::default());
        h.get_by_label("Settings").click();
        h.run();
        let tray = "Show tray icon & keep running in tray when closed";
        press(&mut h, tray);
        assert!(desk.lock().unwrap().tray);
        assert_eq!(desk.lock().unwrap().saved, [Settings { tray: true, notify: false }]);
        // The tooltip starts from the real count, not from "unknown".
        assert_eq!(desk.lock().unwrap().tooltip, "LaunchPilot - 1 update available");
        press(&mut h, "Start with Windows (minimized to tray)");
        assert!(desk.lock().unwrap().autostart && h.state().autostart);
        press(&mut h, tray);
        assert!(!desk.lock().unwrap().tray && !h.state().settings.tray);
        // A failed save leaves no icon behind and says why.
        desk.lock().unwrap().fail_save = true;
        press(&mut h, tray);
        assert!(!desk.lock().unwrap().tray && !h.state().settings.tray);
        assert!(last_said(&h).contains("disk full"));
        // A tray that cannot be built is not saved as on.
        desk.lock().unwrap().fail_save = false;
        desk.lock().unwrap().fail_tray = true;
        press(&mut h, tray);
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
        press(&mut h, quiet);
        assert!(!h.state().prefs.quiet_on, "disabled while notifications are off");
        press(&mut h, "Notify me when a new update is found");
        press(&mut h, quiet);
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
    fn a_held_toast_is_shown_after_quiet_hours_without_a_refresh() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpToDate)]));
        let quiet = Prefs {
            quiet_on: true,
            ..Default::default()
        };
        let (mut h, desk) = hidden(&games, quiet, NOTIFY);
        desk.lock().unwrap().minutes = 23 * 60;
        games.lock().unwrap()[0].1 = UpdateAvailable;
        refresh_and_wait(&mut h);
        desk.lock().unwrap().minutes = 9 * 60;
        h.run();
        assert!(desk.lock().unwrap().toasts.is_empty(), "looked at once a minute");
        h.state_mut().toasts_checked = Instant::now().checked_sub(HELD_TOASTS_EVERY).unwrap();
        h.run();
        assert_eq!(desk.lock().unwrap().toasts, ["A: update available"]);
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
        h.get_by_label_contains("GOG Galaxy: check failed at");
        h.get_by_label("Retry GOG Galaxy");
        assert!(h.query_by_label_contains("Epic").is_none(), "an absent launcher has no lane");
    }

    /// A row is one line and its details, not a share of the free space.
    #[test]
    fn rows_are_compact() {
        let mut h = harness(Arc::default());
        let row = |h: &Harness<'static, App>, name: &str| h.get_by_label(name).rect();
        let (top, launch) = (
            row(&h, "Counter-Strike 2, Update available, Steam"),
            row(&h, "Launch Counter-Strike 2"),
        );
        let next = row(&h, "Dota 2, Up to date, Steam");
        assert!((top.center().y - launch.center().y).abs() < 2.0, "{top:?} {launch:?}");
        assert!(next.top() - top.top() < 90.0, "{top:?} {next:?}");
        click(&mut h, "Settings");
        let (a, b) = (row(&h, "Move Steam down"), row(&h, "Move GOG Galaxy down"));
        assert!(b.top() - a.top() < 60.0, "{a:?} {b:?}");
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
        h.get_by_label("1 game · no updates · 1 ignored");
        h.get_by_label("Counter-Strike 2, Update available, Steam, ignored");
        h.get_by_label("Restore Counter-Strike 2: stop ignoring its update").click();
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
        let focused = h
            .state()
            .stops
            .order
            .iter()
            .position(|id| h.ctx.memory(|m| m.focused()) == Some(*id));
        assert_eq!(focused, Some(1), "second stop (first row) has focus");
        h.key_press(Key::K);
        h.run();
        let focused = h
            .state()
            .stops
            .order
            .iter()
            .position(|id| h.ctx.memory(|m| m.focused()) == Some(*id));
        assert_eq!(focused, Some(0));
        // From a button inside a row, j moves on from that row.
        h.get_by_label("Launch Counter-Strike 2").focus();
        h.run();
        h.key_press(Key::J);
        h.run();
        h.key_press(Key::ArrowDown);
        h.run();
        // Past the "1 up to date" header; the arrows stop on headers and rows only.
        let dota = h.get_by_label("Dota 2, Up to date, Steam");
        assert!(dota.is_focused());
        h.state_mut().prefs.single_keys = false;
        h.key_press(Key::K);
        h.run();
        assert!(h.get_by_label("Dota 2, Up to date, Steam").is_focused(), "single keys are off");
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

    /// 1000 games in one open lane, each with a second line.
    fn thousand() -> Backend {
        Backend {
            ids: Arc::new(|| vec!["steam".into()]),
            fetch: Arc::new(|_| {
                let game = |i: u64| Game {
                    launcher: "steam",
                    id: i.to_string(),
                    name: format!("Game {i:04}"),
                    status: UpdateStatus::UpdateAvailable,
                    installed_build: Some(i.to_string()),
                    last_played: Some(1_700_000_000 + i * 90_000),
                    size_bytes: Some(i << 30),
                    ..Default::default()
                };
                Some(ProviderResult {
                    id: "steam",
                    name: "Steam",
                    games: (0..1000).map(game).collect(),
                    running: Some(false),
                    can_launch: true,
                    can_update: true,
                    error: None,
                    notice: None,
                })
            }),
            action: Arc::new(|_, _, _| panic!("no action may start")),
            ..Backend::offline()
        }
    }

    /// Rows out of view keep their place, their name and their focus stop.
    #[test]
    fn rows_out_of_view_are_not_laid_out_but_stay_reachable() {
        let mut h = harness_with(thousand());
        let name = |i: u32| format!("Game {i:04}, Update available, Steam");
        assert!(h.query_by_label("Launch Game 0001").is_some());
        assert!(h.query_by_label("Launch Game 0900").is_none(), "not laid out");
        assert_eq!(h.get_all_by_label_contains(", Update available, Steam").count(), 1000);
        // The same places as with every row drawn.
        let places = |h: &Harness<'static, App>| [1, 500, 999].map(|i| h.get_by_label(&name(i)).rect().center().y);
        let short = places(&h);
        h.state_mut().drawn_rows.clear();
        h.run_steps(1);
        assert!(h.query_by_label("Launch Game 0900").is_some(), "all drawn once");
        for (a, b) in short.into_iter().zip(places(&h)) {
            assert!((a - b).abs() < 15.0, "{a} {b}");
        }
        h.run();
        // Focus on a row far away (list keys, a screen reader) scrolls to it and draws it.
        h.get_by_label(&name(900)).focus();
        h.run();
        assert!(h.get_by_label(&name(900)).is_focused());
        assert!(h.state().list_rect.contains(h.get_by_label("Launch Game 0900").rect().center()));
        h.key_press(Key::J);
        h.run();
        assert!(h.get_by_label(&name(901)).is_focused());
        // Tab goes to that row's own buttons.
        h.key_press(Key::Tab);
        h.run();
        assert!(h.get_by_label("Update Game 0901: asks Steam to verify it").is_focused());
        // Scrolled away with the wheel, the button keeps the focus.
        h.get_by_label(&name(901)).hover();
        h.event(egui::Event::MouseWheel {
            source: egui::MouseWheelSource::Wheel,
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 5000.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(60);
        let button = h.get_by_label("Update Game 0901: asks Steam to verify it");
        assert!(!h.state().list_rect.contains(button.rect().center()), "scrolled out of view");
        assert!(button.is_focused());
        assert!(h.query_by_label("Launch Game 0900").is_none());
        // A screen reader's click on a far row goes to its first button, as on any row.
        h.get_by_label(&name(500)).click_accesskit();
        h.run_steps(10);
        assert!(h.get_by_label("Update Game 0500: asks Steam to verify it").is_focused());
    }

    fn newer() -> crate::updater::Release {
        crate::updater::Release {
            version: "9.9.9".parse().unwrap(),
            url: "https://localhost/never-fetched".into(),
            signature: "x".into(),
        }
    }

    #[test]
    fn a_build_without_the_switch_tells_about_an_update_but_offers_no_install() {
        use egui_kittest::kittest::NodeT;
        let backend = Backend {
            check_update: Arc::new(|| Ok(Some(newer()))),
            ..fake(Default::default())
        };
        let mut h = harness_with(backend);
        until(&mut h, "the update check", |a| !a.self_update.checking());
        // In the banner, and spoken once.
        assert_eq!(h.get_all_by_label("Update available: LaunchPilot v9.9.9.").count(), 2);
        assert!(h.get_by_label("Install & restart").accesskit_node().is_disabled());
        assert!(h.query_by_label_contains("Installing is switched off in this preview").is_some());
    }

    #[test]
    fn an_update_is_installed_only_on_request_and_a_failure_leaves_the_app_running() {
        let installs = Arc::new(Mutex::new(Vec::new()));
        let (log, results) = (
            installs.clone(),
            Mutex::new(vec![Ok(()), Err("the signature does not match".to_string())]),
        );
        let backend = Backend {
            check_update: Arc::new(|| Ok(Some(newer()))),
            install: Some(Arc::new(move |r, progress| {
                progress(1, Some(2));
                log.lock().unwrap().push(r.version.to_string());
                results.lock().unwrap().pop().unwrap()
            })),
            ..fake(Default::default())
        };
        let mut h = harness_with(backend);
        until(&mut h, "the update check", |a| !a.self_update.checking());
        h.run_steps(5);
        assert!(installs.lock().unwrap().is_empty(), "nothing before the button is pressed");
        press(&mut h, "Install & restart");
        until(&mut h, "the failure", |a| !a.self_update.installing);
        assert!(last_said(&h).contains("Update to v9.9.9 failed: the signature does not match. Nothing was installed."));
        assert_eq!(h.state().window_request, None);
        press(&mut h, "Install & restart");
        until(&mut h, "the installer", |a| a.window_request.is_some());
        assert_eq!(h.state().window_request, Some(WindowRequest::Quit));
        assert_eq!(*installs.lock().unwrap(), ["9.9.9", "9.9.9"]);
        // From here on Update all stays out of the way.
        h.state_mut().confirm_update_all("");
        assert!(h.state().dialog.is_none());
        assert!(last_said(&h).contains("installing its own update"));
    }

    #[test]
    fn a_failed_update_check_is_one_quiet_line() {
        let backend = Backend {
            check_update: Arc::new(|| Err("offline".into())),
            ..fake(Default::default())
        };
        let mut h = harness_with(backend);
        until(&mut h, "the update check", |a| !a.self_update.checking());
        assert!(h.query_by_label("Install & restart").is_none());
        assert!(all_said(&h).matches("LaunchPilot update").count() <= 1);
    }

    /// Every opaque colour in the last frame: fills, borders and text.
    fn colors(h: &Harness<'static, App>) -> BTreeSet<[u8; 4]> {
        fn walk(s: &egui::Shape, out: &mut Vec<Color32>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Rect(r) => {
                    out.push(r.fill);
                    if r.stroke.width > 0.0 {
                        out.push(r.stroke.color);
                    }
                }
                egui::Shape::Text(t) => out.extend(t.override_text_color.map_or_else(
                    || {
                        let own = t.galley.job.sections.iter().map(|s| s.format.color);
                        own.map(|c| if c == Color32::PLACEHOLDER { t.fallback_color } else { c }).collect()
                    },
                    |c| vec![c],
                )),
                egui::Shape::LineSegment { stroke, .. } => out.push(stroke.color),
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out.iter().filter(|c| c.a() == 255).map(|c| c.to_array()).collect()
    }

    #[test]
    fn a_contrast_theme_replaces_every_colour_while_running_and_leaves_no_trace() {
        let p = contrast::TEST_PALETTE;
        let system: BTreeSet<_> = [p.window, p.window_text, p.highlight, p.highlight_text, p.gray_text, p.hot_light]
            .map(|c| c.to_array())
            .into();
        let mut h = harness(Default::default());
        let normal = colors(&h);
        assert!(normal.is_disjoint(&system));
        *h.state().contrast.lock().unwrap() = Some(p);
        h.run();
        let list = colors(&h);
        assert!(list.is_subset(&system), "{:?}", list.difference(&system));
        // The filter that is on is selected.
        assert!(list.contains(&p.highlight.to_array()) && list.contains(&p.highlight_text.to_array()));
        assert!(!list.contains(&p.gray_text.to_array()), "nothing is disabled here");
        // A focused row has no frame of its own; the ring shows it.
        let rings = |h: &Harness<'static, App>| {
            let ring = egui::Stroke::new(2.0, p.window_text);
            let shapes = &h.output().shapes;
            shapes
                .iter()
                .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke == ring))
                .count()
        };
        assert_eq!(rings(&h), 0);
        h.get_by_label("Counter-Strike 2, Update available, Steam").focus();
        h.run();
        assert_eq!(rings(&h), 1);
        // Settings has disabled controls: the first launcher cannot move up.
        click(&mut h, "Settings");
        let dialog = colors(&h);
        assert!(dialog.is_subset(&system), "{:?}", dialog.difference(&system));
        assert!(dialog.contains(&p.gray_text.to_array()));
        press(&mut h, "Close");
        h.run();
        *h.state().contrast.lock().unwrap() = None;
        h.run();
        assert!(colors(&h).is_disjoint(&system));
    }

    /// Measurement, not a check: `cargo test frame_time -- --ignored --nocapture`.
    /// Time spent in `App::ui`, without egui's own layout pass end and painting.
    #[test]
    #[ignore = "prints timings"]
    fn frame_time_with_1000_rows() {
        let mut h = harness_with(thousand());
        for round in 0..6 {
            let before = h.state().metrics.ui_time;
            for _ in 0..30 {
                // Odd rounds: every row laid out, for comparison.
                if round % 2 == 1 {
                    h.state_mut().drawn_rows.clear();
                }
                h.run_steps(1);
            }
            let t = h.state().metrics.ui_time - before;
            eprintln!("FRAME round {round}: {:.2} ms", t.as_secs_f64() * 1000.0 / 30.0);
        }
    }
}
