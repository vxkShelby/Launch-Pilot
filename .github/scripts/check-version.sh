#!/usr/bin/env bash
# Version consistency check shared by ci.yml and release.yml.
# The version lives in package.json, Cargo.toml and tauri.conf.json, and is
# shown in index.html. The updater's latest.json takes it from
# tauri.conf.json, so any disagreement publishes a release that installed
# copies never update to (or shows the wrong version). Fails on mismatch,
# and on a missing index.html version (a silent pass hid that before).
# Also fails when a Tauri npm package and its crate differ in major.minor.
# With GITHUB_REF_TYPE=tag it also checks the tag equals v<version>.
# Prints "tag=v<version>" for $GITHUB_OUTPUT on success.
set -euo pipefail
conf=$(node -p "require('./src-tauri/tauri.conf.json').version")
pkg=$(node -p "require('./package.json').version")
cargo=$(grep -m1 -E '^version[[:space:]]*=' src-tauri/Cargo.toml | sed -E 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/')
html=$(grep -oE 'class="version[^"]*">v[0-9][0-9A-Za-z.+-]*' index.html | head -1 | sed -E 's/.*>v//' || true)
echo "tauri.conf.json=$conf package.json=$pkg Cargo.toml=$cargo index.html=${html:-<not found>}" >&2
fail=0
[ "$pkg" = "$conf" ] || { echo "::error::package.json version ($pkg) != tauri.conf.json ($conf)" >&2; fail=1; }
[ "$cargo" = "$conf" ] || { echo "::error::Cargo.toml version ($cargo) != tauri.conf.json ($conf)" >&2; fail=1; }
if [ -z "$html" ]; then
  echo "::error::no version found in index.html (expected class=\"version...\">v<version>)" >&2; fail=1
elif [ "$html" != "$conf" ]; then
  echo "::error::index.html version (v$html) != tauri.conf.json ($conf)" >&2; fail=1
fi
# Tauri npm packages and their crates must share major.minor: `tauri build`
# refuses a mismatch, but CI never runs `tauri build`, so a one-sided
# npm or cargo bump (Dependabot opens them separately) would pass CI and only
# break the release job (it happened before: commit 9ef7fd9). Versions are
# read from the lock files, which is what actually gets installed.
mm() { echo "$1" | cut -d. -f1,2; }
cratev() { awk -v n="$1" '{ sub(/\r$/, "") } $0 == "name = \"" n "\"" { getline; sub(/\r$/, ""); gsub(/version = |"/, ""); print; exit }' src-tauri/Cargo.lock; }
npmv() { node -p "(require('./package-lock.json').packages['node_modules/$1'] || {}).version || ''"; }
for pair in "tauri:@tauri-apps/api" "tauri-plugin-updater:@tauri-apps/plugin-updater" "tauri-plugin-process:@tauri-apps/plugin-process"; do
  crate=${pair%%:*}; npm=${pair#*:}
  c=$(cratev "$crate"); n=$(npmv "$npm")
  echo "$crate=${c:-<missing>} $npm=${n:-<missing>}" >&2
  if [ -z "$c" ] || [ -z "$n" ]; then
    echo "::error::$crate (Cargo.lock) or $npm (package-lock.json) not found" >&2; fail=1
  elif [ "$(mm "$c")" != "$(mm "$n")" ]; then
    echo "::error::$crate $c (crate) and $npm $n (npm) differ in major.minor; bump both together" >&2; fail=1
  fi
done
# The CLI is an npm binary (no tauri-cli crate in Cargo.lock); it only needs to
# be new enough for the crates, so a different minor is reported, not failed.
cli=$(npmv "@tauri-apps/cli"); tauri=$(cratev tauri)
if [ -n "$cli" ] && [ -n "$tauri" ] && [ "$(mm "$cli")" != "$(mm "$tauri")" ]; then
  echo "::notice::@tauri-apps/cli $cli and tauri crate $tauri differ in major.minor (informational)" >&2
fi
if [ "${GITHUB_REF_TYPE:-}" = "tag" ]; then
  [ "$GITHUB_REF_NAME" = "v$conf" ] || { echo "::error::tag $GITHUB_REF_NAME != v$conf (tauri.conf.json)" >&2; fail=1; }
fi
[ "$fail" = 0 ] || exit 1
echo "tag=v$conf"
