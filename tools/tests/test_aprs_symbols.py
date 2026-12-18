"""Ferrite's APRS symbol icons (ferrite#593): tools/aprs-symbols/render.py and symbols.txt.

    python3 -m unittest discover -s tools/tests      (needs Pillow: the repo's .venv)"""
import os
import struct
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "aprs-symbols"))
try:
    import render  # noqa: E402
except ImportError as e:  # Pillow missing: say so rather than fail
    render = None
    MISSING = str(e)

CODES = [chr(c) for c in range(0x21, 0x7F)]

# What the APRS 1.2 symbol tables (Appendix 2) leave blank or mark reserved. Every
# other code has a meaning and must have an icon. The alternate table's AVAIL
# codes whose old weather meaning moved to an overlay keep that old meaning here
# (old stations still send them); \Z, \] and \q never had one.
UNASSIGNED = {
    "/": set('"DJQz{|}~'),
    "\\": set('"1234567Z]q|}~'),
}

# The alternate-table codes the spec marks as taking an overlay character.
OVERLAY = set("!#$%&'(-08;<=>ADHMRWY[\\^_achiknsuvwz")
TRIANGLES = set("!cn")


@unittest.skipIf(render is None, "Pillow not installed (use the repo's .venv)")
class AprsSymbols(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.blob, cls.syms, _ = render.build()

    def icon(self, table, code):
        i = render.TABLES.index(table) * len(CODES) + CODES.index(code)
        return self.blob[16 + i * 128:16 + (i + 1) * 128]

    def test_the_committed_file_is_the_source_rendered(self):
        """The release job has no Pillow: it packs tools/aprs-symbols/aprs-symbols.bin as committed (sim/src/parts.rs),
        so a change to symbols.txt must render it again: `.venv/bin/python tools/aprs-symbols/render.py`, then copy
        target/aprs-symbols.bin there."""
        committed = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "aprs-symbols", "aprs-symbols.bin")
        with open(committed, "rb") as f:
            self.assertEqual(f.read(), self.blob, "render symbols.txt again and commit aprs-symbols.bin")

    def test_header(self):
        self.assertEqual(self.blob[:4], b"APSY")
        self.assertEqual(struct.unpack("<BBBBHH", self.blob[4:12]), (1, 16, 4, 2, 94, 128))
        self.assertEqual(self.blob[12:16], bytes(4))

    def test_size(self):
        self.assertEqual(len(self.blob), 16 + 188 * 128)

    def test_every_assigned_code_has_an_icon(self):
        missing = [t + c for t in "/\\" for c in CODES if c not in UNASSIGNED[t] and not any(self.icon(t, c))]
        self.assertEqual(missing, [])

    def test_unassigned_codes_are_empty(self):
        drawn = [t + c for t in "/\\" for c in CODES if c in UNASSIGNED[t] and any(self.icon(t, c))]
        self.assertEqual(drawn, [])

    def test_no_two_symbols_alike(self):
        seen, same = {}, []
        for t in "/\\":
            for c in CODES:
                ic = self.icon(t, c)
                if any(ic):
                    if ic in seen:
                        same.append(seen[ic] + "=" + t + c)
                    seen[ic] = t + c
        self.assertEqual(same, [])

    def test_overlay_symbols_are_marked_and_clear_in_the_middle(self):
        marked = {c for (t, c), s in self.syms.items() if t == "\\" and s.overlay}
        self.assertEqual(marked, OVERLAY)
        for c in sorted(OVERLAY):
            box = self.syms[("\\", c)].clear
            if c in TRIANGLES:  # a triangle can't frame the centre: its spot sits lower
                self.assertEqual(box, (20, 28, 44, 52), "\\" + c)
            else:  # the radio's 12 px bold overlay glyph, about 7x9, centred, baseline 12 px down
                self.assertEqual(box, (16, 12, 48, 48), "\\" + c)
            x0, y0, x1, y1 = (int(v) // 4 for v in box)
            rows = render.unpack(self.icon("\\", c))
            lit = [(x, y) for y in range(y0, y1) for x in range(x0, x1) if rows[y][x]]
            self.assertEqual(lit, [], "\\" + c)


if __name__ == "__main__":
    unittest.main()
