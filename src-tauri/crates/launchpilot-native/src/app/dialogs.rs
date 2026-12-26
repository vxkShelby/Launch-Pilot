//! The dialogs, as in the web app: Settings, the introduction, leftovers, disk
//! usage, library compare and the Update all confirmation. All are modal: egui
//! keeps pointer and Tab inside, `App::ui` hides the background from screen
//! readers, and closing gives focus back to the control that opened them.

use super::*;
use covers::Use;
use launchpilot_core::logic::{compare_libraries, group_leftovers, library_json, parse_library, size_by_launcher, LibraryEntry};
use list::Item;
use view::format_size;

/// The leftovers search gives up waiting after this (the web app's limit).
const LEFTOVERS_TIMEOUT: Duration = Duration::from_secs(30);
/// A larger paste is kept but not shown: laying it out again and again would freeze the window.
const SHOWN_PASTE: usize = 100_000;
/// Longer result lists get their own scroll area that draws only what is in view.
const LONG_LIST: usize = 200;

#[cfg(feature = "real-app")]
macro_rules! own_update {
    () => {
        "A newer LaunchPilot is downloaded only after you press Install & restart, from the address that its release on GitHub names, and is installed only if its signature is valid."
    };
}
#[cfg(not(feature = "real-app"))]
macro_rules! own_update {
    () => {
        "This native preview tells you about a newer LaunchPilot but does not install it."
    };
}
pub(super) const NETWORK_TEXT: &str = concat!(
    "No accounts, no telemetry, no analytics. LaunchPilot makes only these requests: GitHub, to check for its own updates and for PrismLauncher's latest release if PrismLauncher is installed; GOG's public content API, with the product ids of your installed GOG games, to read their latest build; Blizzard's public version service, with the region and public product code of each installed Battle.net game, to read its current build; Modrinth's public API, with the project ids of the mods in PrismLauncher instances where a Modrinth pack index is found, plus their Minecraft version and loader, to check for mod updates. Game names, folder paths and personal identifiers are not sent. ",
    own_update!(),
    " Update and Open buttons hand off to the launchers, which then go online on their own. What's new on a Steam game opens its news page on store.steampowered.com in your browser."
);

pub(super) enum Dialog {
    Settings,
    Intro,
    /// None: still looking.
    Leftovers(Option<Result<Vec<Leftover>, String>>),
    Disk(Option<Result<SpaceReport, String>>),
    Compare(Option<Result<Compared, String>>),
    /// Recent changes; true: opened from Settings.
    History(bool),
    /// A game: its key and name. What it shows is looked up in every frame.
    Game {
        key: String,
        name: String,
    },
    UpdateAll {
        choice: Choice,
        space: Option<Result<SpaceReport, String>>,
    },
}

impl Dialog {
    /// Also its id: one title, one kind of dialog.
    fn title(&self) -> String {
        let title = match self {
            Dialog::Settings => "Settings",
            Dialog::Intro => "Welcome to LaunchPilot",
            Dialog::Leftovers(_) => "Leftover folders",
            Dialog::Disk(_) => "Disk usage",
            Dialog::Compare(_) => "Compare with another PC",
            Dialog::History(_) => "Recent changes",
            Dialog::Game { name, .. } => name,
            Dialog::UpdateAll { choice, .. } => match &choice.scope {
                View::Launcher(id) => return format!("Update all in {}?", view::launcher_label(id)),
                _ => "Update all?",
            },
        };
        title.into()
    }
}

pub(super) struct Compared {
    summary: String,
    /// (title, lines, text when there are none)
    lists: [(String, Vec<String>, &'static str); 3],
}

pub(super) enum Loaded {
    Leftovers(Vec<Leftover>),
    Space(SpaceReport),
}

fn kind_text(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "orphan_folder" => (
            "Game folders no installed game points to",
            "This can be user data or a tool (for example Steam Controller Configs). Check before removing it.",
        ),
        "orphan_shader_cache" => (
            "Shader caches without an installed game",
            "Steam rebuilds shader caches when a game needs them.",
        ),
        "stuck_download" => (
            "Download folders without an installed game",
            "Leftovers of a download that no installed game owns.",
        ),
        _ => ("Other", ""),
    }
}

impl App {
    fn all_games(&self) -> Vec<Game> {
        self.ok_results().flat_map(|(_, r)| r.games.iter().cloned()).collect()
    }

    /// `focus`: the control that gets focus, see `dialog_wants_focus`.
    pub(super) fn open_dialog(&mut self, dialog: Dialog, focus: &'static str) {
        self.dialog = Some(dialog);
        self.flight = None;
        self.dialog_focus = Some(focus);
        self.said_before_dialog = self.said_count;
        self.dialog_seq += 1;
        self.load_deadline = None;
    }

    pub(super) fn open_settings(&mut self, focus: &'static str) {
        self.autostart = self.shell.autostart();
        self.quiet_edit = [self.prefs.quiet_from.clone(), self.prefs.quiet_to.clone()];
        self.open_dialog(Dialog::Settings, focus);
    }

