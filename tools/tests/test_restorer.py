"""The restorer's PC side (tools/restorer.py, BACKUP-7, BACKUP-2.2, BACKUP-16) against a fake restorer that serves
`STOCK_RESTORE` as ferrite_store::restore does (writes only inside WRITABLE, never calibration or the update area),
`busy` now and then; and `rm08.py install`'s checks, nothing sent.

    python3 -m unittest discover -s tools/tests"""
import io
import os
import struct
import sys
import tempfile
import unittest
import zlib
from contextlib import redirect_stdout

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import restorer as rs  # noqa: E402
import rm08  # noqa: E402

WRITABLE = [(0x000000, 0x00F000), (0x010000, 0x0E0000), (0x15D000, 0x300000)]
CHIP = 4 << 20
UID = bytes(range(12))


def stock_chip():
    b = bytearray(b"\xff" * CHIP)
    b[0x000000:0x001000] = b"\x11" * 0x1000      # stock's channels
    b[0x00F000:0x010000] = b"\xca" * 0x1000      # calibration
    b[0x090000:0x0A0000] = b"\x22" * 0x10000     # the boot picture
    b[0x0E0000:0x15D000] = b"\x33" * 0x7D000     # the bootloader's font
    b[0x200000:0x210000] = b"\x44" * 0x10000     # voice prompts
    return b


class FakeRestorer:
    def __init__(self, chip):
        self.chip, self.n, self.ops, self.finished = chip, 0, [], False

    def ok(self, a, n):
        return n > 0 and any(lo <= a and a + n <= hi for lo, hi in WRITABLE) and not (a < 0x10000 and a + n > 0xF000)

    def ask(self, ty, p):
        assert ty == rs.STOCK_RESTORE
        self.n += 1
        if self.n % 5 == 0:
            return rs.BUSY, b""
        op = p[0]
        if op == rs.START:
            a = struct.pack("<IIB", CHIP, zlib.crc32(self.chip[0xF000:0x10000]), len(WRITABLE))
            a += b"".join(struct.pack("<II", lo, hi) for lo, hi in WRITABLE) + UID
            return 0, a
        if op == rs.ERASE:
            a = struct.unpack("<I", p[1:5])[0]
            if a % 4096 or not self.ok(a, 4096):
                return 4, b""
            self.chip[a:a + 4096] = b"\xff" * 4096
            self.ops.append(("erase", a))
            return 0, b""
        if op == rs.PROGRAM:
            a, d = struct.unpack("<I", p[1:5])[0], p[5:]
            if not self.ok(a, len(d)) or a // 256 != (a + len(d) - 1) // 256 or len(d) > rs.CHUNK:
                return 4, b""
            self.chip[a:a + len(d)] = bytes(x & y for x, y in zip(self.chip[a:a + len(d)], d))
            return 0, b""
        if op == rs.CRC:
            a, n = struct.unpack("<II", p[1:9])
            return 0, struct.pack("<I", zlib.crc32(self.chip[a:a + n]))
        if op == rs.FINISH:
            self.finished = True
            return 0, b""
        return 3, b""


def ferrite_ran(chip):
    """What Ferrite's first boot and use leave: its regions written over stock's."""
    c = bytearray(chip)
    c[0x000000:0x003000] = b"FRRT" + b"\x55" * 0x2FFC
    c[0x090000:0x0A0000] = b"\x66" * 0x10000      # the text pack over the boot picture
    c[0x200000:0x201000] = b"\x77" * 0x1000       # SSTV over a prompt
    c[0x2C0000:0x2C1000] = b"\x88" * 0x1000       # the event log
    return c


