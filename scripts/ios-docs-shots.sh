#!/usr/bin/env bash
# The Mobile page's pictures (docs/mobile/images/), taken in the simulator:
#
#   ledgeline.png, invoicer.png, reporter.png   two iPhone screens each
#   ipad.png                                    Reporter's dashboard on an iPad
#   demo.{webm,mp4}, demo-poster.png            three phones, one after another
#
# Usage: scripts/ios-docs-shots.sh [stills|video]     (default: both)
#
# Needs the three simulator apps (just ios-docs-shots builds them first). It
# uses two simulators of its own, so nothing else's saved books are in the
# pictures, and leaves them shut down for the next run. The apps open their own
# samples, dated to today.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$repo/docs/mobile/images"
work="$repo/target/ios-docs-shots"
what="${1:-all}"
case "$what" in all | stills | video) ;; *) echo "usage: $0 [stills|video]" >&2; exit 2 ;; esac
mkdir -p "$out" "$work"

export DEVELOPER_DIR="${LEDGELINE_XCODE_DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
simctl() { /usr/bin/xcrun simctl "$@"; }
product() { echo "$repo/target/ios-derived-data/$1/Build/Products/Debug-iphonesimulator/$2.app"; }

# simulator NAME TYPE: its UDID, made when it isn't there yet.
simulator() {
    local id
    id="$(simctl list devices available | sed -n "s/^ *$1 (\([0-9A-F-]*\)).*/\1/p" | head -n 1)"
    [ -n "$id" ] || id="$(simctl create "$1" "$2" 2>/dev/null)"
    echo "$id"
}

phone="$(simulator "Ledgeline Docs iPhone" "iPhone 17")"
tablet="$(simulator "Ledgeline Docs iPad" "iPad Pro 11-inch (M5)")"
trap 'simctl shutdown "$phone" 2>/dev/null || true; simctl shutdown "$tablet" 2>/dev/null || true' EXIT

prepare() { # DEVICE
    simctl boot "$1" 2>/dev/null || true
    simctl bootstatus "$1" -b >/dev/null
    simctl status_bar "$1" override --time 9:41 --batteryState discharging --batteryLevel 100 --cellularBars 4 --wifiBars 3
    simctl ui "$1" appearance dark
    simctl install "$1" "$(product ledgeline Ledgeline)"
    simctl install "$1" "$(product invoicer Invoicer)"
    simctl install "$1" "$(product reporter Reporter)"
}
prepare "$phone" & a=$!
prepare "$tablet" & b=$!
wait "$a"
wait "$b"

ids=(com.zmre.ledgeline.ios com.zmre.ledgeline.invoicer.ios com.zmre.ledgeline.reporter.ios)

# launch DEVICE APP PATH SCRIPT: the app on its sample, at PATH. All three are
# closed first, or the status bar offers a way back to the last one.
launch() {
    local id
    for id in "${ids[@]}"; do simctl terminate "$1" "$id" 2>/dev/null || true; done
    sleep 1
    case "$2" in ledgeline) id="${ids[0]}" ;; invoicer) id="${ids[1]}" ;; reporter) id="${ids[2]}" ;; esac
    SIMCTL_CHILD_LEDGELINE_OPEN_SAMPLE=1 SIMCTL_CHILD_LEDGELINE_START_PATH="$3" SIMCTL_CHILD_LEDGELINE_DEBUG_JS="$4" \
        simctl launch "$1" "$id" >/dev/null
}

still() { # DEVICE NAME APP PATH [SCRIPT]
    launch "$1" "$3" "$4" "${5:-}"
    sleep 7
    simctl io "$1" screenshot "$work/$2.png" 2>/dev/null
}

# pair NAME: NAME-1.png and NAME-2.png side by side, on the docs' dark page.
pair() {
    ffmpeg -nostdin -hide_banner -loglevel error -y -i "$work/$1-1.png" -i "$work/$1-2.png" -filter_complex \
        "[0]scale=600:-2,pad=iw+20:ih:0:0:0x0d1117[a];[1]scale=600:-2,pad=iw+20:ih:20:0:0x0d1117[b];[a][b]hstack" -frames:v 1 "$out/$1.png"
}

