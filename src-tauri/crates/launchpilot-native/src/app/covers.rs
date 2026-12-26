//! Covers from the launchers' own caches (`launchpilot_core::art`): read, decoded
//! and made smaller on a worker thread, only for what is on screen, and kept in a
//! texture cache of limited size.

use super::*;
use egui::Color32;
use launchpilot_core::art::Art;
use std::sync::Condvar;

pub type ReadArt = Arc<dyn Fn(&str, &str, Art) -> Option<Vec<u8>> + Send + Sync>;

/// What a picture is for; it is kept in the size it is drawn with.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Use {
    Tile,
    Hero,
    Card,
    /// In a row of the list.
    Thumb,
    Logo,
}

/// (launcher, game id, which picture)
type Key = (String, String, Use);

/// Texture memory: more than 700 covers at normal text size.
const BUDGET: usize = 64 * 1024 * 1024;
/// A picture with more pixels on a side is not decoded; Steam's are up to 1920.
const MAX_SIDE: u32 = 4096;
const MAX_DECODED: u64 = 64 * 1024 * 1024;

impl Use {
    fn art(self) -> Art {
        match self {
            Use::Tile => Art::Portrait,
            Use::Hero => Art::Hero,
            Use::Card | Use::Thumb => Art::Header,
            Use::Logo => Art::Logo,
        }
    }

    /// The size it is drawn with, or a little more; a picture is never made
    /// larger than it is. Close to the drawn size it stays sharp without mipmaps.
    fn size(self, scale: f32) -> (u32, u32) {
        let (w, h) = match self {
            Use::Tile => (120.0, 180.0),
            Use::Hero => return (1920, 1080), // as wide as the window
            Use::Card => (260.0, 122.0),
            Use::Thumb => (54.0, 26.0),
            Use::Logo => (270.0, 96.0),
        };
        ((w * scale).ceil() as u32, (h * scale).ceil() as u32)
    }
}

struct Seen {
    /// None: there is no usable picture.
    texture: Option<egui::TextureHandle>,
    /// Of a hero or a tile.
    accent: Option<Color32>,
    bytes: usize,
    last_frame: u64,
    /// Nothing was there; look again, but go on without it until then.
    again: bool,
}

/// A picture made ready by the worker thread.
struct Ready {
    image: egui::ColorImage,
    accent: Option<Color32>,
}

/// What the worker thread has to do.
#[derive(Default)]
struct Queue {
    /// On screen and not read yet, newest frame only: what was scrolled away
    /// before its turn is never read.
    wanted: Vec<Key>,
    /// Pixels per point.
    scale: f32,
    /// Being read, or read and not taken in yet.
    taken: Vec<Key>,
    /// The app is gone.
    end: bool,
}

const WORKER: &str = "covers";

