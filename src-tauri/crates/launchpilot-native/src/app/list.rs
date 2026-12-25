//! The game list: a collapsible lane per launcher, its rows, the launchers
//! without a game list and the ones that were not found.

use super::*;
use launchpilot_core::art::Art;

/// Tab order for the list keys (J/K and the arrows).
#[derive(Default)]
pub(super) struct Stops {
    /// Lane headers and rows, in screen order.
    pub order: Vec<Id>,
    /// Every focusable widget in the list -> its header or row in `order`
    /// (None: the widget is in the list but in no lane).
    pub at: HashMap<Id, Option<usize>>,
    /// Other widgets that scroll with the list.
    pub near: Vec<Id>,
}

impl Stops {
    fn push(&mut self, id: Id) -> usize {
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

/// Rows this far outside the view are still drawn in full.
const ROW_MARGIN: f32 = 200.0;

/// What is needed to stand in for a row that is out of view.
pub(super) struct DrawnRow {
    height: f32,
    /// The row's own focus stop, then its buttons.
    ids: Vec<Id>,
}

/// What the rows of one lane have in common.
#[derive(Clone, Copy)]
struct LaneInfo<'a> {
    result: &'a ProviderResult,
    name: &'a str,
    /// The latest check failed; these are the games of an older one.
    stale: bool,
}

/// The accessible name of a row.
fn row_name(g: &Game, lane: &LaneInfo, ignored: bool) -> String {
    let mut name = format!("{}, {}, {}", g.name, status_label(g.status), lane.name);
    if ignored {
        name.push_str(", ignored");
    }
    if lane.stale {
        name.push_str(", from an older check");
    }
    name
}

/// A group with a role and name for screen readers.
fn group(ui: &mut egui::Ui, salt: (&str, &str), role: egui::accesskit::Role, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().scope_id(Id::unique(salt)), |ui| {
        add(ui);
        let bounds = node_bounds(ui.min_rect());
        ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
            n.set_role(role);
            n.set_label(name);
            n.set_bounds(bounds);
        });
    });
}

const LIST: egui::accesskit::Role = egui::accesskit::Role::List;

/// Widths of the columns after the name, in rows wide enough for columns.
const STATUS_WIDTH: f32 = 150.0;
const SIZE_WIDTH: f32 = 88.0;
/// Update, Ignore or Restore, Launch.
const ACTION_WIDTHS: [f32; 3] = [98.0, 58.0, 58.0];
/// From this width on a row has columns.
const COLUMNS_FROM: f32 = 640.0;

/// A `Ui` with its own id at a fixed place. egui keeps focus by widget id, and
/// automatic ids are positional: without fixed ids a refresh that adds or removes
/// a row or a button would leave focus on another game's Update or Launch (review
/// r7 M2). The ids are also the same in every layout.
fn place(ui: &mut egui::Ui, id: (&str, &str), min: egui::Pos2, width: f32, layout: egui::Layout) -> egui::Ui {
    let rect = egui::Rect::from_min_size(min, egui::vec2(width, ui.spacing().interact_size.y));
    let scope = Id::unique(("row", id));
    ui.new_child(egui::UiBuilder::new().scope_id(scope).max_rect(rect).layout(layout))
}

fn in_line() -> egui::Layout {
    egui::Layout::left_to_right(egui::Align::Center)
}

