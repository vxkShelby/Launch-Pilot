//! The egui window: state, refresh, settings, keyboard.
//! Behaviour follows src/main.ts v0.9.7; differences are marked `PORT:`.

use crate::contrast::{self, Palette};
use crate::prefs::{self, GameLayout, Prefs, SortMode, Theme, REFRESH_CHOICES, TEXT_STEPS};
use crate::refresh::{now_ms, Lane, Refresher, PROVIDER_TIMEOUT};
use crate::shell::{Shell, ShellEvent, ShellParts};
use crate::theme;
use crate::view::{self, StatusFilter};
use eframe::egui::{self, Id, Key, Modifiers, RichText};
use launchpilot_core::commands::{self as core, IconPixels, PendingItem, ProviderResult, SpaceReport};
use launchpilot_core::leftovers::Leftover;
use launchpilot_core::logic::{
    self, add_to_history, changes_text, count_pending, diff_pending, diff_snapshots, ignore_verdict, keep_failed_lanes, order_lanes,
    pending_label, plural, status_label, without_launchers, IgnoreVerdict, IgnoredEntry, PendingGame, SnapEntry, Snapshot, StoredSnapshot,
};
use launchpilot_core::providers::{Game, UpdateStatus};
use launchpilot_core::shell::{toast_body, tooltip, Settings};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod covers;
mod dialogs;
mod list;
mod self_update;
mod update_all;
mod views;
use covers::{Covers, ReadArt};
use dialogs::{Dialog, Loaded};
use list::{Icons, Stops};
use self_update::{CheckUpdate, InstallUpdate, SelfUpdate};
use update_all::{AllMsg, Choice, UpdateAll};
use views::View;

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
/// The key hints in the bottom bar need this much room.
const HINT_FROM: f32 = 480.0;
/// A request is shown as on its way only after this: most are answered sooner.
const ASKING_AFTER: Duration = Duration::from_millis(150);
/// The dots of a request on its way step this often.
const DOT_MS: u64 = 330;
/// Toasts held back by quiet hours are looked at again this often.
const HELD_TOASTS_EVERY: Duration = Duration::from_secs(60);
pub type Fetch = Arc<dyn Fn(&str) -> Option<ProviderResult> + Send + Sync>;
pub type OpenNews = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;
pub type Action = Arc<dyn Fn(&str, &str, bool) -> Result<(), String> + Send + Sync>;

pub type ReadIcon = Arc<dyn Fn(&str, Option<&str>) -> Option<IconPixels> + Send + Sync>;
pub type Space = Arc<dyn Fn(&[PendingItem]) -> SpaceReport + Send + Sync>;

/// Steam lists this Ubisoft game too, so outside of Ubisoft Connect's own page
/// only the Steam row stands for it.
fn on_steam_row(lanes: &BTreeMap<String, Lane>, g: &Game) -> bool {
    let Some(key) = view::steam_key(&view::game_key(g)) else {
        return false;
    };
    let steam = lanes.get("steam").and_then(Lane::result);
    steam.is_some_and(|r| r.games.iter().any(|s| view::game_key(s) == key))
}

/// How the app gets its data and starts actions. Tests and `--demo` swap in
/// fakes, so nothing real is ever started from a test.
pub struct Backend {
    pub ids: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub fetch: Fetch,
    /// (launcher, game id, is_update) -> Ok / user-showable error.
    pub action: Action,
    /// Opens the news page of a Steam game (its id) in the browser.
    pub open_news: OpenNews,
    /// (launcher, game id or None for the launcher itself).
    pub icon: ReadIcon,
    /// (launcher, game id, which picture): the file from the launcher's cache.
    pub art: ReadArt,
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
            open_news: Arc::new(launchpilot_core::providers::steam::open_news),
            icon: Arc::new(|l, g| g.map_or_else(|| core::launcher_icon(l), |g| core::game_icon(l, g))),
            art: Arc::new(launchpilot_core::art::game_art),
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
            open_news: Arc::new(|_| Ok(())),
            icon: Arc::new(|_, _| None),
            art: Arc::new(|_, _, _| None),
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
    /// It answers a request to update, not to launch or to open.
    update: bool,
    until: Instant,
}

/// One message of the live region.
struct Said {
    /// Its own id, so the same sentence twice is spoken twice.
    n: u64,
    text: String,
    until: Instant,
    /// The status bar shows this anyway, so there it is only spoken.
    in_bar: bool,
}

/// What a button asks a launcher to do.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Update,
    Launch,
    /// Open a launcher whose games are not listed.
    Open,
    /// Show the game's news page in the browser.
    News,
}

