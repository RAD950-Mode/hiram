"""The gallery of changed golden screens: tools/screens.py on a small repo of its own.

    python3 -m unittest discover -s tools/tests      (needs Pillow: the repo's .venv)"""
import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
try:
    from PIL import Image
    import screens
except ImportError:
    Image = None


@unittest.skipIf(Image is None, "Pillow is not installed")
class Screens(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = tmp.name
        self.git("init", "-q")
        self.put("001-home", (0, 0, 0))
        self.put("rm08/001-home", (0, 0, 0), size=(32, 24))
        self.put("002-menu", (0, 0, 0))
        self.put("gone", (9, 9, 9))
        self.put("same", (1, 2, 3))
        self.put("keys/deep/not-a-screen", (0, 0, 0))
        self.git("add", ".")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null", "commit", "-qm", "base")
        self.put("001-home", (0, 0, 0), dot=(3, 4))
        os.remove(self.path("002-menu"))
        self.put("003-menu", (0, 0, 0), dot=(0, 0, 11, 23))  # a screen added before it moved its number
        os.remove(self.path("gone"))
        self.put("rm08/fresh", (5, 5, 5), size=(32, 24))

    def git(self, *a):
        subprocess.run(["git", "-C", self.root, *a], check=True)

    def path(self, name):
        return os.path.join(self.root, screens.GOLDEN, name + ".png")

    def put(self, name, colour, size=(24, 32), dot=None):
        im = Image.new("RGB", size, colour)
        if dot:
            im.paste((255, 255, 255), dot if len(dot) == 4 else (*dot, dot[0] + 1, dot[1] + 1))
        os.makedirs(os.path.dirname(self.path(name)), exist_ok=True)
        im.save(self.path(name))

    def run_tool(self, *a):
        out = os.path.join(self.root, "out")
        with contextlib.redirect_stdout(io.StringIO()) as s:
            self.assertEqual(screens.main([*a, "--out", out], root=self.root), 0)
        with open(os.path.join(out, "index.html"), encoding="utf-8") as f:
            text = f.read()
        return s.getvalue(), text, json.loads(re.search(r"^const D=(.*);$", text, re.M).group(1)), sorted(os.listdir(out))

    def test_changes_are_found_and_sorted(self):
        c = screens.changes(screens.load(self.root, "HEAD"), screens.load(self.root, screens.WORKTREE))
        self.assertEqual([(x.radio, x.name, x.kind) for x in c],
                         [("", "gone", "removed"), ("rm08", "fresh", "new"), ("", "003-menu", "changed"), ("", "001-home", "changed")])
        self.assertEqual((c[3].pixels, c[3].box), (1, (3, 4, 4, 5)))
        self.assertEqual(c[3].diff.getpixel((3, 4)), screens.MARK)
        self.assertNotEqual(c[3].diff.getpixel((4, 4)), screens.MARK)

    def test_page_holds_everything(self):
        said, text, data, files = self.run_tool("HEAD")
        self.assertIn("RT-950 Pro: 2 changed, 1 removed", said)
        self.assertNotRegex(text, r'(src|href)="?http')
        self.assertEqual(len(data["items"]), 4)
        self.assertEqual([r[:2] for r in data["radios"]["home"]], [["RT-950 Pro", "001-home"], ["RM-08", "001-home"]])
        self.assertEqual(files, ["index.html", "overview-rm08-01.png", "overview-rt950-01.png", "sheet-01.png"])

    def test_two_refs_all_and_one_radio(self):
        said, _, data, files = self.run_tool("HEAD", "HEAD")
        self.assertIn("no screen changed", said)
        self.assertEqual((data["items"], files), ([], ["index.html"]))
        _, _, data, files = self.run_tool("HEAD", "--all", "--radios", "--radio", "rt950")
        self.assertEqual({i["radio"] for i in data["items"]}, {"RT-950 Pro"})
        self.assertIn("same", {i["kind"] for i in data["items"]})
        self.assertIn("radios-01.png", files)


if __name__ == "__main__":
    unittest.main()
