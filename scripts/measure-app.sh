#!/usr/bin/env bash
# Measure another terminal for comparison: total footprint and CPU of every process whose
# executable lives under the given app bundle, over a window. Read-only: it never touches the app.
#
#   scripts/measure-app.sh /Applications/Wave.app [seconds=30]
#
# Footprint = macOS phys_footprint (Activity Monitor's "Memory"), summed over all the bundle's
# processes. CPU = sum of `top` samples over the window (100% = one core).
set -euo pipefail
APP=${1:?usage: measure-app.sh /Applications/X.app [seconds]}; SECS=${2:-30}
pids=$(ps -axo pid=,comm= | awk -v a="$APP/" '{p=$1; $1=""; sub(/^ /,""); if (index($0,a)==1) print p}' | tr '\n' ' ')
[ -n "$pids" ] || { echo "no running process under $APP" >&2; exit 1; }
n=$(echo $pids | wc -w | tr -d ' ')
mb=0
for p in $pids; do
  v=$(footprint -p "$p" 2>/dev/null | sed -n 's/.*Footprint: \([0-9.]*\) \([KMG]\)B.*/\1 \2/p' | head -1)
  if [ -n "$v" ]; then mb=$(echo "$v" | awk -v t="$mb" '{m=($2=="K")?$1/1024:($2=="G")?$1*1024:$1; printf "%.0f", t+m}'); fi
done
# top accepts one -pid; sample everything and filter instead
cpu=$(top -l 2 -s "$SECS" -stats pid,cpu 2>/dev/null | awk -v list=" $pids" '
  /^PID/ {blk++; next}
  blk==2 && index(list," "$1" ") {c+=$2}
  END {printf "%.1f", c}')
echo "| $(basename "$APP" .app) | $n processes | ${mb} MB | ${cpu}% |"
