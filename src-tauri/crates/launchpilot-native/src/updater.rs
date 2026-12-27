//! LaunchPilot's own update: the checks and their order are those of
//! docs/native-updater-migration.md, step 1. Every failure is an error for the
//! caller to show; there is no fallback and nothing unverified is ever run.
//!
//! The endpoint and the key are constants. No setting, variable or argument
//! changes them or skips a check.
//!
//! UNVERIFIED: `start` has never run, no published release has been checked with
//! this code, and the redirect rule (https only) is reqwest's, not tested here.

use base64::Engine;
use launchpilot_core::shell::{is_elevated, refuse_elevated};
use minisign_verify::{PublicKey, Signature};
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

/// A preview only tells that there is a newer LaunchPilot: the installer named
/// in latest.json belongs to the installed app and would replace it.
pub const INSTALL_ENABLED: bool = crate::shell::REAL_APP;
const SWITCHED_OFF: &str = "installing is switched off in this build";

/// Both are the ones in tauri.conf.json (tested below).
const ENDPOINT: &str = "https://github.com/vxkShelby/Launch-Pilot/releases/latest/download/latest.json";
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDQyNDQ0NDdBRDRDRkRFQUUKUldTdTNzL1Vla1JFUXNjZ1R4MHcyVzZEQ3lZQnZDdEZtMVZpYkVPZ1YrbVQwQkhpSEhCWDhaYVIK";
const PLATFORM: &str = "windows-x86_64";

const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_INSTALLER: u64 = 32 * 1024 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);
const INSTALLER_TIMEOUT: Duration = Duration::from_secs(600);

/// Directories of this updater under %TEMP%; nothing else is ever cleaned up.
const DIR_PREFIX: &str = "LaunchPilot-native-update-";
const FILE_NAME: &str = "LaunchPilot-setup.exe";

/// A newer version as announced. Nothing in it is trusted yet: latest.json is not signed.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub url: String,
    pub signature: String,
}

/// (bytes so far, total if known)
pub type Progress<'a> = &'a dyn Fn(u64, Option<u64>);

/// Is there a newer LaunchPilot?
pub fn check() -> Result<Option<Release>, String> {
    let manifest = fetch(&client()?, ENDPOINT, MAX_MANIFEST, MANIFEST_TIMEOUT, &|_, _| {})?;
    newer_release(&manifest, &running())
}

/// Downloads, verifies and starts the installer. After `Ok` the app must exit.
pub fn install(release: &Release, progress: Progress) -> Result<(), String> {
    permitted(INSTALL_ENABLED, is_elevated())?;
    let bytes = download(&client()?, release, PUBLIC_KEY, progress)?;
    let staged = stage(&std::env::temp_dir(), &bytes)?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = start(&staged.path, &installer_args(&args));
    if started.is_err() {
        staged.discard();
    }
    started // on success the file stays locked up to here: the installer runs by now
}

/// Never elevated: any process of the user can put a DLL next to the installer,
/// and it would then be loaded with administrator rights.
fn permitted(enabled: bool, elevated: bool) -> Result<(), String> {
    if !enabled {
        return Err(SWITCHED_OFF.into());
    }
    refuse_elevated(elevated)
}

fn running() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("cargo checked it")
}

/// https only, redirects included.
fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .user_agent("LaunchPilot")
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

