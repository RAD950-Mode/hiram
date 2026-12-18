"""restorer_check.py's own checks on small Thumb programs assembled here: a write call behind the guard passes; one
the guard can be skipped on, a guard whose result isn't tested, and a guard table reaching calibration, the boot fonts
or the update area fail. Needs the arm-none-eabi binutils (skipped without them).

    python3 -m unittest discover -s tools/tests"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import explore_check as ec  # noqa: E402
import reader_check as rc  # noqa: E402
import restorer_check as kc  # noqa: E402

HAVE = all(shutil.which(t) for t in ("arm-none-eabi-as", "arm-none-eabi-ld", "arm-none-eabi-nm", ec.OBJDUMP, ec.OBJCOPY))

GOOD_TABLE = ".word 0x000000, 0x00F000, 0x010000, 0x0E0000, 0x15D000, 0x300000"

FUNCS = """
.thumb_func
.global "ferrite_radio::flash::writable"
.type "ferrite_radio::flash::writable", %function
"ferrite_radio::flash::writable":
        ldr r2, =tab
        movs r0, #1
        bx lr
.ltorg
.size "ferrite_radio::flash::writable", .-"ferrite_radio::flash::writable"
.thumb_func
.global "<x::nor::Chip>::start"
.type "<x::nor::Chip>::start", %function
"<x::nor::Chip>::start":
        bx lr
.size "<x::nor::Chip>::start", .-"<x::nor::Chip>::start"
.section .rodata
.global "ferrite_core::layout::WRITABLE"
.type "ferrite_core::layout::WRITABLE", %object
.size "ferrite_core::layout::WRITABLE", 24
"ferrite_core::layout::WRITABLE":
tab:
"""

PROGRAMS = {
    "guarded": """
        push {r4, lr}
        bl "ferrite_radio::flash::writable"
        cbz r0, 1f
        bl "<x::nor::Chip>::start"
    1:  pop {r4, pc}""",
    "skippable": """
        push {r4, lr}
        cmp r1, #0
        beq 2f
        bl "ferrite_radio::flash::writable"
        cbz r0, 1f
    2:  bl "<x::nor::Chip>::start"
    1:  pop {r4, pc}""",
    "untested": """
        push {r4, lr}
        bl "ferrite_radio::flash::writable"
        movs r1, #0
        bl "<x::nor::Chip>::start"
        pop {r4, pc}""",
}


def build(name, body, d, table=GOOD_TABLE):
    src = os.path.join(d, name + ".s")
    with open(src, "w") as f:
        f.write(f".syntax unified\n.thumb\n.text\n.global {name}\n.thumb_func\n{name}:\n{body}\n{FUNCS}{table}\n")
    obj, elf, img = (os.path.join(d, name + x) for x in (".o", ".elf", ".bin"))
    subprocess.run(["arm-none-eabi-as", "-mcpu=cortex-m4", "-o", obj, src], check=True)
    subprocess.run(["arm-none-eabi-ld", "-Ttext=0x08004000", "-e", name, "-o", elf, obj], check=True)
    subprocess.run([ec.OBJCOPY, "-O", "binary", elf, img], check=True)
    with open(img, "rb") as f:
        return elf, f.read()


@unittest.skipUnless(HAVE, "arm-none-eabi binutils not installed")
class TheGuard(unittest.TestCase):
    def run_one(self, name, table=GOOD_TABLE):
        with tempfile.TemporaryDirectory() as d:
            elf, img = build(name, PROGRAMS[name], d, table)
            syms = rc.symbols(elf)
            start = next(a for a, _, n in syms if kc.START.search(n))
            guard = next(a for a, _, n in syms if n == kc.GUARD)
            msgs, calls = [], 0
            funcs = ec.parse(elf)
            for fname, body in funcs:
                calls += kc.guarded(fname, body, start, guard, msgs)
            gbody = next(b for _, b in funcs if b and b[0][0] == guard)
            return msgs + kc.table_problems(elf, img, gbody, syms), calls

    def test_a_call_behind_the_guard(self):
        self.assertEqual(self.run_one("guarded"), ([], 1))

    def test_a_way_round_the_guard(self):
        msgs, _ = self.run_one("skippable")
        self.assertTrue(any("without the guard" in m for m in msgs), msgs)

    def test_the_guards_answer_ignored(self):
        msgs, _ = self.run_one("untested")
        self.assertTrue(any("isn't tested" in m for m in msgs), msgs)

    def test_a_table_reaching_what_is_never_written(self):
        for table, what in [(".word 0x000000, 0x010000, 0x010000, 0x0E0000, 0x15D000, 0x300000", "calibration"),
                            (".word 0x000000, 0x00F000, 0x010000, 0x0E1000, 0x15D000, 0x300000", "fonts"),
                            (".word 0x000000, 0x00F000, 0x010000, 0x0E0000, 0x15D000, 0x301000", "update area")]:
            msgs, _ = self.run_one("guarded", table)
            self.assertTrue(any(what in m for m in msgs), (what, msgs))


if __name__ == "__main__":
    unittest.main()
