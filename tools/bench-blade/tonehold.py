#!/usr/bin/env python3
"""What is heard of a call whose tone comes and goes: a tone channel, parked on, with its tone missing for N ms once a second.
The UHF chip's own audio route (REG_47, a bench build) is read as fast as the link gives it: the share of the time the audio
is on, and its longest silence. ui's rx= follows the carrier alone and can't tell.

Usage: tonehold.py PORT [--gaps 0,50,...] [--secs 15]   (FERRITE_XEON, FERRITE_XEON_PY as scantest.py)"""
import argparse
import re
import time

import scanbrutal as sb
import scantest as st


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--gaps", default="0,50,100,150,200,300,400")
    ap.add_argument("--secs", type=float, default=8)
    a = ap.parse_args()
    gaps = [int(g) for g in a.gaps.split(",")]
    sb.SECS = 10
    sigs = {f"gap{g}": [{"off": sb.AT["T05"], "db": 0, "ctcss": 100.0, "bursts": None, "gap": [1.0, g / 1000] if g else None}] for g in gaps}
    with st.bench(a.port, base=[z for z in sb.ZONE if z[1] in ("T05", "G09")]) as radio:
        blade = sb.Blade(-6, sigs)
        try:
            radio.cmd("set 0 1 1 Off")
            radio.scan(False)
            for _ in range(4):
                if sb.NAME.get(radio.card().get("freq")) == "T05":
                    break
                radio.r.keys("UP")
                time.sleep(0.5)
            else:
                raise SystemExit(f"not on the channel: {radio.card()}")
            for g in gaps:
                blade.play(f"gap{g}")
                time.sleep(1.5)
                t0, on = time.time(), []
                while time.time() - t0 < a.secs:
                    m = re.search(r"0x6([0-9a-f])42", radio.cmd("bk 1 47"), re.I)
                    if m:
                        on.append((time.time() - t0, m[1] != "0"))
                quiet = start = 0.0
                for t, o in on:
                    start = t if o else start
                    quiet = max(quiet, t - start)
                print(f"tone gone {g:3} ms a second: audio on {100 * sum(o for _, o in on) / max(1, len(on)):3.0f}%, longest silence {quiet * 1000:4.0f} ms ({len(on) / a.secs:.0f} readings a second)", flush=True)
                blade.stop()
        finally:
            blade.close()


if __name__ == "__main__":
    main()
