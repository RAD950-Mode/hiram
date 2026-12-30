#!/usr/bin/env python3
"""The scanner at its limits, counted, not judged by eye: how short a call it catches, how weak, how it does in a big zone,
with the watch on, in a crowd of wrong tones, and over a long soak. Run it on two builds to compare them.

    scantorture.py PORT [--only bursts,weak,crowd,big,soak] [--watch Off,A+B] [--soak SECONDS] [--out FILE.json]

A burst's own length is the clock (no timing over the link): a scan that always catches 0.2 s calls finds a call within
0.2 s. Set-up, signals and put-back as scantest.py's."""
import argparse
import json
import random
import time

import scantest as st

PERIOD = 6.0  # a call every 6 s: up to 3 s of it, then a carrier-drop resume waits 2 s (SCAN-20.2)
SECS = 60
# (not within 20 kHz of what the bladeRF sends as well, a sample rate, 1 MHz, above each call and its own centre)
GHOSTS = [st.CENTRE / 1e6 + 1.0] + [mhz + 1.0 for _, _, mhz, _ in st.CHANS]
FREE = [f for f in (round(444.1 + 0.0125 * i, 4) for i in range(120)) if all(abs(f - g) > 0.02 for g in GHOSTS)]
BIG = [(910 + i, f"FILL{i:02}", f, "mode=NFM") for i, f in enumerate(FREE[:80])]


def calls(on, db=0.0, tone=None, crowd=False):
    """Three calls, PERIOD apart, in one looping file, on three channels."""
    where = [("PLAIN", {}), ("T100", {"ctcss": 100.0}), ("D023N", {"dcs": "023N"})]
    if tone:
        where = [w for w in where if w[0] == tone] * 3
    sigs = [st.sig(n, db=db, on=on, period=3 * PERIOD, start=i * PERIOD, **kw) for i, (n, kw) in enumerate(where)]
    if crowd:  # steady carriers it must go past: no tone, the wrong tone, the wrong code
        sigs += [st.sig("T88", db=db, ctcss=100.0), st.sig("D047I", db=db, dcs="114N")]
    return sigs


def count(radio, secs, want):
    """Stops in `secs`: (on a wanted channel, on any other). A stop: 0.6 s on one channel (a hit holds 2 s and more)."""
    names = {f"{m:.5f}": n for _, n, m, _ in [*st.CHANS, *BIG]}
    t0, last, since, told, good, bad = time.time(), None, time.time(), False, 0, []
    while time.time() - t0 < secs:
        f = radio.card().get("freq")
        if not f:
            continue
        if f != last:
            last, since, told = f, time.time(), False
        elif not told and time.time() - since > 0.6:
            told = True
            n = names.get(f, f)
            if n in want:
                good += 1
            else:
                bad.append(n)
    return good, bad


def parked(radio, blade, name, secs):
    """The same calls with the radio sitting on their channel: how many open it. What a scan can be held to."""
    blade.stop()
    radio.scan(False)
    here = f"{next(m for _, n, m, _ in st.CHANS if n == 'PLAIN'):.5f}"
    for _ in range(100):
        if radio.card().get("freq") == here:
            break
        radio.r.keys("UP")
        time.sleep(0.4)
    blade.play(name)
    t0, was, n = time.time(), "0", 0
    while time.time() - t0 < secs:
        rx = radio.card().get("rx", was)
        n += was == "0" and rx == "1"
        was = rx
    return n


def run(radio, blade, name, secs, want):
    blade.stop()
    radio.scan(False)
    time.sleep(0.3)
    blade.play(name)
    radio.scan(True)
    assert radio.card().get("scan") == "1", f"{name}: not scanning"
    return count(radio, secs, want)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--only", default="bursts,weak,crowd,big,soak")
    ap.add_argument("--watch", default="Off,A+B")
    ap.add_argument("--soak", type=int, default=300)
    ap.add_argument("--level", type=int, default=-14)
    ap.add_argument("--out")
    a = ap.parse_args()
    parts, res = a.only.split(","), []
    cases = {}
    if "bursts" in parts:
        cases |= {f"bursts-{ms}ms": (calls(ms / 1000), None) for ms in (80, 150, 250, 400, 700)}
    if "weak" in parts:
        cases |= {f"weak-{-db}dB": (calls(1.0, db, "PLAIN"), None) for db in (0, -3, -6, -9)}
    if "crowd" in parts:
        cases |= {f"crowd-{ms}ms": (calls(ms / 1000, crowd=True), None) for ms in (400, 1000, 2000)}
    big = {f"big-{ms}ms": (calls(ms / 1000), None) for ms in (700, 1500, 3000)} if "big" in parts else {}
    soak = {f"soak-{i}": (calls(random.Random(i).choice((0.3, 0.6, 1.2)), random.Random(i).choice((0, -6, -12)),
                                crowd=i % 2 == 1), None) for i in range(6)} if "soak" in parts else {}
    quiet = {"soak-quiet": ([], None)} if soak else {}
    want = {"PLAIN", "T100", "D023N"}

    def note(kind, w, name, secs, good, bad):
        due = 0 if name == "soak-quiet" else int(secs / PERIOD)
        res.append({"kind": kind, "watch": w, "case": name, "caught": good, "calls": due, "wrong": bad})
        print(f"{w:5} {name:16} caught {good:3} of {due:3}" + (f"  WRONG STOPS {bad}" if bad else ""), flush=True)

    for extra, group in (((), {**cases, **soak, **quiet}), (BIG, big)):
        if not group:
            continue
        with st.bench(a.port, extra) as radio:
            blade = st.Blade(a.level, group, 3 * PERIOD)
            try:
                for w in a.watch.split(","):
                    radio.cmd(f"set 0 1 1 {w}")
                    for name in group:
                        if name.startswith("weak"):
                            print(f"{w:5} {name:16} parked there it opened for {parked(radio, blade, name, SECS)} of {int(SECS / PERIOD)}", flush=True)
                        if not name.startswith("soak"):
                            note("limit", w, name, SECS, *run(radio, blade, name, SECS, want))
                    t, k = time.time(), 0
                    while soak and time.time() - t < a.soak:
                        name = [*soak, *quiet][k % (len(soak) + 1)]
                        k += 1
                        note("soak", w, name, 24, *run(radio, blade, name, 24, want))
            finally:
                blade.close()
    if a.out:
        json.dump(res, open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
