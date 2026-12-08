#!/bin/bash
# Builds Codezal for Windows x64 with the codezal agent beside it, and leaves Codezal-<version>-windows-x64.zip in
# apps/desktop/dist: a folder to unpack anywhere and start codezal-desktop.exe from. Run it in Git for Windows' bash.
#
# The agent goes beside the window because one started from Explorer or the Start menu cannot count on a codezal on
# its PATH; the window looks for it beside its own executable first. Both are built from this checkout, so they
# match. Nothing is signed yet, so SmartScreen warns on the first start.
#
# Usage: apps/desktop/scripts/package-windows.sh
set -euo pipefail

desktop="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$desktop/../.." && pwd)"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$desktop/Cargo.toml" | head -1)"
out="$desktop/dist"
work="$out/work-windows"

echo "== building codezal-desktop $version and the agent"
(cd "$desktop" && cargo build --release --locked)
(cd "$root" && cargo build --release --locked -p codezal)
window="${CARGO_TARGET_DIR:-$desktop/target}/release/codezal-desktop.exe"
agent="${CARGO_TARGET_DIR:-$root/target}/release/codezal.exe"

echo "== making the zip"
name="Codezal-$version-windows-x64"
rm -rf "$work" && mkdir -p "$work/$name" "$out"
cp "$window" "$work/$name/codezal-desktop.exe"
cp "$agent" "$work/$name/codezal.exe"
cp "$root/LICENSE" "$root/NOTICE" "$work/$name/"
zip="$out/$name.zip"
rm -f "$zip"
# Windows' own archiver, so the runner needs nothing installed.
(cd "$work" && powershell.exe -NoProfile -NonInteractive -Command \
  "Compress-Archive -Path '$name' -DestinationPath '$name.zip' -CompressionLevel Optimal")
mv "$work/$name.zip" "$zip"
rm -rf "$work"
echo "== done: $zip"
