#!/usr/bin/env python3
"""The priority check and its channel's tone (SCAN-29.3): T05 (100.0 Hz) is the priority channel, checked every 2 s.
  wrong   another group's signal (88.5 Hz) on it all the time, a call elsewhere: the scan never stops on T05, and stays on the call
  right   the same call elsewhere, then T05 with its own tone 2 s into it: the scan goes to T05

Usage: priotone.py PORT   (FERRITE_XEON, FERRITE_XEON_PY as scantest.py)"""
import sys
import time

import scanbrutal as sb
import scantest as st

CALL = [[2.0 + 10 * i, 7.0] for i in range(2)]


def main():
    sb.SECS = 20
    there = {"off": sb.AT["G09"], "ctcss": None, "bursts": CALL}
    sigs = {"wrong": [there, {"off": sb.AT["T05"], "ctcss": 88.5, "bursts": None}],
            "right": [there, {"off": sb.AT["T05"], "ctcss": 100.0, "bursts": [[a + 2, 4.5] for a, _ in CALL]}]}
    zone = [(n, x, m, r + (" priority=on" if x == "T05" else "")) for n, x, m, r in sb.ZONE if not x.startswith("FILL")]
    with st.bench(sys.argv[1], base=zone) as radio:
        blade = sb.Blade(-6, sigs)
        try:
            radio.cmd("set 0 1 1 Off")
            print(radio.cmd("set 0 1 3 Every 2 s"), flush=True)
            for name in sigs:
                blade.stop()
                radio.scan(False)
                radio.scan(True)
                blade.play(name)
                t0, seen = time.time() - 0.5, []
                while time.time() - t0 < 19:
                    c = radio.card()
                    seen.append((time.time() - t0, sb.NAME.get(c.get("freq"), "?"), c.get("rx") == "1", c.get("state")))
                for a, n in CALL:
                    w = [s for s in seen if a + 0.8 <= s[0] <= a + n]
                    on = {x: round(100 * sum(s[1] == x and s[2] for s in w) / len(w)) for x in ("G09", "T05")}
                    print(f"{name}: call at {a:4.1f} s: open on G09 {on['G09']}%, on T05 {on['T05']}% of {len(w)} readings; states {sorted({str(s[3]) for s in w})}", flush=True)
                runs, last = [], None
                for t, f, rx, s in seen:
                    if rx and f != last:
                        runs.append(f"{t:.1f} {f}")
                    last = f if rx else None
                print("  opened:", ", ".join(runs), flush=True)
        finally:
            blade.close()


if __name__ == "__main__":
    main()
