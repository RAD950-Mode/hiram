#!/usr/bin/env python3
"""PTT on a scan stop keys on that stop's channel with its own tone (SCAN-19), Dry TX on, read back from the chip.

    ptthit.py PORT [--n 6] [--after]        # FERRITE_XEON: the ssh host with the bladeRF; a bench build with Dry TX on

The scan starts on 145.495 (tone 88.5) and stops on a call on 446.475 (tone 123.0, or 100.0 in turn). Both are approved frequencies,
at Low. What it proves: the slot has the stop's frequency and tone, and the chip's sub-tone transmit bit is on. The tone's
frequency isn't checked: REG_07 reads 0 while keyed, on a parked channel too (--parked, the control). Before every key-up the radio itself must say Dry TX is on, or the run ends. Each press is about a second, 4 s apart.
--after: SIDE2 ends the scan on the call and PTT comes at once after it: with Return to (0 1 7 4) "Start" it goes out on the
channel the scan started on, with "Last hit" on the call's, in turn (SCAN-6)."""
import argparse
import re
import time

import scantest as st

fl = st.ferrite_link
ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--n", type=int, default=6)
ap.add_argument("--parked", action="store_true", help="the control: the same key-up on the channel itself, no scan")
ap.add_argument("--after", action="store_true", help="SIDE2 on the call, then PTT at once")
a = ap.parse_args()
st.CENTRE = 446_200_000
st.AT["HOT"] = 446_475_000 - st.CENTRE
CH = [(901, "START", 145.495, "mode=NFM txtone=88.5"), (902, "HOT", 446.475, "mode=NFM txtone=123.0"), (903, "E1", 443.8, "mode=NFM"), (904, "E2", 146.415, "mode=NFM")]
bad = 0


def reg(r, n, chip):
    return int(re.search(r"= 0x([0-9A-Fa-f]{4})", r.cmd(f"bk {chip} {n}")).group(1), 16)


with st.bench(a.port, base=CH) as r:
    link, z = r.r.link, r.zone_number(st.ZONE)
    back = r.get("0 1 7 4")
    blade = st.Blade(-8, {"hot": ([st.sig("HOT")], "HOT")})
    try:
        r.cmd("set 0 1 1 Off")
        r.cmd("set 0 1 2 5 s")
        blade.play("hot")
        for i in range(a.n):
            tone = (123.0, 100.0)[i % 2]
            r.cmd(f'ch 901 "START" 145.495 offset=simplex mode=NFM txtone=88.5 power=low rxonly=off zone={z}')
            r.cmd(f'ch 902 "HOT" 446.475 offset=simplex mode=NFM txtone={tone} power=low rxonly=off zone={z}')
            assert r.pick_zone(st.ZONE)
            r.r.keys("OK")
            time.sleep(0.8)
            first = "446.47500" if a.parked else "145.49500"
            for _ in range(len(CH)):
                if r.card().get("freq") == first:
                    break
                r.r.keys("UP")
                time.sleep(0.4)
            start = r.card().get("freq")
            home = a.after and i % 2 == 0
            if a.after:
                r.cmd(f"set 0 1 7 4 {'Start' if home else 'Last hit'}")
            chip = 0 if home else 1  # VHF has the other chip
            want, wtone = ("145.49500", 88.5) if home else ("446.47500", tone)
            if not a.parked:
                r.scan(True)
            t0, since = time.time(), None
            while time.time() - t0 < 8 and not (since and time.time() - since > 0.4):
                c = r.card()
                since = (since or time.time()) if c.get("freq") == "446.47500" and c.get("rx") == "1" else None
            if not (fl.build_dry(fl.text(link.hello()[3:])[1]) and "On" in r.get("0 8 8 5")):
                raise SystemExit("Dry TX isn't on: nothing keyed")
            try:
                if a.after:
                    r.r.keys("SIDE2")
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 0]))
                t1, seen = time.time(), []
                while time.time() - t1 < 0.8:
                    seen.append((round(time.time() - t1, 2), reg(r, "30", chip), reg(r, "51", chip)))
                ui = r.ui()
                _, _, sub = max(seen, key=lambda x: x[2] & 0x8000)
                slot = r.cmd("slot").splitlines()[0]
            finally:
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
            time.sleep(0.8)
            why = [fl.why(s, rest) for t, _, s, rest in link.answers() if t == fl.KEY | 0x80 and s != 0]
            if i == 0 or why:
                print([(t, *(f"{x:04X}" for x in v)) for t, *v in seen], flush=True)
                print("\n".join(x[:170] for x in ui.splitlines() if not re.match("audio|decode|bar", x))[:900], "\n", slot, "\n", why, flush=True)
            keyed = re.search(r"^state .*keyed=(\S+)", ui, re.M).group(1)
            ok = start == first and since and keyed == "A" and want in slot and f"txtone={wtone}" in slot and bool(sub & 0x8000) and not r.scanning()
            bad += not ok
            print(f"{i + 1}: from {start}, stop {bool(since)}, keyed={keyed} {slot[:70]}, "
                  f"0x51 {sub:04X}, {'ok' if ok else 'BAD'}", flush=True)
            time.sleep(2)
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
        blade.close()
        if back:
            r.cmd(f"set 0 1 7 4 {back.split(': ', 1)[-1].split(' (')[0]}")
print("bad:", bad)
