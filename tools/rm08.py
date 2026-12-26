#!/usr/bin/env python3
"""The RM-08's USB link from a PC: identify the radio, back up its settings flash with the stock firmware, enter
the bootloader, flash a .binX through Radtel's bootloader, pack an image, and Ferrite's console over USB.

    pip install hid            # or: pip install hidapi  (either works; only needed for a real radio)
    python3 tools/rm08.py probe                      # devices, report descriptor, which firmware answers
    python3 tools/rm08.py backup rm08-spi-0000.bin   # stock app: SPI flash 0x0000-0xFFFF, read only
    python3 tools/rm08.py enter-bootloader --yes     # stock app: 'U', the radio restarts into the bootloader
    python3 tools/rm08.py flash FILE.binX            # prints the plan; add --yes to send it
    python3 tools/rm08.py pack image.bin image.binX  # our image -> .binX (checks the C8000 tags, pads with 0xFF)
    python3 tools/rm08.py console '\r' ':' 'help\r'  # Ferrite's terminal over USB: keystrokes, as tools/term.py
    python3 tools/rm08.py console --lines sys flash  # a line console (the reader's): each line + Enter, to its "> "
    python3 tools/rm08.py link-hello                 # Ferrite's link HELLO over USB: version, build, radio model
    python3 tools/rm08.py dump-mcu rm08-mcu.bin      # the reader image: MCU flash 0x08000000-0x080FFFFF, read twice
    python3 tools/rm08.py dump-spi rm08-spi.bin      # the reader image: the whole SPI flash, checked by flashcrc
    python3 tools/rm08.py dump-spi rm08.fbin         # either dump into one backup file, Ferrite Console's (.fbin:
    python3 tools/rm08.py dump-mcu rm08.fbin         #   spi.bin and mcu.bin; the other dump already in it is kept)
    python3 tools/ferrite_link.py usb: info          # every link command over USB (usb: is this module's port)
    python3 tools/rm08.py install FILE.ffw --backup rm08-spi.bin [--language de]   # Ferrite from an update file
    python3 tools/rm08.py install FILE.ffw --parts-only   # only its SPI parts, Ferrite running (UPD-21)
    python3 tools/rm08.py restore rm08.fbin --yes    # the restorer image: the SPI backup put back (BACKUP-16; an
                                                      #   rm08-spi.bin from dump-spi still works)
    python3 tools/rm08.py erase-ferrite --yes         # the restorer image: Ferrite's own data erased (BACKUP-2.2)
    python3 tools/rm08.py --fake stock backup x.bin  # any command against a simulated radio (also the tests')

Everything here is in tools/RM08-USB.md: the report layout (64 bytes: ID 0xF0, len, cmd, arg BE, data,
CRC-16/XMODEM BE), what was confirmed in stock V0.14's code and what is still a guess.

Read only by construction, apart from `flash`, `install` (the bootloader, then Ferrite's own link: the SPI parts
inside the layout's part regions, UPD-24) and the restorer's `restore` / `erase-ferrite` (inside Ferrite's writable
ranges, never calibration or the boot fonts): the tool has no stock write, erase, picture or OTA command at all
('W', 'T'/'X' writes, 0x13 erase, 0x12/0x05/0x06 package writes, 0x10 picture mode), and never sends the
bootloader's handshake outside `flash`. `flash` refuses a file whose tags at 0x3E0 and 0x7E0 aren't "C8000       ",
prints what it will do, and sends nothing without --yes.
"""
import argparse
import glob
import re
import hashlib
import json
import os
import struct
import sys
import time
import zipfile
import zlib

VID, PID = 0x2E3C, 0x5745
REPORT_LEN, REPORT_ID = 64, 0xF0
MAX_DATA = REPORT_LEN - 7
ACK = 0x06
ERRORS = {0xE1: "handshake error", 0xE2: "data error", 0xE3: "address / wrong command", 0xE4: "write error / bad frame"}

# Commands (only read-side ones and the bootloader's; see the module docstring for what's deliberately missing).
HANDSHAKE, CPS_VERSION, CPS_SESSION, CPS_READ, CPS_END, CPS_TO_BOOT = 0x01, 0x02, ord("F"), ord("R"), ord("E"), ord("U")
BL_COUNT, BL_DATA, BL_FINISH = 0x04, 0x03, 0x45
CONSOLE = ord("c")
APP_HELLO, BOOT_HELLO, FERRITE_HELLO = b"PROGRAMC8000U", b"BOOTLOADER", b"FERRITE"

MODEL_TAG = b"C8000       "
TAG_OFFSETS = (0x3E0, 0x7E0)
APP_BASE = 0x08004000
APP_MAX = 0x080F0000 - APP_BASE          # 960 KB of flash less the 16 KB bootloader (its own limit: 0xEC000)
STAGED_AT, STAGED_MAGIC = 0x08080000, b"\x5a\xa5"   # the bootloader's staged-update magic (0x080007EC)
PACKET = 56                              # bootloader data bytes per packet
RAM_WINDOWS = (0x8000, 0x8020, 0x9000, 0x9020, 0x9040, 0xB000, 0xB020, 0xB040, 0xB060)
BACKUP_END = 0x10000
READ_LEN = 32


# ---- framing ----

def crc16(data, crc=0):
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def encode(cmd, arg=0, data=b"", pad=0xFF):
    data = bytes(data)
    if len(data) > MAX_DATA:
        raise ValueError(f"{len(data)} data bytes: at most {MAX_DATA} fit a report")
    body = bytes([cmd]) + arg.to_bytes(2, "big") + data
    r = bytes([REPORT_ID, len(body) + 2]) + body + crc16(body).to_bytes(2, "big")
    return r + bytes([pad]) * (REPORT_LEN - len(r))


class Frame:
    def __init__(self, cmd, arg, data):
        self.cmd, self.arg, self.data = cmd, arg, data

    @property
    def status(self):
        """A reply's status: stock puts it in arg's low byte (V0.14 0x0801D7B0), high byte 0."""
        return self.arg & 0xFF if self.arg >> 8 == 0 else None

    def __repr__(self):
        return f"Frame(cmd={self.cmd:#04x}, arg={self.arg:#06x}, data={self.data.hex()})"


class FrameError(Exception):
    pass


def decode(r):
    r = bytes(r)
    if len(r) < 7:
        raise FrameError(f"short report ({len(r)} bytes)")
    if r[0] != REPORT_ID:
        raise FrameError(f"report ID {r[0]:#04x}, not 0xF0")
    n = r[1]
    if n < 5 or n + 2 > len(r) or n + 2 > REPORT_LEN:
        raise FrameError(f"length byte {n}")
    if crc16(r[2:n]) != int.from_bytes(r[n:n + 2], "big"):
        raise FrameError("CRC mismatch")
    return Frame(r[2], int.from_bytes(r[3:5], "big"), r[5:n])


# ---- .binX (FINDINGS ".binX format"; the same operation decodes and encodes) ----

ENC_START, PHASE, STRIDE, SEG = 0x800, 0x818, 0xA8, 0x38
KEYS = (b"KDHT", b"RBGI", None)
PLAIN_TAIL = 10 * PACKET


