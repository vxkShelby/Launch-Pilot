//! "Update all": the confirmed games are sent one after another. Only Steam
//! takes a request for one game; every other launcher is opened once.

use super::*;

/// Between two launcher calls, as in the web app.
const STEP_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 400 });
/// The launchers write their new state before it is read again.
const SETTLE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 1500 });
/// How long the results stay on screen (stated in the message).
const RESULT_FOR: Duration = Duration::from_secs(120);

struct Step {
    launcher: String,
    /// Empty: only open the launcher.
    game_id: String,
    games: Vec<Game>,
}

/// A run in progress.
pub(super) struct UpdateAll {
    steps: Vec<Step>,
    working: usize,
    requested: usize,
    opened: Vec<String>,
    failed: usize,
    first_failure: String,
}

impl UpdateAll {
    pub fn progress(&self) -> String {
        format!("Working {}/{}…", self.working + 1, self.steps.len())
    }
}

pub(super) enum AllMsg {
    Working(usize),
    Did(usize, Result<(), String>),
    /// Every step is done.
    Sent,
    /// The launchers had time to react.
    Finished,
}

/// Changes when a refresh changes what Update all would do.
fn signature(games: &[Game]) -> Vec<(String, Option<u64>)> {
    let mut v: Vec<_> = games.iter().map(|g| (view::game_key(g), g.update_bytes_total)).collect();
    v.sort();
    v
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The sentences of the confirmation.
pub(super) struct Confirm {
    pub ask: String,
    pub launchers: Vec<String>,
    pub size: String,
    pub go: &'static str,
}

impl App {
    /// Games Update all would act on: not ignored, from a check that worked, in
    /// a launcher that can start an update.
    pub(super) fn updatable(&self) -> impl Iterator<Item = &Game> {
        let lanes = self.ids.iter().filter_map(|id| match self.lanes.get(id) {
            Some(Lane::Ok { result, .. }) if result.can_update => Some(result),
            _ => None,
        });
        lanes
            .flat_map(|r| &r.games)
            .filter(|g| g.status == UpdateStatus::UpdateAvailable && !self.is_ignored(&view::game_key(g)))
    }

    /// Opens the confirmation. Nothing is sent before its Continue button.
    pub(super) fn confirm_update_all(&mut self, note: &'static str) {
        if self.update_all.is_some() {
            return;
        }
        if self.self_update.installing {
            self.say("LaunchPilot is installing its own update; Update all is unavailable until it restarts.");
            return;
        }
        let games: Vec<Game> = self.updatable().cloned().collect();
        if games.is_empty() {
            if !note.is_empty() {
                self.say("Nothing left to update: the list changed after the dialog opened.");
            }
            return;
        }
        match self.dialog.take() {
            None => self.return_to = self.update_all_btn,
            covered => self.under = covered,
        }
        let items: Vec<PendingItem> = games
            .iter()
            .map(|g| PendingItem {
                launcher: g.launcher.into(),
                game_id: g.id.clone(),
                bytes: g.update_bytes_total,
            })
            .collect();
        self.open_dialog(Dialog::UpdateAll { games, note, space: None }, "first");
        self.load_space(items);
    }

    /// Tray menu "Update all…": the same confirmation, never a silent start.
    pub(super) fn update_all_from_tray(&mut self) {
        if matches!(self.dialog, Some(Dialog::UpdateAll { .. })) {
            return;
        }
        if self.update_all.is_some() {
            self.say("Update all is already running.");
        } else if self.updatable().next().is_none() {
            self.say("Nothing to update right now.");
        } else {
            self.confirm_update_all("");
        }
    }

    pub(super) fn confirm_text(&self, games: &[Game], note: &str) -> Confirm {
        let mut per_launcher: Vec<(&str, usize)> = Vec::new();
        for g in games {
            match per_launcher.iter_mut().find(|(l, _)| *l == g.launcher) {
                Some((_, n)) => *n += 1,
                None => per_launcher.push((g.launcher, 1)),
            }
        }
        let (mut requests, mut opens) = (0, 0);
        let mut launchers = Vec::new();
        for (launcher, n) in per_launcher {
            let label = self.label(launcher);
            let count = plural(n, "game");
            launchers.push(if view::update_is_request(launcher) {
                requests += n;
                format!("{label}: {count}. LaunchPilot asks {label} to verify each one; what it downloads is up to {label}.")
            } else {
                opens += 1;
                let updates = if n == 1 { "update" } else { "updates" };
                format!("{label}: {count}. LaunchPilot only opens {label}; you start the {updates} there.")
            });
        }
        let mut ask = Vec::new();
        if requests > 0 {
            ask.push(format!("send {}", plural(requests, "request")));
        }
        if opens > 0 {
            ask.push(format!("open {}", plural(opens, "launcher")));
        }
        let known: Vec<u64> = games.iter().filter_map(|g| g.update_bytes_total).collect();
        let total = known.iter().fold(0u64, |a, b| a.saturating_add(*b));
        Confirm {
            ask: format!("{note}{} for {}?", capitalized(&ask.join(" and ")), plural(games.len(), "game")),
            launchers,
            size: match games.len() - known.len() {
                _ if known.is_empty() => "Download size unknown for all of these games.".into(),
                unknown => format!(
                    "Known download size: {} ({} of {} games){}.",
                    view::format_size(Some(total)),
                    known.len(),
                    games.len(),
                    if unknown > 0 {
                        format!("; size unknown for {}", plural(unknown, "game"))
                    } else {
                        String::new()
                    }
                ),
            },
            go: match (requests, opens) {
                (0, _) => "Open launchers",
                (_, 0) => "Send requests",
                _ => "Send and open",
            },
        }
    }

    /// The user confirmed exactly these games.
    pub(super) fn run_update_all(&mut self, confirmed: Vec<Game>) {
        if self.update_all.is_some() {
            return;
        }
        if self.self_update.installing {
            self.say("Nothing was sent: LaunchPilot started installing its own update while the dialog was open.");
            return;
        }
        // A refresh changed the list while the dialog was open: ask again.
        let now: Vec<Game> = self.updatable().cloned().collect();
        if signature(&now) != signature(&confirmed) {
            self.confirm_update_all("The list changed after this dialog opened. ");
            return;
        }
        let mut steps: Vec<Step> = Vec::new();
        for g in confirmed {
            let request = view::update_is_request(g.launcher);
            match steps.iter_mut().find(|s| !request && s.launcher == g.launcher) {
                Some(s) => s.games.push(g),
                None => steps.push(Step {
                    launcher: g.launcher.into(),
                    game_id: if request { g.id.clone() } else { String::new() },
                    games: vec![g],
                }),
            }
        }
        let calls: Vec<(String, String)> = steps.iter().map(|s| (s.launcher.clone(), s.game_id.clone())).collect();
        let (tx, action, wake) = (self.all_tx.clone(), self.backend.action.clone(), self.wake.clone());
        let started = spawn(move || {
            let send = |m| {
                let _ = tx.send(m);
                wake();
            };
            for (i, (launcher, game_id)) in calls.iter().enumerate() {
                send(AllMsg::Working(i));
                send(AllMsg::Did(i, act(&action, launcher, game_id, true)));
                std::thread::sleep(STEP_PAUSE);
            }
            send(AllMsg::Sent);
            std::thread::sleep(SETTLE);
            send(AllMsg::Finished);
        });
        if let Err(e) = started {
            self.say(format!("Nothing was sent: {e}"));
            return;
        }
        self.update_all = Some(UpdateAll {
            steps,
            working: 0,
            requested: 0,
            opened: Vec::new(),
            failed: 0,
            first_failure: String::new(),
        });
    }

    pub(super) fn poll_update_all(&mut self) {
        while let Ok(msg) = self.all_rx.try_recv() {
            let Some(mut run) = self.update_all.take() else { return };
            match msg {
                AllMsg::Working(i) => run.working = i,
                AllMsg::Did(i, result) => self.step_done(&mut run, i, result),
                AllMsg::Sent => {
                    let text = run.summary();
                    self.say_for(text, RESULT_FOR);
                }
                AllMsg::Finished => {
                    self.refresh(false);
                    continue;
                }
            }
            self.update_all = Some(run);
        }
    }

    fn step_done(&mut self, run: &mut UpdateAll, i: usize, result: Result<(), String>) {
        let step = &run.steps[i];
        let label = self.label(&step.launcher);
        let single = !step.game_id.is_empty();
        for g in &step.games {
            let text = match &result {
                Ok(()) if single => view::update_sent_text(g, &label),
                Ok(()) => format!("Opened {label}. Update \"{}\" there.", g.name),
                Err(e) if single => format!("Update failed: {e}"),
                Err(e) => format!("Could not open {label}: {e}"),
            };
            // Only failures one by one; the summary at the end speaks for the rest.
            if result.is_err() {
                self.say(text.clone());
            }
            let msg = RowMsg {
                text,
                is_error: result.is_err(),
                until: Instant::now() + RESULT_FOR,
            };
            self.row_msgs.insert(view::game_key(g), msg);
        }
        match result {
            Ok(()) if single => run.requested += 1,
            Ok(()) => run.opened.push(label),
            Err(e) => {
                run.failed += step.games.len();
                if run.first_failure.is_empty() {
                    run.first_failure = format!("{}: {e}", if single { &step.games[0].name } else { &label });
                }
            }
        }
    }
}

impl UpdateAll {
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.requested > 0 {
            parts.push(format!("Requests sent for {}", plural(self.requested, "game")));
        }
        if !self.opened.is_empty() {
            parts.push(format!("opened {}: start those updates there", self.opened.join(", ")));
        }
        // The first reason too: the failed row may be collapsed or filtered out.
        if self.failed > 0 {
            let more = if self.failed > 1 {
                "; the other reasons are on their rows"
            } else {
                ""
            };
            parts.push(format!("{} failed ({}{more})", self.failed, self.first_failure));
        }
        format!(
            "{}. Statuses below come from the launchers. (Shown for 2 minutes.)",
            capitalized(&parts.join("; "))
        )
    }
}
