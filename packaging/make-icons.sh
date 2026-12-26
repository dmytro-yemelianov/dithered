#!/usr/bin/env bash
# Regenerates every icon file from packaging/icon-gen (the drawing is code, so the output is
# the same on every run): packaging/icon/*.png, packaging/windows/dithergl.ico,
# web/favicon.png, the web and iOS app icons and, on macOS (iconutil), packaging/macos/AppIcon.icns.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
iconset="$root/target/icon-gen/AppIcon.iconset"
rm -rf "$iconset"
cargo run --release --quiet --manifest-path "$root/packaging/icon-gen/Cargo.toml" \
  --target-dir "$root/target/icon-gen" -- "$root" "$iconset"
if command -v iconutil > /dev/null; then
  iconutil -c icns -o "$root/packaging/macos/AppIcon.icns" "$iconset"
  echo "packaging/macos/AppIcon.icns"
else
  echo "iconutil not found (macOS only): packaging/macos/AppIcon.icns was not rebuilt" >&2
fi
