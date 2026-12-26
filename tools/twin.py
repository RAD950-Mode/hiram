"""A simulator beside a real radio (tools/camera.py): the radio's flash read over the link, a simulator started on it
(`ferrite-sim --twin`), the same keys to both, and the radio's own readback as the simulator's world: the battery, the
GPS, the signals, the clock (sim/src/twin.rs). What it takes to show the radio's screen in the simulator is saved as a
replay folder:

    flash.bin     the store's part of the SPI flash (never calibration or the update area), as `--flash` takes it
    replay.json   the build, the settings line that made the state, and per screen its keys and the readbacks

    tools/camera.py replay DIR [SCREEN]     the simulator on that flash, taken to that screen, its picture written
"""
import json
import os
import socket
import struct
import subprocess
import tempfile
import time
import zlib

import ferrite_link as fl

HERE = os.path.dirname(os.path.abspath(__file__))
FERRITE = os.path.dirname(HERE)

# The simulator's flash image (ferrite_store::sim::IMAGE_LEN): the chip from 0 to the packet mailbox's end, then the
# event log. Calibration sits inside the first and reads refused (LINK-59): left erased.
# Then the SSTV pictures (SimFlash::from_radio).
PARTS = ((0x000000, 0x0B0000), (0x2C0000, 0x2E0000), (0x15D000, 0x210000))
CALIBRATION = (0x00F000, 0x010000)
IMAGE_LEN = sum(b - a for a, b in PARTS)
SECTOR = 4096


def read_flash(r, was=None, log=lambda *_: None):
    """The radio's flash image over the link. With `was` (an earlier image) only the sectors whose CRC-32 changed are
    read again."""
    link, out = r.link, bytearray()
    blank = b"\xff" * SECTOR
    read = 0
    for lo, hi in PARTS:
        for at in range(lo, hi, SECTOR):
            here = len(out)
            if CALIBRATION[0] <= at < CALIBRATION[1]:
                out += blank
                continue
            crc = busy(lambda: link.data_crc(at, SECTOR))
            old = bytes(was[here:here + SECTOR]) if was else blank
            if zlib.crc32(old) == crc:
                out += old
                continue
            if zlib.crc32(blank) == crc:
                out += blank
                continue
            sec = b"".join(busy(lambda a=at + k: link.data_read(a, min(232, at + SECTOR - a))) for k in range(0, SECTOR, 232))
            if zlib.crc32(sec) != crc:
                raise OSError(f"flash sector {at:#x} changed while it was read")
            out += sec
            read += 1
    log(f"flash: {read} sectors read")
    return bytes(out)


def busy(f, tries=40):
    """`f` again while the radio says busy (the store writing)."""
    for k in range(tries):
        try:
            return f()
        except (fl.RadioError, SystemExit) as e:
            if k == tries - 1 or getattr(e, "status", 7) != 7:
                raise
            time.sleep(0.1)


class Sim:
    """A `ferrite-sim --twin` process on a flash image: `.r` its link (ferrite_link.Radio), `.frame()` its panel."""

    def __init__(self, exe, flash, secs=36000):
        self.dir = tempfile.TemporaryDirectory(prefix="twin-")
        path = os.path.join(self.dir.name, "flash.bin")
        with open(path, "wb") as f:
            f.write(flash)
        ports = [free_port() for _ in range(2)]
        self.proc = subprocess.Popen([exe, "--term-headless", str(secs), "--term-tcp", str(ports[0]), "--twin", str(ports[1]),
                                      "--flash", path], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(100):
                try:
                    self.port = socket.create_connection(("127.0.0.1", ports[1]), timeout=10)
                    break
                except OSError:
                    time.sleep(0.05)
            else:
                raise OSError("the simulator didn't start")
            self.buf = b""
            time.sleep(2.5)  # booted: the link answers from then on
            self.r = fl.Radio(f"tcp:127.0.0.1:{ports[0]}", name=b"twin.py")
        except BaseException:
            self.close()
            raise

    def close(self):
        for f in (lambda: self.r.close(), lambda: self.port.close(), self.proc.terminate, self.proc.wait, self.dir.cleanup):
            try:
                f()
            except (OSError, AttributeError):
                pass

    __enter__ = lambda self: self  # noqa: E731

    def __exit__(self, *_):
        self.close()

    def _line(self):
        while b"\n" not in self.buf:
            self._more()
        line, self.buf = self.buf.split(b"\n", 1)
        return line.decode()

    def _more(self):
        b = self.port.recv(65536)
        if not b:
            raise OSError("the simulator closed its port")
        self.buf += b

    def _ok(self, req):
        self.port.sendall(req)
        a = self._line()
        if a != "ok":
            raise OSError(f"the simulator: {a}")

    def world(self, text):
        """The radio's readback (`ui`, `ui radio`) as the simulator's world."""
        b = text.encode()
        self._ok(b"read %d\n" % len(b) + b)

    def clock(self, secs):
        self._ok(b"clock %d\n" % secs)

    def frame(self, fresh=False):
        """The panel now: (RGB565 bytes, dark). `fresh`: the same state drawn from scratch."""
        self.port.sendall(b"fresh\n" if fresh else b"frame\n")
        w = self._line().split()
        n = int(w[1]) * int(w[2]) * 2
        while len(self.buf) < n:
            self._more()
        px, self.buf = self.buf[:n], self.buf[n:]
        return px, w[3] == "1"


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def radio_clock(r):
    """The radio's clock (LINK-65): UTC seconds, or None while it has none."""
    try:
        rest = r._ok(fl.CLOCK)
        t = struct.unpack("<I", rest[:4])[0]
        return t or None
    except (fl.RadioError, struct.error):
        return None


def set_clock(r):
    """The radio's clock set to the computer's (LINK-65): a restart loses it, and the satellite pages need one."""
    if radio_clock(r) is None:
        r._ok(fl.CLOCK, struct.pack("<I", int(time.time())))


def save(folder, flash, info, screens):
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, "flash.bin"), "wb") as f:
        f.write(flash)
    with open(os.path.join(folder, "replay.json"), "w") as f:
        json.dump(dict(info, screens=screens), f, indent=1, default=float)


def load(folder):
    with open(os.path.join(folder, "flash.bin"), "rb") as f:
        flash = f.read()
    with open(os.path.join(folder, "replay.json")) as f:
        return flash, json.load(f)