def crypt(buf, plain_tail=PLAIN_TAIL):
    out = bytearray(buf)
    for i in range(ENC_START, max(ENC_START, len(out) - plain_tail)):
        key = KEYS[((i - PHASE) % STRIDE) // SEG]
        if key is None:
            continue
        k, p = key[i % 4], out[i]
        if p not in (0x00, 0xFF, k, k ^ 0xFF):
            out[i] = p ^ k
    return bytes(out)


def image_problems(data):
    """Why `data` (a .binX or its decoded image: the first 2 KB are plain in both) can't go to an RM-08."""
    bad = []
    if len(data) <= 0x800:
        return [f"{len(data)} bytes: too short for an image"]
    if len(data) > APP_MAX:
        bad.append(f"{len(data)} bytes: more than the app area ({APP_MAX})")
    for off in TAG_OFFSETS:
        if data[off:off + 12] != MODEL_TAG:
            bad.append(f"tag at {off:#05x} is {data[off:off + 12]!r}, not {MODEL_TAG!r} (not an RM-08 image)")
    # As a .binX or decoded: either one with the magic is refused (a flat image's coding can't hide it)
    o = STAGED_AT - APP_BASE
    if STAGED_MAGIC in (data[o:o + 2], crypt(data)[o:o + 2]):
        bad.append(f"0xA55A at {STAGED_AT:#x}: the bootloader's staged-update magic (it would install from there)")
    sp, reset = int.from_bytes(data[0:4], "little"), int.from_bytes(data[4:8], "little")
    if not 0x20000000 < sp <= 0x20038000:
        bad.append(f"initial stack {sp:#010x} not in SRAM")
    if not (reset & 1 and APP_BASE <= reset < APP_BASE + len(data)):
        bad.append(f"reset vector {reset:#010x} not Thumb code inside the image at {APP_BASE:#010x}")
    return bad


def packets(data):
    """The bootloader's data packets: 56 bytes each, the last zero-padded (Radtel's flasher)."""
    return [data[i:i + PACKET].ljust(PACKET, b"\0") for i in range(0, len(data), PACKET)]


# ---- transports ----

class Timeout(Exception):
    pass


class HidrawTransport:
    """Linux without the `hid` module: the kernel's own /dev/hidraw node (whole reports, the report ID first)."""

    def __init__(self, path):
        self.path = path.decode() if isinstance(path, bytes) else path
        self.fd = os.open(self.path, os.O_RDWR | os.O_NONBLOCK)

    def write(self, report):
        assert len(report) == REPORT_LEN and report[0] == REPORT_ID
        os.write(self.fd, bytes(report))

    def read(self, timeout_ms):
        import select
        if not select.select([self.fd], [], [], timeout_ms / 1000)[0]:
            raise Timeout()
        return os.read(self.fd, REPORT_LEN)

    def close(self):
        os.close(self.fd)


def hidraw_devices():
    """The RM-08s under /sys/class/hidraw (Linux), as `list_devices` gives them."""
    out = []
    for ue in sorted(glob.glob("/sys/class/hidraw/hidraw*/device/uevent")):
        with open(ue) as f:
            m = dict(l.rstrip("\n").split("=", 1) for l in f if "=" in l)
        ids = m.get("HID_ID", "").split(":")
        if len(ids) == 3 and (int(ids[1], 16), int(ids[2], 16)) == (VID, PID):
            out.append({"path": ("/dev/" + ue.split("/")[4]).encode(), "vendor_id": VID, "product_id": PID,
                        "product_string": m.get("HID_NAME", ""), "serial_number": m.get("HID_UNIQ", ""), "interface_number": -1})
    return out


def hid_transport(path=None):
    """The radio's HID: hidapi where Python has it, else Linux's hidraw."""
    try:
        import hid  # noqa: F401
    except ImportError:
        if not os.path.isdir("/sys/class/hidraw"):
            raise SystemExit("needs hidapi for Python: pip install hid (or hidapi), and the hidapi library")
        devs = hidraw_devices()
        if path is None and len(devs) != 1:
            raise SystemExit(f"{len(devs) or 'no'} {VID:04X}:{PID:04X} devices: " + ("pick one with --path" if devs else "is the radio on and its USB-C DATA port connected?"))
        return HidrawTransport(path or devs[0]["path"])
    return HidTransport(path)


class HidTransport:
    """hidapi through the `hid` module: pyhidapi (`hid.Device`) or cython-hidapi (`hid.device`)."""

    def __init__(self, path=None):
        import hid  # noqa: import here: optional
        self.hid = hid
        devs = list_devices()
        if not devs:
            raise SystemExit(f"no {VID:04X}:{PID:04X} device (is the radio on and the USB-C DATA port connected?)")
        if path is None:
            if len(devs) > 1:
                raise SystemExit("more than one RM-08: pick one with --path (see `probe`)")
            path = devs[0]["path"]
        if hasattr(hid, "Device"):
            self.dev = hid.Device(path=path)
        else:
            self.dev = hid.device()
            self.dev.open_path(path)
        self.path = path

    def write(self, report):
        assert len(report) == REPORT_LEN and report[0] == REPORT_ID
        self.dev.write(bytes(report))

    def read(self, timeout_ms):
        if hasattr(self.hid, "Device"):
            r = self.dev.read(REPORT_LEN, timeout=timeout_ms)
        else:
            r = self.dev.read(REPORT_LEN, timeout_ms)
        if not r:
            raise Timeout()
        r = bytes(r)
        # Some backends drop the report ID of a numbered report; put it back.
        if r[0] != REPORT_ID and len(r) == REPORT_LEN - 1:
            r = bytes([REPORT_ID]) + r
        return r

    def close(self):
        self.dev.close()


class WsTransport:
    """A relay of whole 64-byte reports over a WebSocket (`tools/bridge.py --hid`'s protocol, also the rm08head's
    ws://HEAD/bridge): binary frames both ways, text frames are JSON notes. Needs the `websocket-client` module."""

    def __init__(self, url):
        import json as _json
        import websocket  # noqa: import here: optional
        self.ws = websocket.create_connection(url, timeout=10)
        self.closed = None
        hello = self.ws.recv()
        m = _json.loads(hello) if isinstance(hello, str) else {}
        if "error" in m or "bridge" not in m:
            self.ws.close()
            raise SystemExit(f"the bridge refused: {m.get('error', hello)!r}")
        self.name = m.get("name", "")
        self.path = url

    def write(self, report):
        assert len(report) == REPORT_LEN and report[0] == REPORT_ID
        if self.closed:
            raise SystemExit(f"the bridge closed: {self.closed}")
        self.ws.send_binary(bytes(report))

    def read(self, timeout_ms):
        import json as _json
        import websocket
        deadline = time.time() + timeout_ms / 1000
        while True:
            left = deadline - time.time()
            if left <= 0 or self.closed:
                raise Timeout()
            self.ws.settimeout(left)
            try:
                r = self.ws.recv()
            except websocket.WebSocketTimeoutException:
                raise Timeout()
            except websocket.WebSocketConnectionClosedException:
                self.closed = self.closed or "connection closed"
                raise Timeout()
            if isinstance(r, str):
                try:
                    m = _json.loads(r)
                except ValueError:
                    m = {}
                if "closed" in m:
                    self.closed = m["closed"]
                continue
            r = bytes(r)
            if r and r[0] != REPORT_ID and len(r) == REPORT_LEN - 1:
                r = bytes([REPORT_ID]) + r
            return r

    def close(self):
        try:
            self.ws.close()
        except Exception:
            pass


def list_devices():
    try:
        import hid
    except ImportError:
        if os.path.isdir("/sys/class/hidraw"):
            return hidraw_devices()
        raise SystemExit("needs hidapi for Python: pip install hid (or hidapi), and the hidapi library")
    return [dict(d) for d in hid.enumerate(VID, PID)]


def report_descriptor(dev_info, transport=None):
    """The report descriptor: from sysfs on Linux (no traffic to the radio), else hidapi when it offers it."""
    path = dev_info.get("path", b"")
    path = path.decode() if isinstance(path, bytes) else str(path)
    for rd in glob.glob("/sys/class/hidraw/hidraw*/device/report_descriptor"):
        node = "/dev/" + rd.split("/")[4]
        if node == path:
            with open(rd, "rb") as f:
                return f.read()
    if transport is not None and hasattr(transport.dev, "get_report_descriptor"):
        return bytes(transport.dev.get_report_descriptor())
    return None


def report_ids(desc):
    """(report ID, input bits, output bits, feature bits) from a report descriptor: enough to see report 0xF0."""
    out, rid, size, count, i = {}, 0, 0, 0, 0
    while i < len(desc):
        b = desc[i]
        n = (0, 1, 2, 4)[b & 3]
        val = int.from_bytes(desc[i + 1:i + 1 + n], "little")
        tag = b & 0xFC
        if tag == 0x84:
            rid = val
        elif tag == 0x74:
            size = val
        elif tag == 0x94:
            count = val
        elif tag in (0x80, 0x90, 0xB0):
            k = {0x80: 0, 0x90: 1, 0xB0: 2}[tag]
            out.setdefault(rid, [0, 0, 0])[k] += size * count
        i += 1 + n
    return {r: tuple(v) for r, v in out.items()}


# ---- the simulated radio (the tests' and --fake's) ----

class FakeRM08:
    """The RM-08 as the docs describe it: the stock app (normal mode, CPS mode: V0.14 0x08010E74), the bootloader
    (FINDINGS "USB update protocol") or our image (at32-usbd's console). `faults` inject trouble:
    {"drop": {packet: times}, "error": {packet: code}} for the bootloader, keyed by data packet index or "count",
    "hello", "finish"."""

    def __init__(self, mode="stock", spi=None, faults=None):
        self.mode = mode
        self.spi = spi if spi is not None else bytes((i * 7 + (i >> 8)) & 0xFF for i in range(BACKUP_END))
        self.faults = faults or {}
        self.queue = []
        self.sent = []                  # every report the host wrote
        self.cmds = []                  # (mode, cmd) of each decoded request
        self.state = 0                  # stock: 0 normal, 1-3 CPS
        self.errors = 0
        self.flashed = {}
        self.count = None
        self.finished = False
        self.console_in = b""
        self.link_in = b""             # ferrite: the link's bytes since the last 0x00
        self.connected = False
        self.model = 2                 # ferrite: HELLO's model byte (None: an answer without one)

    def _reply(self, cmd, status, data=b""):
        self.queue.append(encode(cmd, status, data, pad=0))

    def _fault(self, key):
        drops = self.faults.get("drop", {})
        if drops.get(key, 0) > 0:
            drops[key] -= 1
            return "drop"
        errs = self.faults.get("error", {})
        if key in errs:
            return errs.pop(key)
        return None

    def write(self, report):
        assert len(report) == REPORT_LEN, len(report)
        self.sent.append(bytes(report))
        getattr(self, "_" + self.mode)(bytes(report))

    def read(self, timeout_ms):
        if not self.queue:
            raise Timeout()
        return self.queue.pop(0)

    def close(self):
        pass

    def _stock(self, r):
        try:
            f = decode(r)
        except FrameError:
            if self.state:
                self._reply(r[2], 0xE4)
                self.errors += 1
                if self.errors >= 5:
                    self.state = 0
            else:
                self._reply(1, 0xE4)
            return
        self.cmds.append(("stock", f.cmd))
        if self.state == 0:
            if f.data == APP_HELLO:
                self.state = 1
                self._reply(1, ACK)
            else:
                self._reply(1, 0xE4)
        elif self.state == 1:
            if f.cmd == CPS_VERSION:
                self.state = 2
                self._reply(f.cmd, ACK, b"Ver0.14SVer1.00")
            else:
                self._reply(f.cmd, 0xE3)
        elif self.state == 2:
            if f.cmd == CPS_SESSION:
                self.state = 3
                self._reply(f.cmd, ACK, bytes(range(32)))
            elif f.cmd == CPS_TO_BOOT:
                self._reply(f.cmd, ACK)
                self.mode, self.state = "bootloader", 0
            else:
                self._reply(f.cmd, 0xE3)
        elif self.state == 3:
            if f.cmd == CPS_READ:
                a = f.arg
                if a in RAM_WINDOWS:
                    self._reply(f.cmd, ACK, bytes([0xA0 | RAM_WINDOWS.index(a)]) * READ_LEN)
                else:
                    self._reply(f.cmd, ACK, self.spi[a:a + READ_LEN].ljust(READ_LEN, b"\xff"))
            elif f.cmd == CPS_END:
                self._reply(f.cmd, ACK)
                self.state = 0
            # anything else: stock doesn't answer in this state

    def _bootloader(self, r):
        try:
            f = decode(r)
        except FrameError:
            self._reply(0, 0xE2)
            return
        self.cmds.append(("bootloader", f.cmd))
        key = {HANDSHAKE: "hello", BL_COUNT: "count", BL_FINISH: "finish"}.get(f.cmd, f.arg)
        fault = self._fault(key)
        if fault == "drop":
            return
        if fault is not None:
            self._reply(f.cmd, fault)
            return
        if f.cmd == HANDSHAKE:
            self._reply(f.cmd, ACK if f.data == BOOT_HELLO else 0xE1)
        elif f.cmd == BL_COUNT:
            self.count = int.from_bytes(f.data[:2], "big")
            self._reply(f.cmd, ACK)
        elif f.cmd == BL_DATA:
            if self.count is None or f.arg >= self.count or len(f.data) != PACKET:
                self._reply(f.cmd, 0xE3)
                return
            self.flashed[f.arg] = f.data
            self._reply(f.cmd, ACK)
        elif f.cmd == BL_FINISH:
            self.finished = True
            self._reply(f.cmd, ACK)
        else:
            self._reply(f.cmd, 0xE1)

    def _ferrite(self, r):
        try:
            f = decode(r)
        except FrameError:
            self._reply(1, 0xE4)
            return
        self.cmds.append(("ferrite", f.cmd))
        if f.cmd == HANDSHAKE and f.data == APP_HELLO:
            self.connected = True
            self._reply(1, ACK, FERRITE_HELLO)
        elif f.cmd == CPS_TO_BOOT and self.connected:
            self._reply(f.cmd, ACK)
            self.mode = "bootloader"
        elif f.cmd == CONSOLE and (b"\x00" in f.data or self.link_in):
            self._link(f.data)
        elif f.cmd == CONSOLE:
            self.console_in += f.data
            while b"\r" in self.console_in:
                line, self.console_in = self.console_in.split(b"\r", 1)
                out = line + b"\r\n"
                if line.strip() == b"sys":
                    out += b"ferrite-reader rm08 uid 001122334455667788990011\r\n"
                elif line.strip():
                    out += b"unknown command\r\n"
                out += b"> "
                for i in range(0, len(out), MAX_DATA):
                    self.queue.append(encode(CONSOLE, len(self.queue), out[i:i + MAX_DATA], pad=0))
        else:
            self._reply(f.cmd, 0xE3)

    def _link(self, data):
        """Ferrite's link on the console pipe (as on the cable): COBS frames between 0x00s; HELLO answered as the
        RM-08 build answers it (the model byte last), anything else `unknown type`."""
        import ferrite_link as fl
        self.link_in += data
        while b"\x00" in self.link_in:
            raw, _, self.link_in = self.link_in.partition(b"\x00")
            if not raw:
                continue
            fr = fl.cobs_decode(raw)
            ty, seq = fr[0], fr[1]
            if ty == fl.HELLO:
                ver = b"0.9.9-fake"
                pay = bytes([0, fl.PROTOCOL, 224, 1, len(ver)]) + ver + bytes([0x40, 0, 3, 3]) + (0x12345678).to_bytes(4, "little")
                if self.model is not None:
                    pay += bytes([self.model])
            else:
                pay = bytes([2])
            body = bytes([ty | 0x80, seq]) + pay
            out = fl.cobs_encode(body + fl.crc16(body).to_bytes(2, "little")) + b"\x00"
            for i in range(0, len(out), MAX_DATA):
                self.queue.append(encode(CONSOLE, len(self.queue), out[i:i + MAX_DATA], pad=0))

    @property
    def image(self):
        return b"".join(self.flashed[i] for i in sorted(self.flashed))


class FakeReader(FakeRM08):
    """The reader image's RM-08 build as `reader/src/main.rs` + `rm08.rs` behave over the console pipe: the CPS
    handshake (ACK + FERRITE), then ferrite_core::reader's console: lines echoed as typed, each answer ending in
    "> "; `sys`, `flash`, `flashcrc` (its line after the prompt, as the radio's runs in its loop), `mdump`, `fdump` and
    `fdumpz` with their frames, ACK / NAK / CAN, and 'U'. `mcu` and `spi` are the two flashes (the MCU's at
    0x08000000; `sys` and `flash` report their sizes). `faults`: {"mdump_bad": {line address: times}} returns that
    mdump line with one byte wrong (its sum still right, as a byte lost and replaced would), {"frame_bad": {address:
    times}} sends that frame with its CRC broken, {"silent_after": n} stops answering after n console reports,
    {"flashcrc_bad": True} answers `flashcrc` with a CRC one bit off."""

    def __init__(self, mcu=None, spi=None, faults=None, jedec=None):
        super().__init__("ferrite", spi=b"", faults=faults)
        self.mcu = mcu if mcu is not None else bytes((i * 31 + (i >> 9)) & 0xFF for i in range(0x10000))
        self.spi = spi if spi is not None else bytes((i >> 4) & 0xFF if i < 0x8000 else 0xFF for i in range(0x40000))
        self.jedec = jedec if jedec is not None else 0xEF4000 | (len(self.spi).bit_length() - 1)
        self.line = b""
        self.dump = None              # a running fdump: its state
        self.seq_out = 0
        self.reports_in = 0
        self.lines = []               # every command line the host sent

    def _ferrite(self, r):
        try:
            f = decode(r)
        except FrameError:
            self._reply(1, 0xE4)
            return
        self.cmds.append(("reader", f.cmd))
        if f.cmd == HANDSHAKE and f.data == APP_HELLO:
            self.connected, self.line, self.dump, self.seq_out = True, b"", None, 0
            self._reply(1, ACK, FERRITE_HELLO)
        elif f.cmd == CPS_TO_BOOT and self.connected:
            self._reply(f.cmd, ACK)
            self.mode = "bootloader"
        elif f.cmd == CONSOLE and self.connected:
            self.reports_in += 1
            if self.reports_in > self.faults.get("silent_after", 1 << 30):
                return
            for c in f.data:
                self._byte(c)
        else:
            self._reply(f.cmd, 0xE3)

    def _out(self, b):
        for i in range(0, len(b), MAX_DATA):
            self.queue.append(encode(CONSOLE, self.seq_out & 0xFFFF, b[i:i + MAX_DATA], pad=0))
            self.seq_out += 1

    def _byte(self, c):
        if self.dump is not None:
            return self._dump_byte(c)
        if c in (0x0D, 0x0A):
            line, self.line = self.line.decode("ascii", "replace"), b""
            self._out(b"\r\n")
            self.lines.append(line)
            if self._run(line.split()) is not False and self.dump is None:
                self._out(b"> ")
        elif 0x20 <= c < 0x7F and len(self.line) < 63:
            self.line += bytes([c])
            self._out(bytes([c]))

    def _run(self, w):
        if not w:
            return
        num = lambda s: int(s, 0)  # noqa: E731
        if w[0] == "sys":
            self._out(f"Ferrite reader 0.9.10-fake  clock 120 MHz  mcu idcode 70050242  flash {len(self.mcu) // 1024} KB"
                      f"  uid 0011223344556677889900AA\r\n".encode())
        elif w[0] == "help":
            self._out(b"sys | flash | flashcrc   (SPI flash, read only)\r\nfdump <addr> <len> [baud]   (...)\r\n"
                      b"mdump <addr> <len>          (MCU flash, read only)\r\n")
        elif w[0] == "flash":
            self._out(f"flash id {self.jedec:06X} (Winbond, {len(self.spi) // 1024} KB) status 00 uid 0102030405060708"
                      f"  cal sector sum 0000ABCD\r\n".encode())
        elif w[0] == "flashcrc":
            self._out(b"> ")  # the prompt first: the check runs in the radio's loop
            crc = zlib.crc32(self.spi) ^ (1 if self.faults.get("flashcrc_bad") else 0)
            self._out(f"flash crc32 {crc:08X} over {len(self.spi) // 1024} KB, 1 s (read + CRC "
                      f"1000 KB/s)\r\n".encode())
            return False
        elif w[0] == "mdump" and len(w) == 3:
            a, n = num(w[1]), num(w[2])
            end = 0x08000000 + len(self.mcu)
            if not (0x08000000 <= a < end and n <= end - a):
                self._out(f"mdump: 0x08000000-0x{end - 1:08X} only\r\n".encode())
                return
            for at in range(a, a + n, 32):
                b = bytearray(self.mcu[at - 0x08000000:min(at + 32, a + n) - 0x08000000])
                bad = self.faults.get("mdump_bad", {})
                if bad.get(at, 0) > 0:
                    bad[at] -= 1
                    b[0] = (b[0] + 1) & 0xFF
                    b[1] = (b[1] - 1) & 0xFF
                self._out(f"{at:X}:{b.hex().upper()}*{sum(b) & 0xFF:02X}\r\n".encode())
            self._out(b"dump: end\r\n")
        elif w[0] in ("fdump", "fdumpz") and len(w) >= 3:
            a, n = num(w[1]), num(w[2])
            if a >= len(self.spi) or n == 0 or n > len(self.spi) - a:
                self._out(f"fdump: range {a:06X}+{n:X} outside the {len(self.spi) // 1024} KB chip\r\n".encode())
                return
            self._out(f"fdump {a:06X} {n:X} 500000 ready, clock 120 MHz\r\n".encode())
            self.dump = {"z": w[0] == "fdumpz", "addr": a, "len": n, "done": 0, "synced": False, "sync": b"",
                         "frame": None, "end": False}
        else:
            self._out(b"?  (help)\r\n")

    def _frame(self):
        d = self.dump
        if d["done"] >= d["len"]:
            body = struct.pack("<IIII", d["addr"], d["len"], zlib.crc32(self.spi[d["addr"]:d["addr"] + d["len"]]), 0)
            hdr = b"FD" + bytes([ord("E"), 0]) + struct.pack("<IH", d["addr"], 16)
            d["end"] = True
        else:
            at = d["addr"] + d["done"]
            step = 16384 if d["z"] else 4096
            chunk = self.spi[at:at + min(step, d["len"] - d["done"])]
            if not d["z"]:
                body, kind = chunk, ord("B")
            elif chunk == b"\xff" * len(chunk):
                body, kind = b"\x01", ord("Z")
            else:
                c = zlib.compressobj(9, zlib.DEFLATED, -15)
                z = c.compress(chunk) + c.flush()
                body, kind = (b"\x04" + z, ord("Z")) if len(z) < len(chunk) - 1 else (b"\x00" + chunk, ord("Z"))
            hdr = b"FD" + bytes([kind, 0]) + struct.pack("<IH", at, len(body))
            d["chunk"] = len(chunk)
        crc = zlib.crc32(hdr + body).to_bytes(4, "little")
        bad = self.faults.get("frame_bad", {})
        key = struct.unpack_from("<I", hdr, 4)[0] if not d["end"] else "end"
        if bad.get(key, 0) > 0:
            bad[key] -= 1
            crc = bytes([crc[0] ^ 0xFF]) + crc[1:]
        d["frame"] = hdr + body
        self._out(hdr + body + crc)

    def _dump_byte(self, c):
        d = self.dump
        if not d["synced"]:
            d["sync"] = (d["sync"] + bytes([c]))[-4:]
            if d["sync"] == b"FDS1":
                d["synced"] = True
                self._out(b"FDOK")
                self._frame()
            return
        if c == 0x06:  # ACK
            if d["end"]:
                crc = zlib.crc32(self.spi[d["addr"]:d["addr"] + d["len"]])
                self.dump = None
                self._out(f"\r\nfdump end crc32 {crc:08X}, {d['len']} bytes in 1 blocks, 0 resends, 1 ms\r\n"
                          f"uart rx 0 framing 0 overrun 0 ring dropped 0\r\n> ".encode())
                return
            d["done"] += d["chunk"]
            self._frame()
        elif c == 0x15:  # NAK: the same frame again
            self._out(d["frame"] + zlib.crc32(d["frame"]).to_bytes(4, "little"))
        elif c == 0x18:  # CAN
            self.dump = None
            self._out(f"\r\nfdump stopped at {d['addr'] + d['done']:06X}: cancelled by the host; back to 115200 baud"
                      f"\r\n> ".encode())


# ---- the conversation ----

class Radio:
    def __init__(self, transport, log=None, timeout_ms=1000):
        self.t = transport
        self.log = log or (lambda s: None)
        self.timeout_ms = timeout_ms

    def request(self, cmd, arg=0, data=b"", tries=1):
        """Sends one report and returns the decoded reply; resends on silence, `tries` sends in all."""
        report = encode(cmd, arg, data)
        for n in range(tries):
            self.t.write(report)
            try:
                # Ferrite streams its log as CONSOLE reports (the bring-up build from power-on): an answer is the
                # first report that isn't one, unless CONSOLE is what was asked
                for _ in range(64):
                    f = decode(self.t.read(self.timeout_ms))
                    if f.cmd != CONSOLE or cmd == CONSOLE:
                        return f
                raise Timeout()
            except Timeout:
                self.log(f"no reply to {cmd:#04x} arg {arg:#06x} (send {n + 1} of {tries})")
        raise Timeout(f"no reply to command {cmd:#04x} arg {arg:#06x} after {tries} sends")

    def drain(self):
        try:
            while True:
                self.t.read(50)
        except Timeout:
            pass


def expect_ack(f, cmd, what):
    if f.cmd != cmd or f.status != ACK:
        st = f.status
        why = ERRORS.get(st, f"status {st:#04x}" if st is not None else f"arg {f.arg:#06x}")
        raise SystemExit(f"{what}: unexpected reply {f!r} ({why}); stopped")
    return f


def identify(radio):
    """Sends the CPS handshake only. Returns ("ferrite"|"stock"|"other", reply). Stock enters CPS mode on it."""
    try:
        f = radio.request(HANDSHAKE, 0, APP_HELLO)
    except Timeout:
        return "silent", None
    if f.status == ACK and f.data.startswith(FERRITE_HELLO):
        return "ferrite", f
    if f.status == ACK and not f.data:
        return "stock", f
    return "other", f


def cps_open(radio):
    kind, f = identify(radio)
    if kind != "stock":
        raise SystemExit(f"the stock app didn't answer the CPS handshake as V0.14 does ({kind}: {f!r}); stopped")
    v = expect_ack(radio.request(CPS_VERSION), CPS_VERSION, "version")
    return v.data


def cps_session(radio):
    return expect_ack(radio.request(CPS_SESSION), CPS_SESSION, "session (F)").data


def cps_close(radio):
    expect_ack(radio.request(CPS_END), CPS_END, "end (E)")


def backup(radio, log=print, progress=None):
    """SPI flash 0x0000-0xFFFF through stock's 'R': 2,048 reads of 32 bytes. Returns (data, info)."""
    version = cps_open(radio)
    session = cps_session(radio)
    out = bytearray()
    t0 = time.time()
    for addr in range(0, BACKUP_END, READ_LEN):
        f = radio.request(CPS_READ, addr, tries=3)
        if f.cmd != CPS_READ or f.status != ACK or len(f.data) != READ_LEN:
            raise SystemExit(f"read {addr:#06x}: unexpected reply {f!r}; stopped (framing is inferred, see RM08-USB.md)")
        out += f.data
        if progress and addr % 0x1000 == 0:
            progress(addr)
    cps_close(radio)
    info = {
        "what": "RM-08 SPI flash 0x0000-0xFFFF read with stock 'R' (32 bytes per request)",
        "version": version.decode("ascii", "replace"),
        "session_F": session.hex(),
        "sha256": hashlib.sha256(out).hexdigest(),
        "seconds": round(time.time() - t0, 1),
        "not_flash": {f"{a:#06x}": {"len": READ_LEN, "note": "a RAM structure stock returns instead of flash"}
                      for a in RAM_WINDOWS},
    }
    info["not_flash"]["0x9040"]["note"] += "; only the first 6 bytes are set (the rest echo the request buffer)"
    return bytes(out), info


def flash(radio, data, log=print):
    pk = packets(data)
    f = radio.request(HANDSHAKE, 0, BOOT_HELLO, tries=4)
    if f.status in ERRORS:
        raise SystemExit(f"handshake refused: {ERRORS[f.status]}")
    log(f"bootloader answered the handshake ({f!r})")
    send_acked(radio, BL_COUNT, 0, len(pk).to_bytes(2, "big"), "packet count")
    t0 = time.time()
    for i, p in enumerate(pk):
        send_acked(radio, BL_DATA, i, p, f"packet {i}")
        if i % 500 == 0:
            log(f"  {i}/{len(pk)}")
    send_acked(radio, BL_FINISH, 0, b"", "finish")
    log(f"sent {len(pk)} packets in {time.time() - t0:.1f} s")
    return len(pk)


def send_acked(radio, cmd, arg, data, what, tries=4):
    """Stop-and-wait as Radtel's flasher: a reply within ~1 s, else resend; 3 resends at most. A data error (E2)
    is resent too (counted); any other error or reply stops."""
    report = encode(cmd, arg, data)
    for n in range(tries):
        radio.t.write(report)
        try:
            f = decode(radio.t.read(radio.timeout_ms))
        except Timeout:
            radio.log(f"{what}: no reply, resending ({n + 1}/{tries})")
            continue
        except FrameError as e:
            raise SystemExit(f"{what}: bad reply ({e}); stopped")
        if f.status == ACK:
            return f
        if f.status == 0xE2:
            radio.log(f"{what}: data error, resending ({n + 1}/{tries})")
            continue
        why = ERRORS.get(f.status, f"unexpected reply {f!r}")
        raise SystemExit(f"{what}: {why}; stopped")
    raise SystemExit(f"{what}: no acknowledgement after {tries} sends; stopped")


class UsbPort:
    """Ferrite's console pipe as a byte stream: what the radio's programming cable is on an RT-950. Bytes out go in
    CONSOLE reports of up to 57 (`arg` counting them), bytes in are CONSOLE reports' data; anything else that comes
    is set aside in `other`. The session must be open (`identify` said "ferrite"). Shaped as ferrite_link's ports
    (`write`, `read`, `buf`, `baud`, `close`), so the whole link protocol runs over it (`ferrite_link.py usb: ...`)."""

    def __init__(self, radio, read_ms=50):
        self.radio, self.read_ms = radio, read_ms
        self.seq = 0
        self.buf = bytearray()
        self.other = []

    def write(self, b):
        for i in range(0, len(b), MAX_DATA):
            self.radio.t.write(encode(CONSOLE, self.seq, b[i:i + MAX_DATA]))
            self.seq = (self.seq + 1) & 0xFFFF

    def read(self):
        """What has come (waiting up to `read_ms` for the first report, then taking whatever else is there)."""
        got, wait = b"", self.read_ms
        while True:
            try:
                f = decode(self.radio.t.read(wait))
            except Timeout:
                return got
            except FrameError:
                continue
            if f.cmd == CONSOLE:
                got += f.data
                wait = 1
            else:
                self.other.append(f)

    def baud(self, rate):
        pass  # no rate on USB: the radio takes BAUD's answer and changes nothing

    def close(self):
        self.radio.t.close()


def usb_port(path=None):
    """ferrite_link's `usb:` port: the one RM-08 (or `path`), its session opened."""
    # (a ws:// path: the remote head's bridge to the radio's USB, as `--path` takes it)
    radio = Radio(WsTransport(path) if path and path.startswith(("ws://", "wss://")) else hid_transport(path))
    kind, f = identify(radio)
    if kind != "ferrite":
        raise SystemExit(f"not Ferrite on the RM-08's USB ({kind}); the link needs our image")
    return UsbPort(radio)


ANSI = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")


def terminal(radio, keys, out=None, idle_ms=1500):
    """Ferrite's terminal over USB, as tools/term.py drives it over the cable: each of `keys` is sent as typed
    (Python escapes: '\\r' Enter, '\\x1b' Esc; in auto, Enter opens the terminal), then what comes back until
    it has been quiet for `idle_ms` is printed with the ANSI codes taken out."""
    out = out or sys.stdout
    kind, f = identify(radio)
    if kind != "ferrite":
        raise SystemExit(f"not a Ferrite image ({kind}); the terminal needs ours")
    port = UsbPort(radio)
    for k in keys:
        b = k.encode().decode("unicode_escape").encode("latin1")
        port.write(b)
        got, quiet = b"", time.time() + idle_ms / 1000
        while time.time() < quiet:
            more = port.read()
            if more:
                got += more
                quiet = time.time() + idle_ms / 1000
        txt = ANSI.sub(b" ", got).decode("latin1")
        out.write(f"--- sent {b!r}: {len(got)} bytes\n")
        out.write("".join(ln.rstrip() + "\n" for ln in re.split(r"[\r\n]+", txt) if ln.strip()))
    out.flush()


def link_hello(radio, out=None):
    """Ferrite's link HELLO over USB (ferrite_link's Link over UsbPort): the answer and the radio's model.
    Returns the model id (1 when the answer has no model byte: an RT-950 Pro's)."""
    out = out or sys.stdout
    import ferrite_link as fl
    kind, f = identify(radio)
    if kind != "ferrite":
        raise SystemExit(f"not a Ferrite image ({kind}); the link needs ours")
    link = fl.Link(UsbPort(radio))
    hello = link.hello(b"rm08.py")
    ver, rest = fl.text(hello[3:])
    model = fl.hello_model(rest)
    gen = int.from_bytes(rest[4:8], "little") if len(rest) >= 8 else None
    out.write(f"protocol {hello[0]}, max payload {hello[1]}, may go on {bool(hello[2])}, firmware {ver}, build "
              f"{fl.build_name(rest)}, caps {rest[1] if len(rest) > 1 else 0:#04x}, layouts "
              f"{tuple(rest[2:4])}, lists generation {gen:#010x}\n" if gen is not None else f"answer {hello.hex()}\n")
    out.write(f"radio: {fl.MODELS.get(model, 'unknown')} (model byte {model}"
              f"{', none sent' if len(rest) <= 8 else ''})\n")
    out.flush()
    return model


def console(radio, lines, out=None, idle_ms=1500):
    out = out or sys.stdout
    kind, f = identify(radio)
    if kind != "ferrite":
        raise SystemExit(f"not a Ferrite image ({kind}); the console needs ours")
    seq = 0
    for line in lines:
        b = line.encode() + b"\r"
        for i in range(0, len(b), MAX_DATA):
            radio.t.write(encode(CONSOLE, seq, b[i:i + MAX_DATA]))
            seq = (seq + 1) & 0xFFFF
        text = b""
        deadline = time.time() + idle_ms / 1000
        while not text.endswith(b"> "):
            try:
                g = decode(radio.t.read(100))
            except Timeout:
                if time.time() > deadline:
                    break
                continue
            if g.cmd == CONSOLE:
                text += g.data
                deadline = time.time() + idle_ms / 1000
        out.write(text.decode("ascii", "replace"))
    out.flush()


# ---- the reader image over USB: dump-mcu, dump-spi ----

READER_MARK = b"fdump <addr> <len>"   # in the reader's `help` (Ferrite Console's READER_MARK)
MCU_BASE = 0x08000000
FD_ACK, FD_NAK, FD_CAN = 0x06, 0x15, 0x18
FD_HDR = 10
ZCHUNK = 16384


class DumpError(Exception):
    pass


class ReaderLink:
    """The reader image's console over the pipe (reader/src/rm08.rs): lines out, bytes in, each CONSOLE report's
    sequence (`arg`) checked so a report the host missed (hidraw's queue overflowing while this process was busy)
    is seen, not glossed over: `gaps` counts them. `idle` is how long silence may last inside an answer."""

    def __init__(self, radio, idle=3.0, log=None):
        self.radio, self.t = radio, radio.t
        self.idle = idle
        self.log = log or (lambda s: None)
        self.buf = bytearray()
        self.seq_in = 0                  # the radio's first CONSOLE report after the handshake is 0
        self.seq_out = 0
        self.gaps = 0

    def write(self, b):
        for i in range(0, len(b), MAX_DATA):
            self.t.write(encode(CONSOLE, self.seq_out, b[i:i + MAX_DATA]))
            self.seq_out = (self.seq_out + 1) & 0xFFFF

    def pull(self, wait_ms=20):
        """One report into `buf`; False on silence."""
        try:
            f = decode(self.t.read(wait_ms))
        except Timeout:
            return False
        except FrameError:
            self.gaps += 1
            return True
        if f.cmd != CONSOLE:
            return True
        if f.arg != self.seq_in:
            self.gaps += 1
        self.seq_in = (f.arg + 1) & 0xFFFF
        self.buf += f.data
        return True

    def read_until(self, pat, idle=None, total=None):
        """Everything up to and including `pat`; Timeout after `idle` s with nothing new (or `total` s in all)."""
        idle = self.idle if idle is None else idle
        t0 = last = time.time()
        while True:
            i = self.buf.find(pat)
            if i >= 0:
                out = bytes(self.buf[:i + len(pat)])
                del self.buf[:i + len(pat)]
                return out
            if self.pull():
                last = time.time()
            elif time.time() - last > idle or (total is not None and time.time() - t0 > total):
                raise Timeout(f"waiting for {pat!r}: {bytes(self.buf[-80:])!r}")

    def read_exact(self, n, idle=None):
        idle = self.idle if idle is None else idle
        last = time.time()
        while len(self.buf) < n:
            if self.pull():
                last = time.time()
            elif time.time() - last > idle:
                raise Timeout(f"waiting for {n} bytes, {len(self.buf)} came")
        out = bytes(self.buf[:n])
        del self.buf[:n]
        return out

    def quiet(self, gap=0.3):
        """Drops whatever comes until the radio has been silent for `gap` s."""
        last = time.time()
        while time.time() - last < gap:
            if self.pull():
                last = time.time()
        self.buf.clear()

    def command(self, line, idle=None, total=None):
        """A console line and its answer, the echo and the prompt left out."""
        self.buf.clear()
        self.write(line.encode() + b"\r")
        # The prompt follows a line end ("> " alone also appears in `help`'s "<addr> <len>").
        text = self.read_until(b"\r\n> ", idle, total)
        echo, _, rest = text.partition(b"\r\n")
        return rest[:-2]


def open_reader(radio, log=print, idle=3.0):
    """The session opened and the image checked to be the reader (its `help`): a ReaderLink."""
    kind, f = identify(radio)
    if kind != "ferrite":
        raise SystemExit(f"not a Ferrite image on the USB ({kind}); flash target/ferrite-rm08-reader.binX first")
    link = ReaderLink(radio, idle=idle, log=log)
    # The rest of an answer a previous session left (a host that went away mid-mdump) comes now: let it go by.
    link.quiet(min(0.5, idle))
    if READER_MARK not in link.command("help"):
        raise SystemExit("Ferrite answers, but not the reader image (no fdump in its help); flash the reader first")
    return link


def parse_mdump(text, addr, n):
    """`mdump`'s lines (ferrite_core::reader::mdump_line) as bytes: each line at the next address, its byte sum
    right, then `dump: end`, `n` bytes in all."""
    if text.startswith(b"mdump:"):
        raise DumpError(text.decode("ascii", "replace").strip())
    out, at = bytearray(), addr
    for line in text.split(b"\r\n"):
        m = re.fullmatch(rb"([0-9A-F]+):([0-9A-F]*)\*([0-9A-F]{2})", line.strip())
        if not m:
            continue
        if int(m.group(1), 16) != at:
            raise DumpError(f"line for {int(m.group(1), 16):#010x} where {at:#010x} was due")
        b = bytes.fromhex(m.group(2).decode())
        if sum(b) & 0xFF != int(m.group(3), 16):
            raise DumpError(f"line {at:#010x}: byte sum wrong")
        out += b
        at += len(b)
    if b"dump: end" not in text:
        raise DumpError("no 'dump: end'")
    if len(out) != n:
        raise DumpError(f"{len(out)} bytes, {n} asked for")
    return bytes(out)


def mdump(link, addr, n):
    gaps = link.gaps
    text = link.command(f"mdump {addr:#x} {n}")
    if link.gaps != gaps:
        raise DumpError(f"{link.gaps - gaps} report(s) missed")
    return parse_mdump(text, addr, n)


def fdump(link, addr, n, z=True, tries=4):
    """`fdumpz` (or `fdump`) of the SPI flash's `addr..addr+n` over the pipe (ferrite_core::reader's frames, no
    rate switch on USB): every frame's CRC-32, the end frame's CRC of the whole range and the result line all
    checked. A broken frame is NAKed after the radio has gone quiet, so it is sent again whole."""
    link.buf.clear()
    link.write(f"{'fdumpz' if z else 'fdump'} {addr:#x} {n:#x}\r".encode())
    while True:
        line = link.read_until(b"\r\n")
        if b" ready," in line:
            break
        if line.startswith((b"fdump:", b"?")):
            raise DumpError(line.decode("ascii", "replace").strip())
    for _ in range(10):  # the radio waits 3 s for the sync: one FDS1 at a time, so none is left over
        link.write(b"FDS1")
        try:
            link.read_until(b"FDOK", idle=0.3, total=0.3)
            break
        except Timeout:
            pass
    else:
        raise DumpError("no FDOK: the radio didn't take the sync")
    data, end, bad = bytearray(), None, 0
    while end is None:
        try:
            hdr = link.read_exact(FD_HDR, idle=2.5)
            if hdr[:2] != b"FD" or hdr[3] != 0:
                raise DumpError(f"not a frame header: {hdr.hex()}")
            kind, at, ln = hdr[2], *struct.unpack_from("<IH", hdr, 4)
            body = link.read_exact(ln, idle=1.0)
            crc = link.read_exact(4, idle=1.0)
            if zlib.crc32(hdr + body).to_bytes(4, "little") != crc:
                raise DumpError(f"frame {at:#08x}: CRC wrong")
        except (DumpError, Timeout) as e:
            bad += 1
            if bad > tries * 4:
                link.write(bytes([FD_CAN]))
                raise DumpError(f"fdump {addr:#08x}: too many broken frames ({e})")
            link.log(f"  {e}: asking again")
            link.quiet()
            link.write(bytes([FD_NAK]))
            continue
        if kind == ord("E"):
            end = struct.unpack("<IIII", body)
        elif at < addr + len(data):
            pass  # a frame sent again after its ACK was lost: ACKed again, kept once
        elif at != addr + len(data):
            link.write(bytes([FD_CAN]))
            raise DumpError(f"frame for {at:#08x} where {addr + len(data):#08x} was due")
        elif kind == ord("B"):
            data += body
        elif kind == ord("Z"):
            size = min(ZCHUNK, n - len(data))
            mode, rest = body[0], body[1:]
            chunk = (rest if mode == 0 else b"\xff" * size if mode == 1 else zlib.decompress(rest, -15) if mode == 4
                     else None)
            if chunk is None or len(chunk) != size:
                link.write(bytes([FD_CAN]))
                raise DumpError(f"frame {at:#08x}: mode {mode}, {len(chunk or b'')} bytes for {size}")
            data += chunk
        else:
            link.write(bytes([FD_CAN]))
            raise DumpError(f"frame type {kind:#04x}")
        link.write(bytes([FD_ACK]))
    result = link.read_until(b"\r\n> ", idle=3.0)
    start, length, crc, resends = end
    mine = zlib.crc32(data)
    if (start, length) != (addr, n) or len(data) != n or crc != mine:
        raise DumpError(f"end frame {start:#x}+{length:#x} crc {crc:08X}; got {len(data):#x} bytes, crc {mine:08X}")
    if f"fdump end crc32 {mine:08X}".encode() not in result:
        raise DumpError(f"result line doesn't match: {result.decode('ascii', 'replace').strip()}")
    return bytes(data)


def resume_from(part, step, fresh, log):
    """Where a dump picks up: the whole steps already in `part` (verified when written), the rest cut off."""
    if fresh and os.path.exists(part):
        os.remove(part)
    have = os.path.getsize(part) if os.path.exists(part) else 0
    keep = have - have % step
    if have:
        with open(part, "r+b") as f:
            f.truncate(keep)
        log(f"{part}: {keep:#x} bytes from an earlier run kept, going on from there (--fresh starts over)")
    return keep


def read_checked(read, what, passes, tries, log):
    """`read()` `passes` times in a row with the same bytes (up to `tries` rounds), else DumpError."""
    for t in range(tries):
        got = []
        for _ in range(passes):
            try:
                got.append(read())
            except DumpError as e:
                log(f"  {what}: {e}")
                got.append(None)
        if got[0] is not None and all(g == got[0] for g in got):
            return got[0]
        log(f"  {what}: the reads differ or failed, reading again ({t + 1}/{tries})")
    raise DumpError(f"{what}: no {passes} matching reads in {tries} tries")


def write_dump(part, out, info, kind=None, uid=None, chip=None):
    """The checked dump into OUT: a .fbin takes it as its spi.bin or mcu.bin (`kind`), keeping what it holds of the
    other; anything else is the raw dump with OUT.json beside it (the older two-file backup, still read)."""
    if is_fbin(out):
        with open(part, "rb") as f:
            data = f.read()
        write_fbin(out, **{kind: data}, uid=uid, chip=chip, info={kind: info})
        os.remove(part)
        return
    os.replace(part, out)
    with open(os.path.splitext(out)[0] + ".json", "w") as f:
        json.dump(info, f, indent=1)


# ---- the backup file (.fbin): Ferrite Console's, one file for the way back (BACKUP-16) ----

FBIN_FORMAT = "ferrite-backup"


def is_fbin(path):
    return path.lower().endswith(".fbin")


def uid_from_sys(line):
    """The radio's ID as About shows it (ferrite_link.uid_text), from `sys`'s "uid" (three words, lowest first)."""
    import ferrite_link
    m = re.search(rb"uid ([0-9A-F]{24})", line if isinstance(line, bytes) else line.encode())
    if not m:
        return None
    h = m.group(1).decode()
    return ferrite_link.uid_text(b"".join(int(h[8 * i:8 * i + 8], 16).to_bytes(4, "little") for i in range(3)))


def read_fbin(path):
    """An RM-08 backup (.fbin): (manifest, spi or None, mcu or None), each part checked against the manifest's
    SHA-256. SystemExit when it isn't one or doesn't check."""
    try:
        with zipfile.ZipFile(path) as z:
            names = z.namelist()
            m = json.loads(z.read("manifest.json"))
            spi = z.read("spi.bin") if "spi.bin" in names else None
            mcu = z.read("mcu.bin") if "mcu.bin" in names else None
    except (zipfile.BadZipFile, KeyError, ValueError, OSError) as e:
        raise SystemExit(f"{path}: not a Ferrite backup (.fbin): {e}")
    if m.get("format") != FBIN_FORMAT:
        raise SystemExit(f"{path}: not a Ferrite backup (.fbin)")
    for name, b in (("spi", spi), ("mcu", mcu)):
        want = (m.get(name) or {}).get("sha256")
        if b is not None and hashlib.sha256(b).hexdigest() != want:
            raise SystemExit(f"{path}: its {name}.bin doesn't match its manifest (a damaged file)")
    return m, spi, mcu


def write_fbin(path, spi=None, mcu=None, uid=None, chip=None, info=None):
    """Writes (or adds to) an RM-08 .fbin as Ferrite Console writes it: manifest.json (format ferrite-backup,
    version 1, radio rm08, the radio's ID, the SPI chip, each part's size and SHA-256), spi.bin, mcu.bin. A part not
    given is kept from the file when it holds one (dump-spi and dump-mcu each add theirs)."""
    m = {}
    if os.path.exists(path):
        m, old_spi, old_mcu = read_fbin(path)
        spi = old_spi if spi is None else spi
        mcu = old_mcu if mcu is None else mcu
    notes = dict(m.get("tool") or {})
    notes.update({k: v.get("what") for k, v in (info or {}).items() if v})
    m = {"format": FBIN_FORMAT, "version": 1, "radio": "rm08", "radio_id": uid or m.get("radio_id") or "",
         "saved": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "console": "rm08.py",
         "chip": chip or m.get("chip") or "",
         "spi": None if spi is None else {"file": "spi.bin", "bytes": len(spi),
                                          "sha256": hashlib.sha256(spi).hexdigest(), "crc32": f"{zlib.crc32(spi):08X}"},
         "mcu": None if mcu is None else {"file": "mcu.bin", "bytes": len(mcu), "sha256": hashlib.sha256(mcu).hexdigest()},
         "marker": None, "icons": None, "tool": notes}
    tmp = path + ".tmp"
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_STORED) as z:
        z.writestr("manifest.json", json.dumps(m, indent=1) + "\n")
        if spi is not None:
            z.writestr("spi.bin", spi)
        if mcu is not None:
            z.writestr("mcu.bin", mcu)
    os.replace(tmp, path)
    return m


