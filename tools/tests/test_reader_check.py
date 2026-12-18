"""reader_check.py follows the HAL's UART table: small Thumb programs assembled here, each with one way a port's base
read from the table could be written through, and the reads-only shape `hal::clock`'s PLL switch has. Needs the
arm-none-eabi binutils (skipped without them).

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

HAVE = all(shutil.which(t) for t in ("arm-none-eabi-as", "arm-none-eabi-ld", "arm-none-eabi-nm", ec.OBJDUMP, ec.OBJCOPY))

TABLE = """
.ltorg
.section .rodata
.global "crate::hal::uart::HW"
.type "crate::hal::uart::HW", %object
.size "crate::hal::uart::HW", 12
"crate::hal::uart::HW":
tbl:
  .word 0x40013800, 0x40004800, 0x40004C00
"""

PROGRAMS = {
    # hal::clock's shape: the table in a register, a port picked by a loop index, its status read.
    "reads": """
        ldr r9, =tbl
        movs r3, #0
    1:  add r0, r9, r3
        ldr r1, [r0, #0]
        ldr r2, [r1, #0]
        ldr r2, [r1, #4]
        adds r3, #4
        cmp r3, #12
        bne 1b
        bx lr""",
    "store_through_base": """
        ldr r0, =tbl
        ldr r1, [r0, #8]
        movs r2, #0x41
        str r2, [r1, #4]
        bx lr""",
    "store_after_a_branch": """
        ldr r0, =tbl
        ldr r1, [r0, #8]
        cmp r2, #0
        beq 2f
        movs r3, #1
    2:  adds r1, #12
        str r3, [r1]
        bx lr""",
    "base_to_a_call": """
        push {r4, lr}
        ldr r0, =tbl
        ldr r0, [r0, #8]
        bl 3f
        pop {r4, pc}
    3:  bx lr""",
    "base_spilled": """
        ldr r0, =tbl
        ldr r1, [r0, #8]
        str r1, [sp, #4]
        bx lr""",
}


def build(name, body, d):
    src = os.path.join(d, name + ".s")
    with open(src, "w") as f:
        f.write(f".syntax unified\n.thumb\n.text\n.global {name}\n.thumb_func\n{name}:\n{body}\n{TABLE}")
    obj, elf, img = (os.path.join(d, name + x) for x in (".o", ".elf", ".bin"))
    subprocess.run(["arm-none-eabi-as", "-mcpu=cortex-m4", "-o", obj, src], check=True)
    subprocess.run(["arm-none-eabi-ld", "-Ttext=0x08004000", "-e", name, "-o", elf, obj], check=True)
    subprocess.run([ec.OBJCOPY, "-O", "binary", elf, img], check=True)
    with open(img, "rb") as f:
        return elf, f.read()


@unittest.skipUnless(HAVE, "arm-none-eabi binutils not installed")
class FollowsTheTable(unittest.TestCase):
    def run_one(self, name):
        with tempfile.TemporaryDirectory() as d:
            elf, img = build(name, PROGRAMS[name], d)
            tables = [(a, a + s) for a, s, n in rc.symbols(elf) if n.endswith(rc.UART_TABLE)]
            self.assertEqual(len(tables), 1)
            msgs = []
            for fname, body in ec.parse(elf):
                if fname == name:
                    rc.taint(fname, body, img, tables[0], msgs)
            return msgs

    def test_reads_only(self):
        self.assertEqual(self.run_one("reads"), [])

    def test_store_through_a_port(self):
        msgs = self.run_one("store_through_base")
        self.assertTrue(any("a store through" in m for m in msgs), msgs)

    def test_store_after_a_branch(self):
        msgs = self.run_one("store_after_a_branch")
        self.assertTrue(any("a store through" in m for m in msgs), msgs)

    def test_passed_to_a_call(self):
        msgs = self.run_one("base_to_a_call")
        self.assertTrue(any("passed to a call" in m for m in msgs), msgs)

    def test_spilled(self):
        msgs = self.run_one("base_spilled")
        self.assertTrue(any("stored to memory" in m for m in msgs), msgs)


if __name__ == "__main__":
    unittest.main()