/// The body, or an error as soon as it is larger than `cap`, whatever the
/// server says about its length.
fn fetch(client: &Client, url: &str, cap: u64, timeout: Duration, progress: Progress) -> Result<Vec<u8>, String> {
    // The file itself, not a description of it.
    let sent = client.get(url).header("Accept", "application/octet-stream").timeout(timeout).send();
    let mut answer = sent.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    let total = answer.content_length();
    let too_large = || format!("the download is larger than {} KiB", cap / 1024);
    if total.is_some_and(|t| t > cap) {
        return Err(too_large());
    }
    let (mut body, mut chunk) = (Vec::new(), vec![0; 64 * 1024]);
    loop {
        let n = answer.read(&mut chunk).map_err(|e| format!("the download stopped: {e}"))?;
        if n == 0 {
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() as u64 > cap {
            return Err(too_large());
        }
        progress(body.len() as u64, total);
    }
}

fn parse_version(s: &str) -> Result<Version, String> {
    Version::parse(s.strip_prefix('v').unwrap_or(s)).map_err(|e| format!("\"{s}\" is not a version: {e}"))
}

/// latest.json is not signed: it may only name a file of this repository's own
/// releases, the address latest-json.mjs demands of every release. Parsed first,
/// so that `..` cannot lead to another repository.
fn is_our_download(url: &str) -> bool {
    let ours = ENDPOINT.replace("/latest/download/latest.json", "/download/");
    reqwest::Url::parse(url).is_ok_and(|u| u.as_str().starts_with(&ours))
}

/// `None` unless latest.json announces something strictly newer than `running`.
fn newer_release(manifest: &[u8], running: &Version) -> Result<Option<Release>, String> {
    #[derive(Deserialize)]
    struct Manifest {
        version: String,
        #[serde(default)]
        platforms: HashMap<String, Platform>,
    }
    #[derive(Deserialize)]
    struct Platform {
        #[serde(default)]
        url: String,
        #[serde(default)]
        signature: String,
    }
    let mut manifest: Manifest = serde_json::from_slice(manifest).map_err(|e| format!("latest.json: {e}"))?;
    let version = parse_version(&manifest.version)?;
    if !version.cmp_precedence(running).is_gt() {
        return Ok(None);
    }
    let platform = manifest.platforms.remove(PLATFORM);
    match platform.filter(|p| !p.url.is_empty() && !p.signature.is_empty()) {
        Some(p) if !is_our_download(&p.url) => Err("latest.json names an installer that is not on LaunchPilot's release page".into()),
        Some(Platform { url, signature }) => Ok(Some(Release { version, url, signature })),
        None => Err(format!("latest.json has no signed installer for {PLATFORM}")),
    }
}

/// The installer's bytes, verified.
fn download(client: &Client, release: &Release, key: &str, progress: Progress) -> Result<Vec<u8>, String> {
    let bytes = fetch(client, &release.url, MAX_INSTALLER, INSTALLER_TIMEOUT, progress)?;
    verify(&bytes, &release.signature, key, &release.version)?;
    Ok(bytes)
}

/// The signature must fit the bytes, and the version inside it must be the
/// announced one: otherwise an old signed installer could be served as a new one.
fn verify(bytes: &[u8], signature: &str, key: &str, announced: &Version) -> Result<(), String> {
    let text = |b64: &str| {
        let raw = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        String::from_utf8(raw).ok()
    };
    let key = text(key)
        .and_then(|k| PublicKey::decode(&k).ok())
        .ok_or("the built-in key is damaged")?;
    let signature = text(signature)
        .and_then(|s| Signature::decode(&s).ok())
        .ok_or("the signature is not readable")?;
    key.verify(bytes, &signature, true)
        .map_err(|e| format!("the signature does not match: {e}"))?;
    // Only now is the trusted comment known to come from the key's owner.
    let signed = signature.trusted_comment().split('\t').find_map(|f| f.strip_prefix("version:"));
    let signed = parse_version(signed.ok_or("the signature names no version")?)?;
    if signed != *announced {
        return Err(format!("the installer was signed as {signed}, not {announced}"));
    }
    Ok(())
}

/// A verified installer on disk. While this exists nobody can write, rename or
/// delete the file, or rename, delete or replace its directory, so `path` stays
/// the verified file. Not covered: other files (DLLs) can be added to the
/// directory, see `permitted`; and a junction further up in %TEMP%'s own path
/// can be pointed elsewhere by whoever may change it.
struct Staged {
    path: PathBuf,
    lock: File,
    dir: File,
}

impl Staged {
    fn discard(self) {
        drop(self.lock);
        drop(self.dir);
        if let Some(dir) = self.path.parent() {
            remove(dir);
        }
    }
}

/// Opens a file or directory itself, never what a junction or symlink points to
/// (that is an error), and lets others only do what `share` says meanwhile.
fn pin(path: &Path, share: u32) -> std::io::Result<File> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    let f = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if f.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("it is a link to another place"));
    }
    Ok(f)
}

fn pin_dir(dir: &Path) -> std::io::Result<File> {
    pin(dir, FILE_SHARE_READ | FILE_SHARE_WRITE)
}

/// Deletes one stored installer and its directory, and nothing else in there.
/// Leaves a link alone, with everything behind it.
fn remove(dir: &Path) {
    let Ok(pinned) = pin_dir(dir) else { return };
    let _ = std::fs::remove_file(dir.join(FILE_NAME));
    drop(pinned);
    let _ = std::fs::remove_dir(dir); // only if empty; of a link, only the link
}