def read_spi_backup(path):
    """The whole-chip SPI backup: a .fbin's spi.bin (and the radio's ID it names), or a raw dump-spi file."""
    if is_fbin(path):
        m, spi, _ = read_fbin(path)
        if spi is None:
            raise SystemExit(f"{path}: no SPI dump in it yet (dump-spi {path})")
        return spi, m.get("radio_id") or None
    with open(path, "rb") as f:
        return f.read(), None


def read_mcu_backup(path):
    """The MCU dump: a .fbin's mcu.bin, or a raw dump-mcu file."""
    if is_fbin(path):
        _, _, mcu = read_fbin(path)
        if mcu is None:
            raise SystemExit(f"{path}: no MCU dump in it yet (dump-mcu {path})")
        return mcu
    with open(path, "rb") as f:
        return f.read()


def dump_mcu(link, out, chunk=0x10000, passes=2, fresh=False, log=print, tries=3):
    """The MCU's whole flash (0x08000000 up, as big as `sys` says: 960 KB on the RM-08, where a read past it faults) with `mdump`, in `chunk`s, each read `passes`
    times and kept only when the reads agree; into OUT.part as it goes (a rerun goes on from there), OUT at the
    end with OUT.json beside it."""
    sysl = link.command("sys")
    m = re.search(rb"flash (\d+) KB", sysl)
    if not m or int(m.group(1)) == 0:
        raise DumpError(f"no flash size in `sys`: {sysl!r}")
    size = min(int(m.group(1)), 1024) * 1024
    part = out + (".mcu.part" if is_fbin(out) else ".part")
    done = resume_from(part, chunk, fresh, log)
    t0 = time.time()
    with open(part, "ab") as f:
        for a in range(MCU_BASE + done, MCU_BASE + size, chunk):
            n = min(chunk, MCU_BASE + size - a)
            try:
                b = read_checked(lambda: mdump(link, a, n), f"mdump {a:#010x}", passes, tries, log)
            except (DumpError, Timeout) as e:
                raise SystemExit(f"stopped at {a:#010x}: {e}. {part} holds {a - MCU_BASE:#x} checked bytes: the "
                                 f"same command again goes on from there")
            f.write(b)
            f.flush()
            os.fsync(f.fileno())
            log(f"  {a:#010x}-{a + n - 1:#010x} ok ({(a + n - MCU_BASE) * 100 // size}%, {time.time() - t0:.0f} s)")
    with open(part, "rb") as f:
        data = f.read()
    info = {"what": f"RM-08 MCU flash {MCU_BASE:#010x}-{MCU_BASE + size - 1:#010x}, read with the reader's mdump, "
                    f"each {chunk:#x} bytes {passes} times alike", "sys": sysl.decode("ascii", "replace").strip(),
            "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(), "crc32": f"{zlib.crc32(data):08X}",
            "missed_reports": link.gaps}
    write_dump(part, out, info, "mcu", uid=uid_from_sys(sysl))
    return data, info


