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
    settle(&mut h);
    h
}

/// The Overview's game changes while its pictures are looked for on a thread.
fn settle(h: &mut Ui) {
    until(h, "the pictures", |a| a.covers.idle());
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
                last_played: Some(1_700_000_000 + u64::from(n.as_bytes()[0])),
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
fn every_start_opens_on_the_overview_with_the_next_update_and_what_was_played() {
    let app = App::new(Backend::offline(), Prefs::default(), fake_shell(), Arc::new(|| {}));
    assert_eq!(app.view, View::Overview);
    let mut h = on_overview(two_launchers(Arc::default()));
    // b was played after a, so it is the one on the picture.
    let title = h.get_by_label("steam b");
    assert_eq!(title.accesskit_node().role(), egui::accesskit::Role::Heading);
    h.get_by_label("Update steam b: asks Steam to verify it");
    h.get_by_label("Launch steam b");
    // The other one is a card, and only games that are up to date follow.
    h.get_by_label("steam a, Update available, Steam");
    // Only the card's own download: b, on the picture, is not counted here.
    h.get_by_label("1 more");
    h.get_by_label("2 KB to download");
    h.get_by_role_and_label(egui::accesskit::Role::Heading, "Up to date, played lately");
    h.get_by_label("epic e, Up to date, Epic Games");
    assert!(h.query_by_label("steam d, Unknown, Steam").is_none());
    h.get_by_label("2 up to date · 1 unknown");
    h.get_by_label("Overview, 2 updates");
    click(&mut h, "Show all 5 games");
    assert_eq!((&h.state().view, h.state().filter), (&View::All, StatusFilter::All));
    assert_eq!(last_said(&h), "All games: 5 games listed.");
    assert!(h.get_by_label("All games, 5 games").is_focused());
    h.get_by_label("steam d, Unknown, Steam");
}

#[test]
fn ignoring_on_the_overview_goes_on_with_the_next_update_and_ends_with_the_last_game() {
    let mut h = on_overview(two_launchers(Arc::default()));
    press(&mut h, "Ignore this update of steam b");
    assert!(h.get_by_label("Ignore this update of steam a").is_focused());
    press(&mut h, "Ignore this update of steam a");
    // Nothing waits: the game played last, and only what is known is claimed.
    h.get_by_label("No updates pending");
    h.get_by_label_contains("3 games on 2 launchers · 1 with unknown status · Checked ");
    h.get_by_label("Launch epic e");
    h.get_by_role_and_label(egui::accesskit::Role::Heading, "Jump back in");
    h.get_by_label("2 games ignored by you.");
    assert!(h.query_by_label_contains("Update steam").is_none());
}

#[test]
fn a_tool_is_never_the_featured_game_but_its_update_is_still_shown() {
    let base = two_launchers(Arc::default());
    let fetch = base.fetch.clone();
    let mut h = on_overview(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            // b was played after a, and is the update that would be featured.
            r.games.iter_mut().for_each(|g| g.not_a_game = g.name == "steam b");
            Some(r)
        }),
        ..base
    });
    h.get_by_label("Ignore this update of steam a");
    press(&mut h, "Ignore this update of steam a");
    // Only the tool waits: the last played game is featured, the update is counted.
    h.get_by_label("Launch epic e");
    h.get_by_label("1 update available");
    h.get_by_label("steam b, Update available, Steam");
    assert!(h.query_by_label("Launch steam b").is_none());
    // Nothing on the picture waits, so this is not "also" or "more".
    h.get_by_role_and_label(egui::accesskit::Role::Heading, "Waiting");
    h.get_by_label("1 update");
    assert!(h.query_by_label("Also waiting").is_none() && h.query_by_label("1 more").is_none());
}

#[test]
fn updating_tools_are_named_like_every_other_running_update() {
    let base = two_launchers(Arc::default());
    let fetch = base.fetch.clone();
    let h = on_overview(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            for g in r.games.iter_mut().filter(|g| g.status == UpdateStatus::UpdateAvailable) {
                (g.status, g.not_a_game) = (UpdateStatus::Updating, true);
            }
            Some(r)
        }),
        ..base
    });
    h.get_by_label("Updating now");
    h.get_by_label("2 updates · 2 updating now");
}

#[test]
fn whats_new_opens_the_news_page_and_shows_a_cached_post_only_with_its_date() {
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let (log, base) = (opened.clone(), two_launchers(Arc::default()));
    let fetch = base.fetch.clone();
    let mut h = on_overview(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            r.games[0].cached_news = Some(("Patch 7".into(), 1_795_929_385));
            Some(r)
        }),
        open_news: Arc::new(move |id| {
            log.lock().unwrap().push(id.into());
            Ok(())
        }),
        ..base
    });
    press(&mut h, "steam a, Update available, Steam");
    let date = view::format_date(1_795_929_385).unwrap();
    h.get_by_label(&format!("Newest update post in Steam's cache, from {date}: Patch 7"));
    press(&mut h, "What's new in steam a, opens the browser");
    for _ in 0..200 {
        if !opened.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(*opened.lock().unwrap(), ["a"]);
    h.run();
    press(&mut h, "Close");
    // Only Steam games have the link.
    click(&mut h, "Show all 5 games");
    press(&mut h, "epic e, Up to date, Epic Games");
    h.get_by_label("Close");
    assert!(h.query_by_label_contains("What's new").is_none());
}

