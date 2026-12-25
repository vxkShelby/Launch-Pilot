# Privacy

LaunchPilot has no accounts, no telemetry and no analytics. It does make a
few network requests to look up update information, and some of those
requests reveal which games or mods you have installed. This page lists every
one of them, and everything LaunchPilot writes on your PC.

- **No accounts.** There is no sign-in and no server-side user record.
  LaunchPilot never asks for a password and never sends a login, cookie or
  account token.
- **No telemetry, no analytics.** No event tracking, no crash-reporting
  service, no usage metrics. LaunchPilot has no server of its own; every
  request LaunchPilot itself makes goes to the third party named in the table.

## What is sent over the network

All requests are plain HTTPS GETs. Like any web request, each one shows the
receiving server your IP address. Nothing else about you (no name, no Windows
user name, no device or install identifier) is attached. Headers are the
HTTP client's defaults plus a User-Agent: `LaunchPilot` for Modrinth and the
PrismLauncher check, `tauri-plugin-updater/<version>` for LaunchPilot's own
update check and download.

| Host | Why | What the request contains | When |
|---|---|---|---|
| `content-system.gog.com` | Latest build of each installed GOG game, to compare with the installed build | The GOG **product id of each installed GOG game**, one request per game (`/products/<id>/os/windows/builds?generation=2`) | On a refresh. A good answer is reused for 10 minutes per game (kept in memory, never on disk, so a restart asks again). When every request of a group of up to 8 goes unanswered, the remaining games are not asked in that refresh. Only if GOG games are registered on this PC (GOG Galaxy itself need not be installed); nothing is sent for DLC entries or games whose folder is gone |
| `<region>.version.battle.net` (e.g. `eu.version.battle.net`) | Latest build of each installed Battle.net game, to compare with the installed build | The Battle.net **product code of each installed game** (e.g. `s2` for StarCraft II), one request per game (`/v2/products/<code>/versions`). The **region** of your install (e.g. `eu`, read from the game's `.build.info`) is part of the host name. No User-Agent is set (the HTTP client's default) | On a refresh. A good answer is reused for 10 minutes per game (kept in memory, never on disk, so a restart asks again); while Blizzard cannot be reached, every refresh tries again. Only if Battle.net games are detected |
| `api.modrinth.com` | Latest version of each mod / pack file listed in a PrismLauncher instance's Modrinth pack index | The **Modrinth project id of each file**, plus that instance's **Minecraft version** and, for mods, its **mod loader** (e.g. Fabric) as query parameters. User-Agent `LaunchPilot` | On refresh, one request per distinct file (at most 500 per instance), each good answer reused for 6 hours (kept in memory, so a restart asks again), only for instances that have a `modrinth.index.json` at the instance root, `minecraft\` or `.minecraft\` (the copy Prism keeps under `mrpack\` is not read) |
| `api.github.com` | Latest PrismLauncher release, to compare with the installed PrismLauncher | Nothing beyond the fixed URL `/repos/PrismLauncher/PrismLauncher/releases/latest`. User-Agent `LaunchPilot` | On a refresh. A good answer is reused for 6 hours (kept in memory, so a restart asks again); a failed check is repeated once after half a second and then on every refresh until it works. Only if PrismLauncher is detected |
| `github.com` (this repository's releases; GitHub answers with redirects to `release-assets.githubusercontent.com`, which serves the file) | Is there a newer LaunchPilot? | Nothing beyond the fixed URL `/vxkShelby/Launch-Pilot/releases/latest/download/latest.json` | At startup and on each auto-refresh tick (default every 30 minutes; Off disables the timer) and on that timer's catch-up; never on a manual refresh; no further checks once an update has been found |
| `api.github.com` (this repository's release assets; the download is redirected to `release-assets.githubusercontent.com`) | Download the LaunchPilot update installer | The asset URL listed in `latest.json` (`/repos/vxkShelby/Launch-Pilot/releases/assets/<id>`) | Only when you click **Install & restart**. The download is verified against the minisign public key built into the app before it is run |

"Refresh" means app start, the Refresh button / F5 / Ctrl+R, a Retry button,
the auto-refresh timer (and its catch-up when the window is shown again after
sleep), the tray menu's **Refresh now**, and the re-read a few seconds after
you click Update or Update all. With the tray option on, these timer
requests also run while the window is hidden.

**What GOG, Blizzard and Modrinth can learn:** GOG receives the list of GOG
games installed on your PC; Blizzard (Battle.net) receives the product codes
of your installed Battle.net games and their region; Modrinth receives the
list of mods and pack files in your Modrinth-pack instances with their
Minecraft version and loader. Each sees your IP address with it. Nothing is
sent for Steam, Epic, EA, Ubisoft, Riot, Wargaming, Rockstar or Age of the
Ring: their status comes only from files, registry keys and running
processes on your PC.

**What is never sent:** your game names, install paths, play times, disk
sizes, Windows user name, the list of ignored games, your settings, and the
crash log.

**Hand-offs to launchers.** The Update, Launch and Open buttons pass a link
(`steam://`, `goggalaxy://`, `origin2://`, `uplay://`, `battlenet://`) or
start the launcher's own exe (Launch on GOG, EA and native Ubisoft games
starts the game's exe). What that launcher then does online is
governed by that launcher's own privacy policy, not this one.