def dump_spi(link, out, piece=0x100000, passes=1, fresh=False, z=True, log=print, tries=3, crc_wait=600):
    """The whole SPI flash (its size from `flash`'s JEDEC ID) with `fdumpz`, in `piece`s (each `passes` times,
    compared when more than one; every frame CRC-checked either way), into OUT.part as it goes (a rerun goes on from
    there); then the radio's own `flashcrc` over the whole chip must equal the file's CRC-32 before OUT is written."""
    fl = link.command("flash")
    m = re.search(rb"flash id ([0-9A-F]{6}) \(([^,]*), (\d+) KB\)", fl)
    if not m:
        raise DumpError(f"no flash ID: {fl!r}")
    size = int(m.group(3)) * 1024
    if size == 0:
        raise DumpError(f"flash ID {m.group(1).decode()}: size unknown (or over 16 MB): the reader won't dump it")
    piece = min(piece, size)
    part = out + (".spi.part" if is_fbin(out) else ".part")
    done = resume_from(part, piece, fresh, log)
    t0 = time.time()
    with open(part, "ab") as f:
        for a in range(done, size, piece):
            n = min(piece, size - a)
            try:
                b = read_checked(lambda: fdump(link, a, n, z), f"fdump {a:#08x}", passes, tries, log)
            except (DumpError, Timeout) as e:
                raise SystemExit(f"stopped at {a:#08x}: {e}. {part} holds {a:#x} checked bytes: the same command "
                                 f"again goes on from there")
            f.write(b)
            f.flush()
            os.fsync(f.fileno())
            log(f"  {a:#08x}-{a + n - 1:#08x} ok ({(a + n) * 100 // size}%, {time.time() - t0:.0f} s)")
    with open(part, "rb") as f:
        data = f.read()
    mine = zlib.crc32(data)
    log(f"  {len(data)} bytes, crc32 {mine:08X}; the radio's own flashcrc over the chip now")
    try:
        text = link.command("flashcrc")
        if b"flash crc32" not in text:
            text += link.read_until(b"\r\n", idle=crc_wait) if b"not run" not in text else b""
    except Timeout as e:
        raise SystemExit(f"flashcrc: no answer ({e}); {part} kept")
    m2 = re.search(rb"flash crc32 ([0-9A-F]{8}) over (\d+) KB", text)
    if not m2 or int(m2.group(2)) * 1024 != size:
        raise SystemExit(f"flashcrc: {text.decode('ascii', 'replace').strip()!r}; {part} kept")
    if int(m2.group(1), 16) != mine:
        raise SystemExit(f"flashcrc {m2.group(1).decode()} but the file's is {mine:08X}: {part} kept; read it again "
                         f"with --fresh --passes 2")
    info = {"what": f"RM-08 SPI flash 0x000000-{size - 1:#08x}, read with the reader's {'fdumpz' if z else 'fdump'} "
                    f"(frames CRC-32 checked, {passes} pass(es)), the whole checked against the radio's flashcrc",
            "flash": fl.decode("ascii", "replace").strip(), "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(), "crc32": f"{mine:08X}", "flashcrc": m2.group(1).decode(),
            "missed_reports": link.gaps}
    uid = uid_from_sys(link.command("sys")) if is_fbin(out) else None
    write_dump(part, out, info, "spi", uid=uid, chip=f"{m.group(2).decode()} {m.group(1).decode()}, {size >> 10} KB")
    return data, info