/// At start: removes installers of earlier updates. One still in use stays.
pub fn clean_up(temp: &Path) {
    for entry in std::fs::read_dir(temp).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(DIR_PREFIX) {
            remove(&entry.path());
        }
    }
}

fn stage(temp: &Path, verified: &[u8]) -> Result<Staged, String> {
    let random = std::hash::RandomState::new().build_hasher().finish();
    let dir = temp.join(format!("{DIR_PREFIX}{random:016x}"));
    write_locked(&dir, verified).map_err(|e| format!("could not store the installer: {e}"))
}

fn write_locked(dir: &Path, verified: &[u8]) -> std::io::Result<Staged> {
    std::fs::create_dir(dir)?; // fails if it exists
    write_into(dir, verified)
}

fn write_into(dir: &Path, verified: &[u8]) -> std::io::Result<Staged> {
    let pinned = pin_dir(dir)?; // it may have been swapped for a link since
    let path = dir.join(FILE_NAME);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
    file.write_all(verified)?;
    file.sync_all()?;
    drop(file); // Windows starts no program that is open for writing
    let mut lock = pin(&path, FILE_SHARE_READ)?;
    // It was unlocked for a moment: read it back through the lock.
    let mut stored = Vec::new();
    lock.read_to_end(&mut stored)?;
    if stored != verified {
        return Err(std::io::Error::other("it changed while it was written"));
    }
    Ok(Staged { path, lock, dir: pinned })
}

/// Passive install in update mode, then start LaunchPilot again with `args`:
/// what tauri-plugin-updater 2.14.1 passes. /ARGS has to come last. Without
/// `--minimized` ("Start with Windows"): who asks for a restart wants to see it.
fn installer_args(args: &[String]) -> String {
    let mut s = String::from("/P /UPDATE /R /ARGS");
    for a in args.iter().filter(|a| *a != "--minimized") {
        s.push(' ');
        s.push_str(&escape(a));
    }
    s
}

/// The quoting of tauri-plugin-updater's `escape_nsis_current_exe_arg`: that of
/// Rust's std, and a `/` is quoted too so that NSIS does not take it for its own.
fn escape(arg: &str) -> String {
    let quote = arg.is_empty() || arg.contains([' ', '\t', '/']);
    let (mut out, mut backslashes) = (String::new(), 0);
    for c in arg.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        out.push(c);
    }
    if quote {
        out.push_str(&"\\".repeat(backslashes));
        return format!("\"{out}\"");
    }
    out
}

fn start(installer: &Path, args: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !INSTALL_ENABLED {
        return Err(SWITCHED_OFF.into());
    }
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file, args) = (wide("open".as_ref()), wide(installer.as_os_str()), wide(args.as_ref()));
    // SAFETY: a plain struct for which zero means "not used"; the strings are
    // NUL-terminated and outlive the call.
    let ok = unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC; // returns only when it is done with the file
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = args.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        ShellExecuteExW(&mut info)
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Windows did not start the installer: {}", std::io::Error::last_os_error()))
    }
}

#[cfg(test)]
mod tests {
    //! Keys and files are made here. Servers are on 127.0.0.1; nothing contacts
    //! GitHub and nothing calls `check`, `install` or `start`.
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::net::TcpListener;

    fn b64(bytes: impl AsRef<[u8]>) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    /// A throwaway minisign key.
    struct Signer(Ed25519KeyPair);

    impl Signer {
        fn new() -> Self {
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
            Signer(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
        }
        fn public(&self) -> String {
            let key = [b"Ed12345678", self.0.public_key().as_ref()].concat();
            b64(format!("untrusted comment: test key\n{}\n", b64(key)))
        }
        /// `comment`: the trusted comment.
        fn sign(&self, bytes: &[u8], comment: &str) -> String {
            let sig = self.0.sign(bytes);
            let global = self.0.sign(&[sig.as_ref(), comment.as_bytes()].concat());
            let first = b64([b"Ed12345678", sig.as_ref()].concat());
            b64(format!(
                "untrusted comment: test\n{first}\ntrusted comment: {comment}\n{}\n",
                b64(global)
            ))
        }
    }

    const COMMENT: &str = "timestamp:1700000000\tfile:LaunchPilot-setup.exe\tversion:9.9.9";