#[test]
fn an_uninstalled_launcher_leaves_the_stored_check() {
    let base = two_launchers(Arc::default());
    let (fetch, installed) = (base.fetch.clone(), Arc::new(Mutex::new(true)));
    let there = installed.clone();
    let mut h = on_overview(Backend {
        fetch: Arc::new(move |id| fetch(id).filter(|_| id != "epic" || *there.lock().unwrap())),
        ..base
    });
    let stored = |h: &Ui| {
        let seen = h.state().prefs.last_seen.clone().unwrap();
        (seen.ok.contains(&"epic".to_string()), seen.games.contains_key("epic:e"))
    };
    assert_eq!(stored(&h), (true, true));
    *installed.lock().unwrap() = false;
    refresh_and_wait(&mut h);
    assert_eq!(stored(&h), (false, false));
    *installed.lock().unwrap() = true;
    refresh_and_wait(&mut h);
    assert!(h.state().prefs.history.is_empty(), "back again: nothing to compare with");
}

#[test]
fn everything_up_to_date_is_said_only_when_every_game_was_read_and_is() {
    let games: Games = Arc::new(Mutex::new(vec![("A", UpdateStatus::UpToDate)]));
    let mut h = on_overview(changing(games.clone()));
    h.get_by_label("Everything is up to date");
    *games.lock().unwrap() = vec![("A", UpdateStatus::UpToDate), ("B", UpdateStatus::Unknown)];
    refresh_and_wait(&mut h);
    assert!(h.query_by_label("Everything is up to date").is_none());
    h.get_by_label("No updates pending");
    let failed = Backend {
        fetch: Arc::new(|_| None),
        ..changing(games)
    };
    on_overview(failed).get_by_label("No launcher found");
}

/// Each launcher whose games are not known for sure is named instead.
#[test]
fn a_launcher_without_a_sure_answer_takes_everything_is_up_to_date_away() {
    for (what, note) in [
        ("loading", "still checking Epic Games"),
        ("empty", "no games listed by Epic Games"),
        ("notice", "see the note below on Epic Games"),
    ] {
        let base = two_launchers(Arc::default());
        let fetch = base.fetch.clone();
        let mut h = on_overview(Backend {
            fetch: Arc::new(move |id| {
                let mut r = fetch(id)?;
                r.games.iter_mut().for_each(|g| g.status = UpdateStatus::UpToDate);
                if id == "epic" && what == "empty" {
                    r.games.clear();
                } else if id == "epic" && what == "notice" {
                    r.notice = Some("Its list may be old".into());
                }
                Some(r)
            }),
            ..base
        });
        if what == "loading" {
            h.get_by_label("Everything is up to date");
            h.state_mut().lanes.insert("epic".into(), Lane::Loading);
            h.run();
        }
        h.get_by_label("No updates pending");
        h.get_by_label_contains(note);
        assert!(h.query_by_label("Everything is up to date").is_none());
    }
}

/// The picture decides who goes first among the waiting games, not who waits.
#[test]
fn a_waiting_game_with_a_picture_goes_first_and_gives_the_accent() {
    let art: covers::ReadArt = Arc::new(|_, game, art| {
        let wanted = game == "a" && art == launchpilot_core::art::Art::Hero;
        wanted.then(|| covers::test_picture(400, 130, [200, 60, 30], image::ImageFormat::Jpeg))
    });
    let mut h = on_overview(Backend {
        art,
        ..two_launchers(Arc::default())
    });
    until(&mut h, "the picture", |a| a.covers.idle() && a.hero.as_deref() == Some("steam:a"));
    assert_eq!(h.get_by_label("steam a").accesskit_node().role(), egui::accesskit::Role::Heading);
    h.get_by_label("Update steam a: asks Steam to verify it");
    assert!(theme::accent_for_tests(&h.ctx).r() > 200);
}

