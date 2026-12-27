# VM test: from 0.9.x to the native app

For the owner. Do this in a Windows 11 x64 VM, never on the PC with your real
LaunchPilot. Take a snapshot **S0** before anything is installed, and go back to a
snapshot where a part says so. Every line must hold; one failure means no bridge
release.

Installer under test: `LaunchPilot_<version>_x64-setup.exe` from the
`native-package` workflow run (artifact `native-test-installer`), or from
`.github/scripts/package-native.ps1`. It is signed with a throwaway key, which
matters only for parts C and D. Windows SmartScreen may warn, as with every
LaunchPilot installer without a certificate.

The native app draws with Direct3D 12 and falls back to the software renderer of
Windows, so a VM without 3D acceleration should open it too. Test it once with
acceleration off and once with it on. "Could not open the window" fails the test:
a user's PC like that would lose LaunchPilot with the update.

## Prepare

1. From S0 install the published 0.9.7. Start it once and close the introduction.
2. Install Steam with at least one game, so there is something to ignore and list.
3. Change **every** choice away from its default: theme Dark, text size 125 %,
   refresh 15 minutes, layout compact, sort Size, a launcher moved up, "updates
   first" off, quiet hours 23:00 to 07:30, single-key shortcuts off, one update
   ignored, tray icon on, notifications on, Start with Windows on.
4. Wait 10 seconds, quit from the tray, start again, check that all are kept.
5. Pin LaunchPilot to the taskbar. Snapshot **S1**.

## A. Installer over 0.9.7, as the released updater starts it

With 0.9.7 running, in a command prompt:

    LaunchPilot_<version>_x64-setup.exe /P /UPDATE /R /ARGS

- [ ] Only a progress window, no question, no administrator prompt.
- [ ] The old window closes and the native app opens by itself, titled
      `LaunchPilot`, with no "preview" anywhere (header, Settings, introduction).
- [ ] The introduction does not appear again.
- [ ] Every choice from step 3 is there, the ignored update included.
      Two differ on purpose: layout compact became List, and "updates first" is
      gone: the native app has no such setting.
- [ ] `%LOCALAPPDATA%\LaunchPilot` holds one `launchpilot.exe` and `uninstall.exe`.
- [ ] Settings > Apps lists LaunchPilot once, with its icon and the new version.
- [ ] Start menu, desktop and taskbar shortcuts work, show the icon, and the
      running window joins the pinned taskbar button.
- [ ] `%APPDATA%\LaunchPilot\crash.log` has no new line.
- [ ] Sign out and in: LaunchPilot starts in the tray, no window, no focus change.
      Tray menu, double click, close to tray, a notification and a click on it work.
- [ ] With the tray icon off, sign out and in: the window opens without focus.
- [ ] Turning Start with Windows off removes the `LaunchPilot` value under
      `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

Back to S1: run the installer by double click and accept what it proposes. Same
checks; the choices must survive that too. If it uninstalls the old version first
(it does when the versions differ), Start with Windows is off afterwards: the
0.9.x uninstaller removes it, as it always did.

## B. Rollback and uninstall

Rollback, after A:

- [ ] Install the published 0.9.7 over it (double click). The web app starts and
      has its choices as they were at the update; nothing native is left running.
- [ ] Install the native one again: it opens with the choices last made *in the
      native app* (the web app's are taken over only once).

Uninstall, from A, twice (snapshot in between):

- [ ] Box "Delete the application data" **off**: program, shortcuts, uninstall
      entry and Run value are gone; `%APPDATA%\LaunchPilot` is still there.
- [ ] Box **on**: `%APPDATA%\LaunchPilot` and
      `%LOCALAPPDATA%\dev.mmedv.launchpilot` are gone too.
- [ ] From S0, with no other software (no Visual C++ runtime; no WebView2 if you can
      get such an image): the native installer installs and the app starts. No
      message about a missing DLL, no download of WebView2.

## C. The 0.9.x in-app update

This needs a test key, a public throwaway GitHub repository `<test>` for the files,
and a 0.9.7 that trusts them. The web app is no longer on `main`, so build it from a
checkout of the tag `v0.9.7`; no source change:

    npm ci
    npx tauri signer generate -w vm.key
    npx tauri build --config vm.json

`vm.json`, with the content of `vm.key.pub`:

    { "plugins": { "updater": { "pubkey": "<vm.key.pub>",
      "endpoints": ["https://github.com/<test>/releases/latest/download/latest.json"] } } }

Then, on a scratch branch, set the version to 0.9.8 everywhere
`check-version.sh` looks, put the test
key and endpoint into `updater.rs` (`PUBLIC_KEY`, `ENDPOINT`), and run
`package-native.ps1 -Config vm.json` with `TAURI_SIGNING_PRIVATE_KEY` set to the
content of `vm.key`. Publish the installer and `latest.json` as a release of
`<test>`, after changing the `url` in `latest.json` to that release.

- [ ] The 0.9.7 test build offers 0.9.8; "Install & restart" ends in the native
      app, with everything from part A true.
- [ ] Same again with 0.9.7 started by `--minimized` and opened from the tray.
- [ ] A `latest.json` that says 0.9.9 for the 0.9.8 installer is refused.

## D. Native to native

Build 0.9.9 the same way and publish it as the newer release of `<test>`.

- [ ] Native 0.9.8 offers 0.9.9, installs it after the click and starts again as
      0.9.9; choices, tray and Start with Windows are unchanged.
- [ ] `%TEMP%` has no `LaunchPilot-native-update-*` folder after the next start.
- [ ] Network off during the download: an error line, the app keeps running.
- [ ] With the installer replaced by any other file: refused, nothing runs.
- [ ] Started as administrator: it refuses to install and says why.
- [ ] Again with `url` set to the asset's `api.github.com/.../assets/<id>` address,
      the form in the `latest.json` of releases up to 0.9.7: refused.

Delete the test repository, `vm.key` and the scratch branch afterwards.