/// For the panic hook: never returns on the worker thread. A picture that makes
/// the decoder panic would else end the app (`panic = "abort"`), and again at
/// every start; so there are only no more covers until the next start.
pub fn stop_if_worker() {
    while std::thread::current().name() == Some(WORKER) {
        std::thread::park();
    }
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

pub(super) struct Covers {
    seen: HashMap<Key, Seen>,
    queue: Shared,
    missing: Vec<Key>,
    ready: Receiver<(Key, f32, Option<Ready>)>,
    scale: f32,
    frame: u64,
    budget: usize,
}

impl Covers {
    pub fn new(read: ReadArt, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Shared::default();
        let (tx, ready) = channel();
        let queue = shared.clone();
        // Without the thread there are no covers.
        let _ = std::thread::Builder::new().name(WORKER.into()).spawn(move || {
            while let Some((key, scale)) = next(&queue) {
                let ready = read(&key.0, &key.1, key.2.art()).and_then(|b| decode(&b, key.2, scale));
                if tx.send((key, scale, ready)).is_err() {
                    return;
                }
                wake();
            }
        });
        Covers {
            seen: HashMap::new(),
            queue: shared,
            missing: Vec::new(),
            ready,
            scale: 1.0,
            frame: 0,
            budget: BUDGET,
        }
    }

    /// At the start of a frame: takes in what was read.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        let scale = ctx.pixels_per_point();
        if self.scale != scale {
            self.scale = scale;
            // The size of a hero does not depend on it.
            self.seen.retain(|k, _| k.2 == Use::Hero);
        }
        for (key, read_for, ready) in self.ready.try_iter() {
            if let Ok(mut q) = self.queue.0.lock() {
                q.taken.retain(|k| *k != key);
            }
            if read_for != scale && key.2 != Use::Hero {
                continue; // asked for again in this frame
            }
            let bytes = ready.as_ref().map_or(0, |r| r.image.width() * r.image.height() * 4);
            let accent = ready.as_ref().and_then(|r| r.accent);
            let texture = ready.map(|r| ctx.load_texture(format!("{key:?}"), r.image, egui::TextureOptions::LINEAR));
            let last_frame = self.frame;
            self.seen.insert(
                key,
                Seen {
                    texture,
                    accent,
                    bytes,
                    last_frame,
                    again: false,
                },
            );
        }
    }

    /// The picture, once it is there. Call only for what is on screen.
    pub fn get(&mut self, launcher: &str, game: &str, what: Use) -> Option<egui::TextureHandle> {
        self.look(launcher, game, what)?.texture.clone()
    }

    /// The accent of a hero or a tile, once it was read.
    pub fn accent(&mut self, launcher: &str, game: &str, what: Use) -> Option<Color32> {
        self.look(launcher, game, what)?.accent
    }

    /// It was looked for and there is none.
    pub fn has_none(&mut self, launcher: &str, game: &str, what: Use) -> bool {
        self.look(launcher, game, what).is_some_and(|s| s.texture.is_none())
    }

    fn look(&mut self, launcher: &str, game: &str, what: Use) -> Option<&Seen> {
        let key = (launcher.to_string(), game.to_string(), what);
        if self.seen.get(&key).is_none_or(|s| s.again) && !self.missing.contains(&key) {
            self.missing.push(key.clone());
        }
        let seen = self.seen.get_mut(&key)?;
        seen.last_frame = self.frame;
        Some(seen)
    }

    /// At the end of a frame: asks for what was missing and frees what has not
    /// been on screen for the longest time.
    pub fn end_frame(&mut self) {
        let mut missing = std::mem::take(&mut self.missing);
        if let Ok(mut q) = self.queue.0.lock() {
            missing.retain(|k| !q.taken.contains(k));
            q.wanted = missing;
            q.scale = self.scale;
            if !q.wanted.is_empty() {
                self.queue.1.notify_one();
            }
        }
        let mut used: usize = self.seen.values().map(|s| s.bytes).sum();
        if used <= self.budget {
            return;
        }
        let mut old: Vec<(u64, Key)> = self.seen.iter().map(|(k, s)| (s.last_frame, k.clone())).collect();
        old.sort_by_key(|(frame, _)| *frame);
        for (frame, key) in old {
            if used <= self.budget || frame == self.frame {
                break;
            }
            used -= self.seen.remove(&key).map_or(0, |s| s.bytes);
        }
    }

    /// Everything asked for is there.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.queue.0.lock().is_ok_and(|q| q.wanted.is_empty() && q.taken.is_empty())
    }

    /// The launcher may have cached more by now.
    pub fn look_again(&mut self) {
        self.seen.values_mut().for_each(|s| s.again = s.texture.is_none());
    }
}

impl Drop for Covers {
    fn drop(&mut self) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.end = true;
        }
        self.queue.1.notify_one();
    }
}

/// Waits for the next picture to read; None: the app is gone.
fn next((lock, changed): &(Mutex<Queue>, Condvar)) -> Option<(Key, f32)> {
    let mut q = lock.lock().ok()?;
    loop {
        if q.end {
            return None;
        }
        if !q.wanted.is_empty() {
            let key = q.wanted.remove(0);
            q.taken.push(key.clone());
            return Some((key, q.scale));
        }
        q = changed.wait(q).ok()?;
    }
}