#[test]
fn a_launcher_has_a_view_of_its_own_with_all_its_games() {
    let mut h = on_overview(two_launchers(Arc::default()));
    h.state_mut().filter = StatusFilter::Unknown; // picked for another list
    click(&mut h, "Steam, 4 games, 2 updates, running");
    assert_eq!(h.state().view, View::Launcher("steam".into()));
    assert_eq!(last_said(&h), "Steam: 4 games listed.");
    // Running is said, unknown is not.
    let nav = h.get_by_label("Steam, 4 games, 2 updates, running");
    assert_eq!(nav.accesskit_node().is_selected(), Some(true));
    h.get_by_label("Epic Games, 1 game");
    h.get_by_label("steam c, Up to date, Steam");
    assert!(h.query_by_label("epic e, Up to date, Epic Games").is_none());
    h.get_by_label_contains("4 games · Steam is running · data from ");
    h.get_by_label("Update all, 2 games in Steam");
    assert_eq!(h.state().stops.order.len(), 4);
    h.get_by_label("Steam, 4 games, 2 updates, running").focus();
    h.run();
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
    h.get_by_label("epic e, Up to date, Epic Games");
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
    h.get_by_label("Everything is up to date");
    h.get_by_label("Hidden by you: Steam.");
    reads.lock().unwrap().clear();
    refresh_and_wait(&mut h);
    assert_eq!(*reads.lock().unwrap(), ["epic"]);
    assert!(!h.state().prefs.last_seen.as_ref().unwrap().games.contains_key("steam:a"));
    click(&mut h, "All games, 1 game");
    press(&mut h, "Show Steam again");
    assert!(all_said(&h).contains("Steam is shown again. Checking it now."));
    until(&mut h, "Steam", |a| matches!(a.lanes.get("steam"), Some(Lane::Ok { .. })));
    assert_eq!(*reads.lock().unwrap(), ["epic", "steam"], "only the one that came back");
    h.get_by_label("steam a, Update available, Steam");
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
    // Its answer adds lines, which would move a row away from under a click.
    until(&mut h, "the free space", |a| {
        matches!(a.dialog, Some(Dialog::UpdateAll { space: Some(_), .. }))
    });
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
    h.get_by_label("Update all, 2 games in GOG Galaxy").click();
    // Not run(): the dialog's scroll area can need more repaints than run() allows.
    h.run_steps(8);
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
fn among_covers_the_arrows_follow_the_grid() {
    let mut h = harness_with(thousand());
    h.state_mut().prefs.sort = SortMode::Name;
    h.run();
    let name = |i: u32| format!("Game {i:04}, Update available, Steam");
    let place = |h: &Ui, i: u32| h.get_by_label(&name(i)).rect().min;
    // As many next to each other as fit.
    let columns = (1..20).take_while(|i| place(&h, *i).y == place(&h, 0).y).count() as u32 + 1;
    assert!(columns >= 4, "{columns}");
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
    h.get_by_label(&name(900)).focus();
    h.run();
    assert!(h.state().list_rect.contains(h.get_by_label(&name(900)).rect().center()));
    click(&mut h, "Layout: List");
    assert_eq!(h.state().prefs.layout, GameLayout::List);
    assert_eq!(place(&h, 1).x, place(&h, 0).x);
}

#[test]
fn a_narrow_window_keeps_every_view_reachable_by_name() {
    let mut h = harness_with(two_launchers(Arc::default()));
    h.set_size(egui::vec2(420.0, 600.0));
    h.run_steps(8);
    click(&mut h, "Epic Games, 1 game");
    assert_eq!(h.state().view, View::Launcher("epic".into()));
    let game = h.get_by_label("epic e, Up to date, Epic Games").rect();
    assert!(game.right() <= 420.0, "{game:?}");
}

/// Every theme of Windows' high contrast is read without pictures and tints.
#[test]
fn high_contrast_asks_for_no_pictures() {
    let asked: Arc<Mutex<usize>> = Arc::default();
    let count = asked.clone();
    let mut h = harness_with(Backend {
        art: Arc::new(move |_, _, _| {
            *count.lock().unwrap() += 1;
            None
        }),
        ..two_launchers(Arc::default())
    });
    until(&mut h, "the first look for pictures", |_| *asked.lock().unwrap() > 0);
    until(&mut h, "all of them", |a| a.covers.idle());
    *h.state().contrast.lock().unwrap() = Some(contrast::Palette {
        window: egui::Color32::BLACK,
        window_text: egui::Color32::WHITE,
        highlight: egui::Color32::YELLOW,
        highlight_text: egui::Color32::BLACK,
        gray_text: egui::Color32::GREEN,
        hot_light: egui::Color32::YELLOW,
    });
    h.run();
    let before = *asked.lock().unwrap();
    // Cards and the banner of a game's window use other pictures than the grid.
    h.state_mut().view = View::Overview;
    h.run();
    h.state_mut().view = View::All;
    h.run();
    click(&mut h, "steam a, Update available, Steam");
    h.run();
    assert_eq!(*asked.lock().unwrap(), before);
}

#[test]
fn animations_follow_the_windows_setting_while_running() {
    let mut h = harness_with(two_launchers(Arc::default()));
    for on in [false, true] {
        h.state().animations.store(on, std::sync::atomic::Ordering::Relaxed);
        h.run();
        assert_eq!(h.state().look, Some((None, on)));
    }
}

/// Every line of text in the last frame.
pub(super) fn painted(h: &Ui) -> Vec<(egui::Rect, Arc<egui::Galley>)> {
    fn walk(s: &egui::Shape, out: &mut Vec<(egui::Rect, Arc<egui::Galley>)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push((t.visual_bounding_rect(), t.galley.clone())),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

#[test]
fn a_long_launcher_name_is_never_cut_in_the_sidebar() {
    const LONG: [(&str, &str); 2] = [("rockstar", "Rockstar Games Launcher"), ("wargaming", "Wargaming Game Center")];
    let mut h = harness_with(Backend {
        ids: Arc::new(|| LONG.map(|l| l.0.to_string()).to_vec()),
        fetch: Arc::new(|id: &str| {
            let id = LONG.iter().find(|l| l.0 == id)?.0;
            // A badge of three digits takes the most room.
            let games = (0..150).map(|i| Game {
                launcher: id,
                id: i.to_string(),
                name: format!("Game {i}"),
                status: UpdateStatus::UpdateAvailable,
                ..Default::default()
            });
            Some(ProviderResult {
                id,
                name: id,
                games: games.collect(),
                running: None,
                can_launch: true,
                can_update: true,
                error: None,
                notice: None,
            })
        }),
        ..Backend::offline()
    });
    h.set_size(egui::vec2(1100.0, 720.0));
    for (id, name) in LONG {
        // Chosen, it is bold.
        for view in [View::All, View::Launcher(id.into())] {
            h.state_mut().view = view;
            h.run();
            let entry = h.get_by_label(&format!("{name}, 150 games, 150 updates")).rect();
            let texts = painted(&h);
            let inside = |r: &egui::Rect| entry.contains(r.center());
            let (at, text) = texts.iter().find(|(r, g)| inside(r) && g.text() == name).unwrap();
            assert!(!text.elided && entry.contains_rect(*at), "{name}: {at:?} in {entry:?}");
            let (badge, _) = texts.iter().find(|(r, g)| inside(r) && g.text() == "150").unwrap();
            assert!(at.right() < badge.left(), "{name}: {at:?} under {badge:?}");
        }
    }
}

/// Same numbers as the web app: launcher calls done, gone once all are sent.
#[test]
fn the_taskbar_button_counts_the_requests_of_update_all() {
    let base = updates(Arc::default(), false);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (wait, action) = (Mutex::new(wait), base.action.clone());
    let mut h = harness_with(Backend {
        action: Arc::new(move |l, g, u| {
            wait.lock().unwrap().recv().unwrap();
            action(l, g, u)
        }),
        ..base
    });
    assert_eq!(h.state().taskbar_progress(), None);
    click(&mut h, "Update all, 6 games");
    assert_eq!(h.state().taskbar_progress(), None, "nothing is sent yet");
    press(&mut h, "Send and open");
    // EA, GOG and two Steam games.
    for done in 0..4 {
        until(&mut h, "the next step", |a| a.taskbar_progress() == Some((done, 4)));
        go.send(()).unwrap();
    }
    until(&mut h, "the end", |a| a.taskbar_progress().is_none());
}

#[test]
fn nothing_lies_on_a_cover_and_only_mixed_views_name_the_launcher() {
    let mut h = harness_with(two_launchers(Arc::default()));
    // The letter that stands for Steam's icon; the art without a picture has a big one.
    let marks = |h: &Ui| {
        let tile = h.get_by_label("steam c, Up to date, Steam").rect();
        let small = |(r, g): &&(egui::Rect, Arc<egui::Galley>)| tile.contains(r.center()) && g.text() == "S" && r.height() < 20.0;
        let found: Vec<f32> = painted(h).iter().filter(small).map(|(r, _)| tile.bottom() - r.top()).collect();
        found
    };
    let mixed = marks(&h);
    assert!(mixed.len() == 1 && mixed[0] < 25.0, "in the strip under the cover: {mixed:?}");
    h.state_mut().view = View::Launcher("steam".into());
    h.run();
    assert!(marks(&h).is_empty());
    // It leaves the word its room.
    let tile = h.get_by_label("steam c, Up to date, Steam").rect();
    assert!(painted(&h).iter().all(|(r, g)| !tile.contains(r.center()) || !g.elided));
}

#[test]
fn a_low_window_still_shows_the_buttons_and_the_games_below_the_picture() {
    let mut h = on_overview(two_launchers(Arc::default()));
    // The harness has a margin of 8 around the app.
    h.set_size(egui::vec2(816.0, 516.0));
    h.run_steps(8);
    let tile = h.get_by_label("epic e, Up to date, Epic Games").rect();
    assert!(tile.top() + 25.0 < h.state().list_rect.bottom(), "{tile:?}");
    h.get_by_label("Update steam b: asks Steam to verify it");
    // Text of 200 % in 800 x 600.
    h.state_mut().prefs.text_pct = 200;
    h.set_size(egui::vec2(832.0, 632.0));
    h.run_steps(8);
    let page = h.state().list_rect;
    assert!(page.height() < 300.0, "{page:?}");
    for button in [
        "Update steam b: asks Steam to verify it",
        "Launch steam b",
        "Ignore this update of steam b",
    ] {
        let b = h.get_by_label(button).rect();
        assert!(page.contains_rect(b), "{b:?} in {page:?}");
    }
}

#[test]
fn the_day_of_a_scheduled_update_is_never_cut_on_its_card() {
    let mut h = on_overview(shots::library());
    for size in [[1100.0, 720.0], [800.0, 720.0]] {
        h.set_size(size.into());
        h.run_steps(8);
        let card = h.get_by_label("ELDEN RING, Update available, Steam").rect();
        let texts = painted(&h);
        let on_card: Vec<_> = texts.iter().filter(|(r, _)| card.contains(r.center())).collect();
        assert!(on_card.iter().any(|(_, g)| g.text() == "Update"));
        for (_, g) in on_card {
            assert!(!g.elided, "{} at {size:?}", g.text());
        }
    }
}

#[test]
fn a_contrast_theme_shows_a_list_instead_of_empty_covers() {
    let mut h = harness_with(two_launchers(Arc::default()));
    let tile = h.get_by_label("steam c, Up to date, Steam").rect();
    *h.state().contrast.lock().unwrap() = Some(contrast::TEST_PALETTE);
    h.run();
    assert_eq!(h.get_by_label("steam c, Up to date, Steam").rect().height(), theme::ROW);
    assert!(h.query_by_label("Layout: Covers").is_none(), "there is nothing to choose");
    assert_eq!(h.state().prefs.layout, GameLayout::Covers, "the choice is kept");
    click(&mut h, "Settings");
    h.get_by_label("Text size: 100 %");
    assert!(h.query_by_label_contains("Show games as").is_none());
    click(&mut h, "Close");
    h.state_mut().view = View::Overview;
    h.run();
    assert!(h.get_by_label("epic e, Up to date, Epic Games").rect().height() < tile.height() * 0.7);
}

#[test]
fn the_page_of_a_failed_launcher_offers_to_check_again_and_to_open_it() {
    let reads = Arc::new(Mutex::new(0));
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let (count, sent) = (reads.clone(), calls.clone());
    let mut h = harness_with(Backend {
        ids: Arc::new(|| vec!["gog".into()]),
        fetch: Arc::new(move |_| {
            *count.lock().unwrap() += 1;
            Some(ProviderResult {
                id: "gog",
                name: "gog",
                games: vec![],
                running: None,
                can_launch: true,
                can_update: true,
                error: Some("locked".into()),
                notice: None,
            })
        }),
        action: Arc::new(move |l, g, u| {
            sent.lock().unwrap().push(format!("{l}:{g}:{u}"));
            Ok(())
        }),
        ..Backend::offline()
    });
    h.state_mut().view = View::Launcher("gog".into());
    h.run();
    click(&mut h, "Open GOG Galaxy");
    until(&mut h, "the answer", |a| a.busy_actions.is_empty());
    assert_eq!(*calls.lock().unwrap(), ["gog::true"]);
    let before = *reads.lock().unwrap();
    click(&mut h, "Check GOG Galaxy again");
    until(&mut h, "the check", |a| !a.refresher.busy());
    assert_eq!(*reads.lock().unwrap(), before + 1);
}

#[test]
fn the_list_shows_what_it_is_sorted_by() {
    let mut h = harness_with(shots::library());
    h.state_mut().prefs.layout = GameLayout::List;
    h.set_size(egui::vec2(1100.0, 720.0));
    h.state_mut().prefs.sort = SortMode::PlayTime;
    h.run_steps(8);
    let row = h.get_by_label("ELDEN RING, Update available, Steam").rect();
    let texts = painted(&h);
    assert!(texts.iter().any(|(_, g)| g.text() == "Play time"));
    let time = list::short_time(12_240);
    assert!(
        texts.iter().any(|(r, g)| row.contains(r.center()) && g.text() == time && !g.elided),
        "{time}"
    );
    h.state_mut().prefs.sort = SortMode::LastUpdated;
    h.run();
    assert!(painted(&h).iter().any(|(_, g)| g.text() == "Updated"));
}

#[test]
fn a_dialog_shows_only_messages_from_after_it_opened() {
    let mut h = harness_with(two_launchers(Arc::default()));
    h.state_mut().say("from before");
    click(&mut h, "steam c, Up to date, Steam");
    let shown = |h: &Ui, words: &str| {
        let shapes = &h.output().shapes;
        shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == words && s.clip_rect.is_positive()))
    };
    assert!(!shown(&h, "from before"));
    h.state_mut().say("from now");
    h.run();
    assert!(shown(&h, "from now"));
}

#[test]
fn the_strip_under_a_waiting_cover_sends_the_update_and_opens_nothing() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut h = harness_with(updates(calls.clone(), false));
    let tile = h.get_by_label("steam 1, Update available, Steam").rect();
    let strip = h.get_by_label("Update steam 1: asks Steam to verify it").rect();
    assert_eq!(strip.bottom(), tile.bottom());
    assert!(strip.height() < 30.0);
    // A launcher that can only be opened has no Update to offer.
    h.get_by_label("ea 1, Update available, EA app");
    assert!(h.query_by_label_contains("Open launcher to update").is_none());
    click(&mut h, "Update steam 1: asks Steam to verify it");
    until(&mut h, "the answer", |a| a.busy_actions.is_empty());
    assert_eq!(*calls.lock().unwrap(), ["steam:1:true"]);
    assert!(h.state().dialog.is_none());
    click(&mut h, "steam 1, Update available, Steam");
    assert!(h.state().dialog.is_some(), "the cover opens the game");
}

