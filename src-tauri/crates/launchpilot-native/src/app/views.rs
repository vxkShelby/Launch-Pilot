//! Which part of the library the window shows: the sidebar, the top bar, the
//! filters above the games, the Overview and the status bar. Every number here is
//! counted from the last read of the launchers.

use super::*;
use covers::Use;
use launchpilot_core::logic::overview_counts;
use list::{group, tile_columns, tile_width, Item, LIST};
use theme::{Art, Glyph, NavIcon, NavItem};
use view::format_size;

/// Not saved: every start opens on the Overview.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) enum View {
    /// The next update, what else waits and what was played lately.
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

    /// The Overview is not a filtered list.
    pub(super) fn active_filter(&self) -> StatusFilter {
        if self.view == View::Overview {
            StatusFilter::All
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
        theme::brand(ui, narrow).on_hover_text(format!("LaunchPilot {}", crate::shell::VERSION_LABEL));
        let foot = egui::Frame::new();
        egui::Panel::bottom("sidebar foot")
            .frame(foot)
            .show_separator_line(false)
            .show(ui, |ui| self.sidebar_foot(ui));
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
                let (available, updating) = self.pending_counts();
                let mut spoken = "Overview".to_string();
                if available + updating > 0 {
                    spoken.push_str(&format!(", {}", pending_label(available, updating)));
                }
                let games = self.visible_games().count();
                let counted = self.first_pass_done || games > 0;
                let overview = NavItem {
                    icon: NavIcon::Glyph(Glyph::Overview),
                    name: "Overview",
                    running: false,
                    waiting: available + updating,
                    count: None,
                    failed: false,
                    selected: self.view == View::Overview,
                };
                entry(self, ui, View::Overview, overview, spoken, "What waits for you".into());
                let all = NavItem {
                    icon: NavIcon::Glyph(Glyph::AllGames),
                    name: "All games",
                    running: false,
                    waiting: 0,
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
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let r = ui.label(RichText::new("Launchers").weak().font(theme::font(11.0)));
                        mark_heading(&r, "Launchers");
                    });
                    ui.add_space(4.0);
                }
                for id in ids {
                    let name = self.label(&id);
                    let lane = &self.lanes[&id];
                    let (caption, updates, updating) = nav_caption(&id, lane, |k| self.is_ignored(k));
                    let games = lane.result().map_or(0, |r| r.games.len());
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
                        running: running == Some(true),
                        waiting: updates + updating,
                        count: (games > 0).then_some(games),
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
        let item = NavItem {
            icon: NavIcon::Glyph(Glyph::Settings),
            name: "Settings",
            running: false,
            waiting: 0,
            count: None,
            failed: false,
            selected: false,
        };
        let settings = theme::nav_item(ui, Id::unique(("nav", "Settings")), &item).on_hover_text("Settings");
        settings.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Settings"));
        self.settings_btn = Some(settings.id);
        if settings.clicked() {
            self.return_to = Some(settings.id);
            self.open_settings("first");
        }
    }

    // ------------------------------------------------------------ top bar
    /// Title, search and the main buttons at the top of `page`; returns where it
    /// ends. On the Overview there is no title: the bar lies on the picture.
    fn top_bar(&mut self, ui: &mut egui::Ui, page: egui::Rect, title: Option<&str>) -> f32 {
        const HEIGHT: f32 = 30.0;
        let above = (theme::TOP_BAR - HEIGHT) / 2.0;
        let side = f32::from(theme::margin(ui));
        let rect = egui::Rect::from_min_max(
            page.min + egui::vec2(side, above),
            egui::pos2(page.right() - side, page.top() + theme::TOP_BAR - above),
        );
        let layout = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
        let mut bar = ui.new_child(egui::UiBuilder::new().scope_id(Id::unique("top bar")).max_rect(rect).layout(layout));
        let ui = &mut bar;
        ui.spacing_mut().interact_size.y = HEIGHT;
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
        ui.spacing_mut().button_padding = egui::vec2(14.0, 6.0);
        if let Some(title) = title {
            let r = ui.add(egui::Label::new(RichText::new(title).heading()).extend());
            mark_heading(&r, title);
        } else {
            // The search keeps its id, and with it the focus, from view to view.
            ui.skip_ahead_auto_ids(1);
            theme::over_art(ui);
        }
        at_end(ui, "top bar", |ui| {
            self.search_ui(ui);
            self.update_all_ui(ui);
            // Always enabled: a press during a check queues one more.
            let refresh = theme::button(ui, true, egui::Button::new("Check now"));
            let refresh = refresh.on_hover_text("Read every launcher again (F5 or Ctrl+R)");
            self.refresh_btn = Some(refresh.id);
            if refresh.clicked() {
                self.refresh(true);
            }
        });
        bar.min_rect().bottom().max(rect.bottom()) + above
    }

    /// A newer LaunchPilot, and what changed since the last check.
    fn news_ui(&mut self, ui: &mut egui::Ui) {
        if !self.self_update.text().is_empty() {
            theme::note(ui).show(ui, |ui| self.self_update_ui(ui));
        }
        if !self.changes_line.is_empty() {
            theme::note(ui).show(ui, |ui| {
                ui.scope_builder(line(ui, Id::unique("changes")), |ui| {
                    ui.label(&self.changes_line);
                    let all = theme::link(ui, "Recent changes");
                    if all.clicked() {
                        self.return_to = Some(all.id);
                        self.open_dialog(Dialog::History(false), "first");
                    }
                    let b = theme::link(ui, "Dismiss");
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Dismiss the list of changes"));
                    if b.clicked() {
                        self.changes_line.clear();
                        if let Some(id) = self.refresh_btn {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                    }
                });
            });
        }
    }

    fn search_ui(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().min(210.0);
        let search = theme::search(ui, &mut self.query, "Filter games…", width);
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
            // The Overview shows a few games; a search means the whole library.
            if self.view == View::Overview && !self.query.trim().is_empty() {
                self.view = View::All;
                self.filter = StatusFilter::All;
                self.scroll_top = true;
                self.say("Searching in All games.");
                ui.ctx().request_repaint(); // the sidebar is already drawn
            }
        }
    }

    fn update_all_ui(&mut self, ui: &mut egui::Ui) {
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
            return;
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
    }

    // ------------------------------------------------- all games, launcher
    /// The whole page of a view that lists games. Returns their number.
    pub(super) fn games_page(&mut self, ui: &mut egui::Ui) -> usize {
        let page = ui.max_rect();
        let title = self.view_title();
        let top = self.top_bar(ui, page, Some(&title));
        let side = theme::margin(ui);
        let inner = egui::Margin::symmetric(side, 0);
        let rect = egui::Rect::from_min_max(egui::pos2(page.left(), top), page.max);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("games page").max_rect(rect));
        let ui = &mut ui;
        // A launcher without a list of games has nothing to filter.
        let empty = |id: &String| {
            let games = self.shown.get(id).and_then(Lane::result);
            games.is_none_or(|r| r.games.is_empty())
        };
        let tools = !matches!(&self.view, View::Launcher(id) if empty(id));
        let head = |app: &mut Self, ui: &mut egui::Ui| {
            egui::Frame::new().inner_margin(inner).show(ui, |ui| {
                if tools {
                    app.toolbar(ui);
                    ui.add_space(5.0);
                }
                app.news_ui(ui);
                if app.layout(ui) == GameLayout::List && tools {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
                    let last = match app.prefs.sort {
                        SortMode::LastUpdated => "Updated",
                        SortMode::PlayTime => "Play time",
                        _ => "Played",
                    };
                    theme::list_header(ui, rect, &theme::Columns::new(rect.left(), rect.width(), !theme::plain(ui)), last);
                }
            });
        };
        // With large text in a small window it would leave no room for the games.
        let low = page.height() < 400.0;
        if !low {
            head(self, ui);
        }
        let mut shown = 0;
        self.scroll(ui, |app, ui| {
            if low {
                head(app, ui);
            }
            // The outline of a cover lies around it.
            let inner = egui::Margin {
                top: if app.layout(ui) == GameLayout::Covers { 4 } else { 0 },
                bottom: 16,
                ..inner
            };
            egui::Frame::new().inner_margin(inner).show(ui, |ui| shown = app.list_ui(ui));
        });
        shown
    }

    /// What scrolls. Returns how far it is scrolled.
    fn scroll(&mut self, ui: &mut egui::Ui, add: impl FnOnce(&mut Self, &mut egui::Ui)) -> f32 {
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        let out = area.show(ui, |ui| {
            add(self, ui);
            if self.dialog.is_none() {
                self.follow_focus(ui, |a, id| a.stops.at.contains_key(&id) || a.stops.near.contains(&id));
            }
        });
        out.state.clamped_offset().y
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.scope_builder(line(ui, Id::unique("toolbar")), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            self.pills_ui(ui);
            at_end(ui, "toolbar", |ui| {
                self.sort_ui(ui);
                if theme::plain(ui) {
                    return; // always the list
                }
                ui.spacing_mut().item_spacing.x = 0.0;
                let all = GameLayout::ALL;
                for (i, (l, name)) in all.into_iter().enumerate() {
                    let on = self.prefs.layout == l;
                    let r = theme::segment(ui, name, on, i == 0, i + 1 == all.len());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, format!("Layout: {name}")));
                    if r.clicked() {
                        self.prefs.layout = l;
                        self.save_prefs();
                    }
                }
            });
        });
    }

    fn sort_ui(&mut self, ui: &mut egui::Ui) {
        let before = self.prefs.sort;
        // In a narrow window the order in use is the tooltip.
        let words = if ui.ctx().content_rect().width() < theme::NARROW {
            "Sort"
        } else {
            before.label()
        };
        let r = ui.scope(|ui| {
            theme::flat(ui);
            egui::ComboBox::from_id_salt("sort")
                .width(0.0)
                .selected_text(words)
                .show_ui(ui, |ui| {
                    for (m, name) in SortMode::ALL {
                        ui.selectable_value(&mut self.prefs.sort, m, name);
                    }
                })
                .response
        });
        r.inner.widget_info(|| {
            let mut i = egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Sort");
            i.current_text_value = Some(before.label().into());
            i
        });
        r.inner.on_hover_text(format!("Sorted by: {}", before.label()));
        if before != self.prefs.sort {
            self.save_prefs();
        }
    }

    fn pills_ui(&mut self, ui: &mut egui::Ui) {
        // No number without a read behind it.
        let read = match &self.view {
            View::Launcher(id) => matches!(self.lanes.get(id), Some(Lane::Ok { .. })),
            _ => self.ok_results().next().is_some(),
        };
        let counts = self.tally().by_status;
        for ((f, name), n) in StatusFilter::CHOICES.into_iter().zip(counts) {
            let on = self.filter == f;
            let n = read.then_some(n);
            let (status, short) = match f {
                StatusFilter::UpdateAvailable => (Some(UpdateStatus::UpdateAvailable), "Update"),
                StatusFilter::Updating => (Some(UpdateStatus::Updating), name),
                StatusFilter::UpToDate => (Some(UpdateStatus::UpToDate), name),
                StatusFilter::Unknown => (Some(UpdateStatus::Unknown), name),
                _ => (None, name),
            };
            let words = n.map_or(short.to_string(), |n| format!("{short} {n}"));
            let r = theme::pill(ui, status, &words, on);
            r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, chip_name(name, n)));
            if r.clicked() {
                self.filter = f;
                self.say_filter_at = Some(Instant::now() + FILTER_SAY_DELAY);
            }
        }
    }

    // ----------------------------------------------------------- overview
    /// The game the Overview is about: the first one that waits for an update,
    /// else the one that is updating, else the one played last. One with a picture
    /// goes first. Never what Steam calls a tool or an application.
    fn hero_of(&mut self, items: &[Item]) -> Option<usize> {
        let mut first = |fits: &dyn Fn(&Item) -> bool| {
            let fits = |i: &Item| !i.g.not_a_game && fits(i);
            let has = |app: &mut App, i: &Item| fits(i) && !app.covers.has_none(i.g.launcher, &i.g.id, Use::Hero);
            let with_picture = items.iter().position(|i| has(self, i));
            with_picture.or_else(|| items.iter().position(fits))
        };
        first(&|i| i.waits())
            .or_else(|| first(&|i| i.mark() == theme::Mark::Status(UpdateStatus::Updating)))
            .or_else(|| {
                let played = |i: &Item| !i.ignored && !i.g.not_a_game && i.g.last_played.is_some();
                let newest = items.iter().filter(|i| played(i)).max_by_key(|i| i.g.last_played)?;
                items.iter().position(|i| std::ptr::eq(i.g, newest.g))
            })
    }

    /// The accent of the whole window follows the Overview's game, in every view.
    fn accent(&mut self, ctx: &egui::Context, hero: Option<&Item>) {
        let accent = hero.map(|i| {
            let art = self.covers.accent(i.g.launcher, &i.g.id);
            art.or_else(|| {
                self.covers
                    .has_none(i.g.launcher, &i.g.id, Use::Hero)
                    .then(|| theme::accent_of_name(&i.g.name))
            })
        });
        // While the picture is being read the old accent stays.
        match accent {
            Some(None) => {}
            Some(found) => theme::set_accent(ctx, found),
            None => theme::set_accent(ctx, None),
        }
    }

    /// Before anything is drawn, so no part of a frame has the old accent.
    pub(super) fn find_hero(&mut self, ctx: &egui::Context) {
        let lanes = std::mem::take(&mut self.shown);
        let view = std::mem::take(&mut self.view); // the default: every launcher
        let items = self.items(&lanes, SortMode::Status);
        let hero = self.hero_of(&items).map(|i| items[i].clone());
        self.accent(ctx, hero.as_ref());
        self.hero = hero.map(|i| i.key());
        self.view = view;
        self.shown = lanes;
    }

    pub(super) fn overview_page(&mut self, ui: &mut egui::Ui) -> usize {
        let page = ui.max_rect();
        let back = ui.painter().add(egui::Shape::Noop);
        let top = self.top_bar(ui, page, None);
        let lanes = std::mem::take(&mut self.shown);
        let items = self.items(&lanes, SortMode::Status);
        let hero = items.iter().find(|i| Some(i.key()) == self.hero);

        // The bar stands still on the picture, which scrolls with the rest.
        let rect = egui::Rect::from_min_max(egui::pos2(page.left(), top), page.max);
        let mut below = ui.new_child(egui::UiBuilder::new().id_salt("overview").max_rect(rect));
        let text_height = Id::unique("hero text");
        let known: f32 = ui.data(|d| d.get_temp(text_height)).unwrap_or(120.0);
        let bottom = if page.height() < LOW { 16.0 } else { theme::HERO_BOTTOM };
        let least = theme::HERO.min((page.height() * 0.42).max(170.0));
        let height = least.max(top - page.top() + known + bottom + 8.0);
        let scrolled = self.scroll(&mut below, |app, ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let page_top = ui.cursor().top();
            let (space, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height - (top - page.top())), egui::Sense::hover());
            let width = theme::HERO_TEXT.min(space.width() - 2.0 * theme::HERO_LEFT);
            let at = space.left_bottom() + egui::vec2(theme::HERO_LEFT, -bottom - known);
            let mut words = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("hero")
                    .max_rect(egui::Rect::from_min_size(at, egui::vec2(width, known))),
            );
            theme::over_art(&mut words);
            app.hero_ui(&mut words, hero, page.height());
            let used = words.min_rect().height();
            if (used - known).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(text_height, used));
                ui.ctx().request_discard("the text on the picture has another height");
            }
            let side = theme::margin(ui);
            let inner = egui::Margin {
                bottom: 16,
                ..egui::Margin::symmetric(side, 0)
            };
            egui::Frame::new().inner_margin(inner).show(ui, |ui| {
                app.waiting_ui(ui, &items, hero);
                app.recent_ui(ui, &items, hero, page_top + rect.height());
                app.rest_ui(ui, &lanes);
            });
        });
        let (texture, name) = match hero {
            Some(i) if !theme::plain(ui) => (self.covers.get(i.g.launcher, &i.g.id, Use::Hero), i.g.name.as_str()),
            _ => (None, ""),
        };
        let behind = egui::Rect::from_min_size(page.min - egui::vec2(0.0, scrolled), egui::vec2(page.width(), height));
        ui.painter().set(back, theme::hero(ui, behind, texture.as_ref(), name));
        let shown = items.len();
        self.shown = lanes;
        self.filter_result = (shown, String::new());
        // Only now: the message counts the games that are listed.
        if std::mem::take(&mut self.show_all_next) {
            self.filter = StatusFilter::All;
            self.query.clear();
            self.set_view(View::All);
            self.focus_nav = true;
        }
        shown
    }

    /// The words on the picture.
    fn hero_ui(&mut self, ui: &mut egui::Ui, hero: Option<&Item>, page: f32) {
        let c = overview_counts(self.visible_games());
        let pending = hero.filter(|i| matches!(i.mark(), theme::Mark::Status(s) if logic::is_pending_status(s)));
        let Some(item) = pending else {
            return self.quiet_hero_ui(ui, hero.filter(|_| self.first_pass_done), &c, page);
        };
        let g = item.g;
        let key = item.key();
        self.hero_title(ui, item, page);
        let words = match view::percent(g) {
            Some(p) => format!("Updating · {p}"),
            None => theme::status_word(g.status).into(),
        };
        theme::chip(ui, item.mark(), &words);
        ui.add_space(10.0);
        if self.row_msgs.contains_key(&key) {
            self.row_msg_ui(ui, &key);
        } else if page >= VERY_LOW {
            let (first, rest) = hero_facts(item);
            two_tone(ui, &first, &rest);
        }
        ui.add_space(if page < LOW { 10.0 } else { 16.0 });
        ui.scope_builder(line(ui, Id::unique(("hero", &key))), |ui| {
            ui.style_mut().text_styles.insert(egui::TextStyle::Button, theme::bold(15.0));
            let mut near = Vec::new();
            if item.can_start() {
                near.push(self.update_button(ui, item, |ui, text| theme::big(theme::primary(ui, text))));
            }
            let launch = self.launch_button(ui, g, "Launch", |_, text| theme::big(egui::Button::new(text.to_string())));
            near.extend(launch.map(|b| b.id));
            if item.waits() {
                ui.style_mut().text_styles.insert(egui::TextStyle::Button, theme::bold(13.0));
                let b = theme::link(ui, "Ignore this update").on_hover_text(IGNORE_TIP);
                let name = format!("Ignore this update of {}", g.name);
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
                if self.focus_ignore {
                    self.focus_ignore = false;
                    b.request_focus();
                }
                // The next game takes this place at once: the second half of a
                // double click must not ignore that one too.
                if b.clicked() && !b.double_clicked() {
                    self.ignore(g, &item.from.name);
                    self.focus_ignore = true;
                }
                near.push(b.id);
            }
            self.stops.near.extend(near);
        });
    }

    fn hero_title(&mut self, ui: &mut egui::Ui, item: &Item, page: f32) {
        let g = item.g;
        let logo = (!theme::plain(ui) && page >= LOW)
            .then(|| self.covers.get(g.launcher, &g.id, Use::Logo))
            .flatten();
        let r = match logo {
            Some(t) => {
                let r = theme::logo(ui, &t);
                ui.add_space(14.0);
                r
            }
            None => {
                let words = RichText::new(&g.name)
                    .font(theme::bold(if page < LOW { 24.0 } else { 32.0 }))
                    .color(theme::of(ui).text);
                let r = ui.add(egui::Label::new(words).wrap());
                ui.add_space(8.0);
                r
            }
        };
        mark_heading(&r, &g.name);
    }

    /// Launchers whose games are not known, or not for sure, besides failed checks.
    fn gaps(&self) -> Vec<String> {
        let (mut checking, mut no_list, mut noted) = (Vec::new(), Vec::new(), Vec::new());
        for id in &self.ids {
            match self.lanes.get(id) {
                Some(Lane::Loading) => checking.push(self.label(id)),
                Some(Lane::Ok { result, .. }) if result.games.is_empty() => no_list.push(self.label(id)),
                // For example Steam is closed, so its statuses may be old.
                Some(Lane::Ok { result, .. }) if result.notice.is_some() => noted.push(self.label(id)),
                _ => {}
            }
        }
        let all = [
            ("still checking", checking),
            ("no games listed by", no_list),
            ("see the note below on", noted),
        ];
        let some = all.into_iter().filter(|(_, names)| !names.is_empty());
        some.map(|(what, names)| format!("{what} {}", names.join(", "))).collect()
    }

    /// Nothing waits, or nothing is known yet.
    fn quiet_hero_ui(&mut self, ui: &mut egui::Ui, played: Option<&Item>, c: &logic::OverviewCounts, page: f32) {
        let visible = self.visible_games().count();
        let ignored = self.ok_results().map(|(_, r)| r.games.len()).sum::<usize>() - visible;
        let failed = self.failed_names();
        let read = self.ok_results().filter(|(_, r)| !r.games.is_empty()).count();
        let answered = self.lanes.values().any(|l| matches!(l, Lane::Ok { .. } | Lane::Error { .. }));
        // It covers only what could be read: say what could not.
        let mut bits = Vec::new();
        let head = if !self.first_pass_done {
            bits.push(format!(
                "{} of {} answered",
                self.refresher.settled,
                plural(self.refresher.total, "launcher")
            ));
            "Checking launchers…"
        } else if !answered {
            bits.push(self.nothing_found());
            "No launcher found"
        } else if visible == 0 && ignored > 0 {
            bits.push(format!("{} read, all ignored", plural(ignored, "game")));
            "Every game is ignored"
        } else if visible == 0 {
            bits.push("No launcher that answered lists a game".into());
            "No games to check"
        } else {
            let on = format!("{} on {}", plural(visible, "game"), plural(read, "launcher"));
            let gaps = self.gaps();
            // Only a tool or an application waits: it is not on the picture.
            let waiting = c.available + c.updating > 0;
            if !waiting && c.unknown == 0 && failed.is_empty() && gaps.is_empty() {
                bits.push(format!("{on}, nothing to download"));
                "Everything is up to date"
            } else {
                bits.push(on);
                bits.extend(gaps);
                if c.unknown > 0 {
                    bits.push(format!("{} with unknown status", c.unknown));
                }
                match (c.available, waiting) {
                    (_, false) => "No updates pending",
                    (0, _) => "Updating now",
                    (1, _) => "1 update available",
                    _ => "Updates available",
                }
            }
        };
        if !failed.is_empty() {
            bits.push(format!("check failed: {}", failed.join(", ")));
        }
        // The button below names it too.
        if let Some(i) = played.filter(|_| page >= VERY_LOW) {
            self.hero_title(ui, i, page);
        }
        let title = ui.label(RichText::new(head).font(theme::bold(26.0)).color(theme::of(ui).text));
        mark_heading(&title, head);
        ui.add_space(8.0);
        let checked = self.last_checked.map(|t| format!("Checked {}", view::format_time_ms(t, now_ms())));
        two_tone(ui, &bits.join(" · "), &checked.unwrap_or_default());
        ui.add_space(16.0);
        if !self.first_pass_done {
            let part = self.refresher.settled as f32 / self.refresher.total.max(1) as f32;
            let bar = theme::progress(ui, part);
            ui.ctx().accesskit_node_builder(bar.id, |n| n.set_label("Launchers checked"));
            return;
        }
        ui.scope_builder(line(ui, Id::unique("quiet hero")), |ui| {
            ui.style_mut().text_styles.insert(egui::TextStyle::Button, theme::bold(15.0));
            if let Some(i) = played {
                let words = format!("Play {}", i.g.name);
                let b = self.launch_button(ui, i.g, &words, |ui, text| theme::big(theme::primary(ui, text)));
                self.stops.near.extend(b.map(|b| b.id));
            }
            let b = theme::button(ui, true, theme::big(egui::Button::new("Check again")));
            self.stops.near.push(b.id);
            if b.clicked() {
                self.refresh(true);
            }
        });
    }

    /// The other games that wait or are updating, as wide cards.
    fn waiting_ui(&mut self, ui: &mut egui::Ui, items: &[Item], hero: Option<&Item>) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if !self.changes_line.is_empty() || !self.self_update.text().is_empty() {
                ui.add_space(10.0);
            }
            self.news_ui(ui);
        });
        let pending = |i: &&Item| matches!(i.mark(), theme::Mark::Status(s) if logic::is_pending_status(s));
        let other = |i: &&Item| hero.is_none_or(|h| !std::ptr::eq(h.g, i.g));
        let rest: Vec<&Item> = items.iter().filter(pending).filter(other).collect();
        if rest.is_empty() {
            return;
        }
        // The same games as in "N more": not the one on the picture.
        let c = overview_counts(rest.iter().map(|i| i.g));
        let (title, mut more) = if hero.as_ref().is_some_and(pending) {
            ("Also waiting", format!("{} more", rest.len()))
        } else {
            ("Waiting", plural(rest.len(), "update"))
        };
        let updating = rest.iter().filter(|i| i.g.status == UpdateStatus::Updating).count();
        if updating > 0 {
            more.push_str(&format!(" · {updating} updating now"));
        }
        let size = match (c.available, c.available_known) {
            (0, _) | (_, 0) => String::new(),
            (n, known) if known < n => {
                format!("{} to download, known for {known} of {n}", format_size(Some(c.available_bytes)))
            }
            _ => format!("{} to download", format_size(Some(c.available_bytes))),
        };
        let gap = theme::CARD_GAP;
        let full = ui.available_width();
        let columns = (((full + gap) / (theme::CARD_MIN + gap)) as usize).clamp(1, theme::CARDS);
        let hidden = rest.len() > theme::CARDS;
        head(ui, title, &more, |ui| {
            ui.weak(RichText::new(size).font(theme::font(12.0)));
            if hidden {
                self.show_all(ui, "Show every waiting game", "Show all");
            }
        });
        let width = (full - gap * (columns as f32 - 1.0)) / columns as f32;
        let height = theme::card_height(ui, width);
        let min = ui.cursor().min;
        let cards = &rest[..rest.len().min(theme::CARDS)];
        group(ui, "waiting", LIST, title, |ui| {
            for (n, item) in cards.iter().enumerate() {
                let at = egui::vec2((n % columns) as f32 * (width + gap), (n / columns) as f32 * (height + gap));
                self.card_ui(ui, item, egui::Rect::from_min_size(min + at, egui::vec2(width, height)));
            }
            let lines = cards.len().div_ceil(columns) as f32;
            ui.allocate_space(egui::vec2(full, lines * (height + gap) - gap));
        });
    }

    fn card_ui(&mut self, ui: &mut egui::Ui, item: &Item, rect: egui::Rect) {
        let g = item.g;
        let r = self.stop(ui, item, rect);
        let (cover, icon) = self.picture(ui, g, Use::Card);
        let card = theme::Card {
            art: Art {
                texture: cover.as_ref(),
                icon,
                name: &g.name,
                launcher: &item.from.name,
            },
            launcher_icon: self.icons.get(g.launcher, None),
        };
        let mut line = theme::card(ui, &r, &card);
        self.menu(&r, item);
        if g.status == UpdateStatus::Updating {
            let left = view::bytes_left(g).map_or(String::new(), |b| format!("{} left", format_size(Some(b))));
            let words = view::percent(g).unwrap_or(theme::status_word(g.status).into());
            theme::updating_line(ui, line, &words, view::part_done(g), &left);
        } else {
            if item.can_start() {
                let mut cell = ui.new_child(
                    egui::UiBuilder::new()
                        .scope_id(Id::unique(("card", item.key())))
                        .max_rect(line)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                theme::small(&mut cell);
                let b = self.update_button(&mut cell, item, |_, text| egui::Button::new(text.to_string()));
                self.stops.at.insert(b, Some(self.stops.order.len() - 1));
                line.set_right(cell.min_rect().left() - 8.0);
            }
            let note = match self.row_msgs.get(&item.key()) {
                Some(m) => m.text.clone(),
                None => view::update_note(g, item.from.can_update, now_ms() / 1000),
            };
            // The tooltip has all of it.
            let when = note
                .strip_prefix("Scheduled ")
                .or(note.strip_prefix("Was scheduled "))
                .unwrap_or(&note);
            let day = when.split(", ").next().filter(|_| when != note).unwrap_or(when);
            theme::update_line(ui, line, &[&note, when, day]);
        }
        r.on_hover_ui(|ui| self.tip_ui(ui, item));
    }

    /// Covers of what was played last: as many lines as the window has room for
    /// down to `bottom`, but at least one, and two when nothing waits.
    fn recent_ui(&mut self, ui: &mut egui::Ui, items: &[Item], hero: Option<&Item>, bottom: f32) {
        let c = overview_counts(self.visible_games());
        let games = c.available + c.updating + c.up_to_date + c.unknown;
        if games == 0 {
            return;
        }
        let waiting = c.available + c.updating > 0;
        let other = |i: &&Item| hero.is_none_or(|h| !std::ptr::eq(h.g, i.g));
        let fits = |i: &&Item| {
            let calm = if waiting {
                i.mark() == theme::Mark::Status(UpdateStatus::UpToDate)
            } else {
                !i.ignored
            };
            calm && i.g.last_played.is_some_and(|t| t > 0)
        };
        let mut recent: Vec<Item> = items.iter().filter(other).filter(fits).cloned().collect();
        recent.sort_by_key(|i| std::cmp::Reverse(i.g.last_played));
        let columns = tile_columns(ui.available_width());
        let line = theme::tile_height(ui, tile_width(ui.available_width(), columns)) + theme::TILE_GAP.y;
        // The heading of this part takes about 36.
        let lines = ((bottom - ui.cursor().top() - 36.0) / line).max(if waiting { 1.0 } else { 2.0 });
        recent.truncate(columns * lines as usize);
        let mut small = format!("{} up to date", c.up_to_date);
        if c.unknown > 0 {
            small.push_str(&format!(" · {} unknown", c.unknown));
        }
        let title = match (waiting, recent.is_empty()) {
            (_, true) => "Your games",
            (true, _) => "Up to date, played lately",
            _ => "Jump back in",
        };
        head(ui, title, &small, |ui| {
            let words = format!("Show all {games}");
            self.show_all(ui, &format!("{words} games"), &words);
        });
        if !recent.is_empty() {
            group(ui, "recent", LIST, title, |ui| self.covers_ui(ui, &recent));
        }
    }

    fn show_all(&mut self, ui: &mut egui::Ui, spoken: &str, words: &str) {
        let b = theme::link(ui, words);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, spoken));
        self.stops.near.push(b.id);
        if b.clicked() {
            self.show_all_next = true;
            ui.ctx().request_repaint();
        }
    }

    /// What the launchers want to say, and what is left out of the numbers.
    fn rest_ui(&mut self, ui: &mut egui::Ui, lanes: &BTreeMap<String, Lane>) {
        let mut lines = Vec::new();
        for id in &self.ids {
            let name = self.label(id);
            if let Some(n) = lanes.get(id).and_then(Lane::result).and_then(|r| r.notice.as_ref()) {
                lines.push(if n.starts_with(&name) { n.clone() } else { format!("{name}: {n}") });
            }
        }
        let visible = self.visible_games().count();
        let ignored = self.ok_results().map(|(_, r)| r.games.len()).sum::<usize>() - visible;
        if ignored > 0 {
            lines.push(format!("{} ignored by you.", plural(ignored, "game")));
        }
        let hidden = self.hidden_names();
        if !hidden.is_empty() {
            lines.push(format!("Hidden by you: {}.", hidden.join(", ")));
        }
        if !lines.is_empty() {
            ui.add_space(12.0);
        }
        for l in lines {
            ui.weak(l);
        }
    }

    // --------------------------------------------------------- status bar
    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        // A long message gets lines of its own above; the bar itself is one line.
        // With several failures the bar has no room for their reasons.
        let one = self.failed_names().len() == 1;
        let spoken = |m: &Said| m.in_bar && one;
        let said: String = self
            .said
            .iter()
            .filter(|m| !spoken(m))
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let words = ui.painter().layout_no_wrap(said, theme::font(12.0), egui::Color32::WHITE);
        let fits = words.size().x < ui.available_width() * 0.5 && self.said.len() < 4;
        let talk = !self.said_in_dialog && !self.said.is_empty();
        if talk && !fits {
            self.said_ui(ui, spoken);
        }
        ui.scope_builder(line(ui, Id::unique("status line")), |ui| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                ui.style_mut().text_styles.insert(style, theme::font(12.0));
            }
            if self.refresher.running() {
                ui.weak(format!("Checking launchers {}/{}…", self.refresher.settled, self.refresher.total));
            } else if let Some(t) = self.last_checked {
                let exact = view::format_date_time(t / 1000).unwrap_or_default();
                ui.weak(format!("Checked {}", view::format_time_ms(t, now_ms())))
                    .on_hover_text(format!("Last check finished {exact}, {}", view::rel_time(t, now_ms())));
            }
            self.failures_ui(ui);
            if talk && fits {
                at_end(ui, "said", |ui| self.said_ui(ui, spoken));
            } else if ui.available_width() > HINT_FROM && !talk {
                let letters = if self.prefs.single_keys { "J/K move" } else { "Arrows move" };
                at_end(ui, "hints", |ui| {
                    ui.weak(format!("{letters} · Enter open · Ctrl+F filter · F5 check"));
                });
            }
        });
    }

    /// Every launcher whose check failed, with the way to try again.
    fn failures_ui(&mut self, ui: &mut egui::Ui) {
        let failed: Vec<(String, String, bool)> = self
            .ids
            .iter()
            .filter_map(|id| match self.lanes.get(id) {
                Some(Lane::Error { message, retrying, .. }) => Some((id.clone(), message.clone(), *retrying)),
                _ => None,
            })
            .collect();
        let one = failed.len() == 1;
        for (id, message, retrying) in failed {
            let name = self.label(&id);
            // Several do not fit with their reasons.
            let words = if one {
                format!("{name}: check failed, {message}")
            } else {
                format!("{name}: check failed")
            };
            let color = theme::of(ui).error;
            let room = (ui.available_size_before_wrap().x - 70.0).max(120.0);
            ui.scope(|ui| {
                ui.set_max_width(room);
                ui.add(egui::Label::new(RichText::new(words).color(color)).truncate())
                    .on_hover_text(format!("{name}: check failed: {message}"));
            });
            ui.scope_builder(egui::UiBuilder::new().scope_id(Id::unique(("retry", &id))), |ui| {
                let words = if retrying { "Retrying…" } else { "Retry" };
                let b = theme::button(
                    ui,
                    !retrying,
                    egui::Button::new(words).frame(false).wrap_mode(egui::TextWrapMode::Extend),
                );
                b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, !retrying, format!("Retry {name}")));
                if b.clicked() {
                    self.retry(&id);
                }
            });
        }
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
fn nav_caption(id: &str, lane: &Lane, ignored: impl Fn(&str) -> bool) -> (String, usize, usize) {
    let Lane::Ok { result, .. } = lane else {
        return ("Check failed".into(), 0, 0);
    };
    if result.games.is_empty() {
        let text = if view::DETECT_ONLY.contains(&id) {
            "Game list not readable"
        } else {
            "No installed games found"
        };
        return (text.into(), 0, 0);
    }
    let games: Vec<&Game> = result.games.iter().filter(|g| !ignored(&view::game_key(g))).collect();
    let (available, updating) = count_pending(games.iter().map(|g| g.status));
    let mut text = plural(games.len(), "game");
    if updating > 0 {
        text.push_str(&format!(" · {updating} updating"));
    }
    (text, available, updating)
}