/// None for anything that is not a JPEG or PNG of a sane size.
fn decode(bytes: &[u8], what: Use, scale: f32) -> Option<Ready> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    if what == Use::Logo {
        // Premultiplied, or the colour of see-through pixels would show at the edges.
        let mut rgba = picture.into_rgba8();
        for p in rgba.pixels_mut() {
            p.0 = Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]).to_array();
        }
        if !is_light(&rgba) {
            return None; // it would not be read on the dark ground
        }
        picture = rgba.into();
    }
    let (w, h) = what.size(scale);
    if picture.width() > w || picture.height() > h {
        picture = picture.thumbnail(w, h);
    }
    let rgba = picture.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let accent = || theme::accent_of(rgba.pixels().step_by(97).map(|p| [p[0], p[1], p[2]]));
    Some(Ready {
        accent: matches!(what, Use::Hero | Use::Tile).then(accent).flatten(),
        image: if what == Use::Logo {
            egui::ColorImage::from_rgba_premultiplied(size, &rgba)
        } else {
            egui::ColorImage::from_rgba_unmultiplied(size, &rgba)
        },
    })
}

/// Mean luminance of a premultiplied picture, counted by how opaque it is.
fn is_light(rgba: &image::RgbaImage) -> bool {
    let (mut light, mut solid) = (0.0, 0.0);
    for p in rgba.pixels() {
        light += 0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]);
        solid += f64::from(p[3]);
    }
    light > 0.55 * solid
}

