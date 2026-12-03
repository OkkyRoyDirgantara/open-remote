#!/bin/sh
# An X server with a virtual touch screen for UI checks of the touch layout:
# Xorg (dummy video, no devices of this machine) with xserver's inputtest
# driver, which takes real XI2 multitouch events from scripts/touch.py.
#   scripts/touch-x.sh start [WxH]   start Xorg on :78 (800x480 by default)
#   scripts/touch-x.sh do tap 400 260   send a touch command (see touch.py)
#   scripts/touch-x.sh shot out.png
#   scripts/touch-x.sh stop
# Run the app with DISPLAY=:78; scripts/xin.py types (XTest) on it too.
DIR=$(cd "$(dirname "$0")/.." && pwd)
RUN=$DIR/target/ui/touch-x
DISP=:78
case "$1" in
start)
  SIZE=${2:-800x480}
  mkdir -p "$RUN"
  : > "$RUN/cmds"
  MODE=$(cvt ${SIZE%x*} ${SIZE#*x} | sed -n 's/^Modeline "[^"]*"/Modeline "touch"/p')
  cat > "$RUN/xorg.conf" <<EOF
Section "ServerFlags"
  Option "AutoAddDevices" "off"
  Option "AutoEnableDevices" "off"
  Option "AutoAddGPU" "off"
EndSection
Section "InputDevice"
  Identifier "Touch"
  Driver "inputtest"
  Option "SocketPath" "$RUN/touch.sock"
  Option "DeviceType" "Touch"
  Option "TouchCount" "5"
  Option "CorePointer" "on"
EndSection
Section "Device"
  Identifier "Dummy"
  Driver "dummy"
  VideoRam 256000
EndSection
Section "Monitor"
  Identifier "Monitor"
  HorizSync 5.0 - 1000.0
  VertRefresh 5.0 - 200.0
  $MODE
EndSection
Section "Screen"
  Identifier "Screen"
  Device "Dummy"
  Monitor "Monitor"
  DefaultDepth 24
  SubSection "Display"
    Depth 24
    Modes "touch"
    Virtual ${SIZE%x*} ${SIZE#*x}
  EndSubSection
EndSection
Section "ServerLayout"
  Identifier "Layout"
  Screen "Screen"
  InputDevice "Touch"
EndSection
EOF
  /usr/lib/xorg/Xorg $DISP -config "$RUN/xorg.conf" -layout Layout -logfile "$RUN/x.log" -noreset -nolisten tcp -novtswitch -sharevts >/dev/null 2>&1 &
  echo $! > "$RUN/xorg.pid"
  sleep 3
  # The driver takes one connection for the server's life: one feeder.
  tail -f "$RUN/cmds" | TOUCH_SCREEN=$SIZE python3 "$DIR/scripts/touch.py" "$RUN/touch.sock" &
  echo $! > "$RUN/feeder.pid"
  ;;
do)
  shift
  echo "$*" >> "$RUN/cmds"
  ;;
shot)
  xwd -root -silent -display $DISP | ffmpeg -loglevel error -y -f xwd_pipe -i - "$2"
  ;;
stop)
  for f in feeder xorg; do [ -f "$RUN/$f.pid" ] && kill "$(cat "$RUN/$f.pid")" 2>/dev/null; rm -f "$RUN/$f.pid"; done
  # The feeder's tail.
  for p in $(ps -eo pid,args | awk -v f="$RUN/cmds" '$2=="tail" && $4==f {print $1}'); do kill "$p"; done
  ;;
esac
