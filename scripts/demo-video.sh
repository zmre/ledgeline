#!/usr/bin/env bash
# Joins one demo video's recorded shots (NN-*/ under target/, written by
# web/demo-video/*.demo.ts) into its published files:
#
#   demo.webp        animated WebP for the README (GitHub shows it as an image)
#   demo.mp4         H.264, the docs page's fallback source
#   demo.webm        VP9, the docs page's first source
#   demo-poster.png  the video's poster: the last frame of one shot
#   demo.gif         Ledgeline's only: a real GIF, for places that take nothing else
#
#   demo-video.sh [ledgeline|invoicer|reporter]
#
# writes to docs/images, docs/invoicer/images or docs/reporter/images. Run it
# via `just demo-video`, `just demo-video-invoicer` or `just
# demo-video-reporter`, inside the dev shell (ffmpeg with libwebp, libvpx and
# libx264).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:-ledgeline}"
gif=
case "$app" in
    ledgeline) shots="$repo/target/demo-video" out="$repo/docs/images" poster_shot=05 gif=1 ;;
    invoicer) shots="$repo/target/demo-video-invoicer" out="$repo/docs/invoicer/images" poster_shot=04 ;;
    reporter) shots="$repo/target/demo-video-reporter" out="$repo/docs/reporter/images" poster_shot=02 ;;
    *) echo "usage: demo-video.sh [ledgeline|invoicer|reporter]" >&2; exit 2 ;;
esac
mkdir -p "$out"

# One concat list over every shot, in order, frames addressed from $shots.
list="$shots/all.ffconcat"
echo "ffconcat version 1.0" >"$list"
found=0
for dir in "$shots"/[0-9][0-9]-*/; do
    name="$(basename "$dir")"
    # Each shot's list ends by repeating its last frame (the demuxer's rule for
    # a final duration); inside the joined list that repeat would add a frame,
    # so drop it — only the very last shot keeps it, added below.
    sed -e '1d' -e "s|^file |file $name/|" "$dir/shot.ffconcat" | sed '$d' >>"$list"
    last="$name/$(tail -n 1 "$dir/shot.ffconcat" | cut -d' ' -f2)"
    found=$((found + 1))
done
[ "$found" -gt 0 ] || { echo "no shots under $shots; run the demo spec first" >&2; exit 1; }
echo "file $last" >>"$list"

ff() { ffmpeg -hide_banner -loglevel error -y -f concat -safe 0 -i "$list" "$@"; }

# 2560×1440 captures, scaled down with lanczos: sharper text than a 1× capture.
# The formats don't depend on each other, so they encode side by side.
jobs=()
ff -vf "fps=30,scale=1280:720:flags=lanczos,format=yuv420p" \
    -c:v libx264 -preset slow -crf 22 -movflags +faststart -an "$out/demo.mp4" & jobs+=($!)
ff -vf "fps=30,scale=1280:720:flags=lanczos" \
    -c:v libvpx-vp9 -crf 36 -b:v 0 -row-mt 1 -deadline good -an "$out/demo.webm" & jobs+=($!)
ff -vf "fps=15,scale=960:540:flags=lanczos" \
    -c:v libwebp_anim -lossless 0 -quality 70 -compression_level 6 -loop 0 -an "$out/demo.webp" & jobs+=($!)
if [ -n "$gif" ]; then
    ff -vf "fps=10,scale=800:450:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff:max_colors=192[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" \
        -loop 0 "$out/demo.gif" & jobs+=($!)
fi
for job in "${jobs[@]}"; do wait "$job"; done

poster="$(ls "$shots/$poster_shot"-*/f*.jpg | tail -n 1)"
ffmpeg -hide_banner -loglevel error -y -i "$poster" -vf "scale=1280:720:flags=lanczos" "$out/demo-poster.png"

for f in demo.webp demo.mp4 demo.webm ${gif:+demo.gif} demo-poster.png; do
    printf '%-16s %6s KiB\n' "$f" "$(( $(wc -c <"$out/$f") / 1024 ))"
done
