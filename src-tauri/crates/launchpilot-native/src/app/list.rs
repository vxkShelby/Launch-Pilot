//! The games of the current view as covers or as a list, the launchers without
//! a game list and the ones that were not found.

use super::*;
use covers::Use;
use std::rc::Rc;
use theme::{Art, Mark, Phase};

/// Tab order for the list keys (J/K and the arrows).
#[derive(Default)]
pub(super) struct Stops {
    /// Games, in screen order.
    pub order: Vec<Id>,
    /// Every focusable widget in the list -> its game in `order`
    /// (None: the widget belongs to no game).
    pub at: HashMap<Id, Option<usize>>,
    /// Other widgets that scroll with the list.
    pub near: Vec<Id>,
}

impl Stops {
    pub fn push(&mut self, id: Id) -> usize {
        self.order.push(id);
        self.at.insert(id, Some(self.order.len() - 1));
        self.order.len() - 1
    }
}

/// (key, launcher, game id or None for the launcher).
type IconJob = (String, String, Option<String>);

/// Launcher and game icons, read one by one on a worker thread the first time
/// they come into view.
pub(super) struct Icons {
    /// None: asked for, or the launcher has none.
    seen: HashMap<String, Option<egui::TextureHandle>>,
    jobs: Option<Sender<IconJob>>,
    ready: Receiver<(String, IconPixels)>,
}

impl Icons {
    pub fn new(read: ReadIcon, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (jobs, queue) = channel::<IconJob>();
        let (tx, ready) = channel();
        let started = spawn(move || {
            for (key, launcher, game) in queue {
                if let Some(pixels) = read(&launcher, game.as_deref()) {
                    if tx.send((key, pixels)).is_err() {
                        return;
                    }
                    wake();
                }
            }
        });
        Icons {
            seen: HashMap::new(),
            jobs: started.is_ok().then_some(jobs), // without the thread: no icons
            ready,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        for (key, p) in self.ready.try_iter() {
            let (w, h) = (p.width as usize, p.height as usize);
            if w * h == 0 || p.bgra.len() != w * h * 4 {
                continue;
            }
            // An old icon without an alpha channel has 0 in every fourth byte.
            let opaque = p.bgra.iter().skip(3).step_by(4).all(|a| *a == 0);
            let pixels = p.bgra.as_chunks::<4>().0.iter();
            let rgba: Vec<u8> = pixels.flat_map(|c| [c[2], c[1], c[0], if opaque { 255 } else { c[3] }]).collect();
            let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let texture = ctx.load_texture(&key, image, egui::TextureOptions::LINEAR);
            self.seen.insert(key, Some(texture));
        }
    }

    pub fn get(&mut self, launcher: &str, game: Option<&str>) -> Option<egui::TextureId> {
        let key = format!("{launcher}:{}", game.unwrap_or_default());
        if let Some(t) = self.seen.get(&key) {
            return t.as_ref().map(|t| t.id());
        }
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send((key.clone(), launcher.into(), game.map(Into::into)));
        }
        self.seen.insert(key, None);
        None
    }
}

/// Games this far outside the view are still drawn in full.
const MARGIN: f32 = 200.0;

/// What the games of one launcher have in common.
pub(super) struct Source {
    pub name: String,
    pub can_update: bool,
    /// The latest check failed; these are the games of an older one.
    pub stale: bool,
}

/// A game to show.
#[derive(Clone)]
pub(super) struct Item<'a> {
    pub g: &'a Game,
    pub from: Rc<Source>,
    pub ignored: bool,
}

impl Item<'_> {
    pub fn key(&self) -> String {
        view::game_key(self.g)
    }

    pub fn mark(&self) -> Mark {
        if self.ignored || self.from.stale {
            Mark::Quiet(self.g.status)
        } else {
            Mark::Status(self.g.status)
        }
    }

    /// LaunchPilot can hand this update to its launcher.
    pub fn can_start(&self) -> bool {
        self.waits() && self.from.can_update
    }

    pub fn waits(&self) -> bool {
        self.mark() == Mark::Status(UpdateStatus::UpdateAvailable)
    }

    /// The accessible name of a game.
    pub fn spoken(&self) -> String {
        let mut name = format!("{}, {}, {}", self.g.name, status_label(self.g.status), self.from.name);
        if self.ignored {
            name.push_str(", ignored");
        }
        if self.from.stale {
            name.push_str(", from an older check");
        }
        name
    }
}

/// The focus stop of a game. Fixed ids: egui keeps focus by widget id, and
/// automatic ones are positional, so a refresh that adds or removes a game would
/// leave focus on another one (review r7 M2).
fn game_id(key: &str) -> Id {
    Id::unique(("game", key))
}

