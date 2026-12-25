#!/usr/bin/env bash
# Builds ditherGL.app around a dithergl binary (native or universal):
#   packaging/macos/make-app.sh <binary> <outdir> [version]
#   packaging/macos/make-app.sh target/release/dithergl dist 0.1.0
#
# The bundle holds the binary (Contents/MacOS/dithergl), the icon and the runtime assets in
# Contents/Resources, where the app looks for them (see `assets_root` in
# crates/app/src/config.rs). It is signed ad hoc, which Apple silicon needs to run it, but not
# notarized, so Gatekeeper blocks a downloaded copy until its quarantine flag is cleared.
# The version defaults to the workspace version in Cargo.toml.
set -euo pipefail
if [ $# -lt 2 ] || [ $# -gt 3 ]; then
  echo "usage: $0 <binary> <outdir> [version]" >&2
  exit 2
fi
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
bin=$1
out=$2
version=${3:-$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")}
# Bundle versions are numbers and dots: drop a pre-release or build suffix (0.2.0-rc.1 -> 0.2.0).
version=${version%%[-+]*}
if ! [[ "$version" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; then
  echo "version '$version' is not of the form 1.2.3" >&2
  exit 2
fi

app="$out/ditherGL.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/dithergl"
chmod 755 "$app/Contents/MacOS/dithergl"
cp "$here/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
bash "$root/packaging/copy-assets.sh" "$app/Contents/Resources/assets"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>ditherGL</string>
	<key>CFBundleExecutable</key>
	<string>dithergl</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>dev.dithergl.app</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>ditherGL</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.graphics-design</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist"

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
echo "built $app ($version)"