/// The Update button of "steam a": the strip of a cover, in a row of the list, on a card.
const UPDATE_A: &str = "Update steam a: asks Steam to verify it";
const UPDATE_PLACES: [(View, GameLayout); 3] = [
    (View::All, GameLayout::Covers),
    (View::All, GameLayout::List),
    (View::Overview, GameLayout::Covers),
];

/// Writes down what is sent; the answer waits for the gate.
fn gated(calls: &Arc<Mutex<Vec<String>>>, gate: &Arc<Mutex<()>>, (view, layout): (View, GameLayout)) -> Ui {
    let (sent, wait) = (calls.clone(), gate.clone());
    let mut h = harness_with(Backend {
        action: Arc::new(move |l, g, u| {
            sent.lock().unwrap().push(format!("{l}:{g}:{u}"));
            drop(wait.lock());
            Ok(())
        }),
        ..two_launchers(Arc::default())
    });
    h.state_mut().view = view;
    h.state_mut().prefs.layout = layout;
    h.set_size(egui::vec2(1100.0, 720.0));
    h.run_steps(8);
    h
}

#[test]
fn a_double_click_on_an_update_button_sends_one_update_and_opens_nothing() {
    // The first answer comes before the second click, or only after it.
    for (n, slow) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let gate = Arc::new(Mutex::new(()));
        let mut h = gated(&calls, &gate, UPDATE_PLACES[n].clone());
        // The clock of the harness goes on by 250 ms a frame.
        h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 1000.0);
        let held = slow.then(|| gate.lock().unwrap());
        let at = h.get_by_label(UPDATE_A).rect().center();
        for second in [false, true] {
            for pressed in [true, false] {
                h.event(egui::Event::PointerMoved(at));
                h.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
                h.run_steps(1);
            }
            if !slow && !second {
                until(&mut h, "the answer", |a| a.busy_actions.is_empty());
            }
        }
        assert!(h.state().dialog.is_none(), "place {n}, slow: {slow}");
        drop(held);
        until(&mut h, "the answer", |a| a.busy_actions.is_empty());
        assert_eq!(*calls.lock().unwrap(), ["steam:a:true"], "place {n}, slow: {slow}");
    }
}