# ---- the commands ----

def stock_binx_from_zip(zpath):
    with zipfile.ZipFile(zpath) as z:
        name = next(n for n in z.namelist() if n.lower().endswith(".binx"))
        return z.read(name)


ICONS_END_MAX = 0x080F0000                # the end of the RM-08's flash (960 KB; the bootloader writes below it)


def stock_image(binx, mcu):
    """Stock as it was on the radio: Radtel's app (the .binX decoded) and, after it, what stock keeps in MCU flash
    past its own image (its menu icons at 0x08080000, not in the .binX), taken from a reader dump of the MCU
    (`dump-mcu`: 0x08000000 up). Only bytes from APP_BASE up: the bootloader (0x08000000-0x08003FFF) is never part of
    it. Returns (image from APP_BASE, notes)."""
    app = crypt(binx)
    while app.endswith(b"\xff"):
        app = app[:-1]
    if image_problems(app):
        raise SystemExit("the stock file isn't an RM-08 image: " + "; ".join(image_problems(app)))
    if len(mcu) < ICONS_END_MAX - 0x08000000:
        raise SystemExit(f"the MCU dump is {len(mcu)} bytes: it must reach {ICONS_END_MAX:#x}")
    def at(a, n):
        assert a >= APP_BASE, "never below the bootloader's end"
        return mcu[a - 0x08000000:a - 0x08000000 + n]
    # The dump must be of this stock (what the reader didn't overwrite): its tail matches the file's.
    tail = 0x20000
    if at(APP_BASE + len(app) - tail, tail) != app[-tail:]:
        raise SystemExit("the dump's stock app doesn't match this .binX (another version?)")
    end = ICONS_END_MAX
    while end > APP_BASE + len(app) and mcu[end - 1 - 0x08000000] == 0xFF:
        end -= 1
    extra = at(APP_BASE + len(app), end - APP_BASE - len(app))
    img = app + extra
    assert len(img) == end - APP_BASE and APP_BASE + len(img) <= ICONS_END_MAX
    return img, [f"stock app {APP_BASE:#010x}-{APP_BASE + len(app) - 1:#010x} ({len(app)} bytes, from the .binX)",
                 f"from the dump {APP_BASE + len(app):#010x}-{end - 1:#010x} ({len(extra)} bytes: the icons)",
                 f"bootloader 0x08000000-{APP_BASE - 1:#010x}: not in the file"]