class Restore(unittest.TestCase):
    def test_the_backup_goes_back_and_nothing_protected_is_touched(self):
        backup = stock_chip()
        radio = FakeRestorer(ferrite_ran(backup))
        r = rs.Restorer(radio.ask, say=lambda s: None)
        info = r.start()
        self.assertEqual((info["chip"], info["uid"]), (CHIP, UID.hex()))
        written, same = r.restore(bytes(backup), info, uid=UID.hex())
        self.assertEqual(bytes(radio.chip), bytes(backup))
        self.assertEqual(written, 3 + 16 + 1 + 1)
        self.assertGreater(same, 0)
        erased = {a for op, a in radio.ops if op == "erase"}
        self.assertFalse(any(0xF000 <= a < 0x10000 or 0xE0000 <= a < 0x15D000 or a >= 0x300000 for a in erased))
        r.finish()
        self.assertTrue(radio.finished)

    def test_another_radios_backup_writes_nothing(self):
        backup = stock_chip()
        radio = FakeRestorer(ferrite_ran(backup))
        r = rs.Restorer(radio.ask, say=lambda s: None)
        info = r.start()
        other = bytearray(backup)
        other[0xF000] ^= 1
        with self.assertRaises(rs.RestoreError):
            r.restore(bytes(other), info)
        with self.assertRaises(rs.RestoreError):
            r.restore(bytes(backup), info, uid="00" * 12)
        with self.assertRaises(rs.RestoreError):
            r.restore(bytes(backup[:2 << 20]), info)
        self.assertEqual(radio.ops, [])

    def test_ranges_the_radio_names_never_reach_calibration_or_the_boot_fonts(self):
        """Whatever ranges START names, the PC leaves calibration, the boot fonts and the update area out."""
        backup = stock_chip()
        radio = FakeRestorer(ferrite_ran(backup))
        r = rs.Restorer(radio.ask, say=lambda s: None)
        info = dict(r.start(), ranges=[(0, CHIP)])
        r.restore(bytes(backup), info)
        erased = {a for op, a in radio.ops if op == "erase"}
        self.assertFalse(any(0xF000 <= a < 0x10000 or 0xE0000 <= a < 0x15D000 or a >= 0x300000 for a in erased))

    def test_a_clean_install_erases_ferrites_own_data_only(self):
        chip = ferrite_ran(stock_chip())
        chip[0x003000:0x004000] = b"\x99" * 0x1000     # the trims: kept
        chip[0x008000:0x009000] = b"\x9a" * 0x1000     # the SSB patch: kept
        radio = FakeRestorer(chip)
        r = rs.Restorer(radio.ask, say=lambda s: None)
        erased, _ = r.erase_ferrite(r.start())
        c = radio.chip
        self.assertEqual(bytes(c[0:0x3000]), b"\xff" * 0x3000)
        self.assertEqual(bytes(c[0x2C0000:0x2C1000]), b"\xff" * 0x1000)
        self.assertEqual(bytes(c[0x3000:0x4000]), b"\x99" * 0x1000)
        self.assertEqual(bytes(c[0x8000:0x9000]), b"\x9a" * 0x1000)
        self.assertEqual(bytes(c[0x90000:0xA0000]), b"\x66" * 0x10000, "the text pack stays")
        self.assertEqual(bytes(c[0xF000:0x10000]), b"\xca" * 0x1000)
        self.assertEqual(erased, 3 + 1)


class Install(unittest.TestCase):
    def test_install_checks_the_backup_and_needs_yes(self):
        import test_ffw  # tools/test_ffw.py: the format 2 file of its tests
        with tempfile.TemporaryDirectory() as d:
            f = os.path.join(d, "all.ffw")
            with open(f, "wb") as out:
                out.write(test_ffw.make2(sign=False)[0])
            bk = os.path.join(d, "spi.bin")
            with open(bk, "wb") as out:
                out.write(stock_chip())
            buf = io.StringIO()
            with redirect_stdout(buf):
                self.assertEqual(rm08.main(["install", f, "--backup", bk, "--dev-unsigned"]), 1)
            self.assertIn("nothing sent", buf.getvalue())
            self.assertIn("text-en.bin at 0x090000", buf.getvalue())
            with open(bk, "wb") as out:
                out.write(ferrite_ran(stock_chip()))
            with self.assertRaises(SystemExit) as e:
                rm08.main(["install", f, "--backup", bk, "--dev-unsigned"])
            self.assertIn("Ferrite's layout header", str(e.exception))
            with self.assertRaises(SystemExit) as e:
                rm08.main(["install", f, "--dev-unsigned"])
            self.assertIn("needs --backup", str(e.exception))
            with open(bk, "wb") as out:
                out.write(stock_chip())
            with self.assertRaises(SystemExit) as e:
                rm08.main(["install", f, "--backup", bk])
            self.assertIn("unsigned", str(e.exception))


if __name__ == "__main__":
    unittest.main()
