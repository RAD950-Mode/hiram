#!/usr/bin/env python3
"""The scan where it hurts: tests in one zone of 76 channels, every call timed, so each says how many were caught, how
soon, and whether the scan then stayed to the end.

  quickdraw  a 3 s call on any of 36 channels, at any moment: how long until it is heard (median, worst)
  tarpit     six busy repeaters with the wrong tone or none, always on, each worth a wait for a tone: calls among them
  bigmouth   a loud station between two channels all the time: no stop beside it, and a call 8 dB down (near the squelch's edge) three channels off
  picket     a mobile's signal fluttering, gone 60 ms four times a second: caught, and never left in mid-call
  pingpong   a conversation, 0.8 s overs with 1 s between, another in its gaps: every over of the one it finds first heard
  masher     quickdraw with someone in the menus the whole time
  stutter-N  calls whose tone drops out for N ms once a second (a worn encoder): found and kept (what is heard: tonehold.py)
  latetone   a tone that starts 0.4 s after its carrier
  meltdown   the tarpit, the big mouth and fluttering calls at once

    scanbrutal.py PORT [--only quickdraw,...] [--watch Off,A+B] [--out FILE.json]

Set-up and put-back as scantest.py's; the radio only listens. The same seeds every run, so two builds get the same calls."""
import argparse
import json
import os
import random
import re
import statistics
import subprocess
import time

import scantest as st

SECS = 60
STEP = 12_500
# Calls below the centre on odd steps, toned channels above it on even ones: the bladeRF's faint image of one, about the
# centre, never lands on another. 40 more that are always empty, for the scan to get through: out of reach of its image a
# sample rate (1 MHz) up, which a scan does find.
PLAIN = {f"G{i:02}": -STEP * (2 * i + 1) for i in range(1, 19)}
TONED = {f"T{i:02}": STEP * (2 * i + 2) for i in range(1, 19)}
AT = PLAIN | TONED
MHZ = {n: round((st.CENTRE + o) / 1e6, 4) for n, o in AT.items()} | {f"FILL{i:02}": round(446.5 + 0.0125 * i, 4) for i in range(40)}
ZONE = [(901 + i, n, m, "mode=NFM" + (" rxtone=100.0" if n in TONED else "")) for i, (n, m) in enumerate(MHZ.items())]
NAME = {f"{m:.5f}": n for n, m in MHZ.items()}
DECOYS = ["T03", "T05", "T08", "T10", "T13", "T16"]


def calls(seed, length, among, gap=2.6, fade=None, db=0.0):
    """Calls one after another at uneven times, each on any of `among`: a carrier-drop resume (2 s) fits between."""
    r, t, sigs, due = random.Random(seed), 1.5, {}, []
    while t + length < SECS - 1:
        n = r.choice(among)
        sigs.setdefault(n, []).append([round(t, 2), length])
        due.append((round(t, 2), length, n))
        t += length + gap + r.uniform(0, 1.2)
    return [{"off": AT[n], "db": db, "ctcss": 100.0 if n in TONED else None, "bursts": b, "fade": fade} for n, b in sigs.items()], due


def steady(names, tones, db=0.0):
    return [{"off": AT[n] if isinstance(n, str) else n, "db": db, "ctcss": t, "bursts": None} for n, t in zip(names, tones)]


def cases():
    free = [n for n in TONED if n not in DECOYS]
    pit = steady(DECOYS, [88.5, None, 123.0, 151.4, None, 91.5])
    mouth = steady([AT["G06"] + STEP], [None])
    s, due = {}, {}

    def put(name, sigs, d):
        s[name], due[name] = sigs, d

    c, d = calls(1, 3.0, list(AT))
    put("quickdraw", c, d)
    c, d = calls(2, 3.0, free)
    put("tarpit", pit + c, d)
    c, d = calls(3, 2.0, ["G08", "G04"], db=-8)
    put("bigmouth", mouth + c, d)
    c, d = calls(4, 2.5, list(AT), fade=[0.25, 0.06])
    put("picket", c, d)
    overs = [[round(1.5 + 1.8 * i, 2), 0.8] for i in range(31)]
    other = [[round(a + 0.9, 2), 0.7] for a, _ in overs]
    put("pingpong", [{"off": AT["G09"], "ctcss": None, "bursts": overs}, {"off": AT["T12"], "ctcss": 100.0, "bursts": other}],
        [(a, n, "G09") for a, n in overs])
    c, d = calls(5, 3.0, list(AT))
    put("masher", c, d)
    for ms in (50, 100, 200, 400):
        c, d = calls(7, 3.0, list(TONED))
        put(f"stutter-{ms}", [x | {"gap": [1.0, ms / 1000]} for x in c], d)
    c, d = calls(8, 3.0, list(TONED))
    put("latetone", [x | {"late": 0.4} for x in c], d)
    c, d = calls(6, 3.0, free, fade=[0.25, 0.04])
    put("meltdown", pit + mouth + c, d)
    return s, due


