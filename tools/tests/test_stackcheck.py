#!/usr/bin/env python3
"""SAFE-8.1, SBAR-23: host tests for tools/stackcheck.py: `python3 -m unittest discover -s tools/tests`.

tx-bench restarted every 0.7 s at power-on (Dec 10, 2026): `store::make` built the 18 KB store on a 30 KB frame
before moving it to its static, and the UI task's path through it (37.7 KB) was over the stack's room (29 KB), yet
stackcheck said ok. These feed it a made-up disassembly (fake objdump and nm on the PATH) and check that a task's
deepest path over the room, or a big `store::make` frame, fails the check.
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
STACKCHECK = os.path.join(HERE, "stackcheck.py")
POLL = "11___task_task26___task_task_inner_function0E4poll"
# The stack: 0x20010000 to 0x20018000, 32768 B of room.
NM = "20010000 B _stack_end\n20018000 A _stack_start\n"


def listing(ui_frame, make_frame):
    """A disassembly with the four tasks' polls; the UI task's calls `store::make`."""
    fns = [
        ("08000000", f"_RNvXs_NtCsAAAAAAAAAAA_7ferrite5tasks2ui{POLL}", ui_frame, "08000100"),
        ("08000100", "_RNvNtCsAAAAAAAAAAA_7ferrite5store4make", make_frame, None),
        ("08000200", f"_RNvXs_NtCsAAAAAAAAAAA_7ferrite5tasks3dsp{POLL}", 64, None),
        ("08000300", f"_RNvXs_NtCsAAAAAAAAAAA_7ferrite5tasks5radio{POLL}", 64, None),
        ("08000400", f"_RNvXs_NtCsAAAAAAAAAAA_7ferrite5tasks5input{POLL}", 64, None),
    ]
    out = ["", "ferrite:     file format elf32-littlearm", "", "Disassembly of section .text:", ""]
    for addr, name, frame, call in fns:
        a = int(addr, 16)
        out.append(f"{addr} <{name}>:")
        out.append(f" {a:x}:\tpush\t{{r4, r5, r6, r7, lr}}")  # 20 B
        out.append(f" {a + 2:x}:\tsub.w\tsp, sp, #{frame - 20}\t@ 0x{frame - 20:x}")
        if call:
            out.append(f" {a + 6:x}:\tbl\t{int(call, 16):x} <_RNvNtCsAAAAAAAAAAA_7ferrite5store4make>")
        out.append(f" {a + 10:x}:\tpop\t{{r4, r5, r6, r7, pc}}")
        out.append("")
    return "\n".join(out) + "\n"


def run(ui_frame, make_frame):
    """stackcheck on the made-up image: (exit code, output)."""
    with tempfile.TemporaryDirectory() as d:
        for tool, text in (("objdump", listing(ui_frame, make_frame)), ("nm", NM)):
            with open(os.path.join(d, f"{tool}.txt"), "w") as f:
                f.write(text)
            exe = os.path.join(d, f"arm-none-eabi-{tool}")
            with open(exe, "w") as f:
                f.write(f"#!/bin/sh\ncat '{d}/{tool}.txt'\n")
            os.chmod(exe, 0o755)
        env = dict(os.environ, PATH=d + os.pathsep + os.environ["PATH"])
        r = subprocess.run([sys.executable, STACKCHECK, "fake.elf"], capture_output=True, text=True, env=env)
        return r.returncode, r.stdout + r.stderr


class StackCheck(unittest.TestCase):
    def test_fits(self):
        code, out = run(6864, 1656)
        self.assertEqual(code, 0, out)
        self.assertIn("stack room 32768 B", out)
        self.assertIn("stackcheck: ok", out)

    def test_ui_path_over_the_room_fails(self):
        """SAFE-8.1: the UI task's deepest path (its frame plus `store::make`'s) over the room fails, on its own."""
        code, out = run(31000, 2048)
        self.assertEqual(code, 1, out)
        self.assertIn("the ui task's deepest path is 33048 B, over the stack's room of 32768 B", out)
        self.assertNotIn("store::make's frame", out)

    def test_tx_bench_restart_fails(self):
        """SBAR-23: Dec 10, 2026's tx-bench: a 29,896 B `store::make` frame under a 6,864 B UI task frame."""
        code, out = run(6864, 29896)
        self.assertEqual(code, 1, out)
        self.assertIn("the ui task's deepest path is 36760 B, over the stack's room of 32768 B", out)
        self.assertIn("store::make's frame is 29896 B", out)

    def test_big_make_frame_fails(self):
        """SBAR-23: the store built on the stack again fails even while the path still fits."""
        code, out = run(1024, 12000)
        self.assertEqual(code, 1, out)
        self.assertIn("store::make's frame is 12000 B", out)
        self.assertNotIn("over the stack's room", out)


if __name__ == "__main__":
    unittest.main()