    pub fn open_intro(&mut self) {
        self.open_dialog(Dialog::Intro, "first");
    }

    /// Reads something for the open dialog on a worker thread.
    fn load(&mut self, read: impl FnOnce() -> Loaded + Send + 'static) {
        let (tx, wake, seq) = (self.load_tx.clone(), self.wake.clone(), self.dialog_seq);
        let started = spawn(move || {
            let _ = tx.send((seq, read()));
            wake();
        });
        if let Err(e) = started {
            self.load_failed(e);
        }
    }

    fn load_failed(&mut self, e: String) {
        self.load_deadline = None;
        match &mut self.dialog {
            Some(Dialog::Leftovers(slot @ None)) => *slot = Some(Err(e)),
            Some(Dialog::Disk(slot @ None) | Dialog::UpdateAll { space: slot, .. }) => *slot = Some(Err(e)),
            _ => {}
        }
    }

    pub(super) fn open_leftovers(&mut self) {
        self.open_dialog(Dialog::Leftovers(None), "close");
        self.load_deadline = Some(Instant::now() + LEFTOVERS_TIMEOUT);
        // Walks folders on disk: only when the dialog opens, never on the timer.
        let find = self.backend.leftovers.clone();
        self.load(move || Loaded::Leftovers(find()));
    }

    pub(super) fn open_disk(&mut self) {
        self.open_dialog(Dialog::Disk(None), "close");
        let items = self
            .all_games()
            .into_iter()
            .filter(|g| g.launcher == "steam")
            .map(|g| PendingItem {
                launcher: g.launcher.into(),
                game_id: g.id,
                bytes: g.size_bytes,
            })
            .collect();
        self.load_space(items);
    }

    pub(super) fn load_space(&mut self, items: Vec<PendingItem>) {
        let space = self.backend.space.clone();
        self.load(move || Loaded::Space(space(&items)));
    }

    pub(super) fn poll_dialogs(&mut self) {
        while let Ok((seq, l)) = self.load_rx.try_recv() {
            if seq != self.dialog_seq {
                continue; // closed, or a newer one is open
            }
            match (l, &mut self.dialog) {
                (Loaded::Leftovers(v), Some(Dialog::Leftovers(slot @ None))) => *slot = Some(Ok(v)),
                (Loaded::Space(r), Some(Dialog::Disk(slot @ None) | Dialog::UpdateAll { space: slot, .. })) => *slot = Some(Ok(r)),
                _ => continue,
            }
            self.load_deadline = None;
        }
        if self.load_deadline.is_some_and(|t| Instant::now() >= t) {
            self.load_failed(format!("timed out after {} s", LEFTOVERS_TIMEOUT.as_secs()));
        }
    }

    /// "" without hidden launchers, else "`text`: names."
    fn hidden_note(&self, text: &str) -> String {
        match self.hidden_names() {
            n if n.is_empty() => String::new(),
            n => format!("{text}: {}.", n.join(", ")),
        }
    }

    fn library_entries(&self) -> Vec<LibraryEntry> {
        self.all_games()
            .into_iter()
            .map(|g| LibraryEntry {
                launcher: g.launcher.into(),
                id: g.id,
                name: g.name,
                status: g.status,
                build: g.installed_build,
            })
            .collect()
    }

    pub(super) fn copy_library(&mut self, ctx: &egui::Context) {
        let games = self.library_entries();
        if games.is_empty() {
            self.say("Nothing to copy yet.");
            return;
        }
        ctx.copy_text(library_json(&games));
        self.say(format!(
            "Library sent to the clipboard as JSON ({}; names, ids, status and build only, no folder paths).{}",
            plural(games.len(), "game"),
            self.hidden_note(" Hidden launchers are left out")
        ));
    }

    /// Gives focus to `r` if the open dialog wants it on the control called
    /// `name`. Asked for until it sticks: the first frame of a dialog is an
    /// invisible sizing pass, where nothing can take focus.
    pub(super) fn dialog_wants_focus(&mut self, r: &egui::Response, name: &str) {
        if self.dialog_focus != Some(name) {
            return;
        }
        if r.has_focus() {
            self.dialog_focus = None;
        } else {
            r.request_focus();
            r.ctx.request_repaint();
        }
    }