/// A `Ui` with its own fixed id at a fixed place, see `game_id`.
pub(super) fn place(ui: &mut egui::Ui, id: (&str, &str), rect: egui::Rect) -> egui::Ui {
    ui.new_child(
        egui::UiBuilder::new()
            .scope_id(Id::unique(("row", id)))
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    )
}

/// A group with a role and name for screen readers.
pub(super) fn group(ui: &mut egui::Ui, salt: &str, role: egui::accesskit::Role, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().scope_id(Id::unique(("group", salt))), |ui| {
        add(ui);
        let bounds = node_bounds(ui.min_rect());
        ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
            n.set_role(role);
            n.set_label(name);
            n.set_bounds(bounds);
        });
    });
}

pub(super) const LIST: egui::accesskit::Role = egui::accesskit::Role::List;

/// Update, or the way to it: (text, spoken name, tooltip).
pub(super) fn update_words(g: &Game, launcher: &str) -> (&'static str, String, String) {
    if view::update_is_request(g.launcher) {
        (
            "Update",
            format!("Update {}: asks {launcher} to verify it", g.name),
            format!("Ask {launcher} to verify this game"),
        )
    } else {
        (
            "Open",
            format!("Open launcher to update {}: opens {launcher}", g.name),
            format!("Open {launcher} to update it there"),
        )
    }
}

/// The same button while it asks, and after.
fn asking_words(g: &Game, launcher: &str) -> [String; 2] {
    let words = if view::update_is_request(g.launcher) {
        ["Asking", "Asked"]
    } else {
        ["Opening", "Opened"]
    };
    words.map(|w| format!("{w} {launcher}"))
}

/// Pressed, but not as the rest of a double click: that sends one request, also
/// when the first one is already sent.
pub(super) fn pressed_once(b: &egui::Response) -> bool {
    b.clicked() && !b.double_clicked() && !b.triple_clicked()
}

