//! The sidebar, the Overview, hidden launchers, layouts, recent changes and the
//! choice of games in Update all.

use super::ui_tests::*;
use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use launchpilot_core::logic::ChangeKind;

type Ui = Harness<'static, App>;

fn on_overview(backend: Backend) -> Ui {
    let mut h = harness_with(backend);
    h.state_mut().view = View::Overview;
    h.run();
    h
}

/// Steam and Epic with games in every state; writes down what is read.
fn two_launchers(reads: Arc<Mutex<Vec<String>>>) -> Backend {
    use UpdateStatus::*;
    Backend {
        ids: Arc::new(|| vec!["steam".into(), "epic".into()]),
        fetch: Arc::new(move |id: &str| {
            reads.lock().unwrap().push(id.into());
            let id = ["steam", "epic"].into_iter().find(|x| *x == id)?;
            let game = |n: &str, status, bytes| Game {
                launcher: id,
                id: n.into(),
                name: format!("{id} {n}"),
                status,
                update_bytes_total: bytes,
                ..Default::default()
            };
            let games = if id == "steam" {
                vec![
                    game("a", UpdateAvailable, Some(2048)),
                    game("b", UpdateAvailable, None),
                    game("c", UpToDate, None),
                    game("d", Unknown, None),
                ]
            } else {
                vec![game("e", UpToDate, None)]
            };
            Some(ProviderResult {
                id,
                name: id,
                games,
                running: if id == "steam" { Some(true) } else { None },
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

#[test]
fn every_start_opens_on_the_overview_and_its_numbers_lead_to_the_games() {
    let app = App::new(Backend::offline(), Prefs::default(), fake_shell(), Arc::new(|| {}));
    assert_eq!(app.view, View::Overview);
    let mut h = on_overview(two_launchers(Arc::default()));
    h.get_by_label("2 games need updating");
    h.get_by_label("5 games read from 2 launchers");
    h.get_by_label("Update available, 2 games, 2 KB to download (known for 1 of 2)");
    h.get_by_label("Unknown, 1 game, LaunchPilot won't guess");
    // Only what needs attention is listed.
    h.get_by_label("steam a, Update available, Steam");
    assert!(h.query_by_label("steam c, Up to date, Steam").is_none());
    assert!(h.query_by_label("Launch epic e").is_none());
    h.state_mut().query = "steam a".into(); // the numbers were not narrowed by it
    click(&mut h, "Up to date, 2 games");
    assert_eq!((&h.state().view, h.state().filter), (&View::All, StatusFilter::UpToDate));
    assert_eq!(h.state().query, "");
    assert_eq!(last_said(&h), "All games: 2 games listed.");
    assert!(h.get_by_label("Show Up to date, 2 games").is_focused());
    h.get_by_label("Launch epic e");
    assert!(h.query_by_label("steam a, Update available, Steam").is_none());
}

#[test]
fn a_launcher_has_a_view_of_its_own_with_all_its_games() {
    let mut h = on_overview(two_launchers(Arc::default()));
    h.state_mut().filter = StatusFilter::Unknown; // picked for another list
    click(&mut h, "Show all 4 games in Steam");
    assert_eq!(h.state().view, View::Launcher("steam".into()));
    assert_eq!(last_said(&h), "Steam: 4 games listed.");
    // Running is said, unknown is not.
    let nav = h.get_by_label("Steam, 4 games, 2 updates, running");
    assert!(nav.is_focused());
    assert_eq!(nav.accesskit_node().is_selected(), Some(true));
    h.get_by_label("Epic Games, 1 game");
    h.get_by_label("Launch steam c");
    assert!(h.query_by_label("Launch epic e").is_none());
    h.get_by_label("Update all, 2 games in Steam");
    // The lane is the whole page: its header does not fold, so it is no stop.
    assert_eq!(h.state().stops.order.len(), 5, "four games and the up to date part");
    h.key_press(Key::ArrowDown);
    h.run();
    assert!(h.get_by_label("Epic Games, 1 game").is_focused(), "the arrows walk the sidebar");
}

#[test]
fn a_search_on_the_overview_looks_in_all_games() {
    let mut h = on_overview(two_launchers(Arc::default()));
    h.get_by_label("Search games").focus();
    h.run();
    h.get_by_label("Search games").type_text("epic");
    h.run();
    assert_eq!(h.state().view, View::All);
    assert!(all_said(&h).contains("Searching in All games."));
    h.get_by_label("Launch epic e");
    h.get_by_label("Show All, 1 game");
    assert!(h.get_by_label("Search games").is_focused());
}

#[test]
fn a_hidden_launcher_is_not_read_or_counted_until_it_is_shown_again() {
    let reads: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut h = harness_with(two_launchers(reads.clone()));
    h.state_mut().view = View::Launcher("steam".into());
    click(&mut h, "Settings");
    press(&mut h, "Hide Steam");
    assert!(all_said(&h).contains("Steam is hidden and no longer checked."));
    assert!(h.get_by_label("Show Steam again").is_focused());
    press(&mut h, "Close");
    assert_eq!(h.state().view, View::Overview, "its view is gone");
    h.get_by_label("No updates pending");
    h.get_by_label_contains("hidden by you: Steam");
    reads.lock().unwrap().clear();
    refresh_and_wait(&mut h);
    assert_eq!(*reads.lock().unwrap(), ["epic"]);
    assert!(!h.state().prefs.last_seen.as_ref().unwrap().games.contains_key("steam:a"));
    click(&mut h, "All games, 1 game");
    press(&mut h, "Show Steam again");
    assert!(all_said(&h).contains("Steam is shown again. Checking it now."));
    until(&mut h, "Steam", |a| matches!(a.lanes.get("steam"), Some(Lane::Ok { .. })));
    assert_eq!(*reads.lock().unwrap(), ["epic", "steam"], "only the one that came back");
    h.get_by_label("Launch steam a");
    assert!(h.get_by_label("All games, 5 games").is_focused(), "no Show button is left");
}

#[test]
fn an_answer_for_a_launcher_hidden_meanwhile_is_dropped() {
    let gate = Arc::new(Mutex::new(()));
    let (wait, base) = (gate.clone(), two_launchers(Arc::default()));
    let fetch = base.fetch.clone();
    let slow = Backend {
        fetch: Arc::new(move |id| {
            if id == "steam" {
                drop(wait.lock());
            }
            fetch(id)
        }),
        ..base
    };
    let mut h = harness_with(slow);
    let held = gate.lock().unwrap();
    h.state_mut().refresh(false);
    h.state_mut().set_hidden("steam", true);
    drop(held);
    until(&mut h, "the refresh", |a| !a.refresher.busy());
    assert!(!h.state().lanes.contains_key("steam") && !h.state().shown.contains_key("steam"));
}

#[test]
fn changes_between_two_checks_are_kept_and_can_be_cleared() {
    use UpdateStatus::*;
    let games: Games = Arc::new(Mutex::new(vec![("A", UpToDate), ("B", UpdateAvailable)]));
    let mut h = harness_with(changing(games.clone()));
    assert!(h.state().prefs.history.is_empty(), "the first check has nothing to compare with");
    *games.lock().unwrap() = vec![("A", UpdateAvailable), ("B", UpToDate), ("C", UpToDate)];
    refresh_and_wait(&mut h);
    let kinds: Vec<_> = h.state().prefs.history.iter().map(|e| (e.kind, e.name.as_str())).collect();
    assert_eq!(
        kinds,
        [
            (ChangeKind::NewUpdates, "A"),
            (ChangeKind::Finished, "B"),
            (ChangeKind::NewGames, "C")
        ]
    );
    click(&mut h, "Recent changes");
    h.get_by_label("• New update: A");
    h.get_by_label("• Update finished: B");
    press(&mut h, "Clear");
    h.get_by_label("Nothing recorded.");
    assert!(h.state().prefs.history.is_empty() && h.get_by_label("Close").is_focused());
    h.key_press(Key::Enter);
    h.run();
    assert!(h.get_by_label("Recent changes").is_focused());
}

#[test]
fn update_all_sends_only_the_ticked_games() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut h = harness_with(updates(calls.clone(), false));
    click(&mut h, "Update all, 6 games");
    let seq = h.state().dialog_seq;
    for (game, size) in [("ea 1", "Download size unknown"), ("ea 2", "Download size unknown")] {
        click(&mut h, &format!("{game}, EA app, {size}"));
    }
    h.get_by_label("Send 2 requests and open 1 launcher for 4 of 6 games?");
    assert!(h.state().dialog_seq > seq, "the drives of the old choice are no answer any more");
    until(&mut h, "the pause after the last tick", |a| a.choice_at.is_none());
    assert!(last_said(&h).starts_with("4 of 6 games selected. Known download size: 2 KB"));
    for game in ["gog 1", "gog 2"] {
        press(&mut h, &format!("{game}, GOG Galaxy, Download size unknown"));
    }
    for game in ["steam 1", "steam 2"] {
        press(&mut h, &format!("{game}, Steam, 1 KB to download"));
    }
    h.get_by_label("No game selected.");
    assert!(h.get_by_label("Send requests").accesskit_node().is_disabled());
    press(&mut h, "steam 2, Steam, 1 KB to download");
    press(&mut h, "Send requests");
    until(&mut h, "Update all", |a| a.update_all.is_none() && !a.refresher.busy());
    assert_eq!(*calls.lock().unwrap(), ["steam:2:true"]);
}

#[test]
fn update_all_stays_in_the_launcher_it_was_opened_from() {
    let mut h = harness_with(updates(Arc::default(), false));
    h.state_mut().view = View::Launcher("gog".into());
    h.run();
    click(&mut h, "Update all, 2 games in GOG Galaxy");
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Update all in GOG Galaxy?");
    h.get_by_label("Open 1 launcher for 2 of 2 games?");
}

#[test]
fn update_all_skips_a_launcher_that_was_hidden_after_it_started() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let base = updates(calls.clone(), false);
    let (gate, action) = (Arc::new(Mutex::new(())), base.action.clone());
    let wait = gate.clone();
    let slow = Backend {
        action: Arc::new(move |l, g, u| {
            drop(wait.lock());
            action(l, g, u)
        }),
        ..base
    };
    let mut h = harness_with(slow);
    let held = gate.lock().unwrap();
    click(&mut h, "Update all, 6 games");
    press(&mut h, "Send and open"); // EA first, by name
    h.state_mut().set_hidden("steam", true);
    drop(held);
    until(&mut h, "Update all", |a| a.update_all.is_none() && !a.refresher.busy());
    assert_eq!(*calls.lock().unwrap(), ["ea::true", "gog::true"]);
    assert!(
        all_said(&h).contains("2 games skipped (launcher hidden meanwhile)"),
        "{}",
        all_said(&h)
    );
}

#[test]
fn the_button_says_when_some_updates_cannot_be_started_from_here() {
    let base = updates(Arc::default(), false);
    let fetch = base.fetch.clone();
    let backend = Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            r.can_update = id != "ea";
            Some(r)
        }),
        ..base
    };
    let h = harness_with(backend);
    h.get_by_label("Update all, 4 of 6 games; the others can only be started in their launcher");
}

#[test]
fn in_tiles_the_arrows_follow_the_grid() {
    let mut h = harness_with(thousand());
    click(&mut h, "Layout: Tiles");
    assert_eq!(h.state().prefs.density, Density::Tiles);
    let name = |i: u32| format!("Game {i:04}, Update available, Steam");
    let place = |h: &Ui, i: u32| h.get_by_label(&name(i)).rect().min;
    // As many next to each other as fit.
    let columns = (1..20).take_while(|i| place(&h, *i).y == place(&h, 0).y).count() as u32 + 1;
    assert!(columns >= 2, "{columns}");
    assert_eq!(place(&h, columns).x, place(&h, 0).x);
    h.get_by_label(&name(0)).focus();
    h.run();
    for (key, i) in [
        (Key::ArrowRight, 1),
        (Key::ArrowDown, 1 + columns),
        (Key::ArrowLeft, columns),
        (Key::ArrowUp, 0),
    ] {
        h.key_press(key);
        h.run();
        assert!(h.get_by_label(&name(i)).is_focused(), "{key:?} to {i}");
    }
    // Tiles out of view are not laid out, and are in the same places as drawn ones.
    assert!(h.query_by_label("Launch Game 0900").is_none());
    let far = place(&h, 900);
    h.state_mut().drawn_rows.clear();
    h.run_steps(1);
    assert!((place(&h, 900).y - far.y).abs() < 60.0, "{far:?} {:?}", place(&h, 900));
    click(&mut h, "Layout: Compact rows");
    assert_eq!(place(&h, 1).x, place(&h, 0).x);
}

#[test]
fn a_narrow_window_keeps_every_view_reachable_by_name() {
    let mut h = harness_with(two_launchers(Arc::default()));
    h.set_size(egui::vec2(420.0, 600.0));
    h.run_steps(8);
    click(&mut h, "Epic Games, 1 game");
    assert_eq!(h.state().view, View::Launcher("epic".into()));
    let launch = h.get_by_label("Launch epic e").rect();
    assert!(launch.right() <= 420.0, "{launch:?}");
}
