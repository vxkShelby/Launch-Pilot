#!/usr/bin/env bash
# Prints the CHANGELOG.md section for one version, without its heading, so the
# release workflow can use it as the release body. latest-json.mjs also copies
# that body into latest.json's "notes" (the in-app update banner), which was
# empty for every release up to 0.9.2.
# Usage: release-notes.sh <version> [changelog]   (version without the "v")
# Matches "## 0.9.3", "## 0.9.3 - 2026-12-30" and "## Unreleased (0.9.3)".
# Prints nothing (exit 0) when there is no such section. Whole-line HTML
# comments are left out.
set -euo pipefail
ver=${1:?usage: release-notes.sh <version> [changelog]}
file=${2:-CHANGELOG.md}
awk -v v="$ver" '
  { sub(/\r$/, "") }
  /^## / {
    if (on) exit
    h = $0
    sub(/^## (Unreleased \()?/, "", h)
    # the version must end at ")", " " or end of line, so 0.9.1 != 0.9.10
    if (index(h, v) == 1 && (length(h) == length(v) || substr(h, length(v) + 1, 1) ~ /[) ]/)) { on = 1; next }
  }
  # drop maintainer notes: <!-- ... --> blocks that start at the beginning of
  # a line (latest.json notes are shown as plain text in the app)
  on && !cm && /^[ \t]*<!--/ { cm = 1 }
  cm { if (index($0, "-->")) cm = 0; next }
  on { buf = buf $0 "\n" }
  END {
    sub(/^\n+/, "", buf); sub(/\n+$/, "", buf)   # trim blank lines around the section
    if (buf != "") print buf
  }
' "$file"
