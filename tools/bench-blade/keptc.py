#!/usr/bin/env python3
"""A kept slot C beside a slot on the other band (WATCH-2.2, ferrite#600): packets on C (70 cm, the bladeRF) and calls on A
(2 m, a second Ferrite radio with Dry TX on, drycall.py), with both paths held and with the old turns, B hopping beside A.

    keptc.py PORT --caller usb: [--only WORD] [--level N]    # a bench build; the radio under test only listens"""
import argparse
import re
import time

import mixedtorture as m
import scantest as st
import watchtorture as wt

st.CENTRE = m.WATCH_CENTRE  # mixedtorture moves it: the packets would go out 11 MHz off

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--caller", help="the 2 m radio's port on the ssh host; without it no calls: packets alone")
ap.add_argument("--only", default="")
ap.add_argument("--level", type=int, default=-4)
ap.add_argument("--letter", type=int, default=15, help="the first round's callsign letter, 15 (P) to 22: ones not in the heard list yet")
ap.add_argument("--short", action="store_true", help="0.3 s calls, more of them")
a = ap.parse_args()
AIR = 1.0  # a packet with its flags, s: as long at most
APRS = [e for e in wt.plan([""], 1, 3, 3, True)]
CALLS = [{"at": round(2 + 4.6 * i, 2), "len": 1.0 if i % 2 else 0.6} for i in range(9)]
if a.short:
    CALLS = [{"at": round(2 + 2.9 * i, 2), "len": 0.3} for i in range(15)]
# the gaps are drycall.py's own limit
if not a.caller:
    CALLS = []
# A and B on the 2 m chip, C alone on the 70 cm one, both times: B on 2 m, or on a quiet 70 cm frequency and moved to the 2 m
# chip with `bk swap`, which also ends the hold (the old turns, on the same image)
SETS = {"held-1": 145.575, "turns-1": 432.9, "held-2": 145.575, "turns-2": 432.9}


def fresh(calls, k):
    """The same packets with callsigns of their own, so an earlier round's don't count."""
    return [dict(e, call=f"VA7{chr(65 + k)}{e['call'][-2:]}") for e in calls]


with st.bench(a.port, base=[(901, "V0", m.V2M, "mode=NFM")]) as r:
    group = {n: ("vfo", fresh(APRS, a.letter + k)) for k, n in enumerate(SETS) if a.only in n}
    blade = wt.Blade(a.level, group)
    try:
        r.cmd("set 0 5 3 On")
        r.cmd(f"set 0 5 4 {wt.APRS}")
        for n, (_, packets) in group.items():
            turns = SETS[n] > 300
            r.cmd(f"slot A vfo {m.V2M} nfm")
            r.cmd(f"slot B vfo {SETS[n]} nfm")
            said = r.cmd("set 0 1 1 A+B+C").strip()
            r.cmd("bk swap B" if turns else "bk swap off")
            time.sleep(1)
            path, _ = r.cmd("rx").strip(), r.cmd("bk turns reset")
            who = m.Caller(a.caller, CALLS) if a.caller else None
            blade.play(n)
            lag = time.time() - who.go if who else 0  # the calls run this much ahead of the packets
            assert not set(wt.heard_calls(r)) & {e["call"] for e in packets}, "heard already: another --letter"
            seen = wt.listen(r, wt.SECS - 1)
            turned = r.cmd("bk turns").strip()
            blade.stop()
            if who:
                who.end()
            opens = [t + lag + 0.5 for t, c in seen if c.get("A")]
            missed = [c["at"] for c in CALLS if not any(c["at"] - 0.6 <= t <= c["at"] + c["len"] + 1.2 for t in opens)]
            got = set(wt.heard_calls(r))
            lost = [e["at"] for e in packets if e["call"] not in got]
            on = [(c["at"] - lag, c["at"] - lag + c["len"]) for c in CALLS]
            hit = lambda at: any(f - 0.3 < at + AIR and at < t + 0.3 for f, t in on)
            clear = [e for e in packets if not hit(e["at"])]
            print(f"{n:8} clear of calls {sum(e['call'] in got for e in clear)}/{len(clear)}, lag {lag:.2f} | {said[-24:]} | {path[:24]} | A {len(CALLS) - len(missed)}/{len(CALLS)} missed {missed} | packets {len(packets) - len(lost)}/{len(packets)} lost {lost}\n   {turned[:230]}", flush=True)
    finally:
        blade.close()
        r.cmd("bk swap off")