def cmd_stock_image(args):
    if args.stock.lower().endswith(".zip"):
        binx = stock_binx_from_zip(args.stock)
    else:
        with open(args.stock, "rb") as f:
            binx = f.read()
    mcu = read_mcu_backup(args.mcu)
    img, notes = stock_image(binx, mcu)
    for n in notes:
        print(n)
    pad = 1024 + (-(len(img) + 1024)) % PACKET
    out = crypt(img + b"\xff" * pad)
    with open(args.out, "wb") as f:
        f.write(out)
    print(f"{args.out}: {len(out)} bytes ({len(out) // PACKET} packets), sha256 {hashlib.sha256(out).hexdigest()}")
    return 0


def open_transport(args):
    if args.fake == "reader":
        return FakeReader()
    if args.fake:
        return FakeRM08(args.fake)
    if args.path and args.path.startswith(("ws://", "wss://")):
        return WsTransport(args.path)
    return hid_transport(args.path)


def cmd_probe(args):
    if args.fake:
        devs = [{"path": "fake", "serial_number": "FAKE", "manufacturer_string": "USBHID ",
                 "product_string": "Custm HID"}]
    else:
        devs = list_devices()
    if not devs:
        print(f"no {VID:04X}:{PID:04X} device")
        return 1
    for d in devs:
        print(f"{VID:04X}:{PID:04X} at {d.get('path')!r}: manufacturer {d.get('manufacturer_string')!r}, product "
              f"{d.get('product_string')!r}, serial {d.get('serial_number')!r}, interface {d.get('interface_number')}")
    t = open_transport(args)
    try:
        desc = None if args.fake else report_descriptor(devs[0], t)
        if desc:
            ids = report_ids(desc)
            print(f"report descriptor, {len(desc)} bytes: {desc.hex()}")
            for rid, (i, o, fe) in sorted(ids.items()):
                print(f"  report {rid:#04x}: input {i // 8} bytes, output {o // 8}, feature {fe // 8}")
            if ids.get(0xF0, (0, 0, 0))[:2] != (63 * 8, 63 * 8):
                print("  report 0xF0 is not 63 bytes each way: not the layout stock V0.14 declares")
        elif not args.fake:
            print("report descriptor: not readable here (Linux sysfs or a newer hidapi gives it)")
        if args.no_handshake:
            return 0
        r = Radio(t, log=print)
        kind, f = identify(r)
        if kind == "ferrite":
            print(f"Ferrite image: {f.data.decode('ascii', 'replace')}")
        elif kind == "stock":
            v = expect_ack(r.request(CPS_VERSION), CPS_VERSION, "version").data
            s = cps_session(r)
            cps_close(r)
            print(f"stock app: version {v.decode('ascii', 'replace')!r}; session block {s.hex()}")
        else:
            print(f"no CPS answer ({kind}: {f!r}): the bootloader, most likely. Its own handshake ('BOOTLOADER') "
                  "is only sent by `flash`.")
    finally:
        t.close()
    return 0


