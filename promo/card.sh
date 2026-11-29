#!/usr/bin/env bash
# Social card (1200x630) from a real frame of out/blocks.mp4 -> out/card.png
set -euo pipefail
cd "$(dirname "$0")"
ffmpeg -v error -y -ss 7 -i out/blocks.mp4 -frames:v 1 out/card-shot.png
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless --disable-gpu --hide-scrollbars \
  --window-size=1200,630 --screenshot="$PWD/out/card.png" "file://$PWD/card.html" 2>/dev/null
echo out/card.png
