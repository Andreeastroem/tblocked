#!/usr/bin/env bash
# Build tblocked and wrap it in a macOS app bundle (target/tblocked.app), so it can be
# launched like an app (Spotlight, Dock, `open`) and gets its own entry in Activity Monitor,
# Screen Recording permissions and so on.
#
#   scripts/bundle.sh          build release + (re)make the bundle
#   scripts/bundle.sh --open   ...and launch it (quits a running copy first)
#   scripts/bundle.sh --fast   skip the cargo build (just remake the bundle)
#   scripts/bundle.sh --dist   COPY the binary into the bundle (self-contained, for release zips)
#
# The bundle's executable is a SYMLINK to target/release/tb, so after any
# `cargo build --release` (or `cargo run --release`) the app is already up to date: there
# is no copy that can go stale. Config and session live in the usual places
# (~/.config/tblocked, ~/Library/Application Support/tblocked), the same as `cargo run`.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || . "$HOME/.cargo/env" 2>/dev/null || true

open_app=0; build=1; dist=0
for a in "$@"; do
  case "$a" in
    --open) open_app=1 ;;
    --fast) build=0 ;;
    --dist) dist=1 ;;
    *) echo "usage: scripts/bundle.sh [--open] [--fast] [--dist]" >&2; exit 2 ;;
  esac
done

[ "$build" = 1 ] && cargo build --release -q
BIN="$PWD/target/release/tb"
APP="$PWD/target/tblocked.app"
[ -x "$BIN" ] || { echo "no $BIN: build first" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp assets/logo/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
if [ "$dist" = 1 ]; then cp "$BIN" "$APP/Contents/MacOS/tb"; else ln -s "$BIN" "$APP/Contents/MacOS/tb"; fi
cat >"$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.kjof.tblocked</string>
<key>CFBundleName</key><string>tblocked</string>
<key>CFBundleDisplayName</key><string>tblocked</string>
<key>CFBundleExecutable</key><string>tb</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>${TB_VERSION:-$(scripts/bump.sh --current)}</string>
<key>CFBundleVersion</key><string>$(git rev-parse --short HEAD 2>/dev/null || echo dev)</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
# Release bundles: seal Info.plist + icon with an ad-hoc signature. The binary only carries the
# linker's signature, which no longer matches once the bundle has resources; a quarantined
# download then fails as "damaged and can't be opened". (Not notarized: the first launch still
# needs "Open Anyway" in System Settings, or `xattr -dr com.apple.quarantine`.)
if [ "$dist" = 1 ]; then codesign --force --deep --sign - "$APP"; codesign --verify --deep --strict "$APP"; fi
echo "bundle: $APP -> $BIN ($(stat -f %Sm -t '%H:%M:%S' "$BIN"))"

if [ "$open_app" = 1 ]; then
  pkill -f "tblocked.app/Contents/MacOS/tb" 2>/dev/null && sleep 1 || true
  open "$APP"
fi
