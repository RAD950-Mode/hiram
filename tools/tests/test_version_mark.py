#!/usr/bin/env python3
"""ferrite#518: the version marker in an image (`ferrite_core::VERSION_MARK`), as btf.py reads it and as each image's
linker script keeps it: `python3 -m unittest discover -s tools/tests`. tools/mkbtf.sh and tools/mkbinx.sh check every
built image with `btf.py version`.
"""
import os
import re
import sys
import unittest

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
sys.path.insert(0, os.path.join(ROOT, "tools"))
import btf  # noqa: E402

MARK = btf.VERSION_MARK


class VersionMark(unittest.TestCase):
    def test_reads_the_marker(self):
        code = b"\xbfv0.99.11\x00 v0.9.19No answer"  # code and strings that read as versions
        self.assertEqual(btf.version(code + MARK + b"v0.9.20\0\0" + code), "v0.9.20")

    def test_none_without_one_good_marker(self):
        for img in (b"v0.9.19\0", MARK, MARK + b"v0.9.20", MARK + b"v0.9\0", MARK + b"v0.9.20\xff",
                    MARK + b"v0.9.20\0" + MARK + b"v0.9.20\0"):
            self.assertIsNone(btf.version(img), img)

    def test_every_image_keeps_it(self):
        for d in ("firmware", "reader", "restorer"):
            ld = open(os.path.join(ROOT, d, "memory.x")).read()
            self.assertRegex(ld, re.compile(r"\.version_mark ORIGIN\(FLASH\) \+ 0x7C0 :\s*\{\s*KEEP\(\*\(\.version_mark\)\);"), d)
            self.assertIn('#[link_section = ".version_mark"]', open(os.path.join(ROOT, d, "src/main.rs")).read(), d)


if __name__ == "__main__":
    unittest.main()
