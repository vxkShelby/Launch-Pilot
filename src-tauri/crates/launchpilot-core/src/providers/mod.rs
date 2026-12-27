pub mod ageofthering;
pub mod battlenet;
pub mod ea;
pub mod epic;
pub mod gog;
pub mod prismlauncher;
pub mod riot;
pub mod rockstar;
pub mod steam;
mod trust;
pub mod ubisoft;
pub mod wargaming;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    UpToDate,
    UpdateAvailable,
    /// A download/install is actively in progress right now (observed via
    /// the launcher's own live log/state, not inferred) — distinct from
    /// UpdateAvailable, which means "pending, not yet started."
    Updating,
    #[default]
    Unknown,
}

/// One installed game/instance as sent to the frontend. Every optional field
/// serialises as `null` when the launcher has no real, verified source for it
/// (never a guessed/zero value). Which launcher fills which optional field:
///
/// | field                | populated by                                              |
/// |----------------------|-----------------------------------------------------------|
/// | `installed_build`    | Steam (buildid), Epic, GOG, EA, Battle.net, Wargaming, Prism, AotR |
/// | `size_bytes`         | Steam (SizeOnDisk), Epic (InstallSize), EA (EstimatedSize, approx.) |
/// | `last_updated`       | Steam only (LastUpdated, unix seconds)                    |
/// | `last_played`        | Steam (LastPlayed), Epic (GameUserSettings.ini), Battle.net (aggregate.json), PrismLauncher instances (lastLaunchTime) |
/// | `install_date`       | GOG only (INSTALLDATE, local time string)                 |
/// | `update_bytes_total`, `update_bytes_done`, `update_scheduled` | Steam only, and only while `status` is `update_available` / `updating` |
/// | `latest_build`       | Steam (TargetBuildID), GOG, Battle.net (VersionsName), only with a pending update |
///
/// Deliberately NOT populated (no verified source):
/// Battle.net / Ubisoft / Wargaming sizes (their Uninstall `EstimatedSize` is
/// empty on the reference machine); GOG size (the registry value there is an
/// installer stub, not the game size).
#[derive(Serialize, Clone, Default, Debug)]
pub struct Game {
    pub launcher: &'static str,
    pub id: String,
    pub name: String,
    pub installed_build: Option<String>,
    pub status: UpdateStatus,
    pub size_bytes: Option<u64>,
    /// Unix seconds the launcher last patched this game. Steam only.
    pub last_updated: Option<u64>,
    /// Unix seconds the game was last played, as its launcher wrote it.
    pub last_played: Option<u64>,
    /// GOG's `INSTALLDATE`, `YYYY-MM-DD HH:MM:SS` in the machine's local time.
    /// The string carries no timezone, so it is not converted to an epoch.
    pub install_date: Option<String>,
    /// Steam pending update: bytes to download (`BytesToDownload`); while it
    /// waits, without those already downloaded. Only set while the status is pending/updating.
    pub update_bytes_total: Option<u64>,
    /// Running update: bytes already downloaded. No provider sets it now: what
    /// Steam's manifest says is from when the update started.
    pub update_bytes_done: Option<u64>,
    /// Steam pending update: unix seconds Steam plans to start the update
    /// (`ScheduledAutoUpdate`); `null` when nothing is scheduled (0).
    pub update_scheduled: Option<u64>,
    /// What a pending update leads to, as text to show; never compare it with
    /// `installed_build`. Steam: a build id. Battle.net: a version. GOG: the
    /// version name, else the build id, plus the publish date when known
    /// ("1.16 (2018-03-13)"), because two builds can share a version name.
    pub latest_build: Option<String>,
    /// Steam only: `Playtime` from `userdata\<ActiveUser>\config\
    /// localconfig.vdf`. Unit INFERRED as minutes (CS2 on the reference
    /// machine: 41045 = 684 h as minutes, 11 h as seconds); no Valve document
    /// for this file was found.
    pub play_time_minutes: Option<u64>,
    /// Steam only: Workshop items whose `manifest` differs from
    /// `latest_manifest` in `steamapps\workshop\appworkshop_<appid>.acf`.
    /// `null` = no readable workshop file. The pending state was never
    /// observed (every item matched on the reference machine), so this is
    /// inferred from the key names; it never changes `status`.
    pub workshop_pending: Option<u32>,
    /// Steam only: Steam's own index calls this a tool or an application, so it
    /// is never the featured game. False = a game, or not known.
    pub not_a_game: bool,
    /// Steam only: title and unix seconds of the newest update post Steam has
    /// cached for this game. It can be old, and it is not said to be about the
    /// pending update: show it only with its date.
    pub cached_news: Option<(String, u64)>,
    /// Why `status` is what it is, when the provider can say (mostly why it
    /// is Unknown: "GitHub rate limit reached (HTTP 403)", ...). Plain text
    /// for a tooltip; omitted from the JSON when there is nothing to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
}

