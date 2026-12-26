//! What moves, at 60 frames a second: that it starts and ends where it should,
//! holds nothing up, and asks for no frame once it has ended.
//!
//! `LP_FRAMES=<folder> cargo test save_motion_frames -- --ignored` writes pictures
//! of it, with the Steam library of this PC in them: not for publishing.

use super::shots::{library, real_library, Shot};
use super::ui_tests::*;
use super::view_tests::painted;
use super::*;
use eframe::icon_data::IconDataExt;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

type Ui = Harness<'static, App>;

const GAME: &str = "Cyberpunk 2077, Update available, Steam";
const UPDATE: &str = "Update Cyberpunk 2077: asks Steam to verify it";

/// All games as covers. The lock holds the answer to a request back.
fn covers(answer: Result<(), String>, gate: &Arc<Mutex<()>>) -> Shot {
    let gate = gate.clone();
    let backend = Backend {
        action: Arc::new(move |_, _, _| {
            drop(gate.lock());
            answer.clone()
        }),
        ..library()
    };
    let mut s = Shot::at_speed(backend, [1100.0, 720.0], Theme::Dark, true, 1.0 / 60.0);
    s.h.state_mut().view = View::All;
    s.h.state_mut().prefs.layout = GameLayout::Covers;
    s.h.run();
    until(&mut s.h, "the covers", |a| a.covers.idle());
    s
}

fn without_animations(s: &mut Shot) {
    s.h.state().animations.store(false, std::sync::atomic::Ordering::Relaxed);
    s.h.run();
}

/// How long egui would wait for the next frame without input.
fn wait(h: &Ui) -> Duration {
    h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// As if the request had been sent this long ago; a slow PC changes nothing then.
fn sent_ago(h: &mut Ui, ago: Duration) {
    let sent = Instant::now().checked_sub(ago).unwrap();
    h.state_mut().busy_actions.values_mut().for_each(|(_, at)| *at = sent);
    h.run();
}

/// Width of the Update button of the open window, and whether it has the focus.
/// The strip behind it has the same name, but is narrower.
fn window_button(h: &Ui) -> (f32, bool) {
    let all = h.get_all_by_label(UPDATE).map(|b| (b.rect().width(), b.is_focused()));
    all.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
}

/// The words in the strip of `GAME`, and their top.
fn strip(h: &Ui) -> (Vec<String>, f32) {
    let place = theme::tile_strip(h.get_by_label(GAME).rect());
    let there: Vec<_> = painted(h).into_iter().filter(|(r, _)| place.contains(r.center())).collect();
    let words = there.iter().map(|(_, g)| g.text().to_string()).collect();
    (words, there.first().map_or(0.0, |(r, _)| r.top()))
}

#[test]
fn a_cover_rises_under_the_pointer_and_sits_down_when_pressed() {
    let mut s = covers(Ok(()), &Arc::default());
    let h = &mut s.h;
    let (place, rest) = (h.get_by_label(GAME).rect(), strip(h).1);
    h.hover_at(place.center());
    let frames = h.run();
    assert!((5..=12).contains(&frames), "{frames} frames");
    assert_eq!(strip(h).1, rest - 2.0);
    assert_eq!(h.get_by_label(GAME).rect(), place, "what feels the pointer stays");
    h.drag_at(place.center());
    h.run();
    assert_eq!(strip(h).1, rest);
    assert!(h.state().dialog.is_none(), "it opens when it is let go");
    h.hover_at(egui::pos2(place.left(), 5.0));
    h.drop_at(egui::pos2(place.left(), 5.0));
    h.run();
    assert!(wait(h) > Duration::from_millis(40), "{:?}", wait(h));
    // The keyboard moves nothing.
    h.get_by_label(GAME).focus();
    h.run_steps(3);
    assert_eq!(strip(h).1, rest);

    without_animations(&mut s);
    s.h.hover_at(place.center());
    s.h.run_steps(3);
    assert_eq!(strip(&s.h).1, rest);
}

#[test]
fn a_game_opens_out_of_its_cover_and_goes_back_without_holding_anything_up() {
    let mut s = covers(Ok(()), &Arc::default());
    let h = &mut s.h;
    h.get_by_label(GAME).focus();
    h.run();
    h.key_press(Key::Enter);
    h.run_steps(5);
    assert!(h.state().cover.is_some_and(|id| h.ctx.read_response(id).is_some()));
    assert!(window_button(h).1, "before the window is there");
    assert_eq!(wait(h), Duration::ZERO, "still on its way");
    let frames = h.run();
    assert!((8..=18).contains(&frames), "{frames} frames");
    assert!(wait(h) > Duration::from_millis(40));

    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none() && h.state().flight.is_some());
    assert!(h.get_by_label(GAME).is_focused(), "before the window is gone");
    h.run();
    assert!(h.state().flight.is_none() && wait(h) > Duration::from_millis(40));

    // Turned round on its way out, and opened again on its way back.
    h.key_press(Key::Enter);
    h.run_steps(5);
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(h.state().flight.is_some());
    h.key_press(Key::Enter);
    h.run_steps(1);
    assert!(h.state().flight.is_none() && h.state().dialog.is_some());
    h.run();
    h.key_press(Key::Escape);
    h.run();

    without_animations(&mut s);
    let h = &mut s.h;
    h.key_press(Key::Enter);
    h.run_steps(2);
    let title = |h: &Ui| painted(h).iter().any(|(_, g)| g.text().starts_with("Steam ·"));
    assert!(title(h), "all of it at once");
    h.key_press(Key::Escape);
    h.run_steps(1);
    assert!(h.state().dialog.is_none() && h.state().flight.is_none());
}