pub(super) const IGNORE_TIP: &str =
    "Leave this update out of the counts, notifications and Update all. It ends when the game is next seen up to date or on a new build.";

/// What is known about a waiting or running update: the main thing, then the rest.
fn hero_facts(item: &Item) -> (String, String) {
    let g = item.g;
    let now = now_ms() / 1000;
    let first = match (g.status, view::bytes_left(g)) {
        (UpdateStatus::Updating, Some(left)) => format!("{} left", format_size(Some(left))),
        (UpdateStatus::Updating, None) => "Amount left not reported".into(),
        _ if g.update_bytes_total.is_some() => format!("{} to download", format_size(g.update_bytes_total)),
        _ => view::update_note(g, item.from.can_update, now),
    };
    let mut rest = Vec::new();
    if let Some(s) = view::size_text(g) {
        rest.push(format!("{s} installed"));
    }
    match (&g.installed_build, &g.latest_build) {
        (Some(a), Some(b)) => rest.push(format!("build {a}, update to {b}")),
        (Some(a), None) => rest.push(format!("build {a}")),
        (None, Some(b)) => rest.push(format!("update to {b}")),
        _ => {}
    }
    if let Some(d) = g.last_played.and_then(|t| view::format_day(t, now)) {
        rest.push(format!("last played {d}"));
    }
    (first, rest.join(" · "))
}

