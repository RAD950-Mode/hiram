#!/usr/bin/env python3
"""The RM-08's screen on a PC (LINK-80): Ferrite sends what it draws over USB ('s' HID reports after the handshake),
coded as the panel's windows and pixel runs (drivers/at32-usbd/src/screen.rs); this keeps the picture.

    python3 tools/rm08_screen.py                     # a window (tkinter), scaled 2x
    python3 tools/rm08_screen.py --png shot.png      # the screen once it has been drawn whole, then exit
    python3 tools/rm08_screen.py --scale 3 --path /dev/hidraw4

Needs hidapi for Python (`pip install hid`) for a real radio. While a viewer watches, the radio's big redraws run at
the link's pace (about 28 KB/s); it stops sending by itself when the viewer stops reading. Asking for it again
(a start) makes the radio draw everything again. The console and link (terminal, `ferrite_link.py usb:`) share the
HID interface: run one program on it at a time.

The stream (one byte first per op; `last` the last pixel's colour, `cache` 64 colours by hash):
  00-3F INDEX (cache[b]), 40-7F RUN (b&3F)+1 of last, 80-BF n LONG RUN ((b&3F)<<8|n)+1 of last,
  C0 lo hi COLOR (into the cache), C1 x0 y0 x1 y1 WINDOW (u16 LE each, inclusive), C2 'S' 'Y' 'N' SYNC.
"""
import argparse
import os
import struct
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rm08  # noqa: E402

SCREEN = ord("s")
SYNC = bytes([0xC2]) + b"SYN"
W, H = 320, 240


def chash(c):
    return ((c >> 11) * 3 + ((c >> 5) & 63) * 5 + (c & 31) * 7) & 63