/// A generated picture; no launcher's own pictures are in this repository.
#[cfg(test)]
pub(super) fn test_picture(width: u32, height: u32, color: [u8; 3], format: image::ImageFormat) -> Vec<u8> {
    let paint = |x: u32, y: u32| {
        let light = if (x / 20 + y / 20).is_multiple_of(2) { 30 } else { 0 };
        image::Rgb(color.map(|c| c.saturating_add(light)))
    };
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(width, height, paint).write_to(&mut out, format).unwrap();
    out.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat::{Jpeg, Png};

    /// The hook of main.rs without its log and message box. That it also saves a
    /// release build (`panic = "abort"`) follows from the hook never returning.
    /// In a process of its own: the test runner cannot end while a hook is held.
    #[test]
    fn a_panic_on_a_picture_stops_only_the_covers() {
        const CHILD: &str = "LP_TEST_COVER_PANIC";
        if std::env::var_os(CHILD).is_none() {
            let name = "app::covers::tests::a_panic_on_a_picture_stops_only_the_covers";
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            let out = child.args(["--exact", name, "--nocapture"]).env(CHILD, "1").output().unwrap();
            assert!(String::from_utf8_lossy(&out.stdout).contains("the app goes on"), "{out:?}");
            return assert!(out.status.success(), "{out:?}");
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            stop_if_worker();
            before(info);
        }));
        let (tx, reached) = channel();
        let read: ReadArt = Arc::new(move |_, _, _| {
            tx.send(()).unwrap();
            panic!("a decoder that cannot cope")
        });
        let mut covers = Covers::new(read, Arc::new(|| {}));
        let ctx = egui::Context::default();
        covers.poll(&ctx);
        assert!(covers.get("steam", "1", Use::Tile).is_none());
        covers.end_frame();
        reached.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        // An unwound thread would have dropped its end of the channel.
        assert_eq!(covers.ready.try_recv().err(), Some(std::sync::mpsc::TryRecvError::Empty));
        covers.poll(&ctx);
        assert!(covers.get("steam", "2", Use::Tile).is_none());
        covers.end_frame();
        assert!(covers.queue.0.lock().is_ok());
        println!("the app goes on");
        std::process::exit(0);
    }

    #[test]
    fn pictures_are_made_smaller_and_garbage_is_refused() {
        let size = |b: &[u8], what| decode(b, what, 2.0).map(|r| r.image.resolution());
        let gray = [90, 90, 90];
        assert_eq!(size(&test_picture(600, 900, gray, Jpeg), Use::Tile), Some([240, 360]));
        // Steam names PNG files .jpg too.
        assert_eq!(size(&test_picture(300, 450, gray, Png), Use::Tile), Some([240, 360]));
        assert_eq!(size(&test_picture(100, 50, gray, Jpeg), Use::Card), Some([100, 50]), "never larger");
        assert_eq!(size(&test_picture(MAX_SIDE + 1, 2, gray, Png), Use::Hero), None);
        assert_eq!(size(b"", Use::Hero), None);
        assert_eq!(size(b"\xff\xd8\xff not a picture", Use::Hero), None);
        let cut = test_picture(300, 450, gray, Png);
        assert_eq!(size(&cut[..cut.len() / 2], Use::Tile), None);
    }

    #[test]
    fn only_a_light_logo_is_used_and_a_card_gives_no_accent() {
        let logo = |light: u8| {
            // See-through pixels do not count, whatever their colour is.
            let paint = |x, _| image::Rgba([light, light, light, if x < 10 { 255 } else { 0 }]);
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_fn(100, 40, paint).write_to(&mut out, Png).unwrap();
            decode(&out.into_inner(), Use::Logo, 1.0)
        };
        let light = logo(230).unwrap();
        assert_eq!(light.image.pixels()[99], Color32::TRANSPARENT);
        assert!(logo(60).is_none());
        let red = test_picture(400, 130, [200, 40, 30], Jpeg);
        assert!(decode(&red, Use::Hero, 1.0).unwrap().accent.is_some());
        assert!(decode(&red, Use::Card, 1.0).unwrap().accent.is_none());
    }

    /// Asks for `games` in each frame until all were read.
    fn show(c: &mut Covers, ctx: &egui::Context, games: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            c.poll(ctx);
            let there = games.iter().filter(|g| c.get("steam", g, Use::Tile).is_some()).count();
            c.end_frame();
            if there == games.len() {
                return;
            }
            assert!(Instant::now() < deadline, "{there} of {} covers", games.len());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn only_what_is_shown_is_read_and_the_cache_stays_in_its_budget() {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        let read: ReadArt = Arc::new(move |_, g, _| {
            log.lock().unwrap().push(g.into());
            Some(test_picture(30, 45, [1, 2, 3], Png))
        });
        let ctx = egui::Context::default();
        let mut c = Covers::new(read, Arc::new(|| {}));
        c.budget = 3 * 30 * 45 * 4;
        show(&mut c, &ctx, &["a", "b"]);
        show(&mut c, &ctx, &["a", "b"]);
        assert_eq!(asked.lock().unwrap().len(), 2, "read once");
        show(&mut c, &ctx, &["c", "d"]);
        // Two of four had to go: the ones no longer on screen.
        let mut kept: Vec<&str> = c.seen.keys().map(|k| k.1.as_str()).collect();
        kept.sort_unstable();
        assert_eq!(kept.len(), 3);
        assert!(kept.contains(&"c") && kept.contains(&"d"));
        // More on screen than fits is still shown.
        show(&mut c, &ctx, &["a", "b", "c", "d"]);
        assert_eq!(c.seen.len(), 4);
    }

    /// A look at this PC's real Steam cache, read only; prints counts, no names.
    #[test]
    #[ignore = "reads the Steam installed on this PC"]
    fn pictures_of_the_installed_steam_games() {
        let games = launchpilot_core::commands::provider_data("steam").map_or(Vec::new(), |r| r.games);
        for what in [Use::Tile, Use::Hero, Use::Card, Use::Thumb, Use::Logo] {
            let files = games
                .iter()
                .filter_map(|g| launchpilot_core::art::game_art("steam", &g.id, what.art()));
            let files: Vec<_> = files.collect();
            let start = Instant::now();
            let good = files.iter().filter(|b| decode(b, what, 1.0).is_some()).count();
            let ms = start.elapsed().as_millis();
            eprintln!(
                "COVERS {what:?}: {} games, {} files, {good} decoded in {ms} ms",
                games.len(),
                files.len()
            );
            // Dark logos are left out on purpose.
            assert!(good == files.len() || what == Use::Logo);
        }
    }

    #[test]
    fn a_game_without_a_picture_is_asked_again_only_after_a_refresh() {
        let asked: Arc<Mutex<u32>> = Arc::default();
        let log = asked.clone();
        let read: ReadArt = Arc::new(move |_, _, _| {
            *log.lock().unwrap() += 1;
            None
        });
        let ctx = egui::Context::default();
        let mut c = Covers::new(read, Arc::new(|| {}));
        let frames = |c: &mut Covers| {
            for _ in 0..20 {
                c.poll(&ctx);
                assert!(c.get("steam", "1", Use::Hero).is_none());
                c.end_frame();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        frames(&mut c);
        assert_eq!(*asked.lock().unwrap(), 1);
        c.look_again();
        assert!(c.has_none("steam", "1", Use::Hero), "known until the new answer");
        frames(&mut c);
        assert_eq!(*asked.lock().unwrap(), 2);
    }
}
