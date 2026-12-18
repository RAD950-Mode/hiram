"""Bench (APRS-21.5): N APRS stations, one short transmission each, GAP ms apart, from the bladeRF; count those heard.

  PORT=/dev/cu.usbserial-XXXX aprstest.py TAG [--n 12] [--gap 150] [--txd 200] [--level -30] [--mhz 432.5]

Each transmission: TXD ms of flags, a position frame from a callsign of its own (VA7<TAG><nn>: one letter per run,
so the heard list's older stations don't match), two flags; GAP ms of no carrier between, as a busy channel or a
digipeater's copy right behind. The radio: APRS mode on (0 5 3) on MHZ (0 5 4; the bladeRF x40 sends from 300 MHz,
so 70 cm, APRS-15.4), beacons and the digipeater off (it only listens: positions, no messages, so no acks). Sent
from the Xeon's bladeRF (bladetx.sh, FERRITE_XEON), then the heard list is read over the cable. --send-only skips
the read (to record the decoder's samples with `ferrite_link.py PORT audio 14 F.wav --raw 16000` meanwhile).
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile

import numpy as np

FER = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PY = sys.executable
PORT = os.environ.get("PORT", "auto")
D = tempfile.mkdtemp(prefix="aprstest-")

src = open(f"{FER}/tools/bench-blade/aprsgen.py").read().replace("\nmain()\n", "\n")
g = {"__name__": "aprsgen"}
exec(compile(src, "aprsgen", "exec"), g)


def frame_bits(call, text):
    body = g["addr"]("APZFER", 0, False) + g["addr"](call, 0, True) + b"\x03\xf0" + text.encode()
    body += g["fcs"](body)
    out, ones = [], 0
    for b in body:
        for i in range(8):
            bit = (b >> i) & 1
            out.append(bit)
            ones = ones + 1 if bit else 0
            if ones == 5:
                out.append(0)
                ones = 0
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("tag")
    ap.add_argument("--n", type=int, default=12)
    ap.add_argument("--gap", type=float, default=150)
    ap.add_argument("--txd", type=float, default=200)
    ap.add_argument("--level", type=int, default=-30)
    ap.add_argument("--mhz", type=float, default=432.5)
    ap.add_argument("--send-only", action="store_true")
    a = ap.parse_args()
    AF, FS, SHIFT, DEV = g["AF"], g["FS"], g["SHIFT"], g["DEV"]
    calls = [f"VA7{a.tag.upper()}{i:02d}"[:6] for i in range(a.n)]
    q = np.zeros(int(0.3 * AF))
    parts, keyed = [q], [np.zeros_like(q)]
    for i, c in enumerate(calls):
        n = max(1, round(a.txd / 1000 * 1200 / 8))
        bits = g["FLAG"] * n + frame_bits(c, f"!4916.00N/12307.00W-bench {a.tag}{i:02d}") + g["FLAG"] * 2
        t = g["afsk"](bits)
        gp = np.zeros(int(a.gap / 1000 * AF))
        parts += [t, gp]
        keyed += [np.ones_like(t), np.zeros_like(gp)]
    parts.append(q)
    keyed.append(np.zeros_like(q))
    fd, on = np.concatenate(parts) * DEV, np.concatenate(keyed)
    tt = np.arange(int(len(fd) * FS / AF)) / FS
    s = np.arange(len(fd)) / AF
    fi = np.interp(tt, s, fd) + SHIFT
    amp = np.interp(tt, s, on) > 0.5
    ph = 2 * np.pi * np.cumsum(fi) / FS
    iq = np.empty(2 * len(ph), np.int16)
    iq[0::2] = (np.sin(ph) * 1500 * amp).astype(np.int16)
    iq[1::2] = (np.cos(ph) * 1500 * amp).astype(np.int16)
    out = f"{D}/aprs.sc16"
    iq.tofile(out)
    print(f"sending {a.n} stations, {len(ph) / FS:.1f} s, gap {a.gap:.0f} ms, TXD {a.txd:.0f} ms, level {a.level}", flush=True)
    subprocess.run([f"{FER}/tools/bench-blade/bladetx.sh", out, str(a.mhz)], check=True, capture_output=True,
                   env={**os.environ, "TXVGA1": str(a.level)})
    if a.send_only:
        return
    heard = subprocess.run([PY, f"{FER}/tools/ferrite_link.py", PORT, "heard"], check=True, capture_output=True, text=True).stdout
    got = [c for c in calls if c in heard.upper()]
    print(json.dumps({"tag": a.tag, "sent": a.n, "heard": len(got), "missing": [c for c in calls if c not in got]}))


if __name__ == "__main__":
    sys.exit(main())
