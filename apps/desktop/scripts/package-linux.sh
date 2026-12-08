#!/bin/bash
# Builds Codezal for Linux x64 with the codezal agent beside it, and leaves two packages in apps/desktop/dist:
#
#   Codezal-<version>-linux-x64.tar.gz       the window and the agent in a folder, to unpack anywhere
#   Codezal-<version>-linux-x86_64.AppImage  the same as one file that runs where FUSE is installed
#
# The agent goes beside the window because one started from a desktop launcher cannot count on a codezal on its
# PATH; the window looks for it beside its own executable first. Both are built from this checkout, so they match.
# Neither package is signed.
#
# Usage: apps/desktop/scripts/package-linux.sh [--skip-appimage]
# APPIMAGETOOL names an appimagetool to use instead of downloading one.
set -euo pipefail

appimage=1
[ "${1:-}" = "--skip-appimage" ] && appimage=0

desktop="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$desktop/../.." && pwd)"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$desktop/Cargo.toml" | head -1)"
out="$desktop/dist"
work="$out/work-linux"

echo "== building codezal-desktop $version and the agent"
(cd "$desktop" && cargo build --release --locked)
(cd "$root" && cargo build --release --locked -p codezal)
window="${CARGO_TARGET_DIR:-$desktop/target}/release/codezal-desktop"
agent="${CARGO_TARGET_DIR:-$root/target}/release/codezal"

rm -rf "$work" && mkdir -p "$work" "$out"

# A desktop entry, so a launcher lists the app with its name and icon.
entry() {
  cat <<DESKTOP
[Desktop Entry]
Type=Application
Name=Codezal
Comment=A desktop window for the codezal coding agent
Exec=$1
Icon=codezal
Terminal=false
Categories=Development;
StartupWMClass=Codezal
DESKTOP
}

echo "== making the tar.gz"
name="Codezal-$version-linux-x64"
folder="$work/$name"
mkdir -p "$folder"
cp "$window" "$folder/codezal-desktop"
cp "$agent" "$folder/codezal"
cp "$desktop/assets/app-icon.png" "$folder/codezal.png"
entry codezal-desktop > "$folder/codezal.desktop"
cp "$root/LICENSE" "$root/NOTICE" "$folder/"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"

if [ "$appimage" = 1 ]; then
  echo "== making the AppImage"
  app="$work/Codezal.AppDir"
  mkdir -p "$app/usr/bin"
  cp "$window" "$app/usr/bin/codezal-desktop"
  cp "$agent" "$app/usr/bin/codezal"
  cp "$desktop/assets/app-icon.png" "$app/codezal.png"
  entry codezal-desktop > "$app/codezal.desktop"
  cat > "$app/AppRun" <<'APPRUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
exec "$here/usr/bin/codezal-desktop" "$@"
APPRUN
  chmod +x "$app/AppRun"
  tool="${APPIMAGETOOL:-}"
  if [ -z "$tool" ]; then
    # appimagetool publishes only its continuous build.
    tool="$work/appimagetool"
    curl -fsSL -o "$tool" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$tool"
  fi
  image="$out/Codezal-$version-linux-x86_64.AppImage"
  rm -f "$image"
  # Unpacked and run in place, so building needs no FUSE.
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --no-appstream "$app" "$image"
fi

rm -rf "$work"
echo "== done:"
ls -l "$out"/Codezal-"$version"-linux-*
