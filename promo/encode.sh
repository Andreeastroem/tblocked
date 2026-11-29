#!/usr/bin/env bash
# promo/encode.sh <raw.mov> <out-basename> [start=0] [dur] : mp4 + webm + poster + gif for the site/README
set -euo pipefail
cd "$(dirname "$0")/out"
IN=$1; OUT=$2; SS=${3:-0}; T=${4:-}
TT=(); [ -n "$T" ] && TT=(-t "$T")
V="fps=30,scale=1920:-2:flags=lanczos"
ffmpeg -loglevel error -y -ss "$SS" -i "$IN" ${TT[@]+"${TT[@]}"} -an -vf "$V" -c:v libx264 -crf 22 -preset slow -pix_fmt yuv420p -movflags +faststart "$OUT.mp4"
ffmpeg -loglevel error -y -ss "$SS" -i "$IN" ${TT[@]+"${TT[@]}"} -an -vf "$V" -c:v libvpx-vp9 -crf 34 -b:v 0 -row-mt 1 "$OUT.webm"
ffmpeg -loglevel error -y -ss "$((${SS%.*}+2))" -i "$IN" -frames:v 1 -vf "scale=1920:-2" -q:v 3 "$OUT.jpg"
ffmpeg -loglevel error -y -ss "$SS" -i "$IN" ${TT[@]+"${TT[@]}"} -an -vf "fps=15,scale=960:-2:flags=lanczos,split[a][b];[a]palettegen=max_colors=96[p];[b][p]paletteuse=dither=bayer:bayer_scale=4" "$OUT.gif"
ls -la "$OUT".* | awk '{print $5, $9}'
