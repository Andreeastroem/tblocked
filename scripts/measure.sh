#!/usr/bin/env bash
# Resource measurements (ARCHITECTURE §15.2). Builds release, runs each scenario, prints a
# markdown table, and appends it to bench/results.md with the git hash.
#
#   scripts/measure.sh            all scenarios (~3 min)
#   scripts/measure.sh idle       just one scenario: idle | throughput | scrollback | panes | magnify | widgets | plugin | manager | images
#
# Notes:
# - A tblocked window opens during each scenario. Leave it alone while it runs: typing
#   restarts the cursor blink, and focusing other windows changes the "focused" numbers.
# - "footprint" is macOS's phys_footprint (what Activity Monitor calls Memory).
# - CPU and idle wakeups come from `top` over the stated window.
set -euo pipefail
cd "$(dirname "$0")/.."
. "$HOME/.cargo/env" 2>/dev/null || true

cargo build --release -q
BIN=target/release/tb
TMP=$(mktemp -d "${TMPDIR:-/tmp}/tb-measure.XXXXXX")
trap 'rm -rf "$TMP"' EXIT
ROWS=()

footprint_mb() { footprint -p "$1" 2>/dev/null | sed -n 's/.*Footprint: \([0-9.]* [KMG]B\).*/\1/p' | head -1; }
graphics_mb() { footprint -p "$1" 2>/dev/null | awk '/unmapped\) \(graphics\)/ {print $1" "$2; exit}'; }
threads() { ps -M -p "$1" | tail -n +2 | wc -l | tr -d ' '; }

# top over N seconds → "cpu% wakeups/s"
cpu_wakeups() {
  local pid=$1 secs=$2
  top -l 2 -s "$secs" -pid "$pid" -stats pid,cpu,idlew 2>/dev/null \
    | awk -v p="$pid" -v s="$secs" '$1==p {cpu=$2; w=$3} END {gsub(/[+-]/,"",w); printf "%s %.1f\n", cpu, w/s}'
}

idle() {
  "$BIN" --exit-after 75 --stats >"$TMP/idle.json" 2>/dev/null &
  local pid=$!
  sleep 5
  read -r cpu1 wk1 < <(cpu_wakeups "$pid" 20)     # t=5..25: cursor blinking
  local fp gr th
  fp=$(footprint_mb "$pid"); gr=$(graphics_mb "$pid"); th=$(threads "$pid")
  sleep 10
  read -r cpu2 wk2 < <(cpu_wakeups "$pid" 30)     # t=35..65: blink stopped (30 s rule)
  wait "$pid" || true
  ROWS+=("| idle, 1 pane, blinking (5–25 s) | $fp (graphics $gr) | $cpu1% | $wk1/s | $th |")
  ROWS+=("| idle, 1 pane, settled (35–65 s) | | $cpu2% | $wk2/s | |")
}

throughput() {
  local f="$TMP/big.txt"
  # ~100 MB of 80-column text.
  (set +o pipefail; yes "the quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvw" | head -c 100000000 >"$f")
  /usr/bin/time -l "$BIN" --run "cat $f; exit" --stats >"$TMP/tp.json" 2>"$TMP/tp.time"
  local secs peak
  secs=$(sed -n 's/.*"uptime_s":\([0-9.]*\).*/\1/p' "$TMP/tp.json")
  peak=$(awk '/peak memory footprint/ {printf "%.0f MB", $1/1048576}' "$TMP/tp.time")
  ROWS+=("| cat 100 MB file (wall incl. startup) | peak $peak | ${secs}s total | | |")
}

scrollback() {
  /usr/bin/time -l "$BIN" --run "seq 1 1000000; exit" --stats >"$TMP/sb.json" 2>"$TMP/sb.time"
  local secs peak
  secs=$(sed -n 's/.*"uptime_s":\([0-9.]*\).*/\1/p' "$TMP/sb.json")
  peak=$(awk '/peak memory footprint/ {printf "%.0f MB", $1/1048576}' "$TMP/sb.time")
  ROWS+=("| seq 1..1,000,000 (blocks, 16 MB cap) | peak $peak | ${secs}s total | | |")
}