The app's web view is locked down by a Content Security Policy that allows
the interface to load scripts, styles, fonts and images only from the app
itself (images also as inline data) and to connect only to the app's own backend (not yet checked on a
release build); fonts and icons are local.
Separately, the Microsoft Edge WebView2 Runtime that draws the window may
contact Microsoft (e.g. `edge.microsoft.com`) on its own. That traffic comes
from the runtime, not from LaunchPilot, and is governed by Microsoft's
privacy terms.

## What is stored on your PC

| What | Where | Written when |
|---|---|---|
| Crash / error log (one line per entry, with a timestamp) | `%APPDATA%\LaunchPilot\crash.log` | When the app crashes, fails to start, or the tray icon cannot be created |
| Background settings (`tray`, `notify` flags) | `%APPDATA%\LaunchPilot\settings.json` (written via `settings.json.tmp`) | When you change a background option in Settings |
| Start with Windows | Registry value `LaunchPilot` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (the app path in quotes plus `--minimized`). If Task Manager had switched the entry off, turning the option on also resets LaunchPilot's value under `...\Explorer\StartupApproved\Run`; an old all-users (HKLM) `Run` value pointing at this exe is deleted if the process may. Windows keeps the `StartupApproved` value after uninstall | Only while start-with-Windows is on; turning it off removes the value |
| Interface preferences: `lp.refreshIntervalMinutes`, `lp.zoom`, `lp.onboardingSeen`, `lp.theme`, `lp.sort` (the sort mode: `name`, `status`, `last_updated`, `last_played`, `play_time` or `size`), `lp.singleKeys` (single-key shortcuts on/off), `lp.density`, `lp.laneOrder` (the order of launchers), `lp.urgentFirst`, `lp.quietHours` (quiet hours on/off and their start and end time), `lp.lastSeen` (the **launcher, id, name and status of every game** from the last check, with its time; used for the "what changed" line), `lp.ignored` (the **name, launcher and id of each game you chose to ignore**, and the build it was ignored at where known) | The app's WebView2 local storage, in its profile folder under `%LOCALAPPDATA%` | When you change them; `lp.lastSeen` after every check; `lp.onboardingSeen` when the welcome dialog is closed; `lp.ignored` also when an ignore ends by itself |
| Library report | Your clipboard | Only when you click **Copy report** |
| Library JSON (launcher, game id, name, status and build of each game; no folder paths, sizes, play times or user name) | Your clipboard | Only when you click **Copy library as JSON**. Where it goes from there is up to you; LaunchPilot sends it nowhere |
| Leftover folder paths | Your clipboard | Only when you click **Copy path** or **Copy all paths** |
| Update installer | A temporary download | Only when you click **Install & restart** |

None of these files is uploaded anywhere. `crash.log` leaves your PC only if
you attach it to a bug report yourself.

**Removing it all.** The uninstaller (Settings > Apps) always removes the
start-with-Windows `Run` value. With **Delete the application data** ticked it
also removes `%LOCALAPPDATA%\dev.mmedv.launchpilot`, which holds the web view
storage above. From v0.9.3 the uninstaller is written to remove
`%APPDATA%\LaunchPilot` (`settings.json`, `crash.log`) too when that box is
ticked, but this is UNVERIFIED: it has not been tested on a built installer
yet. Check after uninstalling and delete the folder by hand if it is still
there. Up to v0.9.2 it is never removed.

## Optional background features (all off by default)

In Settings you can turn on:

- **Tray icon**: the app keeps running after you close the window, and the
  refresh timer (including the GOG / Blizzard / Modrinth / GitHub requests above) keeps
  running while it is hidden.
- **Update notifications**: local Windows toasts that show game names from
  your own library. They are shown by Windows on your PC; nothing is sent.
- **Start with Windows**: adds the `Run` value described above.
- **Quiet hours** for those notifications, using this PC's clock. Stored as
  `lp.quietHours` (see the table).

The Workshop note on Steam rows, Disk usage, Copy library as JSON, Compare
with another PC, Copy all paths, the tray's **Update all…** entry and the
taskbar progress add **no network request**: they read files already on your
PC (`steamapps\workshop\appworkshop_<appid>.acf`), data the last check already
loaded, and free space per drive. Text pasted into Compare is only read in the
window and is not saved.

**Covers (native app, not released yet).** For installed Steam games the native
app shows covers, banners and logos that Steam has already cached on this PC. It reads them from
`<Steam>\appcache\librarycache\<appid>\` and from nowhere else, keeps the ones
on screen in memory only, and never downloads, copies or changes them. A game
whose picture is not in that folder, and every game of another launcher, is
shown without one. This adds **no network request** and stores nothing.

The native app keeps its preferences in `%APPDATA%\LaunchPilot\native-ui.json`:
the same kinds of settings as in the table above, plus the launchers you chose to
hide and the latest 200 entries of **Recent changes** (game name, what changed,
and when a check noticed it), which you can clear in that dialog. If a part of
that file cannot be read, a copy of it as it was stays next to it
(`native-ui.json.bad`).

## Changes to this policy

Any change to what LaunchPilot sends or stores is listed in
[CHANGELOG.md](CHANGELOG.md) under a **Privacy** tag and in the release notes
of the version that makes it. This file is updated in the same release.