    pub(super) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return self.flight_ui(ctx);
        };
        let title = dialog.title();
        let screen = ctx.content_rect();
        let mut close = false;
        let mut go = false;
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).inner_margin(16);
        let id = Id::unique(("dialog", &title));
        let mut modal = egui::Modal::new(id).frame(frame);
        // Drawn under the content while the window comes out of the cover.
        let mut flight = None;
        let mut shown = 1.0;
        if let Dialog::Game { key, name } = &dialog {
            // Its place is known after the first frame, an invisible sizing pass.
            let sized = ctx.memory(|m| m.area_rect(id)).is_some();
            let (place, content) = theme::opening(ctx, id, if sized { 1.0 } else { 0.0 });
            shown = content;
            modal.area = egui::Modal::default_area(id).fade_in(false);
            modal.backdrop_color = theme::backdrop(place);
            if shown < 1.0 {
                modal.frame = Some(frame.invisible());
                let cover = self.cover_rect(ctx);
                let picture = cover.and_then(|_| self.picture_of(key, Use::Tile));
                let f = theme::Flight {
                    frame,
                    cover,
                    window: egui::Rect::NOTHING,
                    banner: egui::Rect::NOTHING,
                    picture,
                    name: name.clone(),
                };
                flight = Some((f, place));
            }
        }
        let modal = modal.show(ctx, |ui| {
            let under = (ui.painter().clone(), ui.painter().add(egui::Shape::Noop));
            ui.multiply_opacity(shown);
            let area = ui
                .stack()
                .iter()
                .find(|s| s.kind() == Some(egui::UiKind::Modal))
                .map(|s| s.unique_id);
            ui.set_width((screen.width() - 72.0).clamp(200.0, 560.0));
            // Painted: egui underlines a label that has the focus, like a link.
            let (color, font) = (ui.visuals().strong_text_color(), egui::TextStyle::Heading.resolve(ui.style()));
            let words = ui.painter().layout(title.clone(), font, color, ui.available_width());
            let (rect, heading) = ui.allocate_exact_size(words.size(), egui::Sense::focusable_noninteractive());
            ui.painter().galley(rect.min, words, color);
            heading.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, &title));
            mark_heading(&heading, &title);
            if matches!(dialog, Dialog::Intro | Dialog::History(_)) {
                // The dialog opens at its top, not scrolled to the button; Enter closes it from there.
                self.dialog_wants_focus(&heading, "first");
                close |= heading.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            }
            egui::ScrollArea::vertical()
                .max_height((screen.height() - 190.0).max(80.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    match &mut dialog {
                        Dialog::Settings => self.settings_ui(ui),
                        Dialog::Intro => self.intro_ui(ui),
                        Dialog::Leftovers(found) => self.leftovers_ui(ui, found.as_ref()),
                        Dialog::Disk(report) => self.disk_ui(ui, report.as_ref()),
                        Dialog::Compare(result) => self.compare_ui(ui, result),
                        Dialog::History(_) => self.history_ui(ui),
                        Dialog::Game { key, .. } => self.game_ui(ui, key),
                        Dialog::UpdateAll { choice, space } => self.confirm_ui(ui, choice, space.as_ref()),
                    }
                    self.follow_focus(ui, |a, id| !a.dialog_actions.contains(&id));
                });
            ui.separator();
            if self.said_in_dialog {
                self.said_ui(ui, |m| m.n <= self.said_before_dialog);
            }
            // Fixed ids: a new message above must not take the focus from Close.
            ui.scope_builder(line(ui, Id::unique(("dialog actions", &title))), |ui| {
                let button = |ui: &mut egui::Ui, text: &str| ui.button(text);
                let mut actions = Vec::new();
                match &dialog {
                    Dialog::UpdateAll { choice, .. } => {
                        // Cancel first: it is what a stray Enter would press.
                        let cancel = button(ui, "Cancel");
                        self.dialog_wants_focus(&cancel, "first");
                        let games = choice.selected();
                        let go_text = self.confirm_text(&games, choice.games.len()).go;
                        let run = theme::primary(ui, go_text);
                        let run = theme::button(ui, !games.is_empty(), run);
                        close |= cancel.clicked();
                        go = run.clicked();
                        actions.extend([cancel.id, run.id]);
                    }
                    Dialog::Game { key, .. } => {
                        let (ids, done) = self.game_actions_ui(ui, key);
                        close |= done;
                        actions = ids;
                    }
                    other => {
                        match other {
                            Dialog::Leftovers(Some(Ok(found))) if !found.is_empty() => {
                                let all = button(ui, "Copy all paths");
                                if all.clicked() {
                                    let paths: Vec<&str> = group_leftovers(found)
                                        .iter()
                                        .flat_map(|g| &g.items)
                                        .map(|l| l.path_display.as_str())
                                        .collect();
                                    ctx.copy_text(paths.join("\r\n"));
                                    self.say(format!("Sent {} to the clipboard.", plural(paths.len(), "path")));
                                }
                                actions.push(all.id);
                            }
                            Dialog::History(_) if !self.prefs.history.is_empty() => {
                                let clear = button(ui, "Clear");
                                if clear.clicked() {
                                    self.prefs.history.clear();
                                    self.save_prefs();
                                    self.say("Recent changes cleared.");
                                    self.dialog_focus = Some("close");
                                }
                                actions.push(clear.id);
                            }
                            _ => ui.skip_ahead_auto_ids(1),
                        }
                        let done = button(ui, if matches!(other, Dialog::Intro) { "Got it" } else { "Close" });
                        self.dialog_wants_focus(&done, "close");
                        close |= done.clicked();
                        actions.push(done.id);
                    }
                }
                self.dialog_actions = actions;
            });
            if let Some((mut f, place)) = flight {
                (f.window, f.banner) = (ui.min_rect() + frame.total_margin(), self.banner);
                f.paint(&under.0, under.1, place);
            }
            if let Some(area) = area {
                let bounds = node_bounds(ui.min_rect());
                ctx.accesskit_node_builder(area, |n| {
                    n.set_label(title.as_str());
                    n.set_modal();
                    n.set_bounds(bounds);
                });
            }
        });
        close |= modal.should_close();
        if self.dialog.is_some() {
            return; // a button opened another dialog in place of this one
        }
        if !close && !go {
            self.dialog = Some(dialog);
            return;
        }
        self.dialog_seq += 1; // drops an answer that is still on its way
        self.load_deadline = None;
        self.dialog_focus = None;
        match dialog {
            // These were opened from Settings and go back to it, on their button.
            Dialog::Leftovers(_) => self.open_settings("leftovers"),
            Dialog::Disk(_) => self.open_settings("disk"),
            Dialog::Compare(_) => self.open_settings("compare"),
            Dialog::History(true) => self.open_settings("changes"),
            Dialog::Settings | Dialog::History(false) => {}
            Dialog::Game { key, name } => {
                // Turned round on its way out, it still has the picture of the cover.
                let wide = self.picture_of(&key, Use::Hero).filter(|_| shown == 1.0);
                let picture = wide.or_else(|| self.picture_of(&key, Use::Tile));
                let f = theme::Flight {
                    frame,
                    cover: None, // looked up in every frame
                    window: modal.response.rect,
                    banner: self.banner,
                    picture,
                    name,
                };
                self.flight = theme::moving(ctx).then_some((id, f));
            }
            Dialog::Intro => {
                self.prefs.intro_seen = true;
                self.save_prefs();
            }
            Dialog::UpdateAll { choice, .. } => {
                self.choice_at = None;
                match self.under.take() {
                    None => {}
                    // Its answer may have come while it was covered: read again.
                    Some(Dialog::Leftovers(None)) => self.open_leftovers(),
                    Some(Dialog::Disk(None)) => self.open_disk(),
                    Some(d) => self.open_dialog(d, "close"),
                }
                if go {
                    self.run_update_all(choice);
                    if self.update_all.is_some() {
                        // The Update all button is disabled while it runs.
                        self.return_to = self.refresh_btn;
                    }
                }
            }
        }
        if self.dialog.is_none() {
            self.focus_back = self.return_to.take();
        }
        ctx.request_repaint();
    }

    // ------------------------------------------------------------- a game
    /// The closed window on its way back to its cover. It takes no input.
    fn flight_ui(&mut self, ctx: &egui::Context) {
        let Some((id, mut f)) = self.flight.take() else { return };
        let (place, _) = theme::opening(ctx, id, 0.0);
        if place == 0.0 {
            return;
        }
        f.cover = self.cover_rect(ctx);
        let layer = egui::LayerId::new(egui::Order::Foreground, id.with("flight"));
        let painter = ctx.layer_painter(layer);
        painter.rect_filled(ctx.content_rect(), 0.0, theme::backdrop(place));
        f.paint(&painter, painter.add(egui::Shape::Noop), place);
        self.flight = Some((id, f));
    }

    /// The cover the open window came from, if it is to be seen.
    fn cover_rect(&self, ctx: &egui::Context) -> Option<egui::Rect> {
        let r = self.cover.and_then(|id| ctx.read_response(id))?;
        r.interact_rect.is_positive().then_some(r.rect)
    }

    fn picture_of(&mut self, key: &str, what: Use) -> Option<egui::TextureHandle> {
        let (launcher, game) = key.split_once(':')?;
        self.covers.get(launcher, game, what)
    }

    /// `from` gets the focus back.
    pub(super) fn open_game(&mut self, g: &Game, from: Id) {
        self.return_to = Some(from);
        self.cover = None;
        let (key, name) = (view::game_key(g), g.name.clone());
        self.open_dialog(Dialog::Game { key, name }, "first");
    }

    /// Runs `show` with the game as the last check found it.
    fn with_game<T>(&mut self, key: &str, show: impl FnOnce(&mut Self, &Item) -> T) -> Option<T> {
        let lanes = std::mem::take(&mut self.lanes);
        // Its launcher's own page lists every game of it.
        let own = View::Launcher(key.split(':').next().unwrap_or_default().into());
        let view = std::mem::replace(&mut self.view, own);
        let item = self.items(&lanes, SortMode::Name).into_iter().find(|i| i.key() == key);
        self.view = view;
        // `show` may ask what a launcher can do.
        let item = item.map(|i| (i.g.clone(), i.from.clone(), i.ignored));
        self.lanes = lanes;
        let (g, from, ignored) = item?;
        Some(show(self, &Item { g: &g, from, ignored }))
    }

    fn game_ui(&mut self, ui: &mut egui::Ui, key: &str) {
        let shown = self.with_game(key, |app, item| {
            let g = item.g;
            let (cover, icon) = app.picture(ui, g, Use::Hero);
            let art = theme::Art {
                texture: cover.as_ref(),
                icon,
                name: &g.name,
                launcher: &item.from.name,
            };
            app.banner = theme::banner(ui, &art);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                theme::chip(ui, item.mark(), theme::status_word(g.status));
                let mut bits = vec![item.from.name.clone()];
                bits.extend(view::size_text(g).map(|s| format!("{s} installed")));
                bits.extend(item.ignored.then(|| "update ignored by you".into()));
                bits.extend(item.from.stale.then(|| "from an older check, the latest one failed".into()));
                ui.weak(bits.join(" · "));
            });
            if let Some(part) = view::part_done(g) {
                let bar = theme::progress(ui, part);
                ui.ctx()
                    .accesskit_node_builder(bar.id, |n| n.set_label(format!("Download progress for {}", g.name)));
            }
            for p in view::sub_line(g, item.from.can_update, now_ms() / 1000) {
                let l = ui.label(p.text);
                if let Some(t) = p.tip {
                    l.on_hover_text(t);
                }
            }
            if g.launcher == "steam" {
                app.whats_new_ui(ui, item);
            }
            match view::reason_line(g) {
                Some(why) => drop(ui.weak(why)),
                None if g.status == UpdateStatus::Unknown => drop(ui.weak(view::UNKNOWN_TIP)),
                None => {}
            }
            match app.phase(ui, key, false) {
                (theme::Phase::Asked | theme::Phase::Failed, age) if age < 1.0 => {
                    theme::arriving(ui, age, |ui| app.row_msg_ui(ui, key));
                }
                _ => app.row_msg_ui(ui, key),
            }
        });
        if shown.is_none() {
            ui.label("The last check no longer lists this game.");
        }
    }

    /// The game's news page, and the newest update post Steam has cached.
    fn whats_new_ui(&mut self, ui: &mut egui::Ui, item: &Item) {
        if let Some((title, date)) = item.g.cached_news.as_ref().and_then(|(t, at)| Some((t, view::format_date(*at)?))) {
            ui.label(format!("Newest update post in Steam's cache, from {date}: {title}"))
                .on_hover_text("Steam stored this post on this PC. It may be old, and it is not necessarily about an update that waits.");
        }
        let b = theme::link(ui, "What's new").on_hover_text("Opens the game's news page on store.steampowered.com in your browser.");
        let name = format!("What's new in {}, opens the browser", item.g.name);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Link, true, &name));
        if b.clicked() {
            self.run_action(item.g, &item.from.name, Ask::News);
        }
    }

    /// Update, Ignore or Restore, Launch and Close. True: close the window.
    fn game_actions_ui(&mut self, ui: &mut egui::Ui, key: &str) -> (Vec<Id>, bool) {
        let mut ids = Vec::new();
        let mut done = false;
        self.with_game(key, |app, item| {
            let g = item.g;
            let first = |app: &mut App, ui: &egui::Ui, ids: &[Id]| {
                if let Some(r) = ids.first().filter(|_| ids.len() == 1).and_then(|id| ui.ctx().read_response(*id)) {
                    app.dialog_wants_focus(&r, "first");
                }
            };
            if item.can_start() {
                ids.push(app.window_update_button(ui, item));
                first(app, ui, &ids);
            }
            let look = |ui: &egui::Ui, text: &str| {
                if item.can_start() {
                    egui::Button::new(text.to_string())
                } else {
                    theme::primary(ui, text)
                }
            };
            if let Some(b) = app.launch_button(ui, g, "Launch", look) {
                ids.push(b.id);
                first(app, ui, &ids);
                // Its answer goes to the status bar; the window is not needed any more.
                done |= super::list::pressed_once(&b);
            }
            if item.ignored || item.waits() {
                // One id for both, so the focus stays when one becomes the other.
                ui.scope_builder(egui::UiBuilder::new().scope_id(Id::unique("ignore or restore")), |ui| {
                    ids.push(app.ignore_button(ui, item));
                });
            }
        });
        ui.scope_builder(egui::UiBuilder::new().scope_id(Id::unique("close game")), |ui| {
            let b = theme::button(ui, true, egui::Button::new("Close"));
            if ids.is_empty() {
                self.dialog_wants_focus(&b, "first");
            }
            done |= b.clicked();
            ids.push(b.id);
        });
        (ids, done)
    }

    fn intro_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("LaunchPilot reads what your installed launchers already know from files on this PC. No accounts, no telemetry, no analytics. It goes online only to check GitHub for its own updates (and PrismLauncher's latest release, if you use it), to ask GOG for the latest build of your installed GOG games (by product id), to ask Blizzard for the current version of your installed Battle.net games (by region and public product code), and to ask Modrinth about the mods in PrismLauncher instances where a Modrinth pack index is found (by project id, Minecraft version and loader). Game names, folder paths and anything identifying you are not sent; those services see your IP address, as with any web request.");
        ui.add_space(6.0);
        for (status, text) in [
            (UpdateStatus::UpToDate, "No update pending."),
            (UpdateStatus::UpdateAvailable, "An update waits. These games come first."),
            (UpdateStatus::Updating, "Install is in progress."),
            (
                UpdateStatus::Unknown,
                "No reliable update info: the launcher doesn't expose it, or the online check failed. LaunchPilot won't guess.",
            ),
        ] {
            ui.horizontal_wrapped(|ui| {
                theme::chip(ui, theme::Mark::Status(status), theme::status_word(status));
                ui.label(text);
            });
        }
        ui.label("A green dot at a launcher in the sidebar: that launcher's process is running. Without it, it is not, LaunchPilot has no process name to check (Rockstar Games Launcher), or the list of processes could not be read.");
        ui.add_space(6.0);
        ui.label("Fields a launcher doesn't provide (size, last played, build) are left out, never guessed. Use Ignore on a pending update to leave that update out of the counts, notifications and Update all; it stays listed at the end, and its window has a Restore button. A tray icon, new-update notifications and Start with Windows are also in Settings; all three are off until you turn them on.");
        ui.add_space(6.0);
        ui.label(if self.prefs.single_keys {
            "Keyboard: with focus on a game, J/K or the arrow keys move from game to game, and Enter opens a game's window with its details and buttons. J/K also work when nothing has focus, and can be turned off in Settings. The full list is in Settings."
        } else {
            "Keyboard: with focus on a game, the arrow keys move from game to game, and Enter opens a game's window with its details and buttons. The full list is in Settings."
        });
    }

    fn leftovers_ui(&mut self, ui: &mut egui::Ui, found: Option<&Result<Vec<Leftover>, String>>) {
        ui.label("Folders in your Steam libraries that no installed game points to. LaunchPilot only lists them and never deletes anything. If you want one gone, copy its path, check what is inside, and remove it yourself in File Explorer (%USERPROFILE% in a path is your user folder).");
        let list = match found {
            None => {
                ui.label("Looking through your Steam library folders… this can take a few seconds.");
                return;
            }
            Some(Err(e)) => {
                let color = theme::of(ui).error;
                live_label(ui, RichText::new(format!("Could not look for leftovers: {e}")).color(color));
                return;
            }
            Some(Ok(list)) => list,
        };
        live_label(ui, leftovers_summary(list));
        for g in group_leftovers(list) {
            let (title, note) = kind_text(g.kind);
            section(ui, &format!("{}: {title} ({})", self.label(g.launcher), g.items.len()));
            if !note.is_empty() {
                ui.weak(note);
            }
            for l in g.items {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&l.path_display);
                    let size = ui.weak(l.size_bytes.map_or("size unknown".into(), |b| format_size(Some(b))));
                    if l.size_bytes.is_none() {
                        size.on_hover_text(
                            "Could not be counted: too many files, or a folder that cannot be read. No partial sum is shown",
                        );
                    }
                    let b = ui.small_button("Copy path");
                    let name = format!("Copy path {}", l.path_display);
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
                    if b.clicked() {
                        ui.ctx().copy_text(l.path_display.clone());
                        self.say(format!("Sent to the clipboard: {}", l.path_display));
                    }
                });
            }
        }
    }

    fn disk_ui(&self, ui: &mut egui::Ui, report: Option<&Result<SpaceReport, String>>) {
        ui.label("Game sizes as each launcher reports them in the last check; LaunchPilot measures nothing here. Games without a reported size are counted, never estimated.");
        section(ui, "Per launcher");
        let games = self.all_games();
        if games.is_empty() {
            ui.label("No games read yet.");
        }
        for r in size_by_launcher(games.iter().map(|g| (g.launcher, g.size_bytes))) {
            let approx = if view::APPROX_SIZE_LAUNCHERS.contains(&r.launcher.as_str()) {
                "approx. "
            } else {
                ""
            };
            let size = if r.sized > 0 {
                format!("{approx}{} ({})", format_size(Some(r.bytes)), plural(r.sized, "game"))
            } else {
                "size not reported".into()
            };
            let extra = match (r.no_size, r.sized) {
                (0, _) => String::new(),
                (u, 0) => format!(" for {}", plural(u, "game")),
                (u, _) => format!(" + {} of unknown size", plural(u, "game")),
            };
            ui.label(format!("{}: {size}{extra}", self.label(&r.launcher)));
        }
        let hidden = self.hidden_note("Hidden, not read");
        if !hidden.is_empty() {
            ui.label(hidden);
        }
        section(ui, "Steam libraries per drive");
        match report {
            None => {
                ui.label("Reading free space…");
            }
            Some(Err(e)) => {
                ui.colored_label(theme::of(ui).error, format!("Could not read the drives: {e}"));
            }
            Some(Ok(rep)) => {
                if rep.drives.is_empty() && rep.unplaced == 0 {
                    ui.label("No Steam games read.");
                }
                for d in &rep.drives {
                    let extra = if d.unknown_size > 0 {
                        format!(" + {} of unknown size", plural(d.unknown_size, "game"))
                    } else {
                        String::new()
                    };
                    let free = d
                        .free_bytes
                        .map_or("free space unreadable".into(), |f| format!("{} free", format_size(Some(f))));
                    let line = format!(
                        "{} Steam games {} ({}){extra} · {free}",
                        d.drive,
                        format_size(Some(d.required_bytes)),
                        plural(d.games, "game")
                    );
                    live_label(ui, line);
                }
                if rep.unplaced > 0 {
                    ui.label(format!("Drive unknown for {}.", plural(rep.unplaced, "Steam game")));
                }
            }
        }
        ui.weak("Only Steam says which drive a game is on. EA sizes are the installer's estimate.");
    }

    fn compare_ui(&mut self, ui: &mut egui::Ui, result: &mut Option<Result<Compared, String>>) {
        ui.label("On the other PC, open Settings and click Copy library as JSON, bring that text here (for example in a chat to yourself or a USB stick), and paste it below. It is only read, never run, and is not saved.");
        // Taken before the text field sees it: it would lay out every line.
        let paste = ui.input_mut(|i| {
            let long = |e: &egui::Event| matches!(e, egui::Event::Paste(t) if t.len() > SHOWN_PASTE);
            let at = i.events.iter().position(long)?;
            match i.events.remove(at) {
                egui::Event::Paste(t) => Some(t),
                _ => None,
            }
        });
        if let Some(t) = paste {
            self.say(format!("Pasted {} characters.", t.chars().count()));
            self.compare_text = t;
            self.dialog_focus = Some("first");
        }
        let long = self.compare_text.len() > SHOWN_PASTE;
        if long {
            ui.horizontal_wrapped(|ui| {
                ui.label("A long text is pasted; it is not shown here.");
                if ui.button("Clear").clicked() {
                    self.compare_text.clear();
                    self.dialog_focus = Some("first");
                }
            });
        } else {
            let label = ui.label("Library JSON from the other PC");
            let mut text = std::mem::take(&mut self.compare_text);
            let edit = ui
                .add(egui::TextEdit::multiline(&mut text).desired_rows(5).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            self.compare_text = text;
            self.dialog_wants_focus(&edit, "first");
        }
        let run = ui.button("Compare");
        if long {
            self.dialog_wants_focus(&run, "first");
        }
        if run.clicked() {
            *result = Some(self.compare());
        }
        match result {
            None => {}
            Some(Err(e)) => {
                let color = theme::of(ui).error;
                live_label(ui, RichText::new(e.as_str()).color(color));
            }
            Some(Ok(c)) => {
                live_label(ui, &c.summary);
                for (title, lines, none) in &c.lists {
                    section(ui, &format!("{title} ({})", lines.len()));
                    if lines.is_empty() {
                        ui.weak(*none);
                    } else if lines.len() <= LONG_LIST {
                        lines.iter().for_each(|l| drop(ui.label(l)));
                    } else {
                        let height = ui.text_style_height(&egui::TextStyle::Body);
                        egui::ScrollArea::vertical()
                            .id_salt(title)
                            .max_height(240.0)
                            .show_rows(ui, height, lines.len(), |ui, range| {
                                for l in &lines[range] {
                                    ui.add(egui::Label::new(l).truncate());
                                }
                            });
                    }
                }
            }
        }
    }

    fn confirm_ui(&mut self, ui: &mut egui::Ui, choice: &mut Choice, space: Option<&Result<SpaceReport, String>>) {
        if choice.changed {
            ui.strong("The list changed after this dialog opened. Check it again.");
        }
        let games = choice.selected();
        let text = self.confirm_text(&games, choice.games.len());
        ui.label(&text.ask);
        ui.weak("Most recently played first; games without a known date come last, by name.");
        for g in &choice.games {
            let key = view::game_key(g);
            let mut on = choice.chosen.contains(&key);
            let mut sub = vec![self.label(g.launcher)];
            if let Some(d) = g.last_played.and_then(view::format_date) {
                sub.push(format!("Last played {d}"));
            }
            sub.push(match g.update_bytes_total {
                Some(b) => format!("{} to download", format_size(Some(b))),
                None => "Download size unknown".into(),
            });
            ui.scope_builder(line(ui, Id::unique(("choice", &key))), |ui| {
                let r = ui.checkbox(&mut on, &g.name);
                let name = format!("{}, {}", g.name, sub.join(", "));
                r.widget_info(|| egui::WidgetInfo::selected(egui::accesskit::Role::CheckBox, true, on, &name));
                ui.weak(sub.join(" · "));
                if r.changed() {
                    if on {
                        choice.chosen.insert(key);
                    } else {
                        choice.chosen.remove(&key);
                    }
                    self.choice_changed();
                }
            });
        }
        ui.add_space(6.0);
        for l in &text.launchers {
            ui.label(format!("• {l}"));
        }
        if !text.size.is_empty() {
            ui.label(&text.size);
        }
        if !games.is_empty() {
            // After a tick the old lines stay, disabled, until the new ones are here.
            ui.scope(|ui| {
                if self.choice_at.is_some() {
                    ui.disable();
                }
                space_ui(ui, space);
            });
        }
        ui.weak("Only Steam takes a request for a specific game; other launchers are opened once and you start the updates there. What happens next is up to each launcher, which may also update games you left out.");
    }

    fn compare(&self) -> Result<Compared, String> {
        let here = self.library_entries();
        let there = parse_library(self.compare_text.trim())?;
        let read = |g: &&LibraryEntry| !self.prefs.hidden.contains(&g.launcher);
        let comparable: Vec<LibraryEntry> = there.iter().filter(read).cloned().collect();
        let d = compare_libraries(&here, &comparable);
        let who = |g: &LibraryEntry| format!("{} ({})", g.name, view::launcher_label(&g.launcher));
        let build = |g: &LibraryEntry| g.build.clone().unwrap_or_default();
        Ok(Compared {
            summary: format!(
                "This PC: {}. Other PC: {}.{}",
                plural(here.len(), "game"),
                plural(there.len(), "game"),
                self.hidden_note(" Hidden on this PC, so not compared")
            ),
            lists: [
                ("Only on this PC".into(), d.only_here.iter().map(who).collect(), "None."),
                ("Only on the other PC".into(), d.only_there.iter().map(who).collect(), "None."),
                (
                    "Different build".into(),
                    d.builds
                        .iter()
                        .map(|(h, t)| format!("{}: {} here, {} there", who(h), build(h), build(t)))
                        .collect(),
                    "None among games that report a build on both PCs.",
                ),
            ],
        })
    }
}

