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
![Tauri](https://img.shields.io/badge/Tauri-v2-24C8DB)

<img src="docs/screenshot.png" width="700" alt="LaunchPilot dashboard screenshot" />

<sub>Screenshot from v0.9.0; some wording and styling have changed since.</sub>

</div>

## Why

Every launcher has its own "check for updates" button, buried in its own window. LaunchPilot reads
what each launcher already knows locally (plus GOG's, Blizzard's, Modrinth's and GitHub's public version APIs, see
[Privacy](#privacy--support)) — no accounts, no passwords, no scraping — and puts it in
one dense, dark dashboard. Nothing here is invented: if a launcher doesn't expose a real way to know
whether an update is pending, LaunchPilot says **Unknown** instead of guessing.

## What it does

- Lists installed games per launcher, each in its own collapsible section, with local icons where one can be found (see below).
- Shows a status per game: **Up to date**, **Update available**, **Updating…**, or **Unknown**.
- **Update** button (Steam) or **Open launcher** button (other launchers) on games with an update available, and **Update all (N)** for every pending one in sequence. Only Steam receives a per-game request (`steam://validate/<appid>`, Steam's verify-files command); GOG Galaxy opens on the game's page; EA, Ubisoft, Battle.net, PrismLauncher, Wargaming, Riot and Age of the Ring are just opened, and you start the update there. Update all sends the Steam requests and opens every other launcher once (GOG Galaxy included). Epic has no Update button; Riot and Rockstar have no game rows, only an Open button for the launcher (see the table). LaunchPilot never downloads games itself.
- **Launch** button on games for Steam (`steam://rungameid`), GOG Galaxy (the exe GOG registers), EA app (the exe in the game's uninstall entry) and Ubisoft Connect (best-match exe in the install folder: the exe named like the folder, else the largest one; Ubisoft games installed through Steam are launched via Steam). Other launchers get no Launch button.
- Shows whether each launcher's process is running (a dot next to its name). Not available for the Rockstar Games Launcher (always shown as not running); the process names for GOG Galaxy, Epic and Riot are taken from other projects and were not seen running on the test machine.
- Filter box, manual refresh, and auto-refresh (Off / 15 / 30 / 60 minutes, default 30).
- Steam rows note Workshop items whose installed version differs from the latest one Steam has seen (from `steamapps\workshop\appworkshop_<appid>.acf`; never changes the game's status, and that "differs" state has not been seen on a real install yet).
- Settings > Library: **Disk usage** (sizes the launchers already report, per launcher, plus Steam libraries per drive with free space; games without a size are counted, never estimated), **Copy library as JSON** (launcher, id, name, status, build; no paths) and **Compare with another PC** (paste the other PC's JSON: games only here, only there, different build). Nothing is sent anywhere.
- Optional quiet hours for notifications (off by default); an update found during them is notified when they end, if still pending. The tray menu has **Update all…**, which opens the same confirmation; while Update all runs, the taskbar button shows how many requests were sent.
- The Leftover folders list has **Copy all paths**.
- A first-run welcome dialog that explains the status labels and the "Unknown means we won't guess" rule.
- Updates itself: checks this repo's releases on startup and on the refresh timer, shows a banner, and installs only when you click **Install & restart**. Update files are signed (minisign) and verified before install.

## What's real, per launcher

"Update status ✅" means LaunchPilot can detect a pending update; "live Updating" means it can only detect an install currently in progress, and otherwise says Unknown.

| Launcher | Detect | Game list | Update status | Launch button | Update trigger |
|---|:---:|:---:|:---:|:---:|---|
| **Steam** | ✅ | ✅ | ✅ (`StateFlags` + build id vs. target build id); Workshop items: note only (`appworkshop_<appid>.acf` manifest vs. latest manifest) | ✅ `steam://rungameid/<appid>` | `steam://validate/<appid>` |
| **Epic Games** | ✅ | ✅ (`.item` manifests; the newer launcher's library format is not read, the section then says so) | live "Updating" (`bIsIncompleteInstall` + staging writes; never seen on a real download, inferred from the manifest fields) | — | none (no update-only mechanism exists; no Update button) |
| **GOG Galaxy** | ✅ | ✅ | ✅ installed build vs. `content-system.gog.com` (no login) | ✅ exe registered by GOG | `goggalaxy://openGameView/<id>` (opens the game page) |
| **EA app** | ✅ | ✅ (registry) | live "Updating" (recent `.tmp` staging writes); a stalled `.tmp` shows "Update available" | ✅ exe from the uninstall entry | `origin2://` (opens client) |
| **Ubisoft Connect** | ✅ | ✅ (registry + Steam cross-detect; registry route unverified: no native Ubisoft install was available, the Steam route was seen working) | Unknown *(no local field exists)* | ✅ best-match exe (heuristic), or via Steam for Steam-installed titles | `uplay://` (opens client) |
| **Battle.net** | ✅ | ✅ (registry; names from a known-product table, else the uninstall entry) | live "Updating" (log-based); "Up to date" when the local `.build.info` build key equals Blizzard's; "Update available" only when Blizzard's build number is higher (that case has not been seen on a real install yet); otherwise Unknown with a reason | — | `battlenet://` (opens client) |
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

Launcher icons come from each launcher's client exe. Game icons exist only for Steam, GOG, EA and
Ubisoft: GOG's and EA's come from the exe the launcher registered; Steam's and Ubisoft's come from
the best-match exe in the install folder (named like the folder, else the largest `.exe`), so a
wrong exe's icon is possible there. No bundled or downloaded images; where no icon is found, none is
shown.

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
- [CONTRIBUTING.md](CONTRIBUTING.md): build setup, tests, the Tauri version-lock rule, adding a
  launcher

## Dev

```bash
npm install
npm run tauri dev
```

Rust unit tests (the crate embeds the built frontend, so build it first):

```bash
npm run build
cd src-tauri && cargo test
```

CI (`.github/workflows/ci.yml`) runs the version-consistency check (including the Tauri npm/crate
major.minor lock), `npm ci`, `npm audit --omit=dev --audit-level=high`, `npm run build`,
`cargo test --locked` and `cargo deny check advisories bans` on every pull request and push to
`main`. Build environment and details: [CONTRIBUTING.md](CONTRIBUTING.md).

## Self-update signing (CI secrets)

Updates are signed with a minisign keypair generated via `npx tauri signer generate`. The public
key lives in `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). The private key must **never**
be committed — it's gitignored (`src-tauri/*.key`).

To wire up CI signing, add two repo secrets (Settings → Secrets and variables → Actions):

- `TAURI_SIGNING_PRIVATE_KEY` — contents of `src-tauri/launchpilot-updater.key`
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — the password used when generating the key

Losing either means you can no longer publish updates users' existing installs will trust — back
both up somewhere durable (password manager) outside this repo.

## Releasing

Push a tag matching `v*` (e.g. `v0.2.0`) or run the `release` workflow manually. `tauri-action`
builds the Windows installer, its minisign update signature and `latest.json` and attaches them to a
draft GitHub Release. The release body, and the `notes` in `latest.json` that the in-app update
banner shows, are taken from the version's section in [CHANGELOG.md](CHANGELOG.md)
(`## x.y.z - <date>` or `## Unreleased (x.y.z)`), so write that section before tagging; review
the draft before publishing it. The workflow refuses to rebuild a version whose release is already published;
bump the version instead.

The installer is **not** Authenticode code-signed, so Windows SmartScreen may warn on first
download. The minisign signature only protects self-updates: an installed copy verifies a downloaded
update against the public key built into it before running it. The app checks
`https://github.com/vxkShelby/Launch-Pilot/releases/latest/download/latest.json` on startup and on
its configurable auto-refresh timer.

## License

[MIT](LICENSE). Third-party crates and npm packages keep their own licenses.
