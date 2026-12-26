//! Pictures of the UI without a window: the headless test harness runs the app,
//! and a small rasteriser on the CPU draws the triangles egui would send to the
//! graphics card. Colours are blended like egui's own renderers do (in gamma
//! space), but this is not the real renderer: judge layout and colour here, and
//! the last bit of sharpness in a window.
//!
//! `LP_SHOTS=<folder> cargo test save_shots -- --ignored` writes them all, with
//! the names and pictures of the Steam library on this PC and made-up statuses.

use super::ui_tests::*;
use super::*;
use eframe::icon_data::IconDataExt;
use egui::epaint::{ImageData, Primitive, Vertex};
use egui::Color32;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, TestRenderer};
use logic::{ChangeKind, HistoryEntry};
use std::cell::RefCell;
use std::rc::Rc;

/// Size and pixels of every texture in use.
type Textures = Rc<RefCell<HashMap<egui::TextureId, ([usize; 2], Vec<Color32>)>>>;

struct Collect(Textures);

impl TestRenderer for Collect {
    fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
        let mut all = self.0.borrow_mut();
        for (id, images) in delta.set.drain() {
            for d in images {
                let ImageData::Color(image) = &d.image;
                let [w, h] = image.resolution();
                let Some([x, y]) = d.pos else {
                    all.insert(id, ([w, h], image.pixels().to_vec()));
                    continue;
                };
                let ([full, _], pixels) = all.get_mut(&id).expect("a patch of an unknown texture");
                for row in 0..h {
                    let to = (y + row) * *full + x;
                    pixels[to..to + w].copy_from_slice(&image.pixels()[row * w..(row + 1) * w]);
                }
            }
        }
        for id in delta.free.drain() {
            all.remove(&id);
        }
    }
}

type Rgba = [f32; 4];

fn floats(c: Color32) -> Rgba {
    c.to_array().map(f32::from)
}