class Blade(st.Blade):
    def __init__(self, level, sigs):
        super().__init__(level, {n: (x, None) for n, x in sigs.items()})

    def make(self):
        subprocess.run(["scp", "-q", os.path.join(st.HERE, "brutalgen.py"), f"{st.HOST}:/tmp/scangen.py"], check=True)
        spec = json.dumps({"secs": SECS, "cases": {n: x for n, (x, _) in self.cases.items()}})
        subprocess.run(["ssh", st.HOST, f"{st.PY} /tmp/scangen.py {self.DIR}"], input=spec, text=True, check=True)


def mash(radio, seen, t0, secs):
    """Menus in and out between the readings, never a key that ends the scan or transmits."""
    i = 0
    while time.time() - t0 < secs:
        radio.r.keys(["MENU", "DOWN", "DOWN", "BACK"][i % 4])
        i += 1
        look(radio, seen, t0)


def look(radio, seen, t0):
    c = radio.card()
    if c.get("freq"):
        seen.append((time.time() - t0, NAME.get(c["freq"], c["freq"]), c.get("rx") == "1"))


def speed(radio, secs=6):
    """Channels a second over the zone with nothing on, from the radio's own count of its steps."""
    def steps():
        return int(re.search(r"steps: A (\d+)", radio.cmd("bk turns")).group(1))
    radio.scan(True)
    time.sleep(1)
    n, t = steps(), time.time()
    time.sleep(secs)
    n, t = steps() - n, time.time() - t
    return n / t


def score(name, seen, due):
    """Each call: caught (the squelch open on its channel while it is on), how soon, how much of the rest was kept."""
    late, kept, missed = [], [], []
    if name == "pingpong":  # both keep the scan (their gaps are shorter than its wait): held to the one it found first
        first = next(((t, f) for t, f, rx in seen if rx and f in ("G09", "T12")), (0, "G09"))
        due = [(at + (0.9 if first[1] == "T12" else 0), 0.7, first[1]) for at, *_ in due]
        due = [d for d in due if d[0] >= first[0] - 0.1 and d[0] < SECS - 2]
    for at, n, ch in due:
        got = [t for t, f, rx in seen if f == ch and rx and at - 0.2 <= t <= at + n + 0.3]
        if not got:
            missed.append((at, ch))
            continue
        late.append(max(0.0, got[0] - at))
        rest = [f == ch for t, f, _ in seen if got[0] <= t <= at + n]
        kept.append(sum(rest) / max(1, len(rest)))
    right, wrong, run = {(ch) for *_, ch in due} , [], (None, 0, False)
    for t, f, rx in seen:
        if f != run[0]:
            run = (f, t, False)
        elif rx and f not in right and not run[2] and t - run[1] > 0.6:
            wrong.append((round(t, 1), f))
            run = (f, run[1], True)
    return {"case": name, "caught": len(late), "calls": len(due), "median_s": round(statistics.median(late), 2) if late else None,
            "worst_s": round(max(late), 2) if late else None, "left_early": sum(k < 0.9 for k in kept), "wrong": wrong, "missed": missed}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--only")
    ap.add_argument("--watch", default="Off,A+B")
    ap.add_argument("--level", type=int, default=-6)
    ap.add_argument("--out")
    a = ap.parse_args()
    sigs, due = cases()
    if a.only:
        sigs = {n: s for n, s in sigs.items() if n in a.only.split(",")}
    res = []
    with st.bench(a.port, base=ZONE) as radio:
        blade = Blade(a.level, sigs)
        try:
            for w in a.watch.split(","):
                radio.cmd(f"set 0 1 1 {w}")
                blade.stop()
                res.append({"watch": w, "case": "speed", "channels_s": round(speed(radio), 1)})
                print(f"{w:4} speed      {res[-1]['channels_s']} channels a second, {len(ZONE)} in the zone", flush=True)
                for name in sigs:
                    blade.stop()
                    radio.scan(False)
                    radio.scan(True)
                    blade.play(name)
                    t0, seen = time.time() - 0.5, []
                    if name == "masher":
                        mash(radio, seen, t0, SECS - 1)
                        radio.r.keys("BACK:long")
                    while time.time() - t0 < SECS - 1:
                        look(radio, seen, t0)
                    r = {"watch": w, **score(name, seen, due[name])}
                    res.append(r)
                    print(f"{w:4} {name:10} caught {r['caught']:2}/{r['calls']:2}  median {r['median_s']} s, worst {r['worst_s']} s, left early {r['left_early']}"
                          + (f"  WRONG {r['wrong'][:6]}" if r["wrong"] else "") + (f"  missed {r['missed']}" if r["missed"] else ""), flush=True)
        finally:
            blade.close()
    if a.out:
        json.dump(res, open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
