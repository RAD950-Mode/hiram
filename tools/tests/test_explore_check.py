"""explore_check.py finds what it must: small Thumb programs assembled here, each with one thing rm08-explore must
never contain, and a clean one. Needs the arm-none-eabi binutils (skipped without them).

    python3 -m unittest discover -s tools/tests"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import explore_check as ec  # noqa: E402

HAVE = all(shutil.which(t) for t in ("arm-none-eabi-as", "arm-none-eabi-ld", ec.OBJDUMP, ec.OBJCOPY))

PROGRAMS = {
    "uart4_tx": """
        ldr r0, =0x40004C00
        movs r1, #0x41
        str r1, [r0, #4]
        bx lr""",
    "usart1_ten": """
        ldr r0, =0x40013800
        movw r1, #0x200C
        str r1, [r0, #12]
        bx lr""",
    "ctrl1_unknown": """
        ldr r0, =0x40004C00
        ldr r1, [r2]
        str r1, [r0, #12]
        bx lr""",
    "spi_wren": """
        ldr r0, =0x40003808
        movs r1, #6
    1:  ldr r2, [r0]
        lsls r2, r2, #30
        bpl 1b
        str r1, [r0, #4]
        bx lr""",
    "flash_unlock": """
        ldr r0, =0x40022000
        ldr r1, =0x45670123
        str r1, [r0, #4]
        bx lr""",
    "computed_flash": """
        ldr r0, =0x40021000
        add r0, r0, #0x1000
        movs r1, #1
        cmp r2, #0
        beq 2f
        movs r3, #3
    2:  str r1, [r0, #0x10]
        bx lr""",
    "clean": """
        ldr r0, =0x40011000
        movs r1, #1
        str r1, [r0, #0x10]
        ldr r2, =0x40004C00
        ldr r3, [r2, #4]
        bx lr""",
}


def build(name, body, d):
    src = os.path.join(d, name + ".s")
    with open(src, "w") as f:
        f.write(f".syntax unified\n.thumb\n.text\n.global {name}\n.thumb_func\n{name}:\n{body}\n.ltorg\n")
    obj, elf, img = (os.path.join(d, name + x) for x in (".o", ".elf", ".bin"))
    subprocess.run(["arm-none-eabi-as", "-mcpu=cortex-m4", "-o", obj, src], check=True)
    subprocess.run(["arm-none-eabi-ld", "-Ttext=0x08004000", "-e", name, "-o", elf, obj], check=True)
    subprocess.run([ec.OBJCOPY, "-O", "binary", elf, img], check=True)
    with open(img, "rb") as f:
        return elf, f.read()


@unittest.skipUnless(HAVE, "arm-none-eabi binutils not installed")
class Finds(unittest.TestCase):
    def run_one(self, name):
        with tempfile.TemporaryDirectory() as d:
            elf, img = build(name, PROGRAMS[name], d)
            msgs, seen = [], {}
            ec.check_words(img, elf, msgs)
            ec.scan(ec.parse(elf), img, msgs, seen)
            return msgs, seen

    def test_uart_transmit(self):
        msgs, _ = self.run_one("uart4_tx")
        self.assertTrue(any("transmit data register" in m for m in msgs), msgs)

    def test_transmitter_enable(self):
        msgs, _ = self.run_one("usart1_ten")
        self.assertTrue(any("turns the transmitter on" in m for m in msgs), msgs)

    def test_unknown_ctrl1_value(self):
        msgs, _ = self.run_one("ctrl1_unknown")
        self.assertTrue(any("can't be followed" in m for m in msgs), msgs)

    def test_spi_write_enable_through_a_loop(self):
        msgs, seen = self.run_one("spi_wren")
        self.assertTrue(any("write enable" in m for m in msgs), msgs)
        self.assertEqual(seen["spi2"], ["spi_wren"])

    def test_flash_controller(self):
        msgs, _ = self.run_one("flash_unlock")
        self.assertTrue(any("store to the flash controller" in m for m in msgs), msgs)
        self.assertTrue(any("0x45670123" in m for m in msgs), msgs)

    def test_flash_controller_computed_across_a_branch(self):
        msgs, _ = self.run_one("computed_flash")
        self.assertTrue(any("store to the flash controller 0x40022010" in m for m in msgs), msgs)

    def test_clean(self):
        msgs, _ = self.run_one("clean")
        self.assertEqual(msgs, [])


if __name__ == "__main__":
    unittest.main()
