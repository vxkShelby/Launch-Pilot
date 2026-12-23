# Security policy

## Supported versions

Only the latest release on the
[Releases page](https://github.com/vxkShelby/Launch-Pilot/releases/latest) gets
fixes. There are no backports: a fix ships as a new version, and installed
copies offer it through the in-app update banner.

## Reporting a vulnerability

Please report privately, not in a public issue:

1. Open the repository's **Security** tab and click **Report a vulnerability**
   (GitHub private vulnerability reporting). Only the maintainer sees the report.
2. If that button is not there (private reporting is not switched on yet), open
   a normal issue that says only "I have a security report, please open a
   private channel". Leave out every detail until a private channel exists.

There is no security email address and no bug bounty. Include the LaunchPilot
version, what an attacker needs (for example "can write to a file under
`%ProgramData%`"), what they gain, and steps to reproduce. Leave your own
install paths and Windows user name out of anything you paste.

You get an answer in the report thread. There is no promised response time;
this is a one-person project.

## What is in scope

LaunchPilot runs as your Windows user, with no service, no elevation of its own
and no server. It reads launcher files, registry keys and process lists, asks a
few public APIs for version numbers ([PRIVACY.md](PRIVACY.md) lists them) and
starts launchers or games when you click a button. Reports are in scope when
they break one of these boundaries:

- **Local data from other programs is untrusted input.** Launcher manifests,
  registry values and data files (Steam `.acf`/VDF, GOG, EA, Epic, Ubisoft,
  Battle.net, Riot, Rockstar, Wargaming, PrismLauncher, Age of the Ring) must not make
  LaunchPilot crash, hang, read outside what it needs, or start a program the
  user did not choose. Examples: a crafted file that makes the Launch or Update
  button run a different exe, a path that points to a network share, a
  protocol link (`steam://`, `goggalaxy://`, ...) built from an id that escapes
  its expected format.
- **Network responses are untrusted input.** GOG, Blizzard, Modrinth and GitHub replies
  must only affect the version shown, never what is executed.
- **The interface (web view) must not gain more than it is given.** Anything
  that runs script in the web view, reaches the network from it despite the
  Content Security Policy, or calls a backend command in a way the UI never
  does.
- **The self-update chain.** Updates are verified against the minisign public
  key built into the app before they run. Any way to get an installed copy to
  run an update that was not signed with the project's updater key, or to
  downgrade it, is in scope. So is anything in this repository's release
  workflow (`.github/workflows/release.yml`) that could leak that key or
  publish an unreviewed build.
- **Privacy claims.** LaunchPilot sending or storing something that
  [PRIVACY.md](PRIVACY.md) does not list is treated as a security bug.
- **The installer and uninstaller** removing or overwriting files outside
  LaunchPilot's own folders.

## What is not in scope

- Attacks that already need to run code as your Windows user, or as an
  administrator. Such a program can change LaunchPilot's files and settings
  directly.
- The launchers themselves (Steam, Epic, ...). LaunchPilot hands over to them;
  what they do is their vendor's responsibility.
- The installer not being Authenticode-signed and the SmartScreen warning that
  causes. This is known and stated in the README.
- Advisories in development-only tools (for example the Vite dev server) that
  are not part of the installer. They are still fixed through normal
  dependency updates.

## Known residual risks

- **Launch paths another account on the PC can plant (UNVERIFIED on a real
  multi-user PC).** Three launch targets do not come from an admin-only
  source: Age of the Ring (`<fixed drive>:\AgeoftheRing\AotR_Launcher.exe`),
  the Wargaming Game Center fallback when no `wgc://` handler is registered
  (`<fixed drive>:\Wargaming.net\GameCenter\wgc.exe`), and the Riot Client path
  from `%ProgramData%\Riot Games\RiotClientInstalls.json`. On a PC with a
  second, untrusted Windows account, that account can usually create such a
  folder in a drive root or in `ProgramData`, and clicking Open / Update in
  LaunchPilot would then start its program as you. LaunchPilot limits this:
  only fixed drives are searched (no USB sticks, no network drives), and these
  three paths are never handed to the UAC elevation prompt. It does not check
  who owns the file. No registry source for the Riot Client path was used,
  because Riot was not installed on the test machine and the key could not be
  confirmed. On a single-user PC this is not reachable.
