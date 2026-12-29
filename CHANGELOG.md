# Changelog

All notable changes to LaunchPilot. Entries tagged **Privacy** change what
LaunchPilot sends over the network or stores on your PC; [PRIVACY.md](PRIVACY.md)
is updated in the same release. Releases before v0.7.0 have no entries here
(see the git history).

## 0.10.7 - 2026-12-29

UNVERIFIED: not seen in the running app.

- **Privacy**: a failed update of LaunchPilot, and the start of its installer, are now noted in
  `%APPDATA%\LaunchPilot\crash.log`.
- The installer now carries a GitHub build attestation; README says how to check it.
- Dependency patch releases.

## 0.10.6 - 2026-12-28

UNVERIFIED: not seen in the running app.

- Epic Games: a manifest that cannot be read is now reported instead of its game silently missing.

## 0.10.5 - 2026-12-28

UNVERIFIED: not seen in the running app.

- Steam and Wargaming games shown as "Unknown" now say why.
- Wargaming: a game whose game_info.xml cannot be read stays in the list as "Unknown" instead of
  disappearing.

## 0.10.4 - 2026-12-28

UNVERIFIED: nothing in this section was seen in the running app. It has automated tests, except
the Ubisoft fix.

- Prism Launcher: an instance with a long folder name in non-Latin or accented letters is listed
  again (0.10.3 dropped it).
- Prism Launcher mods: a pinned version that is not in Modrinth's list for the instance's
  Minecraft version and loader is now "Unknown" instead of "Update available". Mod addresses are
  read only when they start with https://cdn.modrinth.com/data/.
- Steam: a library that cannot be read is now reported instead of its games silently missing.
- Ubisoft Connect: a game whose folder on a local drive is gone is no longer listed.
- Rockstar: the launcher is started only from a local drive.
- Age of the Ring: only a number is taken as the installed version.

## 0.10.3 - 2026-12-27

UNVERIFIED: nothing in this section was seen in the running app. It has automated tests.

### Security
- Started as administrator, LaunchPilot no longer starts anything: Update, Open, Launch and
  What's new say to start it normally instead. Any program of yours can change which program
  they start, and that one would have got administrator rights without a question. With UAC
  switched off, or on the built-in Administrator account, nothing changes. For the
  same reason the running dot of Ubisoft Connect can be missing then.
- When an old all-users startup entry is left, the message points to Task Manager and no
  longer asks you to start LaunchPilot as administrator.
- Names, versions and reasons from launcher files are cut at a fixed length and lose line
  breaks and marks that turn the direction of text. A game whose id LaunchPilot could not use
  anyway is no longer listed.
- Answers from GOG, Blizzard, Modrinth and GitHub over 8 MiB are refused; the status is then
  "Unknown", or comes from an earlier answer.
- LaunchPilot's own update is only downloaded from this project's releases on GitHub. The
  signature is checked as before.

## 0.10.2 - 2026-12-26

UNVERIFIED: nothing in this section was seen in the running app. It has automated tests, and the
motion was checked frame by frame in them.

### Changed
- A cover rises a little under the pointer and sits down when it is pressed.
- A game's window grows out of its cover and goes back into it when it closes. Clicks, keys
  and the focus do not wait for it.
- The strip under a Steam cover says "Asking" while a request to update is on its way, then
  "Asked" or "Failed". The Update button in a game's window says the same in full, or
  "Opening" and "Opened" with the name of a launcher that is only opened. LaunchPilot does
  not know how a download goes after that, so it shows no progress for it.
- With animations turned off in Windows, or with a contrast theme, nothing of this moves.

### Fixes
- A double click on Update, Launch or Ignore in the right-click menu of a game does that
  once and no longer opens the game that lies under the menu.
- A Ubisoft game installed through Steam is shown once, in its Steam row, on the Overview,
  in All games, in their counts and in the copied report. The two are matched by Steam's
  own app id, never by name. The page of Ubisoft Connect and its number in the sidebar
  still have every game, and when Steam is hidden the game is shown under Ubisoft Connect.
  A search for "Ubisoft" in All games no longer finds the games shown in their Steam row.
- A running Steam download shows its size, but no percentage, progress bar or amount left.
  Steam saves those numbers when a download starts or stops, so they stood still.
- A game Steam is installing for the first time is no longer taken for a waiting update: it
  is listed as "Unknown" with the reason, without an Update button, a notification or a
  place in Update all.
- EA games installed through Steam are no longer listed under the EA app too. UNVERIFIED with
  a real game: none is installed on the PC this was made on.
- When a check failed, the message after a refresh says so and no longer just "no updates",
  while the list still shows updates from the check before.
- Leftover folders: the tip on an unknown size also names a folder that cannot be read as a
  possible reason.

## 0.10.1 - 2026-12-26