fn leftovers_summary(list: &[Leftover]) -> String {
    if list.is_empty() {
        return "Nothing found. Only Steam libraries on local drives are checked.".into();
    }
    let known: Vec<u64> = list.iter().filter_map(|l| l.size_bytes).collect();
    let total = format_size(Some(known.iter().fold(0, |a, b| a.saturating_add(*b))));
    let sizes = match list.len() - known.len() {
        _ if known.is_empty() => "Size unknown for all of them.".into(),
        0 => format!("Known size: {total}."),
        n => format!("Known size: {total}; size unknown for {n}."),
    };
    format!("{} found. {sizes}", plural(list.len(), "folder"))
}

/// The warning of the Update all confirmation; empty when everything fits. It never blocks.
fn short_of_space(r: &SpaceReport) -> String {
    let short: Vec<String> = r
        .drives
        .iter()
        .filter_map(|d| {
            let free = d.free_bytes.filter(|f| *f < d.required_bytes)?;
            let (need, free) = (format_size(Some(d.required_bytes)), format_size(Some(free)));
            Some(format!("{} needs at least {need} but has {free} free", d.drive))
        })
        .collect();
    if short.is_empty() {
        return String::new();
    }
    format!(
        "Not enough free space: {}. You can still continue, but the download may stall.",
        short.join("; ")
    )
}

/// What the drives have room for.
fn space_ui(ui: &mut egui::Ui, space: Option<&Result<SpaceReport, String>>) {
    // If the check fails, free space is just not shown; the size above still holds.
    if let Some(Ok(r)) = space {
        for d in &r.drives {
            let need = if d.required_bytes > 0 {
                format!("{} to download", format_size(Some(d.required_bytes)))
            } else {
                "download size unknown".into()
            };
            let extra = if d.unknown_size > 0 && d.required_bytes > 0 {
                format!(" (+ {} of unknown size)", plural(d.unknown_size, "game"))
            } else {
                String::new()
            };
            let free = match d.free_bytes {
                Some(f) => format!("{} free on {}", format_size(Some(f)), d.drive),
                None => format!("free space on {} unreadable", d.drive),
            };
            ui.label(format!("• {} {need}{extra} · {free}", d.drive));
        }
        if r.unplaced > 0 {
            ui.label(format!(
                "• Drive unknown for {} (only Steam downloads are placed on a drive).",
                plural(r.unplaced, "game")
            ));
        }
        let warning = short_of_space(r);
        if !warning.is_empty() {
            let color = theme::of(ui).error;
            live_label(ui, RichText::new(warning).color(color));
        }
    }
}
