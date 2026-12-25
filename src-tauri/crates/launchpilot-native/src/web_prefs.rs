//! Takes over the choices the web app (up to 0.9.x) kept in localStorage: the
//! `lp.*` keys in its WebView2 profile, a LevelDB folder. Strictly read-only:
//! the files are read into memory, LevelDB itself is never opened, so the web
//! app finds everything unchanged if the user goes back to it.
//!
//! Checked against files written by Edge 159 (tests/webview2-localstorage);
//! formats: https://github.com/google/leveldb/tree/main/doc (log_format.md,
//! table_format.md). If a later WebView2 stores localStorage differently,
//! nothing is found and the defaults stay.
//!
//! shortcut: block checksums are not verified, because every value is checked
//! again in `apply`; add crc32c if something unchecked is ever read from here.

use crate::prefs::{GameLayout, Prefs, SortMode, Theme, REFRESH_CHOICES, TEXT_STEPS};
use launchpilot_core::logic::IgnoredEntry;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Tauri 2 serves the app from this origin on Windows unless `useHttpsScheme` is set.
const ORIGIN: &[u8] = b"_http://tauri.localhost\0";
const LOG_BLOCK: usize = 32 * 1024;
const TABLE_MAGIC: u64 = 0xdb47_7524_8b80_fb57;
/// Far above what LevelDB writes; a damaged length must not reserve gigabytes.
const MAX_BLOCK: usize = 32 * 1024 * 1024;
/// Per file. LevelDB starts a new one after a few megabytes; larger ones are left out.
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// Raw key -> (sequence number, value; `None` = deleted). The highest number wins,
/// so an old file left over from a compaction can at most bring back a value that
/// was deleted since; the web app only ever overwrites its own.
type Found = HashMap<Vec<u8>, (u64, Option<Vec<u8>>)>;

fn profile_dir() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    local
        .is_absolute()
        .then(|| local.join(r"dev.mmedv.launchpilot\EBWebView\Default\Local Storage\leveldb"))
}

/// Fills what is still at its default in `p` with the web app's choice. Marks
/// `p` as done, unless the files could not be read: then the next start tries again.
pub fn import(p: &mut Prefs) {
    let Some(dir) = profile_dir() else { return };
    // Right after the update WebView2 may still be closing and hold or replace a file.
    for attempt in 1.. {
        match read(&dir) {
            Ok(web) => {
                apply(p, &web);
                p.web_imported = true;
                return;
            }
            Err(e) if attempt == 10 => {
                return launchpilot_core::log_crash(&format!("native: the web app's preferences could not be read: {e}"));
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// localStorage of the web app. Empty if there never was one.
fn read(dir: &Path) -> std::io::Result<HashMap<String, String>> {
    let files = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        files => files?,
    };
    let mut found = Found::new();
    for file in files {
        let path = file?.path();
        if std::fs::metadata(&path)?.len() > MAX_FILE {
            continue;
        }
        match path.extension().and_then(|e| e.to_str()) {
            Some("log") => read_log(&std::fs::read(&path)?, &mut found),
            // A damaged table ends the reading of that file only.
            Some("ldb" | "sst") => _ = read_table(&std::fs::read(&path)?, &mut found),
            _ => {}
        }
    }
    let text = |(key, (_, value)): (Vec<u8>, (u64, Option<Vec<u8>>))| Some((string(key.get(ORIGIN.len()..)?)?, string(&value?)?));
    Ok(found.into_iter().filter_map(text).collect())
}

/// Chromium's string encoding: 0 = UTF-16LE, 1 = Latin-1, then the text.
fn string(b: &[u8]) -> Option<String> {
    match b.split_first()? {
        (0, text) => {
            let units: Vec<u16> = text.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            String::from_utf16(&units).ok()
        }
        (1, text) => Some(text.iter().map(|b| *b as char).collect()),
        _ => None,
    }
}

fn keep(found: &mut Found, key: &[u8], seq: u64, value: Option<&[u8]>) {
    if key.starts_with(ORIGIN) && found.get(key).is_none_or(|(s, _)| *s <= seq) {
        found.insert(key.into(), (seq, value.map(Into::into)));
    }
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(head)
}

fn varint(b: &mut &[u8]) -> Option<usize> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = take(b, 1)?[0];
        v |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return usize::try_from(v).ok();
        }
    }
    None
}

