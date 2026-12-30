#!/usr/bin/env python3
"""A scan's speed on any bench build from 0.9.19 on, for a like-for-like table: channels a second over the same 60 quiet
channels, with nothing else watched and with A+B. Listening only: nothing transmits.

    fairspeed.py PORT [--zones uhf,vhf,mixed] [--n 60] [--runs 3]"""
import argparse
import statistics

import dualspeed as ds
import scanbrutal as sb
import scantest as st

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--zones", default="uhf,vhf,mixed")
ap.add_argument("--n", type=int, default=60)
ap.add_argument("--runs", type=int, default=3)
a = ap.parse_args()
for kind in a.zones.split(","):
    with st.bench(a.port, base=ds.zone(kind, a.n)) as radio:
        for w in ("Off", "A+B"):
            radio.scan(False)
            radio.cmd(f"set 0 1 1 {w}")
            radio.scan(True)
            sb.time.sleep(3)
            got = [sb.speed(radio, 6) for _ in range(a.runs)]
            print(f"{kind:5} watch {w:4} {statistics.median(got):5.1f} channels a second   {[round(x, 1) for x in got]}", flush=True)
        radio.scan(False)
