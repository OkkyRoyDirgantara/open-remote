#!/bin/sh
# Drives OpenRemote in a virtual X display for UI checks:
#   scripts/ui.sh start [home-dir]   start Xvfb and the app
#   scripts/ui.sh shot out.png       screenshot
#   scripts/ui.sh stop
# Input: scripts/xin.py (DISPLAY=:77).
DISP=:77
DIR=$(cd "$(dirname "$0")/.." && pwd)
export DISPLAY=$DISP WAYLAND_DISPLAY= VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
case "$1" in
start)
  pgrep -f "Xvfb $DISP" >/dev/null || { Xvfb $DISP -screen 0 ${UI_SIZE:-1440x900}x24 >/dev/null 2>&1 & sleep 1; }
  export OPENREMOTE_HOME=${2:-$(mktemp -d)}
  OPENREMOTE_WINDOW=${UI_SIZE:-1440x900} nohup "$DIR/target/debug/openremote" > "$OPENREMOTE_HOME/app.log" 2>&1 &
  echo $! > /tmp/openremote-ui.pid
  echo "home: $OPENREMOTE_HOME"
  ;;
shot)
  xwd -root -silent | ffmpeg -loglevel error -y -f xwd_pipe -i - "$2"
  ;;
stop)
  [ -f /tmp/openremote-ui.pid ] && kill "$(cat /tmp/openremote-ui.pid)" 2>/dev/null; rm -f /tmp/openremote-ui.pid
  ;;
esac
