#!/usr/bin/env bash
# Copies the built web version (web/build.sh) and its notices to DIR, ready to be served.
#   web/package.sh DIR
set -euo pipefail
dir="${1:?usage: web/package.sh DIR}"
root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$dir"
cp -R "$root"/web/{index.html,manifest.webmanifest,favicon.png,icon-180.png,icon-512.png,pkg} \
  "$root/LICENSE" "$root/THIRD_PARTY.md" "$dir/"
