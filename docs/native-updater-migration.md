# Design: updating existing users from the Tauri app to the native app

Status: the code of step 1 (`crates/launchpilot-native/src/updater.rs`,
`src/app/self_update.rs`), the packaging of step 2 and the takeover of the
preferences (`src/web_prefs.rs`) exist and are tested with generated keys and
fixtures only. No installer has been run, and nothing here is signed with the real
key or published. The VM test is [native-vm-test.md](native-vm-test.md). Facts are
tagged **[F]** file in this repo, **[P]** read in the source of
tauri-plugin-updater 2.14.1, **[T]** read in the source of tauri-cli 2.13.1 (the
version package-lock.json installs), **[C]** cited source (via
`.research/rust-rewrite.md`), **[U]** UNVERIFIED.

## Hard constraint

Every installed 0.9.x copy runs `tauri-plugin-updater`: it fetches
`https://github.com/vxkShelby/Launch-Pilot/releases/latest/download/latest.json`,
checks the minisign signature of the file named there against the public key in
`tauri.conf.json` `plugins.updater.pubkey`, and runs that NSIS setup with
`installMode: "passive"` and `/UPDATE` [F] `src-tauri/tauri.conf.json`,
`src-tauri/windows/hooks.nsh` header. Whatever the native build ships as must
therefore be:

1. an NSIS `-setup.exe` named in `latest.json` under `platforms.windows-x86_64`,
2. signed with the **same minisign key** (private half is the CI secret; the
   public half is `src-tauri/launchpilot-updater.key.pub` [F]),
3. installing to the **same directory** under the same product name and
   identifier (`LaunchPilot`, `dev.mmedv.launchpilot` [F]), replacing the same
   uninstaller registry entry, so it updates in place instead of installing a
   second copy,
4. honouring `/UPDATE` the same way: no data removal on update
   (`hooks.nsh` `NSIS_HOOK_POSTUNINSTALL` [F]),
5. signed with the release's version in the signature's trusted comment: since
   0.9.6 the Tauri app sets `requireSignedVersion: true` [F] and refuses a
   signature without it.

If any of these breaks, existing users are stranded on 0.9.x with no in-app way
forward.

## The build-time switch

`launchpilot-native` has one Cargo feature, `real-app`, off by default. It turns the
preview into the LaunchPilot that replaces the web app. No setting, argument or
environment variable does; `shell::REAL_APP` is the only thing the code asks:

| | preview | `--features real-app` |
|---|---|---|
| Window title, version label, exe properties | "(native preview)" | plain |
| "Start with Windows" Run value | `LaunchPilotNativePreview` | `LaunchPilot` |
| Tray and notification choices | `native-settings.json` | `settings.json`, the web app's |
| Other choices | `native-ui.json` | `ui.json`, web app's taken over once |
| Single-instance name | its own | its own |
| Installing updates | off, only tells | on |

Do not run such a build on a PC with the installed app: it shares its settings and
its Run value, and its updater installs whatever `latest.json` names. The toast
AppUserModelID is the installed app's in both builds, because Windows needs one
that a Start menu shortcut carries.

## Gates before any bridge release

The bridge is the release that moves 0.9.x users to the native exe. It cannot be
undone from our side: a user on a native build without a working updater has no
in-app way forward. All of these must be true, each shown on a VM snapshot and
not on the owner's machine, **before** a native installer is named in
`latest.json`:

1. **Native to native self-update works.** Native build N updates itself to N+1
   through its own updater (step 1 below), with a real signed pair served from a
   test endpoint. A design or unit tests alone do not pass this gate. The
   endpoint and the key are constants, so the VM needs a source change for this
   test, never a runtime option; revert it afterwards.
2. **`--minimized` works.** The kept Run value `"<exe>" --minimized` starts the
   native app with no window and no focus change when the tray icon is on, and
   with an unfocused window when it is off. The code is on this branch
   (`shell::run_without_window`); it has never been run on a desktop [U].
