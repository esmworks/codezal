#!/bin/bash
# Builds Codezal.app for this Mac's processor, with the codezal agent inside it, signs both with a Developer ID,
# has Apple notarize the app and its disk image, and leaves the image in apps/desktop/dist.
#
# The agent goes inside the app because one opened from Finder cannot count on a codezal on its PATH; the window
# looks for it beside its own executable first. Both are built from this checkout, so they always match.
#
# Usage: apps/desktop/scripts/package-macos.sh [--skip-notarize]
# SIGN_IDENTITY picks the certificate (default: the keychain's "Developer ID Application" one).
# NOTARY_PROFILE names the notarytool keychain profile (default: codezal-notary), made once with
#   xcrun notarytool store-credentials codezal-notary --team-id <team>
set -euo pipefail

notarize=1
[ "${1:-}" = "--skip-notarize" ] && notarize=0

desktop="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$desktop/../.." && pwd)"
identity="${SIGN_IDENTITY:-Developer ID Application}"
profile="${NOTARY_PROFILE:-codezal-notary}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$desktop/Cargo.toml" | head -1)"
arch="$(uname -m)"
out="$desktop/dist"
work="$out/work"

echo "== building codezal-desktop $version and the agent ($arch)"
(cd "$desktop" && cargo build --release --locked)
(cd "$root" && cargo build --release --locked -p codezal)
window="${CARGO_TARGET_DIR:-$desktop/target}/release/codezal-desktop"
agent="${CARGO_TARGET_DIR:-$root/target}/release/codezal"

echo "== putting Codezal.app together"
rm -rf "$work" && mkdir -p "$work"
app="$work/Codezal.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$window" "$app/Contents/MacOS/codezal-desktop"
cp "$agent" "$app/Contents/MacOS/codezal"
cp "$desktop/assets/app-icon.icns" "$app/Contents/Resources/AppIcon.icns"
# The oldest macOS the window's binary was linked for.
minos="$(otool -l "$window" | awk '/LC_BUILD_VERSION/{f=1} f&&/minos/{print $2; exit}')"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Codezal</string>
  <key>CFBundleDisplayName</key><string>Codezal</string>
  <key>CFBundleIdentifier</key><string>com.codezal.app</string>
  <key>CFBundleExecutable</key><string>codezal-desktop</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>${minos:-11.0}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright Esmworks</string>
</dict>
</plist>
PLIST

echo "== signing with \"$identity\""
# The agent first: an app's signature covers what is inside it as it is when the app is signed.
sign() { codesign --force --options runtime --timestamp --sign "$identity" "$@"; }
sign "$app/Contents/MacOS/codezal"
sign "$app"
codesign --verify --strict --deep "$app"

notary() {
  xcrun notarytool submit "$1" --keychain-profile "$profile" --wait --output-format json | tee "$work/notary.json"
  grep -q '"status" *: *"Accepted"' "$work/notary.json" || { echo "notarization was not accepted"; exit 1; }
}

if [ "$notarize" = 1 ]; then
  echo "== notarizing the app"
  ditto -c -k --keepParent "$app" "$work/Codezal.zip"
  notary "$work/Codezal.zip"
  xcrun stapler staple "$app"
fi

echo "== making the disk image"
image="$out/Codezal-$version-$arch.dmg"
stage="$work/stage"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$image"
hdiutil create -volname "Codezal $version" -srcfolder "$stage" -ov -format UDZO "$image" >/dev/null
sign "$image"

if [ "$notarize" = 1 ]; then
  echo "== notarizing the disk image"
  notary "$image"
  xcrun stapler staple "$image"
  spctl -a -t open --context context:primary-signature -v "$image"
fi

echo "== done: $image"