pub trait LauncherProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    /// Whether this launcher is installed on the machine.
    fn detect(&self) -> bool;
    fn list_games(&self) -> Result<Vec<Game>, String>;
    /// Something the user should know about an otherwise good list, e.g. why
    /// part of the library is not in it. No full paths. None = nothing to say.
    /// `games` is what `list_games` returned; for an empty list the text is
    /// shown as a failed check, so return only a reason for the emptiness.
    fn notice(&self, _games: &[Game]) -> Option<String> {
        None
    }
    /// Best-effort update trigger. Empty game_id targets the launcher itself
    /// rather than a specific game, for launchers without per-game deep links.
    fn trigger_update(&self, game_id: &str) -> Result<(), String>;
    /// Process image name(s) (as Windows Task Manager/tasklist would show
    /// them) that mean this launcher's client is currently running. Used
    /// only for a live running/not-running indicator, never for detection —
    /// a launcher can be installed but not running. Empty by default for
    /// providers where no exe name has been verified.
    fn process_names(&self) -> &'static [&'static str] {
        &[]
    }
    /// Overrides the generic process_names-based running check when a
    /// launcher needs more than "is the process alive" to answer honestly
    /// (e.g. Ubisoft Connect's upc.exe stays resident as a tray-only helper
    /// after the UI closes — its own command line real-signals this via a
    /// `-upc_desktop_mode` flag, verified live from this machine's own Task
    /// Manager). None means "no special-case check, use process_names."
    fn is_running(&self) -> Option<bool> {
        None
    }
    /// Real local path to this launcher's own client exe (or a registry
    /// DisplayIcon-style file), used only to pull its actual icon for
    /// display — never guessed/hardcoded to a value not backed by a
    /// registry read or a path this provider already resolves elsewhere.
    /// None means "no verified path available," not "no icon exists."
    fn icon_source(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Real local exe path to use for one specific game's icon (re-derived
    /// per request rather than cached in `Game`, so a payload with many
    /// games doesn't have to carry a path for every one of them up front).
    /// None means "no verified path for this game," not "no icon exists."
    fn game_icon_source(&self, _game_id: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// Folder (library root) that receives this game's update download, so
    /// the confirmation dialog can check free space on the right drive.
    /// None = not known for this launcher/game (no guess is made).
    fn install_root(&self, _game_id: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// Launch one specific game's own exe — spawns the exact same real
    /// local path `game_icon_source` already resolves for that game, never
    /// a separate heuristic. Err(_) by default for providers with no
    /// verified per-game exe path, same honesty rule as `game_icon_source`:
    /// no guessing a launch target that was never confirmed on disk.
    fn launch(&self, _game_id: &str) -> Result<(), String> {
        Err("launch not supported for this launcher".to_string())
    }
    /// Whether this provider overrides `launch()` with a real implementation.
    /// The authoritative answer to "can the frontend show a Launch button for
    /// this launcher" — false by default, true only for the providers that
    /// actually override `launch()` above. Exists so the frontend reads this
    /// off `ProviderResult` instead of hand-maintaining its own copy of which
    /// launchers support launching.
    fn supports_launch(&self) -> bool {
        false
    }
    /// Whether `trigger_update` honestly starts or opens an update flow for
    /// this launcher. False only where no verified update-only mechanism
    /// exists and the one known deep link would do something else (Epic: its
    /// only known per-game URI action starts the game).
    fn supports_update(&self) -> bool {
        true
    }
}

/// Ids spliced into a protocol URI (steam://, goggalaxy://,
/// com.epicgames.launcher://): ASCII alphanumerics, `_`, `-`, `.`, non-empty,
/// and not a bare run of dots. Stricter than the command-layer `is_safe_id`
/// on purpose — these ids are numeric/hex/slug in practice.
pub fn uri_safe_id(id: &str) -> Result<&str, String> {
    let ok =
        !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) && id.chars().any(|c| c != '.');
    if ok {
        Ok(id)
    } else {
        Err("invalid game id".to_string())
    }
}

/// Spawns a game/launcher executable with its own folder (or an explicit
/// `cwd`) as working directory — many games load assets relative to it and
/// fail or exit when started from LaunchPilot's directory. Refuses anything
/// that isn't an `.exe` (EA's `DisplayIcon` can point at an icon file).
///
/// Elevation: `CreateProcess` cannot start an exe whose manifest requires
/// administrator rights (OS error 740). In that case the same exe is handed
/// to `ShellExecuteW` with the plain "open" verb — exactly what an Explorer
/// double-click does: Windows shows its own UAC consent prompt and the user
/// decides. Never the "runas" verb, and nothing is elevated without that
/// prompt. A declined prompt comes back as a readable error.
///
/// Only for exe paths from an authoritative source (a launcher's own
/// registry value or config: GOG `exe`, EA `DisplayIcon`, launcher clients).
/// A path picked by `find_main_exe` goes through `spawn_guessed_exe`, which
/// never shows a UAC prompt.
pub fn spawn_exe(path: &std::path::Path, cwd: Option<&std::path::Path>) -> Result<(), String> {
    spawn(path, cwd, true)
}

/// `spawn_exe` for a heuristic launch target: an exe that needs admin rights
/// is NOT handed to the elevation prompt (the guess could be an installer or
/// a support tool), it fails with a readable error instead.
pub fn spawn_guessed_exe(path: &std::path::Path) -> Result<(), String> {
    spawn(path, None, false)
}

/// `spawn_guessed_exe` for a path another account on the PC could have planted
/// (a drive-root folder, a path from a ProgramData file): fixed drives only,
/// and the exe and its folder must pass the owner/permission check in
/// `trust.rs` (review R11 M1).
pub fn spawn_plantable_exe(path: &std::path::Path) -> Result<(), String> {
    if let Some(why) = not_fixed_reason(path) {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!(
            "{file} was not started: it {why}; this launcher is only started from a fixed drive"
        ));
    }
    // Start the resolved path, not `path`: a junction in `path` could be
    // pointed elsewhere after the check. The handle is held until the start.
    let (resolved, _held) = trust::check_exe(path)?;
    spawn_guessed_exe(&resolved)
}

