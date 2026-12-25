//! Which part of the library the window shows: the sidebar, the title bar, the
//! filters above the list and the Overview. Every number here is counted from
//! the last read of the launchers.

use super::*;
use launchpilot_core::logic::overview_counts;
use theme::{Glyph, NavIcon, NavItem};
use view::format_size;

/// Not saved: every start opens on the Overview.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) enum View {
    /// Totals, pending updates and failed checks.
    #[default]
    Overview,
    All,
    Launcher(String),
}

impl View {
    pub fn covers(&self, launcher: &str) -> bool {
        match self {
            View::Launcher(id) => id == launcher,
            _ => true,
        }
    }
}

/// Games of the current view that match the search text.
#[derive(Default)]
pub(super) struct Tally {
    /// Per entry of `StatusFilter::CHOICES`, without ignored games and old lists.
    by_status: [usize; 5],
    /// All rows the list shows with the status filter that is on.
    pub listed: usize,
}

/// `text` as one button of `n`, for example "Show Updating, 3 games".
fn chip_name(name: &str, n: Option<usize>) -> String {
    match n {
        Some(n) => format!("Show {name}, {}", plural(n, "game")),
        None => format!("Show {name}"),
    }
}

impl App {
    pub(super) fn view_title(&self) -> String {
        match &self.view {
            View::Overview => "Overview".into(),
            View::All => "All games".into(),
            View::Launcher(id) => self.label(id),
        }
    }

    /// The Overview lists pending updates whatever the status filter says.
    pub(super) fn active_filter(&self) -> StatusFilter {
        if self.view == View::Overview {
            StatusFilter::Pending
        } else {
            self.filter
        }
    }

    pub(super) fn tally(&self) -> Tally {
        let mut t = Tally::default();
        let (query, filter) = (self.query.trim(), self.active_filter());
        for (id, lane) in self.shown.iter().filter(|(id, _)| self.view.covers(id)) {
            let Some(r) = lane.result() else { continue };
            let name = self.label(id);
            for g in &r.games {
                let ignored = self.is_ignored(&view::game_key(g));
                t.listed += usize::from(view::matches(g, &name, ignored, query, filter));
                if ignored || !matches!(lane, Lane::Ok { .. }) {
                    continue;
                }
                for (n, (f, _)) in t.by_status.iter_mut().zip(StatusFilter::CHOICES) {
                    *n += usize::from(view::matches(g, &name, false, query, f));
                }
            }
        }
        t
    }

    pub(super) fn set_view(&mut self, next: View) {
        // A launcher opens on all its games, not on a status picked for another list.
        if next != self.view && matches!(next, View::Launcher(_)) {
            self.filter = StatusFilter::All;
        }
        self.view = next;
        self.scroll_top = true;
        self.say_filter_at = None;
        self.say(format!("{}: {} listed.", self.view_title(), plural(self.tally().listed, "game")));
    }

    /// From a number of the Overview: the full list with that status only.
    fn show_status(&mut self, filter: StatusFilter) {
        self.filter = filter;
        self.query.clear(); // the number was not narrowed by it
        self.set_view(View::All);
        self.focus_chip = Some(filter);
    }

    /// Launchers in the sidebar: they are listed once they have answered, in the
    /// user's order. They do not jump when an update appears; the badge says so.
    fn nav_launchers(&self) -> Vec<String> {
        let answered = |id: &String| matches!(self.lanes.get(id), Some(Lane::Ok { .. } | Lane::Error { .. }));
        let ids: Vec<String> = self.ids.iter().filter(|id| answered(id)).cloned().collect();
        order_lanes(&ids, |_| 0, &self.prefs.lane_order, false)
    }

    /// The launcher being viewed was hidden or is not on this PC any more.
    pub(super) fn check_view(&mut self) {
        if matches!(&self.view, View::Launcher(id) if !self.nav_launchers().contains(id)) {
            self.view = View::Overview;
        }
    }