    #[test]
    fn endpoint_key_and_rules_are_the_released_apps() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert_eq!(updater["pubkey"], PUBLIC_KEY);
        assert_eq!(updater["endpoints"], serde_json::json!([ENDPOINT]));
        assert_eq!(updater["requireSignedVersion"], true);
        assert_eq!(updater["windows"]["installMode"], "passive");
        // Readable, and a stranger's signature is refused by it.
        let e = verify(b"x", &Signer::new().sign(b"x", COMMENT), PUBLIC_KEY, &v("9.9.9")).unwrap_err();
        assert!(e.contains("different key"), "{e}");
    }

    #[test]
    fn only_a_strictly_newer_version_with_a_signed_installer_is_an_update() {
        // As in the published latest.json of 0.10.2.
        const URL: &str = "https://github.com/vxkShelby/Launch-Pilot/releases/download/v0.10.2/LaunchPilot_0.10.2_x64-setup.exe";
        let json =
            |version: &str| format!(r#"{{"version":"{version}","platforms":{{"windows-x86_64":{{"url":"{URL}","signature":"s"}}}}}}"#);
        let ask = |json: &str| newer_release(json.as_bytes(), &v("0.9.7"));
        let found = ask(&json("v0.10.0")).unwrap().unwrap();
        assert_eq!((found.version, found.url.as_str()), (v("0.10.0"), URL));
        for old in ["0.9.7", "0.9.6", "0.9.7-beta.1", "0.9.7+build2"] {
            assert_eq!(ask(&json(old)), Ok(None), "{old}");
        }
        assert!(ask(&json("newest")).is_err());
        for broken in [
            "",
            "{}",
            r#"{"version":"1.0.0"}"#,
            r#"{"version":"1.0.0","platforms":{"linux-x86_64":{"url":"https://h/x","signature":"s"}}}"#,
            r#"{"version":"1.0.0","platforms":{"windows-x86_64":{"url":"https://h/x"}}}"#,
            r#"{"version":"1.0.0","platforms":{"windows-x86_64":{"url":"https://h/x","signature":""}}}"#,
            r#"{"version":"1.0.0","platforms":{"windows-x86_64":{"url":"","signature":"s"}}}"#,
        ] {
            assert!(ask(broken).is_err(), "{broken}");
        }
        for elsewhere in [
            "https://h/x.exe",
            "http://github.com/vxkShelby/Launch-Pilot/releases/download/v1/x.exe",
            "https://github.com/someone/else/releases/download/v1/x.exe",
            "https://github.com/vxkShelby/Launch-Pilot/releases/download/../../../../someone/else/releases/download/v1/x.exe",
            "https://github.com/vxkShelby/Launch-Pilot/releases/download/%2e%2e/%2e%2e/x.exe",
            "https://github.com@h/vxkShelby/Launch-Pilot/releases/download/v1/x.exe",
            "https://api.github.com/repos/vxkShelby/Launch-Pilot/releases/assets/929809875",
        ] {
            let e = ask(&json("1.0.0").replace(URL, elsewhere)).unwrap_err();
            assert!(e.contains("release page"), "{elsewhere}: {e}");
        }
    }

    #[test]
    fn only_the_exact_bytes_signed_for_the_announced_version_pass() {
        let (us, other) = (Signer::new(), Signer::new());
        let (bytes, key, announced) = (b"installer".as_slice(), us.public(), v("9.9.9"));
        let good = us.sign(bytes, COMMENT);
        let check = |bytes: &[u8], sig: &str| verify(bytes, sig, &key, &announced);
        assert_eq!(check(bytes, &good), Ok(()));
        assert_eq!(check(bytes, &us.sign(bytes, "version:v9.9.9")), Ok(()));

        let refused = |bytes: &[u8], sig: &str, why: &str| {
            let e = check(bytes, sig).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        refused(b"installeR", &good, "does not match");
        refused(b"installe", &good, "does not match");
        refused(b"", &good, "does not match");
        // The same key id, another key.
        refused(bytes, &other.sign(bytes, COMMENT), "does not match");
        for unreadable in ["", "%%%", &b64("not a signature"), &b64([0xff, 0xfe])] {
            refused(bytes, unreadable, "not readable");
        }
        // Validly signed, but an old release announced as a new one.
        refused(bytes, &us.sign(bytes, "timestamp:1\tversion:0.9.6"), "signed as 0.9.6");
        refused(bytes, &us.sign(bytes, "timestamp:1\tfile:x"), "names no version");
        refused(bytes, &us.sign(bytes, "version:new"), "is not a version");
        // The version edited after signing.
        let raw = base64::engine::general_purpose::STANDARD
            .decode(us.sign(bytes, "version:0.9.6"))
            .unwrap();
        let edited = String::from_utf8(raw).unwrap().replace("0.9.6", "9.9.9");
        refused(bytes, &b64(edited), "does not match");
    }

    /// The Tauri CLI hashes the file before signing; `Signer` does not. This public
    /// pair is from the tests of minisign-verify and names no version, so getting
    /// as far as that complaint means the signature itself was accepted.
    #[test]
    fn a_prehashed_signature_is_understood() {
        let key = b64("untrusted comment: k\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3");
        let sig = b64(concat!(
            "untrusted comment: signature from minisign secret key\n",
            "RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\n",
            "trusted comment: timestamp:1556193335\tfile:test\n",
            "y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==",
        ));
        assert!(verify(b"test", &sig, &key, &v("9.9.9")).unwrap_err().contains("names no version"));
        assert!(verify(b"Test", &sig, &key, &v("9.9.9")).unwrap_err().contains("does not match"));
    }

    /// Made with `tauri signer sign --app-version 9.9.9` (tauri-cli 2.13.1, the
    /// release's) and a throwaway key: the bundler signs with the same function.
    #[test]
    fn a_signature_of_the_tauri_cli_passes() {
        const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDM3REIxMDRFRjdERjlEMkUKUldRdW5kLzNUaERiTjh6ZGFTNHNZSWxseVBvMmpsdlJCZTZjbjdwWFBLZDhMSHdjVmo1VDR3cHgK";
        const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRdW5kLzNUaERiTjYzMnp1Wjl3S255WHZtWVF0UFNQMy9SUVBaYU1QZWduM2V1TmQ0Z1AreGJyUi9XVVBWdi92akpNc0hKcWNWM2U4QXd0RmJwaXRyY2NncXJWcEovWHdBPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MjE0MDQ3CWZpbGU6TGF1bmNoUGlsb3RfOS45LjlfeDY0LXNldHVwLmV4ZQl2ZXJzaW9uOjkuOS45CkF1UDZBYnlsNmJNYjR2ZzhHcVhTQzNwYm4rRWZyOXdObms2dzJybFRGdmRKVXZCdlJERCt1QThyYlB1Y2lENkJ4VGkrNUNOb3pNQjFTcGViTlhuMENRPT0K";
        assert_eq!(verify(b"installer", SIGNATURE, KEY, &v("9.9.9")), Ok(()));
        assert!(verify(b"installer", SIGNATURE, KEY, &v("9.9.8"))
            .unwrap_err()
            .contains("signed as 9.9.9"));
        assert!(verify(b"Installer", SIGNATURE, KEY, &v("9.9.9")).is_err());
    }

    /// Answers one request with `head` and `body`; returns its URL.
    fn serve(head: String, body: Vec<u8>) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            let mut request = [0; 4096];
            let n = s.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
            assert!(request.contains("accept: application/octet-stream"), "{request}"); // no answer
            let _ = s.write_all(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes());
            let _ = s.write_all(&body); // fails when the client stops at the cap
        });
        url
    }

    /// Only for the servers above, which have no certificate.
    fn plain() -> Client {
        Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn a_body_over_the_cap_is_refused_with_and_without_a_length() {
        let get = |head: &str, size: usize| {
            let url = serve(head.into(), vec![7; size]);
            fetch(&plain(), &url, 1000, Duration::from_secs(60), &|_, _| {})
        };
        assert_eq!(get("200 OK\r\nContent-Length: 1000", 1000).unwrap().len(), 1000);
        assert_eq!(get("200 OK", 1000).unwrap().len(), 1000);
        for head in ["200 OK\r\nContent-Length: 1001", "200 OK"] {
            assert!(get(head, 1001).unwrap_err().contains("larger than"), "{head}");
        }
        // Cut off before the promised length, and an error page.
        assert!(get("200 OK\r\nContent-Length: 1000", 10).is_err());
        assert!(get("404 Not Found\r\nContent-Length: 3", 3).is_err());
    }

    #[test]
    fn plain_http_is_refused_without_connecting() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/latest.json", server.local_addr().unwrap());
        assert!(fetch(&client().unwrap(), &url, 1000, Duration::from_secs(5), &|_, _| {}).is_err());
        assert_eq!(server.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn a_download_is_returned_only_if_it_verifies() {
        let us = Signer::new();
        let get = |served: &[u8]| {
            let release = Release {
                version: v("9.9.9"),
                url: serve(format!("200 OK\r\nContent-Length: {}", served.len()), served.into()),
                signature: us.sign(b"installer", COMMENT),
            };
            download(&plain(), &release, &us.public(), &|_, _| {})
        };
        assert_eq!(get(b"installer").unwrap(), b"installer");
        assert!(get(b"something else").is_err());
    }

    #[test]
    fn a_stored_installer_cannot_be_changed_and_only_our_directories_are_removed() {
        let temp = std::env::temp_dir().join(format!("lp-native-updater-test-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let mine = temp.join("someone else.txt");
        std::fs::write(&mine, "x").unwrap();

        let a = stage(&temp, b"installer").unwrap();
        assert!(std::fs::write(&a.path, "evil").is_err());
        assert!(std::fs::rename(&a.path, temp.join("moved")).is_err());
        assert!(std::fs::remove_file(&a.path).is_err());
        assert_eq!(std::fs::read(&a.path).unwrap(), b"installer");
        clean_up(&temp);
        assert!(a.path.exists(), "in use");
        // Never into a directory that is already there.
        assert!(write_locked(a.path.parent().unwrap(), b"y").is_err());
        let dir = a.path.parent().unwrap().to_owned();
        a.discard();
        assert!(!dir.exists());

        let b = stage(&temp, b"installer").unwrap();
        let dir = b.path.parent().unwrap().to_owned();
        drop(b);
        assert!(dir.exists());
        clean_up(&temp);
        assert!(!dir.exists() && mine.exists());
        std::fs::remove_file(&mine).unwrap();
        std::fs::remove_dir(&temp).unwrap();
    }

    /// A junction needs no special rights, unlike a symlink.
    fn junction(link: &Path, target: &Path) {
        let mut cmd = std::process::Command::new("cmd");
        let made = cmd.args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[test]
    fn a_junction_is_neither_written_into_nor_cleaned_up() {
        let temp = std::env::temp_dir().join(format!("lp-native-updater-links-{}", std::process::id()));
        let target = temp.join("target");
        std::fs::create_dir_all(&target).unwrap();
        // Swapped in after create_dir.
        let link = temp.join(format!("{DIR_PREFIX}0000"));
        junction(&link, &target);
        assert!(write_into(&link, b"installer").is_err());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        // Left by someone else, with a file of our name behind it.
        let theirs = target.join(FILE_NAME);
        std::fs::write(&theirs, "x").unwrap();
        clean_up(&temp);
        assert!(theirs.exists() && link.exists());
        std::fs::remove_dir(&link).unwrap(); // the junction only

        // A pinned directory cannot be moved out of the way for one.
        let (dir, moved) = (temp.join("dir"), temp.join("moved"));
        std::fs::create_dir(&dir).unwrap();
        let pinned = pin_dir(&dir).unwrap();
        assert!(std::fs::rename(&dir, &moved).is_err());
        assert!(std::fs::remove_dir(&dir).is_err());
        drop(pinned);
        std::fs::rename(&dir, &moved).unwrap();

        std::fs::remove_dir(&moved).unwrap();
        std::fs::remove_file(&theirs).unwrap();
        std::fs::remove_dir(&target).unwrap();
        std::fs::remove_dir(&temp).unwrap();
    }

    #[test]
    fn installing_needs_the_switch_and_no_administrator_rights() {
        assert!(permitted(true, false).is_ok());
        assert!(permitted(true, true).unwrap_err().contains("administrator"));
        assert_eq!(permitted(false, false).unwrap_err(), SWITCHED_OFF);
    }

    #[test]
    fn installer_arguments_are_the_tauri_updaters() {
        let args = |a: &[&str]| installer_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(args(&[]), "/P /UPDATE /R /ARGS");
        assert_eq!(args(&["--other"]), "/P /UPDATE /R /ARGS --other");
        // The restart after an update shows the window.
        assert_eq!(args(&["--minimized", "--other"]), "/P /UPDATE /R /ARGS --other");
        // Nothing passed on can become an NSIS switch of its own.
        assert_eq!(args(&["/S", "a b\\", "q\"", ""]), r#"/P /UPDATE /R /ARGS "/S" "a b\\" q\" """#);
    }

    #[cfg(not(feature = "real-app"))]
    #[test]
    fn this_build_cannot_install() {
        assert!(crate::app::Backend::real().install.is_none());
    }
}