3. **Tray parity.** Users with `tray: true` keep a tray icon, close-to-tray, the
   menu, and the pending count in the tooltip. Code is on this branch, not run
   [U]. The menu has "Update all…" too; it only opens the confirmation. While
   Update all sends its requests, the taskbar button shows how many are done [U].
4. **The build is the real app**: made with `real-app`. `package-native.ps1` refuses
   to pack anything else.
5. **The exe has the Tauri app's file name**, `launchpilot.exe`, in the same
   directory. The Run value, the shortcuts and the installer's running-app check
   all go by that path [T] `installer.nsi`, `process.nsh`. `package-native.ps1` does
   this.
6. **0.9.x to native works**: a 0.9.x install updated with its own in-app
   updater ends up running the native exe, `%APPDATA%\LaunchPilot\settings.json`
   intact, one uninstall entry, no second copy.
7. The success criteria of `.research/rust-rewrite.md` section 5.

## Plan

### Step 1: the native app can update itself

Built and proven first, although no user has the native app yet (gate 1). The
code follows this section; the proof on a VM is still missing.

- Same `latest.json` URL and format, same public key. The key is a compile-time
  constant. No environment variable, setting, command-line flag or debug build
  changes the key or the URL, or skips a check.
- UI: same banner as today ("Update available", "Install & restart"); nothing
  is downloaded or installed without that click.

**Required checks, in this order.** Any failure means: nothing is run, the
downloaded bytes are dropped, the user sees one error line, and the app keeps
running. There is no fallback path.

1. `latest.json` is fetched over **https only** (`reqwest` `https_only(true)`,
   which also covers every redirect), with a timeout and a size cap (64 KiB).
2. `version` parses as semver and is **strictly newer** than the running
   version. Equal or older is "no update", with no override: there is no
   downgrade path.
3. `platforms.windows-x86_64` exists with a non-empty `url` and a non-empty
   `signature`. A missing or empty field is an error, never "unsigned but
   allowed". The `url` must be a file of this repository's own releases
   (`github.com/.../releases/download/`).
4. The installer is downloaded over https only, with a hard cap (32 MiB; the
   current installer is 2.7 MiB) enforced while reading, not only from
   `Content-Length`. The signature protects integrity, not memory.
5. The signature decodes: base64, then the minisign text [P] `verify_signature`.
   The minisign signature over the bytes in memory verifies against the
   embedded key (`minisign-verify`, the crate the plugin uses [C]).
6. Only after 5, the **trusted comment** is read (minisign's global signature
   covers it; before `verify` it is attacker-controlled). It must contain a
   `version:` field (tab-separated `key:value` pairs [P] `signed_version`).
   **Missing means refuse.**
7. That signed version must **equal** the announced version. `latest.json` is
   not signed, so without this check whoever can edit the release assets could
   serve an old, validly signed installer as "v9.9.9" (review r7 H1). The plugin
   does the same check [P] `verify_signed_version`, and makes it mandatory only
   with `requireSignedVersion`.

**Starting the file that was checked.** Between check and start, any process of
the same user could replace a file at a known path; if LaunchPilot runs elevated
that is a privilege escalation. The plugin has this gap: it closes the file
before starting it [P] `write_to_temp`. So:

- Verify in memory first. Then create a new, randomly named directory under
  `%TEMP%`; if it already exists, stop. Open that directory at once, itself and
  not what a link points to, without delete sharing; stop if it is a junction or
  another reparse point. **Keep this handle open** as long as the file's: the
  directory cannot be renamed, deleted or swapped for a junction meanwhile.
- Create the file in it with `create_new`; if it already exists, stop.
- Write, flush, then reopen for reading with a share mode that allows only
  other readers (`FILE_SHARE_READ`, no write, no delete). Read the bytes back
  through that handle, compare with the verified bytes, and **keep the handle
  open** until the installer process has been created. While it is open, Windows
  refuses to write, rename or delete the file.
