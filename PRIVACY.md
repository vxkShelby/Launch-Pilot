# Privacy

LaunchPilot has no accounts, no telemetry and no analytics. It does make a
few network requests to look up update information, and some of those
requests reveal which games or mods you have installed. This page lists every
one of them, and everything LaunchPilot writes on your PC.

It describes the native app, version 0.10.0 and later. The versions before it ran
in a web view and stored some things elsewhere: see
[their page](https://github.com/vxkShelby/Launch-Pilot/blob/v0.9.7/PRIVACY.md).
What follows was checked in the source code; what could not be is marked UNVERIFIED.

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
HTTP client's defaults plus a User-Agent, `LaunchPilot`, for Modrinth, the
PrismLauncher check and LaunchPilot's own update check and download; GOG and
Blizzard get no User-Agent. The own update requests also ask for the file itself
(`Accept: application/octet-stream`).

| Host | Why | What the request contains | When |
|---|---|---|---|
| `content-system.gog.com` | Latest build of each installed GOG game, to compare with the installed build | The GOG **product id of each installed GOG game**, one request per game (`/products/<id>/os/windows/builds?generation=2`) | On a refresh. A good answer is reused for 10 minutes per game (kept in memory, never on disk, so a restart asks again). When every request of a group of up to 8 goes unanswered, the remaining games are not asked in that refresh. Only if GOG games are registered on this PC (GOG Galaxy itself need not be installed); nothing is sent for DLC entries or games whose folder is gone |
| `<region>.version.battle.net` (e.g. `eu.version.battle.net`) | Latest build of each installed Battle.net game, to compare with the installed build | The Battle.net **product code of each installed game** (e.g. `s2` for StarCraft II), one request per game (`/v2/products/<code>/versions`). The **region** of your install (e.g. `eu`, read from the game's `.build.info`) is part of the host name. No User-Agent is set (the HTTP client's default) | On a refresh. A good answer is reused for 10 minutes per game (kept in memory, never on disk, so a restart asks again); while Blizzard cannot be reached, every refresh tries again. Only if Battle.net games are detected |
| `api.modrinth.com` | Latest version of each mod / pack file listed in a PrismLauncher instance's Modrinth pack index | The **Modrinth project id of each file**, plus that instance's **Minecraft version** and, for mods, its **mod loader** (e.g. Fabric) as query parameters. User-Agent `LaunchPilot` | On refresh, one request per distinct file (at most 500 per instance), each good answer reused for 6 hours (kept in memory, so a restart asks again), only for instances that have a `modrinth.index.json` at the instance root, `minecraft\` or `.minecraft\` (the copy Prism keeps under `mrpack\` is not read) |
| `api.github.com` | Latest PrismLauncher release, to compare with the installed PrismLauncher | Nothing beyond the fixed URL `/repos/PrismLauncher/PrismLauncher/releases/latest`. User-Agent `LaunchPilot` | On a refresh. A good answer is reused for 6 hours (kept in memory, so a restart asks again); a failed check is repeated once after half a second and then on every refresh until it works. Only if PrismLauncher is detected |
| `github.com` (this repository's releases; GitHub answers with redirects to `release-assets.githubusercontent.com`, which serves the file) | Is there a newer LaunchPilot? | Nothing beyond the fixed URL `/vxkShelby/Launch-Pilot/releases/latest/download/latest.json` | At startup and on each auto-refresh tick (default every 30 minutes; Off disables the timer); never on a manual refresh; no further checks once an update has been found |
| `github.com` (this repository's releases, redirected like the row above) | Download the LaunchPilot update installer | The address listed in `latest.json` (`/vxkShelby/Launch-Pilot/releases/download/v<version>/LaunchPilot_<version>_x64-setup.exe`) | Only when you click **Install & restart**. The download is verified against the minisign public key built into the app before it is run |

"Refresh" means app start, the **Check now**, **Check again** and **Look again**
buttons, F5 / Ctrl+R, the auto-refresh timer, the tray menu's **Refresh now**, and
the re-read after you click Update or Update all. **Retry**, and showing a hidden
launcher again, read that one launcher. With the tray option on, these timer
requests also run while the window is hidden.

A launcher you hide in Settings is not checked, and nothing is asked online for it.

**What GOG, Blizzard and Modrinth can learn:** GOG receives the list of GOG
games installed on your PC; Blizzard (Battle.net) receives the product codes
of your installed Battle.net games and their region; Modrinth receives the
list of mods and pack files in your Modrinth-pack instances with their
Minecraft version and loader. Each sees your IP address with it. Nothing is
sent for Steam, Epic, EA, Ubisoft, Riot, Wargaming, Rockstar or Age of the
Ring: their status comes only from files, registry keys and running
processes on your PC.

**What is never sent:** your game names, install paths, play times, disk
sizes, Windows user name, the lists of ignored games and hidden launchers, your
settings, and the crash log.

**Hand-offs to launchers.** The Update, Launch and Open buttons pass a link
(`steam://`, `goggalaxy://`, `origin2://`, `uplay://`, `battlenet://`) or
start the launcher's own exe (Launch on GOG, EA and native Ubisoft games
starts the game's exe). What that launcher then does online is
governed by that launcher's own privacy policy, not this one.

**What's new** in a Steam game's window opens
`https://store.steampowered.com/news/app/<appid>` in your default browser, only when
you click it. Valve then sees that visit like any other in your browser, including
which game's page it is.

**No web view.** The app is a native program drawn with Direct3D 12. It does not
use the Microsoft Edge WebView2 Runtime, and its installer is set not to download
it (UNVERIFIED on a PC without WebView2). Fonts and the app's own icons are built in;
Chinese, Japanese and Korean names use the fonts of Windows.

## What is stored on your PC

| What | Where | Written when |
|---|---|---|
| Crash / error log (one line per entry, with a timestamp) | `%APPDATA%\LaunchPilot\crash.log` | When the app crashes, cannot open its window, cannot create the tray icon, cannot read (a part of) its preferences or the old app's, a cover picture makes the picture reader fail, or an update of LaunchPilot itself fails or starts its installer |
| Background settings (`tray`, `notify` flags) | `%APPDATA%\LaunchPilot\settings.json` (written via `settings.json.tmp`) | When you change a background option in Settings |
| Start with Windows | Registry value `LaunchPilot` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (the app path in quotes plus `--minimized`). If Task Manager had switched the entry off, turning the option on also resets LaunchPilot's value under `...\Explorer\StartupApproved\Run`; an old all-users (HKLM) `Run` value pointing at this exe is deleted if the process may. Windows keeps the `StartupApproved` value after uninstall | Only while start-with-Windows is on; turning it off removes the value |
| Interface preferences: theme, text size, auto-refresh interval, layout, sort order, order of launchers, **launchers you hid**, single-key shortcuts on/off, quiet hours (on/off, start and end time), whether the introduction was closed and whether the old app's choices were taken over; the **name, launcher and id of each game you chose to ignore**, and the build it was ignored at where known; the **launcher, id, name and status of every game** from the last check, with its time (for the "what changed" line); and the latest 200 entries of **Recent changes** (game name, what changed, when a check noticed it), which you can clear in that dialog | `%APPDATA%\LaunchPilot\ui.json` (written via `ui.json.tmp`). If a part of it cannot be read, a copy of the file as it was stays next to it as `ui.json.bad` | When you change one, and after every check |
| Library report | Your clipboard | Only when you click **Copy report** |
| Library JSON (launcher, game id, name, status and build of each game; no folder paths, sizes, play times or user name) | Your clipboard | Only when you click **Copy library as JSON**. Where it goes from there is up to you; LaunchPilot sends it nowhere |
| Leftover folder paths | Your clipboard | Only when you click **Copy path** or **Copy all paths** |
| Update installer | `%TEMP%\LaunchPilot-native-update-<random>\LaunchPilot-setup.exe` | Only when you click **Install & restart**, after the download was verified. Removed the next time LaunchPilot starts |

Windows or the graphics driver may keep a shader cache of its own for a program
that uses Direct3D. UNVERIFIED: not looked at for LaunchPilot.

None of these files is uploaded anywhere. `crash.log` leaves your PC only if
you attach it to a bug report yourself.

**Updating from 0.9.x: your choices are taken over.** Up to 0.9.7 the interface
preferences were in the web view's local storage. On its first start the native app
reads them from
`%LOCALAPPDATA%\dev.mmedv.launchpilot\EBWebView\Default\Local Storage\leveldb`
and puts them into `ui.json`: theme, text size, refresh interval, layout, sort,
launcher order, ignored updates, quiet hours, single-key shortcuts, "introduction
seen" and the last check. "Updates first" is not taken over; the native app has no
such setting. It happens once (again at the next start if the files could not be
read), only reads those files, and sends nothing. `settings.json` and the
start-with-Windows value are the same ones as before. UNVERIFIED with a real 0.9.x
installation; tested with files written by Microsoft Edge.

The old web view folder is not deleted by the update. It still holds the old
preferences, including the game names in them, until you remove it as described next.

**Removing it all.** The uninstaller (Settings > Apps) always removes the
start-with-Windows `Run` value. With **Delete the application data** ticked it
is written to remove `%APPDATA%\LaunchPilot` (`ui.json`, `settings.json`,
`crash.log`) and the old web view folder `%LOCALAPPDATA%\dev.mmedv.launchpilot`
too, but this is UNVERIFIED: it has not been tested on a built installer yet. Check
after uninstalling and delete the folders by hand if they are still there.

## Optional background features (all off by default)

In Settings you can turn on:

- **Tray icon**: the app keeps running after you close the window, and the
  refresh timer (including the GOG / Blizzard / Modrinth / GitHub requests above) keeps
  running while it is hidden.
- **Update notifications**: local Windows toasts that show game names from
  your own library. They are shown by Windows on your PC; nothing is sent.
- **Start with Windows**: adds the `Run` value described above.
- **Quiet hours** for those notifications, using this PC's clock. Stored in
  `ui.json` (see the table).

The Workshop note on Steam rows, Disk usage, Copy library as JSON, Compare
with another PC, Copy all paths, Recent changes and the tray's **Update all…**
entry add **no network request**: they read files already on your
PC (`steamapps\workshop\appworkshop_<appid>.acf`), data the last check already
loaded, and free space per drive. Text pasted into Compare is only read in the
window and is not saved.

**Covers.** For installed Steam games LaunchPilot shows covers, banners and logos
that Steam has already cached on this PC. It reads them from
`<Steam>\appcache\librarycache\<appid>\` and from nowhere else, keeps the ones
on screen in memory only, and never downloads, copies or changes them. A game
whose picture is not in that folder, and every game of another launcher, is
shown without one, with the icon of its own program where one is found. This adds **no network request** and stores nothing.

## Newly read files

Since 0.10.1 LaunchPilot also reads these. It adds **no network
request**, changes none of them and stores none of it.

| File | What is used |
|---|---|
| `<Steam>\appcache\appinfo\appinfo_<xx>.vdf` | Whether Steam calls an installed app a game, a tool or an application |
| `<Steam>\userdata\<account>\config\librarycache\<appid>.json` | Title and date of the newest update post Steam cached for an installed game. Other activity in that file is not used |
| `<Steam>\logs\content_log.txt` and `content_log.previous.txt`, only while Steam has an unfinished update | The last state Steam logged for that game (running, paused, ...) |
| `%LOCALAPPDATA%\EpicGamesLauncher\Saved\Config\WindowsEditor\GameUserSettings.ini` | Only its `LastPlayedGame` lines (game id and time). The file also holds your Epic account id and sign-in data; LaunchPilot reads past them and does not use, keep, show or send them |
| `%ProgramData%\Battle.net\Agent\aggregate.json` | Product code and last-played time of each installed Battle.net game |

## Changes to this policy

Any change to what LaunchPilot sends or stores is listed in
[CHANGELOG.md](CHANGELOG.md) under a **Privacy** tag and in the release notes
of the version that makes it. This file is updated in the same release.
