#!/usr/bin/env bash
# Builds the iPhone and iPad app around the web version. Needs Xcode, xcodegen
# (brew install xcodegen) and what web/build.sh needs.
#   ios/build.sh project              the web files and ios/dithered.xcodeproj only
#   ios/build.sh test UDID            the tests, on a simulator
#   ios/build.sh device               a signed app; DITHERGL_TEAM=<Apple team id> is required
#   ios/build.sh install DEVICE_ID    the same, then installs it (ids: xcrun devicectl list devices)
# SKIP_WEB_BUILD=1 reuses web/pkg.
set -euo pipefail
cd "$(dirname "$0")/.."
action="${1:-project}"
export DITHERGL_TEAM="${DITHERGL_TEAM:-}"
if [[ "$action" == device || "$action" == install ]] && [ -z "$DITHERGL_TEAM" ]; then
  echo "set DITHERGL_TEAM to your Apple team id" >&2
  exit 2
fi
DITHERGL_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
export DITHERGL_VERSION
[ -n "${SKIP_WEB_BUILD:-}" ] || web/build.sh
rm -rf ios/build/web
web/package.sh ios/build/web
(cd ios && xcodegen generate --quiet)
xcode=(xcodebuild -project ios/dithered.xcodeproj -scheme ditherGL -derivedDataPath ios/build/derived -quiet)
case "$action" in
  project) ;;
  test)
    rm -rf ios/build/tests.xcresult
    "${xcode[@]}" -destination "id=${2:?simulator id}" -parallel-testing-enabled NO \
      -resultBundlePath ios/build/tests.xcresult CODE_SIGN_IDENTITY=- test ;;
  device | install)
    "${xcode[@]}" -configuration Release -destination generic/platform=iOS -allowProvisioningUpdates build
    app=ios/build/derived/Build/Products/Release-iphoneos/ditherGL.app
    echo "$app"
    if [ "$action" = install ]; then xcrun devicectl device install app --device "${2:?device id}" "$app"; fi ;;
  *) echo "unknown action: $action" >&2; exit 2 ;;
esac
