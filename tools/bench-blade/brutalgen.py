"""scanbrutal.py's signals, made a second at a time where the bladeRF is (needs numpy). Usage: brutalgen.py OUTDIR < spec.json:
{"secs": s, "cases": {name: [signal, ...]}}; a signal: {"off": Hz, "db": level, "ctcss": Hz or null, "bursts": [[at, length], ...]
or null for a steady one, "fade": [every s, for s] or null: the carrier gone that often, as a car's behind buildings;
"gap": the same, the tone alone gone; "late": s the tone starts after its call}."""
import json
import os
import sys

import numpy as np

FS = 1_000_000


def main():
    out, spec = sys.argv[1], json.load(sys.stdin)
    os.makedirs(out, exist_ok=True)
    for name, sigs in spec["cases"].items():
        # calls never overlap each other: one share of the converter between them, one for each steady carrier
        share = 1400 / max(1, sum(s["bursts"] is None for s in sigs) + any(s["bursts"] is not None for s in sigs))
        with open(f"{out}/{name}.sc16", "wb") as f:
            for k in range(int(spec["secs"])):
                t = k + np.arange(FS) / FS
                x = np.zeros(FS, np.complex128)
                for s in sigs:
                    b = s["bursts"]
                    if b is None:
                        gate = 1.0
                    else:
                        if not any(at < k + 1 and at + n > k for at, n in b):
                            continue
                        gate = np.zeros(FS)
                        for at, n in b:
                            gate[(t >= at) & (t < at + n)] = 1
                    if s.get("fade"):
                        gate = gate * ((t % s["fade"][0]) >= s["fade"][1])
                    # FM of steady tones, its phase in closed form: 1 kHz at 1.5 kHz deviation, the sub-tone at 350 Hz
                    ph = 2 * np.pi * ((s["off"] * t) % 1) - 1.5 * np.cos(2 * np.pi * 1000 * t)
                    if s.get("ctcss"):
                        on, u = 1.0, t - 0.25 / s["ctcss"]  # the tone comes and goes where its phase is 0: no click
                        if s.get("gap"):
                            on = (u % s["gap"][0]) >= s["gap"][1]
                        if s.get("late"):
                            on = on * sum((u >= at + s["late"]) & (u < at + n) for at, n in s["bursts"])
                        ph -= on * 350 / s["ctcss"] * np.cos(2 * np.pi * s["ctcss"] * t)
                    x += gate * 10 ** (s.get("db", 0) / 20) * np.exp(1j * ph)
                iq = np.empty(2 * FS, np.int16)
                iq[0::2], iq[1::2] = (x.real * share).round().clip(-2047, 2047), (x.imag * share).round().clip(-2047, 2047)
                iq.tofile(f)
    print(len(spec["cases"]), "files")


main()