#[test]
fn an_update_button_keeps_the_focus_while_its_request_runs() {
    for (n, place) in UPDATE_PLACES.into_iter().enumerate() {
        let gate = Arc::new(Mutex::new(()));
        let mut h = gated(&Arc::default(), &gate, place);
        let held = gate.lock().unwrap();
        press(&mut h, UPDATE_A);
        h.run_steps(3);
        assert!(!h.state().busy_actions.is_empty(), "place {n}");
        let b = h.get_by_label(UPDATE_A);
        assert!(b.is_focused() && b.accesskit_node().is_disabled(), "place {n}");
        drop(held);
        until(&mut h, "the answer", |a| a.busy_actions.is_empty());
        assert!(h.get_by_label(UPDATE_A).is_focused(), "place {n}");
    }
}

#[test]
fn the_strip_says_update_only_where_it_is_that_button() {
    let words = |h: &Ui, game: &str| {
        let tile = h.get_by_label(game).rect();
        let strip = painted(h).into_iter().filter(|(r, _)| theme::tile_strip(tile).contains(r.center()));
        strip.map(|(_, g)| g.text().to_string()).collect::<Vec<_>>()
    };
    let steam = harness_with(two_launchers(Arc::default()));
    assert!(words(&steam, "steam b, Update available, Steam").contains(&"Update".into()));
    let ea = harness_with(updates(Arc::default(), false));
    let on = words(&ea, "ea 1, Update available, EA app");
    assert!(on.contains(&"Waiting".into()) && !on.contains(&"Update".into()), "{on:?}");
}