struct ActionDone {
    key: String,
    /// Empty: worked, nothing to say (the game or launcher is starting).
    text: String,
    is_error: bool,
    update: bool,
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
    view: View,
    /// Every launcher LaunchPilot knows, also the hidden ones.
    all_ids: Vec<String>,
    /// The ones that are read.
    ids: Vec<String>,
    lanes: BTreeMap<String, Lane>,
    /// What the list shows: `lanes`, except for answers held back in `unpainted`
    /// while the user points at or types in the list.
    shown: BTreeMap<String, Lane>,
    unpainted: BTreeSet<String>,
    /// Where and when an entry of a game's menu was clicked last.
    menu_click: Option<(egui::Pos2, f64)>,
    /// Buttons in rows of the list, and the game each belongs to.
    row_buttons: HashMap<Id, String>,
    /// The game on the Overview's picture.
    hero: Option<String>,
    list_input_at: Option<Instant>,
    list_pointer_at: Option<Instant>,
    list_rect: egui::Rect,
    /// Launchers read successfully since the last `prune_ignored`.
    fresh_reads: BTreeSet<String>,
    not_found_open: bool,
    icons: Icons,
    covers: Covers,
    query: String,
    filter: StatusFilter,
    /// Polite live region: every message is its own line, so none replaces
    /// one that is still waiting to be spoken.
    said: Vec<Said>,
    said_count: u64,
    /// A dialog was open when this frame began: it shows the messages, not the
    /// status bar. Never both in one frame, their ids are the same.
    said_in_dialog: bool,
    /// `said_count` when the dialog opened: older messages are not about it.
    said_before_dialog: u64,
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
    /// What was asked for each game, and when, until the answer.
    busy_actions: BTreeMap<String, (Ask, Instant)>,
    action_tx: Sender<ActionDone>,
    action_rx: Receiver<ActionDone>,
    refresh_at: Option<Instant>,
    user_started: bool,
    /// The queued trailing pass was asked for by the user.
    queued_by_user: bool,
    pending_before: usize,
    /// The games of the last frame, for the list keys.
    stops: Stops,
    /// Focus of the last frame, to scroll to it when it moves.
    last_focus: Option<Id>,
    /// Matching rows and empty-state sentence of the last frame.
    filter_result: (usize, String),
    /// When to speak the filter result (typing has paused).
    say_filter_at: Option<Instant>,
    focus_search: bool,
    /// Focus the sidebar entry of the current view.
    focus_nav: bool,
    /// Focus "Ignore this update" of the game that is on the picture now.
    focus_ignore: bool,
    /// "Show all" was pressed in this frame.
    show_all_next: bool,
    /// The next frame shows the list from its top.
    scroll_top: bool,
    search_focused: bool,
    refresh_btn: Option<Id>,
    settings_btn: Option<Id>,
    update_all_btn: Option<Id>,
    dialog: Option<Dialog>,
    /// The cover whose click opened the game's window, if it was one.
    cover: Option<Id>,
    /// Where the wide picture of that window was drawn last.
    banner: egui::Rect,
    /// The closed window on its way back, with the id of its dialog.
    flight: Option<(Id, theme::Flight)>,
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
    /// Hidden launchers, for a running Update all.
    skip: Arc<Mutex<BTreeSet<String>>>,
    /// When to read the drives again for a changed choice of games.
    choice_at: Option<Instant>,
    self_update: SelfUpdate,
    all_tx: Sender<AllMsg>,
    all_rx: Receiver<AllMsg>,
    load_tx: Sender<(u64, Loaded)>,
    load_rx: Receiver<(u64, Loaded)>,
    pub metrics: Metrics,
    /// The Windows contrast theme in use, if any; main.rs keeps it current.
    pub contrast: contrast::Current,
    /// The same for "Show animations in Windows".
    pub animations: contrast::Animations,
    /// What `apply_look` last set.
    look: Option<(Option<Palette>, bool)>,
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
        let covers = Covers::new(backend.art.clone(), wake.clone());
        let skip = Arc::new(Mutex::new(prefs.hidden.clone()));
        let mut app = App {
            backend,
            refresher,
            prefs,
            view: View::default(),
            all_ids: Vec::new(),
            ids: Vec::new(),
            lanes: BTreeMap::new(),
            shown: BTreeMap::new(),
            unpainted: BTreeSet::new(),
            menu_click: None,
            row_buttons: HashMap::new(),
            hero: None,
            list_input_at: None,
            list_pointer_at: None,
            list_rect: egui::Rect::NOTHING,
            fresh_reads: BTreeSet::new(),
            not_found_open: false,
            icons,
            covers,
            query: String::new(),
            filter: StatusFilter::All,
            said: Vec::new(),
            said_count: 0,
            said_in_dialog: false,
            said_before_dialog: 0,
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
            busy_actions: BTreeMap::new(),
            action_tx,
            action_rx,
            refresh_at: None,
            user_started: false,
            queued_by_user: false,
            pending_before: 0,
            stops: Stops::default(),
            last_focus: None,
            filter_result: (0, String::new()),
            say_filter_at: None,
            focus_search: false,
            focus_nav: false,
            focus_ignore: false,
            show_all_next: false,
            scroll_top: false,
            search_focused: false,
            refresh_btn: None,
            settings_btn: None,
            update_all_btn: None,
            dialog: None,
            cover: None,
            banner: egui::Rect::NOTHING,
            flight: None,
            under: None,
            dialog_seq: 0,
            load_deadline: None,
            dialog_focus: None,
            return_to: None,
            focus_back: None,
            dialog_actions: Vec::new(),
            compare_text: String::new(),
            update_all: None,
            skip,
            choice_at: None,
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
            animations: Arc::new(true.into()),
            look: None,
            exit_at: None,
            wake,
        };
        if app.settings.tray {
            if let Err(e) = app.shell.show_tray(true, &tooltip(None)) {
                if app.backend.persist {
                    launchpilot_core::log_crash(&format!("native: tray: {e}"));
                }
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
            in_bar: false,
        });
    }

    /// Draws the messages: in the open dialog, else in the bottom bar. Each keeps
    /// its id in both places. That accesskit_windows raises UIA LiveRegionChanged
    /// for a new one is from its source, not observed with a screen reader.
    fn said_ui(&self, ui: &mut egui::Ui, only_spoken: impl Fn(&Said) -> bool) {
        for m in &self.said {
            let scope = egui::UiBuilder::new().scope_id(Id::unique(("said", m.n)));
            if only_spoken(m) {
                let mut unseen = ui.new_child(scope);
                unseen.set_clip_rect(egui::Rect::NOTHING);
                live_label(&mut unseen, &m.text);
                continue;
            }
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
        self.all_ids = (self.backend.ids)();
        self.apply_hidden();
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
            Lane::Error { message, .. } if !same => {
                self.say(format!("{name}: check failed: {message}"));
                self.said.last_mut().unwrap().in_bar = true;
            }
            Lane::Ok { .. } if retried => self.say(format!("{name}: check worked.")),
            Lane::Absent if retried => self.say(format!("{name}: not found on this PC any more.")),
            _ => {}
        }
        // A refresh result waits while the user is in the list; an answer to the
        // user's own retry, or the first one, does not.
        let hold = !retried && !first && !self.hold().is_zero();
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

    /// Poll workers, timers and action results. Called once per frame, also while
    /// the window is hidden or minimised (no `ui` call then).
    pub fn tick(&mut self) {
        let polled = self.refresher.poll();
        for (id, lane) in polled.lanes {
            // Hidden while it was read: the answer is dropped.
            if self.ids.contains(&id) {
                self.set_lane(id, lane);
            }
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
                    update: done.update,
                },
            );
            if done.update && !done.is_error {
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
        self.poll_choice();
        self.poll_update_all();
        self.poll_self_update();
        if !self.held_toasts.is_empty() && self.toasts_checked.elapsed() >= HELD_TOASTS_EVERY {
            self.send_toasts(Vec::new());
        }
        if self.say_filter_at.is_some_and(|t| Instant::now() >= t) {
            self.say_filter_at = None;
            self.say(logic::filter_announcement(
                self.filter_result.0,
                self.filtering() || self.view != View::All,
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
        for t in [self.refresh_at, self.say_filter_at, self.choice_at, self.exit_at]
            .into_iter()
            .flatten()
        {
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
        !self.query.trim().is_empty() || self.active_filter() != StatusFilter::All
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

    /// Games of the launchers read successfully, each once.
    fn listed_games(&self) -> impl Iterator<Item = &Game> {
        self.ok_results()
            .flat_map(|(_, r)| &r.games)
            .filter(|g| !on_steam_row(&self.lanes, g))
    }

    /// The ones that are not ignored.
    fn visible_games(&self) -> impl Iterator<Item = &Game> {
        self.listed_games().filter(|g| !self.is_ignored(&view::game_key(g)))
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
        self.covers.look_again();
        let now = now_ms();
        self.last_checked = Some(now);
        if self.metrics.first_pass_ms.is_none() {
            self.metrics.first_pass_ms = self.metrics.start.map(|s| s.elapsed().as_millis());
        }
        let changed = self.show_changes(now);
        let (available, updating) = self.pending_counts();
        let games = self.visible_games().count();
        let mut label = pending_label(available, updating);
        if label.is_empty() {
            label = "no updates".into();
        }
        // The list and the tray still show what the failed ones had waiting.
        let failed = self.failed_names();
        if !failed.is_empty() {
            label.push_str(&format!(" on the launchers that answered. Check failed: {}", failed.join(", ")));
        }
        if self.user_started {
            self.say(format!(
                "Refresh finished. {}, {label}.{}",
                plural(games, "game"),
                if changed.is_empty() {
                    String::new()
                } else {
                    format!(" Changed: {changed}.")
                }
            ));
        } else if !changed.is_empty() || available != self.pending_before {
            self.say(if changed.is_empty() {
                format!("{}{}.", label[..1].to_uppercase(), &label[1..])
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
        // An uninstalled launcher is not a failed check: nothing of it is kept.
        let gone = |id: &str| self.prefs.hidden.contains(id) || matches!(self.lanes.get(id), Some(Lane::Absent));
        let prev = self.last_snapshot.as_ref().map(|s| without_launchers(s, gone));
        let stored = keep_failed_lanes(prev.as_ref(), next.clone());
        self.last_snapshot = Some(stored.clone());
        self.prefs.last_seen = Some(stored);
        let earlier = std::mem::take(&mut self.snapshot_from_earlier_session);
        // The stored check keeps both rows of a Ubisoft game from Steam, so the
        // second one is not new when Steam is hidden; as a change it is told once.
        let mut listed = next.games.clone();
        listed.retain(|k, _| !view::steam_key(k).is_some_and(|s| next.games.contains_key(&s)));
        let changes = prev.as_ref().map(|prev| {
            diff_snapshots(
                &prev.games,
                &listed,
                |l| prev.ok.iter().any(|x| x == l) && next.ok.iter().any(|x| x == l),
                |k| self.prefs.ignored.contains_key(k),
            )
        });
        let changes = changes.unwrap_or_default();
        add_to_history(&mut self.prefs.history, &changes, now);
        self.save_prefs();
        let Some(prev) = prev else { return String::new() };
        let text = changes_text(&changes);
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
        if self.busy_actions.contains_key(&key) {
            return;
        }
        self.busy_actions.insert(key.clone(), (ask, Instant::now()));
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
            Ask::News => "What's new",
        };
        let done = move |key, r: Result<(), String>| ActionDone {
            key,
            is_error: r.is_err(),
            update: ask == Ask::Update,
            text: match r {
                Ok(()) if ask == Ask::Update => ok_text.clone(),
                Ok(()) => String::new(),
                Err(e) => format!("{failed} failed: {e}"),
            },
        };
        let (worker, worker_key) = (done.clone(), key.clone());
        let open_news = self.backend.open_news.clone();
        let started = spawn(move || {
            let r = match ask {
                Ask::News => open_news(&id),
                _ => act(&action, &launcher, &id, ask != Ask::Launch),
            };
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
        let animations = self.animations.load(std::sync::atomic::Ordering::Relaxed);
        if self.look != Some((contrast, animations)) {
            self.look = Some((contrast, animations));
            contrast::set(ctx, contrast);
            theme::apply(ctx, contrast, animations);
            ctx.request_repaint(); // what is behind this frame's `Ui` has the old colour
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
        let covers = self.prefs.layout == GameLayout::Covers && contrast::of(ctx).is_none();
        let tiles = self.view == View::Overview || covers;
        if let (Some(f), Some(_)) = (focused, at) {
            // Else egui moves focus to the widget above or below, a button too.
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    f,
                    egui::EventFilter {
                        vertical_arrows: true,
                        horizontal_arrows: tiles,
                        ..Default::default()
                    },
                )
            });
        }
        let applies = |letter| logic::list_key_applies(letter, at.is_some(), focused.is_none(), self.prefs.single_keys);
        let (letters, arrows) = (applies(true), applies(false));
        let (down, up, next, back) = ctx.input_mut(|i| {
            let mut key = |on, key| on && i.consume_key(Modifiers::NONE, key);
            let (down, up) = (key(arrows, Key::ArrowDown), key(arrows, Key::ArrowUp));
            let next = key(letters, Key::J) | key(arrows && tiles, Key::ArrowRight);
            (down, up, next, key(letters, Key::K) | key(arrows && tiles, Key::ArrowLeft))
        });
        let order = &self.stops.order;
        let last = order.len().saturating_sub(1);
        let forward = down || next;
        if (forward || up || back) && !order.is_empty() {
            let to = match at.flatten() {
                None if forward => 0,
                None => last,
                // Tiles: to the one below or above, not to the next one.
                Some(i) if tiles && (down || up) => {
                    let place = |id: &Id| ctx.read_response(*id).map_or((0.0, 0.0), |r| (r.rect.left(), r.rect.top()));
                    logic::row_step(&order.iter().map(place).collect::<Vec<_>>(), i, down)
                }
                Some(i) if forward => (i + 1).min(last),
                Some(i) => i.saturating_sub(1),
            };
            let id = order[to];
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
        ui.set_style(ctx.style_of(ctx.theme())); // it was made before the look changed
        self.watch_list_input(&ctx);
        self.handle_keys(&ctx);
        self.icons.poll(&ctx);
        self.covers.poll(&ctx);
        if self.hold().is_zero() {
            for id in std::mem::take(&mut self.unpainted) {
                self.paint(&id);
            }
        }
        self.check_view();
        self.find_hero(&ctx);
        // For one more frame egui drops focus from everything outside the closed dialog.
        if self.focus_back.is_some() && self.dialog.is_none() {
            if ctx.memory(|m| m.top_modal_layer().is_none()) {
                ctx.memory_mut(|m| m.request_focus(self.focus_back.take().unwrap()));
            } else {
                ctx.request_repaint();
            }
        }
        let modal = self.dialog.is_some();
        self.said_in_dialog = modal;
        if modal {
            // egui keeps pointer and keyboard inside the dialog; this also takes
            // everything behind it away from screen readers (an inert background).
            ctx.accesskit_node_builder(ui.unique_id(), |n| n.set_hidden());
        }
        let status = egui::Panel::bottom("status")
            .frame(theme::status_bar(ui))
            .show_separator_line(false);
        let bar = status.show(ui, |ui| self.status_bar(ui)).response.rect;
        theme::edge(ui, bar.left_top(), bar.right_top());
        let width = if ui.available_width() < theme::NARROW {
            theme::SIDEBAR_NARROW
        } else {
            theme::SIDEBAR
        };
        let side = egui::Panel::left("sidebar").resizable(false).exact_size(width);
        let side = side.frame(theme::sidebar(ui)).show_separator_line(false);
        let bar = side.show(ui, |ui| self.sidebar_ui(ui)).response.rect;
        theme::edge(ui, bar.right_top(), bar.right_bottom());
        let mut rows = 0;
        self.stops = Stops::default();
        let page = egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::of(ui).canvas));
        let page = page.show(ui, |ui| {
            rows = match self.view {
                View::Overview => self.overview_page(ui),
                _ => self.games_page(ui),
            };
        });
        self.list_rect = page.response.rect;
        self.dialogs_ui(&ctx);
        self.after_menu_ui(&ctx);
        self.covers.end_frame();
        theme::focus_ring(&ctx);
        let m = &mut self.metrics;
        m.frames += 1;
        m.rows_last_frame = rows;
        m.ui_time += t0.elapsed();
        if m.first_frame_ms.is_none() {
            m.first_frame_ms = m.start.map(|s| s.elapsed().as_millis());
        }
    }

    fn copy_report(&mut self, ctx: &egui::Context) {
        let once = |r: &ProviderResult| r.games.iter().filter(|g| !on_steam_row(&self.lanes, g)).cloned().collect();
        let lanes: Vec<(String, Vec<Game>)> = self.ok_results().map(|(id, r)| (self.label(id), once(r))).collect();
        if lanes.iter().all(|(_, g)| g.is_empty()) {
            self.say("Nothing to copy yet.");
            return;
        }
        let report = view::build_report(
            &lanes,
            &self.failed_names(),
            &self.hidden_names(),
            |g| self.is_ignored(&view::game_key(g)),
            self.prefs.sort,
            &view::format_date_time(now_ms() / 1000).unwrap_or_default(),
        );
        // PORT: egui does not say whether the clipboard took the text.
        ctx.copy_text(report);
        self.say("Library report sent to the clipboard.");
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let mut dirty = false;
        ui.add_space(3.0); // for the focus ring
        let every = REFRESH_CHOICES.map(|m| (m, if m == 0 { "Off".into() } else { format!("{m} min") }));
        let (changed, first) = choice(ui, "Auto-refresh", &mut self.prefs.refresh_minutes, &every);
        dirty |= changed;
        self.dialog_wants_focus(&first, "first");
        let themes = [(Theme::System, "System"), (Theme::Dark, "Dark"), (Theme::Light, "Light")];
        dirty |= choice(ui, "Theme", &mut self.prefs.theme, &themes).0;
        dirty |= choice(
            ui,
            "Text size",
            &mut self.prefs.text_pct,
            &TEXT_STEPS.map(|s| (s, format!("{s} %"))),
        )
        .0;
        // A contrast theme always shows the list.
        if !theme::plain(ui) {
            dirty |= choice(ui, "Show games as", &mut self.prefs.layout, &GameLayout::ALL).0;
        }

        section(ui, "Launchers");
        ui.weak("Their order in the sidebar. A hidden launcher is not checked and nothing is looked up online for it. It leaves the lists, counts, Update all and notifications until you show it again; All games names it as hidden.");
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
            let changes = ui.button("Recent changes…");
            self.dialog_wants_focus(&changes, "changes");
            if changes.clicked() {
                self.open_dialog(Dialog::History(true), "first");
            }
            if ui.button("Copy report").clicked() {
                self.copy_report(ui.ctx());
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
            "J / K: next / previous game, with focus on a game or on nothing"
        } else {
            "J / K: off"
        };
        for line in [
            "Ctrl+F: focus the filter box",
            "F5 or Ctrl+R: refresh now",
            "Ctrl+Plus / Ctrl+Minus / Ctrl+0: larger / smaller / normal text",
            "Ctrl+mouse wheel: larger / smaller text",
            list_keys,
            "Arrow keys: from game to game, once focus is on one",
            "Enter: open the game's window with its details, Update, Ignore and Launch",
            "Esc: close a dialog, or clear the filter",
        ] {
            ui.label(format!("• {line}"));
        }
        if ui.button("Show the introduction again").clicked() {
            self.open_intro();
        }

        section(ui, "About");
        ui.label(format!("LaunchPilot {}", crate::shell::VERSION_LABEL));
        ui.weak("Covers are pictures Steam has already stored on this PC; they are only read. Text is set in IBM Plex Sans.");
        ui.collapsing("Licence of IBM Plex Sans", |ui| ui.weak(theme::FONT_LICENCE));
        if dirty {
            self.save_prefs();
        }
    }

    /// Up, Down and Hide or Show per launcher. True if the order changed.
    fn order_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let saved = &self.prefs.lane_order;
        let known = saved.iter().filter(|id| self.all_ids.contains(id));
        let order: Vec<String> = known.chain(self.all_ids.iter().filter(|id| !saved.contains(id))).cloned().collect();
        let (mut moved, mut hide) = (None, None);
        for (i, id) in order.iter().enumerate() {
            let name = self.label(id);
            ui.scope_builder(line(ui, Id::unique(("order", id))), |ui| {
                let hidden = self.prefs.hidden.contains(id);
                theme::launcher_icon(ui, self.icons.get(id, None), &name);
                // One label in both cases: the ids of the buttons count what stands before.
                if hidden {
                    ui.weak(format!("{name} · hidden"));
                } else {
                    ui.label(&name);
                }
                let (mut up, mut down) = ((None, Id::NULL), (None, Id::NULL));
                views::at_end(ui, id, |ui| {
                    let button = |ui: &mut egui::Ui, dir: i32, on: bool| {
                        let b = theme::arrow(ui, on, dir < 0);
                        let label = format!("Move {name} {}", if dir < 0 { "up" } else { "down" });
                        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, on, &label));
                        (b.clicked().then_some(dir), b.id)
                    };
                    up = button(ui, -1, i > 0);
                    down = button(ui, 1, i + 1 < order.len());
                    let b = theme::button(
                        ui,
                        true,
                        egui::Button::new(if hidden { "Show" } else { "Hide" }).min_size(egui::vec2(56.0, 24.0)),
                    );
                    let label = if hidden {
                        format!("Show {name} again")
                    } else {
                        format!("Hide {name}")
                    };
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &label));
                    if b.clicked() {
                        hide = Some((id.clone(), !hidden));
                    }
                });
                let ((up, up_id), (down, down_id)) = (up, down);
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
        if let Some((id, on)) = hide {
            self.set_hidden(&id, on);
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
            ui.colored_label(theme::of(ui).error, text);
        }
        ui.weak(
            "No notification is shown while the window is visible and focused. Quiet hours follow this PC's clock; an update found during them is notified when they end, if it is still pending. They can be set only while \"Notify me\" is on. With the tray icon off, Start with Windows opens the normal window instead.",
        );
        if !self.shell_error.is_empty() {
            ui.colored_label(theme::of(ui).error, &self.shell_error);
        }
        dirty
    }
}

/// A line of Settings: what it is about, and its choices next to each other.
/// Returns whether another one was picked, and the one in use.
fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, about: &str, value: &mut T, all: &[(T, impl AsRef<str>)]) -> (bool, egui::Response) {
    const LABEL: f32 = 110.0;
    let before = *value;
    let mut used = None;
    ui.scope_builder(line(ui, Id::unique(("choice", about))), |ui| {
        let label = ui.label(about).rect.width();
        ui.add_space((LABEL - label).max(0.0));
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, (v, name)) in all.iter().enumerate() {
            let on = before == *v;
            let r = theme::segment(ui, name.as_ref(), on, i == 0, i + 1 == all.len());
            let spoken = format!("{about}: {}", name.as_ref());
            r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::RadioButton, true, on, &spoken));
            if r.clicked() {
                *value = *v;
            }
            if on || used.is_none() {
                used = Some(r);
            }
        }
    });
    (*value != before, used.expect("there is a choice"))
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
    mark_heading(&ui.strong(text), text);
}

