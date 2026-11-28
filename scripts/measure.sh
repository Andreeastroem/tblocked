#!/usr/bin/env bash
# Resource measurements (ARCHITECTURE §15.2). Builds release, runs each scenario, prints a
# markdown table, and appends it to bench/results.md with the git hash.
#
#   scripts/measure.sh            all scenarios (~3 min)
#   scripts/measure.sh idle       just one scenario: idle | throughput | scrollback | panes | magnify | widgets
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
BIN=target/release/tblocked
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

case "${1:-all}" in
  widgets) widgets ;;
  idle) idle ;;
  throughput) throughput ;;
  scrollback) scrollback ;;
  panes) panes ;;
  magnify) magnify ;;
  all) idle; throughput; scrollback; panes; magnify; widgets ;;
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