#[test]
fn a_request_is_shown_as_asking_then_asked_and_no_frame_is_drawn_for_nothing() {
    let gate = Arc::new(Mutex::new(()));
    let mut s = covers(Ok(()), &gate);
    let h = &mut s.h;
    let held = gate.lock().unwrap();
    h.get_by_label(UPDATE).click();
    h.run();
    assert!(!h.state().busy_actions.is_empty(), "sent with the press");
    let ahead = Instant::now() + Duration::from_secs(60);
    h.state_mut().busy_actions.values_mut().for_each(|(_, at)| *at = ahead);
    h.run();
    assert!(!strip(h).0.contains(&"Asking".into()), "most answers are faster than this");
    assert!(wait(h) <= ASKING_AFTER);
    sent_ago(h, ASKING_AFTER);
    assert!(strip(h).0.contains(&"Asking".into()), "{:?}", strip(h).0);
    let next = wait(h);
    assert!(next > Duration::ZERO && next <= Duration::from_millis(DOT_MS), "{next:?}");
    // The window says it too, in words that fit there.
    h.get_by_label(GAME).focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    let says = |h: &Ui, words: &str| painted(h).iter().any(|(_, g)| g.text() == words);
    let width = window_button(h).0;
    assert!(says(h, "Asking Steam"));
    drop(held);
    until(h, "the answer", |a| a.busy_actions.is_empty());
    assert!(says(h, "Asked Steam"));
    assert_eq!(window_button(h).0, width);
    h.key_press(Key::Escape);
    h.run();
    assert!(strip(h).0.contains(&"Asked".into()));
    assert!(wait(h) > Duration::from_millis(DOT_MS), "{:?}", wait(h));
    h.state_mut().row_msgs.clear();
    h.run();
    assert!(!strip(h).0.contains(&"Asked".into()));

    // Without animations the dots stand still: only the answer wakes the window.
    without_animations(&mut s);
    let h = &mut s.h;
    let _held = gate.lock().unwrap();
    h.get_by_label(UPDATE).click();
    h.run();
    sent_ago(h, ASKING_AFTER);
    assert!(strip(h).0.contains(&"Asking".into()));
    assert!(wait(h) > Duration::from_millis(DOT_MS), "{:?}", wait(h));
}