#[test]
fn notes_on_a_waiting_update_are_shortened_not_cut() {
    for scheduled in [None, Some(1_700_000_000)] {
        let base = shots::library();
        let fetch = base.fetch.clone();
        let mut h = on_overview(Backend {
            fetch: Arc::new(move |id| {
                let mut r = fetch(id)?;
                for g in r.games.iter_mut().filter(|g| g.name == "ELDEN RING") {
                    g.update_scheduled = scheduled;
                }
                Some(r)
            }),
            ..base
        });
        for (view, layout, width) in [
            (View::Overview, GameLayout::Covers, 800.0),
            (View::All, GameLayout::List, 1100.0),
            (View::All, GameLayout::List, 800.0),
        ] {
            h.state_mut().view = view;
            h.state_mut().prefs.layout = layout;
            h.set_size(egui::vec2(width, 720.0));
            h.run_steps(8);
            let place = h.get_by_label("ELDEN RING, Update available, Steam").rect();
            for (_, g) in painted(&h).iter().filter(|(r, _)| place.contains(r.center())) {
                assert!(!g.elided, "{scheduled:?} at {width}: {}", g.text());
            }
        }
    }
}

#[test]
fn a_cover_has_no_update_button_where_no_update_can_be_started() {
    let base = two_launchers(Arc::default());
    let fetch = base.fetch.clone();
    let h = harness_with(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            r.can_update = false;
            Some(r)
        }),
        ..base
    });
    h.get_by_label("steam a, Update available, Steam");
    assert!(h.query_by_label_contains("Update steam").is_none());
}

#[test]
fn a_right_click_offers_only_what_the_game_can_do() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let sent = calls.clone();
    let mut h = harness_with(Backend {
        action: Arc::new(move |l, g, u| {
            sent.lock().unwrap().push(format!("{l}:{g}:{u}"));
            Ok(())
        }),
        ..two_launchers(Arc::default())
    });
    h.set_size(egui::vec2(1100.0, 720.0));
    for layout in GameLayout::ALL {
        h.state_mut().prefs.layout = layout.0;
        h.run();
        h.get_by_label("steam c, Up to date, Steam").click_secondary();
        h.run();
        h.get_by_label("Launch steam c");
        assert!(h.query_by_label("Ignore this update of steam c").is_none());
        assert!(h.query_by_label_contains("Update steam c").is_none());
        assert!(h.state().dialog.is_none());
        click(&mut h, "Launch steam c");
        until(&mut h, "the answer", |a| a.busy_actions.is_empty());
        assert!(h.query_by_label("Launch steam c").is_none(), "it closes");
        assert_eq!(std::mem::take(&mut *calls.lock().unwrap()), ["steam:c:false"]);
    }
    h.get_by_label("steam a, Update available, Steam").click_secondary();
    h.run();
    click(&mut h, "Ignore this update of steam a");
    assert!(h.state().prefs.ignored.contains_key("steam:a"));
    h.get_by_label("steam a, Update available, Steam, ignored").click_secondary();
    h.run();
    assert!(h.query_by_label_contains("Update steam a").is_none());
    click(&mut h, "Restore steam a: stop ignoring its update");
    assert!(h.state().prefs.ignored.is_empty());
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_paused_update_works_in_the_strip_the_menu_and_the_window() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let (sent, base) = (calls.clone(), two_launchers(Arc::default()));
    let fetch = base.fetch.clone();
    let mut h = harness_with(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            r.games[0].status_reason = Some("Steam has paused this update".into());
            r.games[0].cached_news = Some(("Patch 7".into(), 1_795_929_385));
            Some(r)
        }),
        action: Arc::new(move |l, g, u| {
            sent.lock().unwrap().push(format!("{l}:{g}:{u}"));
            Ok(())
        }),
        ..base
    });
    h.set_size(egui::vec2(1100.0, 720.0));
    h.run();
    let update = "Update steam a: asks Steam to verify it";
    h.get_by_label(update).hover();
    h.run();
    h.get_by_label_contains("Note: Steam has paused this update");
    click(&mut h, update);
    until(&mut h, "the answer", |a| a.busy_actions.is_empty());
    h.get_by_label("steam a, Update available, Steam").click_secondary();
    h.run();
    h.get_by_label("Ignore this update of steam a");
    h.key_press(Key::Escape);
    h.run();
    press(&mut h, "steam a, Update available, Steam");
    h.get_by_label("Note: Steam has paused this update");
    h.get_by_label("2 KB to download");
    h.get_by_label_contains("Last played");
    h.get_by_label("What's new in steam a, opens the browser");
    assert_eq!(*calls.lock().unwrap(), ["steam:a:true"]);
}

