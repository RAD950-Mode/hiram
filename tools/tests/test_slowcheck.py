#!/usr/bin/env python3
"""ferrite#765: host tests for tools/slowcheck.py's reading of a disassembly: `python3 -m unittest discover -s tools/tests`.

The machine outliner numbers its shared fragments per codegen unit, so an image has several OUTLINED_FUNCTION_344. Matched
by name, the 64-bit divide's fragment was taken for one that draws text, and the bench image failed (Dec 22, 2026).
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import slowcheck  # noqa: E402

DIS = """08028874 <OUTLINED_FUNCTION_344>:
 8028876:\tb.w\t80bb9f4 <field>
0802b370 <OUTLINED_FUNCTION_344>:
 802b372:\tb.w\t802b2fc <__aeabi_llsl>
080031c0 <u64_div_rem>:
 800320e:\tbl\t802b370 <OUTLINED_FUNCTION_344>
"""


class Outlined(unittest.TestCase):
    def test_fragments_with_one_number_are_told_apart(self):
        out = slowcheck.outlined_by_addr(DIS)
        self.assertIn("8028874 <OUTLINED_FUNCTION_344@8028874>:", out)
        self.assertIn("802b370 <OUTLINED_FUNCTION_344@802b370>:", out)
        self.assertIn("bl\t802b370 <OUTLINED_FUNCTION_344@802b370>", out)
        self.assertIn("80bb9f4 <field>", out)


if __name__ == "__main__":
    unittest.main()
