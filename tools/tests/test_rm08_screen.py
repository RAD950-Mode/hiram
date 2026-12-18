"""tools/rm08_screen.py: the screen mirror's stream decoded as the firmware codes it (drivers/at32-usbd/src/screen.rs),
and the viewer's conversation against a scripted radio. No USB.

    python3 -m unittest discover -s tools/tests"""
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import rm08  # noqa: E402
import rm08_screen as rs  # noqa: E402

# screen.rs's shared_vector: sync; window (1,2)-(3,3); 5 red; 1 green; 1 red (wraps to the window's top)
VECTOR = bytes([0xC2, ord("S"), ord("Y"), ord("N"), 0xC1, 1, 0, 2, 0, 3, 0, 3, 0, 0xC0, 0x00, 0xF8, 0x43, 0xC0, 0xE0, 0x07, 0x1D])
R, G = 0xF800, 0x07E0


class Stream(unittest.TestCase):
    def test_shared_vector(self):
        d = rs.Decoder(4, 4)
        d.feed(VECTOR)
        self.assertEqual(d.px[2 * 4 + 1:2 * 4 + 4], [R, R, R])
        self.assertEqual(d.px[3 * 4 + 1:3 * 4 + 4], [R, R, G])
        self.assertEqual(d.at, (2, 2), "the 7th pixel wrapped to the window's top")
        self.assertEqual(d.take_dirty(), (1, 2, 3, 3))
        self.assertIsNone(d.take_dirty())

    def test_joined_late_waits_for_sync(self):
        d = rs.Decoder(4, 4)
        d.feed(VECTOR[6:])  # inside the WINDOW op: nothing drawn
        self.assertEqual(d.syncs, 0)
        self.assertEqual(set(d.px), {0})
        d.feed(VECTOR)
        self.assertEqual(d.px[3 * 4 + 3], G)

    def test_long_run_and_cache(self):
        d = rs.Decoder(320, 240)
        # whole screen: window, colour, long runs of 16384 and the rest
        ops = bytearray(rs.SYNC) + bytes([0xC1, 0, 0, 0, 0, 63, 1, 239, 0, 0xC0, 0x41, 0x08])
        left = 320 * 240 - 1
        while left:
            n = min(left, 16384)
            ops += bytes([0x80 | (n - 1) >> 8, (n - 1) & 0xFF])
            left -= n
        d.feed(ops)
        self.assertEqual(set(d.px), {0x0841})
        # a cached colour comes back as one byte
        d.feed(bytes([0xC1, 0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0x00, 0xF8, rs.chash(0x0841), rs.chash(R)]))
        self.assertEqual(d.px[0], R)

    def test_png(self):
        d = rs.Decoder(4, 4)
        d.feed(VECTOR)
        with tempfile.TemporaryDirectory() as t:
            p = os.path.join(t, "s.png")
            rs.png(d, p)
            self.assertEqual(open(p, "rb").read(8), b"\x89PNG\r\n\x1a\n")


class Script:
    """A transport: answers the handshake as Ferrite, then hands out the reports given."""

    def __init__(self, reports):
        self.reports = list(reports)
        self.sent = []

    def write(self, r):
        f = rm08.decode(r)
        self.sent.append((f.cmd, f.arg))
        if f.cmd == rm08.HANDSHAKE:
            self.reports.insert(0, rm08.encode(rm08.HANDSHAKE, rm08.ACK, rm08.FERRITE_HELLO, 0))

    def read(self, timeout_ms):
        if not self.reports:
            raise rm08.Timeout()
        return self.reports.pop(0)

    def close(self):
        pass


class Conversation(unittest.TestCase):
    def test_start_draw_and_a_lost_report(self):
        reps = [rm08.encode(rs.SCREEN, i, VECTOR[i * 10:i * 10 + 10], 0) for i in range(3)]
        t = Script(reps)
        v = rs.Viewer(t, log=lambda s: None)
        v.start()
        self.assertIn((rs.SCREEN, 1), t.sent, "asked to start, with a whole screen")
        self.assertTrue(v.step(1))
        self.assertEqual(v.dec.px[3 * 320 + 3], G)
        # report 5 after 2: lost ones, so it starts over
        t.reports.append(rm08.encode(rs.SCREEN, 5, b"\x40", 0))
        v.step(1)
        self.assertEqual(t.sent.count((rs.SCREEN, 1)), 2)
        self.assertFalse(v.dec.synced)
        v.stop()
        self.assertEqual(t.sent[-1], (rs.SCREEN, 0))

    def test_a_refusal_is_not_a_report(self):
        # an 's' refused (stock's 0xE3, no data: bug 3 of Dec 9, 2026) is neither drawn nor a lost report
        reps = [rm08.encode(rs.SCREEN, i, VECTOR[i * 10:i * 10 + 10], 0) for i in range(3)]
        t = Script(reps)
        v = rs.Viewer(t, log=lambda s: None)
        v.start()
        v.step(1)
        asked = t.sent.count((rs.SCREEN, 1))
        for _ in range(5):
            t.reports.append(rm08.encode(rs.SCREEN, 0xE3, b"", 0))
        v.step(1)
        self.assertEqual(t.sent.count((rs.SCREEN, 1)), asked, "no start asked again")
        self.assertEqual(v.seq, 2)
        self.assertTrue(v.dec.synced)


if __name__ == "__main__":
    unittest.main()
