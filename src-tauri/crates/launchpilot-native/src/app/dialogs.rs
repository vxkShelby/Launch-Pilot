//! Leftovers, disk usage and library export/compare (web dialogs
//! `#leftovers-panel`, `#disk-panel`, `#compare-panel`). PORT: these are egui
//! windows, not modal `<dialog>`s: no focus trap and no inert background.
//! Opening one is announced and moves focus into it; Escape or Close returns
//! focus to the Tools button.

use super::*;
use launchpilot_core::leftovers::Leftover;
use launchpilot_core::logic::{
    compare_libraries, format_size, group_leftovers, library_json, parse_library, size_by_launcher, LibraryEntry,
};

pub(super) enum Dialog {
    Leftovers(Option<Vec<Leftover>>),
    Disk(Option<core::SpaceReport>),
    Compare {
        text: String,
        result: Option<Result<logic::LibraryDiff, String>>,
    },
}

pub(super) enum Loaded {
    Leftovers(Vec<Leftover>),
    Disk(core::SpaceReport),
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

    fn open_dialog(&mut self, dialog: Dialog, text: &str) {
        self.dialog = Some(dialog);
        self.dialog_focus = true;
        self.say(text);
    }

    pub(super) fn open_leftovers(&mut self) {
        self.open_dialog(
            Dialog::Leftovers(None),
            "Leftovers opened. Looking through your Steam library folders.",
        );
        let (tx, ctx) = (self.load_tx.clone(), self.ctx.clone());
        // Walks folders on disk: only when the dialog opens, never on the timer.
        std::thread::spawn(move || {
            let _ = tx.send(Loaded::Leftovers(launchpilot_core::leftovers::find()));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub(super) fn open_disk(&mut self) {
        self.open_dialog(Dialog::Disk(None), "Disk usage opened. Reading free space.");
        let items: Vec<core::PendingItem> = self
            .all_games()
            .into_iter()
            .filter(|g| g.launcher == "steam")
            .map(|g| core::PendingItem {
                launcher: g.launcher.into(),
                game_id: g.id,
                bytes: g.size_bytes,
            })
            .collect();
        let (tx, ctx) = (self.load_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Loaded::Disk(core::update_space(&items)));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    pub(super) fn poll_dialogs(&mut self) {
        while let Ok(l) = self.load_rx.try_recv() {
            let text = match (l, &mut self.dialog) {
                (Loaded::Leftovers(v), Some(Dialog::Leftovers(slot))) => {
                    let n = v.len();
                    *slot = Some(v);
                    format!("Leftovers: {} found.", if n == 0 { "nothing".into() } else { plural(n, "item") })
                }
                (Loaded::Disk(r), Some(Dialog::Disk(slot))) => {
                    *slot = Some(r);
                    "Disk usage: free space read.".into()
                }
                _ => continue, // dialog closed or replaced meanwhile: drop the late answer
            };
            self.say(text);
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

    pub(super) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut open = !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut close_clicked = false;
        let mut first = None;
        let title = match dialog {
            Dialog::Leftovers(_) => "Leftovers (report only)",
            Dialog::Disk(_) => "Disk usage",
            Dialog::Compare { .. } => "Compare libraries",
        };
        egui::Window::new(title).open(&mut open).default_width(560.0).vscroll(true).show(ctx, |ui| {
            let close = ui.button("Close");
            close.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, format!("Close {title}")));
            close_clicked = close.clicked();
            first = Some(close);
            match &mut dialog {
            Dialog::Leftovers(None) => {
                ui.label("Looking through your Steam library folders… this can take a few seconds.");
            }
            Dialog::Leftovers(Some(list)) => {
                if list.is_empty() {
                    ui.label("Nothing found: every folder in your Steam libraries belongs to an installed game.");
                }
                ui.weak("LaunchPilot only lists these. It never deletes anything.");
                let mut paths = Vec::new();
                for g in group_leftovers(list) {
                    let (title, note) = kind_text(g.kind);
                    ui.strong(format!("{title} ({})", g.items.len()));
                    if !note.is_empty() {
                        ui.weak(note);
                    }
                    for l in g.items {
                        let size = l.size_bytes.map_or("size not counted (too many files)".to_string(), |b| format_size(Some(b)));
                        ui.label(format!("{} · {size}", l.path_display));
                        paths.push(l.path_display.clone());
                    }
                }
                if !paths.is_empty() && ui.button("Copy all paths").clicked() {
                    ui.ctx().copy_text(paths.join("\n"));
                    self.say(format!("Copied {} to the clipboard.", plural(paths.len(), "path")));
                }
            }
            Dialog::Disk(report) => {
                ui.strong("Installed size per launcher (as the launchers report it)");
                let games = self.all_games();
                if games.is_empty() {
                    ui.label("No games read yet.");
                }
                for r in size_by_launcher(games.iter().map(|g| (g.launcher, g.size_bytes))) {
                    let approx = if view::APPROX_SIZE_LAUNCHERS.contains(&r.launcher.as_str()) { "approx. " } else { "" };
                    let size = if r.sized > 0 { format!("{approx}{} ({})", format_size(Some(r.bytes)), plural(r.sized, "game")) } else { "size not reported".into() };
                    let extra = match (r.no_size, r.sized) {
                        (0, _) => String::new(),
                        (u, 0) => format!(" for {}", plural(u, "game")),
                        (u, _) => format!(" + {} of unknown size", plural(u, "game")),
                    };
                    ui.label(format!("{}: {size}{extra}", self.label(&r.launcher)));
                }
                ui.separator();
                ui.strong("Steam games per drive");
                match report {
                    None => {
                        ui.label("Reading free space…");
                    }
                    Some(rep) => {
                        if rep.drives.is_empty() && rep.unplaced == 0 {
                            ui.label("No Steam games read.");
                        }
                        for d in &rep.drives {
                            let extra = if d.unknown_size > 0 { format!(" + {} of unknown size", plural(d.unknown_size, "game")) } else { String::new() };
                            let free = d.free_bytes.map_or("free space unreadable".to_string(), |f| format!("{} free", format_size(Some(f))));
                            ui.label(format!("{} Steam games {} ({}){extra} · {free}", d.drive, format_size(Some(d.required_bytes)), plural(d.games, "game")));
                        }
                        if rep.unplaced > 0 {
                            ui.label(format!("Drive unknown for {}.", plural(rep.unplaced, "Steam game")));
                        }
                    }
                }
            }
            Dialog::Compare { text, result } => {
                ui.label("Paste the text from \"Copy library as JSON\" on the other PC. Only launcher, id, name, status and build are compared.");
                let edit = ui.add(egui::TextEdit::multiline(text).desired_rows(6).desired_width(f32::INFINITY).char_limit(logic::MAX_LIBRARY_CHARS));
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::MultilineTextInput, true, "Library JSON from the other PC"));
                first = Some(edit);
                if ui.button("Compare").clicked() {
                    let here = self.library_entries();
                    let r = parse_library(text).map(|there| compare_libraries(&here, &there));
                    self.say(match &r {
                        Err(e) => e.clone(),
                        Ok(d) => format!(
                            "Compared. Only on this PC: {}. Only on the other PC: {}. Different builds: {}.",
                            d.only_here.len(),
                            d.only_there.len(),
                            d.builds.len()
                        ),
                    });
                    *result = Some(r);
                }
                match result {
                    Some(Err(e)) => {
                        ui.colored_label(error_color(ui), e.as_str());
                    }
                    Some(Ok(d)) => {
                        let line = |g: &LibraryEntry| format!("{} ({})", g.name, g.launcher);
                        ui.strong(format!("Only on this PC ({})", d.only_here.len()));
                        d.only_here.iter().for_each(|g| drop(ui.label(line(g))));
                        ui.strong(format!("Only on the other PC ({})", d.only_there.len()));
                        d.only_there.iter().for_each(|g| drop(ui.label(line(g))));
                        ui.strong(format!("Different builds ({})", d.builds.len()));
                        for (h, t) in &d.builds {
                            ui.label(format!("{}: here {}, there {}", line(h), h.build.as_deref().unwrap_or("—"), t.build.as_deref().unwrap_or("—")));
                        }
                    }
                    None => {}
                }
            }
            }
        });
        if open && !close_clicked {
            self.dialog = Some(dialog);
            // Asked for until it sticks: the window's first frame is an invisible
            // sizing pass, where widgets cannot take focus.
            if let (true, Some(w)) = (self.dialog_focus, first) {
                if w.has_focus() {
                    self.dialog_focus = false;
                } else {
                    w.request_focus();
                    ctx.request_repaint();
                }
            }
        } else if let Some(id) = self.tools_id {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub(super) fn tools_menu(&mut self, ui: &mut egui::Ui) {
        let menu = ui.menu_button("Tools", |ui| {
            if ui.button("Leftovers…").clicked() {
                self.open_leftovers();
                ui.close();
            }
            if ui.button("Disk usage…").clicked() {
                self.open_disk();
                ui.close();
            }
            if ui.button("Copy library as JSON").clicked() {
                ui.ctx().copy_text(library_json(&self.library_entries()));
                self.say("Copied the library as JSON (launcher, id, name, status, build only).");
                ui.close();
            }
            if ui.button("Compare libraries…").clicked() {
                self.open_dialog(
                    Dialog::Compare {
                        text: String::new(),
                        result: None,
                    },
                    "Compare libraries opened.",
                );
                ui.close();
            }
        });
        self.tools_id = Some(menu.response.id);
    }
}
