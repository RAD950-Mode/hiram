"""tools/uitest.py -j: every test chosen is run or counted as an error (Dec 23, 2026: a test without `needs` stopped
each worker, 12 of 185 ran, and the run said pass)."""

import os
import sys
import types
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import uitest  # noqa: E402


def t(name, needs=None):
    return types.SimpleNamespace(name=name, module="m", needs=needs)


class Parallel(unittest.TestCase):
    def test_own_simulator_only_for_a_reset(self):
        self.assertFalse(uitest.own_sim(t("a")))
        self.assertFalse(uitest.own_sim(t("b", ("bt",))))
        self.assertTrue(uitest.own_sim(t("c", ("bt", "reset"))))

    def test_what_no_worker_reported_is_named(self):
        sel = [t("a"), t("b"), t("c")]
        done = [("w0-1", ["a"], "out"), ("w1-start", ["worker 1 start"], "worker 1: OSError")]
        self.assertEqual([x.name for x in uitest.never_ran(sel, done)], ["b", "c"])
        self.assertEqual(uitest.never_ran(sel, [("w0-1", ["a", "b", "c"], "")]), [])


if __name__ == "__main__":
    unittest.main()
