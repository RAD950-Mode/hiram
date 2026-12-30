#!/usr/bin/env python3
"""Both bands listened to beside a kept slot C (WATCH-2.2.2, WATCH-2.2.3, SAFE-24; ferrite#600), through every mode that takes the
chips and back: A on 2 m, APRS on 70 cm. After each, both band receive selects (PB0, PE12) are on and C hears packets.

    keptmodes.py PORT [--only NAME]        # a bench build; FERRITE_XEON(_PY) as scantest.py. Listening only: nothing keys"""
import argparse
import re
import time

import mixedtorture as m
import scantest as st
import watchtorture as wt
from dualspeed import zone

st.CENTRE = m.WATCH_CENTRE
FIRST = 13.0  # the packets that start in the first this many s count; the player stops after them

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--only", default="")
ap.add_argument("--level", type=int, default=-4)
a = ap.parse_args()


def selects(r, n=12):
    """Every state the two selects were seen in."""
    seen = set()
    for _ in range(n):
        o = {x[0]: x[1].replace(" ", "") for x in re.findall(r"(P[BE])\s.*?out ([01 ]+)", r.cmd("gpio"))}
        seen.add(o["PB"][15] + o["PE"][3])
    return seen


def page(keys):
    """Open a page by its keys, a few seconds there, then home; what the selects did meanwhile."""
    def do(r):
        r.r.keys(keys)
        time.sleep(4)
        there = (re.search(r"^screen (\S+)", r.ui(), re.M) or [0, "?"])[1]
        s = selects(r, 6)
        r.r.keys("BACK:long")
        time.sleep(0.5)
        r.r.keys("BACK:long")
        return there, s
    return do


def setting(path, on):
    def do(r):
        was = r.get(path)
        r.cmd(f"set {path} {on}")
        time.sleep(4)
        s = selects(r, 20)
        r.cmd(f"set {path} {was}")
        return f"{on}, back to {was}", s
    return do


CASES = {
    "nothing": lambda r: ("-", set()),
    "scope": page("MENU 0 3 1 6"),
    "counter": page("MENU 0 3 2"),
    "HF mode": page("MENU 0 3 3"),
    "tone search": page("MENU 0 3 5"),
    "satellites": page("MENU 0 3 6"),
    "ACARS": page("MENU 0 3 8"),
    "APRS off and on": setting("0 5 3", "Off"),
    "KISS": setting("0 5 3", "KISS"),  # Bluetooth on (0 9 2 1) for it to hold C, KISS-6.3; else it waits
    "Pager": setting("0 5 3", "Pager"),
    "Watch off and on": setting("0 1 1", "Off"),
}
names = [n for n in [*CASES, "scan"] if a.only.lower() in n.lower()]
packets = {n: [dict(e, call=f"VA7{chr(65 + i)}{chr(75 + k)}{k}"[:6]) for k, e in enumerate(p for p in wt.plan([""], 1, 3, 3, True) if p["at"] < FIRST)] for i, n in enumerate(names)}
bad = 0
with st.bench(a.port, base=zone("mixed", 20)) as r:
    before = {p: r.get(p) for p in ("0 7 7 1",)}
    blade = wt.Blade(a.level, {n.replace(" ", ""): ("vfo", p) for n, p in packets.items()})

    def heard(n):
        blade.play(n.replace(" ", ""))
        time.sleep(FIRST + 2)
        blade.stop()
        got = set(wt.heard_calls(r))
        return sum(e["call"] in got for e in packets[n]), len(packets[n])

    try:
        r.cmd("set 0 7 7 1 Off")
        r.cmd("set 0 5 3 On")
        r.cmd(f"set 0 5 4 {wt.APRS}")
        r.cmd("set 0 1 1 A+B+C")
        r.cmd("slot B vfo 145.575 nfm low")
        if "scan" in names:  # first: A is on the zone
            r.scan(True)
            time.sleep(2)
            n, of = heard("scan")
            s, on = selects(r), r.scanning()
            ok = on and "11" in s and n >= of - 1
            bad += not ok
            print(f"{'ok ' if ok else 'BAD'} {'scan on A':18} selects {sorted(s)}, scanning {on}, packets {n}/{of}", flush=True)
            r.scan(False)
        r.cmd(f"slot A vfo {m.V2M} nfm low")
        for name in names:
            if name == "scan":
                continue
            there, during = CASES[name](r)
            time.sleep(3)
            after, (n, of) = selects(r), heard(name)
            ok = after == {"11"} and n >= of - 1
            bad += not ok
            print(f"{'ok ' if ok else 'BAD'} {name:18} {there}: selects {sorted(during)}, after {sorted(after)}, packets {n}/{of}", flush=True)
        if not a.only:
            print("Battery Save:", r.cmd("choices 0 7 7 1").split("\n")[:8])
    finally:
        blade.close()
        for p, v in before.items():
            r.cmd(f"set {p} {v}")
print("bad:", bad)