UNVERIFIED: nothing in this section was seen in the running app. The window parts have
automated tests and pictures drawn without a window; the readers were run on the real
files of one PC.

### Added
- **What's new** in a Steam game's window opens the game's news page on
  store.steampowered.com in your browser. Above it is the title and date of the newest
  update post Steam has cached on this PC, when there is one; it may be older than the
  update that waits. **Privacy:** the title comes from Steam's local
  `userdata\<account>\config\librarycache\<appid>.json`; LaunchPilot itself makes no
  new request.
- Epic games show when they were last played, while the older Epic launcher is in
  use. **Privacy:** read from its local `GameUserSettings.ini`; that file also holds
  account ids and sign-in data, which LaunchPilot does not use, keep or show.
- Battle.net games show when they were last played. **Privacy:** read from the
  Battle.net Agent's local file `aggregate.json`.
- Right-click a game for Update, Launch, Ignore and Restore, as far as the game has them.
- The strip under the cover of a waiting Steam game is its Update button.
- The page of a launcher whose check failed has buttons to check it again and to open it.
- The taskbar button shows again how many requests of Update all are sent. UNVERIFIED on
  a real taskbar.
- If the window cannot be opened with the graphics card, LaunchPilot tries once more with
  the software renderer of Windows. UNVERIFIED with a real broken driver.

