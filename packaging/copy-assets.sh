#!/usr/bin/env bash
# Copies the assets the app reads at run time into a package: images, shader assets with their
# cards, textures and music. The ASCII-art, font and quote sources are compiled
# into the app and are left out. The licence and the third-party notices go along.
#   packaging/copy-assets.sh <dest>    (dest must not exist yet)
set -euo pipefail
if [ $# -ne 1 ]; then
  echo "usage: $0 <dest>" >&2
  exit 2
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
dest=$1
if [ -e "$dest" ]; then
  echo "$dest already exists" >&2
  exit 1
fi
mkdir -p "$(dirname "$dest")"
cp -R "$root/assets" "$dest"
find "$dest" \( -name '.gitkeep' -o -name '.DS_Store' \
  -o -name font_5x7.json -o -name quotes.json \) -delete
rm -rf "$dest/asciiart"
cp "$root/LICENSE" "$root/THIRD_PARTY.md" "$dest/"
