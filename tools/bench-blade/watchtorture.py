#!/usr/bin/env python3
"""Watch put through it: calls on A and B at once, then A, B and APRS on C, with A sitting on a VFO and with A scanning.
Every call has its own moment and slot, so what is missed is named, and packets are counted by callsign in the heard list.

    watchtorture.py PORT [--only WORD] [--out FILE.json]      # FERRITE_XEON, FERRITE_XEON_PY as scantest.py

All on 70 cm (the bladeRF's range), so A, B and C share one chip: the hardest case (WATCH-17). The radio only listens."""
import argparse
import json
import os
import random
import re
import subprocess
import time

import scantest as st

st.CENTRE = 432_600_000
A, B, APRS = 432.850, 432.225, 432.500
# (432.700 is the mirror of the APRS signal about the centre)
ZONE = [(901, "PLAIN", A, "mode=NFM")] + [(902 + i, f"Q{i}", 432.725 + 0.0125 * i, "mode=NFM") for i in range(7)]
SECS = 48


def plan(slots, length, gap, seed, aprs=False):
    """Calls in turn on `slots` (or on both at once: "AB"), `length` s each, `gap` s apart give or take 0.4 s."""
    r, t, ev, i = random.Random(seed), 1.5, [], 0
    while t + length + 2 < SECS:
        for s in slots[i % len(slots)]:
            ev.append({"at": round(t, 2), "slot": s, "len": length, "off": ({"A": A, "B": B}[s] * 1e6) - st.CENTRE})
        t += length + gap + r.uniform(-0.4, 0.4)
        i += 1
    if aprs:
        t, k = 1.0, 0
        while t + 1.5 < SECS:
            ev.append({"at": round(t, 2), "slot": "C", "call": f"VA7{chr(65 + seed)}{k:02}", "off": APRS * 1e6 - st.CENTRE})
            t += 2.6 + r.uniform(-0.6, 0.6)
            k += 1
    return ev


def cases():
    out = {}
    for aprs in (False, True):
        w = "abc" if aprs else "ab"
        base = 8 if aprs else 0
        out[f"{w}-turns-300ms"] = ("vfo", plan(["A", "B"], 0.3, 2.6, base, aprs))
        out[f"{w}-turns-600ms"] = ("vfo", plan(["A", "B"], 0.6, 2.6, base + 1, aprs))
        out[f"{w}-turns-1500ms"] = ("vfo", plan(["A", "B"], 1.5, 2.6, base + 2, aprs))
        out[f"{w}-together-1500ms"] = ("vfo", plan(["AB"], 1.5, 3.0, base + 3, aprs))
        out[f"{w}-scan-600ms"] = ("scan", plan(["A", "B"], 0.6, 3.6, base + 4, aprs))
        out[f"{w}-scan-1500ms"] = ("scan", plan(["A", "B"], 1.5, 3.6, base + 5, aprs))
        out[f"{w}-quiet"] = ("scan", [e for e in plan([""], 1, 3, base + 6, aprs)])
    return out


class Blade(st.Blade):
    def __init__(self, level, group):
        here = os.path.dirname(os.path.abspath(__file__))
        subprocess.run(["scp", "-q", f"{here}/watchgen.py", f"{here}/aprsgen.py", f"{st.HOST}:/tmp/"], check=True)
        self.spec = {"secs": SECS, "cases": {n: e for n, (_, e) in group.items() if e}}
        super().__init__(level, {n: (e, None) for n, (_, e) in group.items()})

    def make(self):
        subprocess.run(["ssh", st.HOST, f"{st.PY} /tmp/watchgen.py {self.DIR}"], input=json.dumps(self.spec), text=True, check=True)


def listen(radio, secs):
    """(seconds since the start, A's card, B's card), as fast as the link reads them."""
    t0, seen = time.time(), []
    while time.time() - t0 < secs:
        cards = {}
        for line in radio.ui().splitlines():
            m = re.match(r"card ([AB]) .*\brx=(\d)", line)
            f = re.search(r"\bfreq=(\S+)", line)
            if m:
                cards[m.group(1)] = m.group(2) == "1" and float(f.group(1))
        seen.append((time.time() - t0, cards))
    return seen


def heard_calls(radio):
    """Every callsign in the radio's heard list (its 50 newest)."""
    calls, n = [], None
    while n is None or len(calls) < n:
        r = radio.r.link.ok(st.ferrite_link.HEARD, bytes([len(calls)]))
        n, rest = r[0], r[1:]
        if not rest:
            break
        while rest:
            s, rest = st.ferrite_link.parse_station(rest)
            calls.append(s["call"].split("-")[0])
    return calls


def judge(events, seen, heard):
    r = {}
    for s in "AB":
        mhz, calls = {"A": A, "B": B}[s], [e for e in events if e["slot"] == s]
        opens = [t for t, c in seen if c.get(s)]
        near = lambda t, e: e["at"] - 0.6 <= t <= e["at"] + e["len"] + 1.0
        missed = [e["at"] for e in calls if not any(near(t, e) and abs((c.get(s) or 0) - mhz) < 0.001 for t, c in seen)]
        stray = [t for t in opens if not any(near(t, e) for e in calls)]
        r[s] = {"calls": len(calls), "caught": len(calls) - len(missed), "missed at": missed, "false opens": len(stray)}
    sent = [e["call"] for e in events if e["slot"] == "C"]
    got = [c for c in sent if c in heard]
    r["C"] = {"packets": len(sent), "heard": len(got)}
    r["together"] = sum(1 for _, c in seen if c.get("A") and c.get("B"))
    return r


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--only", default="")
    ap.add_argument("--level", type=int, default=-10)
    ap.add_argument("--out")
    a = ap.parse_args()
    group = {n: c for n, c in cases().items() if a.only in n}
    res = {}
    with st.bench(a.port, base=ZONE) as radio:
        blade = Blade(a.level, group)
        try:
            for how in ("scan", "vfo"):  # the scans first: slot A is on the zone
                if how == "vfo":
                    radio.scan(False)
                    radio.cmd(f"slot A vfo {A} nfm")
                radio.cmd(f"slot B vfo {B} nfm")
                for name, (h, events) in group.items():
                    if h != how:
                        continue
                    aprs = name.startswith("abc")
                    radio.cmd("set 0 5 3 " + ("On" if aprs else "Off"))
                    if aprs:
                        radio.cmd(f"set 0 5 4 {APRS}")
                    radio.cmd("set 0 1 1 " + ("A+B+C" if aprs else "A+B"))
                    radio.scan(False)
                    blade.stop()
                    if how == "scan":
                        radio.scan(True)
                    time.sleep(1)
                    blade.play(name)
                    seen = listen(radio, SECS - 1)
                    blade.stop()
                    heard = heard_calls(radio) if aprs else ()
                    res[name] = judge(events, seen, heard)
                    x = res[name]
                    print(f"{name:20}" + "".join(f"  {s} {x[s]['caught']}/{x[s]['calls']}" + (f" ({x[s]['false opens']} false)" if x[s]["false opens"] else "") for s in "AB")
                          + (f"  packets {x['C']['heard']}/{x['C']['packets']}" if aprs else "")
                          + "".join(f"  {s} missed at {x[s]['missed at']}" for s in "AB" if x[s]["missed at"]), flush=True)
        finally:
            blade.close()
    if a.out:
        json.dump(res, open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