fn spawn(path: &std::path::Path, cwd: Option<&std::path::Path>, allow_elevation: bool) -> Result<(), String> {
    // File name only in UI errors: the full path carries the Windows user name.
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("exe")) != Some(true) {
        return Err(format!("not an executable: {file}"));
    }
    // Absolute `X:\` on a local drive only: no relative name resolved through
    // the search path, no UNC share, no `\\?\` device path (review R11 L5).
    if let Some(why) = not_local_reason(path) {
        return Err(format!(
            "{file} was not started: it {why}; LaunchPilot starts programs from local drives only"
        ));
    }
    crate::shell::refuse_elevated(crate::shell::raised_by_uac())?;
    let dir = cwd.or_else(|| path.parent()).filter(|d| d.is_dir());
    let mut command = std::process::Command::new(path);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    match command.spawn() {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) && allow_elevation => {
            shell_execute(&path.to_string_lossy(), dir).map_err(|err| format!("{file} requires administrator rights: {err}"))
        }
        Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED) => Err(format!(
            "{file} requires administrator rights; it was picked by a guess, so LaunchPilot does not start it elevated. Start the game from its launcher"
        )),
        Err(e) => Err(redact_user_paths(&e.to_string())),
    }
}

/// Replaces the user-profile prefix (`C:\Users\<name>`) in a message for the
/// UI with `%USERPROFILE%`, so the account name does not end up in
/// screenshots and bug reports.
pub fn redact_user_paths(message: &str) -> String {
    match std::env::var("USERPROFILE") {
        Ok(profile) => redact_with(message, &profile),
        Err(_) => message.to_string(),
    }
}

