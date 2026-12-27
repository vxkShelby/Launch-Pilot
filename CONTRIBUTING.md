# Contributing

Bug reports and questions: see [SUPPORT.md](SUPPORT.md). Security issues: see
[SECURITY.md](SECURITY.md). This file is for changes to the code and docs.

## The one rule: never claim what the code does not do

LaunchPilot exists to show the honest state of each launcher. Every text the
user reads (UI strings, README tables, PRIVACY.md, release notes, CHANGELOG)
must match what the code actually does today.

- Never fabricate a capability. If a launcher exposes no update information,
  the status is **Unknown**, not "Up to date". If a button only opens the
  launcher, its text says so.
- Something you could not test on a real install is written down as untested
  (for example "detect-only; no Riot install was available for testing").
- A change that adds, removes or changes a network request or anything written
  to disk updates [PRIVACY.md](PRIVACY.md) in the same pull request, and its
  CHANGELOG entry carries the **Privacy** tag.

## Build environment (Windows)

- Rust stable with the `x86_64-pc-windows-msvc` toolchain (`rustup`).
- Visual Studio 2022 Build Tools with the "Desktop development with C++"
  workload (MSVC linker and Windows SDK).
- Node.js 22 (what CI uses) with npm, only for the release scripts and to pack
  the installer.

If `cargo` cannot find `link.exe`, or a different `link` (Git Bash ships one)
comes first on `PATH`, build from the "x64 Native Tools Command Prompt for
VS 2022", or load the MSVC environment into your shell first, for example:

```bat
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
```

(The path depends on the Visual Studio edition you installed.)

```bash
cd src-tauri && cargo run -p launchpilot-native   # the app, as a preview (README, "Dev")
```

## Tests

Run these before opening a pull request; CI (`.github/workflows/ci.yml`) runs
the same set.

```bash
bash .github/scripts/check-version.sh   # versions agree
node --test .github/scripts/latest-json.test.mjs   # release script
cd src-tauri && cargo test --locked -p launchpilot-core -p launchpilot-native
cargo test --locked -p launchpilot-native --features real-app   # as released
cargo clippy --locked -p launchpilot-native --all-targets -- -D warnings   # and with --features real-app
cargo fmt -p launchpilot-core -p launchpilot-native --check
```

Installer changes (`src-tauri/windows/hooks.nsh`, `bundle` in
`tauri.conf.json`) have no automated test. Check by hand with a built
installer: install, start once, change a background setting so
`%APPDATA%\LaunchPilot\settings.json` exists, then

- run an in-app update (or the new installer with `/UPDATE`):
  `%APPDATA%\LaunchPilot` must still be there;
- uninstall without ticking "Delete the application data": the folder stays;
- uninstall with it ticked: the folder is gone, nothing else in `%APPDATA%`
  changed.

CI also runs `cargo deny check advisories bans` (config in `deny.toml`).

## Releases

`.github/workflows/release.yml` signs the updater artifacts and runs only on a
`v*` tag (a manual run must be started on the tag). The job
runs in the GitHub environment `release` (tags `v*` only) and waits for the
required reviewer's approval. Owner TODO: move `TAURI_SIGNING_PRIVATE_KEY` and its
password from the repository secrets into that environment; until then the job uses
the repository ones.

## The installer

`tauri bundle` packs the app: `@tauri-apps/cli` from `package.json`, configured by
`src-tauri/tauri.conf.json`. No Tauri code is in the app. The bundler insists on a
package named after the exe next to that file, which is why `src-tauri/Cargo.toml`
is an empty program called `launchpilot`. Installed copies update through this
installer, so before merging a new CLI version run `package-native.ps1` with the
old and the new one and compare `target\release\nsis\x64\installer.nsi`: product
name, identifier, install folder, uninstall key and hooks must not change.

The app version lives in three places that must agree: `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml` and `src-tauri/crates/launchpilot-native/Cargo.toml`.
`.github/scripts/check-version.sh` checks them.

## Adding a launcher provider

1. Create `src-tauri/crates/launchpilot-core/src/providers/<id>.rs` with a struct
   that implements `LauncherProvider` (`mod.rs` next to it). Required:
   `id`, `display_name`, `detect`, `list_games`, `trigger_update`. Override the
   optional methods (`launch`, `supports_launch`, `supports_update`,
   `process_names`, `is_running`, icons, `install_root`) only where the launcher really
   supports them; the defaults mean "not available".
2. Add `pub mod <id>;` and register it in `all_providers()` in the same file.
3. Add the display name for the id in `src-tauri/crates/launchpilot-native/src/view.rs`.
4. Treat everything read from the launcher's files and registry as untrusted:
   no panics on malformed data, bounded parsing, ids checked before they go
   into a protocol link (`uri_safe_id`), exes started only from paths the
   launcher registered (exceptions, all started without elevation: Ubisoft's
   disclosed best-match exe, and paths another account could plant, which must
   go through `spawn_plantable_exe`). A new protocol link scheme must be added
   to the list in `uri_allowed`.
5. Add unit tests for the parser with a trimmed real sample (no personal
   paths or user names in fixtures).
6. Update the README's per-launcher table with what is real for this launcher,
   and PRIVACY.md if it makes any network request.

## Pull requests

- One topic per pull request; keep unrelated formatting out.
- Add a CHANGELOG.md line under `## Unreleased` (or `## Unreleased (x.y.z)`);
  create that section at the top if it is missing.
- Never commit the updater private key (`src-tauri/*.key`), `.env` files or
  anything from `.research/`.
- Fill in the pull request checklist.
