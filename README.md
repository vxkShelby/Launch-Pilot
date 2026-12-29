<div align="center">

<img src="docs/logo.png" width="120" alt="LaunchPilot logo" />

# LaunchPilot

**One dashboard for eleven game launchers on your PC.**

See what needs updating across Steam, Epic, GOG, EA, Ubisoft Connect, Battle.net, Riot, PrismLauncher, Wargaming Game Center, Rockstar Games Launcher and Age of the Ring, and hand updates off to each launcher from one window.

[![release](https://img.shields.io/github/v/release/vxkShelby/Launch-Pilot?label=release)](https://github.com/vxkShelby/Launch-Pilot/releases/latest)
[![ci](https://github.com/vxkShelby/Launch-Pilot/actions/workflows/ci.yml/badge.svg)](https://github.com/vxkShelby/Launch-Pilot/actions/workflows/ci.yml)
[![release workflow](https://github.com/vxkShelby/Launch-Pilot/actions/workflows/release.yml/badge.svg)](https://github.com/vxkShelby/Launch-Pilot/actions/workflows/release.yml)
[![downloads](https://img.shields.io/github/downloads/vxkShelby/Launch-Pilot/total)](https://github.com/vxkShelby/Launch-Pilot/releases)
![platform](https://img.shields.io/badge/platform-Windows-0078D6)
![Rust](https://img.shields.io/badge/native-Rust-B7410E)

<img src="docs/screenshot.png" width="700" alt="Overview of LaunchPilot 0.10.1 with made-up games: one waiting update large at the top, three more under Also waiting, and covers of games that are up to date" />

<sub>LaunchPilot 0.10.1 with made-up games and pictures, drawn by the app's own code without opening a window. In real use, only Steam games have covers.</sub>

</div>

## Why

Every launcher has its own "check for updates" button, buried in its own window. LaunchPilot reads
what each launcher already knows locally (plus GOG's, Blizzard's, Modrinth's and GitHub's public version APIs, see
[Privacy](#privacy--support)) — no accounts, no passwords, no scraping — and puts it in
one window. Nothing here is invented: if a launcher doesn't expose a real way to know
whether an update is pending, LaunchPilot says **Unknown** instead of guessing.

## What it does

- A native Windows program written in Rust, drawn with Direct3D 12. No browser engine: it does not need WebView2. Without a usable graphics card, or when the window cannot be opened with it, it is meant to use Windows' own software renderer (UNVERIFIED with a real window).
- Lists installed games of all launchers together or per launcher (sidebar: **Overview**, **All games** and each launcher), as **Covers** or as a **List**. Covers of Steam games are the ones Steam has already stored on this PC (see below). With a Windows contrast theme, All games and the launcher pages always use the list.
- The Overview starts with one game: a waiting update, else a running one, else the game played last. What Steam calls a tool or an application is never that game (needs a Steam client that has `appcache\appinfo\`).
- Sorts by status, name, last played, last updated (Steam), play time (Steam) or size. Launchers can be put in another order or hidden; a hidden one is not checked at all.
- **Recent changes**: what differed between LaunchPilot's own checks (new updates, finished updates, new games), the latest 200.
- Themes System, Dark and Light, and text sizes from 100 to 200 %.
- Shows a status per game: **Up to date**, **Update available**, **Updating**, or **Unknown**. A Steam update that is paused or not running now is shown as waiting, with a note (UNVERIFIED with a real paused update).
- **Update** button (Steam) or **Open** button (other launchers) on games with an update available, and **Update all (N)** for every pending one in sequence. Only Steam receives a per-game request (`steam://validate/<appid>`, Steam's verify-files command); GOG Galaxy opens on the game's page; EA, Ubisoft, Battle.net, PrismLauncher, Wargaming, Riot and Age of the Ring are just opened, and you start the update there. Update all sends the Steam requests and opens every other launcher once (GOG Galaxy included). Epic has no Update button; Riot and Rockstar have no game rows, only an Open button for the launcher (see the table). LaunchPilot never downloads games itself.
- Under the cover of a waiting Steam game, the strip is its Update button. A right-click on a game offers Update or Open, Launch, Ignore and Restore, as far as they apply to it.
- While Update all sends its requests, the taskbar button shows how many are done (UNVERIFIED on a real taskbar).
- **Launch** button on games for Steam (`steam://rungameid`), GOG Galaxy (the exe GOG registers), EA app (the exe in the game's uninstall entry) and Ubisoft Connect (best-match exe in the install folder: the exe named like the folder, else the largest one; Ubisoft games installed through Steam are launched via Steam). Other launchers get no Launch button.
- Shows whether each launcher's process is running (a green dot in the sidebar). Not available for the Rockstar Games Launcher (never a dot); the process names for GOG Galaxy, Epic and Riot are taken from other projects and were not seen running on the test machine.
- Shows when a game was last played, for Steam, Battle.net, PrismLauncher instances and Epic (only from the older Epic launcher's files).
- **What's new** on Steam games: opens the game's Steam news page in your browser, next to the title and date of the newest update post Steam has cached on this PC (often older than a waiting update).
- Filter box, manual refresh (**Check now**, F5), and auto-refresh (Off / 15 / 30 / 60 minutes, default 30).
- Steam rows note Workshop items whose installed version differs from the latest one Steam has seen (from `steamapps\workshop\appworkshop_<appid>.acf`; never changes the game's status, and that "differs" state has not been seen on a real install yet).
- Settings > Library: **Disk usage** (sizes the launchers already report, per launcher, plus Steam libraries per drive with free space; games without a size are counted, never estimated), **Copy library as JSON** (launcher, id, name, status, build; no paths) and **Compare with another PC** (paste the other PC's JSON: games only here, only there, different build). Nothing is sent anywhere.
- Optional quiet hours for notifications (off by default); an update found during them is notified when they end, if still pending. The tray menu has **Update all…**, which opens the same confirmation.
- The Leftover folders list has **Copy all paths**.
- A first-run welcome dialog that explains the status labels and the "Unknown means we won't guess" rule.
- Updates itself: checks this repo's releases on startup and on the refresh timer, shows a banner, and installs only when you click **Install & restart**. Update files are signed (minisign) and verified before install. It refuses to install while LaunchPilot runs as administrator.
- Started as administrator, it only shows the list: **Update**, **Open**, **Launch** and **What's new** are refused with a message, because what they start would get administrator rights too. With Windows UAC switched off, or on the built-in Administrator account, these four work as usual.
- Updating from 0.9.x keeps your choices: they are read once from the old app's local storage (details in [PRIVACY.md](PRIVACY.md#what-is-stored-on-your-pc)). UNVERIFIED with a real 0.9.x installation.

## What's real, per launcher

"Update status ✅" means LaunchPilot can detect a pending update; "live Updating" means it can only detect an install currently in progress, and otherwise says Unknown.

| Launcher | Detect | Game list | Update status | Launch button | Update trigger |
|---|:---:|:---:|:---:|:---:|---|
| **Steam** | ✅ | ✅ | ✅ (`StateFlags` + build id vs. target build id; "Updating" only while Steam's `content_log.txt` says the update is running); Workshop items: note only (`appworkshop_<appid>.acf` manifest vs. latest manifest) | ✅ `steam://rungameid/<appid>` | `steam://validate/<appid>` |
| **Epic Games** | ✅ | ✅ (`.item` manifests; the newer launcher's library format is not read, the section then says so) | live "Updating" (`bIsIncompleteInstall` + staging writes; never seen on a real download, inferred from the manifest fields) | — | none (no update-only mechanism exists; no Update button) |
| **GOG Galaxy** | ✅ | ✅ | ✅ installed build vs. `content-system.gog.com` (no login) | ✅ exe registered by GOG | `goggalaxy://openGameView/<id>` (opens the game page) |
| **EA app** | ✅ | ✅ (registry) | live "Updating" (recent `.tmp` staging writes); a stalled `.tmp` shows "Update available" | ✅ exe from the uninstall entry | `origin2://` (opens client) |
| **Ubisoft Connect** | ✅ | ✅ (registry + Steam cross-detect; registry route unverified: no native Ubisoft install was available, the Steam route was seen working) | Unknown *(no local field exists)* | ✅ best-match exe (heuristic), or via Steam for Steam-installed titles | `uplay://` (opens client) |
| **Battle.net** | ✅ | ✅ (registry; names from the uninstall entry, else a known-product table) | live "Updating" (log-based); "Up to date" when the local `.build.info` build key equals Blizzard's; "Update available" only when Blizzard's build number is higher (that case has not been seen on a real install yet); otherwise Unknown with a reason | — | `battlenet://` (opens client) |
| **Riot Client** | ✅ (unverified: no Riot install was available to test) | not available | not available | — | opens the Riot client |
| **PrismLauncher** | ✅ | ✅ | ✅ launcher itself (GitHub releases). Per-mod: only when the instance has a `modrinth.index.json` at its root, `minecraft\` or `.minecraft\` (unverified: on the test machine Prism kept the pack index under `mrpack\`, which is not read, so those instances show Unknown) | — | launches `prismlauncher.exe` |
| **Wargaming Game Center** | ✅ | ✅ (`preferences.xml`) | ✅ (`game_info.xml` installed vs. available; Unknown if the file has no version pair or is cut off; a game whose `game_info.xml` cannot be opened is not listed) | — | launches `wgc.exe` (from the `wgc://` link handler Game Center registers, else a drive scan) |
| **Rockstar Games Launcher** | ✅ (registry + `Launcher.exe`) | — *(game list is opaque binary)* | — | — | opens the launcher only |
| **Age of the Ring** | heuristic (drive scan, no installer footprint) | ✅ (mod + 2 base games) | Unknown *(no local field exists)* | — | launches `AotR_Launcher.exe` |

Steam is the reference implementation: full local visibility into what's installed, what build it's
on, and whether Valve has a newer one queued. The others get exactly as much automation as their
local data honestly supports; the rest is one click into the real launcher. Ubisoft's running
status comes from a command-line check (`-upc_desktop_mode` marks the background helper, not the
real client).

Covers exist only for Steam games, and only where Steam has the picture in its own cache on this PC
(`appcache\librarycache`); LaunchPilot reads them there and downloads none. Launcher icons come from
each launcher's client exe. A game without a cover can show its own icon, for Steam, GOG, EA and
Ubisoft only: GOG's and EA's come from the exe the launcher registered; Steam's and Ubisoft's come from
the best-match exe in the install folder (named like the folder, else the largest `.exe`), so a
wrong exe's icon is possible there. No game pictures are bundled or downloaded; where none is found,
none is shown.

## Privacy & support

No accounts, no telemetry, no analytics. LaunchPilot does send some requests, and they are not
anonymous about your library: on a refresh, GOG receives the product id of each installed GOG
game (a good answer is reused for 10 minutes per game), and Modrinth receives the project id of each file in your Modrinth-pack PrismLauncher
instances together with the instance's Minecraft version and loader. Blizzard receives the product
code and region of each installed Battle.net game (a good answer is reused for 10 minutes per game). GitHub is asked for the latest
PrismLauncher release and for a newer LaunchPilot. [PRIVACY.md](PRIVACY.md) lists every request and
every file and registry value LaunchPilot writes, and what to delete by hand after uninstalling.
Bug reports and questions go through [SUPPORT.md](SUPPORT.md) (GitHub Issues + Discussions).

- [CHANGELOG.md](CHANGELOG.md): what changed in each version (**Privacy** tags mark changes to
  requests or stored data)
- [SECURITY.md](SECURITY.md): supported versions, how to report a vulnerability privately, what
  is in scope
- [CONTRIBUTING.md](CONTRIBUTING.md): build setup, tests, the installer, adding a launcher

## Dev

The released app is `src-tauri/crates/launchpilot-native` (egui), on top of
`src-tauri/crates/launchpilot-core` (launcher providers, no UI). Without the Cargo feature `real-app`
it is a preview with its own settings, which installs no updates; use that one for development:

```bash
cd src-tauri
cargo run -p launchpilot-native
cargo test -p launchpilot-core -p launchpilot-native
```

Do not run a `real-app` build on a PC with LaunchPilot installed: it shares its settings and updates it.
The web-based app of 0.9.x is no longer in the repository; its last version is the tag `v0.9.7`. What is
left of Tauri is its installer bundler, an npm package (`package.json`): only packing a release needs Node.

CI (`.github/workflows/ci.yml`) runs on every pull request and push to `main`: `cargo fmt --check`,
`cargo clippy -D warnings`, the tests and a release build, with and without `real-app` where it
matters; the version-consistency check, the release script tests and
`cargo deny check advisories bans`. Build environment and details: [CONTRIBUTING.md](CONTRIBUTING.md).

## Self-update signing (CI secrets)

Updates are signed with a minisign keypair generated via `npx tauri signer generate`. The public
key lives in `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`) and, the same one, in
`crates/launchpilot-native/src/updater.rs`. The private key must **never**
be committed — it's gitignored (`src-tauri/*.key`).

To wire up CI signing, add two secrets to the environment `release` (Settings → Environments; repository secrets work too, but every workflow can read those):

- `TAURI_SIGNING_PRIVATE_KEY` — contents of your private updater key file (keep it outside the repository)
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — the password used when generating the key

Losing either means you can no longer publish updates users' existing installs will trust — back
both up somewhere durable (password manager) outside this repo.

## Releasing

Push a tag matching `v*` (e.g. `v0.2.0`), or run the `release` workflow manually on that tag. It tests
the native app, builds it with `.github/scripts/package-native.ps1` (feature `real-app`, packed by
Tauri's NSIS bundler so that it updates 0.9.x in place), checks `latest.json` and the signature with
`.github/scripts/latest-json.mjs`, and attaches the installer, its `.sig` and `latest.json` to a draft
GitHub Release. Before the first native release is published, the VM test in
[docs/native-vm-test.md](docs/native-vm-test.md) has to pass. The release body and the `notes` in
`latest.json` are taken from the version's section in [CHANGELOG.md](CHANGELOG.md)
(`## x.y.z - <date>` or `## Unreleased (x.y.z)`), so write that section before tagging; review
the draft before publishing it. The workflow refuses to rebuild a version whose release is already published;
bump the version instead.

The installer is **not** Authenticode code-signed, so Windows SmartScreen may warn on first
download. With Windows
[Smart App Control](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview)
in enforcement mode, the unsigned installer can be blocked outright. From 0.10.7 on you can check
that a downloaded installer was built by this repository's release workflow
(with the [GitHub CLI](https://cli.github.com/); this is not a code signature):

```
gh attestation verify LaunchPilot_<version>_x64-setup.exe -R vxkShelby/Launch-Pilot
```

The minisign signature only protects self-updates: an installed copy verifies a downloaded
update against the public key built into it before running it. The app checks
`https://github.com/vxkShelby/Launch-Pilot/releases/latest/download/latest.json` on startup and on
its configurable auto-refresh timer.

## License

[MIT](LICENSE). Third-party crates keep their own licenses.