if [ "$what" != video ]; then
    (
        still "$phone" ledgeline-1 ledgeline / 'const nodes = document.querySelectorAll("[data-txn]"); nodes[0]?.parentElement.scrollIntoView({block: "start"})'
        still "$phone" ledgeline-2 ledgeline /holdings
        still "$phone" invoicer-1 invoicer /app/invoices
        still "$phone" invoicer-2 invoicer /app/to-bill
        still "$phone" reporter-1 reporter '/app/?tab=reports&report=reports%2Ffitness.md'
        still "$phone" reporter-2 reporter '/app/?tab=metrics'
    ) & a=$!
    still "$tablet" ipad reporter '/app/?tab=reports&report=reports%2Ffitness.md' & b=$!
    wait "$a"
    wait "$b"
    pair ledgeline
    pair invoicer
    pair reporter
    ffmpeg -nostdin -hide_banner -loglevel error -y -i "$work/ipad.png" -vf "scale=1200:-2" -frames:v 1 "$out/ipad.png"
fi

# clip APP PATH SECONDS: records the app while docs-shots/APP.js drives it. The script
# starts by waiting, so the recording opens on the app at rest.
clip() {
    launch "$phone" "$1" "$2" "$(cat "$repo/apple/ios/docs-shots/prelude.js"; echo 'await sleep(3500);'; cat "$repo/apple/ios/docs-shots/$1.js")"
    sleep 4
    # Not through simctl(): the signal has to reach xcrun itself, and only a
    # job of its own (set -m) doesn't start with SIGINT ignored.
    set -m
    /usr/bin/xcrun simctl io "$phone" recordVideo --codec h264 --force "$work/$1.mov" 2>/dev/null &
    local recorder=$!
    set +m
    sleep "$3"
    kill -INT "$recorder"
    wait "$recorder" || true
}

# starts APP: 0.8 seconds before the first movement in its clip.
starts() {
    ffmpeg -nostdin -hide_banner -i "$work/$1.mov" -vf "select='gt(scene,0.01)',showinfo" -frames:v 1 -f null - 2>&1 |
        sed -n 's/.*pts_time:\([0-9.]*\).*/\1/p' | awk 'NR == 1 { t = $1 - 0.8; print (t > 0 ? t : 0) }'
}

if [ "$what" != stills ]; then
    clip ledgeline / 10
    clip invoicer /app/ 9
    clip reporter '/app/?tab=metrics' 11

    # Side by side, each playing in turn: the ones not playing hold their first
    # or last frame, dimmed.
    turns=(6.5 5.5 7.5)
    names=(ledgeline invoicer reporter)
    total=21 at=0 inputs=() graph="" stack=""
    for i in 0 1 2; do
        inputs+=(-i "$work/${names[i]}.mov")
        end="$(awk "BEGIN { print $at + ${turns[i]} }")"
        graph+="[$i]fps=30,trim=start=$(starts "${names[i]}"),setpts=PTS-STARTPTS,trim=duration=${turns[i]},scale=400:-2,"
        graph+="tpad=start_mode=clone:start_duration=$at:stop_mode=clone:stop_duration=$total,trim=duration=$total,"
        graph+="drawbox=color=black@0.5:t=fill:enable='lt(t,19.5)*not(between(t,$at,$end))',pad=420:ih:10:0:0x0d1117[p$i];"
        stack+="[p$i]"
        at="$end"
    done
    ffmpeg -nostdin -hide_banner -loglevel error -y "${inputs[@]}" -filter_complex "$graph${stack}hstack=3" -c:v ffv1 "$work/joined.mkv"
    ffmpeg -nostdin -hide_banner -loglevel error -y -i "$work/joined.mkv" -c:v libx264 -preset slow -crf 26 -pix_fmt yuv420p -movflags +faststart -an "$out/demo.mp4" & a=$!
    ffmpeg -nostdin -hide_banner -loglevel error -y -i "$work/joined.mkv" -c:v libvpx-vp9 -crf 36 -b:v 0 -row-mt 1 -threads 8 -an "$out/demo.webm" & b=$!
    wait "$a"
    wait "$b"
    ffmpeg -nostdin -hide_banner -loglevel error -y -sseof -0.5 -i "$work/joined.mkv" -frames:v 1 "$out/demo-poster.png"
fi