impl App {
    /// Returns the number of rows drawn.
    pub(super) fn list_ui(&mut self, ui: &mut egui::Ui) -> usize {
        if !self.first_pass_done {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| n.set_busy());
        }
        // Taken out for this frame, so drawing it needs no copy of every game.
        let lanes = std::mem::take(&mut self.shown);
        let order: Vec<String> = self.shown_order.iter().filter(|id| self.view.covers(id)).cloned().collect();
        let overview = self.view == View::Overview;
        let query = self.query.trim().to_string();
        let (mut rows, mut matching, mut any_lane, mut any_shown) = (0, 0, false, false);
        let (mut retry, mut open_view) = (None, None);
        for id in &order {
            let name = self.label(id);
            match lanes.get(id) {
                // The Overview's title already says "Checking launchers…".
                Some(Lane::Loading) if !overview => {
                    ui.weak(format!("{name}: loading…"));
                }
                Some(lane) => match lane.result() {
                    Some(r) if !r.games.is_empty() => {
                        any_lane = true;
                        if let Some((drawn, matched)) = self.lane_ui(ui, id, &name, lane, r, &mut retry, &mut open_view) {
                            any_shown = true;
                            rows += drawn;
                            matching += matched;
                        }
                    }
                    _ => {
                        if let Lane::Error {
                            message,
                            failed_at,
                            retrying,
                            ..
                        } = lane
                        {
                            let at = view::format_time_ms(*failed_at, now_ms());
                            theme::card(ui).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    let color = theme::of(ui).error;
                                    ui.colored_label(color, format!("{name}: check failed at {at}: {message}"));
                                    self.retry_button(ui, *retrying, id, &name, &mut retry);
                                });
                            });
                        }
                    }
                },
                None => {}
            }
        }
        let connected: Vec<&ProviderResult> = order
            .iter()
            .filter_map(|id| match lanes.get(id) {
                Some(Lane::Ok { result, .. }) if result.games.is_empty() && !overview => Some(result),
                _ => None,
            })
            .collect();
        if !connected.is_empty() {
            ui.add_space(6.0);
            ui.weak("Installed, no games listed:");
            group(ui, ("connected", ""), LIST, "Installed, no games listed", |ui| {
                for r in connected {
                    self.connected_ui(ui, r);
                }
            });
        }
        let answered = lanes.values().any(|l| matches!(l, Lane::Ok { .. } | Lane::Error { .. }));
        self.shown = lanes;
        if let Some(id) = retry {
            self.retry(&id);
        }
        if let Some(v) = open_view {
            self.query.clear();
            self.set_view(v);
            self.focus_nav = true;
            ui.ctx().request_repaint();
        }

        let mut empty_text = String::new();
        if self.first_pass_done && !answered {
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
            empty_text = bits.join(" ");
        } else if self.filtering() && any_lane && !any_shown {
            // With no text the Overview's own title already says that nothing is pending.
            if !query.is_empty() {
                let among = if overview { " among the pending updates" } else { "" };
                empty_text = format!("No games match \"{query}\"{among}.");
            } else if !overview {
                empty_text = "No games with this status.".into();
            }
        }
        if !empty_text.is_empty() {
            ui.label(&empty_text);
            if !answered && ui.button("Look again").clicked() {
                self.refresh(true);
            }
        }
        self.filter_result = (matching, empty_text);
        if self.view == View::All {
            self.hidden_ui(ui);
            self.not_found_ui(ui);
        }
        rows
    }

    /// Named here, so a hidden launcher is not taken for a missing one.
    fn hidden_ui(&mut self, ui: &mut egui::Ui) {
        let ids = self.hidden_ids();
        if ids.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.weak("Hidden by you, not checked:");
        let mut show = None;
        let mut buttons = Vec::new();
        group(ui, ("hidden", ""), LIST, "Hidden launchers", |ui| {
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
        ui.add_space(6.0);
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

    fn retry_button(&mut self, ui: &mut egui::Ui, retrying: bool, id: &str, name: &str, retry: &mut Option<String>) {
        let scope = egui::UiBuilder::new().scope_id(Id::unique(("retry", id)));
        ui.scope_builder(scope, |ui| {
            let b = theme::button(ui, !retrying, egui::Button::new(if retrying { "Retrying…" } else { "Retry" }));
            b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !retrying, format!("Retry {name}")));
            let lane = self.stops.order.len().checked_sub(1);
            self.stops.at.insert(b.id, lane);
            if b.clicked() {
                *retry = Some(id.to_string());
            }
        });
    }

    /// An installed launcher whose games LaunchPilot cannot list, or that has none.
    fn connected_ui(&mut self, ui: &mut egui::Ui, r: &ProviderResult) {
        let name = self.label(r.id);
        let key = format!("{}:", r.id);
        group(ui, ("open", r.id), egui::accesskit::Role::ListItem, &name, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(theme::ROW_ICON), egui::Sense::hover());
                theme::icon(ui, rect, self.icons.get(r.id, None), &name);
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
                let idle = !self.busy_actions.contains(&key);
                let b = theme::button(ui, idle, egui::Button::new("Open"));
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, format!("Open {name}")));
                self.stops.at.insert(b.id, None);
                if b.clicked() {
                    let launcher = Game {
                        launcher: r.id,
                        ..Default::default()
                    };
                    self.run_action(&launcher, &name, Ask::Open);
                }
            });
            if let Some(n) = &r.notice {
                ui.weak(n);
            }
            self.row_msg_ui(ui, &key);
        });
    }

    /// Returns (rows drawn, rows that match the filter); None: not shown at all.
    #[allow(clippy::too_many_arguments)]
    fn lane_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        name: &str,
        lane: &Lane,
        r: &ProviderResult,
        retry: &mut Option<String>,
        open_view: &mut Option<View>,
    ) -> Option<(usize, usize)> {
        let query = self.query.trim().to_string();
        let (filter, filtering) = (self.active_filter(), self.filtering());
        let overview = self.view == View::Overview;
        let own_view = matches!(self.view, View::Launcher(_));
        let (mut pending, mut rest, mut ignored) = (Vec::new(), Vec::new(), Vec::new());
        let mut in_lane = (0, 0, 0); // up to date, unknown, ignored: also those the filter hides
        for g in &r.games {
            let is_ignored = self.is_ignored(&view::game_key(g));
            let part = if is_ignored {
                in_lane.2 += 1;
                &mut ignored
            } else if logic::is_pending_status(g.status) {
                &mut pending
            } else {
                if g.status == UpdateStatus::UpToDate {
                    in_lane.0 += 1;
                } else {
                    in_lane.1 += 1;
                }
                &mut rest
            };
            if view::matches(g, name, is_ignored, &query, filter) {
                part.push(g);
            }
        }
        let matched = pending.len() + rest.len() + ignored.len();
        let stale = match lane {
            Lane::Error { message, retrying, .. } => Some((message, *retrying)),
            _ => None,
        };
        // The Overview also keeps a lane whose check failed: its Retry is there.
        let keep = overview && query.is_empty() && stale.is_some();
        if filtering && matched == 0 && !keep {
            return None;
        }
        let visible = || r.games.iter().filter(|g| !self.is_ignored(&view::game_key(g)));
        let (available, updating) = count_pending(visible().map(|g| g.status));
        let (badge, badge_colors) = match (stale.is_some(), available > 0) {
            (true, _) => ("check failed".to_string(), theme::BadgeKind::Failed),
            (_, true) => (pending_label(available, updating), theme::BadgeKind::Waiting),
            _ => (pending_label(available, updating), theme::BadgeKind::Quiet),
        };
        let mut meta = vec![plural(visible().count(), "game")];
        let sizes: Vec<u64> = visible().filter_map(|g| g.size_bytes).collect();
        if !sizes.is_empty() {
            let mut size = view::format_size(Some(sizes.iter().fold(0, |a, b| a.saturating_add(*b))));
            if sizes.len() < visible().count() {
                size.push_str(&format!(" (size known for {} of {})", sizes.len(), visible().count()));
            }
            meta.push(size);
        }
        if in_lane.2 > 0 {
            meta.push(format!("{} ignored", in_lane.2));
        }
        let now = now_ms();
        let at = |t: u64| view::format_time_ms(t, now);
        let tip = match lane {
            Lane::Ok { checked_at, .. } => {
                meta.push(format!("data from {}", at(*checked_at)));
                format!("Read {}", view::rel_time(*checked_at, now))
            }
            Lane::Error {
                failed_at, last: Some(l), ..
            } => {
                meta.push(format!("check failed {}", at(*failed_at)));
                meta.push(format!("data from {}", at(l.checked_at)));
                "The latest check failed; the list below is from the last check that worked".into()
            }
            _ => String::new(),
        };
        let meta = meta.join(" · ");

        // Open by default with updates or after a failed check. Fixed at the first
        // answer, so ignoring the last update does not snap the lane shut under
        // the user's pointer. PORT: the web app recomputes it on every render.
        let default_open = stale.is_some() || available + updating > 0;
        let own_state = *self.open_state.entry(id.to_string()).or_insert(default_open);
        // In its own view the lane is the whole page and does not fold; a filter
        // opens it for its matches without changing the choice. The Overview has
        // a choice of its own.
        let overview_open = self.overview_open.get(id).copied().unwrap_or(true);
        let open = own_view || (overview && (overview_open || !query.is_empty())) || (!overview && (filtering || own_state));
        let info = LaneInfo {
            result: r,
            name,
            stale: stale.is_some(),
        };
        let mut rows = 0;
        theme::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let header = theme::lane_header(
                ui,
                Id::unique(("lane", id)),
                &theme::LaneHeader {
                    icon: self.icons.get(id, None),
                    name,
                    running: r.running == Some(true),
                    badge: &badge,
                    badge_colors,
                    meta: &meta,
                    open: (!own_view).then_some(open),
                },
            )
            .on_hover_text(tip);
            let running = if r.running == Some(true) { ", running" } else { "" };
            let comma = if badge.is_empty() { "" } else { ", " };
            let spoken = format!("{name}{running}{comma}{badge}, {meta}");
            let role = if own_view {
                egui::accesskit::Role::Heading
            } else {
                egui::accesskit::Role::Button
            };
            header.widget_info(|| egui::WidgetInfo::labeled(role, true, &spoken));
            if !own_view {
                ui.ctx().accesskit_node_builder(header.id, |n| n.set_expanded(open));
                self.stops.push(header.id);
                if header.clicked() {
                    if overview && query.is_empty() {
                        self.overview_open.insert(id.to_string(), !open);
                    } else if !filtering {
                        self.open_state.insert(id.to_string(), !open);
                    }
                }
            }
            if open {
                if let Some((message, retrying)) = stale {
                    let color = theme::of(ui).error;
                    ui.colored_label(
                        color,
                        format!("Check failed: {message}. Showing the list from the last check that worked; statuses may be out of date and are left out of the counts and Update all."),
                    );
                    self.retry_button(ui, retrying, id, name, retry);
                }
                if let Some(n) = &r.notice {
                    ui.weak(n);
                }
                if !pending.is_empty() {
                    group(ui, ("pending", id), LIST, &format!("{name}: needs update"), |ui| {
                        self.rows_ui(ui, &pending, &info, false);
                    });
                    rows += pending.len();
                }
                if overview {
                    let others = in_lane.0 + in_lane.1 + in_lane.2;
                    if others > 0 {
                        self.show_all_ui(ui, id, name, r.games.len(), open_view);
                    }
                } else if rest.len() + ignored.len() > 0 {
                    let counts = [(in_lane.0, "up to date"), (in_lane.1, "unknown"), (in_lane.2, "ignored")];
                    let bits: Vec<String> = counts.iter().filter(|c| c.0 > 0).map(|(n, t)| format!("{n} {t}")).collect();
                    let default = own_view || available + updating == 0;
                    let rest_open = filtering || self.rest_open.get(id).copied().unwrap_or(default);
                    let r = fold(ui, Id::unique(("rest", id)), &bits.join(" · "), rest_open);
                    self.stops.push(r.id);
                    if !filtering && r.clicked() {
                        self.rest_open.insert(id.to_string(), !rest_open);
                    }
                    if rest_open {
                        group(ui, ("rest list", id), LIST, &format!("{name}: other games"), |ui| {
                            self.rows_ui(ui, &rest, &info, false);
                            self.rows_ui(ui, &ignored, &info, true);
                        });
                        rows += rest.len() + ignored.len();
                    }
                }
            }
            // The row that should get focus is not on screen.
            if self.focus_now.as_ref().is_some_and(|(l, _)| l == id) {
                self.focus_now = None;
                if !own_view {
                    header.request_focus();
                } else if let Some(id) = self.refresh_btn {
                    ui.memory_mut(|m| m.request_focus(id));
                }
            }
        });
        Some((rows, matched))
    }

    /// The Overview lists only the pending games of a launcher: the way to the others.
    fn show_all_ui(&mut self, ui: &mut egui::Ui, id: &str, name: &str, games: usize, open_view: &mut Option<View>) {
        let scope = egui::UiBuilder::new().scope_id(Id::unique(("show all", id)));
        ui.scope_builder(scope, |ui| {
            let b = ui.button(format!("Show all {} in {name}", plural(games, "game")));
            let lane = self.stops.order.len().checked_sub(1);
            self.stops.at.insert(b.id, lane);
            if b.clicked() {
                *open_view = Some(View::Launcher(id.into()));
            }
        });
    }

    /// Rows under each other, or tiles next to each other.
    fn rows_ui(&mut self, ui: &mut egui::Ui, games: &[&Game], lane: &LaneInfo, ignored: bool) {
        let tiles = self.prefs.density == Density::Tiles;
        let (full, gap) = (ui.available_width(), theme::GAP);
        let columns = if tiles {
            (((full + gap) / (theme::TILE_MIN + gap)) as usize).max(1)
        } else {
            1
        };
        let width = (full - gap * (columns as f32 - 1.0)) / columns as f32;
        if tiles {
            ui.spacing_mut().item_spacing.y = gap;
        }
        for (n, line) in games.chunks(columns).enumerate() {
            let min = ui.cursor().min;
            if n > 0 && !tiles {
                theme::row_line(ui, min.y - ui.spacing().item_spacing.y / 2.0);
            }
            let left = |i: usize| min.x + i as f32 * (width + gap);
            let keys: Vec<String> = line.iter().map(|g| view::game_key(g)).collect();
            if let Some(height) = self.stand_in_height(ui, min, &keys) {
                for (i, g) in line.iter().enumerate() {
                    let rect = egui::Rect::from_min_size(egui::pos2(left(i), min.y), egui::vec2(width, height));
                    self.stand_in(ui, g, &keys[i], rect, lane, ignored);
                }
                ui.allocate_space(egui::vec2(full, height));
                continue;
            }
            let backs: Vec<_> = line.iter().map(|_| ui.painter().add(egui::Shape::Noop)).collect();
            let mut height: f32 = 0.0;
            for (i, g) in line.iter().enumerate() {
                let at = n * columns + i;
                let neighbour = games.get(at + 1).or(at.checked_sub(1).and_then(|i| games.get(i)));
                let row = self.row_ui(
                    ui,
                    g,
                    (egui::pos2(left(i), min.y), width),
                    lane,
                    ignored,
                    neighbour.map(|g| view::game_key(g)),
                );
                height = height.max(row.height);
                self.drawn_rows.insert(keys[i].clone(), row);
            }
            if tiles {
                for (i, back) in backs.into_iter().enumerate() {
                    let rect = egui::Rect::from_min_size(egui::pos2(left(i), min.y), egui::vec2(width, height));
                    ui.painter().set(back, theme::tile(ui, rect));
                }
            }
            ui.allocate_space(egui::vec2(full, height));
        }
    }

    /// The height of a line of rows if none of them has to be drawn: a row must be
    /// drawn in or near the view, when it never was (height and ids unknown), with
    /// a message, or holding the focus.
    // shortcut: a height is measured again only when the row is next drawn, so after a refresh or
    // a new window width the scroll bar can be slightly off; measure all again if that shows.
    fn stand_in_height(&self, ui: &egui::Ui, min: egui::Pos2, keys: &[String]) -> Option<f32> {
        let focused = ui.memory(|m| m.focused());
        let mut height: f32 = 0.0;
        for key in keys {
            let row = self.drawn_rows.get(key)?;
            if self.row_msgs.contains_key(key)
                || focused.is_some_and(|f| row.ids.contains(&f))
                || self.focus_now.as_ref().is_some_and(|(_, k)| k == key)
            {
                return None;
            }
            height = height.max(row.height);
        }
        let rect = egui::Rect::from_min_size(min, egui::vec2(1.0, height));
        let view = ui.clip_rect().expand(ROW_MARGIN);
        (!view.y_range().intersects(rect.y_range())).then_some(height)
    }

    /// A row out of view: only its focus stop, with the same id and name as the
    /// real one, so the list keys, Tab and screen readers still find it.
    fn stand_in(&mut self, ui: &mut egui::Ui, g: &Game, key: &str, rect: egui::Rect, lane: &LaneInfo, ignored: bool) {
        let id = self.drawn_rows[key].ids[0];
        let r = ui.interact(rect, id, egui::Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, row_name(g, lane, ignored)));
        // Only a screen reader can click here: draw the row, then go to its first button.
        if r.clicked() {
            self.focus_next = Some((g.launcher.into(), key.into()));
        }
        self.stops.push(id);
    }

    /// Draws one game at `at` (left top, width) and takes no space for it.
    fn row_ui(
        &mut self,
        ui: &mut egui::Ui,
        g: &Game,
        (min, width): (egui::Pos2, f32),
        lane: &LaneInfo,
        ignored: bool,
        neighbour: Option<String>,
    ) -> DrawnRow {
        let key = view::game_key(g);
        let k = key.as_str();
        let tile = self.prefs.density == Density::Tiles;
        let pad = if tile { theme::TILE_PADDING } else { 0.0 };
        let (min, width) = (min + egui::Vec2::splat(pad), width - 2.0 * pad);
        let columns = !tile && width >= COLUMNS_FROM;
        let gap = theme::GAP;
        let icon = theme::ROW_ICON;
        let line_height = ui.spacing().interact_size.y;
        let icon_top = min.y + if tile { 0.0 } else { (line_height - icon) / 2.0 };
        let icon_size = if tile { theme::COVER } else { egui::Vec2::splat(icon) };
        let icon_rect = egui::Rect::from_min_size(egui::pos2(min.x, icon_top), icon_size);
        if ui.is_rect_visible(icon_rect) {
            match tile.then(|| self.covers.get(g.launcher, &g.id, Art::Portrait)).flatten() {
                Some(cover) => theme::cover(ui, icon_rect, cover),
                None => theme::icon(ui, icon_rect, self.icons.get(g.launcher, Some(&g.id)), &g.name),
            }
        }
        let inner = min.x + icon_size.x + gap;
        let actions = ACTION_WIDTHS.iter().sum::<f32>() + 2.0 * gap;
        let right = min.x + width - if columns { actions + gap } else { 0.0 };
        let size_left = right - SIZE_WIDTH;
        let status_left = if columns { size_left - gap - STATUS_WIDTH } else { inner };

        // The row's focus stop; its accessible name summarises the row.
        let name_width = if columns { status_left - gap } else { right } - inner;
        let layout = egui::Layout::top_down(egui::Align::Min);
        let mut cell = place(ui, (k, "name"), egui::pos2(inner, min.y), name_width, layout);
        let name = RichText::new(&g.name).strong();
        let row = cell.add(egui::Button::selectable(false, name).frame(false).wrap());
        row.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, row_name(g, lane, ignored)));
        let stop = self.stops.push(row.id);
        let mut ids = vec![row.id];
        let mut bottom = min.y + cell.min_rect().height().max(line_height);

        // Next to the name, or under it with the size at the right end.
        let status_top = if columns { min.y } else { bottom };
        if let Some(s) = view::size_text(g) {
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            let mut cell = place(ui, (k, "size"), egui::pos2(size_left, status_top), SIZE_WIDTH, layout);
            let l = cell.add(egui::Label::new(RichText::new(s).weak()).extend());
            if view::APPROX_SIZE_LAUNCHERS.contains(&g.launcher) {
                l.on_hover_text("Approximate: the installer's own size estimate");
            }
        }
        let mut cell = place(ui, (k, "status"), egui::pos2(status_left, status_top), STATUS_WIDTH, in_line());
        status_chip(&mut cell, g);
        if ignored {
            cell.add(egui::Label::new(RichText::new("Ignored").weak()).extend())
                .on_hover_text("Left out of the counts, notifications and Update all");
        }
        if !columns {
            bottom += line_height;
        }
        let details_left = inner;
        let details_width = min.x + width - details_left;
        if columns {
            self.actions_ui(ui, g, k, lane, ignored, neighbour, egui::pos2(right + gap, min.y), true, &mut ids);
            bottom = self.details_ui(ui, g, k, lane, egui::pos2(details_left, bottom), details_width);
        } else {
            bottom = self.details_ui(ui, g, k, lane, egui::pos2(details_left, bottom + 2.0), details_width);
            let at = egui::pos2(details_left, bottom + 3.0);
            self.actions_ui(ui, g, k, lane, ignored, neighbour, at, false, &mut ids);
            if ids.len() > 1 {
                bottom = at.y + line_height;
            }
        }
        // Enter on the row moves to its first button (web handleListKeys).
        let wanted = self.focus_now.as_ref().is_some_and(|(_, f)| f == k);
        if wanted {
            self.focus_now = None;
        }
        if row.clicked() || wanted {
            let id = *ids.get(1).unwrap_or(&row.id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        self.stops.at.extend(ids.iter().map(|id| (*id, Some(stop))));
        bottom = bottom.max(icon_rect.bottom());
        DrawnRow {
            height: bottom - min.y + 2.0 * pad,
            ids,
        }
    }

    /// Update, Ignore or Restore, Launch: in fixed columns, or one after another.
    #[allow(clippy::too_many_arguments)]
    fn actions_ui(
        &mut self,
        ui: &mut egui::Ui,
        g: &Game,
        key: &str,
        lane: &LaneInfo,
        ignored: bool,
        neighbour: Option<String>,
        mut at: egui::Pos2,
        columns: bool,
        ids: &mut Vec<Id>,
    ) {
        let (r, launcher_name) = (lane.result, lane.name);
        let pending = !ignored && !lane.stale && g.status == UpdateStatus::UpdateAvailable;
        let busy = self.busy_actions.contains(key);
        let role = egui::accesskit::Role::Button;
        let mut slot = |ui: &mut egui::Ui, part: &str, column: usize, add: &mut dyn FnMut(&mut egui::Ui) -> Option<egui::Response>| {
            let mut cell = place(ui, (key, part), at, ACTION_WIDTHS[column], in_line());
            let b = add(&mut cell);
            if columns {
                at.x += ACTION_WIDTHS[column] + theme::GAP;
            } else if b.is_some() {
                at.x += cell.min_rect().width() + theme::GAP;
            }
            ids.extend(b.iter().map(|b| b.id));
            b.is_some_and(|b| b.clicked())
        };
        let update = slot(ui, "update", 0, &mut |ui| {
            if !(pending && r.can_update) {
                return None;
            }
            let (text, name, tip) = if view::update_is_request(g.launcher) {
                (
                    "Update",
                    format!("Update {}: asks {launcher_name} to verify it", g.name),
                    format!("Ask {launcher_name} to verify this game"),
                )
            } else {
                (
                    "Open launcher",
                    format!("Open launcher to update {}: opens {launcher_name}", g.name),
                    format!("Open {launcher_name} to update it there"),
                )
            };
            let b = theme::button(ui, !busy, egui::Button::new(text)).on_hover_text(tip);
            b.widget_info(|| egui::WidgetInfo::labeled(role, !busy, &name));
            Some(b)
        });
        let ignore = slot(ui, if ignored { "restore" } else { "ignore" }, 1, &mut |ui| {
            if ignored {
                let b = ui.button("Restore");
                b.widget_info(|| egui::WidgetInfo::labeled(role, true, format!("Restore {}: stop ignoring its update", g.name)));
                return Some(b);
            }
            pending.then(|| {
                let b = ui.button("Ignore").on_hover_text("Leave this update out of the counts, notifications and Update all. It ends when the game is next seen up to date or on a new build.");
                b.widget_info(|| egui::WidgetInfo::labeled(role, true, format!("Ignore this update of {}", g.name)));
                b
            })
        });
        let launch = slot(ui, "launch", 2, &mut |ui| {
            r.can_launch.then(|| {
                let b = theme::button(ui, !busy, egui::Button::new("Launch"));
                b.widget_info(|| egui::WidgetInfo::labeled(role, !busy, format!("Launch {}", g.name)));
                b
            })
        });
        if update {
            self.run_action(g, launcher_name, Ask::Update);
        }
        if launch {
            self.run_action(g, launcher_name, Ask::Launch);
        }
        if ignore && ignored {
            self.prefs.ignored.remove(key);
            self.save_prefs();
            self.focus_next = Some((g.launcher.into(), key.into()));
        } else if ignore {
            let entry = IgnoredEntry {
                label: format!("{} ({launcher_name})", g.name),
                build: g.installed_build.clone(),
            };
            self.prefs.ignored.insert(key.into(), entry);
            self.say(format!(
                "Ignoring this update of \"{}\". It stays listed with the lane's other games; Restore it there or in Settings.",
                g.name
            ));
            self.save_prefs();
            // This row moves away; go on with the next one.
            self.focus_next = Some((g.launcher.into(), neighbour.unwrap_or_default()));
        }
    }

    /// The lines under the name; returns where they end.
    fn details_ui(&self, ui: &mut egui::Ui, g: &Game, key: &str, lane: &LaneInfo, min: egui::Pos2, width: f32) -> f32 {
        let parts = view::sub_line(g, lane.result.can_update, now_ms() / 1000);
        let mut cell = place(ui, (key, "details"), min, width, egui::Layout::top_down(egui::Align::Min));
        let ui = &mut cell;
        ui.spacing_mut().interact_size.y = 0.0;
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
        if !parts.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if let (UpdateStatus::Updating, Some(total), Some(done)) = (g.status, g.update_bytes_total, g.update_bytes_done) {
                    let part = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                    let bar = theme::progress(ui, part);
                    ui.ctx()
                        .accesskit_node_builder(bar.id, |n| n.set_label(format!("Download progress for {}", g.name)));
                }
                for (i, p) in parts.iter().enumerate() {
                    // The dot stays with the text before it when the line breaks.
                    let dot = if i + 1 < parts.len() { " ·" } else { "" };
                    let l = ui.weak(format!("{}{dot}", p.text));
                    if let Some(t) = p.tip {
                        l.on_hover_text(t);
                    }
                }
            });
        }
        if let Some(why) = view::reason_line(g) {
            ui.weak(why);
        }
        self.row_msg_ui(ui, key);
        min.y + ui.min_rect().height()
    }

    fn row_msg_ui(&self, ui: &mut egui::Ui, key: &str) {
        let Some(m) = self.row_msgs.get(key) else { return };
        if m.is_error {
            ui.colored_label(theme::of(ui).error, &m.text);
        } else {
            ui.label(&m.text);
        }
    }
}

/// `theme::fold_header` with its state for screen readers.
fn fold(ui: &mut egui::Ui, id: Id, label: &str, open: bool) -> egui::Response {
    let r = theme::fold_header(ui, id, label, open);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, label));
    ui.ctx().accesskit_node_builder(r.id, |n| n.set_expanded(open));
    r
}
