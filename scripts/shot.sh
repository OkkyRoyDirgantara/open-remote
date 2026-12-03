#!/bin/sh
# Runs OpenRemote in a virtual X display and saves a screenshot (for
# checking the UI without a desktop). Usage:
#   scripts/shot.sh out.png [seconds] [xdotool commands...]
# OPENREMOTE_HOME picks the config folder (default: a temporary one).
set -e
OUT=${1:-shot.png}; WAIT=${2:-6}; shift 2 2>/dev/null || true
DISP=:77
BIN=$(dirname "$0")/../target/debug/openremote
pgrep -f "Xvfb $DISP" >/dev/null || { Xvfb $DISP -screen 0 1280x800x24 >/dev/null 2>&1 & sleep 1; }
export DISPLAY=$DISP WAYLAND_DISPLAY= VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
export OPENREMOTE_HOME=${OPENREMOTE_HOME:-$(mktemp -d)}
"$BIN" > "${OUT%.png}.log" 2>&1 &
PID=$!
sleep "$WAIT"
for cmd in "$@"; do sh -c "$cmd"; sleep 1; done
xwd -root -silent | ffmpeg -loglevel error -y -f xwd_pipe -i - "$OUT"
kill $PID 2>/dev/null || true
