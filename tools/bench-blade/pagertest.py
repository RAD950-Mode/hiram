"""Bench (DEC-7.2, DEC-23): N known POCSAG pages from the bladeRF to a radio in Pager mode; count what it logged.

  PORT=/dev/cu.usbserial-XXXX pagertest.py TAG --capcode N [--n 12] [--baud 1200] [--level -30] [--continuous]

Pages alternate long (108 characters: three batches, stored as two records) and short; capcodes N, N+1, ... (give
each run its own N, at most 2097151 with the pages, so the log's older records don't match). --continuous sends
them back to back after one preamble, as a busy network does (the case DEC-7.2 fixed); without it each page has its
own preamble, GAP s apart. Sent from the Xeon's bladeRF (bladetx.sh, FERRITE_XEON) on 439.9875 MHz, then the radio's
event log is read over the cable: a table and a JSON summary (sent, whole, cut, missing).

The radio: Pager mode on (0 4 2 2), 439.9875 MHz (0 4 2 3), the speed (0 4 2 5) as --baud, no capcode filter, Named
only off. The bladeRF only: never keys the radio. Level -30 dB is a strong signal on the bench (about 60 cm).
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import wave

import numpy as np

FER = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PY = sys.executable
PORT = os.environ.get("PORT", "auto")
D = tempfile.mkdtemp(prefix="pagertest-")
BODY = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 0123456789 "


def texts(tag, n):
    out = []
    for i in range(n):
        head = f"{tag}{i:02d} "
        out.append(head + (BODY * 2)[:104] if i % 2 == 0 else head + "SHORT")
    return out


def run(cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw).stdout


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("tag")
    ap.add_argument("--n", type=int, default=12)
    ap.add_argument("--baud", type=int, default=1200)
    ap.add_argument("--level", type=int, default=-30)
    ap.add_argument("--gap", type=float, default=2.0)
    ap.add_argument("--capcode", type=int, default=1234567)
    ap.add_argument("--continuous", action="store_true", help="one preamble, the pages back to back in batches (as a network sends)")
    a = ap.parse_args()
    ts = texts(a.tag, a.n)
    parts = []
    if a.continuous:
        src = open(f"{FER}/tools/bench-blade/pocsaggen.py").read().replace("\nmain()\n", "\n")
        g = {}
        exec(compile(src, "pocsaggen", "exec"), g)
        words = []
        for i, t in enumerate(ts):
            cap = a.capcode + i
            # the address goes in its frame (capcode % 8): idle words up to that frame's first word
            while len(words) % 16 != 2 * (cap & 7):
                words.append(g["IDLE"])
            words.append(g["codeword"]((cap >> 3) << 2 | 3))
            words += [g["codeword"](1 << 20 | m) for m in g["message_bits"](t, False)]
        while len(words) % 16:
            words.append(g["IDLE"])
        bits = [1, 0] * 288
        for b in range(0, len(words), 16):
            for w in [g["SYNC"]] + words[b:b + 16]:
                bits += [(w >> (31 - k)) & 1 for k in range(32)]
        spb = 48000 / a.baud
        one = -np.array(bits, float) * 2 + 1
        burst = one[(np.arange(int(len(bits) * spb)) / spb).astype(int)]
        parts = [(burst * 30000).astype(np.int16), np.zeros(48000, dtype=np.int16)]
        ts_iter = []
    else:
        ts_iter = list(enumerate(ts))
    for i, t in ts_iter:
        w = f"{D}/p{i}.wav"
        run([PY, f"{FER}/tools/bench-blade/pocsaggen.py", w, "--baud", str(a.baud), "--capcode", str(a.capcode + i), t])
        with wave.open(w) as f:
            parts.append(np.frombuffer(f.readframes(f.getnframes()), dtype=np.int16))
        parts.append(np.zeros(int(48000 * a.gap), dtype=np.int16))
    allw = f"{D}/all.wav"
    with wave.open(allw, "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(48000)
        f.writeframes(np.concatenate(parts).tobytes())
    iq = f"{D}/all.sc16"
    run([PY, f"{FER}/tools/bench-blade/fmgen.py", iq, "wav", allw], env={**os.environ, "DEV": "4500"})
    secs = sum(len(p) for p in parts) / 48000
    print(f"sending {a.n} pages at {a.baud} Bd, level {a.level} dB, {secs:.0f} s", flush=True)
    run([f"{FER}/tools/bench-blade/bladetx.sh", iq, "439.9875"], env={**os.environ, "TXVGA1": str(a.level)})
    log = run([PY, f"{FER}/tools/ferrite_link.py", PORT, "log", "80"])
    # records "#N ... id CAPCODE '' 'TEXT'": a long page's parts are records of their own (log_parts), oldest
    # first by N; joined per capcode
    recs = []
    for line in log.splitlines():
        m = re.match(r"#(\d+) .* id (\d+) '[^']*' '(.*)'$", line)
        if m:
            recs.append((int(m.group(1)), int(m.group(2)), m.group(3)))
    got = {}
    for n, cap, text in sorted(recs):
        i = cap - a.capcode
        if 0 <= i < a.n:
            got.setdefault(i, []).append(text)
    whole = cut = 0
    rows = []
    for i, t in enumerate(ts):
        g = got.get(i, [])
        best = "".join(g)
        ok = t in best
        state = "whole" if ok else ("cut" if g else "missing")
        whole += state == "whole"
        cut += state == "cut"
        rows.append((i, len(t), state, len(best), len(g)))
    for r in rows:
        print("  page %02d len %3d: %-7s (longest logged %3d, records %d)" % r)
    print(json.dumps({"tag": a.tag, "baud": a.baud, "level": a.level, "sent": a.n, "whole": whole, "cut": cut, "missing": a.n - whole - cut}))


if __name__ == "__main__":
    sys.exit(main())
