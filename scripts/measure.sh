#!/usr/bin/env bash
# Resource measurements (ARCHITECTURE §15.2). Builds release, runs each scenario, prints a
# markdown table, and appends it to bench/results.md with the git hash.
#
#   scripts/measure.sh            all scenarios (~3 min)
#   scripts/measure.sh idle       just one scenario: idle | throughput | scrollback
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
  ROWS+=("| seq 1..1,000,000 (10k-line scrollback) | peak $peak | ${secs}s total | | |")
}

case "${1:-all}" in
  idle) idle ;;
  throughput) throughput ;;
  scrollback) scrollback ;;
  all) idle; throughput; scrollback ;;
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
