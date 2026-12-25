//! The game list: a collapsible lane per launcher, its rows, the launchers
//! without a game list and the ones that were not found.

use super::*;

/// Tab order for the list keys (J/K and the arrows).
#[derive(Default)]
pub(super) struct Stops {
    /// Lane headers and rows, in screen order.
    pub order: Vec<Id>,
    /// Every focusable widget in the list -> its header or row in `order`
    /// (None: the widget is in the list but in no lane).
    pub at: HashMap<Id, Option<usize>>,
}

impl Stops {
    fn push(&mut self, id: Id) -> usize {
        self.order.push(id);
        self.at.insert(id, Some(self.order.len() - 1));
        self.order.len() - 1
    }

    /// Sets the id of a header that was pushed before its rows.
    fn header(&mut self, stop: usize, id: Id) {
        self.order[stop] = id;
        self.at.insert(id, Some(stop));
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

    fn get(&mut self, launcher: &str, game: Option<&str>) -> Option<egui::TextureId> {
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

impl App {
    /// Returns the number of rows drawn.
    pub(super) fn list_ui(&mut self, ui: &mut egui::Ui) -> usize {
        self.stops = Stops::default();
        if !self.first_pass_done {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| n.set_busy());
        }
        // Taken out for this frame, so drawing it needs no copy of every game.
        let lanes = std::mem::take(&mut self.shown);
        let order = self.shown_order.clone();
        let filtering = self.filtering();
        let (mut rows, mut matching, mut any_lane) = (0, 0, false);
        let mut retry = None;
        for id in &order {
            let name = self.label(id);
            match lanes.get(id) {
                Some(Lane::Loading) => {
                    ui.weak(format!("{name}: loading…"));
                }
                Some(lane) => match lane.result() {
                    Some(r) if !r.games.is_empty() => {
                        any_lane = true;
                        let (drawn, matched) = self.lane_ui(ui, id, &name, lane, r, &mut retry);
                        rows += drawn;
                        matching += matched;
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
                            ui.horizontal_wrapped(|ui| {
                                ui.colored_label(error_color(ui), format!("{name}: check failed at {at}: {message}"));
                                self.retry_button(ui, *retrying, id, &name, &mut retry);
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
                Some(Lane::Ok { result, .. }) if result.games.is_empty() => Some(result),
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

        let mut empty_text = String::new();
        if filtering && any_lane && matching == 0 {
            let query = self.query.trim();
            empty_text = if query.is_empty() {
                "No games with this status.".to_string()
            } else {
                format!("No games match \"{query}\".")
            };
            ui.label(&empty_text);
        } else if self.first_pass_done && !answered {
            let looked: Vec<String> = self.ids.iter().map(|id| self.label(id)).collect();
            empty_text = format!(
                "No supported launcher was found on this PC. LaunchPilot looked for: {}.",
                looked.join(", ")
            );
            ui.label(&empty_text);
            if ui.button("Look again").clicked() {
                self.refresh(true);
            }
        }
        self.filter_result = (matching, empty_text);
        self.not_found_ui(ui);
        rows
    }

    fn not_found_ui(&mut self, ui: &mut egui::Ui) {
        let absent = |id: &&String| matches!(self.shown.get(*id), Some(Lane::Absent));
        let names: Vec<String> = self.ids.iter().filter(absent).map(|id| self.label(id)).collect();
        if !self.first_pass_done || names.is_empty() {
            return;
        }
        ui.add_space(6.0);
        egui::CollapsingHeader::new(format!("Not found on this PC ({})", names.len()))
            .id_salt("not found")
            .show(ui, |ui| {
                ui.weak(format!(
                    "{}. LaunchPilot looked for these launchers and found no install.",
                    names.join(", ")
                ))
            });
    }

    fn retry_button(&mut self, ui: &mut egui::Ui, retrying: bool, id: &str, name: &str, retry: &mut Option<String>) {
        let scope = egui::UiBuilder::new().scope_id(Id::unique(("retry", id)));
        ui.scope_builder(scope, |ui| {
            let b = add_button(ui, !retrying, egui::Button::new(if retrying { "Retrying…" } else { "Retry" }));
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
                self.icon_ui(ui, r.id, None);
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
                let b = add_button(ui, idle, egui::Button::new("Open"));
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
            self.row_msg_ui(ui, &key);
        });
    }

    /// Fixed-size space for an icon; the icon itself once it is there.
    fn icon_ui(&mut self, ui: &mut egui::Ui, launcher: &str, game: Option<&str>) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
        if ui.is_rect_visible(rect) {
            if let Some(t) = self.icons.get(launcher, game) {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(t, rect, uv, Color32::WHITE);
            }
        }
    }

    /// Returns (rows drawn, rows that match the filter).
    fn lane_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        name: &str,
        lane: &Lane,
        r: &ProviderResult,
        retry: &mut Option<String>,
    ) -> (usize, usize) {
        let query = self.query.trim().to_string();
        let filtering = self.filtering();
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
            if view::matches(g, name, is_ignored, &query, self.filter) {
                part.push(g);
            }
        }
        let matched = pending.len() + rest.len() + ignored.len();
        if filtering && matched == 0 {
            return (0, 0);
        }
        let visible = || r.games.iter().filter(|g| !self.is_ignored(&view::game_key(g)));
        let (available, updating) = count_pending(visible().map(|g| g.status));
        let stale = match lane {
            Lane::Error { message, retrying, .. } => Some((message, *retrying)),
            _ => None,
        };

        // Two lines: name, state / counts, size, age.
        let mut state = String::new();
        if r.running == Some(true) {
            state.push_str(" · running");
        }
        let badge = if stale.is_some() {
            " · check failed".to_string()
        } else {
            match pending_label(available, updating) {
                p if p.is_empty() => p,
                p => format!(" · {p}"),
            }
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
        let v = ui.visuals();
        let (strong, weak, alert) = (
            v.strong_text_color(),
            v.weak_text_color(),
            if stale.is_some() { error_color(ui) } else { pending_color(ui) },
        );
        let font = |style: egui::TextStyle| style.resolve(ui.style());
        let (big, small) = (font(egui::TextStyle::Button), font(egui::TextStyle::Small));
        let mut title = egui::text::LayoutJob::default();
        title.append(&format!("{name}{state}"), 0.0, egui::TextFormat::simple(big.clone(), strong));
        title.append(&badge, 0.0, egui::TextFormat::simple(big, alert));
        title.append(&format!("\n{}", meta.join(" · ")), 0.0, egui::TextFormat::simple(small, weak));

        // Open by default with updates or after a failed check. Fixed at the first
        // answer, so ignoring the last update does not snap the lane shut under
        // the user's pointer. PORT: the web app recomputes it on every render.
        let default_open = stale.is_some() || available + updating > 0;
        let open = filtering || *self.open_state.entry(id.to_string()).or_insert(default_open);
        let mut rows = 0;
        let stop = self.stops.push(Id::NULL); // the header; its id is known after show()
        let mut show = |app: &mut App, ui: &mut egui::Ui| {
            if let Some((message, retrying)) = stale {
                ui.colored_label(
                    error_color(ui),
                    format!("Check failed: {message}. Showing the list from the last check that worked; statuses may be out of date and are left out of the counts and Update all."),
                );
                app.retry_button(ui, retrying, id, name, retry);
            }
            if let Some(n) = &r.notice {
                ui.weak(n);
            }
            let info = LaneInfo {
                result: r,
                name,
                stale: stale.is_some(),
            };
            if !pending.is_empty() {
                group(ui, ("pending", id), LIST, &format!("{name}: needs update"), |ui| {
                    app.rows_ui(ui, &pending, &info, false);
                });
                rows += pending.len();
            }
            if rest.len() + ignored.len() == 0 {
                return;
            }
            let counts = [(in_lane.0, "up to date"), (in_lane.1, "unknown"), (in_lane.2, "ignored")];
            let bits: Vec<String> = counts.iter().filter(|c| c.0 > 0).map(|(n, t)| format!("{n} {t}")).collect();
            let rest_default = available + updating == 0;
            let rest_open = filtering || app.rest_open.get(id).copied().unwrap_or(rest_default);
            let stop = app.stops.push(Id::NULL);
            let resp = egui::CollapsingHeader::new(bits.join(" · "))
                .id_salt("rest")
                .open(Some(rest_open))
                .show(ui, |ui| {
                    group(ui, ("rest", id), LIST, &format!("{name}: other games"), |ui| {
                        app.rows_ui(ui, &rest, &info, false);
                        app.rows_ui(ui, &ignored, &info, true);
                    });
                    rest.len() + ignored.len()
                });
            rows += resp.body_returned.unwrap_or(0);
            app.stops.header(stop, resp.header_response.id);
            if !filtering && resp.header_response.clicked() {
                app.rest_open.insert(id.to_string(), !rest_open);
            }
        };
        let mut atoms = egui::Atoms::default();
        if let Some(t) = self.icons.get(id, None) {
            atoms.push_right(egui::Image::from_texture((t, egui::Vec2::splat(16.0))));
        }
        atoms.push_right(egui::WidgetText::from(title));
        let header = egui::CollapsingHeader::new(atoms)
            .id_salt(("lane", id))
            .wrap_mode(egui::TextWrapMode::Wrap)
            .open(Some(open));
        let resp = header.show(ui, |ui| show(self, ui));
        let header = resp.header_response.on_hover_text(tip);
        self.stops.header(stop, header.id);
        if !filtering && header.clicked() {
            self.open_state.insert(id.to_string(), !open);
        }
        // The row that should get focus is not on screen.
        if self.focus_now.as_ref().is_some_and(|(l, _)| l == id) {
            self.focus_now = None;
            header.request_focus();
        }
        (rows, matched)
    }

    fn rows_ui(&mut self, ui: &mut egui::Ui, games: &[&Game], lane: &LaneInfo, ignored: bool) {
        for (i, g) in games.iter().enumerate() {
            let key = view::game_key(g);
            if self.stand_in(ui, g, &key, lane, ignored) {
                continue;
            }
            let neighbour = games.get(i + 1).or(i.checked_sub(1).and_then(|i| games.get(i)));
            let top = ui.cursor().top();
            let ids = self.row_ui(ui, g, lane, ignored, neighbour.map(|g| view::game_key(g)));
            let row = DrawnRow {
                height: ui.cursor().top() - top - ui.spacing().item_spacing.y,
                ids,
            };
            self.drawn_rows.insert(key, row);
        }
    }

    /// A row out of view: only its space and its focus stop, with the same id and
    /// name as the real one, so the list keys, Tab and screen readers still find
    /// it. False if the row has to be drawn: in or near the view, never drawn yet
    /// (height and ids unknown), with a message, or holding the focus.
    // shortcut: a height is measured again only when the row is next drawn, so after a refresh or
    // a new window width the scroll bar can be slightly off; measure all again if that shows.
    fn stand_in(&mut self, ui: &mut egui::Ui, g: &Game, key: &str, lane: &LaneInfo, ignored: bool) -> bool {
        let Some(row) = self.drawn_rows.get(key) else { return false };
        let size = egui::vec2(ui.available_width(), row.height);
        let rect = egui::Rect::from_min_size(ui.cursor().min, size);
        let focused = ui.memory(|m| m.focused());
        if ui.clip_rect().expand(ROW_MARGIN).intersects(rect)
            || self.row_msgs.contains_key(key)
            || focused.is_some_and(|f| row.ids.contains(&f))
            || self.focus_now.as_ref().is_some_and(|(_, k)| k == key)
        {
            return false;
        }
        let id = row.ids[0];
        ui.allocate_space(size);
        let r = ui.interact(rect, id, egui::Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, row_name(g, lane, ignored)));
        // Only a screen reader can click here: draw the row, then go to its first button.
        if r.clicked() {
            self.focus_next = Some((g.launcher.into(), key.into()));
        }
        self.stops.push(id);
        true
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, g: &Game, lane: &LaneInfo, ignored: bool, neighbour: Option<String>) -> Vec<Id> {
        let key = view::game_key(g);
        let (r, launcher_name) = (lane.result, lane.name);
        let pending = !ignored && !lane.stale && g.status == UpdateStatus::UpdateAvailable;
        // The row's focus stop, then its buttons.
        let mut ids: Vec<Id> = Vec::new();
        // egui keeps focus by widget id, and automatic ids are positional. Without
        // fixed ids, a refresh that adds or removes a row or a button would leave
        // focus on another game's Update or Launch (review r7 M2). So each row has
        // its own explicit id (`push_id` is not enough: it still mixes in the
        // position), and every optional widget below uses up one id when absent.
        ui.scope_builder(line(ui, Id::unique(("row", &key))), |ui| {
            self.icon_ui(ui, g.launcher, Some(&g.id));
            status_chip(ui, g);
            // The row's focus stop; its accessible name summarises the row.
            let row = ui.add(egui::Button::selectable(false, RichText::new(&g.name).strong()).frame(false));
            row.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ListItem, true, row_name(g, lane, ignored)));
            let stop = self.stops.push(row.id);
            ids.push(row.id);
            // `extend`: a label that breaks across lines would use more than one id.
            if ignored {
                ui.add(egui::Label::new(RichText::new("Ignored").weak()).extend())
                    .on_hover_text("Left out of the counts, notifications and Update all");
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if let Some(s) = view::size_text(g) {
                let l = ui.add(egui::Label::new(RichText::new(s).weak()).extend());
                if view::APPROX_SIZE_LAUNCHERS.contains(&g.launcher) {
                    l.on_hover_text("Approximate: the installer's own size estimate");
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            let busy = self.busy_actions.contains(&key);
            if pending && r.can_update {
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
                let b = add_button(ui, !busy, egui::Button::new(text)).on_hover_text(tip);
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !busy, &name));
                ids.push(b.id);
                if b.clicked() {
                    self.run_action(g, launcher_name, Ask::Update);
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if pending {
                let b = ui.button("Ignore").on_hover_text("Leave this update out of the counts, notifications and Update all. It ends when the game is next seen up to date or on a new build.");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Ignore this update of {}", g.name)));
                ids.push(b.id);
                if b.clicked() {
                    let entry = IgnoredEntry {
                        label: format!("{} ({launcher_name})", g.name),
                        build: g.installed_build.clone(),
                    };
                    self.prefs.ignored.insert(key.clone(), entry);
                    self.say(format!(
                        "Ignoring this update of \"{}\". It stays listed with the lane's other games; Restore it there or in Settings.",
                        g.name
                    ));
                    self.save_prefs();
                    // This row moves away; go on with the next one.
                    self.focus_next = Some((g.launcher.into(), neighbour.unwrap_or_default()));
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if ignored {
                let b = ui.button("Restore");
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Restore {}: stop ignoring its update", g.name)));
                ids.push(b.id);
                if b.clicked() {
                    self.prefs.ignored.remove(&key);
                    self.save_prefs();
                    self.focus_next = Some((g.launcher.into(), key.clone()));
                }
            } else {
                ui.skip_ahead_auto_ids(1);
            }
            if r.can_launch {
                let b = add_button(ui, !busy, egui::Button::new("Launch"));
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !busy, format!("Launch {}", g.name)));
                ids.push(b.id);
                if b.clicked() {
                    self.run_action(g, launcher_name, Ask::Launch);
                }
            }
            // Enter on the row moves to its first button (web handleListKeys).
            let wanted = self.focus_now.as_ref().is_some_and(|(_, k)| *k == key);
            if wanted {
                self.focus_now = None;
            }
            if row.clicked() || wanted {
                let id = *ids.get(1).unwrap_or(&row.id);
                ui.memory_mut(|m| m.request_focus(id));
            }
            self.stops.at.extend(ids.iter().map(|id| (*id, Some(stop))));
        });
        let parts = view::sub_line(g, r.can_update, now_ms() / 1000);
        let details = |ui: &mut egui::Ui| {
            ui.add_space(24.0);
            if let (UpdateStatus::Updating, Some(total), Some(done)) = (g.status, g.update_bytes_total, g.update_bytes_done) {
                let part = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                let bar = ui.add(egui::ProgressBar::new(part).desired_width(80.0).desired_height(8.0));
                ui.ctx()
                    .accesskit_node_builder(bar.id, |n| n.set_label(format!("Download progress for {}", g.name)));
            }
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    ui.weak("·");
                }
                let l = ui.weak(&p.text);
                if let Some(t) = p.tip {
                    l.on_hover_text(t);
                }
            }
        };
        if !parts.is_empty() {
            ui.horizontal_wrapped(details);
        }
        if let Some(why) = view::reason_line(g) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(24.0);
                ui.weak(why);
            });
        }
        self.row_msg_ui(ui, &key);
        ids
    }

    fn row_msg_ui(&self, ui: &mut egui::Ui, key: &str) {
        let Some(m) = self.row_msgs.get(key) else { return };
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