#[test]
fn settings_are_chosen_from_segments() {
    let mut h = harness_with(two_launchers(Arc::default()));
    click(&mut h, "Settings");
    for name in ["Auto-refresh: 60 min", "Theme: Light", "Text size: 110 %", "Show games as: List"] {
        click(&mut h, name);
        assert_eq!(h.get_by_label(name).accesskit_node().role(), egui::accesskit::Role::RadioButton);
    }
    let p = &h.state().prefs;
    assert_eq!(
        (p.refresh_minutes, p.theme, p.text_pct, p.layout),
        (60, Theme::Light, 110, GameLayout::List)
    );
}

#[test]
fn the_overview_shows_how_far_the_first_check_is() {
    let gate = Arc::new(Mutex::new(()));
    let (wait, base) = (gate.clone(), two_launchers(Arc::default()));
    let fetch = base.fetch.clone();
    let held = gate.lock().unwrap();
    let backend = Backend {
        fetch: Arc::new(move |id| {
            if id == "steam" {
                drop(wait.lock());
            }
            fetch(id)
        }),
        ..base
    };
    let app = App::new(backend, Prefs::default(), fake_shell(), Arc::new(|| {}));
    let mut h = Harness::new_ui_state(
        |ui, app: &mut App| {
            app.tick();
            app.ui(ui);
        },
        app,
    );
    until(&mut h, "Epic", |a| a.refresher.settled == 1);
    let bar = h.get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Launchers checked");
    assert_eq!(bar.accesskit_node().numeric_value(), Some(50.0));
    h.get_by_label_contains("1 of 2 launchers answered");
    drop(held);
    until(&mut h, "the first check", |a| a.first_pass_done);
    assert!(h.query_by_label("Launchers checked").is_none());
}

#[test]
fn a_tall_window_shows_more_lines_of_covers_on_the_overview() {
    let base = two_launchers(Arc::default());
    let fetch = base.fetch.clone();
    let mut h = on_overview(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            if id == "epic" {
                r.games = (0..90)
                    .map(|i| Game {
                        id: i.to_string(),
                        name: format!("epic {i}"),
                        ..r.games[0].clone()
                    })
                    .collect();
            }
            Some(r)
        }),
        ..base
    });
    let mut lines = |height: f32| {
        h.set_size(egui::vec2(1100.0, height));
        h.run_steps(8);
        let tops: BTreeSet<i32> = h
            .get_all_by_label_contains(", Up to date, Epic Games")
            .map(|n| n.rect().top() as i32)
            .collect();
        tops.len()
    };
    assert_eq!(lines(720.0), 1);
    let tall = lines(1400.0);
    assert!((3..=5).contains(&tall), "{tall}");
}

