//! Covers from the launchers' own caches (`launchpilot_core::art`): read, decoded
//! and made smaller on a worker thread, only for what is on screen, and kept in a
//! texture cache of limited size.

use super::*;
use launchpilot_core::art::Art;
use std::sync::Condvar;

pub type ReadArt = Arc<dyn Fn(&str, &str, Art) -> Option<Vec<u8>> + Send + Sync>;

/// (launcher, game id, which picture)
type Key = (String, String, Art);

/// Texture memory for covers: about 120 portraits at full size.
const BUDGET: usize = 64 * 1024 * 1024;
/// A picture with more pixels on a side is not decoded; Steam's are up to 1920.
const MAX_SIDE: u32 = 4096;
const MAX_DECODED: u64 = 64 * 1024 * 1024;

/// The most pixels a picture is kept with; it is never made larger.
fn kept_size(art: Art) -> (u32, u32) {
    match art {
        Art::Portrait => (300, 450),
        Art::Hero => (1280, 720),
        Art::Header => (460, 215),
    }
}

struct Seen {
    /// None: there is no usable picture.
    texture: Option<egui::TextureHandle>,
    bytes: usize,
    last_frame: u64,
}

/// What the worker thread has to do.
#[derive(Default)]
struct Queue {
    /// On screen and not read yet, newest frame only: what was scrolled away
    /// before its turn is never read.
    wanted: Vec<Key>,
    /// Being read, or read and not taken in yet.
    taken: Vec<Key>,
    /// The app is gone.
    end: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

pub(super) struct Covers {
    seen: HashMap<Key, Seen>,
    queue: Shared,
    missing: Vec<Key>,
    ready: Receiver<(Key, Option<egui::ColorImage>)>,
    frame: u64,
    budget: usize,
}

impl Covers {
    pub fn new(read: ReadArt, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Shared::default();
        let (tx, ready) = channel();
        let queue = shared.clone();
        // Without the thread there are no covers.
        let _ = spawn(move || {
            while let Some(key) = next(&queue) {
                let image = read(&key.0, &key.1, key.2).and_then(|b| decode(&b, key.2));
                if tx.send((key, image)).is_err() {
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
            frame: 0,
            budget: BUDGET,
        }
    }

    /// At the start of a frame: takes in what was read.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        for (key, image) in self.ready.try_iter() {
            if let Ok(mut q) = self.queue.0.lock() {
                q.taken.retain(|k| *k != key);
            }
            let bytes = image.as_ref().map_or(0, |i| i.width() * i.height() * 4);
            let texture = image.map(|i| ctx.load_texture(format!("{key:?}"), i, egui::TextureOptions::LINEAR));
            let last_frame = self.frame;
            self.seen.insert(
                key,
                Seen {
                    texture,
                    bytes,
                    last_frame,
                },
            );
        }
    }

    /// The picture, once it is there. Call only for what is on screen.
    pub fn get(&mut self, launcher: &str, game: &str, art: Art) -> Option<&egui::TextureHandle> {
        let key = (launcher.to_string(), game.to_string(), art);
        if !self.seen.contains_key(&key) {
            self.missing.push(key);
            return None;
        }
        let seen = self.seen.get_mut(&key)?;
        seen.last_frame = self.frame;
        seen.texture.as_ref()
    }

    /// At the end of a frame: asks for what was missing and frees what has not
    /// been on screen for the longest time.
    pub fn end_frame(&mut self) {
        let mut missing = std::mem::take(&mut self.missing);
        if let Ok(mut q) = self.queue.0.lock() {
            missing.retain(|k| !q.taken.contains(k));
            q.wanted = missing;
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
        self.seen.retain(|_, s| s.texture.is_some());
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
fn next((lock, changed): &(Mutex<Queue>, Condvar)) -> Option<Key> {
    let mut q = lock.lock().ok()?;
    loop {
        if q.end {
            return None;
        }
        if !q.wanted.is_empty() {
            let key = q.wanted.remove(0);
            q.taken.push(key.clone());
            return Some(key);
        }
        q = changed.wait(q).ok()?;
    }
}

/// None for anything that is not a JPEG or PNG of a sane size.
fn decode(bytes: &[u8], art: Art) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    let (w, h) = kept_size(art);
    if picture.width() > w || picture.height() > h {
        picture = picture.thumbnail(w, h);
    }
    let rgba = picture.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &rgba))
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

    #[test]
    fn pictures_are_made_smaller_and_garbage_is_refused() {
        let size = |b: &[u8], art| decode(b, art).map(|i| i.resolution());
        let gray = [90, 90, 90];
        assert_eq!(size(&test_picture(600, 900, gray, Jpeg), Art::Portrait), Some([300, 450]));
        // Steam names PNG files .jpg too.
        assert_eq!(size(&test_picture(300, 450, gray, Png), Art::Portrait), Some([300, 450]));
        assert_eq!(
            size(&test_picture(100, 50, gray, Jpeg), Art::Header),
            Some([100, 50]),
            "never larger"
        );
        assert_eq!(size(&test_picture(MAX_SIDE + 1, 2, gray, Png), Art::Hero), None);
        assert_eq!(size(b"", Art::Hero), None);
        assert_eq!(size(b"\xff\xd8\xff not a picture", Art::Hero), None);
        let cut = test_picture(300, 450, gray, Png);
        assert_eq!(size(&cut[..cut.len() / 2], Art::Portrait), None);
    }

    /// Asks for `games` in each frame until all were read.
    fn show(c: &mut Covers, ctx: &egui::Context, games: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            c.poll(ctx);
            let there = games.iter().filter(|g| c.get("steam", g, Art::Portrait).is_some()).count();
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
        for art in [Art::Portrait, Art::Hero, Art::Header] {
            let files = games.iter().filter_map(|g| launchpilot_core::art::game_art("steam", &g.id, art));
            let files: Vec<_> = files.collect();
            let start = Instant::now();
            let good = files.iter().filter(|b| decode(b, art).is_some()).count();
            let ms = start.elapsed().as_millis();
            eprintln!(
                "COVERS {art:?}: {} games, {} files, {good} decoded in {ms} ms",
                games.len(),
                files.len()
            );
            assert_eq!(good, files.len());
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
                assert!(c.get("steam", "1", Art::Hero).is_none());
                c.end_frame();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        frames(&mut c);
        assert_eq!(*asked.lock().unwrap(), 1);
        c.look_again();
        frames(&mut c);
        assert_eq!(*asked.lock().unwrap(), 2);
    }
}
