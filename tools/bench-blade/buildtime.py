#!/usr/bin/env python3
"""How fast a build runs, to compare two: each screen's redraw (`draws`), the processor's share and the scan's channels a second.
Listening only: nothing transmits.

    buildtime.py PORT --out FILE.json          # a bench build; then: buildtime.py --compare OLD.json NEW.json"""
import argparse
import json
import re
import statistics
import time

SCREENS = ["MENU", "MENU 0", "MENU 0 0", "MENU 0 1", "MENU 0 2 1", "MENU 0 2 3", "MENU 0 4 1", "MENU 0 5", "MENU 0 5 1", "MENU 0 5 2",
           "MENU 0 6 2", "MENU 0 6 7", "MENU 0 7", "MENU 0 9 8", "1:long", "HASH"]


def measure(port, laps):
    import scanbrutal as sb
    import scantest as st
    zone = [(901 + i, f"U{i:02}", round(447.0 + i * 0.0125, 4), "mode=NFM") for i in range(40)]
    out = {"draws": {}}
    with st.bench(port, base=zone) as r:
        out["scan"] = [round(sb.speed(r, 5), 1) for _ in range(2)]
        r.scan(False)
        r.r.keys("BACK:long")
        time.sleep(2)
        cpu = []
        for _ in range(12):
            cpu += [int(x) for x in re.findall(r"\bcpu=(\d+)", r.cmd("ui status"))[:1]]
            time.sleep(0.4)
        out["cpu"] = cpu
        r.cmd("draws clear")
        for _ in range(laps):
            for k in SCREENS:
                r.r.keys(k)
                time.sleep(0.35)
                r.r.keys("BACK:long")
                time.sleep(0.2)
        for i in range(80):
            m = re.match(r"(.+) new (\d+) (\d+) (\d+) live (\d+) (\d+) (\d+)", r.cmd(f"draws {i}"))
            if not m:
                break
            out["draws"][m[1]] = [int(x) for x in m.groups()[1:]]
    return out


def compare(a, b):
    a, b = json.load(open(a)), json.load(open(b))
    print(f"scan {a['scan']} -> {b['scan']} channels a second")
    print(f"processor, home: {statistics.mean(a['cpu']):.1f} % -> {statistics.mean(b['cpu']):.1f} %")
    print("screen               first draw, ms (average)     live redraw, ms (average)")
    for n in sorted(set(a["draws"]) & set(b["draws"])):
        x, y = a["draws"][n], b["draws"][n]
        print(f"{n:20} {x[2] / 10:6.1f} -> {y[2] / 10:6.1f}  {(y[2] - x[2]) / 10:+5.1f}      {x[5] / 10:6.1f} -> {y[5] / 10:6.1f}  {(y[5] - x[5]) / 10:+5.1f}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port", nargs="?")
    ap.add_argument("--laps", type=int, default=3)
    ap.add_argument("--out")
    ap.add_argument("--compare", nargs=2)
    a = ap.parse_args()
    if a.compare:
        return compare(*a.compare)
    out = measure(a.port, a.laps)
    json.dump(out, open(a.out, "w"), indent=1)
    print(len(out["draws"]), "screens, scan", out["scan"], "cpu", out["cpu"])


if __name__ == "__main__":
    main()