impl App {
    /// Every game shown in this view, sorted. The ones the user ignores come last.
    pub(super) fn items<'a>(&self, lanes: &'a BTreeMap<String, Lane>, sort: SortMode) -> Vec<Item<'a>> {
        let mut items = Vec::new();
        for id in self.ids.iter().filter(|id| self.view.covers(id)) {
            let Some(lane) = lanes.get(id) else { continue };
            let Some(r) = lane.result() else { continue };
            let from = Rc::new(Source {
                name: self.label(id),
                can_update: r.can_update,
                stale: matches!(lane, Lane::Error { .. }),
            });
            let own = matches!(self.view, View::Launcher(_));
            let games = r.games.iter().filter(|g| own || !on_steam_row(lanes, g));
            items.extend(games.map(|g| Item {
                g,
                from: from.clone(),
                ignored: self.is_ignored(&view::game_key(g)),
            }));
        }
        items.sort_by(|a, b| a.ignored.cmp(&b.ignored).then_with(|| view::compare_games(a.g, b.g, sort)));
        items
    }

    /// What stands for the game in this size; asks for it if it was not read yet.
    pub(super) fn picture(&mut self, ui: &egui::Ui, g: &Game, what: Use) -> (Option<egui::TextureHandle>, Option<egui::TextureId>) {
        if theme::plain(ui) {
            return (None, None);
        }
        let cover = self.covers.get(g.launcher, &g.id, what);
        // The game's own icon stands on the cover it gets without a picture.
        let none = cover.is_none() && what != Use::Thumb && self.covers.has_none(g.launcher, &g.id, what);
        let icon = none.then(|| self.icons.get(g.launcher, Some(&g.id))).flatten();
        (cover, icon)
    }

    /// Without pictures (a contrast theme) covers would be empty boxes.
    pub(super) fn layout(&self, ui: &egui::Ui) -> GameLayout {
        if theme::plain(ui) {
            GameLayout::List
        } else {
            self.prefs.layout
        }
    }

    /// Everything under the toolbar. Returns the number of games drawn or stood in for.
    pub(super) fn list_ui(&mut self, ui: &mut egui::Ui) -> usize {
        if !self.first_pass_done {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| n.set_busy());
        }
        // Taken out for this frame, so drawing it needs no copy of every game.
        let lanes = std::mem::take(&mut self.shown);
        let (query, filter) = (self.query.trim().to_string(), self.active_filter());
        let all = self.items(&lanes, self.prefs.sort);
        let any = !all.is_empty();
        let items: Vec<Item> = all
            .into_iter()
            .filter(|i| view::matches(i.g, &i.from.name, i.ignored, &query, filter))
            .collect();
        self.about_ui(ui, &lanes);
        if !items.is_empty() {
            let title = self.view_title();
            group(ui, "games", LIST, &title, |ui| match self.layout(ui) {
                GameLayout::Covers => self.covers_ui(ui, &items),
                GameLayout::List => self.rows_ui(ui, &items),
            });
        } else if !self.first_pass_done {
            ui.weak("Checking launchers…");
        }
        let connected: Vec<&ProviderResult> = self
            .ids
            .iter()
            .filter(|id| self.view.covers(id))
            .filter_map(|id| match lanes.get(id) {
                Some(Lane::Ok { result, .. }) if result.games.is_empty() => Some(result),
                _ => None,
            })
            .collect();
        if !connected.is_empty() {
            ui.add_space(10.0);
            if self.view == View::All {
                ui.weak("Installed, no games listed:");
            }
            group(ui, "connected", LIST, "Installed, no games listed", |ui| {
                for r in connected {
                    self.connected_ui(ui, r);
                }
            });
        }
        let shown = items.len();
        drop(items);
        let answered = lanes.values().any(|l| matches!(l, Lane::Ok { .. } | Lane::Error { .. }));
        self.shown = lanes;

        let mut empty_text = String::new();
        if self.first_pass_done && !answered {
            empty_text = self.nothing_found();
        } else if self.filtering() && any && shown == 0 {
            empty_text = if query.is_empty() {
                "No games with this status.".into()
            } else {
                format!("No games match \"{query}\".")
            };
        }
        if !empty_text.is_empty() {
            ui.label(&empty_text);
            if !answered && ui.button("Look again").clicked() {
                self.refresh(true);
            }
        }
        self.filter_result = (shown, empty_text);
        if self.view == View::All {
            self.hidden_ui(ui);
            self.not_found_ui(ui);
        }
        shown
    }

    /// No launcher at all: what was looked for, and what the user hid.
    pub(super) fn nothing_found(&self) -> String {
        let names = |ids: &[String]| ids.iter().map(|id| self.label(id)).collect::<Vec<_>>().join(", ");
        let mut bits = Vec::new();
        if !self.ids.is_empty() || self.prefs.hidden.is_empty() {
            bits.push(format!(
                "No supported launcher was found on this PC. LaunchPilot looked for: {}.",
                names(&self.ids)
            ));
        }
        let hidden = self.hidden_ids();
        if !hidden.is_empty() {
            bits.push(format!(
                "Hidden by you and not checked: {}. Show them again in All games or Settings.",
                names(&hidden)
            ));
        }
        bits.join(" ")
    }

    /// Totals of a launcher, what it wants to say, and why its check failed.
    fn about_ui(&mut self, ui: &mut egui::Ui, lanes: &BTreeMap<String, Lane>) {
        let own = matches!(self.view, View::Launcher(_));
        let ids: Vec<String> = self.ids.iter().filter(|id| self.view.covers(id)).cloned().collect();
        for id in &ids {
            let Some(lane) = lanes.get(id) else { continue };
            let name = self.label(id);
            if own {
                if let Some(text) = self.totals(&name, lane) {
                    ui.weak(text);
                }
            }
            if let Lane::Error { message, failed_at, .. } = lane {
                // The status bar has the short form and Retry, in every view.
                if own {
                    let at = view::format_time_ms(*failed_at, now_ms());
                    let old = if lane.result().is_some_and(|r| !r.games.is_empty()) {
                        ". Showing the list from the last check that worked; statuses may be out of date and are left out of the counts and Update all."
                    } else {
                        ""
                    };
                    let color = theme::of(ui).error;
                    ui.colored_label(color, format!("Check failed at {at}: {message}{old}"));
                    self.failed_ui(ui, id, &name, matches!(lane, Lane::Error { retrying: true, .. }));
                }
            }
            let notice = lane.result().filter(|r| !r.games.is_empty()).and_then(|r| r.notice.clone());
            if let Some(n) = notice {
                ui.weak(if own || n.starts_with(&name) { n } else { format!("{name}: {n}") });
            }
        }
    }

    /// What can be done about a failed check, on the launcher's own page.
    fn failed_ui(&mut self, ui: &mut egui::Ui, id: &str, name: &str, retrying: bool) {
        ui.add_space(6.0);
        ui.scope_builder(line(ui, Id::unique(("failed", id))), |ui| {
            let words = if retrying { "Retrying…" } else { "Retry" };
            let b = theme::button(ui, !retrying, egui::Button::new(words));
            b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !retrying, format!("Check {name} again")));
            self.stops.near.push(b.id);
            if b.clicked() {
                self.retry(id);
            }
            if let Some(launcher) = core::launcher_ids().into_iter().find(|l| *l == id) {
                self.open_button(ui, launcher, name);
            }
        });
        self.row_msg_ui(ui, &format!("{id}:"));
        ui.add_space(6.0);
    }

    /// Opens a launcher when it is pressed.
    fn open_button(&mut self, ui: &mut egui::Ui, launcher: &'static str, name: &str) {
        let idle = !self.busy_actions.contains_key(&format!("{launcher}:"));
        let b = theme::button(ui, idle, egui::Button::new("Open"));
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, format!("Open {name}")));
        self.stops.at.insert(b.id, None);
        if b.clicked() {
            let launcher = Game {
                launcher,
                ..Default::default()
            };
            self.run_action(&launcher, name, Ask::Open);
        }
    }

    /// "68 games · 1,2 TB · Steam is running · data from 17:27"
    fn totals(&self, name: &str, lane: &Lane) -> Option<String> {
        let r = lane.result().filter(|r| !r.games.is_empty())?;
        let visible = || r.games.iter().filter(|g| !self.is_ignored(&view::game_key(g)));
        let n = visible().count();
        let mut bits = vec![plural(n, "game")];
        let sizes: Vec<u64> = visible().filter_map(|g| g.size_bytes).collect();
        if !sizes.is_empty() {
            let mut size = view::format_size(Some(sizes.iter().fold(0, |a, b| a.saturating_add(*b))));
            if sizes.len() < n {
                size.push_str(&format!(" (size known for {} of {n})", sizes.len()));
            }
            bits.push(size);
        }
        if n < r.games.len() {
            bits.push(format!("{} ignored", r.games.len() - n));
        }
        // Unknown: say nothing.
        if let Some(running) = r.running {
            bits.push(format!("{name} is {}running", if running { "" } else { "not " }));
        }
        let read = match lane {
            Lane::Ok { checked_at, .. } => Some(*checked_at),
            Lane::Error { last: Some(l), .. } => Some(l.checked_at),
            _ => None,
        };
        if let Some(t) = read {
            bits.push(format!("data from {}", view::format_time_ms(t, now_ms())));
        }
        Some(bits.join(" · "))
    }

    /// Named here, so a hidden launcher is not taken for a missing one.
    fn hidden_ui(&mut self, ui: &mut egui::Ui) {
        let ids = self.hidden_ids();
        if ids.is_empty() {
            return;
        }
        ui.add_space(10.0);
        ui.weak("Hidden by you, not checked:");
        let mut show = None;
        let mut buttons = Vec::new();
        group(ui, "hidden", LIST, "Hidden launchers", |ui| {
            for id in &ids {
                let name = self.label(id);
                ui.scope_builder(line(ui, Id::unique(("hidden", id))), |ui| {
                    ui.label(&name);
                    let b = ui.button("Show");
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Show {name} again")));
                    self.stops.at.insert(b.id, None);
                    if b.clicked() {
                        show = Some((id.clone(), buttons.len()));
                    }
                    buttons.push(b.id);
                });
            }
        });
        if let Some((id, i)) = show {
            self.set_hidden(&id, false);
            // The next Show button, else the one before, else the sidebar.
            match buttons.get(i + 1).or(i.checked_sub(1).and_then(|i| buttons.get(i))) {
                Some(b) => ui.memory_mut(|m| m.request_focus(*b)),
                None => self.focus_nav = true,
            }
        }
    }

    fn not_found_ui(&mut self, ui: &mut egui::Ui) {
        let absent = |id: &&String| matches!(self.shown.get(*id), Some(Lane::Absent));
        let names: Vec<String> = self.ids.iter().filter(absent).map(|id| self.label(id)).collect();
        if !self.first_pass_done || names.is_empty() {
            return;
        }
        ui.add_space(10.0);
        let label = format!("Not found on this PC ({})", names.len());
        let r = fold(ui, Id::unique("not found"), &label, self.not_found_open);
        self.stops.near.push(r.id);
        if r.clicked() {
            self.not_found_open = !self.not_found_open;
        }
        if self.not_found_open {
            ui.weak(format!(
                "{}. LaunchPilot looked for these launchers and found no install.",
                names.join(", ")
            ));
        }
    }

    /// An installed launcher whose games LaunchPilot cannot list, or that has none.
    fn connected_ui(&mut self, ui: &mut egui::Ui, r: &ProviderResult) {
        let name = self.label(r.id);
        let key = format!("{}:", r.id);
        group(ui, &format!("open {}", r.id), egui::accesskit::Role::ListItem, &name, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(if r.running == Some(true) {
                    format!("{name} · running")
                } else {
                    name.clone()
                });
                ui.weak(if view::DETECT_ONLY.contains(&r.id) {
                    "detected; LaunchPilot can't read this launcher's game list"
                } else {
                    "no installed games found"
                });
                self.open_button(ui, r.id, &name);
            });
            if let Some(n) = &r.notice {
                ui.weak(n);
            }
            self.row_msg_ui(ui, &key);
        });
    }

    // ------------------------------------------------------------- covers
    /// As many covers next to each other as fit, `limit` lines at most.
    pub(super) fn covers_ui(&mut self, ui: &mut egui::Ui, items: &[Item]) {
        let (full, gap) = (ui.available_width(), theme::TILE_GAP);
        let columns = tile_columns(full);
        let width = tile_width(full, columns);
        let height = theme::tile_height(ui, width);
        let min = ui.cursor().min;
        let focused = ui.memory(|m| m.focused());
        for (i, item) in items.iter().enumerate() {
            let at = egui::vec2((i % columns) as f32 * (width + gap.x), (i / columns) as f32 * (height + gap.y));
            let rect = egui::Rect::from_min_size(min + at, egui::vec2(width, height));
            let r = self.stop(ui, item, rect);
            if r.clicked() {
                self.cover = Some(r.id);
            }
            // A button that has the focus stays, also when it is scrolled away.
            if in_view(ui, rect) || focused.is_some_and(|f| self.row_buttons.get(&f) == Some(&item.key())) {
                self.tile_ui(ui, item, &r);
            }
        }
        let lines = items.len().div_ceil(columns) as f32;
        ui.allocate_space(egui::vec2(full, lines * (height + gap.y) - gap.y));
    }

    /// The focus stop of a game. Every one has it, also out of view, so the list
    /// keys, Tab and screen readers find it; egui then scrolls to it.
    pub(super) fn stop(&mut self, ui: &mut egui::Ui, item: &Item, rect: egui::Rect) -> egui::Response {
        let r = ui.interact(rect, game_id(&item.key()), egui::Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, item.spoken()));
        self.stops.push(r.id);
        if r.clicked() {
            self.open_game(item.g, r.id);
        }
        r
    }

    fn tile_ui(&mut self, ui: &mut egui::Ui, item: &Item, r: &egui::Response) {
        let g = item.g;
        let (cover, icon) = self.picture(ui, g, Use::Tile);
        let (mut text, mut end) = (theme::status_word(g.status).to_string(), String::new());
        let update = item.can_start() && view::update_is_request(g.launcher);
        // "Update" only where the strip is that button.
        let waits = if update { "Update" } else { "Waiting" };
        match item.mark() {
            _ if item.ignored => text = "Ignored".into(),
            Mark::Status(UpdateStatus::UpdateAvailable) => {
                text = g.update_bytes_total.map_or(waits.into(), |b| view::format_size(Some(b)));
            }
            Mark::Quiet(UpdateStatus::UpdateAvailable) => text = waits.into(),
            Mark::Status(UpdateStatus::Updating) => {
                if let Some(p) = view::percent(g) {
                    text = p;
                    end = view::format_size(view::bytes_left(g));
                }
            }
            _ => {}
        }
        let button = update.then(|| self.strip_button(ui, item, r.rect));
        let request = if update {
            self.phase(ui, &item.key(), ui.is_rect_visible(r.rect))
        } else {
            (Phase::Idle, 1.0)
        };
        let glow = match &cover {
            Some(_) => self.covers.accent(g.launcher, &g.id, Use::Tile).unwrap_or(egui::Color32::BLACK),
            None => theme::accent_of_name(&g.name),
        };
        let tile = theme::Tile {
            art: Art {
                texture: cover.as_ref(),
                icon,
                name: &g.name,
                launcher: &item.from.name,
            },
            launcher: (!matches!(self.view, View::Launcher(_))).then(|| self.icons.get(g.launcher, None)),
            mark: item.mark(),
            text: &text,
            end: &end,
            progress: view::part_done(g).filter(|_| matches!(item.mark(), Mark::Status(_))),
            button: button.as_ref(),
            request,
            glow,
        };
        theme::tile(ui, r, &tile);
        self.menu(r, item);
        if let Some(b) = &button {
            self.menu(b, item);
        }
        r.clone().on_hover_ui(|ui| self.tip_ui(ui, item));
    }

    /// What became of the last request to update this game, and how far it is
    /// settled. `seen`: it is on screen, so it may ask for the next step's frame.
    pub(super) fn phase(&self, ui: &egui::Ui, key: &str, seen: bool) -> (Phase, f32) {
        let asked = self.busy_actions.get(key).filter(|(ask, _)| *ask == Ask::Update);
        let waited = asked.map(|(_, at)| at.elapsed());
        let shown = waited.and_then(|w| w.checked_sub(ASKING_AFTER)).map(|w| w.as_millis() as u64);
        let moving = theme::moving(ui.ctx());
        let phase = match (shown, self.row_msgs.get(key).filter(|m| m.update)) {
            (Some(ms), _) if moving => Phase::Asking((ms / DOT_MS % 3) as usize),
            (Some(_), _) => Phase::Asking(0),
            (_, Some(m)) if m.is_error => Phase::Failed,
            (_, Some(_)) => Phase::Asked,
            _ => Phase::Idle,
        };
        let next = match (shown, waited) {
            (Some(ms), _) => moving.then(|| Duration::from_millis(DOT_MS - ms % DOT_MS)),
            (_, waited) => waited.map(|w| ASKING_AFTER.saturating_sub(w)),
        };
        if let Some(t) = next.filter(|_| seen) {
            ui.ctx().request_repaint_after(t);
        }
        (phase, theme::settled(ui.ctx(), Id::unique(("request", key)), phase))
    }

    /// The strip under the cover of a waiting game hands its update to the launcher.
    fn strip_button(&mut self, ui: &mut egui::Ui, item: &Item, tile: egui::Rect) -> egui::Response {
        let key = item.key();
        let idle = !self.busy_actions.contains_key(&key);
        let (_, name, tip) = update_words(item.g, &item.from.name);
        // Also while busy: else the focus is lost and a click goes to the cover below.
        let b = ui.interact(theme::tile_strip(tile), Id::unique(("tile update", &key)), egui::Sense::click());
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, &name));
        self.stops.at.insert(b.id, Some(self.stops.order.len() - 1));
        if pressed_once(&b) {
            self.run_action(item.g, &item.from.name, Ask::Update);
        }
        self.row_buttons.insert(b.id, key);
        let note = view::update_note(item.g, item.from.can_update, now_ms() / 1000);
        // It covers the cover's own tip, so it says why too, for example "paused".
        let why = view::reason_line(item.g).map_or(String::new(), |w| format!("\n{w}"));
        b.on_hover_text(format!("{tip} · {note}{why}"))
    }

    /// The picture says neither the name nor the details for certain.
    pub(super) fn tip_ui(&self, ui: &mut egui::Ui, item: &Item) {
        ui.strong(&item.g.name);
        let mut bits = vec![item.from.name.clone(), status_label(item.g.status).to_string()];
        bits.extend(
            view::sub_line(item.g, item.from.can_update, now_ms() / 1000)
                .into_iter()
                .map(|p| p.text),
        );
        ui.label(bits.join(" · "));
        if let Some(why) = view::reason_line(item.g) {
            ui.label(why);
        }
    }

    // --------------------------------------------------------------- list
    fn rows_ui(&mut self, ui: &mut egui::Ui, items: &[Item]) {
        let min = ui.cursor().min;
        let full = ui.available_width();
        let columns = theme::Columns::new(min.x, full, !theme::plain(ui));
        let focused = ui.memory(|m| m.focused());
        for (i, item) in items.iter().enumerate() {
            let top = min + egui::vec2(0.0, i as f32 * theme::ROW);
            let rect = egui::Rect::from_min_size(top, egui::vec2(full, theme::ROW));
            let r = self.stop(ui, item, rect);
            // A button that has the focus stays, also when it is scrolled away.
            let key = item.key();
            if in_view(ui, rect) || focused.is_some_and(|f| self.row_buttons.get(&f) == Some(&key)) {
                self.row_ui(ui, item, &key, &r, &columns);
            }
        }
        ui.allocate_space(egui::vec2(full, items.len() as f32 * theme::ROW));
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, item: &Item, key: &str, r: &egui::Response, columns: &theme::Columns) {
        let g = item.g;
        let now = now_ms() / 1000;
        let (cover, icon) = self.picture(ui, g, Use::Thumb);
        let msg = self.row_msgs.get(key);
        let download = match (msg, item.mark()) {
            (Some(m), _) => m.text.clone(),
            (_, Mark::Status(UpdateStatus::Updating)) => match (view::percent(g), view::bytes_left(g)) {
                (Some(p), Some(left)) => format!("{p} · {} left", view::format_size(Some(left))),
                _ => String::new(),
            },
            (_, Mark::Status(UpdateStatus::UpdateAvailable)) => {
                let note = view::update_note(g, item.from.can_update, now);
                if g.update_bytes_total.is_some() {
                    format!("{note} to download")
                } else {
                    note
                }
            }
            (_, Mark::Status(UpdateStatus::Unknown)) => g.status_reason.clone().unwrap_or_default(),
            (_, Mark::Quiet(_)) if item.from.stale => "From an older check".into(),
            _ => String::new(),
        };
        let row = theme::Row {
            art: Art {
                texture: cover.as_ref(),
                icon,
                name: &g.name,
                launcher: &item.from.name,
            },
            launcher_icon: self.icons.get(g.launcher, None),
            mark: item.mark(),
            status: if item.ignored { "Ignored" } else { theme::status_word(g.status) },
            download: &view::shorter_notes(download),
            download_is_error: msg.is_some_and(|m| m.is_error),
            size: &view::size_text(g).unwrap_or("–".into()),
            build: g.installed_build.as_deref().unwrap_or("–"),
            // It shows what the list is sorted by; the header says which.
            last: &match self.prefs.sort {
                SortMode::LastUpdated => g.last_updated.and_then(|t| view::format_day(t, now)),
                SortMode::PlayTime => g.play_time_minutes.filter(|m| *m > 0).map(short_time),
                _ => g.last_played.and_then(|t| view::format_day(t, now)),
            }
            .unwrap_or("–".into()),
        };
        theme::row(ui, r, columns, &row);
        self.menu(r, item);
        r.clone().on_hover_ui(|ui| {
            self.tip_ui(ui, item);
            if let Some(m) = self.row_msgs.get(key) {
                ui.label(&m.text);
            }
        });
        if !item.can_start() {
            return;
        }
        let mut at = r.rect;
        at.set_left(columns.button);
        let mut cell = place(ui, (key, "update"), at);
        theme::small(&mut cell);
        let b = self.update_button(&mut cell, item, theme::primary);
        let stop = self.stops.order.len() - 1;
        self.stops.at.insert(b, Some(stop));
        self.row_buttons.insert(b, key.into());
    }

    /// Hands the update to the launcher when it is pressed.
    pub(super) fn update_button(
        &mut self,
        ui: &mut egui::Ui,
        item: &Item,
        look: impl FnOnce(&egui::Ui, &str) -> egui::Button<'static>,
    ) -> Id {
        let button = look(ui, update_words(item.g, &item.from.name).0);
        let b = theme::busy_button(ui, self.busy_actions.contains_key(&item.key()), button);
        self.asks_for_update(b, item)
    }

    /// The same in the game's own window, where there is room to say how it goes.
    pub(super) fn window_update_button(&mut self, ui: &mut egui::Ui, item: &Item) -> Id {
        let key = item.key();
        let request = self.phase(ui, &key, true);
        let busy = match self.busy_actions.get(&key) {
            Some((Ask::Update, _)) => matches!(request.0, Phase::Asking(_)),
            other => other.is_some(),
        };
        let [asking, asked] = asking_words(item.g, &item.from.name);
        let words = [update_words(item.g, &item.from.name).0, &asking, &asked];
        let b = theme::request_button(ui, busy, request, words);
        self.asks_for_update(b, item)
    }

    fn asks_for_update(&mut self, b: egui::Response, item: &Item) -> Id {
        let idle = !self.busy_actions.contains_key(&item.key());
        let (_, name, tip) = update_words(item.g, &item.from.name);
        let b = b.on_hover_text(tip);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, &name));
        if pressed_once(&b) {
            self.run_action(item.g, &item.from.name, Ask::Update);
        }
        b.id
    }

    /// Starts the game when it is pressed; None if its launcher cannot.
    pub(super) fn launch_button(
        &mut self,
        ui: &mut egui::Ui,
        g: &Game,
        text: &str,
        look: impl FnOnce(&egui::Ui, &str) -> egui::Button<'static>,
    ) -> Option<egui::Response> {
        let launchable = |l: &Lane| l.result().is_some_and(|r| r.can_launch);
        if !self.lanes.get(g.launcher).is_some_and(launchable) {
            return None;
        }
        let idle = !self.busy_actions.contains_key(&view::game_key(g));
        let button = look(ui, text);
        let b = theme::button(ui, idle, button);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, format!("Launch {}", g.name)));
        if pressed_once(&b) {
            self.run_action(g, &self.label(g.launcher), Ask::Launch);
        }
        Some(b)
    }

    pub(super) fn ignore(&mut self, g: &Game, launcher: &str) {
        let entry = IgnoredEntry {
            label: format!("{} ({launcher})", g.name),
            build: g.installed_build.clone(),
        };
        self.prefs.ignored.insert(view::game_key(g), entry);
        self.say(format!(
            "Ignoring this update of \"{}\". It stays listed at the end; restore it there or in Settings.",
            g.name
        ));
        self.save_prefs();
    }

    /// Ignores the waiting update when it is pressed, or takes that back.
    pub(super) fn ignore_button(&mut self, ui: &mut egui::Ui, item: &Item) -> Id {
        let g = item.g;
        let (text, name, tip) = if item.ignored {
            let tip = "Count this update again, and include it in notifications and Update all.";
            ("Restore", format!("Restore {}: stop ignoring its update", g.name), tip)
        } else {
            ("Ignore", format!("Ignore this update of {}", g.name), views::IGNORE_TIP)
        };
        let b = theme::button(ui, true, egui::Button::new(text)).on_hover_text(tip);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
        if b.clicked() && item.ignored {
            self.prefs.ignored.remove(&item.key());
            self.save_prefs();
        } else if b.clicked() {
            self.ignore(g, &item.from.name);
        }
        b.id
    }

    /// A right click on a game: what its window offers too, only what is possible.
    pub(super) fn menu(&mut self, r: &egui::Response, item: &Item) {
        let can_launch = self.lanes.get(item.g.launcher).and_then(Lane::result).is_some_and(|l| l.can_launch);
        if !(item.can_start() || can_launch || item.ignored || item.waits()) {
            return;
        }
        let shown = r.context_menu(|ui| {
            let look = |_: &egui::Ui, text: &str| egui::Button::new(text.to_string());
            if item.can_start() {
                self.update_button(ui, item, look);
            }
            self.launch_button(ui, item.g, "Launch", look);
            if item.ignored || item.waits() {
                self.ignore_button(ui, item);
            }
        });
        let Some(menu) = shown.map(|m| m.response).filter(|m| m.should_close()) else {
            return;
        };
        let (clicked, at) = r
            .ctx
            .input(|i| (i.pointer.primary_clicked(), i.pointer.interact_pos().zip(Some(i.time))));
        if clicked && at.is_some_and(|(pos, _)| menu.rect.contains(pos)) {
            self.menu_click = at;
        }
    }

    /// The menu closes with the first click: the rest of a double click must not
    /// reach what lies under it, so something empty lies there until it is over.
    pub(super) fn after_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((pos, at)) = self.menu_click else { return };
        let (now, delay) = (ctx.input(|i| i.time), ctx.options(|o| o.input_options.max_double_click_delay));
        if now - at >= delay {
            self.menu_click = None;
            return;
        }
        let area = egui::Area::new(Id::unique("after menu")).order(egui::Order::Foreground);
        let area = area.pivot(egui::Align2::CENTER_CENTER).fixed_pos(pos).constrain(false);
        let r = area.show(ctx, |ui| ui.allocate_response(egui::Vec2::splat(16.0), egui::Sense::click()));
        if r.inner.clicked() {
            self.menu_click = Some((pos, now)); // a third one may follow
        }
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }

    pub(super) fn row_msg_ui(&self, ui: &mut egui::Ui, key: &str) {
        let Some(m) = self.row_msgs.get(key) else { return };
        if m.is_error {
            ui.colored_label(theme::of(ui).error, &m.text);
        } else {
            ui.label(&m.text);
        }
    }
}

/// Play time for a narrow column.
pub(super) fn short_time(minutes: u64) -> String {
    let long = logic::play_time_text(minutes);
    long.trim_start_matches("Played ").trim_start_matches("about ").to_string()
}

/// Covers next to each other in this width.
pub(super) fn tile_columns(width: f32) -> usize {
    let gap = theme::TILE_GAP.x;
    (((width + gap) / (theme::TILE_MIN + gap)) as usize).max(1)
}

pub(super) fn tile_width(full: f32, columns: usize) -> f32 {
    (full - theme::TILE_GAP.x * (columns as f32 - 1.0)) / columns as f32
}

fn in_view(ui: &egui::Ui, rect: egui::Rect) -> bool {
    ui.clip_rect().expand(MARGIN).y_range().intersects(rect.y_range())
}

/// `theme::fold_header` with its state for screen readers.
fn fold(ui: &mut egui::Ui, id: Id, label: &str, open: bool) -> egui::Response {
    let r = theme::fold_header(ui, id, label, open);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, label));
    ui.ctx().accesskit_node_builder(r.id, |n| n.set_expanded(open));
    r
}
