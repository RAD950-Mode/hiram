#!/usr/bin/env python3
"""Dual scan's speed (SCAN-30, MENU 0 1 6): channels a second with it Off and On, over 60 quiet channels on 2 m, on 70 cm
half on each and all but two on 2 m (lopsided), with nothing else watched, A+B, and the APRS slot. Listening only: nothing transmits.

    dualspeed.py PORT [--zones mixed,uhf,vhf] [--watch Off,A+B] [--n 60] [--secs 6]        # a bench build"""
import argparse
import statistics

import scanbrutal as sb
import scantest as st


def zone(kind, n):
    v = [149.0 + i * 0.0125 for i in range(n)]
    u = [447.0 + i * 0.0125 for i in range(n)]
    f = {"vhf": v, "uhf": u, "mixed": v[: n // 2] + u[: n - n // 2],
         "lopsided": v[: n - 2] + u[:2]}[kind]
    return [(901 + i, f"D{i:02}", round(x, 4), "mode=NFM") for i, x in enumerate(f)]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--zones", default="mixed,uhf,vhf")
    ap.add_argument("--watch", default="Off,A+B")
    ap.add_argument("--n", type=int, default=60)
    ap.add_argument("--secs", type=float, default=6)
    a = ap.parse_args()
    for kind in a.zones.split(","):
        with st.bench(a.port, base=zone(kind, a.n)) as radio:
            was = radio.get("0 1 6")
            try:
                for w in a.watch.split(","):
                    radio.cmd(f"set 0 1 1 {w}")
                    got = {"Off": [], "On": []}
                    for how in ("Off", "On", "On", "Off"):  # turn about: a drift isn't taken for a gain
                        radio.scan(False)
                        radio.cmd(f"set 0 1 6 {how}")
                        radio.scan(True)
                        sb.time.sleep(3)  # the first lap learns the bands
                        got[how].append(sb.speed(radio, a.secs))
                    off, on = (statistics.mean(got[h]) for h in ("Off", "On"))
                    print(f"{kind:5} watch {w:4} Off {off:5.1f}  On {on:5.1f} channels a second  x{on / off:.2f}   "
                          + str({h: [round(x, 1) for x in v] for h, v in got.items()}), flush=True)
            finally:
                radio.scan(False)
                radio.cmd(f"set 0 1 6 {was}")


if __name__ == "__main__":
    main()
