#!/usr/bin/env python3
"""A dual scan's pause of Watch ends with whatever ends the dual scan (SCAN-30.5), Watch A+B on, no signals needed.

    dualmodes.py PORT [--only NAME]        # a bench build with Dry TX on

Dual: both band receive selects (PB0, PE12) held on and card B "paused". Watching again: the selects take turns and card B isn't
paused. Only the "reply" case keys, B on 145.575 at Low for a moment, after the radio itself says Dry TX is on."""
import argparse
import re
import time

import scantest as st
from dualspeed import zone

fl = st.ferrite_link
ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--only", default="")
a = ap.parse_args()


def state(r):
    """(dual, watching, card B's state, scanning)"""
    seen = set()
    for _ in range(14):
        o = {m[0]: m[1].replace(" ", "") for m in re.findall(r"(P[BE])\s.*?out ([01 ]+)", r.cmd("gpio"))}
        seen.add((o["PB"][15], o["PE"][3]))
    b = r.card("B").get("state", "?")
    return seen == {("1", "1")}, len(seen) > 1, b, r.scanning()


def reply(r):
    link = r.r.link
    if not (fl.build_dry(fl.text(link.hello()[3:])[1]) and "On" in r.get("0 8 8 5")):
        raise SystemExit("Dry TX isn't on: nothing keyed")
    r.r.keys("SLOT")
    if "145.575" not in next(x for x in r.cmd("slot").splitlines() if x.startswith("B")):
        raise SystemExit("B isn't on 145.575: nothing keyed")
    try:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 1]))
        time.sleep(0.3)
        ui = r.ui()
        k = re.search(r"^state .*keyed=(\S+)", ui, re.M).group(1)
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
    why = [fl.why(s, rest) for t, _, s, rest in link.answers() if t == fl.KEY | 0x80 and s != 0]
    print("   keyed", k, why, "" if k == "B" else "\n".join(x[:160] for x in ui.splitlines() if not re.match("decode|audio|bar", x)), flush=True)
    return k == "B"


def quiet(r):
    """No slot scanning, A active: SIDE2 acts on the active slot, so each one is stopped as such."""
    r.r.keys("BACK:long")
    for s in "BA":
        r.cmd(f"slot {s} active")
        time.sleep(0.4)
        if "scanning" in next(x for x in r.cmd("slot").splitlines() if x.startswith(s)):
            r.r.keys("SIDE2 BACK:long")
            time.sleep(0.6)
    left = [x for x in r.cmd("slot").splitlines() if "scanning" in x]
    if left:
        raise SystemExit(f"still scanning: {left}")


# what is done, and whether the scan is dual (True), or Watch is back (False), after it
CASES = {
    "scan off": (lambda r: r.scan(False), False),
    "SLOT": (lambda r: r.r.keys("SLOT"), False),
    "SLOT and back": (lambda r: r.r.keys("SLOT SLOT SLOT"), True),
    "Dual scan off mid-scan": (lambda r: r.cmd("set 0 1 6 Off"), False),
    "Dual scan off and on": (lambda r: (r.cmd("set 0 1 6 Off"), time.sleep(1), r.cmd("set 0 1 6 On")), True),
    "home and BACK": (lambda r: r.r.keys("BACK BACK BACK:long"), True),
    "Watch set mid-scan": (lambda r: (r.cmd("set 0 1 1 Off"), time.sleep(1), r.cmd("set 0 1 1 A+B")), True),
    "reply on B": (reply, False),
}
bad = 0
with st.bench(a.port, base=zone("mixed", 20)) as r:
    dual = r.get("0 1 6")
    try:
        r.cmd("slot B vfo 446.475 nfm low")
        r.cmd("slot A active")
        r.cmd("set 0 1 1 A+B")
        for name, (do, want) in CASES.items():
            if a.only not in name:
                continue
            quiet(r)
            # 70 cm, so parked slots take turns; the reply on 2 m, which every region allows
            r.cmd("slot B vfo 145.575 nfm low" if do is reply else "slot B vfo 446.475 nfm low")
            r.cmd("slot A active")
            r.cmd("set 0 1 6 On")
            r.scan(True)
            time.sleep(2)
            was = state(r)
            did = do(r)
            time.sleep(2)
            r.r.keys("BACK:long")
            now = state(r)
            paused = "aused" in now[2]
            ok = did is not False and was[0] and "aused" in was[2] and (now[0] and paused if want else not now[0] and now[1] and not paused)
            bad += not ok
            print(f"{'ok ' if ok else 'BAD'} {name:24} before {was}, after {now}, want {'dual' if want else 'watch back'}", flush=True)
    finally:
        quiet(r)
        r.cmd(f"set 0 1 6 {dual}")
print("bad:", bad)