/// Case-insensitive replacement of `profile`, in `\` and `/` spelling,
/// only where the match ends a path component: `C:\Users\max` is not replaced
/// inside `C:\Users\maxim\...` (review R4 L5).
fn redact_with(message: &str, profile: &str) -> String {
    let profile = profile.trim_end_matches(['\\', '/']);
    if profile.len() < 3 {
        return message.to_string();
    }
    let mut out = message.to_string();
    for p in [profile.to_string(), profile.replace('\\', "/")] {
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(found) = find_ci(rest, &p) {
            let after = &rest[found.end..];
            let continues_name = after.chars().next().is_some_and(|c| c.is_alphanumeric() || "_-.".contains(c));
            result.push_str(&rest[..found.start]);
            result.push_str(if continues_name { &rest[found] } else { "%USERPROFILE%" });
            rest = after;
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// First match of `needle`, compared char by char in lower case, so an account
/// name like `Émile` is found as `émile` too (review R11 L8). A range, because
/// the two spellings can differ in byte length.
fn find_ci(haystack: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    haystack.char_indices().find_map(|(start, _)| {
        let mut rest = haystack[start..].chars();
        needle
            .chars()
            .all(|n| rest.next().is_some_and(|h| h.to_lowercase().eq(n.to_lowercase())))
            .then(|| start..haystack.len() - rest.as_str().len())
    })
}

/// winerror.h ERROR_ELEVATION_REQUIRED.
const ERROR_ELEVATION_REQUIRED: i32 = 740;

/// Opens a launcher protocol URI (`steam://validate/730`, `uplay://`, ...)
/// with `ShellExecuteW` directly — no `powershell.exe`/`explorer.exe`
/// child, so it works where PowerShell is blocked by policy and does not
/// wait for a script host. Only what `uri_allowed` accepts; callers still
/// validate ids with `uri_safe_id`.
pub fn open_uri(uri: &str) -> Result<(), String> {
    if !uri_allowed(uri) {
        return Err(format!("refusing to open a malformed or unknown link: {uri:?}"));
    }
    shell_execute(uri, None).map_err(|e| format!("could not open {uri}: {e}"))
}

/// The launcher schemes LaunchPilot uses and nothing else (no `file://`,
/// `http://`, `C://`), made of `[A-Za-z0-9:/._-]` only (review R11 L4).
fn uri_allowed(uri: &str) -> bool {
    const SCHEMES: &[&str] = &["steam", "goggalaxy", "origin2", "uplay", "battlenet"];
    uri.split_once("://").is_some_and(|(scheme, _)| SCHEMES.contains(&scheme))
        && uri
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-'))
}

/// `ShellExecuteW(NULL, "open", target, NULL, dir, SW_SHOWNORMAL)`.
#[cfg(windows)]
fn shell_execute(target: &str, dir: Option<&std::path::Path>) -> Result<(), String> {
    crate::shell::refuse_elevated(crate::shell::raised_by_uac())?;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let verb = wide("open".as_ref());
    let file = wide(target.as_ref());
    let dir_w = dir.map(|d| wide(d.as_os_str()));
    // ShellExecute may hand off to shell extensions, which need COM on this
    // (pool) thread — Microsoft's ShellExecuteW remarks.
    let _com = ComGuard::init();
    // SAFETY: all strings are NUL-terminated UTF-16 that outlive the call;
    // null hwnd/parameters/directory are documented as allowed.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            dir_w.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(shell_execute_error(code))
    }
}

#[cfg(not(windows))]
fn shell_execute(_target: &str, _dir: Option<&std::path::Path>) -> Result<(), String> {
    Err("not supported on this platform".to_string())
}

/// ShellExecute return codes <= 32 (shellapi.h / winerror.h) as text.
fn shell_execute_error(code: isize) -> String {
    match code {
        0 | 8 => "out of memory or resources".to_string(),
        2 => "file not found".to_string(),
        3 => "path not found".to_string(),
        5 => "access denied (or the administrator prompt was declined)".to_string(),
        11 => "invalid executable".to_string(),
        26 => "sharing violation".to_string(),
        27 => "file association incomplete".to_string(),
        28..=30 => "the handling application did not respond".to_string(),
        31 => "no application is registered for this link (is the launcher installed?)".to_string(),
        32 => "DLL not found".to_string(),
        other => format!("ShellExecute error {other}"),
    }
}

/// RAII COM initialisation for the current thread (apartment-threaded, the
/// model the shell APIs expect). Only uninitialises if this call actually
/// added a reference (`S_OK`/`S_FALSE`); an already-initialised thread in a
/// different mode (`RPC_E_CHANGED_MODE`) is left alone.
#[cfg(windows)]
pub(crate) struct ComGuard(bool);

#[cfg(windows)]
impl ComGuard {
    pub(crate) fn init() -> Self {
        use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        // SAFETY: plain FFI call with a null reserved pointer, as documented.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
        ComGuard(hr >= 0)
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `init`.
            unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// Runs a console child with no window, collects stdout, and gives up after
/// `timeout`: the child is killed and `None` returned (callers report
/// Unknown). Also `None` if it cannot start or exits non-zero. Used for every
/// PowerShell query, which otherwise can hang for good (e.g. a stuck WMI
/// service under `Get-CimInstance`).
pub fn run_with_timeout(mut command: std::process::Command, timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    // Read on a thread so a chatty child can never block on a full pipe.
    let mut stdout = child.stdout.take()?;
    // Bytes + lossy decode: PowerShell 5.1 writes redirected output in the
    // OEM code page, and a non-UTF-8 byte must not turn the output into "".
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().ok()?;
                return status.success().then_some(out);
            }
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(25)),
            _ => {
                // Timed out (or try_wait failed): kill our own child and reap it.
                // The reader thread ends once the pipe closes; it is not joined.
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Windows PowerShell 5.1 by absolute path (`%SystemRoot%\System32\
/// WindowsPowerShell\v1.0\powershell.exe`) instead of a bare `powershell`,
/// which Windows resolves application-directory-first.
pub fn powershell_exe() -> std::path::PathBuf {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    std::path::PathBuf::from(system_root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

/// Local drive letters for finding a launcher by guessing its folder, fixed
/// drives first. One found on a removable drive is only shown, never started:
/// a USB stick can carry a planted `<drive>:\Folder\Launcher.exe` (review R11
/// M1), so the start goes through `spawn_plantable_exe`, which says so (R12 L5).
pub fn drive_letters_fixed_first() -> Vec<char> {
    let mut letters: Vec<char> = ('C'..='Z').filter(|d| drive_type_is_scannable(drive_type(*d))).collect();
    letters.sort_by_key(|d| drive_type(*d) != DRIVE_FIXED);
    letters
}

/// Why `path` is not on a local drive, to follow "it ..." in a message; `None`
/// if it is. Never contains the path itself (review R12 L4).
pub fn not_local_reason(path: &std::path::Path) -> Option<&'static str> {
    let text = path.to_string_lossy();
    let b = text.as_bytes();
    let slash = |i: usize| matches!(b.get(i), Some(b'\\' | b'/'));
    if slash(0) && slash(1) && !matches!(b.get(2), Some(b'?' | b'.')) {
        return Some("is on a network share");
    }
    if !(b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(1) == Some(&b':') && slash(2)) {
        return Some("has no plain drive path (like C:\\Folder)");
    }
    drive_problem(drive_type(b[0].to_ascii_uppercase() as char))
}

fn drive_problem(kind: u32) -> Option<&'static str> {
    match kind {
        k if drive_type_is_scannable(k) => None,
        1 => Some("is on a drive that is not connected"),
        4 => Some("is on a network drive"),
        5 => Some("is on a CD/DVD drive"),
        _ => Some("is on a drive of unknown type"),
    }
}

/// `not_local_reason`, and also a reason for a removable (or RAM) drive.
pub fn not_fixed_reason(path: &std::path::Path) -> Option<&'static str> {
    not_local_reason(path).or_else(|| (!path.to_str().is_some_and(is_fixed_drive_path)).then_some("is on a removable drive"))
}

/// `is_local_drive_path`, but fixed drives only.
pub fn is_fixed_drive_path(path: &str) -> bool {
    is_local_drive_path(path) && drive_type(path.as_bytes()[0].to_ascii_uppercase() as char) == DRIVE_FIXED
}

/// Largest external file (manifest, VDF, JSON, XML, log) read whole. A bigger
/// one is reported as unreadable instead of risking an allocation abort
/// (review R11 L2).
pub const MAX_EXTERNAL_FILE: u64 = 8 * 1024 * 1024;

/// `std::fs::read_to_string` for files other programs write, refusing files
/// over `MAX_EXTERNAL_FILE` with an `InvalidData` error, so every caller's
/// existing "unreadable" handling applies.
pub fn read_text_capped(path: impl AsRef<std::path::Path>) -> std::io::Result<String> {
    read_text_capped_at(path.as_ref(), MAX_EXTERNAL_FILE)
}

fn read_text_capped_at(path: &std::path::Path, max: u64) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut text = String::new();
    // take(max + 1) also bounds a file that grows after open.
    file.take(max + 1).read_to_string(&mut text)?;
    if text.len() as u64 > max {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file larger than {} MiB, not read", max / (1024 * 1024)),
        ));
    }
    Ok(text)
}

