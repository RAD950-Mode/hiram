"""Timed calls and APRS packets for watchtorture.py, as one IQ file a case (run where the bladeRF is; needs numpy and
aprsgen.py beside it). Usage: watchgen.py OUTDIR < spec.json: {"secs": s, "cases": {name: [event, ...]}}; an event:
{"at": s, "off": Hz from the centre, "len": s} (a 1 kHz tone in FM) or {"at": s, "off": Hz, "call": "VA7XYZ"} (a packet:
200 ms of flags, a position)."""
import json
import os
import sys

import numpy as np

src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "aprsgen.py")).read().replace("\nmain()\n", "\n")
G = {"__name__": "aprsgen"}
exec(compile(src, "aprsgen", "exec"), G)
FS, AF = 1_000_000, G["AF"]
AMP = 600  # three at once fit in 2,047


def packet(call):
    body = G["addr"]("APZFER", 0, False) + G["addr"](call, 0, True) + b"\x03\xf0" + b"!4916.00N/12307.00W-bench"
    body += G["fcs"](body)
    bits, ones = [], 0
    for b in body:
        for i in range(8):
            bits.append((b >> i) & 1)
            ones = ones + 1 if bits[-1] else 0
            if ones == 5:
                bits.append(0)
                ones = 0
    a = G["afsk"](G["FLAG"] * 30 + bits + G["FLAG"] * 2)
    t = np.arange(int(len(a) * FS / AF)) / FS
    return np.interp(t, np.arange(len(a)) / AF, a) * G["DEV"]


def main():
    out, spec = sys.argv[1], json.load(sys.stdin)
    os.makedirs(out, exist_ok=True)
    n = int(spec["secs"] * FS)
    for name, events in spec["cases"].items():
        x = np.zeros(n, np.complex64)
        for e in events:
            if "call" in e:
                f = packet(e["call"])
            else:
                f = 1500 * np.sin(2 * np.pi * 1000 * np.arange(int(e["len"] * FS)) / FS)
            i = int(e["at"] * FS)
            f = f[: n - i] + e["off"]
            x[i:i + len(f)] += np.exp(2j * np.pi * np.cumsum(f) / FS)
        iq = np.empty(2 * n, np.int16)
        iq[0::2], iq[1::2] = (x.real * AMP).round(), (x.imag * AMP).round()
        iq.tofile(f"{out}/{name}.sc16")
    print(len(spec["cases"]), "files")


main()
