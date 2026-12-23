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

- **Launch paths another account on the PC can write to.** Three launch
  targets do not come from an admin-only source: Age of the Ring
  (`<fixed drive>:\AgeoftheRing\AotR_Launcher.exe`), the Wargaming Game Center
  fallback when no `wgc://` handler is registered
  (`<fixed drive>:\Wargaming.net\GameCenter\wgc.exe`), and the Riot Client path
  from `%ProgramData%\Riot Games\RiotClientInstalls.json`. Another Windows
  account on the same PC can usually create such a folder. On a PC without a
  second, untrusted account none of this is reachable.

  **What is checked.** Nothing on a removable or network drive is started from
  these three (Age of the Ring on a removable drive is still listed), these
  paths are never handed to the UAC elevation prompt, and before the start LaunchPilot reads
  the owner and permissions of the exe and of the folder it is in. It refuses,
  with an error message, when
  - either is not owned by you, Administrators, SYSTEM or TrustedInstaller
    (so a program another standard account put there is not started), or
  - either gives write access to a single other account, or to a group other
    than the broad built-in ones below, or
  - the owner or permissions cannot be read.

  Links in the path (junctions, symbolic links) are resolved first: the drive,
  owner and permission checks are made on the real file and its real folder,
  and that resolved path is started, so pointing a link elsewhere after the
  check changes nothing. A real location without a plain drive path is
  refused. The exe is kept open from the check until it is started, so it
  cannot be overwritten, renamed or deleted in between.

  **What is not protected.** A folder that Everyone, Authenticated Users,
  Users or INTERACTIVE can write to is **still launched from, and there the
  check gives no protection**: any account on the PC can overwrite the real
  exe beforehand (its owner does not change) or add a DLL next to it, and
  LaunchPilot starts it. This is the normal state of a launcher installed in
  the root of a data drive: Windows gives Authenticated Users "modify" on
  folders created there, and Game Center's own folder gives Everyone full
  control. Both Age of the Ring and Game Center looked like that on the test
  machine, so the check does not protect either of them there. Refusing such
  folders would refuse these normal installs. Write access for app packages
  and Windows services is accepted too.

  Also not covered: the owner and permissions of folders above the exe's own
  (real) folder, other files in the folder, and whether the program is signed.
  A link another account made is followed when the real file and folder pass
  the check. To
  close the gap yourself, install into a folder only administrators can write
  to, or remove the broad write permission from the launcher's folder.

  **Installs that are refused although they are fine:** files that belong to
  an account of an earlier Windows installation or to another person who
  installed the launcher without administrator rights, and drives without
  permissions (FAT32/exFAT, UNVERIFIED). Start those launchers yourself, or
  take ownership of the folder.

  A planted Age of the Ring folder on an earlier drive letter is still listed,
  its icon is still read, and it hides a real install on a later drive; only
  the start is refused. The Wargaming path from the registered `wgc://`
  handler and the exes other launchers register are not checked this way.
  UNVERIFIED: no planted folder from a real second account was tried, and Riot
  was not installed on the test machine.
