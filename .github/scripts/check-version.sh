#!/usr/bin/env bash
# Version consistency check shared by ci.yml and release.yml.
# The version lives in package.json, Cargo.toml and tauri.conf.json, and is
# shown in index.html. The updater's latest.json takes it from
# tauri.conf.json, so any disagreement publishes a release that installed
# copies never update to (or shows the wrong version). Fails on mismatch,
# and on a missing index.html version (a silent pass hid that before).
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
if [ "${GITHUB_REF_TYPE:-}" = "tag" ]; then
  [ "$GITHUB_REF_NAME" = "v$conf" ] || { echo "::error::tag $GITHUB_REF_NAME != v$conf (tauri.conf.json)" >&2; fail=1; }
fi
[ "$fail" = 0 ] || exit 1
echo "tag=v$conf"
