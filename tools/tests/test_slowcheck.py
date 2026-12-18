#!/usr/bin/env python3
"""Host tests for tools/slowcheck.py: `python3 -m unittest discover -s tools/tests`.

Dec 10, 2026: `mkbtf.sh tx` failed with "SLOW TABLE 0x080401f4 48 B read by ufx25::gf::mul". gf::mul reads only
`gf::EXP` and `gf::LOG`, named fast statics; EXP starts with α^0..α^3, the bytes 1, 2, 4, 8, which slowcheck's
pointer scan of a fast table read as the word 0x08040201, an address inside .slow_rodata. These feed slowcheck a
made-up image (fake readelf, nm, objdump and addr2line on the PATH, and a raw file for the bytes) and check that EXP
is not a slow table while a real fast table holding a pointer into .slow_rodata still fails.
"""
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
SLOWCHECK = os.path.join(HERE, "slowcheck.py")

BASE = 0x08000000
# name, address, size: the file offset is the address less BASE.
SECTIONS = [
    (".vector_table", 0x08000000, 0x40),
    (".text", 0x08000100, 0x100),
    (".fast_ui", 0x08000200, 0x10),
    (".rodata", 0x08001000, 0x400),
    (".data", 0x08001400, 0x10),
    (".slow_text", 0x08002000, 0x100),
    (".slow_rodata", 0x08040000, 0x400),
]
EXP = 0x08001000  # 512 B, as ufx25::gf::EXP
PTRS = 0x08001200  # a real table: its first word points into .slow_rodata
POLLS = ["radio", "dsp", "input"]
NAMES = {"radio": "5radio", "dsp": "3dsp", "input": "5input"}


def poll_name(t):
    return f"_RNvMs_TaskStorage_7ferrite5tasks{NAMES[t]}11___task_task_4poll"


def image(table):
    """The fake tools' outputs and the raw image; the Radio task's poll loads `table`."""
    data = bytearray(0x08040400 - BASE)
    exp, x = [], 1
    for _ in range(512):
        exp.append(x)
        x <<= 1
        if x & 0x100:
            x ^= 0x11D
    data[EXP - BASE:EXP - BASE + 512] = bytes(exp)
    struct.pack_into("<I", data, PTRS - BASE, 0x08040100)
    data[0x08040000 - BASE:0x08040400 - BASE] = bytes(range(0, 256)) * 4  # not text: starts with 0
    struct.pack_into("<I", data, 8 * 4, 0)  # no handlers in the vector table: the polls are the roots

    readelf = "".join(f"  [{i}] {n:<17} PROGBITS        {a:08x} {a - BASE:06x} {s:06x} 00  AX  0   0  4\n"
                      for i, (n, a, s) in enumerate(SECTIONS, 1))
    dis = ["", "Disassembly of section .text:", ""]
    syms = []
    for i, t in enumerate(POLLS):
        a = 0x08000100 + i * 0x20
        syms.append((a, 0x20, "T", poll_name(t)))
        dis.append(f"{a:08x} <{poll_name(t)}>:")
        if t == "radio":
            dis.append(f" {a:x}:\tldr\tr2, [pc, #4]\t@ ({a + 8:x} <{poll_name(t)}+0x8>)")
            dis.append(f" {a + 2:x}:\tldrb\tr0, [r2, r0]")
            dis.append(f" {a + 4:x}:\tbx\tlr")
            dis.append(f" {a + 8:x}:\t.word\t0x{table:08x}")
        else:
            dis.append(f" {a:x}:\tbx\tlr")
        dis.append("")
    syms += [(EXP, 512, "r", "ufx25::gf::EXP"), (PTRS, 8, "r", "app::PTRS")]
    nm = "".join(f"{a:08x} {k} {n}\n" for a, _, k, n in syms)
    nm_s = "".join(f"{a:08x} {s:08x} {k} {n}\n" for a, s, k, n in syms)
    return {"readelf": readelf, "objdump": "\n".join(dis) + "\n", "nm": nm, "nm-S": nm_s}, bytes(data)


def run(table):
    """slowcheck on the made-up image: (exit code, output)."""
    out, data = image(table)
    with tempfile.TemporaryDirectory() as d:
        for k, text in out.items():
            with open(os.path.join(d, f"{k}.txt"), "w") as f:
                f.write(text)
        scripts = {
            "readelf": f"cat '{d}/readelf.txt'",
            "objdump": f"cat '{d}/objdump.txt'",
            "nm": f"case \"$*\" in *-S*) cat '{d}/nm-S.txt';; *) cat '{d}/nm.txt';; esac",
            "addr2line": "for a in \"$@\"; do case $a in 0x*) echo $a; echo '??'; echo '??:0';; esac; done",
        }
        for tool, body in scripts.items():
            exe = os.path.join(d, f"arm-none-eabi-{tool}")
            with open(exe, "w") as f:
                f.write(f"#!/bin/sh\n{body}\n")
            os.chmod(exe, 0o755)
        elf = os.path.join(d, "fake.elf")
        with open(elf, "wb") as f:
            f.write(data)
        env = dict(os.environ, PATH=d + os.pathsep + os.environ["PATH"])
        r = subprocess.run([sys.executable, SLOWCHECK, elf], capture_output=True, text=True, env=env)
        return r.returncode, r.stdout + r.stderr


class SlowCheck(unittest.TestCase):
    def test_gf_exp_is_numbers(self):
        code, out = run(EXP)
        self.assertNotIn("SLOW TABLE", out)
        self.assertEqual(code, 0, out)

    def test_real_pointer_table_fails(self):
        code, out = run(PTRS)
        self.assertIn("(table 0x08001200", out)
        self.assertEqual(code, 1, out)


if __name__ == "__main__":
    unittest.main()
