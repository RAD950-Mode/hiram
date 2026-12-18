#!/usr/bin/env python3
"""The RM-08's .binX update files (Radtel's HID flasher sends them as they are; the bootloader decodes them).
Flat app image <-> .binX; the app loads at 0x08004000.

    binx.py decode IN.binX OUT.bin       the flat image (also: binx.py IN.binX OUT.bin)
    binx.py encode IN.bin OUT.binX       the bare transform (it is its own inverse)
    binx.py pack IN.bin OUT.binX         our own image: checked, padded with >= 1 KB of 0xFF, encoded, round-tripped
    binx.py check-stock IN.binX REF.bin  a stock file decodes to REF byte for byte, and REF encodes back to it

Layout (found by comparison with the RT-950 Pro V0.27 image, same Radtel SDK; ~/Code/rm08/FINDINGS.md):
  0x000-0x7FF   plain (vectors; model tag "C8000       " at 0x3E0 and 0x7E0)
  0x800-        repeating 0xA8-byte stride, phase measured from file offset 0x818:
                  +0x00-0x37  XOR "KDHT"[i % 4]
                  +0x38-0x6F  XOR "RBGI"[i % 4]
                  +0x70-0xA7  plain
                bytes equal to 0x00, 0xFF, the key byte or its complement are left as is
                (same rule as the RT-950 .BTF), so the operation is its own inverse.

In the flasher's 56-byte USB packets (packet p = bytes p*56 .. p*56+55): from packet 37 on, p % 3 == 1 ->
"KDHT", p % 3 == 2 -> "RBGI", p % 3 == 0 -> plain.

Tail: in V0.14 the last 10 packets (560 bytes) are plain: the only choice for which the compressed .data init
decompresses using exactly every byte. Why 10 isn't known (it needs the bootloader). `pack` ends our images with at
least 1 KB of 0xFF, which the XOR never changes, so the rule doesn't matter for them; it also pads to whole 56-byte
packets, as stock's files are.

Nothing here talks to a radio.
"""
import struct
import sys

APP_BASE = 0x08004000
ENC_START, PHASE, STRIDE, SEG = 0x800, 0x818, 0xA8, 0x38
KEYS = (b"KDHT", b"RBGI", None)
PLAIN_TAIL = 10 * 56
PACKET = 56
PAD_MIN = 1024
TAG = b"C8000       "
TAG_OFFS = (0x3E0, 0x7E0)
RAM = (0x20000000, 0x20018000)  # 96 KB
FLASH_END = 0x080F0000  # 960 KB: the bootloader writes nothing past it; reads past it fault
# The bootloader's staged-update header (0x080007EC): its magic at 0x08080000 must never come from our image
STAGED_AT, STAGED_MAGIC = 0x08080000, b"\x5a\xa5"


def crypt(buf, start=ENC_START, phase=PHASE, plain_tail=PLAIN_TAIL):
    out = bytearray(buf)
    for i in range(start, max(start, len(out) - plain_tail)):
        key = KEYS[((i - phase) % STRIDE) // SEG]
        if key is None:
            continue
        k, p = key[i % 4], out[i]
        if p not in (0x00, 0xFF, k, k ^ 0xFF):
            out[i] = p ^ k
    return bytes(out)


def check_image(raw):
    """Problems with a flat app image for the RM-08 (empty list: fine)."""
    bad = []
    if len(raw) < 0x800 + 16:
        return [f"too short: {len(raw)} bytes"]
    for off in TAG_OFFS:
        if raw[off:off + len(TAG)] != TAG:
            bad.append(f"model tag at {off:#x} is {raw[off:off + 16]!r}, not {TAG!r}")
    sp, reset = struct.unpack_from("<II", raw, 0)
    if not RAM[0] < sp <= RAM[1]:
        bad.append(f"initial stack {sp:#010x} is not in RAM")
    if not (reset & 1 and APP_BASE + 0x100 <= reset < APP_BASE + len(raw)):
        bad.append(f"reset vector {reset:#010x} is not Thumb code inside the image")
    if APP_BASE + len(raw) > FLASH_END:
        bad.append("runs past the end of the MCU's flash")
    o = STAGED_AT - APP_BASE
    if raw[o:o + 2] == STAGED_MAGIC:
        bad.append(f"0xA55A at {STAGED_AT:#x}: the bootloader's staged-update magic (it would try to install from there)")
    return bad


def pad(raw):
    """At least PAD_MIN bytes of 0xFF, then up to a whole 56-byte packet."""
    n = len(raw) + PAD_MIN
    n += (-n) % PACKET
    return raw + b"\xff" * (n - len(raw))


def pack(raw):
    bad = check_image(raw)
    if bad:
        raise ValueError("; ".join(bad))
    padded = pad(raw)
    enc = crypt(padded)
    if crypt(enc) != padded:
        raise ValueError("round trip failed")
    if enc[:0x800] != padded[:0x800]:
        raise ValueError("the plain header changed")
    return enc


def main(argv):
    if len(argv) == 3 and argv[1] not in ("decode", "encode", "pack", "check-stock"):
        argv = [argv[0], "decode", argv[1], argv[2]]
    if len(argv) != 4:
        sys.exit(__doc__.split("\n\n")[1])
    cmd, a, b = argv[1:]
    data = open(a, "rb").read()
    if cmd in ("decode", "encode"):
        open(b, "wb").write(crypt(data))
        print(f"{len(data)} bytes -> {b} (load at {APP_BASE:#010x})")
    elif cmd == "pack":
        try:
            enc = pack(data)
        except ValueError as e:
            sys.exit(f"binx.py pack: {a}: {e}")
        open(b, "wb").write(enc)
        print(f"{len(data)} bytes + {len(enc) - len(data)} of 0xFF -> {b}: {len(enc)} bytes, "
              f"{len(enc) // PACKET} packets, tags ok, round trip ok")
    else:
        ref = open(b, "rb").read()
        dec = crypt(data)
        if dec != ref:
            diff = next(i for i in range(min(len(dec), len(ref))) if dec[i] != ref[i]) if len(dec) == len(ref) else -1
            sys.exit(f"{a} does not decode to {b} (first difference at {diff:#x}, sizes {len(dec)} / {len(ref)})")
        if crypt(ref) != data:
            sys.exit(f"{b} does not encode back to {a}")
        print(f"{a} decodes to {b} byte for byte ({len(data)} bytes), and back")


if __name__ == "__main__":
    main(sys.argv)