/// The body of a web answer, `None` if it breaks off, is over `MAX_EXTERNAL_FILE`
/// or takes over 10 s. The largest real answer measured (2026-12-27) was 1.3 MB:
/// every version of Fabric API from Modrinth, with changelogs LaunchPilot leaves out.
pub fn read_body(answer: reqwest::blocking::Response) -> Option<Vec<u8>> {
    read_body_at(answer, MAX_EXTERNAL_FILE, std::time::Duration::from_secs(10))
}

/// `limit`: the client's own timeout starts again with every read.
fn read_body_at(mut answer: impl std::io::Read, max: u64, limit: std::time::Duration) -> Option<Vec<u8>> {
    let started = std::time::Instant::now();
    let (mut body, mut chunk) = (Vec::new(), [0; 16 * 1024]);
    loop {
        let n = answer.read(&mut chunk).ok()?;
        if n == 0 {
            return Some(body);
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() as u64 > max || started.elapsed() > limit {
            return None;
        }
    }
}

/// True for an absolute `X:\...` / `X:/...` path on a fixed/removable/RAM
/// drive. UNC (`\\host\share`), device (`\\?\`), relative and network-drive
/// paths are false, so a path read from a file never triggers an SMB connect.
pub fn is_local_drive_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'\\' | b'/')
        && drive_type_is_scannable(drive_type(b[0].to_ascii_uppercase() as char))
}

#[cfg(windows)]
fn drive_type(letter: char) -> u32 {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) }
}

#[cfg(not(windows))]
fn drive_type(_letter: char) -> u32 {
    0
}

/// GetDriveType DRIVE_FIXED.
const DRIVE_FIXED: u32 = 3;

/// GetDriveType return codes (winbase.h): 0 UNKNOWN, 1 NO_ROOT_DIR,
/// 2 REMOVABLE, 3 FIXED, 4 REMOTE, 5 CDROM, 6 RAMDISK.
fn drive_type_is_scannable(kind: u32) -> bool {
    matches!(kind, 2 | 3 | 6)
}

/// Lower-cased image names of every running process, from the Win32
/// ToolHelp snapshot API. This replaced spawning `tasklist`, which took
/// 45-160 s per call on the reference machine (measured: `tasklist /FO CSV
/// /NH` 162 s vs. `Get-Process` 0.05 s) and, being shared behind one lock,
/// held every launcher's running-check — and so its whole result — for that
/// long. No child process, no console window. Empty = could not be read.
#[cfg(windows)]
fn snapshot_process_names() -> std::collections::HashSet<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    let mut names = std::collections::HashSet::new();
    // SAFETY: standard ToolHelp enumeration. `entry` is zero-initialised
    // with `dwSize` set as the API requires, and the snapshot handle is
    // closed before returning.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return names;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            names.insert(String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase());
            more = Process32NextW(snapshot, &mut entry);
        }
        // A list cut short by an error must not prove that something is not running.
        if GetLastError() != ERROR_NO_MORE_FILES {
            names.clear();
        }
        CloseHandle(snapshot);
    }
    names
}

#[cfg(not(windows))]
fn snapshot_process_names() -> std::collections::HashSet<String> {
    std::collections::HashSet::new()
}

/// Running process names for the per-launcher running indicator, cached for
/// two seconds so the concurrent `provider_data` calls of one refresh share
/// one snapshot. Plain process presence, not a window check: Ubisoft
/// Connect's tray-resident helper is handled separately (ubisoft.rs
/// `is_running`), and a window-visibility check was tried and reverted
/// because Steam minimized to tray looks identical to a closed client.
pub fn running_process_names() -> std::collections::HashSet<String> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    type Snapshot = Option<(Instant, std::collections::HashSet<String>)>;
    static CACHE: OnceLock<Mutex<Snapshot>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((fetched_at, names)) = guard.as_ref() {
        if fetched_at.elapsed() < Duration::from_secs(2) {
            return names.clone();
        }
    }

    let names = snapshot_process_names();
    *guard = Some((Instant::now(), names.clone()));
    names
}

/// One blocking HTTP client for the whole process (Battle.net and GOG; Prism
/// keeps its own 10 s client). Building one per call cost a runtime-thread
/// start and an unbounded join each time and threw away the open connection
/// (research report R4). 2 s connect / 4 s request timeout, as before. Never
/// dropped, so its runtime is never joined; first use is on a blocking
/// thread (`spawn_blocking`), never inside an async context.
pub fn http_client() -> Option<&'static reqwest::blocking::Client> {
    static CLIENT: std::sync::OnceLock<Option<reqwest::blocking::Client>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(2))
                .timeout(std::time::Duration::from_secs(4))
                .build()
                .ok()
        })
        .as_ref()
}