def cmd_backup(args):
    t = open_transport(args)
    try:
        data, info = backup(Radio(t, log=print), progress=lambda a: print(f"  {a:#06x}", end="\r"))
    finally:
        t.close()
    print()
    with open(args.out, "wb") as f:
        f.write(data)
    side = os.path.splitext(args.out)[0] + ".json"
    with open(side, "w") as f:
        json.dump(info, f, indent=1)
    print(f"{args.out}: {len(data)} bytes, sha256 {info['sha256']}; {side}: which windows are RAM, not flash")
    return 0


def cmd_enter_bootloader(args):
    print("sends the CPS handshake, the version request (stock) or nothing more (Ferrite), then 'U': the app "
          "acknowledges and jumps to the bootloader (stock V0.14 0x08010F76; Ferrite through a reset, the same jump). "
          "The radio then waits for an update; switching it off and on returns to the app.")
    if not args.yes:
        print("nothing sent: add --yes")
        return 1
    t = open_transport(args)
    try:
        r = Radio(t, log=print)
        kind, f = identify(r)
        if kind == "stock":
            expect_ack(r.request(CPS_VERSION), CPS_VERSION, "version")
        elif kind != "ferrite":
            raise SystemExit(f"neither the stock app nor Ferrite answered the handshake ({kind}: {f!r}); stopped")
        # Ferrite: 'U' straight after the handshake (it answers the version request 0xE3)
        expect_ack(r.request(CPS_TO_BOOT), CPS_TO_BOOT, "enter bootloader (U)")
    finally:
        t.close()
    print("acknowledged: the radio is in its bootloader now")
    return 0


def plan_lines(path, data):
    n = len(packets(data))
    tail = data[-1024:]
    yield f"file {path}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}"
    yield f"tags at 0x3E0 and 0x7E0: {MODEL_TAG.decode()!r} (RM-08 / BT-C8000)"
    yield (f"reset vector {int.from_bytes(data[4:8], 'little'):#010x}, stack "
           f"{int.from_bytes(data[0:4], 'little'):#010x}; app area from {APP_BASE:#010x}")
    yield (f"to the radio's bootloader (2E3C:5745, it must be in the bootloader already): handshake 'BOOTLOADER', "
           f"count {n}, {n} data packets of {PACKET} bytes (the last zero-padded), finish 0x45")
    yield "the file goes as it is on disk (the bootloader decrypts it); the stock app is replaced"
    if tail != b"\xff" * len(tail):
        yield "note: the file doesn't end in 1 KB of 0xFF (stock's don't either; ours from `pack` do)"
    yield "recovery if it goes wrong: Radtel's flasher with the stock V0.14 .binX (the bootloader lives below 0x08004000, outside what it writes)"


def cmd_flash(args):
    with open(args.file, "rb") as f:
        data = f.read()
    bad = image_problems(data)
    if bad:
        for b in bad:
            print("refused:", b)
        return 2
    for line in plan_lines(args.file, data):
        print(line)
    if not args.yes:
        print("nothing sent: add --yes to flash")
        return 1
    t = open_transport(args)
    try:
        flash(Radio(t, log=print), data)
    finally:
        t.close()
    return 0


def cmd_pack(args):
    with open(args.image, "rb") as f:
        img = f.read()
    if img[:4] == b"\x7fELF":
        raise SystemExit("an ELF: make a flat binary first (llvm-objcopy -O binary)")
    bad = image_problems(img)
    if bad:
        for b in bad:
            print("refused:", b)
        return 2
    pad = 1024 + (-(len(img) + 1024)) % PACKET
    out = crypt(img + b"\xff" * pad)
    assert crypt(out) == img + b"\xff" * pad
    with open(args.out, "wb") as f:
        f.write(out)
    print(f"{args.out}: {len(out)} bytes ({len(out) // PACKET} packets), {pad} bytes of 0xFF padding")
    return 0


def cmd_console(args):
    t = open_transport(args)
    try:
        keys = args.keys or [ln.rstrip("\n") + ("" if args.lines else "\r") for ln in sys.stdin]
        if args.lines:
            console(Radio(t, log=print), keys)
        else:
            terminal(Radio(t, log=print), keys)
    finally:
        t.close()
    return 0


def cmd_link_hello(args):
    t = open_transport(args)
    try:
        link_hello(Radio(t, log=print))
    finally:
        t.close()
    return 0


def cmd_dump(args):
    t = open_transport(args)
    try:
        link = open_reader(Radio(t, log=print))
        t0 = time.time()
        if args.cmd == "dump-mcu":
            data, info = dump_mcu(link, args.out, chunk=args.chunk, passes=args.passes, fresh=args.fresh)
        else:
            data, info = dump_spi(link, args.out, piece=args.chunk, passes=args.passes, fresh=args.fresh,
                                  z=not args.raw)
    except DumpError as e:
        raise SystemExit(f"{args.cmd}: {e}")
    finally:
        t.close()
    where = "in it" if is_fbin(args.out) else f"{os.path.splitext(args.out)[0]}.json beside it"
    print(f"{args.out}: {len(data)} bytes, sha256 {info['sha256']}, crc32 {info['crc32']} "
          f"({time.time() - t0:.0f} s); {where}")
    return 0


# ---- Ferrite from an update file, and the way back (UPD-32 - UPD-35, BACKUP-16) ----

SPI_CAL = (0x00F000, 0x010000)
FERRITE_HEADER_MAGIC = b"FRRT"   # layout.rs LAYOUT_HEADER: magic "FRRT" (ferrite-store HEADER_MAGIC, little-endian)


def check_spi_backup(b):
    """Problems with a whole-chip SPI backup of an RM-08 (`dump-spi`): its size, calibration there, and not a chip
    Ferrite has already set up (that's no backup of stock, BACKUP-1.4)."""
    bad = []
    if len(b) not in (4 << 20, 8 << 20, 16 << 20):
        bad.append(f"{len(b)} bytes: a whole-chip backup (dump-spi) is 4, 8 or 16 MB")
    cal = b[SPI_CAL[0]:SPI_CAL[1]]
    if len(cal) < 0x1000 or cal.count(0xFF) == len(cal) or cal.count(0) == len(cal):
        bad.append("its calibration sector (0x00F000) is blank: not a backup of a working radio")
    if b[:4] == FERRITE_HEADER_MAGIC[::-1] or b[:4] == FERRITE_HEADER_MAGIC:
        bad.append("it holds Ferrite's layout header: a backup of Ferrite, not of stock (BACKUP-1.4)")
    return bad


def ffw_plan(args, size=None):
    """The update file checked whole and the RM-08's entries taken from it (tools/ffw.py)."""
    import ffw
    try:
        with open(args.file, "rb") as f:
            m, entries, signed = ffw.check(f, args.dev_unsigned)
        p = ffw.plan(m, entries, "rm08", args.language, size)
        parts = ffw.pick(p.parts, args.part)
    except ffw.Refused as e:
        raise SystemExit("refusing the update file:\n  " + "\n  ".join(e.problems))
    print(ffw.describe(m, signed, "rm08"))
    return p, parts