fn sample(([w, h], pixels): &([usize; 2], Vec<Color32>), u: f32, v: f32) -> Rgba {
    let (x, y) = (u * *w as f32 - 0.5, v * *h as f32 - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let at = |dx: f32, dy: f32| {
        let cx = (x.floor() + dx).clamp(0.0, *w as f32 - 1.0) as usize;
        let cy = (y.floor() + dy).clamp(0.0, *h as f32 - 1.0) as usize;
        floats(pixels[cy * w + cx])
    };
    let (a, b, c, d) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

fn triangle(out: &mut [Rgba], width: usize, clip: [f32; 4], mut t: [Vertex; 3], texture: &([usize; 2], Vec<Color32>)) {
    // Calculated from the same end for both triangles of a shared edge, so a
    // rounding error cannot leave a pixel to neither.
    let edge = |a: egui::Pos2, b: egui::Pos2, x: f32, y: f32| {
        let turned = (b.x, b.y) < (a.x, a.y);
        let (a, b) = if turned { (b, a) } else { (a, b) };
        let w = (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
        if turned {
            -w
        } else {
            w
        }
    };
    let area = edge(t[0].pos, t[1].pos, t[2].pos.x, t[2].pos.y);
    if area == 0.0 {
        return;
    }
    if area < 0.0 {
        t.swap(1, 2);
    }
    let area = area.abs();
    let xs = t.map(|v| v.pos.x);
    let ys = t.map(|v| v.pos.y);
    let low = |v: [f32; 3], limit: f32| (v.into_iter().fold(f32::MAX, f32::min).max(limit) - 0.5).ceil().max(0.0) as usize;
    let high = |v: [f32; 3], limit: f32| (v.into_iter().fold(f32::MIN, f32::max).min(limit) + 0.5).floor().max(0.0) as usize;
    let one_texel = t[0].uv == t[1].uv && t[1].uv == t[2].uv;
    let flat = sample(texture, t[0].uv.x, t[0].uv.y);
    let colors = t.map(|v| floats(v.color));
    // A pixel on an edge two triangles share belongs to one of them only.
    let owns = |a: egui::Pos2, b: egui::Pos2| b.y < a.y || (b.y == a.y && b.x > a.x);
    let sides = [(1, 2), (2, 0), (0, 1)].map(|(a, b)| (t[a].pos, t[b].pos, owns(t[a].pos, t[b].pos)));
    for y in low(ys, clip[1])..high(ys, clip[3]) {
        for x in low(xs, clip[0])..high(xs, clip[2]) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w = sides.map(|(a, b, _)| edge(a, b, px, py));
            if (0..3).any(|i| w[i] < 0.0 || (w[i] == 0.0 && !sides[i].2)) {
                continue;
            }
            let mix = |f: &dyn Fn(usize) -> f32| (f(0) * w[0] + f(1) * w[1] + f(2) * w[2]) / area;
            let tex = if one_texel {
                flat
            } else {
                sample(texture, mix(&|i| t[i].uv.x), mix(&|i| t[i].uv.y))
            };
            let src: Rgba = std::array::from_fn(|c| mix(&|i| colors[i][c]) * tex[c] / 255.0);
            let dst = &mut out[y * width + x];
            for c in 0..4 {
                dst[c] = src[c] + dst[c] * (1.0 - src[3] / 255.0);
            }
        }
    }
}

/// The last frame as an image.
fn render(h: &Harness<'static, App>, textures: &Textures) -> egui::IconData {
    let scale = h.ctx.pixels_per_point();
    let size = h.ctx.content_rect().size() * scale;
    let (width, height) = (size.x.round() as usize, size.y.round() as usize);
    let mut out = vec![[0.0, 0.0, 0.0, 255.0]; width * height];
    let textures = textures.borrow();
    for p in h.ctx.tessellate(h.output().shapes.clone(), scale) {
        let Primitive::Mesh(mesh) = p.primitive else { continue };
        let c = p.clip_rect;
        let clip = [
            (c.min.x * scale).round(),
            (c.min.y * scale).round(),
            (c.max.x * scale).round().min(width as f32),
            (c.max.y * scale).round().min(height as f32),
        ];
        let texture = &textures[&mesh.texture_id];
        for i in mesh.indices.as_chunks::<3>().0 {
            let corner = |i: u32| {
                let mut v = mesh.vertices[i as usize];
                v.pos = (v.pos.to_vec2() * scale).to_pos2();
                v
            };
            triangle(&mut out, width, clip, [corner(i[0]), corner(i[1]), corner(i[2])], texture);
        }
    }
    egui::IconData {
        rgba: out.into_iter().flatten().map(|v| v.round().clamp(0.0, 255.0) as u8).collect(),
        width: width as u32,
        height: height as u32,
    }
}

const DAY: u64 = 86_400;

/// A library like a real one, with a launcher for every state.
pub(super) fn library() -> Backend {
    use UpdateStatus::*;
    let gb = |n: f64| Some((n * 1_073_741_824.0) as u64);
    let played = |days: u64| Some(1_795_900_000 - days * DAY);
    let game = |launcher: &'static str, name: &str, status, size: f64| Game {
        launcher,
        id: name.into(),
        name: name.into(),
        status,
        size_bytes: gb(size).filter(|b| *b > 0),
        ..Default::default()
    };
    let steam = vec![
        Game {
            update_bytes_total: gb(4.1),
            update_bytes_done: gb(1.7),
            installed_build: Some("15331207".into()),
            last_updated: played(4),
            last_played: played(2),
            play_time_minutes: Some(8_100),
            ..game("steam", "Baldur's Gate 3", Updating, 122.3)
        },
        Game {
            update_bytes_total: gb(3.2),
            installed_build: Some("14892311".into()),
            latest_build: Some("14990120".into()),
            last_updated: played(10),
            last_played: played(3),
            play_time_minutes: Some(5_460),
            ..game("steam", "Cyberpunk 2077", UpdateAvailable, 71.4)
        },
        Game {
            update_scheduled: Some(1_795_950_000),
            installed_build: Some("13977421".into()),
            last_played: played(13),
            play_time_minutes: Some(12_240),
            workshop_pending: Some(2),
            ..game("steam", "ELDEN RING", UpdateAvailable, 48.9)
        },
        Game {
            last_played: played(1),
            play_time_minutes: Some(1_200),
            ..game("steam", "Hades II", UpToDate, 9.8)
        },
        game("steam", "Stardew Valley", UpToDate, 0.7),
        Game {
            status_reason: Some("Steam has not written an update state for this game yet".into()),
            ..game("steam", "Half-Life: Alyx", Unknown, 0.0)
        },
    ];
    let epic = vec![
        Game {
            installed_build: Some("++Fortnite+Release-33.11".into()),
            ..game("epic", "Fortnite", UpdateAvailable, 61.8)
        },
        game("epic", "Alan Wake 2", UpToDate, 87.4),
        game("epic", "Rocket League", UpToDate, 28.3),
    ];
    let ea = vec![
        Game {
            status_reason: Some("the EA app keeps update information online only".into()),
            ..game("ea", "Mass Effect Legendary Edition", Unknown, 101.0)
        },
        game("ea", "It Takes Two", Unknown, 43.0),
    ];
    let battlenet = vec![game("battlenet", "Diablo IV", UpToDate, 90.2)];
    Backend {
        ids: Arc::new(|| {
            ["steam", "epic", "gog", "ea", "ubisoft", "battlenet", "riot", "wargaming"]
                .map(String::from)
                .to_vec()
        }),
        fetch: Arc::new(move |id: &str| {
            let (id, games) = match id {
                "steam" => ("steam", steam.clone()),
                "epic" => ("epic", epic.clone()),
                "gog" => ("gog", vec![]),
                "ea" => ("ea", ea.clone()),
                "battlenet" => ("battlenet", battlenet.clone()),
                "riot" => ("riot", vec![]),
                _ => return None,
            };
            Some(ProviderResult {
                id,
                name: id,
                games,
                running: match id {
                    "steam" | "battlenet" => Some(true),
                    "ea" => None,
                    _ => Some(false),
                },
                can_launch: id != "ea",
                can_update: id != "epic",
                error: (id == "gog").then(|| "could not read Galaxy's database: the file is locked by another process".into()),
                notice: None,
            })
        }),
        action: Arc::new(|_, _, _| panic!("no action may start")),
        // Steam and its games have icons, the rest shows the letter.
        icon: Arc::new(|launcher, game| {
            let name = game.unwrap_or("");
            let n = name.bytes().fold(40u8, |a, b| a.wrapping_mul(31).wrapping_add(b));
            (launcher == "steam").then(|| IconPixels {
                width: 32,
                height: 32,
                bgra: (0..32 * 32)
                    .flat_map(|i| {
                        let bright = if (i / 32 + i % 32) % 32 < 16 { 40 } else { 0 };
                        [n / 2 + 90 + bright, 150 - n / 3, n / 2 + 60 + bright, 255]
                    })
                    .collect(),
            })
        }),
        // Two covers of generated colours, the rest without.
        art: Arc::new(|_, game, what| {
            if what == launchpilot_core::art::Art::Logo {
                return None;
            }
            let color = match game {
                "Baldur's Gate 3" => [120, 60, 50],
                "Cyberpunk 2077" => [190, 170, 40],
                _ => return None,
            };
            Some(covers::test_picture(300, 450, color, image::ImageFormat::Jpeg))
        }),
        space: Arc::new(|items| SpaceReport {
            drives: vec![core::DriveSpace {
                drive: "D:".into(),
                required_bytes: items.iter().filter_map(|i| i.bytes).sum(),
                unknown_size: 1,
                games: items.len(),
                free_bytes: Some(212 << 30),
            }],
            unplaced: 0,
        }),
        ..Backend::offline()
    }
}

/// The Steam library of this PC, read only, with the statuses of the mockup, and
/// made-up games of other launchers.
fn real_library(done: bool) -> Backend {
    use UpdateStatus::*;
    let gb = |n: f64| Some((n * 1_073_741_824.0) as u64);
    let mut steam = launchpilot_core::commands::provider_data("steam").map_or(Vec::new(), |r| r.games);
    for g in &mut steam {
        (g.status, g.status_reason) = (UpToDate, None);
        (g.update_bytes_total, g.update_bytes_done, g.update_scheduled) = (None, None, None);
        (g.latest_build, g.workshop_pending) = (None, None);
        match g.id.as_str() {
            _ if done => {}
            "2483190" => (g.status, g.update_bytes_total) = (UpdateAvailable, gb(8.4)),
            "730" => {
                (g.status, g.update_bytes_total) = (UpdateAvailable, gb(1.2));
                g.status_reason = Some("Steam has paused this update".into());
            }
            "1601580" => (g.status, g.update_scheduled) = (UpdateAvailable, Some(1_798_254_660)),
            "526870" => (g.status, g.update_bytes_total, g.update_bytes_done) = (Updating, gb(4.1), gb(1.7)),
            "223850" => (g.status, g.status_reason) = (Unknown, Some("No target build listed".into())),
            _ => {}
        }
    }
    let game = |launcher, name: &str, status, size, day: u64, build: &str| Game {
        launcher,
        id: name.into(),
        name: name.into(),
        status: if done { UpToDate } else { status },
        size_bytes: gb(size),
        last_played: (day > 0).then_some(1_796_083_200 + day * DAY),
        installed_build: (!build.is_empty()).then(|| build.into()),
        ..Default::default()
    };
    let others = [
        game("epic", "Fortnite", UpdateAvailable, 61.8, 23, "33.11"),
        game("epic", "Alan Wake 2", UpToDate, 82.0, 19, "1.2.8"),
        game("epic", "Dead Island 2", UpToDate, 54.0, 2, "6.0"),
        game("ea", "Apex Legends", Unknown, 74.3, 0, ""),
        game("ea", "Battlefield 2042", Unknown, 96.9, 0, ""),
        game("battlenet", "Overwatch 2", UpToDate, 36.0, 22, "2.14"),
        game("ubisoft", "Anno 1800", UpToDate, 66.1, 15, "17.3"),
        game("wargaming", "World of Warships", UpdateAvailable, 71.0, 9, "14.1"),
    ];
    const IDS: [&str; 8] = ["steam", "epic", "gog", "ea", "battlenet", "ubisoft", "rockstar", "wargaming"];
    Backend {
        ids: Arc::new(|| IDS.map(String::from).to_vec()),
        fetch: Arc::new(move |id: &str| {
            let id = IDS.into_iter().find(|x| *x == id)?;
            Some(ProviderResult {
                id,
                name: id,
                games: if id == "steam" {
                    steam.clone()
                } else {
                    others.iter().filter(|g| g.launcher == id).cloned().collect()
                },
                running: Some(matches!(id, "steam" | "epic")),
                can_launch: true,
                can_update: id != "epic",
                error: (id == "gog" && !done).then(|| "its database file is locked".into()),
                notice: None,
            })
        }),
        art: Arc::new(launchpilot_core::art::game_art),
        icon: Arc::new(|l, g| {
            let steam = l == "steam";
            steam
                .then(|| g.map_or_else(|| core::launcher_icon(l), |g| core::game_icon(l, g)))
                .flatten()
        }),
        ..library()
    }
}

struct Shot {
    h: Harness<'static, App>,
    textures: Textures,
}

impl Shot {
    fn new(backend: Backend, size: [f32; 2], theme: Theme, wait: bool) -> Shot {
        let prefs = Prefs { theme, ..Prefs::default() };
        let mut app = App::new(backend, prefs, fake_shell(), Arc::new(|| {}));
        app.window_opened();
        let textures = Textures::default();
        let mut h = Harness::builder()
            .with_size(size)
            .renderer(Collect(textures.clone()))
            .build_ui_state(
                |ui, app: &mut App| {
                    app.tick();
                    // The harness leaves a margin around the app; a window does not.
                    let window = ui.ctx().content_rect();
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(window));
                    ui.set_clip_rect(window);
                    app.ui(&mut ui);
                },
                app,
            );
        if wait {
            until(&mut h, "the first check", |a| a.first_pass_done);
            // Icons come one by one from a worker thread.
            for _ in 0..20 {
                h.run_steps(1);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        h.run_steps(4);
        h.state_mut().said.clear();
        Shot { h, textures }
    }

    fn image(&mut self) -> egui::IconData {
        self.h.run_steps(6);
        until(&mut self.h, "the covers", |a| a.covers.idle());
        self.h.run_steps(2);
        render(&self.h, &self.textures)
    }
}

#[test]
fn a_frame_can_be_drawn_without_a_window() {
    let mut s = Shot::new(library(), [1100.0, 720.0], Theme::Dark, true);
    let image = s.image();
    assert_eq!((image.width, image.height), (1100, 720));
    let pixel = |x: usize, y: usize| {
        let at = (y * 1100 + x) * 4;
        Color32::from_rgb(image.rgba[at], image.rgba[at + 1], image.rgba[at + 2])
    };
    assert_eq!(pixel(2, 2), theme::DARK.surface);
    // The title is there, in its colour.
    let title = s.h.get_by_label("Cyberpunk 2077").rect();
    let strong = (title.top() as usize..title.bottom() as usize)
        .flat_map(|y| (title.left() as usize..title.right() as usize).map(move |x| (x, y)))
        .filter(|(x, y)| pixel(*x, *y).r() > 230)
        .count();
    assert!(strong > 100, "{strong} bright pixels in the title");
}

#[test]
#[ignore = "writes pictures; set LP_SHOTS to a folder"]
fn save_shots() {
    let folder = std::path::PathBuf::from(std::env::var("LP_SHOTS").expect("LP_SHOTS is the folder to write to"));
    let only = std::env::var("LP_ONLY").unwrap_or_default();
    let save = |name: &str, s: &mut Shot| {
        if name.contains(&only) {
            let png = s.image().to_png_bytes().unwrap();
            std::fs::write(folder.join(format!("{name}.png")), png).unwrap();
        }
    };
    const WINDOW: [f32; 2] = [1100.0, 720.0];
    let show = |s: &mut Shot, view: View, layout: GameLayout| {
        s.h.state_mut().view = view;
        s.h.state_mut().prefs.layout = layout;
    };
    let steam = || View::Launcher("steam".into());
    use GameLayout::*;
    for (theme, suffix) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
        let name = |n: &str| format!("{n}-{suffix}");
        let mut s = Shot::new(real_library(false), WINDOW, theme, true);
        save(&name("overview"), &mut s);
        show(&mut s, View::All, Covers);
        save(&name("all-games"), &mut s);
        s.h.run_steps(2); // LP_ONLY may have skipped the picture, and with it the frame
        if s.h.query_by_label("Update Counter-Strike 2: asks Steam to verify it").is_some() {
            s.h.get_by_label("Update Counter-Strike 2: asks Steam to verify it").hover();
            save(&name("cover-update"), &mut s);
            s.h.get_by_label("Counter-Strike 2, Update available, Steam").click_secondary();
            save(&name("game-menu"), &mut s);
            s.h.key_press(Key::Escape);
        }
        show(&mut s, View::All, List);
        save(&name("all-games-list"), &mut s);
        show(&mut s, steam(), Covers);
        save(&name("launcher-steam"), &mut s);
        show(&mut s, View::Launcher("gog".into()), Covers);
        save(&name("launcher-failed"), &mut s);
        show(&mut s, View::All, Covers);
        s.h.state_mut().set_hidden("ea", true);
        s.h.state_mut().query = "zzz".into();
        save(&name("no-match-and-hidden"), &mut s);
        s.h.state_mut().query.clear();
        for (n, id) in [("game-update", "730"), ("game-unknown", "223850")] {
            let g = s.h.state().visible_games().find(|g| g.id == id).cloned();
            if let Some(g) = g {
                s.h.state_mut().open_game(&g, Id::NULL);
                save(&name(n), &mut s);
            }
        }
        s.h.state_mut().dialog = None;
        s.h.state_mut().confirm_update_all(View::Overview, None);
        until(&mut s.h, "free space", |a| {
            matches!(a.dialog, Some(Dialog::UpdateAll { space: Some(_), .. }))
        });
        save(&name("confirm"), &mut s);
        s.h.state_mut().dialog = None;
        let entry = |at, kind, name: &str| HistoryEntry {
            at,
            kind,
            name: name.into(),
        };
        s.h.state_mut().prefs.history = vec![
            entry(1_795_900_000_000, ChangeKind::NewUpdates, "Counter-Strike 2"),
            entry(1_795_900_000_000, ChangeKind::Finished, "Wreckfest"),
            entry(1_795_800_000_000, ChangeKind::NewGames, "Alan Wake 2"),
        ];
        s.h.state_mut().open_dialog(Dialog::History(false), "first");
        save(&name("recent-changes"), &mut s);
        s.h.state_mut().open_settings("first");
        save(&name("settings"), &mut s);
        s.h.state_mut().open_intro();
        save(&name("intro"), &mut s);

        let mut s = Shot::new(real_library(true), WINDOW, theme, true);
        save(&name("all-done"), &mut s);

        for (n, size) in [
            ("800x500", [800.0, 500.0]),
            ("1920x1080", [1920.0, 1080.0]),
            ("420x720", [420.0, 720.0]),
        ] {
            let mut s = Shot::new(real_library(false), size, theme, true);
            save(&name(&format!("overview-{n}")), &mut s);
            show(&mut s, View::All, Covers);
            save(&name(&format!("all-games-{n}")), &mut s);
            show(&mut s, View::All, List);
            save(&name(&format!("all-games-list-{n}")), &mut s);
        }
        let mut s = Shot::new(real_library(false), WINDOW, theme, true);
        s.h.state_mut().prefs.text_pct = 200;
        s.h.set_size(egui::vec2(800.0, 600.0));
        save(&name("overview-text-200"), &mut s);
        show(&mut s, View::All, List);
        save(&name("all-games-list-text-200"), &mut s);
        s.h.set_size(egui::vec2(1920.0, 1080.0));
        save(&name("all-games-list-text-200-1920"), &mut s);
    }
    let slow = Backend {
        fetch: Arc::new(|_| {
            std::thread::sleep(Duration::from_secs(60));
            None
        }),
        ..library()
    };
    let names = [
        "原神",
        "崩坏：星穹铁道",
        "黑神話：悟空",
        "ゼルダの伝説",
        "ファイナルファンタジー XIV",
        "검은사막",
        "NieR:Automata 尼尔",
    ];
    let east_asian = Backend {
        ids: Arc::new(|| vec!["steam".into()]),
        fetch: Arc::new(move |_| {
            let mut r = (library().fetch)("steam")?;
            r.games.truncate(names.len());
            r.games.resize(names.len(), r.games[0].clone());
            for (g, name) in r.games.iter_mut().zip(names) {
                (g.id, g.name) = (name.into(), name.into());
            }
            Some(r)
        }),
        ..library()
    };
    let mut s = Shot::new(east_asian, WINDOW, Theme::Dark, true);
    save("east-asian-overview", &mut s);
    show(&mut s, View::All, List);
    save("east-asian-list", &mut s);
    show(&mut s, View::All, Covers);
    save("east-asian-covers", &mut s);
    save("loading-dark", &mut Shot::new(slow, WINDOW, Theme::Dark, false));
    let mut s = Shot::new(real_library(false), WINDOW, Theme::Dark, true);
    s.h.state_mut().changes_line = "Since the previous check (17:04): new update: Forza Horizon 6; finished: Wreckfest.".into();
    save("overview-news-dark", &mut s);
    *s.h.state().contrast.lock().unwrap() = Some(contrast::Palette {
        window: Color32::BLACK,
        window_text: Color32::WHITE,
        highlight: Color32::from_rgb(26, 235, 255),
        highlight_text: Color32::BLACK,
        gray_text: Color32::from_rgb(63, 242, 63),
        hot_light: Color32::from_rgb(255, 255, 0),
    });
    save("overview-contrast", &mut s);
    show(&mut s, View::All, Covers);
    save("all-games-contrast", &mut s);
    show(&mut s, View::All, List);
    save("all-games-list-contrast", &mut s);
    s.h.state_mut().open_settings("first");
    save("settings-contrast", &mut s);
}