/// Disclosed heuristic shared by providers that know a game's install
/// folder but not its exact main exe (Steam's manifest gives an installdir,
/// never a launch exe; native Ubisoft installs are the same) — prefers an
/// exe whose filename matches the folder name (the common convention for
/// single-exe games), falling back to the largest top-level .exe, skipping
/// known non-game utility exes. Not exact for every multi-exe install, but
/// it's still a real local file's real icon, not a guess at what the icon
/// looks like.
pub fn find_main_exe(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let folder_name = dir.file_name()?.to_str()?.to_ascii_lowercase();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };
    const SKIP_PREFIXES: &[&str] = &[
        "unins",
        "vc_redist",
        "dxwebsetup",
        "dotnetfx",
        "directx",
        "setup",
        "install",
        "ubisoftconnectinstaller",
        "crashreport",
    ];

    let mut candidates: Vec<(std::path::PathBuf, u64)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("exe")) != Some(true) {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if SKIP_PREFIXES.iter().any(|p| stem.starts_with(p)) {
            continue;
        }
        if stem == folder_name {
            return Some(path);
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        candidates.push((path, size));
    }
    candidates.into_iter().max_by_key(|(_, size)| *size).map(|(path, _)| path)
}

/// True if `path` exists and was last modified within `window` of now — the
/// "is it actively streaming bytes right now" recency check shared by
/// epic.rs (a staging-folder file) and ea.rs (a per-component .tmp file),
/// each of which independently implemented this same predicate over their
/// own, differently-shaped directory scan.
pub fn is_recently_modified(path: &std::path::Path, window: std::time::Duration) -> bool {
    let now = std::time::SystemTime::now();
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age < window))
}

pub fn all_providers() -> Vec<Box<dyn LauncherProvider>> {
    vec![
        Box::new(steam::SteamProvider),
        Box::new(epic::EpicProvider),
        Box::new(gog::GogProvider),
        Box::new(ea::EaProvider),
        Box::new(ubisoft::UbisoftProvider),
        Box::new(battlenet::BattleNetProvider),
        Box::new(riot::RiotProvider),
        Box::new(rockstar::RockstarProvider),
        Box::new(prismlauncher::PrismLauncherProvider),
        Box::new(wargaming::WargamingProvider),
        Box::new(ageofthering::AgeOfTheRingProvider),
    ]
}

#[cfg(test)]
mod tests {
    use super::{drive_type_is_scannable, find_main_exe, spawn_exe, uri_safe_id};
    use std::fs;
    use std::path::PathBuf;