/// Makes a label a heading for screen readers. A label's text is its value; a
/// heading's name is its label, so it would have none without this.
fn mark_heading(r: &egui::Response, text: &str) {
    r.ctx.accesskit_node_builder(r.id, |n| {
        n.set_role(egui::accesskit::Role::Heading);
        n.set_label(text);
        n.clear_value();
    });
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

#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod shots;
#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod ui_tests {
    //! Headless egui_kittest tests: they query the same AccessKit tree a
    //! screen reader gets. The backend is fake, so nothing is ever started.
    use super::*;
    use egui::Color32;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    use std::sync::Mutex;

    pub(super) fn fake(calls: Arc<Mutex<Vec<String>>>) -> Backend {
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

    /// A desktop on which everything works and nothing is real.
    pub(super) fn fake_shell() -> ShellParts {
        ShellParts {
            shell: Box::new(FakeShell(Arc::default())),
            settings: Settings::default(),
            events: channel().1,
        }
    }

    pub(super) fn harness(calls: Arc<Mutex<Vec<String>>>) -> Harness<'static, App> {
        harness_with(fake(calls))
    }

    pub(super) fn harness_with(backend: Backend) -> Harness<'static, App> {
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
        // Most tests are about the full list.
        app.view = View::All;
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

    pub(super) fn last_said(h: &Harness<'static, App>) -> String {
        h.state().said.last().map_or(String::new(), |m| m.text.clone())
    }

    /// The texts of the live region, joined.
    pub(super) fn all_said(h: &Harness<'static, App>) -> String {
        h.state().said.iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join("|")
    }

    /// Focus it and press Enter; also for controls that are scrolled out of view.
    pub(super) fn press(h: &mut Harness<'static, App>, label: &str) {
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

    pub(super) fn click(h: &mut Harness<'static, App>, label: &str) {
        h.get_by_label(label).click();
        h.run();
    }

    /// Steps the UI until `done`, for results that arrive from worker threads.
    pub(super) fn until(h: &mut Harness<'static, App>, what: &str, done: impl Fn(&App) -> bool) {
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

    pub(super) type Games = Arc<Mutex<Vec<(&'static str, UpdateStatus)>>>;

    /// One Steam lane whose games the test changes between refreshes.
    pub(super) fn changing(games: Games) -> Backend {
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

    pub(super) fn refresh_and_wait(h: &mut Harness<'static, App>) {
        h.state_mut().refresh(false);
        until(h, "the refresh", |a| !a.refresher.busy());
    }

    /// Review r7 M2: a refresh must never leave focus on another game.
    #[test]
    fn focus_stays_on_the_same_game_when_the_list_changes() {
        use UpdateStatus::*;
        for layout in [GameLayout::Covers, GameLayout::List] {
            let games: Games = Arc::new(Mutex::new(vec![("B", UpdateAvailable), ("C", UpToDate), ("D", UpToDate)]));
            let mut h = harness_with(changing(games.clone()));
            h.state_mut().prefs.layout = layout;
            h.run();
            h.get_by_label("C, Up to date, Steam").focus();
            h.run();
            // C moves to the front, A appears.
            *games.lock().unwrap() = vec![("A", UpToDate), ("B", UpToDate), ("C", UpdateAvailable), ("D", UpToDate)];
            refresh_and_wait(&mut h);
            h.get_by_label("A, Up to date, Steam");
            assert!(h.get_by_label("C, Update available, Steam").is_focused());
            if layout == GameLayout::List {
                h.get_by_label("Update C: asks Steam to verify it").focus();
                h.run();
                assert!(h.get_by_label("Update C: asks Steam to verify it").is_focused());
            }
            // The focused game itself goes away: focus is dropped, not handed on.
            *games.lock().unwrap() = vec![("A", UpdateAvailable), ("B", UpToDate), ("D", UpToDate)];
            refresh_and_wait(&mut h);
            assert_eq!(h.ctx.memory(|m| m.focused()), None);
        }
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
        assert!(h.get_by_label("Auto-refresh: 30 min").is_focused());
        assert!(hidden_from_readers(&h, "Check now") && hidden_from_readers(&h, "Dota 2, Up to date, Steam"));
        assert!(!hidden_from_readers(&h, "Auto-refresh: 30 min"));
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
                std::thread::sleep(Duration::from_millis(1500));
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
        std::thread::sleep(Duration::from_millis(1600));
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
    fn enter_opens_a_game_and_a_held_enter_does_not_start_it() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut h = harness(calls.clone());
        h.get_by_label("Dota 2, Up to date, Steam").focus();
        h.run();
        for _ in 0..5 {
            h.key_down(Key::Enter);
            h.run();
        }
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Dota 2");
        assert!(h.get_by_label("Launch Dota 2").is_focused());
        assert!(calls.lock().unwrap().is_empty());
        h.key_up(Key::Enter);
        h.key_press(Key::Escape);
        h.run();
        assert!(h.get_by_label("Dota 2, Up to date, Steam").is_focused());
        // Pressed on purpose it starts the game, once, and the window closes.
        press(&mut h, "Dota 2, Up to date, Steam");
        h.key_press(Key::Enter);
        until(&mut h, "the action", |a| a.dialog.is_none() && a.busy_actions.is_empty());
        assert_eq!(*calls.lock().unwrap(), ["steam:570:false"]);
        assert!(h.state().dialog.is_none());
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
    pub(super) fn updates(calls: Arc<Mutex<Vec<String>>>, ea_fails: bool) -> Backend {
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
        h.get_by_label("Send 1 request and open 2 launchers for 5 of 5 games?");
        h.get_by_label_contains("Steam: 1 game. LaunchPilot asks Steam to verify each one");
        h.get_by_label_contains("EA app: 2 games. LaunchPilot only opens EA app; you start the updates there.");
        h.get_by_label("Known download size: 1 KB (1 of 5 selected games); size unknown for 4 games.");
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
        assert_eq!(*calls.lock().unwrap(), ["ea::true", "gog::true", "steam:1:true"]);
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
        h.get_by_label("The list changed after this dialog opened. Check it again.");
        h.get_by_label("Send 2 requests for 2 of 2 games?");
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
        h.get_by_label("Steam: Libraries on network drives are not read.");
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
        h.get_by_label("B, Up to date, Steam").hover();
        h.run();
        *games.lock().unwrap() = vec![("A", UpToDate), ("B", UpToDate)];
        refresh_and_wait(&mut h);
        assert!(h.query_by_label("A, Up to date, Steam").is_none());
        assert!(h.state().next_wake() <= POINTER_HOLD);
        h.event(egui::Event::PointerGone);
        h.run();
        h.get_by_label("A, Up to date, Steam");
    }

    #[test]
    fn escape_clears_the_filter_and_keeps_the_focus_in_the_box() {
        let mut h = harness(Arc::default());
        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run();
        h.get_by_label("Search games").type_text("dota");
        h.run();
        assert!(h.query_by_label("Counter-Strike 2, Update available, Steam").is_none());
        h.key_press(Key::Escape);
        h.run();
        assert_eq!(h.state().query, "");
        assert!(h.get_by_label("Search games").is_focused());
        h.get_by_label("Counter-Strike 2, Update available, Steam");
    }

    #[test]
    fn ignoring_in_a_games_window_keeps_the_focus_and_gives_it_back_to_the_game() {
        use UpdateStatus::*;
        let games: Games = Arc::new(Mutex::new(vec![("A", UpdateAvailable), ("B", UpdateAvailable)]));
        let mut h = harness_with(changing(games));
        press(&mut h, "A, Update available, Steam");
        // The strip under its cover has the same name, but is hidden behind the window.
        let update = "Update A: asks Steam to verify it";
        assert!(h.get_all_by_label(update).any(|b| b.is_focused()));
        press(&mut h, "Ignore this update of A");
        assert!(h.get_by_label("Restore A: stop ignoring its update").is_focused());
        assert!(h.query_by_label("Update A: asks Steam to verify it").is_none());
        press(&mut h, "Close");
        assert!(h.get_by_label("A, Update available, Steam, ignored").is_focused());
        // Ignored games come last.
        let left = |h: &Harness<'static, App>, name: &str| h.get_by_label(name).rect().left();
        assert!(left(&h, "A, Update available, Steam, ignored") > left(&h, "B, Update available, Steam"));
        press(&mut h, "A, Update available, Steam, ignored");
        press(&mut h, "Restore A: stop ignoring its update");
        assert!(h.get_by_label("Ignore this update of A").is_focused());
        assert!(h.state().prefs.ignored.is_empty());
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
    fn games_buttons_and_failures_are_in_the_accessibility_tree() {
        use egui_kittest::kittest::NodeT;
        let mut h = harness(Arc::default());
        for layout in ["Layout: List", "Layout: Covers"] {
            click(&mut h, layout);
            for name in ["Counter-Strike 2, Update available, Steam", "Dota 2, Up to date, Steam"] {
                let role = h.get_by_label(name).accesskit_node().role();
                assert_eq!(role, egui::accesskit::Role::ListItem);
            }
            let update = h.query_by_label("Update Counter-Strike 2: asks Steam to verify it");
            assert!(update.is_some(), "{layout}");
            h.get_by_label("GOG Galaxy: check failed, config locked");
            h.get_by_label("Retry GOG Galaxy");
            assert!(
                h.query_by_label_contains("Epic").is_none(),
                "an absent launcher is only named at the end"
            );
        }
    }

    #[test]
    fn rows_are_compact() {
        let mut h = harness(Arc::default());
        click(&mut h, "Layout: List");
        let row = |h: &Harness<'static, App>, name: &str| h.get_by_label(name).rect();
        let (top, update) = (
            row(&h, "Counter-Strike 2, Update available, Steam"),
            row(&h, "Update Counter-Strike 2: asks Steam to verify it"),
        );
        let next = row(&h, "Dota 2, Up to date, Steam");
        assert!((top.center().y - update.center().y).abs() < 2.0, "{top:?} {update:?}");
        assert!(top.expand(0.5).contains_rect(update), "{top:?} {update:?}");
        assert_eq!(next.top() - top.top(), theme::ROW);
        click(&mut h, "Settings");
        let (a, b) = (row(&h, "Move Steam down"), row(&h, "Move GOG Galaxy down"));
        assert!(b.top() - a.top() < 66.0, "{a:?} {b:?}");
    }

    #[test]
    fn update_click_goes_through_the_backend_once_and_reports_what_was_done() {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut h = harness(calls.clone());
        click(&mut h, "Layout: List");
        h.get_by_label("Update Counter-Strike 2: asks Steam to verify it").click();
        h.run_steps(2);
        until(&mut h, "the answer", |a| !a.row_msgs.is_empty());
        assert_eq!(*calls.lock().unwrap(), ["steam:730:true"]);
        // Spoken once via the polite live status line (accesskit_windows maps
        // Live::Polite to UIA LiveSetting), and kept in the game's window.
        use egui_kittest::kittest::NodeT;
        let text = "Asked Steam to verify \"Counter-Strike 2\"";
        let live = h.get_by_label_contains(text).accesskit_node().live();
        assert_eq!(live, egui::accesskit::Live::Polite);
        h.state_mut().said.clear();
        click(&mut h, "Counter-Strike 2, Update available, Steam");
        h.get_by_label_contains(text);
    }

    #[test]
    fn ignore_moves_the_update_out_of_the_counts_and_restore_brings_it_back() {
        let mut h = harness(Arc::default());
        h.get_by_label("Overview, 1 update");
        press(&mut h, "Counter-Strike 2, Update available, Steam");
        press(&mut h, "Ignore this update of Counter-Strike 2");
        assert!(h.state().prefs.ignored.contains_key("steam:730"));
        press(&mut h, "Close");
        h.get_by_label("Overview");
        h.get_by_label("All games, 1 game");
        h.state_mut().view = View::Launcher("steam".into());
        h.run();
        h.get_by_label_contains("1 game · 1 ignored");
        h.get_by_label("Counter-Strike 2, Update available, Steam, ignored");
    }

    #[test]
    fn search_and_status_chips_filter_rows() {
        let mut h = harness(Arc::default());
        h.get_by_label("Show Up to date, 1 game").click();
        h.run();
        assert!(h.query_by_label("Counter-Strike 2, Update available, Steam").is_none());
        h.get_by_label("Dota 2, Up to date, Steam");
        h.get_by_label("Show All, 2 games").click();
        h.get_by_label("Search games").focus();
        h.run();
        h.get_by_label("Search games").type_text("dota");
        h.run();
        assert!(h.query_by_label("Counter-Strike 2, Update available, Steam").is_none());
    }

    #[test]
    fn j_and_k_move_from_game_to_game() {
        let mut h = harness(Arc::default());
        click(&mut h, "Layout: List");
        h.ctx.memory_mut(|m| m.stop_text_input());
        let layout = h.ctx.memory(|m| m.focused());
        if let Some(id) = layout {
            h.ctx.memory_mut(|m| m.surrender_focus(id));
        }
        h.run();
        let (cs, dota) = ("Counter-Strike 2, Update available, Steam", "Dota 2, Up to date, Steam");
        for (key, name) in [(Key::J, cs), (Key::J, dota), (Key::J, dota), (Key::K, cs), (Key::ArrowDown, dota)] {
            h.key_press(key);
            h.run();
            assert!(h.get_by_label(name).is_focused(), "{key:?} to {name}");
        }
        // From a button inside a row, J moves on from that row.
        h.get_by_label("Update Counter-Strike 2: asks Steam to verify it").focus();
        h.run();
        h.key_press(Key::J);
        h.run();
        assert!(h.get_by_label(dota).is_focused());
        h.state_mut().prefs.single_keys = false;
        h.key_press(Key::K);
        h.run();
        assert!(h.get_by_label(dota).is_focused(), "single keys are off");
        h.state_mut().prefs.single_keys = true;
        // Focus on a toolbar control: single letters do nothing (WCAG 2.1.4).
        h.get_by_label("Check now").focus();
        h.run();
        h.key_press(Key::J);
        h.run();
        assert!(h.get_by_label("Check now").is_focused());
    }

    #[test]
    fn a_changed_filter_is_spoken_after_typing_pauses() {
        let mut h = harness(Arc::default());
        h.get_by_label("Show Up to date, 1 game").click();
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

    /// 1000 games of one launcher.
    pub(super) fn thousand() -> Backend {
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

    /// Games out of view keep their place, their name and their focus stop.
    #[test]
    fn games_out_of_view_are_not_drawn_but_stay_reachable() {
        let mut h = harness_with(thousand());
        h.state_mut().prefs.sort = SortMode::Name;
        click(&mut h, "Layout: List");
        let name = |i: u32| format!("Game {i:04}, Update available, Steam");
        let update = |i: u32| format!("Update Game {i:04}: asks Steam to verify it");
        assert!(h.query_by_label(&update(1)).is_some());
        assert!(h.query_by_label(&update(900)).is_none(), "not drawn");
        assert_eq!(h.get_all_by_label_contains(", Update available, Steam").count(), 1000);
        // Focus on a row far away (list keys, a screen reader) scrolls to it and draws it.
        h.get_by_label(&name(900)).focus();
        h.run();
        assert!(h.get_by_label(&name(900)).is_focused());
        assert!(h.state().list_rect.contains(h.get_by_label(&update(900)).rect().center()));
        h.key_press(Key::J);
        h.run();
        assert!(h.get_by_label(&name(901)).is_focused());
        // Tab goes to that row's own button.
        h.key_press(Key::Tab);
        h.run();
        assert!(h.get_by_label(&update(901)).is_focused());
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
        let name_901 = update(901);
        let button = h.get_by_label(&name_901);
        assert!(!h.state().list_rect.contains(button.rect().center()), "scrolled out of view");
        assert!(button.is_focused());
        assert!(h.query_by_label(&update(900)).is_none());
        // A screen reader's click on a far row opens its window, as on any row.
        h.get_by_label(&name(500)).click_accesskit();
        h.run_steps(10);
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Game 0500");
        assert!(h.get_all_by_label(&update(500)).any(|n| n.is_focused()));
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
        h.state_mut().confirm_update_all(View::All, None);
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
        let before = rings(&h);
        h.get_by_label("Counter-Strike 2, Update available, Steam").focus();
        h.run();
        assert_eq!(rings(&h), before + 1);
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
    fn frame_time_with_1000_games() {
        let mut h = harness_with(thousand());
        for (view, layout) in [
            (View::Overview, GameLayout::Covers),
            (View::All, GameLayout::Covers),
            (View::All, GameLayout::List),
        ] {
            h.state_mut().view = view.clone();
            h.state_mut().prefs.layout = layout;
            h.run_steps(5);
            let (before, frames) = (h.state().metrics.ui_time, h.state().metrics.frames);
            h.run_steps(60);
            let (t, n) = (h.state().metrics.ui_time - before, h.state().metrics.frames - frames);
            eprintln!("FRAME {view:?} {layout:?}: {:.2} ms", t.as_secs_f64() * 1000.0 / n as f64);
        }
    }
}