    // ------------------------------------------------------------ sidebar
    pub(super) fn sidebar_ui(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        let narrow = ui.available_width() < 100.0;
        if !narrow {
            ui.heading("LaunchPilot");
            ui.small(concat!("v", env!("CARGO_PKG_VERSION"), " (native preview)"));
            ui.add_space(6.0);
        }
        let foot = egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6));
        egui::Panel::bottom("sidebar foot").frame(foot).show(ui, |ui| self.sidebar_foot(ui));
        let mut go = None;
        let mut entry = |app: &mut App, ui: &mut egui::Ui, view: View, item: NavItem, spoken: String, tip: String| {
            let id = Id::unique(("nav", format!("{view:?}")));
            let r = theme::nav_item(ui, id, &item).on_hover_text(tip);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Tab, true, &spoken));
            ui.ctx().accesskit_node_builder(r.id, |n| n.set_selected(item.selected));
            if r.clicked() {
                go = Some(view);
            }
            if item.selected && std::mem::take(&mut app.focus_nav) {
                r.request_focus();
            }
            if r.gained_focus() {
                r.scroll_to_me(None);
            }
        };
        egui::ScrollArea::vertical()
            .id_salt("views")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                    n.set_role(egui::accesskit::Role::TabList);
                    n.set_label("Views");
                });
                let (updates, _) = self.pending_counts();
                let mut spoken = "Overview".to_string();
                if updates > 0 {
                    spoken.push_str(&format!(", {}", plural(updates, "update")));
                }
                let games = self.visible_games().count();
                let counted = self.first_pass_done || games > 0;
                let overview = NavItem {
                    icon: NavIcon::Glyph(Glyph::Overview),
                    name: "Overview",
                    caption: "",
                    running: false,
                    updates,
                    count: None,
                    failed: false,
                    selected: self.view == View::Overview,
                };
                entry(self, ui, View::Overview, overview, spoken, "Totals and pending updates".into());
                let all = NavItem {
                    icon: NavIcon::Glyph(Glyph::AllGames),
                    name: "All games",
                    caption: "",
                    running: false,
                    updates: 0,
                    // No number before a launcher has answered: a 0 would be a claim.
                    count: counted.then_some(games),
                    failed: false,
                    selected: self.view == View::All,
                };
                let spoken = if counted {
                    format!("All games, {}", plural(games, "game"))
                } else {
                    "All games".into()
                };
                entry(self, ui, View::All, all, spoken, "Every launcher's games".into());
                let ids = self.nav_launchers();
                if !ids.is_empty() && !narrow {
                    ui.add_space(8.0);
                    let r = ui.weak("Launchers");
                    mark_heading(&r, "Launchers");
                }
                for id in ids {
                    let name = self.label(&id);
                    let lane = &self.lanes[&id];
                    let (caption, updates) = nav_caption(&id, lane, |k| self.is_ignored(k));
                    let running = lane.result().and_then(|r| r.running);
                    let failure = match lane {
                        Lane::Error { message, .. } => Some(message.clone()),
                        _ => None,
                    };
                    let mut spoken = format!("{name}, {caption}");
                    let mut tip = match &failure {
                        Some(e) => format!("{name}: check failed: {e}"),
                        None => format!("{name}: {caption}"),
                    };
                    if updates > 0 {
                        spoken.push_str(&format!(", {}", plural(updates, "update")));
                        tip.push_str(&format!(" · {}", plural(updates, "update")));
                    }
                    // Unknown: say nothing.
                    match running {
                        Some(true) => {
                            spoken.push_str(", running");
                            tip.push_str(" · launcher is running");
                        }
                        Some(false) => tip.push_str(" · launcher is not running"),
                        None => {}
                    }
                    let selected = matches!(&self.view, View::Launcher(v) if *v == id);
                    let item = NavItem {
                        icon: NavIcon::Launcher(self.icons.get(&id, None), &name),
                        name: &name,
                        caption: &caption,
                        running: running == Some(true),
                        updates,
                        count: None,
                        failed: failure.is_some(),
                        selected,
                    };
                    entry(self, ui, View::Launcher(id), item, spoken, tip);
                }
            });
        if let Some(v) = go {
            self.set_view(v);
        }
    }

    fn sidebar_foot(&mut self, ui: &mut egui::Ui) {
        let button = |ui: &mut egui::Ui, glyph, name: &str, tip: &str| {
            let item = NavItem {
                icon: NavIcon::Glyph(glyph),
                name,
                caption: "",
                running: false,
                updates: 0,
                count: None,
                failed: false,
                selected: false,
            };
            let r = theme::nav_item(ui, Id::unique(("nav", name)), &item).on_hover_text(tip);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, name));
            r
        };
        let changes = button(
            ui,
            Glyph::Changes,
            "Recent changes",
            "What LaunchPilot saw change between its checks",
        );
        if changes.clicked() {
            self.return_to = Some(changes.id);
            self.open_dialog(Dialog::History, "first");
        }
        let tip = "Copy a text report of the whole library (every launcher read in the last check) to the clipboard";
        if button(ui, Glyph::Report, "Copy report", tip).clicked() {
            self.copy_report(ui.ctx());
        }
        let settings = button(ui, Glyph::Settings, "Settings", "Settings");
        self.settings_btn = Some(settings.id);
        if settings.clicked() {
            self.return_to = Some(settings.id);
            self.open_settings("first");
        }
    }

    // ------------------------------------------------------------ top bar
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        // Their width in the last frame.
        let controls = Id::unique("controls width");
        let known = ui.data(|d| d.get_temp::<f32>(controls));
        ui.horizontal_wrapped(|ui| {
            let title = ui.heading(self.view_title());
            mark_heading(&title, &self.view_title());
            // At the right edge if they fit next to the title.
            if let Some(space) = known.map(|w| ui.available_width() - w - 2.0 * theme::GAP).filter(|s| *s > 0.0) {
                ui.add_space(space);
            }
            let mut width = self.search_ui(ui) + theme::GAP + self.update_all_ui(ui);
            // Always enabled: a press during a check queues one more.
            let refresh = ui.button("Refresh").on_hover_text("Re-read every launcher (F5 or Ctrl+R)");
            self.refresh_btn = Some(refresh.id);
            width += refresh.rect.width();
            if known.is_none_or(|k| (width - k).abs() > 0.5) {
                ui.data_mut(|d| d.insert_temp(controls, width));
                ui.ctx().request_repaint();
            }
            if refresh.clicked() {
                self.refresh(true);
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
    }

    /// Returns its width, like `update_all_ui`.
    fn search_ui(&mut self, ui: &mut egui::Ui) -> f32 {
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search games (Ctrl+F)")
                .desired_width(200.0),
        );
        search.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::SearchInput, true, "Search games"));
        self.search_focused = search.has_focus();
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
            use egui::text::{CCursor, CCursorRange};
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), search.id).unwrap_or_default();
            let all = CCursorRange::two(CCursor::new(0), CCursor::new(self.query.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), search.id);
        }
        if search.changed() {
            self.say_filter_at = Some(Instant::now() + FILTER_SAY_DELAY);
            // The Overview lists only pending updates; a search means the whole library.
            if self.view == View::Overview && !self.query.trim().is_empty() {
                self.view = View::All;
                self.filter = StatusFilter::All;
                self.scroll_top = true;
                self.say("Searching in All games.");
                ui.ctx().request_repaint(); // the sidebar is already drawn
            }
        }
        search.rect.width()
    }

    fn update_all_ui(&mut self, ui: &mut egui::Ui) -> f32 {
        let n = self.updatable(&self.view).count();
        // Every optional widget uses up one automatic id when absent, so the
        // ids (and the focus) of the others do not move.
        if n == 0 && self.update_all.is_none() {
            ui.skip_ahead_auto_ids(1);
            // Focus must not disappear with the button.
            if let (Some(gone), Some(refresh)) = (self.update_all_btn.take(), self.refresh_btn) {
                ui.memory_mut(|m| {
                    if m.focused() == Some(gone) {
                        m.request_focus(refresh);
                    }
                });
            }
            return 0.0;
        }
        // Fewer than are waiting when a launcher takes no update command: say so,
        // so this number never contradicts the others.
        let in_view = self.visible_games().filter(|g| self.view.covers(g.launcher));
        let waiting = in_view.filter(|g| g.status == UpdateStatus::UpdateAvailable).count();
        let place = match &self.view {
            View::Launcher(id) => format!(" in {}", self.label(id)),
            _ => String::new(),
        };
        let rest = "the others can only be started in their launcher";
        let (text, name, tip) = match &self.update_all {
            Some(u) => (u.progress(), u.progress(), String::new()),
            None if n < waiting => (
                format!("Update all ({n} of {waiting})"),
                format!("Update all, {n} of {}{place}; {rest}", plural(waiting, "game")),
                format!("{n} of the {waiting} waiting updates{place}; {rest}"),
            ),
            None => (
                format!("Update all ({n})"),
                format!("Update all, {}{place}", plural(n, "game")),
                String::new(),
            ),
        };
        let idle = self.update_all.is_none() && !self.self_update.installing;
        let button = theme::primary(ui, &text);
        let mut b = theme::button(ui, idle, button);
        if !tip.is_empty() {
            b = b.on_hover_text(tip);
        }
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, idle, &name));
        self.update_all_btn = Some(b.id);
        if b.clicked() {
            self.confirm_update_all(self.view.clone(), None);
        }
        b.rect.width() + theme::GAP
    }

    // ------------------------------------------------------------ toolbar
    /// On the Overview it is shown only when something is listed under it.
    pub(super) fn has_toolbar(&self) -> bool {
        self.view != View::Overview || self.pending_counts() != (0, 0) || !self.failed_names().is_empty()
    }

    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.scope_builder(line(ui, Id::unique("toolbar")), |ui| {
            if self.view == View::Overview {
                let r = ui.strong("Needs attention");
                mark_heading(&r, "Needs attention");
            } else {
                self.chips_ui(ui);
            }
            let before = self.prefs.sort;
            let label = ui.label("Sort");
            let sort = egui::ComboBox::from_id_salt("sort")
                .selected_text(self.prefs.sort.label())
                .show_ui(ui, |ui| {
                    for (m, name) in SortMode::ALL {
                        ui.selectable_value(&mut self.prefs.sort, m, name);
                    }
                });
            let sort = sort.response.labelled_by(label.id);
            self.stops.near.push(sort.id);
            if before != self.prefs.sort {
                self.sort_games();
                self.save_prefs();
            }
            let pictures = [Glyph::Comfortable, Glyph::Compact, Glyph::Tiles];
            for ((d, name), glyph) in Density::ALL.into_iter().zip(pictures) {
                let on = self.prefs.density == d;
                let r = theme::glyph_button(ui, glyph, on).on_hover_text(name);
                r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, format!("Layout: {name}")));
                self.stops.near.push(r.id);
                if r.clicked() {
                    self.prefs.density = d;
                    self.save_prefs();
                }
            }
        });
    }

    fn chips_ui(&mut self, ui: &mut egui::Ui) {
        // No number without a read behind it.
        let read = match &self.view {
            View::Launcher(id) => matches!(self.lanes.get(id), Some(Lane::Ok { .. })),
            _ => self.ok_results().next().is_some(),
        };
        let counts = self.tally().by_status;
        for ((f, name), n) in StatusFilter::CHOICES.into_iter().zip(counts) {
            let on = self.filter == f;
            let n = read.then_some(n);
            let r = ui.selectable_label(on, n.map_or(name.to_string(), |n| format!("{name} {n}")));
            r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, chip_name(name, n)));
            if self.focus_chip == Some(f) {
                self.focus_chip = None;
                r.request_focus();
            }
            if r.clicked() {
                self.filter = f;
                self.say_filter_at = Some(Instant::now() + FILTER_SAY_DELAY);
            }
        }
    }

    // ----------------------------------------------------------- overview
    pub(super) fn overview_ui(&mut self, ui: &mut egui::Ui) {
        let visible = self.visible_games().count();
        let ignored = self.ok_results().map(|(_, r)| r.games.len()).sum::<usize>() - visible;
        let c = overview_counts(self.visible_games());
        let failed = self.failed_names();
        let found = self.ok_results().count();
        let read = self.ok_results().filter(|(_, r)| !r.games.is_empty()).count();
        let nothing = self.first_pass_done && visible == 0 && failed.is_empty();
        let head = if !self.first_pass_done {
            "Checking launchers…".into()
        } else if nothing && ignored > 0 {
            "Every game is ignored".into()
        } else if nothing {
            "No games to check".into()
        } else if c.available > 0 {
            format!(
                "{} updating",
                if c.available == 1 {
                    "1 game needs".into()
                } else {
                    format!("{} games need", c.available)
                }
            )
        } else if c.updating > 0 {
            format!("{} in progress", plural(c.updating, "update"))
        } else {
            "No updates pending".into()
        };
        // It covers only what could be read: say what could not.
        let mut bits = vec![if nothing && ignored > 0 {
            format!("{} read, all ignored", plural(ignored, "game"))
        } else if nothing {
            format!("{} found, no games listed", plural(found, "launcher"))
        } else {
            format!("{} read from {}", plural(visible, "game"), plural(read, "launcher"))
        }];
        if c.available == 0 && c.unknown > 0 {
            bits.push(format!("{} with unknown status", c.unknown));
        }
        if ignored > 0 && !nothing {
            bits.push(format!("{ignored} ignored"));
        }
        let hidden = self.hidden_names();
        if !hidden.is_empty() {
            bits.push(format!("hidden by you: {}", hidden.join(", ")));
        }
        if !failed.is_empty() {
            bits.push(format!("check failed: {}", failed.join(", ")));
        }
        // No number before a launcher has answered: a 0 there would be a claim.
        let counted = self.first_pass_done || read > 0;
        // A launcher's notice stands in its lane. With nothing pending it has no
        // lane here, so the notice stands in this card.
        let notices: Vec<String> = self
            .ids
            .iter()
            .filter_map(|id| match self.lanes.get(id) {
                Some(Lane::Ok { result, .. }) if self.lane_rank(id) != 0 => Some((self.label(id), result.notice.clone()?)),
                _ => None,
            })
            .map(|(name, n)| if n.starts_with(&name) { n } else { format!("{name}: {n}") })
            .collect();
        let sized = |n: usize, bytes, known: usize, what: &str, none: &str| match (n, known) {
            (0, _) => String::new(),
            (_, 0) => none.into(),
            _ if known < n => format!("{} {what} (known for {known} of {n})", format_size(Some(bytes))),
            _ => format!("{} {what}", format_size(Some(bytes))),
        };
        let left = "Amount left not reported";
        use StatusFilter as F;
        let stats = [
            (
                F::UpdateAvailable,
                UpdateStatus::UpdateAvailable,
                c.available,
                sized(
                    c.available,
                    c.available_bytes,
                    c.available_known,
                    "to download",
                    "Size not reported",
                ),
            ),
            (
                F::Updating,
                UpdateStatus::Updating,
                c.updating,
                sized(c.updating, c.updating_bytes, c.updating_known, "left", left),
            ),
            (F::UpToDate, UpdateStatus::UpToDate, c.up_to_date, String::new()),
            (
                F::Unknown,
                UpdateStatus::Unknown,
                c.unknown,
                if c.unknown > 0 {
                    "LaunchPilot won't guess".into()
                } else {
                    String::new()
                },
            ),
        ];
        theme::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = ui.label(RichText::new(&head).text_style(theme::headline()).strong());
            mark_heading(&title, &head);
            if counted {
                ui.weak(bits.join(" · "));
            }
            for n in &notices {
                ui.weak(n);
            }
            if visible > 0 {
                ui.add_space(4.0);
                theme::proportions(ui, [c.available, c.updating, c.up_to_date, c.unknown]);
            }
            if nothing {
                return;
            }
            let columns = match ui.available_width() {
                ..340.0 => 1,
                340.0..520.0 => 2,
                _ => 4,
            };
            let width = (ui.available_width() - theme::GAP * (columns as f32 - 1.0)) / columns as f32;
            for row in stats.chunks(columns) {
                ui.horizontal(|ui| {
                    for (filter, status, n, note) in row {
                        let word = theme::status_word(*status);
                        let number = if counted { n.to_string() } else { "–".into() };
                        let r = theme::stat(ui, Id::unique(("stat", word)), width, *status, &number, note);
                        let r = r.on_hover_text(if *status == UpdateStatus::Unknown {
                            format!("{} Click to show these in the full list.", view::UNKNOWN_TIP)
                        } else {
                            "Show these in the full list".into()
                        });
                        let mut name = format!("{word}, {}", if counted { plural(*n, "game") } else { "not counted yet".into() });
                        if !note.is_empty() {
                            name.push_str(&format!(", {note}"));
                        }
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
                        self.stops.near.push(r.id);
                        if r.clicked() {
                            self.show_status(*filter);
                            ui.ctx().request_repaint();
                        }
                    }
                });
            }
        });
    }

    // --------------------------------------------------- hidden launchers
    pub(super) fn hidden_ids(&self) -> Vec<String> {
        self.all_ids.iter().filter(|id| self.prefs.hidden.contains(*id)).cloned().collect()
    }

    pub(super) fn hidden_names(&self) -> Vec<String> {
        self.hidden_ids().iter().map(|id| self.label(id)).collect()
    }

    /// Hidden is as if LaunchPilot did not know the launcher: every list, count
    /// and total is built from `ids` and `lanes`.
    pub(super) fn set_hidden(&mut self, id: &str, hide: bool) {
        let name = self.label(id);
        if hide {
            self.prefs.hidden.insert(id.into());
            self.lanes.remove(id);
            self.shown.remove(id);
            self.unpainted.remove(id);
            // Shown again, its first read is a new start: no notification for
            // what waited meanwhile.
            self.known_pending.remove(id);
            self.fresh_reads.remove(id);
            self.say(format!("{name} is hidden and no longer checked."));
        } else {
            self.prefs.hidden.remove(id);
            self.lanes.insert(id.into(), Lane::Loading);
            self.shown.insert(id.into(), Lane::Loading);
            self.say(format!("{name} is shown again. Checking it now."));
        }
        if let Ok(mut skip) = self.skip.lock() {
            skip.clone_from(&self.prefs.hidden);
        }
        self.apply_hidden();
        self.reorder();
        self.save_prefs();
        // A running pass has its own list of launchers: read this one after it.
        if !hide && self.update_all.is_none() && !self.refresher.retry(id) {
            self.refresh(false);
        }
    }

    pub(super) fn apply_hidden(&mut self) {
        self.ids = self.all_ids.iter().filter(|id| !self.prefs.hidden.contains(*id)).cloned().collect();
    }

    // ----------------------------------------------------- recent changes
    pub(super) fn history_ui(&self, ui: &mut egui::Ui) {
        ui.label(format!("Only what LaunchPilot saw differ between two of its own checks: new updates, finished updates and newly listed games. The time is when a check noticed it, not when it happened, and anything that came and went between two checks is missing. Kept on this PC only, the latest {} changes.", logic::MAX_HISTORY));
        if self.prefs.history.is_empty() {
            ui.weak("Nothing recorded.");
        }
        let now = now_ms();
        for check in self.prefs.history.chunk_by(|a, b| a.at == b.at) {
            section(ui, &format!("Seen {}", view::format_time_ms(check[0].at, now)));
            for e in check {
                let what = match e.kind {
                    logic::ChangeKind::NewUpdates => "New update",
                    logic::ChangeKind::Finished => "Update finished",
                    logic::ChangeKind::NewGames => "New game",
                };
                ui.label(format!("• {what}: {}", e.name));
            }
        }
    }
}

/// A launcher's second line in the sidebar, and its waiting updates.
fn nav_caption(id: &str, lane: &Lane, ignored: impl Fn(&str) -> bool) -> (String, usize) {
    let Lane::Ok { result, .. } = lane else {
        return ("Check failed".into(), 0);
    };
    if result.games.is_empty() {
        let text = if view::DETECT_ONLY.contains(&id) {
            "Game list not readable"
        } else {
            "No installed games found"
        };
        return (text.into(), 0);
    }
    let games: Vec<&Game> = result.games.iter().filter(|g| !ignored(&view::game_key(g))).collect();
    let (available, updating) = count_pending(games.iter().map(|g| g.status));
    let mut text = plural(games.len(), "game");
    if updating > 0 {
        text.push_str(&format!(" · {updating} updating"));
    }
    (text, available)
}
