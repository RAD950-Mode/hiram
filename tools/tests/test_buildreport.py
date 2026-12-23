#!/usr/bin/env python3
"""ferrite#674: the build report's builds side by side (`python3 -m unittest discover -s tools/tests -p test_buildreport.py`).

The standard build, Ferrite XL and (asked for) the RM-08, each with the same rows; a sim UI run on the wrong radio or
commit is flagged. Synthetic reports only: nothing is built.
"""
import json
import os
import re
import sys
import tempfile
import unittest

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
sys.path.insert(0, HERE)
import buildreport as br  # noqa: E402


def mcu(radio, fast, slow):
    r = br.RADIOS[radio]
    return dict(sections={".text": fast, ".slow_text": slow}, image=fast + slow, fast=fast,
                fast_budget=br.FAST_END - r["app_base"], slow=slow,
                slow_budget=r["app_size"] - (br.FAST_END - r["app_base"]), app_size=r["app_size"],
                ram_data=1000, ram_bss=60000, ram_static=61000, ram_size=br.RAM_SIZE, ram_stack=br.RAM_SIZE - 61000)


def build(key, ui=None):
    v = br.variant(key, "tx")
    return dict(key=key, label=v["label"], radio=v["radio"], image=v["image"], image_bytes=800_000, crc32="0123ABCD",
                sha256="ab" * 32, build_id="abc1234", official=False, elf="target/x.elf",
                mcu=mcu(v["radio"], 150_000, 600_000), slowcheck=True,
                parts=dict(source=v["ffw"][0][0], bytes=4096,
                           parts=[dict(file="spi/text.bin", addr=0x90000, size=4096, region="TEXT", region_size=0x10000)]),
                ui=ui, signature=None, history=[
                    dict(version=v, date=d, build=key, bytes=n, fast=150_000, slow=n - 150_000, ram=61_000)
                    for v, d, n in (("0.9.14", "2026-12-14", 740_240), ("0.9.15", "2026-12-16", 770_480))])


def ui(radio, expected, commit="abc1234"):
    return dict(counts={"pass": 300, "fail": 0, "error": 0, "skip": 2, "xfail": 1}, commit=commit,
                build="tx", radio=radio, expected_radio=expected, started=None, rules_pass=120, rules_fail=[],
                rules_xfail=[])


def report(builds):
    return dict(report=dict(build="tx", version="0.9.16", commit="abc1234", dirty=False, date="2026-12-19 22:00",
                            rustc="rustc 1.x"),
                builds=builds, tests=dict(host=dict(passed=10, failed=0, ignored=0, ok=True),
                                          drivers=dict(passed=5, failed=0, ignored=0, ok=True)),
                coverage=None, spi=br.spi_map())


def builds_table(page):
    return page.split("<h2>Builds</h2>", 1)[1].split("</table>", 1)[0]


class Variants(unittest.TestCase):
    def test_names(self):
        self.assertEqual(br.variant("rt950", "tx")["image"], "ferrite-tx.btf")
        self.assertEqual(br.variant("xl", "tx")["image"], "ferrite-xl-tx.btf")
        self.assertEqual(br.variant("xl", "tx-bench")["stem"], "ferrite-xl-txbench")
        self.assertEqual(br.variant("xl", "rx")["stem"], "ferrite-xl")
        self.assertEqual(br.variant("rm08", "tx")["image"], "ferrite-rm08-tx.binX")
        self.assertEqual(br.variant("rm08", "tx")["make"], ["tools/mkbinx.sh", "tx"])
        self.assertEqual(br.variant("rm08", "tx")["ffw"], [("ferrite-all-tx.ffw", "rm08")])
        self.assertEqual(br.variant("rm08", "rx")["ffw"], [("ferrite-all.ffw", "rm08")])

    def test_rm08_budgets(self):
        m = mcu("rm08", 1, 1)
        self.assertEqual(m["fast_budget"], 240 * 1024)
        self.assertEqual(m["app_size"], 944 * 1024)


