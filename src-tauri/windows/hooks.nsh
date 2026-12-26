; NSIS installer hooks, wired in tauri.conf.json (bundle.windows.nsis.installerHooks).
; Docs: https://v2.tauri.app/distribute/windows-installer/ ("Installer Hooks")
;
; The app keeps settings.json and crash.log in %APPDATA%\LaunchPilot
; (crates/launchpilot-core/src/lib.rs). Tauri's uninstaller only removes the bundle-id
; folders (%APPDATA% and %LOCALAPPDATA%\dev.mmedv.launchpilot), so this hook
; removes %APPDATA%\LaunchPilot under exactly the same condition the template
; uses for those: the user ticked "Delete the application data" (or passed
; /DELETEAPPDATA, CLI 2.13+), and this is not an update.
;
; Updates must never wipe settings. The in-app updater runs the installer with
; /UPDATE (tauri-plugin-updater 2.14.1, updater.rs), which sets $UpdateMode = 1
; in the uninstaller too (template un.onInit). A manual upgrade that uninstalls
; first runs the uninstaller in its own process; the checkbox is off unless the
; user ticks it. Both variables are the template's own (installer.nsi of
; tauri-cli v2.12.5 and v2.13.1); a template that renames them breaks this.
; The HKCU Run value "LaunchPilot" (start with Windows) is already removed by
; the template on every non-update uninstall, so it is not repeated here.
; Nothing else is touched: no prompt, no other folder, no install dir.
; UNVERIFIED: not built or run; see CONTRIBUTING.md for the manual test.

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    RmDir /r "$APPDATA\LaunchPilot"
  ${EndIf}
!macroend
