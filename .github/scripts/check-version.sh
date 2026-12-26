#!/usr/bin/env bash
# Version consistency check shared by ci.yml, release.yml and native-package.yml.
# The version lives in tauri.conf.json (the installer, latest.json) and in two
# Cargo.toml files (the package the bundler reads, and the app itself, which
# compares it with latest.json). Any disagreement publishes a release that
# installed copies never update to, or that shows the wrong version.
# With GITHUB_REF_TYPE=tag it also checks the tag equals v<version>.
# Prints "tag=v<version>" for $GITHUB_OUTPUT on success.
set -euo pipefail
conf=$(node -p "require('./src-tauri/tauri.conf.json').version")
fail=0
for file in src-tauri/Cargo.toml src-tauri/crates/launchpilot-native/Cargo.toml; do
  cargo=$(grep -m1 -E '^version[[:space:]]*=' "$file" | sed -E 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/')
  echo "tauri.conf.json=$conf $file=$cargo" >&2
  [ "$cargo" = "$conf" ] || { echo "::error::$file version ($cargo) != tauri.conf.json ($conf)" >&2; fail=1; }
done
if [ "${GITHUB_REF_TYPE:-}" = "tag" ]; then
  [ "$GITHUB_REF_NAME" = "v$conf" ] || { echo "::error::tag $GITHUB_REF_NAME != v$conf (tauri.conf.json)" >&2; fail=1; }
fi
[ "$fail" = 0 ] || exit 1
echo "tag=v$conf"
