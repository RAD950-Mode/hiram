#!/usr/bin/env python3
"""PTT in the middle of a dual scan (SCAN-30.5, SAFE-24, SCAN-19), Dry TX on: both band receive selects (PB0, PE12) are off while
keyed, the scan has ended after, and the next scan is dual again.

    dualptt.py PORT [--n 8]        # a bench build with Dry TX on

Every channel of its zone that may transmit is on an approved frequency, at Low; the rest are receive only. Before every
key-up the radio itself must say Dry TX is on, or the run ends. Each press is under a second, 4 s apart."""
import argparse
import re
import time

import scantest as st

fl = st.ferrite_link
APPROVED = (145.495, 145.575, 446.475)

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--n", type=int, default=8)
a = ap.parse_args()
TX = [(901, "V0", 145.495), (902, "U0", 446.475), (903, "V1", 145.575)]
assert all(m in APPROVED for _, _, m in TX)
base = [(n, x, m, "mode=NFM") for n, x, m in TX] + [(904 + i, f"R{i}", m, "mode=NFM") for i, m in enumerate((146.415, 443.6, 147.585, 443.8, 144.895))]


def selects(r):
    out = {m[0]: m[1].replace(" ", "") for m in re.findall(r"(P[BE])\s.*?out ([01 ]+)", r.cmd("gpio"))}
    return out["PB"][15 - 0], out["PE"][15 - 12]


def on_air(r):
    return re.search(r"^state .*keyed=(\S+)", r.ui(), re.M).group(1)


bad = 0
with st.bench(a.port, base=base) as r:
    link = r.r.link
    z = r.zone_number(st.ZONE)
    dual = r.get("0 1 6")
    try:
        for n, x, m in TX:
            r.cmd(f'ch {n} "{x}" {m} offset=simplex mode=NFM power=low rxonly=off zone={z}')
        assert r.pick_zone(st.ZONE)  # chosen again, so slot A has its channel as it is now
        r.r.keys("OK")
        time.sleep(1)
        r.cmd("set 0 1 1 Off")
        r.cmd("set 0 1 6 On")
        for i in range(a.n):
            r.scan(True)
            time.sleep(1.5 + 0.13 * i)
            both = selects(r)
            held = fl.build_dry(fl.text(link.hello()[3:])[1])
            if not (held and "On" in r.get("0 8 8 5")):
                raise SystemExit("Dry TX isn't on: nothing keyed")
            scanning = r.scanning()
            try:
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 0]))
                time.sleep(0.35)
                keyed, on, at = selects(r), on_air(r), (re.findall(r"\b(\d{3}\.\d{5})\b", r.cmd("slot").splitlines()[0]) or ["0"])[0]
            finally:
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
            time.sleep(1)
            why = [fl.why(s, rest) for t, _, s, rest in link.answers() if t == fl.KEY | 0x80 and s != 0]
            after, still = r.card(), r.scanning()
            ok = scanning and both == ("1", "1") and keyed == ("0", "0") and on == "A" and float(at) in APPROVED and not still and on_air(r) == "-"
            bad += not ok
            print(f"{i + 1}: scanning {scanning}, PB0 PE12 {both}, keyed {keyed} {on} at {at}, after: scan {still}, "
                  f"{after.get('freq')} {selects(r)} {why or ''} {'ok' if ok else 'BAD'}", flush=True)
            if not ok:
                print("\n".join(x[:150] for x in r.ui().splitlines() if not re.match("audio|decode|bar|state", x))[:900])
                r.r.keys("BACK:long")
            time.sleep(2)
        r.scan(True)
        time.sleep(2)
        print("scans dual again:", selects(r))
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
        r.scan(False)
        r.cmd(f"set 0 1 6 {dual}")
print("bad:", bad)
