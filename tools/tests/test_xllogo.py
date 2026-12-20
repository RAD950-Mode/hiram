"""Ferrite XL's boot logo part (ferrite#672, UPD-23, UPD-37): tools/xllogo.py and its committed body.

    python3 -m unittest discover -s tools/tests      (the render check needs Pillow: the repo's .venv)"""
import math
import os
import re
import struct
import sys
import unittest
import zlib

TOOLS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
sys.path.insert(0, TOOLS)
import ffw  # noqa: E402
import xllogo  # noqa: E402

ASSETS = os.path.join(TOOLS, "..", "crates", "ferrite-ui", "src", "assets.rs")


def standard_body():
    """The standard logo part's body as ferrite-ui's logo::body() packs it, from the generated assets."""
    src = open(ASSETS).read()

    def arr(name):
        m = re.search(r"static %s: \[u8; \d+\] = \[(.*?)\];" % name, src, re.S)
        return bytes(int(x, 16) for x in re.findall(r"0x([0-9A-F]{2})", m.group(1)))
    r, w = arr("LOGO112_RING_BITS"), arr("LOGO112_WIND_BITS")
    return struct.pack("<HH", len(r), len(w)) + r + w


def rows(mask):
    """The 112 rows a run-length encoded mask decodes to (font4.rs's tokens); fails unless it ends exactly."""
    out, p = [], 0
    for _ in range(xllogo.SIZE):
        row = []
        while len(row) < xllogo.SIZE:
            t = mask[p]
            p += 1
            if t & 0x80:
                n = (t & 0x7F) + 1
                for j in range(n):
                    b = mask[p + j // 2]
                    row.append(b >> 4 if j % 2 == 0 else b & 15)
                p += (n + 1) // 2
            else:
                row += [15 if t & 0x40 else 0] * ((t & 0x3F) + 1)
        assert len(row) == xllogo.SIZE, "a run past the row's end"
        out.append(row)
    assert p == len(mask), f"{len(mask) - p} bytes left over"
    return out


def masks(body):
    lr, lw = struct.unpack_from("<HH", body)
    assert 4 + lr + lw == len(body)
    return body[4:4 + lr], body[4 + lr:]


class XlLogo(unittest.TestCase):
    def test_part_is_a_valid_logo_part(self):
        body = open(xllogo.BODY, "rb").read()
        f = xllogo.part("5d83a07+", body)
        self.assertEqual(ffw.part_header(f)[:4], ("FLGO", 1, "5d83a07+", len(body)))
        self.assertEqual(struct.unpack_from("<I", f, 28)[0], zlib.crc32(body))
        self.assertEqual(f[32:], body)
        self.assertLessEqual(len(f), 0x8000)
        for m in masks(body):
            self.assertEqual(len(rows(m)), 112)

    def test_differs_from_the_standard_logo(self):
        xl, std = open(xllogo.BODY, "rb").read(), standard_body()
        self.assertNotEqual(xl, std)
        (xr, xw), (sr, sw) = masks(xl), masks(std)
        self.assertNotEqual(rows(xr), rows(sr), "the ring is XL's own")
        self.assertNotEqual(rows(xw), rows(sw), "so are the windings, sized to wrap it")
        # the fatter ring: more ring pixels, and "XL" cut out of it at the bottom (ring pixels off there)
        ink = lambda rs: sum(v for r in rs for v in r)
        self.assertGreater(ink(rows(xr)), ink(rows(sr)) * 5 // 4)

    def test_windings_wrap_the_ring(self):
        """Each winding crosses the ring's outer edge and reaches into its inner part, as on the standard logo; none
        lies over the label (the bottom, between the first and last windings)."""
        ring, wind = (rows(m) for m in masks(open(xllogo.BODY, "rb").read()))
        c = xllogo.SIZE / 2
        radii = [((x + .5 - c) ** 2 + (y + .5 - c) ** 2) ** .5 for y in range(112) for x in range(112) if wind[y][x] >= 8]
        ring_r = [((x + .5 - c) ** 2 + (y + .5 - c) ** 2) ** .5 for y in range(112) for x in range(112) if ring[y][x] >= 8]
        self.assertGreater(max(radii), max(ring_r) + 8, "past the outer edge")
        self.assertLessEqual(min(radii), min(ring_r) + 1, "down to the hole's edge")
        # each winding reaches the hole: along its own angle, its pixels start at the ring's inner edge
        for i in range(14):
            a = math.radians(-225 + i * 270 / 13)
            near = [r for r in (17, 18, 19) if wind[int(c + r * math.sin(a))][int(c + r * math.cos(a))] >= 8]
            self.assertTrue(near, f"winding {i} short of the hole")
        # and they stay apart: no run of winding pixels along a row spans two windings (bootanim.rs's per-run lookup)
        angs = [-225 + i * 270 / 13 for i in range(14)]
        for y in range(112):
            run = None
            for x in range(112):
                if wind[y][x] == 0:
                    run = None
                    continue
                t = math.degrees(math.atan2(y + .5 - c, x + .5 - c))
                k = min(range(14), key=lambda j: abs((t - angs[j] + 180) % 360 - 180))
                self.assertEqual(run if run is not None else k, k, f"({x}, {y}): a run over two windings")
                run = k
        label = [wind[y][x] for y in range(int(c) + 18, 112) for x in range(int(c) - 10, int(c) + 10)]
        self.assertEqual(max(label), 0, "no winding over the label")

    def test_standard_logo_is_pinned(self):
        """The standard part's body (length, FNV-1a), as the windings reaching the hole (ferrite#672) made it: a
        change to it is meant, and shows here (before them: 2486 bytes, 0x5611cfc86480f595)."""
        b = standard_body()
        h = 0xcbf29ce484222325
        for x in b:
            h = ((h ^ x) * 0x100000001b3) & (2 ** 64 - 1)
        self.assertEqual((len(b), h), (2596, 0x55521b7de8dfa72d))

    def test_render_matches_the_committed_body(self):
        try:
            body = xllogo.render()
        except ImportError as e:
            self.skipTest(f"no Pillow: {e}")
        self.assertEqual(body, open(xllogo.BODY, "rb").read(), "run python3 tools/xllogo.py render")


if __name__ == "__main__":
    unittest.main()
