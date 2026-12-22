## What and why

<!-- One topic per PR. Link the issue if there is one. -->

## Checklist

- [ ] `npm run build` and `cargo test --locked` (in `src-tauri`) pass locally
- [ ] Tests added or updated for new parsing / decision logic
- [ ] Every user-facing text (UI, README, release notes) matches what the code does; nothing untested is claimed as working
- [ ] Network requests or files/registry values written changed? Then PRIVACY.md is updated and the CHANGELOG line has the **Privacy** tag. If not, tick: no change to requests or writes
- [ ] CHANGELOG.md line added under `Unreleased`
- [ ] Tauri bump? npm package and crate on the same major.minor (`bash .github/scripts/check-version.sh`)
- [ ] No keys, `.env` files, `.research/` notes or personal paths in the diff

## How it was tested

<!-- Which launchers / installs you tried it on. Say what you could NOT test. -->
