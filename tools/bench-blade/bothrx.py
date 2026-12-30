#!/usr/bin/env python3
"""Does opening both bands' receive paths cost sensitivity (SAFE-24, decision 114)? Slot A parked on each band, the same chip
read with one path open and with both, turn about: the empty channel, then a steady carrier (70 cm: the bladeRF at five levels;
2 m: a second Ferrite radio with Dry TX on, drycall.py).

    bothrx.py PORT [--caller usb:]        # FERRITE_XEON(_PY) as scantest.py; a bench build"""
import argparse
import re
import statistics
import time

import mixedtorture as m
import scantest as st

UHF, VHF = 443.2, m.V2M


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--caller")
    a = ap.parse_args()
    r = st.Radio(st.ferrite_link.resolve_port(a.port, cable_only=True))
    before = {p: r.get(p) for p in ("0 1 1", "0 5 3", "0 7 7 2", "0 7 7 1")}
    slot = r.cmd("slot").splitlines()[0]

    def reg(chip, n):
        return int(re.search(r"= 0x([0-9A-Fa-f]+)", r.cmd(f"bk {chip} {n}")).group(1), 16)

    def read(chip, n=8):
        """(level dBm, noise) medians."""
        v = [(reg(chip, 67) & 0x1FF, reg(chip, 65) & 0x7F) for _ in range(n)]
        return statistics.median(x / 2 - 160 for x, _ in v), statistics.median(z for _, z in v)

    def compare(what, chip, rounds=3, n=8):
        got = {"one": [], "both": []}
        for _ in range(rounds):
            for how in (got if len(got['one']) % 2 == 0 else reversed(got)):  # each first in turn
                r.cmd(f"rx {how}")
                time.sleep(0.15)
                got[how].append(read(chip, n))
        lv, z = ({h: statistics.median(x[i] for x in got[h]) for h in got} for i in (0, 1))
        print(f"{what:28} one path {lv['one']:7.1f} dBm noise {z['one']:3.0f} | both {lv['both']:7.1f} dBm noise {z['both']:3.0f} | {lv['both'] - lv['one']:+.1f} dB", flush=True)

    try:
        for p in before:
            r.cmd(f"set {p} Off")
        r.cmd("slot A active")
        r.cmd(f"slot A vfo {VHF} nfm")
        time.sleep(0.5)
        compare("2 m, empty", 0)
        if a.caller:
            c = m.Caller(a.caller, [{"at": 1, "len": 3.0}])
            while time.time() - c.go < 1.4:
                time.sleep(0.02)
            compare("2 m, a carrier", 0, 1, 4)
            c.end()
        r.cmd(f"slot A vfo {UHF} nfm")
        time.sleep(0.5)
        compare("70 cm, empty", 1)
        blade = st.Blade(-10, {"c": ([st.sig("PLAIN")], None)})
        try:
            blade.play("c")
            time.sleep(2)  # the transmitter settled, or the first path read looks better than the second
            for level in (-4, -7, -10, -13, -16):
                blade.say(f"set txvga1 {level}")
                time.sleep(1.5)
                compare(f"70 cm, a carrier at {level}", 1, 6)
        finally:
            blade.close()
    finally:
        r.cmd("rx one")
        x = re.match(r"A\*?\s+vfo\s+(\S+)\s*mode=(\S+)", slot)
        r.cmd(f"slot A vfo {x.group(1)} {x.group(2).lower()}")
        for p, v in before.items():
            r.cmd(f"set {p} {v}")


main()
