"""ferrite_link's `log` command prints the event log (LINK-42): `run` once failed with UnboundLocalError, because the
ACARS branch below assigned a local `ago`, hiding the `ago()` helper in the whole function.

    python3 -m unittest discover -s tools/tests"""
import contextlib
import io
import os
import sys
import types
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import ferrite_link as fl  # noqa: E402


class FakeLink:
    p = None

    def hello(self, *a):
        return (1, 0, True)

    def log(self, most=0):
        return [{"seq": 0, "ago_s": 273, "src": 8, "freq": 44647500, "slot": 1, "unread": False, "id": 0, "pos": None,
                 "name": "VE7RVF/R", "text": "R VE7RVF/R"}]


class Log(unittest.TestCase):
    def test_log_prints_records(self):
        out = io.StringIO()
        with mock.patch.object(fl, "ble_fast", lambda link: None), contextlib.redirect_stdout(out):
            fl.run(FakeLink(), types.SimpleNamespace(cmd="log", args=["1"], pin=None))
        self.assertIn("446.47500 MHz slot B", out.getvalue())
        self.assertIn("'VE7RVF/R'", out.getvalue())


if __name__ == "__main__":
    unittest.main()
