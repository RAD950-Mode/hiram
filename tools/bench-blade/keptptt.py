#!/usr/bin/env python3
"""Key-ups beside a kept slot C (WATCH-2.2.3, SAFE-24, TX-23; ferrite#600), Dry TX on: A on 2 m and APRS on 70 cm, so both band
receive selects (PB0, PE12) are on; both are off while A or B is keyed, both are back after, and C still hears packets.

    keptptt.py PORT [--n 4]        # a bench build with Dry TX on; FERRITE_XEON(_PY) as scantest.py, for the packets

A and B are keyed on approved frequencies, at Low, each press under a second and 4 s apart. Before every key-up the radio itself
must say Dry TX is on, or the run ends."""
import argparse
import re
import time

import mixedtorture as m
import scantest as st
import watchtorture as wt

fl = st.ferrite_link
st.CENTRE = m.WATCH_CENTRE
AT = {"A": 145.495, "B": 446.475}

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--n", type=int, default=4)
ap.add_argument("--letter", type=int, default=14, help="the packets' callsign letter: one not in the heard list yet")
a = ap.parse_args()


def selects(r):
    out = {x[0]: x[1].replace(" ", "") for x in re.findall(r"(P[BE])\s.*?out ([01 ]+)", r.cmd("gpio"))}
    return out["PB"][15 - 0], out["PE"][15 - 12]


def safe(r, slot):
    x = next(x for x in r.cmd("slot").splitlines() if x.startswith(slot))
    ok = (fl.build_dry(fl.text(r.r.link.hello()[3:])[1]) and "On" in r.get("0 8 8 5") and f" {AT[slot]:.5f} " in x and "power=low" in x
          and "offset" not in x and " tx=" not in x and "scanning" not in x)
    if not ok:
        raise SystemExit(f"not safe to key, nothing keyed: {x}")


bad = 0
packets = [dict(e, call=f"VA7{chr(65 + a.letter)}{e['call'][-2:]}") for e in wt.plan([""], 1, 3, 3, True)]
with st.bench(a.port, base=[(901, "V0", m.V2M, "mode=NFM")]) as r:
    link = r.r.link
    blade = wt.Blade(-4, {"after": ("vfo", packets)})
    try:
        r.cmd("set 0 5 3 On")
        r.cmd(f"set 0 5 4 {wt.APRS}")
        r.cmd("set 0 1 1 A+B+C")
        for s, f in AT.items():
            r.cmd(f"slot {s} vfo {f} nfm low")
        time.sleep(2)
        for i in range(a.n):
            for k, s in enumerate(AT):
                before = selects(r)
                safe(r, s)
                list(link.answers())
                try:
                    link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, k]))
                    time.sleep(0.35)
                    keyed, on = selects(r), re.search(r"^state .*keyed=(\S+)", r.ui(), re.M).group(1)
                finally:
                    link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
                time.sleep(1)
                why = [fl.why(x, rest) for t, _, x, rest in link.answers() if t == fl.KEY | 0x80 and x != 0]
                after = selects(r)
                ok = before == ("1", "1") and keyed == ("0", "0") and on == s and after == ("1", "1")
                bad += not ok
                print(f"{i + 1}{s}: PB0 PE12 {before}, keyed {on} {keyed}, after {after} {why or ''} {'ok' if ok else 'BAD'}", flush=True)
                time.sleep(2.5)
        assert not set(wt.heard_calls(r)) & {e["call"] for e in packets}, "heard already: another --letter"
        blade.play("after")
        time.sleep(wt.SECS)
        blade.stop()
        got = set(wt.heard_calls(r))
        n = sum(e["call"] in got for e in packets)
        bad += n < len(packets) - 1
        print(f"packets after the key-ups: {n}/{len(packets)}")
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
        blade.close()
print("bad:", bad)