fn u64_le(b: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(b.try_into().ok()?))
}

/// The write-ahead log. Its last record may be cut off when the app was killed.
fn read_log(file: &[u8], found: &mut Found) {
    let mut record = Vec::new();
    for mut block in file.chunks(LOG_BLOCK) {
        while let Some(head) = take(&mut block, 7) {
            let (len, kind) = (u16::from_le_bytes([head[4], head[5]]), head[6]);
            let Some(data) = take(&mut block, len.into()) else { break };
            match kind {
                1 | 2 => record = data.to_vec(),         // whole, first part
                3 | 4 => record.extend_from_slice(data), // middle, last part
                _ => break,
            }
            if kind == 1 || kind == 4 {
                _ = read_batch(&record, found);
            }
        }
    }
}

fn read_batch(mut b: &[u8], found: &mut Found) -> Option<()> {
    let first = u64_le(take(&mut b, 8)?)?;
    take(&mut b, 4)?; // how many
    for i in 0.. {
        let put = take(&mut b, 1)?[0] == 1;
        let n = varint(&mut b)?;
        let key = take(&mut b, n)?;
        let mut value = None;
        if put {
            let n = varint(&mut b)?;
            value = Some(take(&mut b, n)?);
        }
        keep(found, key, first.checked_add(i)?, value);
    }
    None
}

fn read_table(file: &[u8], found: &mut Found) -> Option<()> {
    let mut footer = file.get(file.len().checked_sub(48)?..)?;
    if u64_le(&footer[40..])? != TABLE_MAGIC {
        return None;
    }
    handle(&mut footer)?; // of the metaindex
    let index = block(file, handle(&mut footer)?)?;
    entries(&index, |_, mut at| {
        let data = block(file, handle(&mut at)?)?;
        entries(&data, |key, value| {
            let (key, tag) = key.split_at_checked(key.len().checked_sub(8)?)?;
            let tag = u64_le(tag)?;
            keep(found, key, tag >> 8, (tag & 0xff == 1).then_some(value));
            Some(())
        })
    })
}

/// Offset and size of a block.
fn handle(b: &mut &[u8]) -> Option<(usize, usize)> {
    Some((varint(b)?, varint(b)?))
}

fn block(file: &[u8], (at, size): (usize, usize)) -> Option<Vec<u8>> {
    let end = at.checked_add(size)?;
    let data = file.get(at..end)?;
    match file.get(end)? {
        0 => Some(data.to_vec()),
        1 if snap::raw::decompress_len(data).ok()? <= MAX_BLOCK => snap::raw::Decoder::new().decompress_vec(data).ok(),
        _ => None,
    }
}

/// Calls `each` with every key and value; a key only stores what differs from the last one.
fn entries(block: &[u8], mut each: impl FnMut(&[u8], &[u8]) -> Option<()>) -> Option<()> {
    let count_at = block.len().checked_sub(4)?;
    let restarts = u32::from_le_bytes(block[count_at..].try_into().ok()?) as usize;
    let mut b = &block[..count_at.checked_sub(restarts.checked_mul(4)?)?];
    let mut key = Vec::new();
    while !b.is_empty() {
        let (shared, own, len) = (varint(&mut b)?, varint(&mut b)?, varint(&mut b)?);
        key.truncate(shared);
        key.extend_from_slice(take(&mut b, own)?);
        each(&key, take(&mut b, len)?)?;
    }
    Some(())
}