# Footprint with 1 pane vs 4 panes (3 splits + a second tab): our cost per extra pane
# (each zsh is its own process and not counted here).
panes() {
  "$BIN" --exit-after 9 >/dev/null 2>&1 &
  local p1=$!
  sleep 7
  local fp1; fp1=$(footprint_mb "$p1")
  wait "$p1" || true
  "$BIN" --action split_right --action split_down --action new_tab --exit-after 9 --stats >"$TMP/panes.json" 2>/dev/null &
  local p4=$!
  sleep 7
  local fp4 th; fp4=$(footprint_mb "$p4"); th=$(threads "$p4")
  wait "$p4" || true
  ROWS+=("| 1 pane → 4 panes (2 tabs), idle | $fp1 → $fp4 | | | $th |")
}

# Frames drawn by one magnify animation: the same run with and without it.
magnify() {
  "$BIN" --action split_right --exit-after 3 --stats >"$TMP/m0.json" 2>/dev/null
  "$BIN" --action split_right --action magnify --exit-after 3 --stats >"$TMP/m1.json" 2>/dev/null
  local f0 f1
  f0=$(sed -n 's/.*"frames":\([0-9]*\).*/\1/p' "$TMP/m0.json")
  f1=$(sed -n 's/.*"frames":\([0-9]*\).*/\1/p' "$TMP/m1.json")
  ROWS+=("| magnify animation (frames, max_fps 60) | | $((f1 - f0)) frames | | |")
}

# Widgets: five built-in widgets visible, then the same five in a hidden tab (must be ~free),
# then one python plugin widget visible vs hidden (SIGSTOP).
widgets() {
  local W=(--action widget_cpu --action widget_memory --action widget_network --action widget_processes --action widget_clock)
  "$BIN" "${W[@]}" --exit-after 40 >/dev/null 2>&1 &
  local pid=$!
  sleep 6
  read -r cpu_on wk_on < <(cpu_wakeups "$pid" 20)
  local fp; fp=$(footprint_mb "$pid")
  wait "$pid" || true
  "$BIN" "${W[@]}" --action new_tab --exit-after 40 >/dev/null 2>&1 &
  pid=$!
  sleep 6
  read -r cpu_off wk_off < <(cpu_wakeups "$pid" 20)
  wait "$pid" || true
  ROWS+=("| 5 built-in widgets visible (6–26 s) | $fp | $cpu_on% | $wk_on/s | |")
  ROWS+=("| same 5 widgets in a hidden tab | | $cpu_off% | $wk_off/s | |")
}

# A python widget plugin that renders once a second: visible, then in a hidden tab
# (SIGSTOP). CPU is tblocked plus the plugin's process; RSS is the plugin's alone.
plugin() {
  local P="$TMP/plugins/tick"
  mkdir -p "$P"
  cat >"$P/plugin.toml" <<'T'
name = "tick"
version = "0.1.0"
kind = "widget"
command = ["python3", "main.py"]
protocol = 1
T
  cat >"$P/main.py" <<'T'
import json, sys, time, threading
def send(m): print(json.dumps(m), flush=True)
sys.stdin.readline()
send({"type": "hello", "protocol": 1})
def loop():
    while True:
        send({"type": "render", "view": {"type": "stat", "label": "time", "value": time.strftime("%H:%M:%S")}})
        time.sleep(1)
threading.Thread(target=loop, daemon=True).start()
for l in sys.stdin: pass
T
  local row
  for mode in visible hidden; do
    local extra=()
    [ "$mode" = hidden ] && extra=(--action new_tab)
    TBLOCKED_PLUGINS_DIR="$TMP/plugins" "$BIN" --action plugin_widget_0 ${extra[@]+"${extra[@]}"} --exit-after 40 >/dev/null 2>&1 &
    local pid=$!
    sleep 8
    local kid; kid=$(pgrep -P "$pid" | head -1)
    read -r cpu_app _ < <(cpu_wakeups "$pid" 15)
    local cpu_kid="0"
    [ -n "$kid" ] && read -r cpu_kid _ < <(cpu_wakeups "$kid" 5)
    local rss=""
    [ -n "$kid" ] && rss=$(ps -o rss= -p "$kid" | awk '{printf "%.0f MB", $1/1024}')
    local fp; fp=$(footprint_mb "$pid")
    wait "$pid" || true
    ROWS+=("| python plugin widget, $mode | $fp (plugin $rss) | ${cpu_app}% + ${cpu_kid}% plugin | | |")
  done
}