### Changed
- Steam tools and applications (benchmarks, wallpaper programs, ...) are no longer
  the Overview's featured game. They keep their row and their updates are counted
  as before. **Privacy:** for this LaunchPilot now reads the app type from Steam's
  local app index (`appcache\appinfo\`). An older Steam client without that folder
  works as before.
- During the first check the Overview shows how many launchers have answered.
- In a tall window the Overview shows more lines of covers. In a low window or with large
  text its picture is smaller, and Update, Launch and Ignore stay in view.
- In a wide window the columns of the list stay together. Sorted by "Recently updated" or
  "Most played", its last column shows that value.
- The icon of the launcher stands beside the status under a cover, not on the picture, and
  is left out on the page of one launcher.
- With a Windows contrast theme, games are always shown as a list, not as empty covers,
  and Settings do not offer covers.
- Settings use the same controls as the rest of the window.
- The web-based app of 0.9.x is removed from the source code. The installed app
  and its installer stay the same; the last web version is the tag `v0.9.7`.

### Fixes
- A Steam update that is paused or suspended is no longer shown as "Updating". It is
  listed as waiting, with a note and the size that is left to download. **Privacy:** when
  an update has started, LaunchPilot reads Steam's local `logs\content_log.txt` (and
  `content_log.previous.txt`) to see whether Steam is working on it. UNVERIFIED with a
  paused update in a real game manifest.
- Ubisoft games installed through Steam say that their update status is on their
  Steam row. They are still listed under both launchers.
- "Install & restart" shows the window again also when LaunchPilot was started with
  Windows. UNVERIFIED with a real installer.
- The games of a launcher you uninstalled leave the stored last check, so they cause no
  wrong "Recent changes" lines if it comes back.
- Leftover folders: a Steam library with a manifest that does not name its game folder
  no longer has any game folder listed as a leftover.
- Battle.net games have the name Battle.net itself gives them ("Overwatch", not
  "Overwatch 2").
- Wargaming: a note says when Game Center is closed, because its statuses are then
  only as new as its last check.
- Overview: the download size under "Also waiting" counts the same games as the
  number next to it.
- Chinese, Japanese and Korean names are drawn with the fonts of Windows, read when
  the first such name is shown, instead of boxes.
- Long launcher names in the sidebar take a second line instead of ending in "…".
- What is known about a waiting update is put in fewer words where it does not fit, on
  cards and in the list, so the day of a scheduled update is no longer cut.
- A double click on an Update button sends one request and opens nothing, and the button
  keeps the keyboard focus while the request runs.
- A message from before no longer appears in a dialog that is opened later.
- Turning animations off or on in Windows takes effect while LaunchPilot runs.

## 0.10.0 - 2026-12-25

LaunchPilot is rewritten as a native Rust app. UNVERIFIED: nothing in this
section was seen in the installed app; it has automated tests and pictures drawn
without a window.

### Changed
- The app is a native program drawn with Direct3D 12; it no longer uses WebView2.
- New look: game covers from Steam's local cache, with Covers and List layouts.
  The launcher-grouped layouts and the "updates first" setting are gone.
- **Privacy:** on the first start your choices are copied from the old app's local
  storage to `%APPDATA%\LaunchPilot\ui.json`. The old storage stays on the PC until
  you uninstall with "Delete the application data" ticked.
- **Privacy:** `ui.json` also holds the launchers you hide and the latest 200 entries
  of Recent changes. A hidden launcher is not checked, and nothing is asked online for it.
- **Privacy:** LaunchPilot's own update check and download now send the User-Agent
  `LaunchPilot`, and the installer is downloaded from `github.com`, not `api.github.com`.
- The taskbar button no longer shows the progress of Update all.

## 0.9.7 - 2026-12-23

UNVERIFIED: nothing in this section was seen in the running app. The sort and
shortcut rules have automated tests. The look, focus and keyboard behaviour
were checked in headless Microsoft Edge with made-up launcher data; no real
screen reader or voice control was used.

### Added
- Sort by "Recently updated (Steam)": inside each launcher, the games Steam
  updated last come first. Only Steam reports this date, so other launchers'
  games, and Steam games without a date, are ordered by name.
- **Privacy:** Settings > Keyboard shortcuts has a new "Single-key shortcuts"
  switch (on by default). Off, J and K do nothing; the arrow keys still work
  inside the list. The choice is stored on this PC as `lp.singleKeys`.

### Changed
- Closing Disk usage, Compare or Leftover folders goes back to Settings, on
  the button that opened it, instead of the main window.
- Dialogs are wider with slightly larger titles, and a checkbox stays next to
  the first line of a long label.
- In the top bar only the pending-update count is amber, not the whole line.
- The "Working 1/3…" text on Update all is no longer faded.
- Small text changes: launcher headers say "size known for 3 of 5", "Not found
  on this PC" has the same arrow as the other sections, and the top and bottom
  bars use the normal text font.

### Security
- Age of the Ring, the Wargaming Game Center fallback and the Riot Client are
  only started when the program and its folder belong to you, Administrators,
  SYSTEM or TrustedInstaller and no other single account can write to them.
  Otherwise Open / Update shows an error that says why. Links in the path are
  resolved first, and the real file is the one checked and started. This stops a program
  planted by another standard account in a folder of its own. It gives **no
  protection** in a folder that Everyone, Users or Authenticated Users can
  write to: LaunchPilot still starts the program there, because normal
  installs on a data drive look like that (both Age of the Ring and Game
  Center on the test machine do). SECURITY.md lists this, and which harmless
  installs are refused (for example files from an earlier Windows
  installation).
  UNVERIFIED: Open and Update were not clicked, no second Windows account was
  tried, and Riot was not installed.
- Links to launchers are limited to the five schemes LaunchPilot uses
  (`steam`, `goggalaxy`, `origin2`, `uplay`, `battlenet`).

### Fixes
- Accessibility: the spoken names of the "Open launcher" and row "Restore"
  buttons now start with the text on the button, and the name of Update all
  follows its "Working 1/3…" text, so voice control can match them.
- Enter closes the welcome dialog again right after it opens (since 0.9.6 it
  needed Tab first).
- Tabbing through a long dialog no longer leaves the focused control behind
  the button bar at the bottom.
- Holding Enter presses a button only once. Before, closing a dialog with a
  held Enter could open another one straight away.
- Screen readers: messages that appear while a dialog is open (for example
  "Steam moved down" or "Text size 110%" in Settings) are now announced from
  inside the dialog; before, they were hidden from screen readers.
- Screen readers: the same filter result twice in a row is announced again,
  and a filter result no longer replaces another message announced just before.
- The shortcut list and the introduction now say when J/K and the arrow keys
  work (focus in the list; J/K also when nothing has focus).
- A Steam game whose manifest has 0 as its update date no longer shows
  "Updated" with a 1970 date, in the list or in Copy report.
- A launcher with an empty list now says "no installed games found" instead of
  "game list read: no installed games": for Epic, an unreadable folder also
  gives an empty list.
- **Privacy:** GOG build checks reuse a good answer for 10 minutes instead of
  asking again on every refresh. While GOG cannot be reached, an answer up to
  6 hours old is used and the row says how old it is, and the lookups stop
  after the first group of 8 that gets no answer, so a refresh without a
  connection no longer waits for every game. UNVERIFIED against the live GOG
  server; tested with made-up answers.
- Steam: a manifest whose app id differs from its file name is ignored, and a
  game with a manifest in two libraries is listed once (the most recently
  updated one), so two rows can no longer share one id. "Leftovers" reports no
  install folders for a library that holds such a mismatched manifest.
- Error messages also hide the Windows user name when it has non-English
  letters in a different case (`Émile` / `émile`).
- Without a usable `APPDATA` folder, settings and the crash log are no longer
  written to the current folder; saving a setting shows an error instead.
- Epic Games: the "changed its library format" message now needs the newer
  launcher's library file (`installations.jsonl`), not just its folder, so a
  leftover folder no longer brings it up. When old manifests exist too, the
  games are still listed; if that file is newer than all of them, the section
  adds that the list may be out of date.
  UNVERIFIED on a real install of the newer launcher.
- Steam: when a library is skipped because it is on a network drive or a drive
  that is not connected, the Steam section says so. UNVERIFIED: not seen in the
  running app.
- Starting a program from a network drive is still refused, but the message now
  says why (for example "it is on a network share") instead of "not a local
  path".
- Riot Client, Age of the Ring and the Wargaming fallback on a removable drive:
  Open now says "it is on a removable drive" instead of "not found", and Age of
  the Ring's section is shown again there. They are still not started.
  UNVERIFIED on a real removable drive.

### Documentation
- SUPPORT and the in-app text now say that mod checks cover only PrismLauncher
  instances where a Modrinth pack index is found, and that notifications are
  held back only while the window reports itself visible and focused.

## 0.9.6 - 2026-12-23

### Fixes
- Wargaming Game Center: Open and Update now start `wgc.exe` from the
  `wgc://` link handler Game Center registers in Windows, falling back to the
  usual `<drive>:\Wargaming.net\GameCenter` folder. The `wgc_path.dat` file,
  which any account on the PC can edit, is no longer used to pick the program
  to run. UNVERIFIED: Open/Update were not clicked; the registry value was
  only read and the path check is unit-tested.
- Epic Games: when the `.item` manifests are missing but the newer Epic
  launcher's data folder (`%LOCALAPPDATA%\com.epicgames.eglv2`) exists, the
  Epic section now says "Epic changed its library format; LaunchPilot cannot
  read it yet" instead of showing no games. That folder alone also counts as
  Epic being installed. The new format is not read. UNVERIFIED: based on a
  report from another project (Playnite issue #4448) that Epic Games Launcher
  0.127.0 moves to that folder; no install with the new format was available,
  so this was only tested with made-up folders.

### Documentation
- README, PRIVACY, SECURITY and CONTRIBUTING corrected to match the code:
  Prism per-mod checks need a `modrinth.index.json` at the instance root,
  `minecraft\` or `.minecraft\` (the copy under `mrpack\` is not read, so it
  is unverified on a real pack); the 10-minute (Battle.net) and 6-hour (Prism)
  reuse applies only to good answers; the running dot is never filled for
  Rockstar; `lp.lastSeen` holds every game's name; GOG requests depend on
  GOG's registry key, not Galaxy; start-with-Windows can reset Task Manager's
  switch and remove an old all-users entry; and the in-app message after a
  failed LaunchPilot update check now says it is retried on the next automatic
  refresh or start (a manual refresh does not retry it).
- The uninstaller's removal of `%APPDATA%\LaunchPilot` (from 0.9.3) is still
  UNVERIFIED on a built installer; PRIVACY.md now says so.

### Security
- In-app updates now require the update's signature to name the version being
  offered (`requireSignedVersion`). Before, someone who could change the
  release's `latest.json` (but not the signing key) could offer an old signed
  LaunchPilot installer as a "new" version. This only protects copies that
  already have this change: older versions still accept such a downgrade until
  they update past it. The v0.9.5 signature was checked to carry its version.
  UNVERIFIED: no in-app update was run with this setting.
- Age of the Ring and the Wargaming Game Center fallback are now only looked
  for on fixed drives (not USB sticks or other removable drives), and the Riot
  Client path from `RiotClientInstalls.json` must be on a fixed drive. These
  three paths come from places other accounts on the PC can write, so if one
  of them needs administrator rights LaunchPilot no longer passes it to the
  Windows UAC prompt; it shows an error instead. A Wargaming Game Center found
  through its registered `wgc://` handler is unchanged. UNVERIFIED: Open and
  Update were not clicked for these launchers.
- Starting a program now refuses anything that is not a full path on a local
  drive (no bare names like `cmd.exe`, no network shares).
- Steam libraries on network shares or network drives are skipped, and a
  Steam manifest's install folder can no longer point outside the library
  (`..`, network paths). Games in a library on a network drive no longer
  appear, the same rule the other launchers already follow.
- Files from other launchers (manifests, VDF, JSON, XML, logs) larger than
  8 MiB are treated as unreadable instead of being loaded whole; the row then
  shows its usual "unreadable" reason. A Battle.net client log over 8 MiB means
  an update in progress is not detected.
- **Privacy:** Modrinth mod checks for PrismLauncher packs are de-duplicated,
  capped at 500 per instance (the row says so when the cap is hit), and each
  answer is reused for 6 hours instead of being asked again on every refresh.
  UNVERIFIED against the live Modrinth API.
- Content Security Policy: added `frame-ancestors 'none'`. UNVERIFIED in the
  running app.

### Build and CI
- The release workflow runs only on a `v*` tag, two release runs no longer
  overlap, and the signing key is no longer in the environment while the
  frontend (tsc + vite and their npm packages) is built: the bundle step
  reuses the frontend built earlier. UNVERIFIED: the workflow was not run;
  if the bundle-only config is not picked up, the release build fails rather
  than signing anything. Moving the key into a protected GitHub environment
  is an owner TODO (CONTRIBUTING.md).
- CI and the release workflow now run the frontend logic tests (`npm test`).

### Accessibility and design
Nothing below was looked at in the running app; contrast figures are computed
from the CSS colour values. Visual rendering is UNVERIFIED throughout.

- The welcome dialog now opens at its title instead of scrolled down to
  "Got it" (focus starts on the title). Dialog buttons (Got it, Close, Cancel,
  Send update requests) sit in a bar stuck to the bottom of the dialog, so
  Settings' Close is always in view. UNVERIFIED in the app.
- Buttons have a visible edge: the border is now the same grey as inputs and
  chips (3.0 to 3.5:1 against the background in both themes, was 1.2 to 1.3:1).
  Quiet buttons inside dialogs (Disk usage, Copy library as JSON, Show the
  introduction again, ...) get that edge and full-strength text.
- The keyboard focus ring on Update all, Send update requests and a hovered
  Update button is now off-white/dark ink with a small gap instead of amber
  on amber. The compare text box now gets the app's focus ring too.
- Windows contrast themes: an "Update available" pill in a launcher whose check
  failed (old data) is no longer outlined like a live one; it is shown in the
  theme's grey. The Update all button's focus ring uses the text colour there.
  UNVERIFIED: no contrast theme was switched on.
- The not-enough-disk-space warning and settings/compare errors start with
  "!" so they no longer rely on amber alone (screen readers skip the mark).
- Quiet-hours fields are greyed out and cannot be changed while "Notify me
  when a new update is found" is off, since they do nothing then. The saved
  times are kept.
- Screen readers now hear the result of filtering ("12 games shown.", "No
  games match ...", "Filter cleared, all games shown.") half a second after
  typing in the filter, pressing a status chip or Esc. UNVERIFIED with a real
  screen reader.
- The Steam row button is named "Update <game>: asks Steam to verify it" for
  screen readers, matching what it really does (the tooltip already said so).
- J/K no longer move through the list while a toolbar button, chip or other
  control has focus; they work in the list and when nothing has focus (WCAG
  2.1.4). Arrow keys and Enter were already limited to the list.
- Toolbar icons, launcher/game icons and the open/close chevrons now grow with
  the text size (Ctrl+Plus); at 100% they stay 16px / 6px.

### Screenshots
- `docs/screenshot.png` and every `docs/ph/*.png` still show v0.9.0 and were
  not retaken. `docs/ph/05-first-run-privacy.png` shows the old claim that
  nothing about your library leaves the PC, which is no longer true; it is
  marked do-not-publish in `docs/ph-gallery-plan.md`, and the README notes
  its screenshot is from v0.9.0.

## 0.9.5 - 2026-12-22

### Fixes
- A hidden start (autostart / tray) no longer takes the foreground window: the
  window is created with `focus: false`; opening it from the tray still focuses
  it. Checked with a hidden start: the window and its WebView2 child were no longer
  activated (with `focus: true` they were). The original foreground steal
  seen in the 0.9.4 smoke test did not recur in either run, so the effect on
  a real autostart is UNVERIFIED.
- Update toasts in tray mode: the check now skips a toast only while the page
  reports both visible and focused. UNVERIFIED: no real toast was triggered.
  In the hidden test window the page still reported "visible", so this change
  alone does nothing there; it relies on the hidden start no longer taking
  focus (first item). A window that was focused and then closed to the tray
  was not tested.
- Compare with another PC: an over-long name, id or launcher now says it is
  too long instead of "missing".
- PRIVACY.md: the PrismLauncher check is described as cached for 6 hours.

## 0.9.4 - 2026-12-22

### Features
- Steam rows note "N Workshop items not on the latest version" when
  `steamapps\workshop\appworkshop_<appid>.acf` lists items whose installed
  manifest differs from the latest one Steam has seen. It never changes the
  game's status. That state has not been seen on a real install yet (every
  item matched on the test machine), so it is inferred from the file's keys.
- Settings > Library: **Disk usage** (the sizes launchers already report, per
  launcher, plus Steam libraries per drive with free space; games without a
  size are counted, never estimated), **Copy library as JSON** (launcher, id,
  name, status, build; no folder paths) and **Compare with another PC** (paste
  the other PC's JSON to see games only here, only there, or on a different
  build). Pasted text is size-limited, checked field by field and shown as
  plain text.
- **Privacy:** quiet hours for update notifications (off by default, stored
  on this PC as `lp.quietHours`). An update found during them is notified when
  they end, if it is still pending.
- Tray menu: **Update all…** brings the window forward and opens the usual
  confirmation; it never starts updates by itself. While Update all runs, the
  taskbar button shows how many requests were sent (not download progress).
- Leftover folders: **Copy all paths**.
- Nothing in this list adds a network request.

### Fixes
- Battle.net: a folder shared by several games (World of Warcraft retail and
  Classic) no longer gives every row the first game's status; each row uses
  its own product's line of `.build.info`, or is Unknown with a reason.
- Battle.net is faster: one HTTP connection is reused across refreshes (GOG
  uses it too), and Blizzard's answer is reused for 10 minutes. When Blizzard
  cannot be reached, an answer up to 6 hours old is used and the row says how
  old it is; an older one is never used.
- **Privacy:** Battle.net games are therefore no longer checked on every
  refresh: a good answer is reused for 10 minutes per game (in memory, so a
  restart asks again); while Blizzard cannot be reached, every refresh asks
  again. Same host, same request contents.
- Steam play time no longer disappears while Steam is closed (the account
  that used Steam last is read).
- A copy started with Windows (`--minimized`) shows the fatal-error box
  again once it has started; only a failure during startup stays silent.
- "What changed" no longer loses a launcher's earlier state when one check
  of it fails, so the next good check still reports new and finished updates.
- Rows no longer move under the mouse pointer: refresh results wait while the
  pointer is over the list (up to 15 seconds after it last moved).
- The tray tooltip keeps counting the updates of a launcher whose latest
  check failed (its last list is still shown in the window).
- The "Start with Windows" box shows the real state after a turn-off that
  only half worked.
- "Copy path" in the leftovers dialog works when the clipboard API fails.
- Leftovers no longer lists shader caches of non-Steam shortcuts, the folder
  of a game whose old manifest stores a full path, or every game of a library
  that could not be read for a moment.
- `%USERPROFILE%` in copied paths and messages replaces only the whole
  profile folder, not the start of a longer folder name.

### Dependencies
- Tauri 2.13 (crate 2.13.1, @tauri-apps/api 2.13.0, CLI 2.13.1; tilde-pinned), tauri-build 2.8.1,
  plugin-process 2.4.0, single-instance 2.5.5. Tauri 2.13's default permission
  set also allows `resolve_external_bin` and four tray commands that the
  window never uses; they are denied explicitly in `capabilities/default.json`.
  UNVERIFIED in the running app: the tray menu and a real self-update with
  the new updater build.
- base64 0.23, winreg 0.56, windows-sys 0.61, TypeScript 7.1.2.
- Development builds use line-table debug info (`[profile.dev]`), which keeps
  `target\debug` much smaller. Release builds are unchanged.

### Repository
- Release workflow: a failing `gh` check of the existing release now stops
  the job instead of counting as "no release yet".
- MIT license (`LICENSE`), declared in `Cargo.toml` and `package.json`.

## 0.9.3 - 2026-12-22

### Launchers
- **Privacy:** Battle.net now shows a real "Update available" / "Up to date".
  On every refresh, one request per installed Battle.net game goes to
  `<region>.version.battle.net` with that game's product code (e.g. `s2`) and
  your install's region. A differing build alone is not enough: "Update
  available" needs Blizzard's build number to be higher, otherwise the row says
  Unknown and why. The "update pending" case has not been seen on a real
  install yet.
- Steam rows show play time ("Played about N h") read from Steam's own
  `localconfig.vdf`. The unit (minutes) is inferred, hence "about". Nothing
  is sent anywhere.
- Prism: the GitHub release check gets a 10 s timeout with one retry, reuses
  a good result for 6 hours without asking again; when GitHub cannot be
  reached it compares with the last good result of this session, however
  old, and says so. It also says why when it cannot answer
  (rate limit, network). The installed version is read from the exe instead of
  PowerShell. Two-part tags like `13.0` compare correctly.
- GOG: a game installed from a beta branch shows Unknown with a reason instead
  of a permanent "Update available".
- Ubisoft: if the process query fails, the running state falls back to a
  process snapshot instead of reporting "not running".
- Wargaming: paths in `preferences.xml` are only trusted on local drives.

### App
- Unknown rows show "Why unknown: ..." where the backend can explain it.
- New **Leftovers** list in Settings: orphaned Steam game folders, shader
  caches and stuck downloads with no matching game. It only lists; LaunchPilot
  never deletes anything.
- Per-launcher "data from" time, last good list kept (marked old, with an
  error banner) when a refresh fails, and a "what changed" line.
- Keyboard: J/K and arrow keys move between rows. Compact density option,
  launcher order buttons in Settings, clearer first-run and empty states.
- Lanes keep re-ordering by urgency; 1500-game libraries rebuild in well under
  a second; the page scrolls at 150 %+ text and no longer clips lane titles;
  the scrollbar is visible in forced-colors mode; catch-up refresh after
  sleep.
- Start with Windows writes only a quoted value under `HKCU\...\Run`, and the
  checkbox reads the same value (previously an elevated run could leave an
  unquoted HKLM entry that could not be turned off).
- Error messages show `%USERPROFILE%` instead of your user folder.
- Epic, EA, Ubisoft and Age of the Ring rows say why they are Unknown (their
  local files carry no update information).
- A hidden start with `--minimized` (autostart) that fails to create the
  window now only writes `crash.log` instead of putting an error box on the
  desktop at boot.
- **Privacy** (documentation only): PRIVACY.md now lists the GitHub redirect host
  `release-assets.githubusercontent.com` and notes that the WebView2 runtime may
  contact Microsoft on its own.

### Security
- Rust dependencies: serde_json 1.0.157 (stack overflow on deeply nested JSON,
  RUSTSEC-2026-0650; also RUSTSEC-2026-0649 and -0659), url 2.5.9
  (RUSTSEC-2026-0592), cookie 0.18.4 (RUSTSEC-2026-0594), serde 1.0.230.
- Build tooling: vite 8.4.5 and source-map-js 1.3.0 (advisories in the
  development server and build step; neither ships in the installer).

### Installer
- Uninstalling with **Delete the application data** ticked now also removes
  `%APPDATA%\LaunchPilot` (settings and crash log). Updates and uninstalls
  without the box ticked keep it. UNVERIFIED: not yet tested on a built
  installer (manual check in CONTRIBUTING.md; then drop this sentence and
  update "Removing it all" in PRIVACY.md).

### Build and CI
- CI fails when a Tauri npm package and its crate differ in major.minor
  (`@tauri-apps/api`/`tauri`, `plugin-updater`, `plugin-process`), instead of
  the release build failing after a tag.
- CI runs `npm audit` on runtime dependencies (high and critical) and
  `cargo deny` for RustSec advisories.
- Release notes and the in-app update notes are taken from this file.
- Dependabot groups Tauri updates per ecosystem and skips reqwest 0.13
  (keeps the bundled certificate roots) and windows-sys beyond 0.61.
- SECURITY.md, CONTRIBUTING.md and a pull request template.

## 0.9.2 - 2026-12-01

### Docs and privacy text
- **Privacy:** corrected a false claim. The onboarding text, PRIVACY.md, README
  and landing page said nothing about your library leaves the PC. In fact, on
  every refresh the ids of installed GOG games are sent to GOG, and the Modrinth
  project ids of files in Modrinth-pack PrismLauncher instances (with the
  instance's Minecraft version and loader) are sent to Modrinth. PRIVACY.md now
  lists every outbound request and every local write (including the WebView
  local storage and the ignore list).
- Update wording now says what really happens per launcher: only Steam gets a
  per-game request (`steam://validate`, a file verification); GOG Galaxy opens
  on the game's page; the other launchers are only opened. Update all opens an
  open-only launcher once instead of once per game.
- Docs: the installer is not Authenticode-signed (SmartScreen may warn); only
  self-updates are minisign-signed. Ubisoft's Launch target and Steam/Ubisoft
  game icons are described as a best-match exe heuristic. Riot is described as
  detect-only. The landing page no longer carries a hand-set version.

### Launchers
- Wargaming: reports **Unknown** instead of "Up to date" when no version pair
  was read or `game_info.xml` could not be parsed; finds Game Center through its
  own `wgc_path.dat` (it was not detected on a non-default install folder);
  XML entities in paths are decoded.
- Riot: no longer turns the settings keys of `RiotClientInstalls.json` into
  fake game rows; the client exe is taken from that file instead of a hardcoded
  path. Launcher detected; game list and update status not available.
- Steam: "Steamworks Common Redistributables" (appid 228980) is no longer
  listed as a game.
- GOG: the latest build is taken from the default branch only (a newer beta
  build no longer shows a permanent "Update available"); 2 s connect timeout.
- EA: `DisplayIcon` values that are both quoted and indexed are parsed.
- Battle.net: products missing from the built-in table show their
  `DisplayName` instead of a raw id.
- Protocol links (`steam://`, `goggalaxy://`, `origin2://`, `uplay://`,
  `battlenet://`) are opened with `ShellExecuteW` directly instead of through a
  `powershell.exe` child, so they work where PowerShell is blocked. An exe that
  needs administrator rights now gets Windows' own UAC prompt instead of failing.
- PowerShell queries (Ubisoft running check, PrismLauncher version) are killed
  after 5 s instead of hanging a refresh; Ubisoft skips the query when no
  Ubisoft process is running.
- PrismLauncher: the app counts as outdated only when the installed version is
  lower than the latest release (a two-part tag or a newer local build no
  longer shows "Update available"; unparseable versions are Unknown); the exe
  is found through the installer's `InstallLocation`; Qt-quoted INI values are
  unquoted.
- Epic: the launcher is now detected on installs that register only in the 64-bit registry view (it showed "not found" with games installed); a staging folder on a network (UNC) path is no longer scanned.
- Steam files: nesting depth is limited, so a corrupt `.acf` cannot crash the app.
- A failed settings save no longer removes a tray icon that already existed.
- The unused `opener` plugin and its web-view permission were removed.

### App
- Refresh: one pass at a time (holding F5 no longer floods the backend); a
  launcher check that does not answer within 60 s is shown as failed instead of
  freezing auto-refresh; a slow Retry can no longer overwrite newer data.
- Row messages (errors, "opened ...") survive re-renders.
- Update all sends exactly the set shown in the confirmation; if the list
  changed meanwhile, the dialog is shown again. It cannot run while
  LaunchPilot's own update is installing.
- Ignore covers one pending update and ends by itself once the game is seen up
  to date or on a new build; ignored games stay listed.
- **Privacy:** a notification is no longer repeated for the same update after a
  transient Unknown (e.g. no network after sleep).
- Ctrl+Plus / Ctrl+Minus / Ctrl+0 change text size; "Last checked" shows the
  date when it is not today; invalid dates are no longer shown.

### Build and CI
- New `ci.yml`: version check, `npm ci`, `npm run build`, `cargo test --locked`
  on every pull request and push to `main` (previously tests ran only after a
  release tag was pushed).
- All third-party GitHub Actions pinned to commit SHAs; checkout no longer
  keeps the token in `.git/config`; least-privilege `permissions:`.
- The release workflow refuses to rebuild a version whose release is already
  published, and fails if `index.html` has no version string.
- Dependabot for GitHub Actions, cargo and npm (weekly, grouped).
- `.gitignore`: `.research/`, `.env*`, `*.key`, `*.pem`.

## 0.9.1 - 2026-11-18

- **Privacy:** Modrinth lookups now include the instance's Minecraft version
  and mod loader as query parameters (to match versions the instance can use).
- Update all confirmation shows download size and free space per drive (warns,
  never blocks).
- Rockstar Games Launcher: detected and can be opened (no game list, no update
  status).
- Battle.net: "Updating" detection fixed to match real log lines.
- Packaged build: CSP allows `ipc.localhost`; a panic now shows the
  startup-failure dialog.
- Windows High Contrast (forced-colors) styles.
- README: Epic has no update trigger; Rockstar row added.

## 0.9.0 - 2026-11-18

- **Privacy:** opt-in tray icon (close to tray). With it on, the refresh timer
  and its network lookups keep running while the window is hidden.
- **Privacy:** opt-in update notifications (local Windows toasts with game
  names; nothing sent).
- **Privacy:** opt-in start with Windows: writes `LaunchPilot` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`; removed when turned off.
- **Privacy:** new local `%APPDATA%\LaunchPilot\settings.json`; ignore list,
  theme and sort order stored in WebView local storage.
- Self-update shows a banner and installs only on click (no silent install).
- Async backend with parallel providers; Win32 process snapshot instead of
  `tasklist`; per-launcher errors; single instance; startup error dialog.
- Epic: Update no longer launches a game. Steam download size / progress and
  last played; EA size; GOG install date; network drives skipped. A partial
  Modrinth failure no longer reports "Up to date".
- New UI: lazy icons, Update all progress and confirmation, row errors and
  Retry, light theme, sort, filter, ignore, copy report, keyboard shortcuts.
- Security: `cargo update` cleared 20 advisories (updater plugin 2.11 -> 2.14);
  npm/crate Tauri versions re-aligned.
- CI: version/tag consistency check and `cargo test` in the release workflow.
- The `v0.9.0` tag was moved once after the first release run failed; it
  points to `9ef7fd9`.

## 0.8.3 - 2026-09-29

- Security: `is_safe_id` rejects `.` and `..`; Modrinth project/version ids
  from `modrinth.index.json` are validated before use in a URL; GOG icon lookup
  skips stale registry entries.
- Shared Steam path parsing; Battle.net log read once per refresh; Modrinth and
  GOG lookups run concurrently instead of one by one.
- Launch support and display names come from the backend instead of a
  duplicated frontend list.
- Unit tests for the status decisions (7 -> 46).

## 0.8.2 - 2026-09-19

- Steam: "Updating" uses StateFlags bit 1024 (confirmed on real data), not 256.

## 0.8.1 - 2026-09-19

- Steam: an install in progress is shown as "Updating".
- GOG: registry entries whose install folder no longer exists are skipped.

## 0.8.0 - 2026-09-19

- Launch button for Steam (`steam://rungameid`), GOG, EA and Ubisoft games.
- Epic: live "Updating" detection.
- Launcher and game icons restored (the CSP blocked `data:` images since 0.7.0).
- First-run welcome dialog; PRIVACY.md and SUPPORT.md added; honest error and
  empty states; accessibility pass.

## 0.7.1 - 2026-09-13

- **Privacy:** a crash writes one line to `%APPDATA%\LaunchPilot\crash.log`
  (local only).
- GitHub bug report template.

## 0.7.0 - 2026-09-12

- Redesign: self-hosted IBM Plex fonts (no font CDN), graphite/amber palette
  with amber reserved for actionable updates, monospace numbers.