def write_parts_usb(p, parts, path=None, wait_s=90):
    """UPD-21: once Ferrite answers on USB, its SPI parts written over the link's raw writes, read back, the layout
    stamped. The stamp's restart switches the RM-08 off (a reset drops its power hold): switch it on again."""
    import ffw
    import ferrite_link as fl
    print("waiting for Ferrite on USB (switch the radio on if it is dark)...")
    end = time.time() + wait_s
    while True:
        try:
            link = fl.Link(usb_port(path))
            hello = link.hello(b"rm08.py")
            break
        except (SystemExit, Timeout, OSError, TimeoutError):
            if time.time() > end:
                raise SystemExit("no Ferrite on USB: once it runs, write the parts with install --parts-only")
            time.sleep(2)
    model = fl.hello_model(fl.text(hello[3:])[1])
    if model != 2:
        raise SystemExit(f"the radio on USB says model {model}, not the RM-08's 2: nothing written")
    try:
        ffw.write_parts(lambda ty, q: link.ask(ty, q), hello, parts, layout=p.layout)
    except ffw.Refused as e:
        raise SystemExit("SPI parts not written:\n  " + "\n  ".join(e.problems))
    print("the radio switches off after the stamp (a reset drops its power hold): switch it on; it starts with "
          "its parts")


def cmd_install(args):
    """Ferrite onto an RM-08 from a .ffw (UPD-34): the file checked, the RM-08's entries; with --backup, the whole-
    chip SPI backup checked (Ferrite formats its own regions at its first start); then its .binX through the
    bootloader (the radio in update mode: `enter-bootloader`, or Ferrite's / the reader's 'U'), and once Ferrite
    runs, its SPI parts."""
    size = None
    if not args.parts_only:
        if not args.backup:
            raise SystemExit("install needs --backup: the whole SPI flash read first with the reader (dump-spi), "
                             "kept with dump-mcu's file (UPD-34, BACKUP-1)")
        b, _ = read_spi_backup(args.backup)
        bad = check_spi_backup(b)
        if bad:
            raise SystemExit(f"{args.backup}: " + "; ".join(bad))
        size = len(b)
        print(f"backup {args.backup}: {len(b) >> 20} MB, sha256 {hashlib.sha256(b).hexdigest()[:16]}, calibration "
              f"crc32 {zlib.crc32(b[SPI_CAL[0]:SPI_CAL[1]]):08X}")
    p, parts = ffw_plan(args, size)
    if args.parts_only:
        if not args.yes:
            print("nothing sent: add --yes to write the parts")
            return 1
        write_parts_usb(p, parts, args.path)
        return 0
    bad = image_problems(p.mcu)
    if bad:
        raise SystemExit("its RM-08 image: " + "; ".join(bad))
    for line in plan_lines(p.mcu_file, p.mcu):
        print(line)
    print(f"then {len(parts)} SPI part(s) over Ferrite's link: " + ", ".join(f"{n[4:]} at 0x{a:06X}" for n, a, _ in parts))
    if not args.yes:
        print("nothing sent: add --yes (the radio in its bootloader)")
        return 1
    t = open_transport(args)
    try:
        flash(Radio(t, log=print), p.mcu)
    finally:
        t.close()
    print("the bootloader doesn't start the new image itself: switch the radio off and on")
    write_parts_usb(p, parts, args.path)
    return 0


def restorer_session(args):
    import ferrite_link as fl
    import restorer
    t = open_transport(args)
    radio = Radio(t, log=print)
    kind, _ = identify(radio)
    if kind != "ferrite":
        t.close()
        raise SystemExit(f"the restorer image isn't answering on USB ({kind}): flash ferrite-rm08-restorer.binX first")
    link = fl.Link(UsbPort(radio))
    r = restorer.Restorer(lambda ty, q: link.ask(ty, q, timeout=10))
    try:
        info = r.start()
    except restorer.RestoreError as e:
        t.close()
        raise SystemExit(f"STOCK_RESTORE START: {e} (is it the restorer, not Ferrite? Ferrite on the RM-08 refuses it)")
    print(f"restorer: chip {info['chip'] >> 10} KB, calibration crc32 {info['cal_crc']:08X}, radio ID {info['uid']}, "
          f"ranges " + ", ".join(f"0x{a:06X}-0x{b - 1:06X}" for a, b in info["ranges"]))
    return t, r, info


def cmd_restore(args):
    """BACKUP-16: the restorer running: the backup's SPI data back where Ferrite may have written, then FINISH (the
    restorer goes to the bootloader for the stock image with its icons: `flash rm08-stock-with-icons.binX`)."""
    import restorer
    b, backup_id = read_spi_backup(args.backup)
    bad = check_spi_backup(b)
    if bad:
        raise SystemExit(f"{args.backup}: " + "; ".join(bad))
    if not args.yes:
        print(f"would write {args.backup} back into the restorer's ranges (never calibration, the boot fonts or "
              "the update area), then FINISH: add --yes")
        return 1
    t, r, info = restorer_session(args)
    uid = args.uid
    if uid is None and backup_id:
        # The .fbin names the radio it is from (About's text): the radio's START ID must be it (BACKUP-7.4).
        import ferrite_link
        here = ferrite_link.uid_text(bytes.fromhex(info["uid"])) if len(info["uid"]) == 24 else None
        if here is None or here.replace(" ", "") != backup_id.replace(" ", ""):
            t.close()
            raise SystemExit(f"the radio's ID is {here}, the backup's {backup_id} (BACKUP-7.4): nothing written")
    try:
        written, same = r.restore(b, info, uid)
        print(f"{written} sectors written, {same} already right; FINISH: the radio goes to its bootloader")
        r.finish()
    except restorer.RestoreError as e:
        raise SystemExit(f"restore stopped: {e}")
    finally:
        t.close()
    print("now: rm08.py flash rm08-stock-with-icons.binX --yes (stock-image makes it from Radtel's file and the "
          "backup's MCU dump: stock-image STOCK.binX rm08.fbin OUT.binX)")
    return 0


def cmd_erase_ferrite(args):
    """BACKUP-2.2: the restorer running: Ferrite's own data erased (an earlier install's), then FINISH."""
    import restorer
    if not args.yes:
        print("would erase Ferrite's own data (settings, channels, logs; not calibration, the trims, the SSB patch or "
              "the parts) with the restorer, then FINISH: add --yes")
        return 1
    t, r, info = restorer_session(args)
    try:
        erased, same = r.erase_ferrite(info)
        print(f"{erased} sectors erased, {same} already blank; FINISH: the radio goes to its bootloader for Ferrite")
        r.finish()
    except restorer.RestoreError as e:
        raise SystemExit(f"erase stopped: {e}")
    finally:
        t.close()
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--fake", choices=("stock", "bootloader", "ferrite", "reader"), help="a simulated radio, no USB")
    ap.add_argument("--path", help="the hidapi path of the radio (when more than one is connected)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("probe", help="devices, report descriptor, which firmware answers")
    p.add_argument("--no-handshake", action="store_true", help="only list and read the descriptor")
    p.set_defaults(fn=cmd_probe)
    p = sub.add_parser("backup", help="stock app: SPI flash 0x0000-0xFFFF with 'R' (read only)")
    p.add_argument("out")
    p.set_defaults(fn=cmd_backup)
    p = sub.add_parser("enter-bootloader", help="stock app: 'U'")
    p.add_argument("--yes", action="store_true")
    p.set_defaults(fn=cmd_enter_bootloader)
    p = sub.add_parser("flash", help="a .binX through Radtel's bootloader")
    p.add_argument("file")
    p.add_argument("--yes", action="store_true")
    p.set_defaults(fn=cmd_flash)
    p = sub.add_parser("pack", help="flat image (0x08004000) -> .binX")
    p.add_argument("image")
    p.add_argument("out")
    p.set_defaults(fn=cmd_pack)
    p = sub.add_parser("console", help="Ferrite's terminal over USB (our image): keystrokes, as tools/term.py")
    p.add_argument("keys", nargs="*", help="keystroke strings ('\\r' Enter, '\\x1b' Esc); stdin's lines when none")
    p.add_argument("--lines", action="store_true", help="a line console (the reader's): each line + Enter, to '> '")
    p.set_defaults(fn=cmd_console)
    p = sub.add_parser("stock-image", help="stock as found: Radtel's .binX plus its icons from a dump-mcu file")
    p.add_argument("stock", help="Radtel's .binX, or the zip it came in")
    p.add_argument("mcu", help="the backup (.fbin) or a dump-mcu file (0x08000000 up, at least to 0x080F0000)")
    p.add_argument("out", help="the .binX to write (keep it beside the dump: it holds stock's code)")
    p.set_defaults(fn=cmd_stock_image)
    p = sub.add_parser("dump-mcu", help="the reader image: the MCU's whole flash (bootloader included), read twice")
    p.add_argument("out")
    p.add_argument("--passes", type=int, default=2, help="reads of each chunk that must agree (default 2)")
    p.add_argument("--chunk", type=lambda s: int(s, 0), default=0x10000, help="bytes per mdump (default 0x10000)")
    p.add_argument("--fresh", action="store_true", help="start over instead of going on from OUT.part")
    p.set_defaults(fn=cmd_dump)
    p = sub.add_parser("dump-spi", help="the reader image: the whole SPI flash, checked against the radio's flashcrc")
    p.add_argument("out")
    p.add_argument("--passes", type=int, default=1, help="reads of each piece that must agree (default 1: every "
                   "frame is CRC-checked and the whole file against flashcrc)")
    p.add_argument("--chunk", type=lambda s: int(s, 0), default=0x100000, help="bytes per fdumpz (default 0x100000)")
    p.add_argument("--fresh", action="store_true", help="start over instead of going on from OUT.part")
    p.add_argument("--raw", action="store_true", help="fdump (uncoded) instead of fdumpz")
    p.set_defaults(fn=cmd_dump)
    p = sub.add_parser("install", help="Ferrite from a .ffw: its RM-08 image, then its SPI parts (UPD-34)")
    p.add_argument("file")
    p.add_argument("--backup", help="the whole-chip SPI backup (dump-spi), checked first")
    p.add_argument("--language", help="the language pack to write (choose one; English is built in)")
    p.add_argument("--part", action="append", help="with --parts-only: only this part (its name, e.g. airlines.bin)")
    p.add_argument("--parts-only", action="store_true", help="only the SPI parts, Ferrite running")
    p.add_argument("--dev-unsigned", action="store_true", help="accept an unsigned file (a local build)")
    p.add_argument("--yes", action="store_true")
    p.set_defaults(fn=cmd_install)
    p = sub.add_parser("restore", help="the restorer image: an SPI backup put back, then FINISH (BACKUP-16)")
    p.add_argument("backup", help="the backup (.fbin), or a dump-spi file")
    p.add_argument("--uid", help="the radio ID the backup is from (START's, hex): refused when the radio's differs")
    p.add_argument("--yes", action="store_true")
    p.set_defaults(fn=cmd_restore)
    p = sub.add_parser("erase-ferrite", help="the restorer image: Ferrite's own data erased, then FINISH (BACKUP-2.2)")
    p.add_argument("--yes", action="store_true")
    p.set_defaults(fn=cmd_erase_ferrite)
    p = sub.add_parser("link-hello", help="Ferrite's link HELLO over USB: version, build, the radio's model")
    p.set_defaults(fn=cmd_link_hello)
    args = ap.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