- The write handle has to be closed first, because an image cannot be started
  a writable handle is open; the comparison is what covers that moment.
  [U: that ShellExecute starts a file held this way needs a test on a VM.]
- Start it with `ShellExecuteExW` and `SEE_MASK_NOASYNC`, so the call does not
  return, and the handles are not closed, while Windows still works on the start.
- Leftover directories of earlier updates are removed at the next start, only by
  their own exact name prefix, and never through a junction or symlink.

What this covers: the path that is started names the verified bytes from the
moment the file is locked and read back until the installer was started. What it
does not cover:

- **Files next to the installer.** Any process of the user can still add a DLL to
  the directory, and the installer may load it. Without elevation that process
  gains nothing it could not do anyway. Therefore the updater refuses to install
  while LaunchPilot runs elevated, or when it cannot tell.
- **Links above the directory.** If a folder in the path of `%TEMP%` is itself a
  junction, whoever may change that junction can point it elsewhere.

**Installer arguments**, the same as the plugin in passive mode [P]
`nsis_args`, `updater_parameters`: `/P /UPDATE /R /ARGS <current arguments>`.

| Flag | Meaning | Without it |
|---|---|---|
| `/P` | passive: progress window, no questions | full wizard |
| `/UPDATE` | update mode, `hooks.nsh` keeps user data | the data checkbox could apply |
| `/R` | start the app again afterwards | the app just disappears |
| `/ARGS …` | arguments for that start; must come last | `--minimized` is lost |

The arguments are escaped the way the plugin does
(`escape_nsis_current_exe_arg` [P]). The app exits only after ShellExecute
reported success; otherwise it keeps running and says so.

**Tests that must exist with the code**, none of which may start an installer. All
exist except the two marked *missing*:

- wrong key; one flipped byte; truncated file; missing, empty and undecodable
  signature; missing `windows-x86_64`;
- trusted comment without `version:`; signed version older than announced (the
  replay above); signed version equal but not newer than the running one;
- announced version older than, equal to, or not parseable as semver;
- `http://` URL; and an https URL that redirects to http (*missing*: needs a
  local TLS server; that `https_only` also refuses redirects was read in the
  source of reqwest 0.12.28, `redirect.rs`);
- body larger than the cap, with and without `Content-Length`;
- the exact argument string, with and without `--minimized`;
- a real `.sig` of a published release against its installer (fixture), so the
  format is checked against what CI produces and not only against our own signer
  (*missing*: no release files were downloaded for this). Our test signer makes
  legacy (not prehashed) minisign signatures; a public test pair of
  `minisign-verify` covers the prehashed kind, up to the version check.

`cargo-packager-updater` reads the same `latest.json` shape and uses minisign,
but its last release is from 2025-07 and compatibility with our key and `.sig`
files is [U]; prefer the small own implementation above.

### Step 2: the bridge release keeps Tauri's bundler

`tauri bundle` packs an already built `target\release\launchpilot.exe` and does not
check whose it is [T] `bundle.rs`. So `.github/scripts/package-native.ps1` builds
the native exe, puts it there under that name, and calls it with the web app's
`src-tauri/tauri.conf.json`. Template, `hooks.nsh`, product name, identifier,
publisher, install folder and uninstall key are then the released app's by
construction, and `/P`, `/S`, `/UPDATE`, `/R`, `/ARGS` are the template's own. Only
`webviewInstallMode` differs: the installer no longer downloads WebView2.

- With `/UPDATE` the template neither runs the old uninstaller nor touches
  shortcuts; it closes the app, overwrites the exe and rewrites the uninstall entry
  [T] `pages/reinstall.nsh`, `shortcuts.nsh`.
- `tauri bundle` writes the `.sig` itself and always puts `version:` into the
  trusted comment [T] `sign_updaters`. The script checks that and writes
  `latest.json` (the release notes still have to be filled in).
- The exe links the Visual C++ runtime statically (`build.rs`), as tauri-build does
  for the web app; the script refuses one that would need the DLL.