#[test]
fn only_a_failed_update_is_called_failed() {
    let mut s = covers(Err("no".into()), &Arc::default());
    let h = &mut s.h;
    let game = h.state().visible_games().find(|g| g.name == "Cyberpunk 2077").cloned().unwrap();
    h.state_mut().run_action(&game, "Steam", Ask::Launch);
    until(h, "the answer", |a| a.busy_actions.is_empty());
    assert!(!strip(h).0.contains(&"Failed".into()));
    h.get_by_label(UPDATE).click();
    h.run();
    until(h, "the answer", |a| a.busy_actions.is_empty());
    assert!(strip(h).0.contains(&"Failed".into()));
    assert!(wait(h) > Duration::from_millis(40));
}

#[test]
#[ignore = "writes pictures; set LP_FRAMES to a folder"]
fn save_motion_frames() {
    let folder = std::path::PathBuf::from(std::env::var("LP_FRAMES").expect("LP_FRAMES is the folder to write to"));
    let save = |s: &Shot, name: String| std::fs::write(folder.join(name + ".png"), s.now().to_png_bytes().unwrap()).unwrap();
    for (theme, look) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
        for fails in [false, true] {
            let gate = Arc::new(Mutex::new(()));
            let wait = gate.clone();
            let backend = Backend {
                action: Arc::new(move |_, _, _| {
                    drop(wait.lock());
                    if fails {
                        Err("a made-up reason".into())
                    } else {
                        Ok(())
                    }
                }),
                ..real_library(false)
            };
            let mut s = Shot::at_speed(backend, [1100.0, 720.0], theme, true, 1.0 / 60.0);
            s.h.state_mut().view = View::All;
            s.h.state_mut().prefs.layout = GameLayout::Covers;
            s.h.run();
            until(&mut s.h, "the covers", |a| a.covers.idle());
            let game =
                s.h.state()
                    .visible_games()
                    .find(|g| view::update_is_request(g.launcher) && g.status == UpdateStatus::UpdateAvailable)
                    .cloned();
            let game = game.expect("a Steam game of real_library that waits");
            let (label, update) = (
                format!("{}, Update available, Steam", game.name),
                format!("Update {}: asks Steam to verify it", game.name),
            );
            if !fails {
                // Read before, so the window has its wide picture from the first frame.
                s.h.state_mut().covers.get("steam", &game.id, covers::Use::Hero);
                s.h.run_steps(2);
                let at = s.h.get_by_label(&label).rect().center();
                s.h.hover_at(at);
                s.h.run();
                save(&s, format!("1-cover-{look}-a-hover"));
                s.h.drag_at(at);
                s.h.run();
                save(&s, format!("1-cover-{look}-b-held"));
                s.h.drop_at(at);
                for i in 0..20 {
                    s.h.run_steps(1);
                    if i % 3 == 1 {
                        save(&s, format!("2-open-{look}-{i:02}"));
                    }
                }
                s.h.key_press(Key::Escape);
                for i in 0..12 {
                    s.h.run_steps(1);
                    if i % 3 == 1 {
                        save(&s, format!("2-shut-{look}-{i:02}"));
                    }
                }
                s.h.hover_at(egui::pos2(500.0, 5.0));
            }
            let held = gate.lock().unwrap();
            s.h.get_by_label(&update).click();
            s.h.run();
            sent_ago(&mut s.h, ASKING_AFTER);
            save(&s, format!("3-strip-{look}-asking"));
            s.h.get_by_label(&label).focus();
            s.h.run();
            s.h.key_press(Key::Enter);
            s.h.run();
            save(&s, format!("3-window-{look}-asking"));
            drop(held);
            until(&mut s.h, "the answer", |a| a.busy_actions.is_empty());
            let end = if fails { "failed" } else { "asked" };
            save(&s, format!("3-window-{look}-{end}"));
            s.h.key_press(Key::Escape);
            s.h.run();
            save(&s, format!("3-strip-{look}-{end}"));
        }
    }
}
