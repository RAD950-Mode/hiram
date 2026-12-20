"""ferrite_link's Hybrid mode helpers (LINK-83): TNC2 text to an AX.25 frame and back, and FRAME events joined.

    python3 -m unittest discover -s tools/tests"""
import os
import struct
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import ferrite_link as fl  # noqa: E402


class Ax25(unittest.TestCase):
    def test_round_trip(self):
        for t in ("N0CALL>APRS:>hello", "VE7ABC-9>APFRT1,WIDE1-1,WIDE2-2:!4916.00N/12307.00W-", "A>B,C*,D:x"):
            self.assertEqual(fl.ax25_text(fl.ax25_frame(t)), t)

    def test_layout(self):
        f = fl.ax25_frame("N0CALL-1>APRS,WIDE1-1:x")
        self.assertEqual(len(f), 3 * 7 + 2 + 1)
        self.assertEqual(f[:6], bytes(ord(c) << 1 for c in "APRS  "))
        self.assertEqual(f[6], 0xE0, "destination: command bit, SSID 0")
        self.assertEqual(f[13], 0x62, "source: SSID 1, not the last")
        self.assertEqual(f[20] & 1, 1, "the last address ends the field")
        self.assertEqual(f[21:23], b"\x03\xf0", "UI, no layer 3")

    def test_hex_passes_through(self):
        self.assertEqual(fl.ax25_frame("0102ff"), b"\x01\x02\xff")


class Join(unittest.TestCase):
    def ev(self, total, off, b):
        return struct.pack("<HH", total, off) + b

    def test_parts_and_a_cut(self):
        j = fl.FrameJoin()
        self.assertIsNone(j.add(self.ev(300, 0, b"a" * 235)))
        self.assertEqual(j.add(self.ev(300, 235, b"b" * 65)), b"a" * 235 + b"b" * 65)
        self.assertIsNone(j.add(self.ev(300, 0, b"a" * 235)))
        self.assertEqual(j.add(self.ev(20, 0, b"c" * 20)), b"c" * 20, "offset 0 drops the half-joined frame")
        self.assertIsNone(j.add(self.ev(300, 235, b"b" * 65)), "a part with nothing before it")


if __name__ == "__main__":
    unittest.main()
