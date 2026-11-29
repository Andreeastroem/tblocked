#!/usr/bin/env bash
# promo/record.sh <scene.tbs> <seconds> <out-basename>
# Runs tb fullscreen in the sanitised demo world, records its window, encodes mp4 + webm + poster.
set -euo pipefail
cd "$(dirname "$0")/.."
SCENE=$1; SECS=$2; OUT=$3
S=/private/tmp/claude-501/-Users-kjof-Public-code-programs-tblocked/ca74c731-9954-4311-803a-2fb5afb1a3a7/scratchpad
mkdir -p promo/out; CFG=/tmp/tb-promo.toml; printf '[general]\nfont_size = %s\n' "${FONT:-20}" > "$CFG"
attempt(){
PD="$HOME/.tb-plugins"   # ours alone: only ever wiped if it carries our marker
if [ -e "$PD/.promo-owned" ]; then find "$PD" -mindepth 1 -delete; fi
mkdir -p "$PD" && touch "$PD/.promo-owned"
TBLOCKED_PLUGINS_DIR="$PD" PATH="$HOME/atlas/.demo-bin:$PATH" TB_DEMO_PROCS=1 target/release/tb --config "$CFG" --no-session --fullscreen --script "$SCENE" >/dev/null 2>&1 &
TB=$!
ID=""
for _ in $(seq 1 75); do ID=$("$S/tools/winid" tb | awk '$4>200' | sort -k4 -n | tail -1 | cut -d' ' -f1); [ -n "$ID" ] && break; sleep 0.2; done
[ -n "$ID" ] || { kill "$TB"; echo "no tb window" >&2; return 1; }
sleep 2.5   # the fullscreen transition replaces the window: pick the id again once it settles
ID=$("$S/tools/winid" tb | awk '$4>200' | sort -k4 -n | tail -1 | cut -d' ' -f1)
osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $TB) to true" >/dev/null 2>&1 || echo 'warn: could not bring tb to front' >&2
sleep 0.8
rm -f "$S/raw.mov"; screencapture -v -x -o -l "$ID" -V "$SECS" "$S/raw.mov" || echo "screencapture exited $?" >&2
kill "$TB" 2>/dev/null || true; wait "$TB" 2>/dev/null || true  # by pid only: never pkill by name
}
for try in 1 2 3; do attempt && [ -s "$S/raw.mov" ] && break; echo "attempt $try produced no video, retrying" >&2; sleep 2; done
echo "raw: $(ffprobe -v error -show_entries stream=width,height -of csv=p=0 "$S/raw.mov")"
cp "$S/raw.mov" "promo/out/$OUT.raw.mov"
