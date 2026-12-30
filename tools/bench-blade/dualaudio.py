#!/usr/bin/env python3
"""After a dual scan stops on a call, whichever chip caught it: that chip's audio is on (REG_47, AF out) and the other's is
muted (SCAN-30.2). A 70 cm call from the bladeRF; 2 m from a second Ferrite radio with Dry TX on (drycall.py).

    dualaudio.py PORT --caller usb: [--n 3]        # FERRITE_XEON(_PY) as scantest.py; a bench build. Listening only on PORT"""
import argparse
import re
import time

import mixedtorture as m
import scantest as st

ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--caller", required=True)
ap.add_argument("--n", type=int, default=3)
ap.add_argument("--level", type=int, default=-4, help="txvga1: well over the squelch, or it flutters and the audio with it")
a = ap.parse_args()
base = [(901, "V0", m.V2M, "mode=NFM"), (902, "PLAIN", m.MHZ["PLAIN"], "mode=NFM"), (903, "V1", 146.415, "mode=NFM"), (904, "U1", 443.35, "mode=NFM")]
with st.bench(a.port, base=base) as r:
    def route(chip):
        return int(re.search(r"= 0x([0-9A-Fa-f]+)", r.cmd(f"bk {chip} 47")).group(1), 16) >> 8 & 15

    dual, bad = r.get("0 1 6"), 0
    r.cmd("set 0 1 1 Off")
    r.cmd("set 0 1 6 On")
    blade = st.Blade(a.level, {"c": ([st.sig("PLAIN")], None)})
    try:
        for i in range(a.n):
            for band, mhz, chip in (("2 m", m.V2M, 0), ("70 cm", m.MHZ["PLAIN"], 1)):
                r.scan(False)
                r.scan(True)
                time.sleep(1.5)
                quiet = route(0), route(1)
                who = m.Caller(a.caller, [{"at": 1, "len": 3.0}]) if chip == 0 else None
                if not who:
                    blade.play("c")
                end, c = time.time() + 5, {}
                while time.time() < end and not (c.get("rx") == "1" and c.get("freq") == f"{mhz:.5f}"):
                    c = r.card()
                on = route(0), route(1)
                still = r.card().get("rx") == "1"
                who.end() if who else blade.stop()
                ok = c.get("rx") == "1" and still and on[chip] == 1 and on[chip ^ 1] == 0
                bad += not ok
                print(f"{band}: scanning, AF routes {quiet}; stopped on {c.get('freq')} rx {c.get('rx')}, AF routes {on} {'ok' if ok else 'LOOK'}", flush=True)
                time.sleep(1)
    finally:
        blade.close()
        r.scan(False)
        r.cmd(f"set 0 1 6 {dual}")
print("bad:", bad)
