#!/usr/bin/env python3
"""Leaving a strong call mustn't stop the scan on the empty channel after it (SCAN-11, SCAN-16, SCAN-29.1): the squelch may still
say open from the call when the next channel is looked at.

    leavehit.py PORT [--n 50] [--level DB]        # FERRITE_XEON: the ssh host with the bladeRF; listens only

One channel has a call without end, seven are empty. The scan stops on it; an arrow on the scan screen sends it on, up and down in
turn. A stand of 0.4 s
anywhere else is a false stop (Resume is 5 s, so one lasts long enough to be seen)."""
import argparse
import time

import scantest as st

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--n", type=int, default=50)
ap.add_argument("--level", type=int, default=-4)
a = ap.parse_args()
EMPTY = [443.325, 443.450, 443.700, 443.825, 443.975, 443.275, 443.875]
CH = [(901, "HOT", 443.200, "mode=NFM")] + [(902 + i, f"E{i}", m, "mode=NFM") for i, m in enumerate(EMPTY)]
HOT = "443.20000"
st.AT["HOT"] = round(443.2e6) - st.CENTRE
lefts, late, false = 0, 0, []


def stand(r, secs):
    """Where the scan stands, from home: (frequency, receiving) once one lasts 0.4 s, or None."""
    t0, last, since = time.time(), None, time.time()
    while time.time() - t0 < secs:
        c = r.card()
        assert c.get("scan") == "1", f"not scanning: {c}"
        if c.get("freq") != last:
            last, since = c.get("freq"), time.time()
        if time.time() - since > 0.4:
            return last, c.get("rx"), c.get("s")


with st.bench(a.port, base=CH) as r:
    blade = st.Blade(a.level, {"hot": ([st.sig("HOT")], "HOT")})
    try:
        r.cmd("set 0 1 1 Off")
        r.cmd("set 0 1 2 5 s")
        blade.play("hot")
        r.scan(True)
        for _ in range(a.n):
            at = stand(r, 8)
            if at and at[0] != HOT:
                false.append((lefts, *at))
                print("false stop:", false[-1], flush=True)
            late += at is None
            r.r.keys("BACK")  # home to the scan's screen (SCAN-1.1), where the arrows send it on
            assert "screen Scan" in r.ui()
            r.r.keys("UP" if lefts % 2 else "DOWN")
            r.r.keys("BACK")
            lefts += 1
    finally:
        blade.close()
        r.r.keys("BACK:long")
print(f"left the call {lefts} times: {len(false)} false stops, {late} times no stop in 8 s")
