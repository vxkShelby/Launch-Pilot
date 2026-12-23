# Support

- **Bug or crash?** [Open an issue](https://github.com/vxkShelby/Launch-Pilot/issues/new?template=bug_report.md).
  Say which launcher(s) are affected and your LaunchPilot version (shown in
  the header). If the app crashed or failed to start, attach the relevant
  line(s) from `%APPDATA%\LaunchPilot\crash.log`. The toolbar's **Copy report**
  button copies a table of your launchers and games that you can paste into the
  issue; check it first, it contains your game names.
- **Question, idea, or "does it support X launcher"?** Use
  [Discussions](https://github.com/vxkShelby/Launch-Pilot/discussions) —
  issues are for bugs, Discussions is for everything else.

Before reporting a wrong status, check the launcher matrix in the
[README](README.md#whats-real-per-launcher): **Unknown** is expected for
launchers that expose no update information (Ubisoft Connect, Age of the
Ring, and Epic / EA when nothing is installing). It also appears
when GOG, Blizzard (Battle.net) or Modrinth could not be reached, or for PrismLauncher instances where no
Modrinth pack index is found (`modrinth.index.json` at the instance root,
`minecraft\` or `.minecraft\`; the copy under `mrpack\` is not read). The Rockstar Games Launcher is detected and
can be opened, but no games or update status are shown. The Riot Client is
detected, but its game list and update status are not available (no Riot
install was available for testing; reports from Riot users are welcome).

There's no other support channel (no email, no Discord) — everything routes
through this repo so the history stays public and searchable for the next
person with the same question.
