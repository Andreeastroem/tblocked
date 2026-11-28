#!/usr/bin/env bash
# Regenerate assets/logo/AppIcon.icns from assets/logo/a-glass-icon.svg (macOS: swift + iconutil).
# The .icns is committed, so scripts/bundle.sh needs neither; run this only after editing the SVG.
set -euo pipefail
cd "$(dirname "$0")/../assets/logo"
set=$(mktemp -d)/AppIcon.iconset; mkdir -p "$set"
for s in 16 32 128 256 512; do
  swift render.swift a-glass-icon.svg "$set/icon_${s}x${s}.png" "$s"
  swift render.swift a-glass-icon.svg "$set/icon_${s}x${s}@2x.png" "$((s * 2))"
done
iconutil -c icns "$set" -o AppIcon.icns
echo "wrote assets/logo/AppIcon.icns ($(stat -f %z AppIcon.icns) bytes)"
