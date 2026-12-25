//! Pictures of installed games that a launcher already keeps on this PC. Read
//! only: nothing is downloaded, copied or written.
//!
//! Only Steam has a cache with names worth relying on. Checked read-only on the
//! reference PC (1706 games, December 2026): `<Steam>\appcache\librarycache\<appid>`
//! holds a picture either directly or in a folder named after a SHA-1 hash:
//!
//! - portrait, 300x450: `library_600x900.jpg` or, newer, `library_capsule.jpg`
//! - hero, mostly 1920x620: `library_hero.jpg`
//! - header, 460x215: `header.jpg` or, newer, `library_header.jpg`
//! - logo, the title on a transparent ground: `logo.png`
//!
//! A few games have the same file in two hash folders; the newest is used. The
//! names say `.jpg`, but 50 of the 553 `library_600x900.jpg` files are PNG, so a
//! reader has to look at the content. `assetcache.vdf` next to the folders is not read:
//! its format is not documented.

use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Art {
    /// Upright cover.
    Portrait,
    /// Wide background without the title.
    Hero,
    /// Small wide picture with the title.
    Header,
    /// The title's lettering, see-through around it.
    Logo,
}

/// The largest picture on the reference PC has 3.7 MB.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Hash folders looked at per game; the reference PC has at most a handful.
const MAX_FOLDERS: usize = 64;

impl Art {
    fn file_names(self) -> &'static [&'static str] {
        match self {
            Art::Portrait => &["library_600x900.jpg", "library_capsule.jpg"],
            Art::Hero => &["library_hero.jpg"],
            Art::Header => &["library_header.jpg", "header.jpg"],
            Art::Logo => &["logo.png"],
        }
    }
}

/// The file as the launcher cached it. None when there is none, for launchers
/// without such a cache, and for anything unexpected. Blocking.
pub fn game_art(launcher: &str, game_id: &str, art: Art) -> Option<Vec<u8>> {
    if launcher != "steam" {
        return None;
    }
    let steam = crate::steam_common::steam_path()?;
    read(&steam.join("appcache").join("librarycache"), game_id, art)
}

fn read(cache: &Path, app_id: &str, art: Art) -> Option<Vec<u8>> {
    if app_id.is_empty() || app_id.len() > 10 || !app_id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Links are resolved first, so nothing outside the cache is ever opened.
    let cache = cache.canonicalize().ok()?;
    let inside = |p: PathBuf| p.canonicalize().ok().filter(|p| p.starts_with(&cache));
    let game = inside(cache.join(app_id))?;
    let is_hash = |n: &str| n.len() == 40 && n.bytes().all(|b| b.is_ascii_hexdigit());
    let hashed = std::fs::read_dir(&game).ok()?.flatten().map(|e| e.path());
    let hashed = hashed.filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_hash));
    let folders = std::iter::once(game.clone()).chain(hashed.take(MAX_FOLDERS));
    let newest = folders
        .flat_map(|f| art.file_names().iter().map(move |n| f.join(n)))
        .filter_map(inside)
        .filter_map(|p| {
            let m = p.metadata().ok()?;
            (m.is_file() && m.len() <= MAX_BYTES).then(|| (m.modified().ok(), p))
        })
        .max()?
        .1;
    let mut bytes = Vec::new();
    // The limit again, for a file that grew since it was looked at.
    std::fs::File::open(newest).ok()?.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// A folder of its own per test, removed at the end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("lp-art-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("librarycache")).unwrap();
            Temp(dir)
        }
        fn cache(&self) -> PathBuf {
            self.0.join("librarycache")
        }
        fn put(&self, path: &str, bytes: &[u8], age_secs: u64) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            let time = SystemTime::now() - Duration::from_secs(age_secs);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(time).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "ffffffffffffffffffffffffffffffffffffffff";

    #[test]
    fn both_layouts_are_found_and_the_newest_file_wins() {
        let t = Temp::new("layouts");
        t.put("librarycache/10/library_600x900.jpg", b"flat", 5);
        t.put(&format!("librarycache/20/{HASH}/library_capsule.jpg"), b"hashed", 5);
        t.put(&format!("librarycache/30/{HASH}/library_hero.jpg"), b"old", 500);
        t.put(&format!("librarycache/30/{OTHER}/library_hero.jpg"), b"new", 5);
        let get = |id: &str, art| read(&t.cache(), id, art);
        assert_eq!(get("10", Art::Portrait).unwrap(), b"flat");
        assert_eq!(get("20", Art::Portrait).unwrap(), b"hashed");
        assert_eq!(get("30", Art::Hero).unwrap(), b"new");
        assert_eq!(
            (get("10", Art::Hero), get("30", Art::Header), get("40", Art::Hero)),
            (None, None, None)
        );
    }

    #[test]
    fn nothing_outside_the_cache_and_nothing_huge_is_read() {
        let t = Temp::new("outside");
        t.put("secret/library_hero.jpg", b"secret", 5);
        t.put("librarycache/10/not-a-hash/library_hero.jpg", b"x", 5);
        for id in ["", "..", "../secret", "..\\secret", "10/..", "C:", "1e1", "99999999999"] {
            assert_eq!(read(&t.cache(), id, Art::Hero), None, "{id:?}");
        }
        assert_eq!(read(&t.cache(), "10", Art::Hero), None);
        t.put("librarycache/20/library_hero.jpg", &vec![1; MAX_BYTES as usize + 1], 5);
        t.put("librarycache/30/library_hero.jpg", b"", 5);
        assert_eq!(read(&t.cache(), "20", Art::Hero), None);
        assert_eq!(read(&t.cache(), "30", Art::Hero), None);
    }

    /// A junction needs no rights, unlike a symlink.
    #[cfg(windows)]
    #[test]
    fn a_junction_out_of_the_cache_is_not_followed() {
        let t = Temp::new("junction");
        t.put("secret/library_hero.jpg", b"secret", 5);
        let link = t.cache().join("10");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &t.0.join("secret")])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert_eq!(std::fs::read(link.join("library_hero.jpg")).unwrap(), b"secret", "the link works");
        assert_eq!(read(&t.cache(), "10", Art::Hero), None);
        std::fs::remove_dir(&link).unwrap(); // the link, not what it points to
    }
}