/// Reads the values by the web app's own rules (src/main.ts). Anything else is ignored.
fn apply(p: &mut Prefs, web: &HashMap<String, String>) {
    let get = |key: &str| web.get(&format!("lp.{key}")).map(String::as_str);
    let json = |key: &str| get(key).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_default();
    let number = |key: &str, allowed: &[u32]| get(key)?.parse().ok().filter(|n| allowed.contains(n));
    let default = Prefs::default();
    let mut w = default.clone();

    w.theme = match get("theme") {
        Some("dark") => Theme::Dark,
        Some("light") => Theme::Light,
        _ => Theme::System,
    };
    w.refresh_minutes = number("refreshIntervalMinutes", &REFRESH_CHOICES).unwrap_or(w.refresh_minutes);
    w.text_pct = number("zoom", &TEXT_STEPS).unwrap_or(w.text_pct);
    if get("density") == Some("compact") {
        w.layout = GameLayout::List;
    }
    w.sort = get("sort")
        .and_then(|s| serde_json::from_value::<SortMode>(s.into()).ok())
        // The web app's own default, which it never stored.
        .unwrap_or(if web.is_empty() { default.sort } else { SortMode::Name });
    w.single_keys = get("singleKeys") != Some("0");
    w.intro_seen = get("onboardingSeen").is_some_and(|s| !s.is_empty());
    if let Value::Array(ids) = json("laneOrder") {
        w.lane_order = ids.iter().filter_map(|v| v.as_str().map(Into::into)).collect();
    }
    if let Value::Object(games) = json("ignored") {
        for (key, v) in games {
            // v0.9.1 stored just the label.
            if let Some(label) = v.as_str().or_else(|| v["label"].as_str()) {
                let (label, build) = (label.into(), v["build"].as_str().map(Into::into));
                w.ignored.insert(key, IgnoredEntry { label, build });
            }
        }
    }
    w.last_seen = serde_json::from_value(json("lastSeen")).ok();
    let quiet = json("quietHours");
    if let (Some(from), Some(to)) = (quiet["from"].as_str(), quiet["to"].as_str()) {
        (w.quiet_on, w.quiet_from, w.quiet_to) = (quiet["on"] == true, from.into(), to.into());
        w = w.sanitized(); // drops unreadable times
    }

    macro_rules! fill {
        ($($field:ident)*) => { $(if p.$field == default.$field { p.$field = w.$field; })* };
    }
    fill!(theme refresh_minutes text_pct layout sort lane_order ignored last_seen
          quiet_on quiet_from quiet_to single_keys intro_seen);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by headless Edge 159 from a page at http://tauri.localhost with
    /// made-up values, in two sessions: the first is the table (compressed), the
    /// second, which changes some of them, the log.
    const TABLE: &[u8] = include_bytes!("../tests/webview2-localstorage/000005.ldb");
    const LOG: &[u8] = include_bytes!("../tests/webview2-localstorage/000006.log");

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/webview2-localstorage")
    }

    #[test]
    fn a_real_webview_profile_is_taken_over_completely() {
        let web = read(&fixture()).unwrap();
        assert_eq!(web.len(), 12);
        let mut p = Prefs::default();
        apply(&mut p, &web);
        assert_eq!((p.theme, p.refresh_minutes, p.text_pct), (Theme::Dark, 15, 125));
        assert_eq!((p.layout, p.sort), (GameLayout::List, SortMode::LastPlayed));
        assert_eq!(p.lane_order, ["gog", "steam"]);
        assert_eq!((p.quiet_on, p.quiet_from.as_str(), p.quiet_to.as_str()), (true, "23:00", "07:30"));
        assert!(!p.single_keys && p.intro_seen);
        assert_eq!(p.ignored.len(), 40);
        assert_eq!(p.ignored["steam:1007"].label, "Žlté pondelok 原神"); // stored as UTF-16
        assert_eq!(p.ignored["steam:1007"].build.as_deref(), Some("5007"));
        assert_eq!(p.ignored["steam:1008"].build, None);
        let seen = p.last_seen.unwrap();
        assert_eq!((seen.at, seen.games.len()), (1_700_000_000_000, 60));
    }

    #[test]
    fn reading_changes_nothing_in_the_profile() {
        let state = || {
            let mut files: Vec<_> = std::fs::read_dir(fixture())
                .unwrap()
                .map(|f| f.unwrap())
                .map(|f| {
                    (
                        f.file_name(),
                        f.metadata().unwrap().modified().unwrap(),
                        std::fs::read(f.path()).unwrap(),
                    )
                })
                .collect();
            files.sort();
            files
        };
        let before = state();
        read(&fixture()).unwrap();
        assert_eq!(state(), before);
        assert!(read(&fixture().join("missing")).unwrap().is_empty());
    }

    #[test]
    fn choices_already_made_in_the_native_app_stay() {
        let mut p = Prefs {
            theme: Theme::Light,
            ..Default::default()
        };
        apply(&mut p, &read(&fixture()).unwrap());
        assert_eq!((p.theme, p.text_pct), (Theme::Light, 125));
    }

    #[test]
    fn values_the_web_app_would_not_accept_are_ignored() {
        let web = [
            ("theme", "pink"),
            ("refreshIntervalMinutes", "7"),
            ("zoom", "900"),
            ("sort", "price"),
            ("laneOrder", "{}"),
            ("lastSeen", r#"{"at":1}"#),
            ("quietHours", r#"{"on":true,"from":"25:00","to":"07:00"}"#),
            ("ignored", r#"{"steam:1":"Old form","steam:2":{"build":"5"},"steam:3":7}"#),
        ];
        let mut p = Prefs::default();
        apply(&mut p, &web.iter().map(|(k, v)| (format!("lp.{k}"), v.to_string())).collect());
        let old = std::mem::take(&mut p.ignored);
        let expected = Prefs {
            sort: SortMode::Name,
            ..Default::default()
        };
        assert_eq!(p, expected);
        assert_eq!(old.len(), 1);
        assert_eq!((old["steam:1"].label.as_str(), &old["steam:1"].build), ("Old form", &None));
    }

    #[test]
    fn someone_who_never_sorted_in_the_web_app_keeps_its_order_and_a_new_user_gets_ours() {
        for (web, sort) in [(&[("lp.theme", "dark")][..], SortMode::Name), (&[], SortMode::Status)] {
            let mut p = Prefs::default();
            apply(&mut p, &web.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            assert_eq!(p.sort, sort);
        }
    }

    #[test]
    fn a_file_far_too_large_is_left_out() {
        let dir = std::env::temp_dir().join(format!("lp-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("000006.log"), LOG).unwrap();
        let some = read(&dir).unwrap().len();
        let file = std::fs::OpenOptions::new().write(true).open(dir.join("000006.log")).unwrap();
        file.set_len(MAX_FILE + 1).unwrap();
        drop(file);
        assert!(some > 0 && read(&dir).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_record_split_over_log_blocks_is_joined_and_the_newest_value_wins() {
        let batch = |seq: u64, value: &[u8]| {
            let mut b = [&seq.to_le_bytes()[..], &1u32.to_le_bytes(), &[1]].concat();
            let key = [ORIGIN, b"\x01k"].concat();
            b.push(key.len() as u8);
            b.extend(key);
            let mut n = value.len();
            while n > 127 {
                b.push(n as u8 | 0x80);
                n >>= 7;
            }
            b.push(n as u8);
            b.extend(value);
            b
        };
        let part = |kind: u8, data: &[u8]| [&[0; 4][..], &(data.len() as u16).to_le_bytes(), &[kind], data].concat();
        let long = [&[1][..], &[b'x'; 80_000]].concat();
        let new = batch(5, &long);
        let room = LOG_BLOCK - 7;
        let mut log = part(2, &new[..room]);
        log.extend(part(3, &new[room..2 * room]));
        log.extend(part(4, &new[2 * room..]));
        log.extend(part(1, &batch(4, b"\x01old")));
        let mut found = Found::new();
        read_log(&log, &mut found);
        assert_eq!(found.into_values().collect::<Vec<_>>(), [(5, Some(long))]);
    }

    /// A panic would end the app at every start.
    #[test]
    fn damaged_files_never_panic() {
        for file in [TABLE, LOG] {
            for i in 0..file.len() {
                for bad in [0, 0x7f, 0xff] {
                    let mut f = file.to_vec();
                    f[i] = bad;
                    _ = read_table(&f, &mut Found::new());
                    read_log(&f, &mut Found::new());
                }
                _ = read_table(&file[..i], &mut Found::new());
                read_log(&file[..i], &mut Found::new());
            }
        }
    }
}