# The plugin manager open and visible (it refreshes once a second).
manager() {
  TBLOCKED_PLUGINS_DIR="$TMP/plugins" "$BIN" --action plugin_manager --exit-after 40 >/dev/null 2>&1 &
  local pid=$!
  sleep 6
  read -r cpu wk < <(cpu_wakeups "$pid" 20)
  local fp; fp=$(footprint_mb "$pid")
  wait "$pid" || true
  ROWS+=("| plugin manager pane visible (6–26 s) | $fp | $cpu% | $wk/s | |")
}

# Inline images (FEATURES §20): footprint and graphics with 0, 1 and 10 kitty images of
# 1920×1080 (8 MB decoded each; 1960 px window ⇒ stored at the pane width), and what the
# 32 MB pool kept. Images are PNGs written by python's standard library.
images() {
  cat >"$TMP/img.py" <<'T'
import base64, struct, sys, zlib
w, h, n = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
def png(seed):
    row = bytes([0]) + bytes(((x * 7 + seed * 40) % 256 for x in range(w * 3)))
    raw = zlib.compress(row * h, 6)
    def chunk(k, d):
        c = struct.pack(">I", len(d)) + k + d
        return c + struct.pack(">I", zlib.crc32(k + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", raw) + chunk(b"IEND", b"")
out = sys.stdout.buffer
for i in range(n):
    b = base64.b64encode(png(i))
    parts = [b[k:k + 4096] for k in range(0, len(b), 4096)]
    for j, c in enumerate(parts):
        m = 1 if j < len(parts) - 1 else 0
        keys = f"a=T,f=100,q=2,m={m}" if j == 0 else f"m={m}"
        out.write(b"\x1b_G" + keys.encode() + b";" + c + b"\x1b\\")
    out.write(b"\n")
out.flush()
T
  local n
  for n in 0 1 10; do
    "$BIN" --run "python3 $TMP/img.py 1920 1080 $n" --exit-after 12 --stats >"$TMP/img$n.json" 2>/dev/null &
    local pid=$!
    sleep 9
    local fp gr; fp=$(footprint_mb "$pid"); gr=$(graphics_mb "$pid")
    wait "$pid" || true
    local kept pool tex
    kept=$(sed -n 's/.*"images":\([0-9]*\).*/\1/p' "$TMP/img$n.json")
    pool=$(sed -n 's/.*"image_pool_bytes":\([0-9]*\).*/\1/p' "$TMP/img$n.json" | awk '{printf "%.1f MB", $1/1048576}')
    tex=$(sed -n 's/.*"image_texture_bytes":\([0-9]*\).*/\1/p' "$TMP/img$n.json" | awk '{printf "%.1f MB", $1/1048576}')
    ROWS+=("| $n images 1920×1080 ($kept in pool: $pool decoded, $tex textures) | $fp (graphics $gr) | | | |")
  done
}

case "${1:-all}" in
  widgets) widgets ;;
  plugin) plugin ;;
  manager) mkdir -p "$TMP/plugins"; manager ;;
  idle) idle ;;
  throughput) throughput ;;
  scrollback) scrollback ;;
  panes) panes ;;
  magnify) magnify ;;
  images) images ;;
  all) idle; throughput; scrollback; panes; magnify; widgets; plugin; manager; images ;;
  *) echo "unknown scenario: $1" >&2; exit 2 ;;
esac

HEADER="### $(date +%Y-%m-%d) · $(git rev-parse --short HEAD)$([ -z "$(git status --porcelain)" ] || echo '+dirty') · $(sysctl -n machdep.cpu.brand_string) · macOS $(sw_vers -productVersion)"
{
  echo
  echo "$HEADER"
  echo
  echo "| scenario | footprint | CPU | idle wakeups | threads |"
  echo "|---|---|---|---|---|"
  printf '%s\n' "${ROWS[@]}"
} | tee -a bench/results.md