- The script hides the signing key from `cargo build`, so build scripts of
  dependencies cannot read it.
- `.github/workflows/native-package.yml` runs the script for a push to the branch
  `native-package` only, with a throwaway key.

`.github/workflows/release.yml` calls the script with the real key for a `v*` tag,
has `.github/scripts/latest-json.mjs` fill in `notes` and check `latest.json`, the
signature and the signed version by the rules of both updaters, and uploads the
three files to a **draft** release. So a tag builds the native app now. Nothing
reaches users before the draft is published by hand, and that needs every gate above.

tauri-action, used up to 0.9.7, wrote `api.github.com/.../assets/<id>` into `latest.json` [F: the
published 0.9.7]. Such an address answers with JSON unless the request says
`Accept: application/octet-stream`; the native updater refuses such an address. The script
writes the `github.com/.../releases/download/v<version>/<file>` address instead.

### What must not change

- Install directory, product name, identifier, uninstaller key.
- `hooks.nsh` behaviour (data folder removed only on a real uninstall with the
  box ticked, never on `/UPDATE`).
- The HKCU Run value name `LaunchPilot` (the preview uses another name, gate 4)
  and its quoted `"<exe>" --minimized`
  form (`launchpilot_core::shell::autostart`), so "Start with Windows" keeps
  working after the switch.
- `%APPDATA%\LaunchPilot\settings.json` (tray/notify opt-ins): the bridge
  release reads and writes the same file. Until then the preview uses its own
  `native-settings.json` next to it. Each app keeps its settings in memory, so
  with a shared file one would overwrite the other's change with an old copy.

### Preferences of the web app

The web app keeps them in WebView2's localStorage (`lp.*`). On its first start the
real app reads them from
`%LOCALAPPDATA%\dev.mmedv.launchpilot\EBWebView\Default\Local Storage\leveldb`
(`src/web_prefs.rs`): theme, text size, refresh interval, layout, sort, launcher
order, ignored updates, quiet hours, single-key shortcuts, "introduction seen" and the
last check. A user who never chose a sort keeps the web app's default, by name.
"Updates first" is not taken over: the native app has no such setting. The web app
has no hidden launchers, so there is nothing to take over for those.

Why not a last web release that exports a file: `latest.json` names only the newest
release, so everyone who does not start LaunchPilot between that release and the
bridge jumps over it and loses the choices. Reading works from every 0.9.x.

- Read-only: files are read into memory. LevelDB is never opened, since opening it
  writes. After a rollback the web app finds its choices unchanged.
- Checked with files written by Edge 159, the engine and version of the current
  WebView2 runtime; a compressed table and a log. An installed 0.9.x profile has
  the same folder and file types. Its contents were not read [U].
- If the files cannot be read, defaults apply, `crash.log` says so and the next
  start tries again; it fills only what is still at its default.
- Limit: Chromium may move localStorage to another format one day. If WebView2 does
  that before the bridge, nothing is found. Repeat part A of the VM test with the
  WebView2 version current at the release.

The WebView2 profile folder stays until an uninstall with the box ticked [F]
`hooks.nsh` comment.

### Rollback

Until the bridge is released, `latest.json` stays on the Tauri build. The native
installer is first published only as a separate, manually downloaded asset, so
trying it is a user's own choice; its own updater then needs its own
`latest-native.json`, or it would be offered the Tauri build.

After the bridge, publish the Tauri installer as a separate asset for at least
one release. A user can reinstall it over the native one (same directory and
keys). This is a stopgap and the release notes must say so: `latest.json` then
names the native installer, so the reinstalled Tauri app offers the native
version again at its next check. A real rollback for everyone means publishing a
**newer** version number whose installer contains the Tauri build; pointing
`latest.json` back at an older version does nothing, because both updaters refuse
anything that is not newer.

`latest.json` is switched only after the native build has met the success
criteria of `.research/rust-rewrite.md` section 5 for two of those separate
releases, as that document recommends.