/// One text in two strengths: what counts, then the rest.
fn two_tone(ui: &mut egui::Ui, first: &str, rest: &str) {
    let p = theme::of(ui);
    let mut job = egui::text::LayoutJob::default();
    let gap = if rest.is_empty() { "" } else { " · " };
    for (words, color) in [(first, p.text), (gap, p.weak), (rest, p.weak)] {
        job.append(words, 0.0, egui::TextFormat::simple(theme::font(13.0), color));
    }
    ui.label(job);
}

/// The title of a part of the Overview, a note next to it, and `end` at the right.
fn head(ui: &mut egui::Ui, title: &str, note: &str, end: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    ui.scope_builder(line(ui, Id::unique(("head", title))), |ui| {
        let words = RichText::new(title).font(theme::bold(14.0)).color(theme::of(ui).text);
        let r = ui.add(egui::Label::new(words).extend());
        mark_heading(&r, title);
        ui.weak(RichText::new(note).font(theme::font(12.0)));
        at_end(ui, title, end);
    });
    ui.add_space(6.0);
}

/// The Overview's page is so low that the words on the picture must be short.
const LOW: f32 = 480.0;
/// Only the name, the status and the buttons fit.
const VERY_LOW: f32 = 400.0;

/// Widgets at the right end of a line, or on the next one if they do not fit.
/// Their width is known from the last frame.
pub(super) fn at_end(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    let id = Id::unique(("width at the end", salt));
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let line = ui.max_rect().width();
    let wide = known.is_none_or(|w| w <= line);
    match known.map(|w| ui.available_size_before_wrap().x - w) {
        Some(space) if space >= 0.0 => {
            let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.x);
            ui.add_space(space);
            ui.spacing_mut().item_spacing.x = gap;
        }
        Some(_) => ui.end_row(),
        None => {}
    }
    if !wide {
        ui.horizontal_wrapped(add);
        return;
    }
    let width = ui.horizontal(add).response.rect.width();
    if known.is_none_or(|w| (w - width).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, width));
        ui.ctx().request_discard("the end of a line has another width");
    }
}