class Page(unittest.TestCase):
    def test_same_rows_per_build(self):
        p = br.page(report([build("rt950", ui("rt950", "rt950")), build("xl", ui("rt950xl", "rt950xl")), build("rm08")]))
        rows = re.findall(r"<tr><th>([^<]+)</th>(.*?)</tr>", builds_table(p))  # the header row has an empty first cell
        self.assertGreater(len(rows), 10)
        for name, cells in rows:
            self.assertEqual(cells.count("<td>"), 3, name)
        for label in ("RT-950 Pro", "Ferrite XL", "RM-08"):
            self.assertIn(f"<th>{label}</th>", builds_table(p))
        self.assertIn("RM-08 uses the RT-950 Pro's layout 3", p)

    def test_ui_on_the_wrong_radio_or_commit(self):
        p = br.page(report([build("rt950", ui("rt950", "rt950")), build("xl", ui("rt950", "rt950xl", "fff0000"))]))
        t = builds_table(p)
        self.assertIn("ran on rt950", t)
        self.assertIn("not this commit", t)

    def test_standard_alone(self):
        p = br.page(report([build("rt950")]))
        self.assertNotIn("Ferrite XL", p)
        self.assertIn("not run", builds_table(p))


    def test_size_by_release_ends_at_this_build(self):
        """The table by merge skipped releases, jumped by 80 KB and never showed the build being reported."""
        p = br.page(report([build("rt950"), build("xl")]))
        t = p.split("<h2>Size by release</h2>", 1)[1].split("<h2>", 1)[0]
        self.assertEqual(t.count("<table>"), 2)
        rows = re.findall(r"<tr><t[dh]>([^<]+)</t[dh]><td>[^<]+</td><td class=n>([^<]+)</td>", t)[:3]
        self.assertEqual(rows, [("0.9.14", "722.9 KB"), ("0.9.15", "752.4 KB (+29.5)"),
                                ("0.9.16 (this build)", "732.4 KB (-20.0)")])
        self.assertIn("flash -20.0 KB, RAM 0 KB (from 0.9.15)", builds_table(p))

    def test_history_is_the_releases_so_far(self):
        h = br.size_history("rt950", "0.9.10", last=3)
        self.assertEqual([r["version"] for r in h], ["0.9.8", "0.9.9", "0.9.10"])
        self.assertEqual(br.size_history("xl", "0.9.16"), [])

    def test_a_published_page_reads_back(self):
        import releasesizes
        got = releasesizes.parse(br.page(report([build("rt950"), build("xl")])))
        self.assertEqual(sorted(got), ["rt950", "xl"])
        self.assertAlmostEqual(got["xl"]["bytes"], 750_000, delta=60)
        self.assertAlmostEqual(got["xl"]["ram"], 61_000, delta=60)
        old = "Fast flash<b>53 %</b>130.1 KB of 244.0 KB<div>Slow flash<b>77 %</b>592.0 KB of 768.0 KB<div>Total " \
              "flash<b>71 %</b>722.1 KB of 1012.0 KB<div>Static RAM<b>46.3 KB</b>49.7 KB left"
        self.assertEqual(releasesizes.parse(old)["rt950"]["bytes"], round(722.1 * 1024))


class Cli(unittest.TestCase):
    def test_rm08_ui_needs_rm08(self):
        with self.assertRaises(SystemExit):
            br.main(["tx", "--no-build", "--rm08-ui", "x.json"])

    def test_ui_results_radio(self):
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump(dict(counts={"pass": 1, "fail": 0, "error": 0, "skip": 0, "xfail": 0}, commit="abc1234 x",
                           build="tx", radio="rt950xl", rules={}), f)
        try:
            u = br.ui_tests(f.name, "rt950xl")
            self.assertEqual((u["radio"], u["expected_radio"], u["commit"]), ("rt950xl", "rt950xl", "abc1234"))
        finally:
            os.unlink(f.name)


if __name__ == "__main__":
    unittest.main()
