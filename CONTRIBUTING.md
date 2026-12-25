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

- Node.js 22 (what CI uses) and npm.
- Rust stable with the `x86_64-pc-windows-msvc` toolchain (`rustup`).
- Visual Studio 2022 Build Tools with the "Desktop development with C++"
  workload (MSVC linker and Windows SDK).
- WebView2 runtime (part of Windows 11), only for the web-based app of 0.9.x.

If `cargo` cannot find `link.exe`, or a different `link` (Git Bash ships one)
comes first on `PATH`, build from the "x64 Native Tools Command Prompt for
VS 2022", or load the MSVC environment into your shell first, for example:

```bat
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
```

(The path depends on the Visual Studio edition you installed.)

```bash
cd src-tauri && cargo run -p launchpilot-native   # the app, as a preview (README, "Dev")

# The web-based app of 0.9.x, no longer released:
npm install
npm run tauri dev          # with hot reload
```

## Tests

Run these before opening a pull request; CI (`.github/workflows/ci.yml`) runs
the same set.

```bash
bash .github/scripts/check-version.sh   # versions agree, Tauri npm/crate minors match
npm run build                           # tsc + vite; also needed by the Rust tests
node --test .github/scripts/latest-json.test.mjs   # release script
cd src-tauri && cargo test --locked -p launchpilot -p launchpilot-core -p launchpilot-native
cargo test --locked -p launchpilot-native --features real-app   # as released
cargo clippy --locked -p launchpilot-native --all-targets -- -D warnings   # and with --features real-app
cargo fmt -p launchpilot-core -p launchpilot-native --check
cd ..
npm test                                # frontend logic tests (node --test src/logic.test.mjs)
```

The frontend test imports `logic.ts` directly, so it needs a Node version
that strips TypeScript types on its own (checked with Node 26; with older
versions add `--experimental-strip-types`).

Installer changes (`src-tauri/windows/hooks.nsh`, `bundle` in
`tauri.conf.json`) have no automated test. Check by hand with a built
installer: install, start once, change a background setting so
`%APPDATA%\LaunchPilot\settings.json` exists, then

- run an in-app update (or the new installer with `/UPDATE`):
  `%APPDATA%\LaunchPilot` must still be there;
- uninstall without ticking "Delete the application data": the folder stays;
- uninstall with it ticked: the folder is gone, nothing else in `%APPDATA%`
  changed.

CI also runs `npm audit --omit=dev --audit-level=high` and
`cargo deny check advisories bans` (config in `deny.toml`).

## Releases

`.github/workflows/release.yml` signs the updater artifacts and runs only on a
`v*` tag (a manual run must be started on the tag). Owner TODO, not done yet:
create a GitHub environment `release` with deployment rule "tags `v*`" and a
required reviewer, move `TAURI_SIGNING_PRIVATE_KEY` and its password into it,
and uncomment `environment: release` in the workflow.

## Tauri version lock

The `@tauri-apps/*` npm packages and the matching crates must share
major.minor, or `tauri build` refuses to build the release:

| npm (package-lock.json)       | crate (src-tauri/Cargo.lock) |
|-------------------------------|------------------------------|
| `@tauri-apps/api`             | `tauri`                      |
| `@tauri-apps/plugin-updater`  | `tauri-plugin-updater`       |
| `@tauri-apps/plugin-process`  | `tauri-plugin-process`       |

Bump both sides in the same commit. `.github/scripts/check-version.sh` fails
CI when they differ. Dependabot opens separate npm and cargo PRs for Tauri
(group `tauri` in each); merge them together. `@tauri-apps/cli` is only
reported when its minor differs from `tauri`, not failed.

The app version lives in five places that must agree: `package.json`,
`src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `index.html` (the same
script checks these) and `src-tauri/crates/launchpilot-native/Cargo.toml` (a test
of that crate does).

## Adding a launcher provider

1. Create `src-tauri/src/providers/<id>.rs` with a struct that implements
   `LauncherProvider` (`src-tauri/src/providers/mod.rs`). Required:
   `id`, `display_name`, `detect`, `list_games`, `trigger_update`. Override the
   optional methods (`launch`, `supports_launch`, `supports_update`,
   `process_names`, `is_running`, icons, `install_root`) only where the launcher really
   supports them; the defaults mean "not available".
2. Add `pub mod <id>;` and register it in `all_providers()` in the same file.
3. Add the display name for the id in `src/main.ts`.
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
