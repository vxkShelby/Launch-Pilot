//! The banner for a newer LaunchPilot, as in the web app. Checking happens at
//! the start and with the automatic refresh; nothing is downloaded before the
//! user presses "Install & restart".

use super::*;
use crate::updater::{Progress, Release, INSTALL_ENABLED};

pub type CheckUpdate = Arc<dyn Fn() -> Result<Option<Release>, String> + Send + Sync>;
/// Downloads, verifies and starts the installer. After `Ok` the app must exit.
pub type InstallUpdate = Arc<dyn Fn(&Release, Progress) -> Result<(), String> + Send + Sync>;

/// `None` in a build that must not install (see `updater::INSTALL_ENABLED`).
pub(super) fn real_install() -> Option<InstallUpdate> {
    INSTALL_ENABLED.then(|| Arc::new(crate::updater::install) as InstallUpdate)
}

enum Msg {
    Checked(Result<Option<Release>, String>),
    Received(u64, Option<u64>),
    Installed(Result<(), String>),
}

pub(super) struct SelfUpdate {
    checking: bool,
    /// Update all waits for this, and the other way round.
    pub installing: bool,
    found: Option<Release>,
    text: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for SelfUpdate {
    fn default() -> Self {
        let (tx, rx) = channel();
        SelfUpdate {
            checking: false,
            installing: false,
            found: None,
            text: String::new(),
            tx,
            rx,
        }
    }
}

impl SelfUpdate {
    /// What the banner says; "" for no banner.
    pub fn text(&self) -> &str {
        &self.text
    }

    #[cfg(test)]
    pub fn checking(&self) -> bool {
        self.checking
    }
}

impl App {
    /// Once a newer version is known there is nothing more to ask.
    pub(super) fn check_self_update(&mut self) {
        let u = &self.self_update;
        if u.checking || u.found.is_some() || self.update_all.is_some() {
            return;
        }
        let (check, tx, wake) = (self.backend.check_update.clone(), u.tx.clone(), self.wake.clone());
        // Without a thread the next automatic refresh tries again.
        let started = spawn(move || {
            let _ = tx.send(Msg::Checked(check()));
            wake();
        });
        self.self_update.checking = started.is_ok();
    }

    /// Only ever called for a press of "Install & restart".
    fn install_self_update(&mut self) {
        let (Some(install), Some(release)) = (self.backend.install.clone(), self.self_update.found.clone()) else {
            return;
        };
        if self.self_update.installing || self.update_all.is_some() {
            return;
        }
        let version = release.version.to_string();
        let (tx, wake) = (self.self_update.tx.clone(), self.wake.clone());
        let started = spawn(move || {
            let progress = |bytes, total| {
                let _ = tx.send(Msg::Received(bytes, total));
                wake();
            };
            let result = install(&release, &progress);
            let _ = tx.send(Msg::Installed(result));
            wake();
        });
        match started {
            Ok(()) => {
                self.self_update.installing = true;
                self.self_update.text = format!("Downloading v{version}…");
                self.say(format!("Downloading LaunchPilot v{version}…"));
            }
            Err(e) => self.install_failed(&e),
        }
    }

    /// A trace in crash.log: otherwise a failed or unfinished update is gone
    /// with the window.
    fn log_update(&self, line: &str) {
        if self.backend.persist {
            launchpilot_core::log_crash(&format!("update from v{}: {line}", env!("CARGO_PKG_VERSION")));
        }
    }

    fn install_failed(&mut self, e: &str) {
        let Some(r) = &self.self_update.found else { return };
        let text = format!("Update to v{} failed: {e}. Nothing was installed.", r.version);
        self.log_update(&text);
        self.self_update.text = text.clone();
        self.say(text);
    }

    pub(super) fn poll_self_update(&mut self) {
        while let Ok(msg) = self.self_update.rx.try_recv() {
            let u = &mut self.self_update;
            match msg {
                Msg::Checked(result) => {
                    u.checking = false;
                    match result {
                        Ok(None) => {}
                        Ok(Some(r)) => {
                            u.text = format!("Update available: LaunchPilot v{}.", r.version);
                            u.found = Some(r);
                            let text = u.text.clone();
                            self.say(text);
                        }
                        // Quiet, and never on top of another message.
                        Err(e) if self.said.is_empty() => self.say_for(
                            format!("Could not check for a LaunchPilot update ({e}). It is tried again on the next automatic refresh or the next start."),
                            Duration::from_secs(15),
                        ),
                        Err(_) => {}
                    }
                }
                Msg::Received(bytes, total) => {
                    if let (Some(r), Some(total)) = (&u.found, total.filter(|t| *t > 0)) {
                        u.text = match bytes * 100 / total {
                            100.. => format!("Checking the signature of v{}…", r.version),
                            percent => format!("Downloading v{}… {percent}%", r.version),
                        };
                    }
                }
                Msg::Installed(Ok(())) => {
                    u.text = "The installer has started. LaunchPilot closes now.".into();
                    // The installer replaces this exe and starts it again.
                    self.window_request = Some(WindowRequest::Quit);
                    let to = u.found.as_ref().map_or_else(String::new, |r| r.version.to_string());
                    self.log_update(&format!("the installer for v{to} has started"));
                }
                Msg::Installed(Err(e)) => {
                    u.installing = false;
                    self.install_failed(&e);
                }
            }
        }
    }

    pub(super) fn self_update_ui(&mut self, ui: &mut egui::Ui) {
        if self.self_update.text.is_empty() {
            return;
        }
        // Its own id: it appears later than its neighbours and must not move theirs.
        ui.scope_builder(line(ui, Id::unique("self update")), |ui| {
            ui.label(&self.self_update.text);
            if self.self_update.found.is_none() {
                return;
            }
            let possible = self.backend.install.is_some();
            let on = possible && !self.self_update.installing && self.update_all.is_none();
            if theme::button(ui, on, egui::Button::new("Install & restart")).clicked() {
                self.install_self_update();
            }
            if !possible {
                ui.weak("Installing is switched off in this preview. The installed LaunchPilot updates itself.");
            } else if self.update_all.is_some() {
                ui.weak("Possible once Update all has finished.");
            }
        });
    }
}
