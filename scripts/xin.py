#!/usr/bin/env python3
"""Sends keyboard and mouse input to an X display through XTest, for
driving OpenRemote in Xvfb during UI checks (scripts/shot.sh).

  xin.py type "text"        type text
  xin.py key Return         press a key (keysym name; "ctrl+shift+c" works)
  xin.py click X Y [btn]    click at X,Y (button 1 left, 3 right)
  xin.py dclick X Y         double-click
  xin.py move X Y
  xin.py focus              give the app's window the X input focus (without a
                            window manager no window is active, and GPUI then
                            draws no text selection)
"""
import ctypes
import ctypes.util
import sys
import time

x11 = ctypes.CDLL(ctypes.util.find_library("X11"))
xtst = ctypes.CDLL(ctypes.util.find_library("Xtst"))
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XStringToKeysym.restype = ctypes.c_ulong
x11.XStringToKeysym.argtypes = [ctypes.c_char_p]
x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x11.XFlush.argtypes = [ctypes.c_void_p]
xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]

d = x11.XOpenDisplay(None)
if not d:
    sys.exit("cannot open display")

SHIFTED = '~!@#$%^&*()_+{}|:"<>?'
NAMES = {" ": "space", "\n": "Return", "\t": "Tab", "-": "minus", "=": "equal", "[": "bracketleft", "]": "bracketright",
         "\\": "backslash", ";": "semicolon", "'": "apostrophe", ",": "comma", ".": "period", "/": "slash", "`": "grave",
         "~": "asciitilde", "!": "exclam", "@": "at", "#": "numbersign", "$": "dollar", "%": "percent", "^": "asciicircum",
         "&": "ampersand", "*": "asterisk", "(": "parenleft", ")": "parenright", "_": "underscore", "+": "plus",
         "{": "braceleft", "}": "braceright", "|": "bar", ":": "colon", '"': "quotedbl", "<": "less", ">": "greater", "?": "question"}


def code(name):
    ks = x11.XStringToKeysym(name.encode())
    return x11.XKeysymToKeycode(d, ks)


def press(keys):
    codes = [code(k) for k in keys]
    for c in codes:
        xtst.XTestFakeKeyEvent(d, c, 1, 0)
    for c in reversed(codes):
        xtst.XTestFakeKeyEvent(d, c, 0, 0)
    x11.XFlush(d)
    time.sleep(0.02)


def key(spec):
    parts = spec.split("+")
    mods = {"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L", "super": "Super_L"}
    press([mods.get(p, p) for p in parts])


def type_text(text):
    for ch in text:
        name = NAMES.get(ch, ch)
        if ch.isupper() or ch in SHIFTED:
            press(["Shift_L", name if ch in SHIFTED else ch.lower()])
        else:
            press([name])


def click(x, y, btn=1, n=1):
    xtst.XTestFakeMotionEvent(d, -1, x, y, 0)
    x11.XFlush(d)
    time.sleep(0.05)
    for _ in range(n):
        xtst.XTestFakeButtonEvent(d, btn, 1, 0)
        xtst.XTestFakeButtonEvent(d, btn, 0, 0)
        x11.XFlush(d)
        time.sleep(0.05)


cmd = sys.argv[1]
if cmd == "type":
    type_text(sys.argv[2])
elif cmd == "key":
    key(sys.argv[2])
elif cmd == "click":
    click(int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]) if len(sys.argv) > 4 else 1)
elif cmd == "dclick":
    click(int(sys.argv[2]), int(sys.argv[3]), 1, 2)
elif cmd == "drag":
    x1, y1, x2, y2 = (int(v) for v in sys.argv[2:6])
    xtst.XTestFakeMotionEvent(d, -1, x1, y1, 0)
    xtst.XTestFakeButtonEvent(d, 1, 1, 0)
    x11.XFlush(d)
    time.sleep(0.05)
    for i in range(1, 11):
        xtst.XTestFakeMotionEvent(d, -1, x1 + (x2 - x1) * i // 10, y1 + (y2 - y1) * i // 10, 0)
        x11.XFlush(d)
        time.sleep(0.02)
    xtst.XTestFakeButtonEvent(d, 1, 0, 0)
    x11.XFlush(d)
elif cmd == "focus":
    x11.XDefaultRootWindow.restype = ctypes.c_ulong
    x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
    x11.XQueryTree.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.POINTER(ctypes.c_ulong)), ctypes.POINTER(ctypes.c_uint)]
    x11.XSetInputFocus.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
    root, parent, kids, n = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.POINTER(ctypes.c_ulong)(), ctypes.c_uint()
    x11.XQueryTree(d, x11.XDefaultRootWindow(d), ctypes.byref(root), ctypes.byref(parent), ctypes.byref(kids), ctypes.byref(n))
    if n.value:
        # The top-most window is the app's.
        x11.XSetInputFocus(d, kids[n.value - 1], 2, 0)
        x11.XFlush(d)
elif cmd == "move":
    xtst.XTestFakeMotionEvent(d, -1, int(sys.argv[2]), int(sys.argv[3]), 0)
    x11.XFlush(d)
