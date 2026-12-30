#!/usr/bin/env python3
"""Weak calls: does a stop open the squelch, or does the scan stand on a channel in silence?
    silentstops.py PORT [--level DB] [--secs N]
Each level in turn, parked on the channel and scanning, twice over, so a drift in the signal shows."""
import argparse
import time

import scantest as st
from scantorture import PERIOD, calls


def watch(radio, secs, here):
    """(calls that opened the squelch, stops of 0.6 s or more on the channel, those that never opened, S seen)"""
    t0, last, since, was, opened, stops, silent, heard, sig = time.time(), None, 0, "0", 0, 0, 0, False, set()
    while time.time() - t0 < secs:
        c = radio.card()
        f, rx = c.get("freq"), c.get("rx", "0")
        if f != last:
            if last == here and time.time() - since > 0.6:
                stops += 1
                silent += not heard
            last, since, heard = f, time.time(), False
        if f == here:
            heard |= rx == "1"
            opened += was == "0" and rx == "1"
            if c.get("s"):
                sig.add(c["s"])
        was = rx
    return opened, stops, silent, sorted(sig)


ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
ap.add_argument("port")
ap.add_argument("--level", type=int, default=-8)
ap.add_argument("--secs", type=int, default=24)
a = ap.parse_args()
group = {f"weak-{-db}dB": (calls(1.0, db, "PLAIN"), None) for db in (-3, -6, -9)}
here = f"{next(m for _, n, m, _ in st.CHANS if n == 'PLAIN'):.5f}"
with st.bench(a.port, ()) as radio:
    blade = st.Blade(a.level, group, 3 * PERIOD)
    try:
        radio.cmd("set 0 1 1 Off")
        print(sorted(radio.card()), flush=True)
        for turn in (1, 2):
            for name in group:
                blade.stop()
                radio.scan(False)
                for _ in range(100):
                    if radio.card().get("freq") == here:
                        break
                    radio.r.keys("UP")
                    time.sleep(0.4)
                blade.play(name)
                p = watch(radio, a.secs, here)
                blade.stop()
                radio.scan(True)
                blade.play(name)
                s = watch(radio, a.secs, here)
                print(f"{turn} {name:9} parked: opened {p[0]}, S {p[3]} | scanning: stops {s[1]}, silent {s[2]}, opened {s[0]}, S {s[3]}", flush=True)
    finally:
        blade.stop()
