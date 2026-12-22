# Design: updating existing users from the Tauri app to the native app

Status: design only, branch `native-rust`. Nothing here is built, signed or
published. Facts are tagged **[F]** file in this repo, **[C]** cited source
(via `.research/rust-rewrite.md`), **[U]** UNVERIFIED.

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
   (`hooks.nsh` `NSIS_HOOK_POSTUNINSTALL` [F]).

If any of these breaks, existing users are stranded on 0.9.x with no in-app way
forward.

## Plan

### Step 1: the bridge release keeps Tauri's bundler

The cheapest way to meet 1 to 4 is to keep `tauri-cli`'s NSIS bundler for the
first native releases and only swap the binary it packs:

- `tauri build` builds the `launchpilot` crate. Point the bundle at the native
  exe instead: either make `launchpilot-native` the crate tauri-cli builds
  (rename its bin to `launchpilot` and keep a minimal `tauri.conf.json` with
  `bundle` + `plugins.updater` only) or post-process the bundle with
  `bundle.windows.nsis.template` [U: neither was tried; tauri-cli may require
  the tauri crate as the main binary, in which case use step 1b].
- 1b, fallback: generate the NSIS script once with `tauri build` (it is kept
  under `target\release\nsis\x64\installer.nsi` [U path]), commit it as a
  template, and run `makensis` on it with the native exe substituted. Same
  installer, same registry keys, same hooks.
- Signing stays the existing CI step (`tauri signer sign` with
  `TAURI_SIGNING_PRIVATE_KEY`), which writes the `.sig` and the
  `latest.json` entry [U: exact CI command not re-read here]. The minisign
  format does not depend on what the installer contains.

Exit criterion for step 1: a 0.9.x install updated through its own in-app
updater ends up running the native exe, with settings intact
(`%APPDATA%\LaunchPilot\settings.json`) and the HKCU Run value still pointing
at the same exe path. Test on a VM snapshot; not on the owner's machine.

### Step 2: the native app updates itself

The native app needs its own updater for every release after the bridge:

- Same `latest.json` URL and format, same public key embedded at build time.
- Verify with `minisign-verify` (the crate `tauri-plugin-updater` itself uses
  [C] crates.io deps, per `.research/rust-rewrite.md` section 2) before
  running anything; refuse on any mismatch. Tauri's `.sig` file is the
  minisign signature base64-encoded once more [U: check against
  tauri-plugin-updater source before relying on it].
- Download with the existing `reqwest` (rustls, webpki roots) into
  `%TEMP%`, then run the setup with `/P /UPDATE` (passive + update mode, the
  flags the plugin passes [U: confirm in tauri-plugin-updater 2.14
  `updater.rs`]) and exit.
- UI: same banner as today ("Update available", "Install & restart");
  nothing installs without that click.
- Security-critical code we then own: a few hundred lines, with tests for a
  wrong key, a truncated file and a replaced URL.

`cargo-packager-updater` reads the same `latest.json` shape and uses
minisign, but its last release is from 2025-07 and compatibility with our key
and `.sig` files is [U]; prefer the small own implementation above.

### What must not change

- Install directory, product name, identifier, uninstaller key.
- `hooks.nsh` behaviour (data folder removed only on a real uninstall with the
  box ticked, never on `/UPDATE`).
- The HKCU Run value name `LaunchPilot` and its quoted `"<exe>" --minimized`
  form (`launchpilot_core::shell::autostart`), so "Start with Windows" keeps
  working after the switch.
- `%APPDATA%\LaunchPilot\settings.json` (tray/notify opt-ins) is read by both
  apps through `launchpilot_core::shell`.

### What is lost in the switch (tell users in the release notes)

- UI preferences stored in WebView2 localStorage (`lp.*`: theme, text size,
  ignored updates, lane order, last check snapshot). The native app keeps
  its own `%APPDATA%\LaunchPilot\native-ui.json` and starts from defaults
  [F] `crates/launchpilot-native/src/prefs.rs`. Reading the old
  localStorage from the WebView2 profile without WebView2 was not attempted.
- The WebView2 profile folder `%LOCALAPPDATA%\dev.mmedv.launchpilot\EBWebView`
  stays behind until uninstall (the template removes bundle-id folders on an
  uninstall with the box ticked [F] `hooks.nsh` comment).

### Rollback

Keep publishing the Tauri installer as a separate asset for at least one
release after the bridge. A user can reinstall it over the native one (same
directory and keys). `latest.json` is only switched to the native installer
after it has met the success criteria of `.research/rust-rewrite.md` section 5
for two releases, as that document recommends.
