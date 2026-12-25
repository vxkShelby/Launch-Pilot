# Design: updating existing users from the Tauri app to the native app

Status: branch `native-rust`. The code of step 1 exists
(`crates/launchpilot-native/src/updater.rs`, `src/app/self_update.rs`) and is
tested with generated keys only. It has never installed anything, and nothing
here is signed or published. Steps 2 and later are design only. Facts are tagged **[F]**
file in this repo, **[P]** read in the source of tauri-plugin-updater 2.14.1,
**[C]** cited source (via `.research/rust-rewrite.md`), **[U]** UNVERIFIED.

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

`launchpilot-native` has a Cargo feature, `self-install`, that is off by default.
Without it the app checks `latest.json` and says that a newer LaunchPilot exists,
but the "Install & restart" button is disabled, and `updater::install` and
`updater::start` return an error first thing. No setting, argument or environment
variable turns it on; only a build does:

    cargo build --release -p launchpilot-native --features self-install

Do not run such a build on a PC with the installed app before the bridge release:
`latest.json` names the Tauri installer, which would update the installed app in
place and start that one, not the preview. The bridge release has to be built with
the feature.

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
   [U]. The menu has "Update all…" too; it only opens the confirmation. Known
   gap: no progress on the taskbar button while Update all sends its requests.
4. **The preview ids are switched** in `crates/launchpilot-native/src/shell.rs`:
   `RUN_VALUE` becomes `launchpilot_core::shell::APP_NAME`, or "Start with
   Windows" is lost for every updated user. `SETTINGS_FILE` becomes
   `settings.json`, or users lose their tray and notification choices. The
   instance name, the window title and the version label drop their "preview"
   part, and the two privacy texts in `app/dialogs.rs` (Settings, introduction)
   must say that the app downloads its own update after a click on Install
   (today: that this preview only tells about one). The toast
   AppUserModelID already is the installed app's: Windows needs one that a Start
   menu shortcut carries. Until the bridge, preview toasts are therefore listed
   under the installed app and follow its Windows notification setting.
5. **The exe has the Tauri app's file name** in the same directory. The Run
   value, the Start menu shortcut and the installer's running-app check all go
   by that path [U: the last one is from the NSIS template, not re-read here].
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
   allowed".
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

Only after every gate above is met.

The cheapest way to meet constraints 1 to 5 is to keep `tauri-cli`'s NSIS
bundler for the first native releases and only swap the binary it packs:

- `tauri build` builds the `launchpilot` crate. Point the bundle at the native
  exe instead: either make `launchpilot-native` the crate tauri-cli builds
  (rename its bin to `launchpilot` and keep a minimal `tauri.conf.json` with
  `bundle` + `plugins.updater` only) or post-process the bundle with
  `bundle.windows.nsis.template` [U: neither was tried; tauri-cli may require
  the tauri crate as the main binary, in which case use step 2b].
- 2b, fallback: generate the NSIS script once with `tauri build` (it is kept
  under `target\release\nsis\x64\installer.nsi` [U path]), commit it as a
  template, and run `makensis` on it with the native exe substituted. Same
  installer, same registry keys, same hooks.
- Signing stays the existing CI step (tauri-action with
  `TAURI_SIGNING_PRIVATE_KEY` [F] `release.yml`), which writes the `.sig` and
  the `latest.json` entry. With step 2b the signer has to be called on its own,
  and it must still put `version:` into the trusted comment (constraint 5)
  [U: which signer option does that].
- The release job must not build crates it does not ship while the key is in its
  environment. That is why `default-members` is only the shipped app and the
  native tests run in their own CI job.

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

### What is lost in the switch (tell users in the release notes)

- UI preferences stored in WebView2 localStorage (`lp.*`: theme, text size,
  ignored updates, lane order, last check snapshot). The native app keeps
  its own `%APPDATA%\LaunchPilot\native-ui.json` and starts from defaults
  [F] `crates/launchpilot-native/src/prefs.rs`. Reading the old
  localStorage from the WebView2 profile without WebView2 was not attempted
  [U]: it is a LevelDB store with an internal key format. The dependable way is
  a last web release that writes `lp.*` to a JSON file next to
  `settings.json`, which the native app imports on its first start. That
  release has to reach users before the bridge. Not designed further here.
- The WebView2 profile folder `%LOCALAPPDATA%\dev.mmedv.launchpilot\EBWebView`
  stays behind until uninstall (the template removes bundle-id folders on an
  uninstall with the box ticked [F] `hooks.nsh` comment).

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