class Decoder:
    """The viewer's side of the stream: a frame buffer of RGB565 values the ops draw into, and what changed."""

    def __init__(self, w=W, h=H):
        self.w, self.h = w, h
        self.px = [0] * (w * h)
        self.cache = [0] * 64
        self.last = 0
        self.win = (0, 0, w - 1, h - 1)
        self.at = (0, 0)
        self.op = bytearray()
        self.synced = False
        self.hunt = 0
        self.syncs = 0
        self.dirty = None  # (x0, y0, x1, y1) since the last take_dirty

    def _mark(self, x, y):
        d = self.dirty
        self.dirty = (x, y, x, y) if d is None else (min(d[0], x), min(d[1], y), max(d[2], x), max(d[3], y))

    def _put(self, c, n):
        x0, y0, x1, y1 = self.win
        x, y = self.at
        for _ in range(n):
            if x < self.w and y < self.h:
                self.px[y * self.w + x] = c
                self._mark(x, y)
            if x >= x1:
                x, y = x0, (y0 if y >= y1 else y + 1)
            else:
                x += 1
        self.at = (x, y)
        self.last = c

    def resync(self):
        """A report lost: nothing more makes sense until the next SYNC."""
        self.synced, self.hunt, self.op = False, 0, bytearray()

    def feed(self, data):
        for b in data:
            if not self.synced:
                self.hunt = self.hunt + 1 if b == SYNC[self.hunt] else int(b == SYNC[0])
                if self.hunt == len(SYNC):
                    self.synced, self.cache, self.last, self.op = True, [0] * 64, 0, bytearray()
                    self.syncs += 1
                continue
            self.op.append(b)
            o = self.op
            need = 2 if 0x80 <= o[0] <= 0xBF else {0xC0: 3, 0xC1: 9, 0xC2: 4}.get(o[0], 1)
            if len(o) < need:
                continue
            self.op = bytearray()
            k = o[0]
            if k <= 0x3F:
                self._put(self.cache[k], 1)
            elif k <= 0x7F:
                self._put(self.last, (k & 0x3F) + 1)
            elif k <= 0xBF:
                self._put(self.last, (((k & 0x3F) << 8) | o[1]) + 1)
            elif k == 0xC0:
                c = o[1] | o[2] << 8
                self.cache[chash(c)] = c
                self._put(c, 1)
            elif k == 0xC1:
                x0, y0, x1, y1 = struct.unpack("<4H", bytes(o[1:9]))
                self.win, self.at = (x0, y0, x1, y1), (x0, y0)
            elif bytes(o) == SYNC:
                self.cache, self.last = [0] * 64, 0
                self.syncs += 1
            else:
                self.resync()

    def take_dirty(self):
        d, self.dirty = self.dirty, None
        return d

    def rgb(self, c):
        return ((c >> 11) * 255 // 31, ((c >> 5) & 63) * 255 // 63, (c & 31) * 255 // 31)


def png(dec, path):
    """The frame buffer as a PNG (no dependencies)."""
    rows = b"".join(b"\0" + bytes(v for x in range(dec.w) for v in dec.rgb(dec.px[y * dec.w + x])) for y in range(dec.h))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", dec.w, dec.h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


class Viewer:
    """The radio's side: the handshake, the start, the reports read; a gap in their count starts it over."""

    KEEP_S = 1.0

    def __init__(self, transport, log=print):
        self.radio = rm08.Radio(transport)
        self.t = transport
        self.log = log
        self.dec = Decoder()
        self.seq = None
        self.kept = 0.0

    def ask(self, arg):
        self.t.write(rm08.encode(SCREEN, arg, b""))

    def start(self):
        kind, f = rm08.identify(self.radio)
        if kind != "ferrite":
            raise SystemExit(f"not Ferrite on the RM-08 ({kind}): the screen mirror is Ferrite's")
        self.ask(1)
        self.seq, self.kept = None, time.monotonic()

    def step(self, timeout_ms=50):
        """Reads what came; True if the picture changed."""
        now = time.monotonic()
        if now - self.kept >= self.KEEP_S:
            self.ask(2)  # keep on (starts it over only if the radio had stopped it)
            self.kept = now
        changed = False
        while True:
            try:
                r = self.t.read(timeout_ms)
            except rm08.Timeout:
                return changed
            timeout_ms = 1
            try:
                f = rm08.decode(r)
            except rm08.FrameError:
                continue
            if f.cmd != SCREEN:
                continue
            if not f.data:
                # the radio's refusal (stock's 0xE3 in `arg`: an 's' before the handshake, or one it doesn't know),
                # not a screen report (they always carry data): asking again would only ping-pong with it
                continue
            if self.seq is not None and f.arg != (self.seq + 1) & 0xFFFF and f.arg != 0:
                self.log(f"report {self.seq + 1} lost: starting over")
                self.dec.resync()
                self.ask(1)
            if f.arg == 0:
                self.dec.resync()  # a restart: its first report begins with what was left of an op, then SYNC
            self.seq = f.arg
            self.dec.feed(f.data)
            changed = True

    def stop(self):
        try:
            self.ask(0)
        except Exception:
            pass


def window(v, scale):
    import tkinter as tk
    root = tk.Tk()
    root.title("RM-08")
    img = tk.PhotoImage(width=W * scale, height=H * scale)
    tk.Label(root, image=img, bd=0).pack()
    hexes = {}

    def paint(d):
        x0, y0, x1, y1 = d
        for y in range(y0, y1 + 1):
            row = []
            for x in range(x0, x1 + 1):
                c = v.dec.px[y * W + x]
                h = hexes.get(c)
                if h is None:
                    h = hexes[c] = "#%02x%02x%02x" % v.dec.rgb(c)
                row.extend([h] * scale)
            line = "{" + " ".join(row) + "}"
            img.put(" ".join([line] * scale), to=(x0 * scale, y * scale))

    def tick():
        v.step(5)
        d = v.dec.take_dirty()
        if d:
            paint(d)
        root.after(15, tick)

    root.protocol("WM_DELETE_WINDOW", lambda: (v.stop(), root.destroy()))
    root.after(10, tick)
    root.mainloop()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--path", help="the hidraw path (see `rm08.py probe`)")
    ap.add_argument("--png", help="write the screen here once drawn whole, then exit")
    ap.add_argument("--scale", type=int, default=2)
    ap.add_argument("--wait", type=float, default=10.0, help="--png: seconds to wait for the whole screen")
    a = ap.parse_args(argv)
    v = Viewer(rm08.hid_transport(a.path))
    v.start()
    try:
        if a.png:
            end = time.monotonic() + a.wait
            quiet = None
            while time.monotonic() < end:
                if v.step(100):
                    quiet = time.monotonic()
                elif v.dec.syncs and quiet and time.monotonic() - quiet > 0.5:
                    break
            png(v.dec, a.png)
            print(f"{a.png}: {W}x{H}")
        else:
            window(v, a.scale)
    finally:
        v.stop()
        v.t.close()


if __name__ == "__main__":
    main()
