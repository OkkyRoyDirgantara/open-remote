#!/usr/bin/env python3
"""Touches a virtual touch screen in an X server for UI checks: Xorg with
the dummy video driver and the inputtest input driver (scripts/touch-x.sh
starts one), whose socket takes real XI2 multitouch events.

  touch.py SOCKET < commands

The driver takes one connection for the server's life, so this reads one
command a line from stdin (for example from `tail -f FILE`):

  tap X Y               one finger, quickly
  hold X Y MS           one finger, held
  drag X1 Y1 X2 Y2      one finger moving
  tap2 X Y              two fingers, quickly
  drag2 X1 Y1 X2 Y2     two fingers moving together
  pinch X Y D1 D2       two fingers D1 apart moving to D2 apart

Coordinates are screen pixels (TOUCH_SCREEN=WxH, 800x480 by default).
The protocol is xserver's hw/xfree86/drivers/inputtest/xf86-input-inputtest-protocol.h.
"""
import ctypes
import os
import socket
import sys
import time

MAX_VALUATORS = 64
AXIS_MAX = 0xFFFF
TOUCH_BEGIN, TOUCH_UPDATE, TOUCH_END = 18, 19, 20  # XI_TouchBegin, XI_TouchUpdate, XI_TouchEnd
EVENT_CLIENT_VERSION, EVENT_WAIT_FOR_SYNC, EVENT_TOUCH = 0, 1, 6


class Header(ctypes.Structure):
    _fields_ = [("length", ctypes.c_uint32), ("type", ctypes.c_int32)]


class Valuators(ctypes.Structure):
    _fields_ = [
        ("has_unaccelerated", ctypes.c_uint32),
        ("mask", ctypes.c_uint8 * ((MAX_VALUATORS + 7) // 8)),
        ("valuators", ctypes.c_double * MAX_VALUATORS),
        ("unaccelerated", ctypes.c_double * MAX_VALUATORS),
    ]


class ClientVersion(ctypes.Structure):
    _fields_ = [("header", Header), ("major", ctypes.c_uint16), ("minor", ctypes.c_uint16)]


class WaitForSync(ctypes.Structure):
    _fields_ = [("header", Header)]


class Touch(ctypes.Structure):
    _fields_ = [("header", Header), ("touchid", ctypes.c_uint32), ("touch_type", ctypes.c_uint32), ("valuators", Valuators)]


W, H = (int(v) for v in os.environ.get("TOUCH_SCREEN", "800x480").split("x"))
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(sys.argv[1])
v = ClientVersion(Header(ctypes.sizeof(ClientVersion), EVENT_CLIENT_VERSION), 1, 1)
sock.sendall(bytes(v))
sock.recv(64)  # the server's version


def sync():
    sock.sendall(bytes(WaitForSync(Header(ctypes.sizeof(WaitForSync), EVENT_WAIT_FOR_SYNC))))
    sock.recv(64)


def touch(tid, kind, x, y):
    t = Touch()
    t.header = Header(ctypes.sizeof(Touch), EVENT_TOUCH)
    t.touchid, t.touch_type = tid, kind
    t.valuators.mask[0] = 0b11
    t.valuators.valuators[0] = x * AXIS_MAX / (W - 1)
    t.valuators.valuators[1] = y * AXIS_MAX / (H - 1)
    sock.sendall(bytes(t))
    sync()


def fingers(kind, points):
    for i, (x, y) in enumerate(points):
        touch(i + 1, kind, x, y)


def move(starts, ends, steps=12, pause=0.016):
    for s in range(1, steps + 1):
        fingers(TOUCH_UPDATE, [(a[0] + (b[0] - a[0]) * s / steps, a[1] + (b[1] - a[1]) * s / steps) for a, b in zip(starts, ends)])
        time.sleep(pause)


def run(cmd, args):
    if cmd == "tap":
        fingers(TOUCH_BEGIN, [args[:2]])
        time.sleep(0.05)
        fingers(TOUCH_END, [args[:2]])
    elif cmd == "hold":
        fingers(TOUCH_BEGIN, [args[:2]])
        time.sleep(args[2] / 1000)
        fingers(TOUCH_END, [args[:2]])
    elif cmd == "drag":
        a, b = args[:2], args[2:4]
        fingers(TOUCH_BEGIN, [a])
        move([a], [b])
        fingers(TOUCH_END, [b])
    elif cmd in ("tap2", "drag2"):
        a = (args[0], args[1])
        b = (args[2], args[3]) if cmd == "drag2" else a
        pa = [(a[0] - 30, a[1]), (a[0] + 30, a[1])]
        pb = [(b[0] - 30, b[1]), (b[0] + 30, b[1])]
        fingers(TOUCH_BEGIN, pa)
        if cmd == "drag2":
            move(pa, pb)
        else:
            time.sleep(0.05)
        fingers(TOUCH_END, pb)
    elif cmd == "pinch":
        x, y, d1, d2 = args
        pa = [(x - d1 / 2, y), (x + d1 / 2, y)]
        pb = [(x - d2 / 2, y), (x + d2 / 2, y)]
        fingers(TOUCH_BEGIN, pa)
        move(pa, pb)
        fingers(TOUCH_END, pb)
    else:
        print(f"unknown command {cmd}", file=sys.stderr)


for line in sys.stdin:
    parts = line.split()
    if parts:
        run(parts[0], [float(a) for a in parts[1:]])