#[test]
fn a_double_click_in_the_menu_of_a_game_acts_once_and_opens_nothing_under_it() {
    let places = [
        (View::Overview, GameLayout::Covers),
        (View::All, GameLayout::Covers),
        (View::All, GameLayout::List),
    ];
    let mut wrong = Vec::new();
    for (view, layout) in places {
        for entry in [UPDATE_A, "Launch steam a", "Ignore this update of steam a"] {
            let calls: Arc<Mutex<Vec<String>>> = Arc::default();
            let sent = calls.clone();
            let mut h = harness_with(Backend {
                action: Arc::new(move |l, g, u| {
                    sent.lock().unwrap().push(format!("{l}:{g}:{u}"));
                    Ok(())
                }),
                ..two_launchers(Arc::default())
            });
            h.set_size(egui::vec2(1100.0, 720.0));
            h.state_mut().view = view.clone();
            h.state_mut().prefs.layout = layout;
            h.run();
            settle(&mut h);
            // The clock of the harness goes on by 250 ms a frame.
            h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 1000.0);
            let rects = |h: &Ui| h.query_all_by_label(entry).map(|n| n.rect()).collect::<Vec<_>>();
            let before = rects(&h);
            h.get_by_label("steam a, Update available, Steam").click_secondary();
            h.run();
            // The game may have the same button outside of the menu.
            let at = rects(&h).into_iter().find(|r| !before.contains(r)).unwrap().center();
            for clicks in 1..=3 {
                for pressed in [true, false] {
                    h.event(egui::Event::PointerMoved(at));
                    h.event(egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                    h.run_steps(1);
                }
                until(&mut h, "the answer", |a| a.busy_actions.is_empty());
                let a = h.state();
                let done = calls.lock().unwrap().len() + a.prefs.ignored.len();
                if a.dialog.is_some() || a.view != view || done != 1 {
                    wrong.push(format!("{entry}, {view:?}, {layout:?}, {clicks} clicks: {done} done"));
                    break;
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Steam lists 10 and 20 (and what is in `more`), Ubisoft Connect the same through
/// Steam, a game Steam does not list, and its own copy with the name of a Steam game.
fn steam_and_ubisoft(more: Arc<Mutex<Vec<&'static str>>>) -> Backend {
    Backend {
        ids: Arc::new(|| vec!["steam".into(), "ubisoft".into()]),
        fetch: Arc::new(move |id: &str| {
            let id = ["steam", "ubisoft"].into_iter().find(|x| *x == id)?;
            let game = |n: String, name: &str| Game {
                launcher: id,
                id: n,
                name: name.into(),
                status: if id == "steam" {
                    UpdateStatus::UpToDate
                } else {
                    UpdateStatus::Unknown
                },
                ..Default::default()
            };
            let before = if id == "steam" { "" } else { "steam-" };
            let mut games = vec![game(format!("{before}10"), "Ten"), game(format!("{before}20"), "Twenty")];
            games.extend(more.lock().unwrap().iter().map(|n| game(format!("{before}{n}"), n)));
            if id == "ubisoft" {
                games.extend([game("steam-99".into(), "Elsewhere"), game("10".into(), "Ten")]);
            }
            Some(ProviderResult {
                id,
                name: id,
                games,
                running: None,
                can_launch: true,
                can_update: true,
                error: None,
                notice: None,
            })
        }),
        ..Backend::offline()
    }
}

#[test]
fn a_ubisoft_game_installed_through_steam_is_listed_once_while_steam_lists_it() {
    let more = Arc::new(Mutex::new(Vec::new()));
    let mut h = harness_with(steam_and_ubisoft(more.clone()));
    let kept = IgnoredEntry {
        label: "Twenty (Ubisoft Connect)".into(),
        build: None,
    };
    h.state_mut().prefs.ignored.insert("ubisoft:steam-20".into(), kept);
    h.set_size(egui::vec2(1100.0, 720.0));
    h.run();
    let ubisoft = |h: &Ui| h.query_all_by_label_contains(", Unknown, Ubisoft Connect").count();
    h.get_by_label("Ten, Up to date, Steam");
    h.get_by_label("Twenty, Up to date, Steam");
    // Only the one Steam does not list, and the one that has just the same name.
    assert_eq!(ubisoft(&h), 2);
    h.get_by_label("Elsewhere, Unknown, Ubisoft Connect");
    h.get_by_label("Ten, Unknown, Ubisoft Connect");
    h.get_by_label("All games, 4 games");
    assert_eq!(h.state().tally().listed, 4);

    // Its own page and count keep every game, and their windows open.
    click(&mut h, "Ubisoft Connect, 3 games");
    assert_eq!((ubisoft(&h), h.state().tally().listed), (4, 4));
    press(&mut h, "Twenty, Unknown, Ubisoft Connect, ignored");
    press(&mut h, "Close");
    click(&mut h, "Overview");
    h.get_by_label_contains("4 games on 2 launchers");
    assert!(h.query_by_label_contains("ignored by you").is_none(), "Steam's row is not ignored");

    // A new one is one change, and what was ignored stays so.
    more.lock().unwrap().push("30");
    refresh_and_wait(&mut h);
    refresh_and_wait(&mut h);
    let new = |h: &Ui| h.state().prefs.history.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert_eq!(new(&h), ["30"]);
    assert!(h.state().prefs.ignored.contains_key("ubisoft:steam-20"));

    // Without Steam's list they are all there again, and none of them is new.
    h.state_mut().set_hidden("steam", true);
    h.state_mut().view = View::All;
    refresh_and_wait(&mut h);
    // The rows stay still for a second after input in the list.
    until(&mut h, "the rows", |a| a.unpainted.is_empty());
    assert_eq!(ubisoft(&h), 5);
    assert_eq!(new(&h), ["30"]);
}

#[test]
fn a_finished_refresh_says_which_checks_failed() {
    let base = two_launchers(Arc::default());
    let (fetch, broken) = (base.fetch.clone(), Arc::new(Mutex::new(false)));
    let fails = broken.clone();
    let mut h = harness_with(Backend {
        fetch: Arc::new(move |id| {
            let mut r = fetch(id)?;
            r.error = (id == "steam" && *fails.lock().unwrap()).then(|| "config locked".into());
            Some(r)
        }),
        ..base
    });
    *broken.lock().unwrap() = true;
    let answered = "no updates on the launchers that answered. Check failed: Steam.";
    // By itself, then by F5 with the same failure: Steam's two updates stay listed.
    refresh_and_wait(&mut h);
    assert_eq!(last_said(&h), answered.replacen('n', "N", 1));
    h.key_press(Key::F5);
    h.run();
    until(&mut h, "the refresh", |a| !a.refresher.busy());
    assert_eq!(last_said(&h), format!("Refresh finished. 1 game, {answered}"));
    assert_eq!(h.state().tray_pending(), 2);
    *broken.lock().unwrap() = false;
    h.key_press(Key::F5);
    h.run();
    until(&mut h, "the refresh", |a| !a.refresher.busy());
    assert_eq!(last_said(&h), "Refresh finished. 5 games, 2 updates.");
}
