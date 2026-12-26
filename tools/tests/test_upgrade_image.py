#!/usr/bin/env python3
"""tools/upgrade_image.py: the fill of the upgrade tests cut to what an older release has."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import upgrade_image  # noqa: E402


class Adapt(unittest.TestCase):
    def test_lines_the_release_lacks_go(self):
        text = """//! Doc.
s.old = 1;
s.new = 2;
s.owner[1].set(b"x");
a(); //@ fn there
b(); //@ fn gone
//~ c(); //@! fn gone
//~ d(); //@! fn there
//@{ fn gone
e();
//@}
f();
"""
        out = upgrade_image.adapt(text, lambda rx: rx == "fn there", {"old", "owner"})
        self.assertEqual([l.split(";")[0] for l in out.split("\n") if l], ["s.old = 1", 's.owner[1].set(b"x")', "a()", "c()", "f()"])

    def test_flat(self):
        self.assertEqual(upgrade_image.flat({"a": {"b": [1, None]}, "c": {}}), {"a.b.0": 1, "a.b.1": None, "c": {}})


if __name__ == "__main__":
    unittest.main()
