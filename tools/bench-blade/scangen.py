"""Signals for scantest.py, made on the machine with the bladeRF (needs numpy): one looping file per case, 1 MS/s, each
signal at its offset from the centre frequency. Usage: scangen.py OUTDIR [SECONDS] < cases.json ({name: [signal, ...]}; a signal:
{"off": Hz, "db": level, "mod": "fm" | "am" | "cw", "tone": Hz audio or null, "ctcss": Hz or null, "dcs": "023N" or null,
"fade": Hz (a moving station), "on": s, "period": s, "start": s the burst starts in its period, "late": s the tone starts after})."""
import json
import os
import sys

import numpy as np

FS = 1_000_000


def dcs_bits(code):
    """The 23-bit DCS word, first sent bit first: 9 code bits and 100, low bit first, then the Golay (23,12) check."""
    d = 0x800 | int(code[:3], 8)
    word = next(w for w in ((p << 12 | d) for p in range(2048)) if golay_ok(w))
    b = [(word >> i) & 1 for i in range(23)]
    return [1 - x for x in b] if code[3] == "I" else b


def golay_ok(w):
    r = 0
    for i in range(23):  # divided low bit first by x^11+x^9+x^7+x^6+x^5+x+1
        r = r << 1 | (w >> i & 1)
        if r & 0x800:
            r ^= 0xAE3
    return r == 0


def signal(s, n):
    t = np.arange(n) / FS
    a = 10 ** (s.get("db", 0) / 20)
    late = t >= s.get("late", 0)
    tone, mod = s.get("tone"), s.get("mod", "fm")
    f = np.full(n, float(s["off"]))
    if mod == "fm":
        if tone:
            f += 1500 * np.sin(2 * np.pi * tone * t)
        if s.get("ctcss"):
            f += 350 * np.sin(2 * np.pi * s["ctcss"] * t) * late
        if s.get("dcs"):
            bits = np.array(dcs_bits(s["dcs"])) * 2 - 1
            f += 350 * bits[(t * 134.4).astype(int) % 23] * late
    ph = 2 * np.pi * np.cumsum(f) / FS
    if mod == "am":
        a = a * (1 + 0.8 * np.sin(2 * np.pi * (tone or 1000) * t)) / 1.8
    if s.get("on"):
        a = a * (((t - s.get("start", 0)) % s["period"]) < s["on"])
    if s.get("fade"):  # Rayleigh fading, this many Hz at the most: 1.5 walking, 15 driving at 446 MHz
        rng = np.random.default_rng(7)
        k = np.arange(16)
        w = s["fade"] * np.cos(2 * np.pi * (k + rng.random(16)) / 16)
        g = np.zeros(n, complex)
        for wi, p in zip(w, rng.random(16) * 2 * np.pi):
            g += np.exp(1j * (2 * np.pi * wi * t + p))
        a = a * np.minimum(np.abs(g) / 4, 2.5) / 2.5
    return a * np.exp(1j * ph)


def main():
    out, cases = sys.argv[1], json.load(sys.stdin)
    secs = float(sys.argv[2]) if len(sys.argv) > 2 else 3
    assert dcs_bits("023N") == [(0x763813 >> i) & 1 for i in range(23)], "D023N is 0x763813"
    os.makedirs(out, exist_ok=True)
    for name, sigs in cases.items():
        x = sum(signal(s, int(secs * FS)) for s in sigs)
        x = x / max(1.0, len(sigs)) * 1400
        iq = np.empty(2 * len(x), np.int16)
        iq[0::2], iq[1::2] = x.real.round(), x.imag.round()
        iq.tofile(f"{out}/{name}.sc16")
    print(len(cases), "files")


main()