    /// A fresh, uniquely-named directory under the OS temp dir — no
    /// `tempfile` crate needed, `std::env::temp_dir()` plus a name unique to
    /// this test (and the process, so parallel `cargo test` runs never
    /// collide) is enough. Caller is responsible for removing it; tests here
    /// clean up at the end rather than via a drop guard, which is good
    /// enough for a local/CI-only test that isn't touching production paths.
    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn skips_unins_prefixed_exe_and_falls_back_to_largest() {
        let dir = make_temp_dir("skip_prefix");
        // Bigger than the real game exe, to prove the prefix skip actually
        // excludes it rather than it just losing on size.
        fs::write(dir.join("unins000.exe"), vec![0u8; 5000]).unwrap();
        fs::write(dir.join("MyGame.exe"), vec![0u8; 100]).unwrap();

        let result = find_main_exe(&dir);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Some(dir.join("MyGame.exe")));
    }

    #[test]
    fn prefers_exe_matching_folder_name_over_a_larger_file() {
        let dir = make_temp_dir("CoolGame");
        let folder_name = dir.file_name().unwrap().to_str().unwrap().to_string();
        fs::write(dir.join(format!("{folder_name}.exe")), vec![0u8; 10]).unwrap();
        fs::write(dir.join("other.exe"), vec![0u8; 99999]).unwrap();

        let result = find_main_exe(&dir);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Some(dir.join(format!("{folder_name}.exe"))));
    }

    #[test]
    fn falls_back_to_largest_exe_when_nothing_matches() {
        let dir = make_temp_dir("largest_fallback");
        fs::write(dir.join("small.exe"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("biggest.exe"), vec![0u8; 500]).unwrap();
        fs::write(dir.join("medium.exe"), vec![0u8; 100]).unwrap();

        let result = find_main_exe(&dir);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Some(dir.join("biggest.exe")));
    }

    #[test]
    fn network_cdrom_and_missing_drives_are_not_scanned() {
        assert!(drive_type_is_scannable(3)); // FIXED
        assert!(drive_type_is_scannable(2)); // REMOVABLE
        assert!(!drive_type_is_scannable(4)); // REMOTE (mapped network drive)
        assert!(!drive_type_is_scannable(5)); // CDROM
        assert!(!drive_type_is_scannable(1)); // NO_ROOT_DIR
        assert!(!drive_type_is_scannable(0)); // UNKNOWN
    }

    #[test]
    fn uri_safe_id_accepts_real_id_shapes_and_rejects_the_rest() {
        for ok in ["730", "0449f415f5404df093b8d67c31940024", "FabPlugin_5.8", "steam-123"] {
            assert_eq!(uri_safe_id(ok), Ok(ok));
        }
        for bad in ["", ".", "..", "a b", "a/b", "a?x=1", "a#b", "a%20b", "a&b", "a\\b", "a\0b"] {
            assert!(uri_safe_id(bad).is_err(), "expected {bad:?} to be rejected");
        }
    }

    #[cfg(windows)]
    #[test]
    fn process_snapshot_contains_this_test_process() {
        let me = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        assert!(super::snapshot_process_names().contains(&me), "{me} not in snapshot");
    }

    #[test]
    fn spawn_exe_refuses_non_exe_targets() {
        let err = spawn_exe(std::path::Path::new("C:\\x\\game.ico"), None).unwrap_err();
        assert!(err.contains("not an executable"), "{err}");
    }

    #[test]
    fn open_uri_rejects_malformed_targets_before_shell_execute() {
        for bad in [
            "",
            "steam",
            "C:\\x\\a.exe",
            "://x",
            "steam://a b",
            "steam://x?y=1",
            "steam://x&calc",
            "st eam://x",
            "file://..\\x",
            "file://host/a.exe",
            "C://x/a.exe",
            "http://example.com",
            "ms-settings://x",
            "STEAM://validate/730",
        ] {
            assert!(super::open_uri(bad).unwrap_err().contains("malformed"), "{bad:?}");
        }
    }

    #[test]
    fn every_uri_the_providers_open_is_allowed() {
        for ok in [
            "steam://validate/730",
            "steam://rungameid/730",
            "goggalaxy://openGameView/1207658762",
            "origin2://",
            "uplay://",
            "battlenet://",
        ] {
            assert!(super::uri_allowed(ok), "{ok}");
        }
    }

    #[test]
    fn plantable_exe_must_be_on_a_fixed_drive() {
        for bad in ["\\\\host\\share\\a.exe", "rel\\a.exe", "C:rel.exe"] {
            let err = super::spawn_plantable_exe(std::path::Path::new(bad)).unwrap_err();
            assert!(err.contains(" was not started: it "), "{bad:?}: {err}");
            assert!(err.ends_with("only started from a fixed drive"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn redaction_handles_non_ascii_profile_names() {
        let r = |m: &str| super::redact_with(m, "C:\\Users\\Émile");
        assert_eq!(r("c:\\users\\émile\\x"), "%USERPROFILE%\\x");
        assert_eq!(r("C:/USERS/ÉMILE/x"), "%USERPROFILE%/x");
        assert_eq!(r("C:\\Users\\Émilie\\x"), "C:\\Users\\Émilie\\x");
        assert_eq!(r("préfixe C:\\Users\\Émile"), "préfixe %USERPROFILE%");
    }

    #[test]
    fn shell_execute_errors_are_readable() {
        assert!(super::shell_execute_error(31).contains("no application is registered"));
        assert!(super::shell_execute_error(5).contains("declined"));
        assert_eq!(super::shell_execute_error(99), "ShellExecute error 99");
    }

    #[cfg(windows)]
    #[test]
    fn run_with_timeout_returns_output_of_a_quick_command() {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "echo hello"]);
        let out = super::run_with_timeout(c, std::time::Duration::from_secs(10));
        assert_eq!(out.as_deref().map(str::trim), Some("hello"));
    }

    #[cfg(windows)]
    #[test]
    fn run_with_timeout_kills_a_hung_command() {
        // ~30 s of pings; must be cut off after 300 ms and killed.
        let mut c = std::process::Command::new("ping");
        c.args(["-n", "30", "127.0.0.1"]);
        let started = std::time::Instant::now();
        assert_eq!(super::run_with_timeout(c, std::time::Duration::from_millis(300)), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[cfg(windows)]
    #[test]
    fn run_with_timeout_keeps_non_utf8_output() {
        // 0xE9 in a single-byte code page: not valid UTF-8 on its own.
        let dir = make_temp_dir("non_utf8");
        let file = dir.join("bytes.txt");
        fs::write(&file, b"caf\xe9 -upc_desktop_mode\r\n").unwrap();
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("type").arg(&file);
        let out = super::run_with_timeout(c, std::time::Duration::from_secs(10));
        fs::remove_dir_all(&dir).unwrap();
        assert!(out.is_some_and(|s| s.contains("-upc_desktop_mode")));
    }

    #[test]
    fn user_profile_is_redacted_case_insensitively_in_both_slash_styles() {
        let r = |m: &str| super::redact_with(m, "C:\\Users\\Alice\\");
        assert_eq!(r("c:\\users\\alice\\Games\\x.exe failed"), "%USERPROFILE%\\Games\\x.exe failed");
        assert_eq!(
            r("C:/Users/Alice/a and C:\\Users\\Alice\\b"),
            "%USERPROFILE%/a and %USERPROFILE%\\b"
        );
        assert_eq!(r("D:\\Games\\x.exe"), "D:\\Games\\x.exe");
        assert_eq!(super::redact_with("C:\\x", ""), "C:\\x");
    }

    #[test]
    fn redaction_stops_at_a_path_boundary() {
        let r = |m: &str| super::redact_with(m, "C:\\Users\\max");
        assert_eq!(r("C:\\Users\\maxim\\SteamLibrary\\x"), "C:\\Users\\maxim\\SteamLibrary\\x");
        assert_eq!(r("C:\\Users\\max.old\\x"), "C:\\Users\\max.old\\x");
        assert_eq!(r("C:\\Users\\max"), "%USERPROFILE%");
        assert_eq!(
            r("\"C:\\Users\\max\": denied; C:\\Users\\maxim"),
            "\"%USERPROFILE%\": denied; C:\\Users\\maxim"
        );
    }

    #[test]
    fn setup_and_installer_exes_are_never_the_guessed_main_exe() {
        let dir = make_temp_dir("setup_skip");
        fs::write(dir.join("Setup.exe"), vec![0u8; 5000]).unwrap();
        fs::write(dir.join("UbisoftConnectInstaller.exe"), vec![0u8; 5000]).unwrap();
        fs::write(dir.join("Game.exe"), vec![0u8; 10]).unwrap();
        let result = find_main_exe(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Some(dir.join("Game.exe")));
    }

    #[test]
    fn spawn_refuses_relative_unc_and_device_paths() {
        // Rejected before Command::new, so nothing is started.
        for bad in [
            "cmd.exe",
            "rel\\a.exe",
            "\\\\host\\share\\a.exe",
            "\\\\?\\C:\\a.exe",
            "C:rel.exe",
            "//host/share/a.exe",
        ] {
            let err = spawn_exe(std::path::Path::new(bad), None).unwrap_err();
            assert!(err.contains("local drives only"), "{bad:?}: {err}");
            let err = super::spawn_guessed_exe(std::path::Path::new(bad)).unwrap_err();
            assert!(err.contains("local drives only"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn exe_discovery_uses_fixed_drives_only() {
        assert_eq!(super::DRIVE_FIXED, 3);
        // Read-only scans still include removable (2) and RAM (6) drives.
        assert!(drive_type_is_scannable(2) && drive_type_is_scannable(6));
        for bad in ["\\\\host\\share\\a.exe", "rel\\a.exe", "C:rel.exe", ""] {
            assert!(!super::is_fixed_drive_path(bad), "{bad:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn system_drive_counts_as_fixed() {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let letter = sys.chars().next().unwrap().to_ascii_uppercase();
        assert!(super::drive_letters_fixed_first().contains(&letter));
        assert_eq!(super::not_fixed_reason(std::path::Path::new(&format!("{sys}\\x.exe"))), None);
        assert!(super::is_fixed_drive_path(&format!("{sys}\\Windows\\notepad.exe")));
    }

    #[test]
    fn read_text_capped_refuses_oversized_files() {
        let dir = make_temp_dir("capped_read");
        let file = dir.join("ten.txt");
        fs::write(&file, "0123456789").unwrap();
        let fits = super::read_text_capped_at(&file, 100).ok();
        let exact = super::read_text_capped_at(&file, 10).ok();
        let over = super::read_text_capped_at(&file, 5).unwrap_err();
        let missing = super::read_text_capped(dir.join("missing.txt")).is_err();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(fits.as_deref(), Some("0123456789"));
        assert_eq!(exact.as_deref(), Some("0123456789"));
        assert_eq!(over.kind(), std::io::ErrorKind::InvalidData);
        assert!(missing);
    }

    #[test]
    fn a_web_answer_over_the_cap_or_the_time_is_refused() {
        use std::time::Duration;
        let long = Duration::from_secs(60);
        assert_eq!(
            super::read_body_at(&b"0123456789"[..], 10, long).as_deref(),
            Some(&b"0123456789"[..])
        );
        assert_eq!(super::read_body_at(&b"0123456789"[..], 9, long), None);
        assert_eq!(super::read_body_at(std::io::repeat(7), 100_000, long), None, "endless");
        assert_eq!(
            super::read_body_at(std::io::repeat(7), u64::MAX, Duration::from_millis(20)),
            None,
            "slow"
        );
    }

    /// Only meaningful in an elevated test run (CI is one). where.exe prints its
    /// usage and ends, should the refusal ever be missing.
    #[test]
    fn nothing_is_started_while_elevated() {
        if !crate::shell::raised_by_uac() {
            return;
        }
        let exe = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32\\where.exe");
        for r in [
            spawn_exe(&exe, None),
            super::spawn_guessed_exe(&exe),
            super::shell_execute(&exe.to_string_lossy(), None),
        ] {
            assert!(r.unwrap_err().contains("start it normally"));
        }
    }

    #[test]
    fn refused_locations_say_why_without_the_path() {
        let why = |p: &str| super::not_local_reason(std::path::Path::new(p));
        assert_eq!(why("\\\\host\\share\\a.exe"), Some("is on a network share"));
        assert_eq!(why("//host/share/a.exe"), Some("is on a network share"));
        for bad in ["cmd.exe", "", "C:rel.exe", "\\\\?\\C:\\a.exe", "\\\\.\\C:\\a.exe"] {
            assert!(why(bad).unwrap().starts_with("has no plain drive path"), "{bad:?}");
        }
        assert_eq!(super::drive_problem(4), Some("is on a network drive"));
        assert_eq!(super::drive_problem(1), Some("is on a drive that is not connected"));
        assert!([2, 3, 6].iter().all(|k| super::drive_problem(*k).is_none()));
        let err = spawn_exe(std::path::Path::new("\\\\host\\share\\someone\\game.exe"), None).unwrap_err();
        assert_eq!(
            err,
            "game.exe was not started: it is on a network share; LaunchPilot starts programs from local drives only"
        );
    }

    #[test]
    fn spawn_errors_show_the_file_name_not_the_full_path() {
        let err = spawn_exe(std::path::Path::new("C:\\Users\\someone\\game.ico"), None).unwrap_err();
        assert_eq!(err, "not an executable: game.ico");
    }

    #[test]
    fn empty_directory_returns_none() {
        let dir = make_temp_dir("empty_dir");

        let result = find_main_exe(&dir);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, None);
    }
}
