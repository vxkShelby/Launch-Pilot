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
fn without_animations_in_windows_nothing_moves() {
    let mut h = harness_with(two_launchers(Arc::default()));
    h.state_mut().animations = false;
    h.state_mut().look = None;
    h.run();
    assert_eq!(h.ctx.global_style().animation_time, 0.0);
}
