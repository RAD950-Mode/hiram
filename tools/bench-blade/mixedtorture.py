#!/usr/bin/env python3
"""VHF and UHF together, so the scan and the watch swap between the radio's two receiver chips all the time.

    mixedtorture.py PORT [--only find,past,scan,watch] [--wx MHZ] [--out FILE.json]   # FERRITE_XEON(_PY) as scantest.py

Timed calls are on 70 cm unless said (the bladeRF starts at 300 MHz; amateur bands only). VHF is what is really on the air: a weather
radio station's steady carrier (found first, or --wx) and live APRS on 144.390. Nothing but `both` sends on VHF.
  find   from a UHF start, the scan stops on the weather station, ten times
  past   the weather channel set to a tone it doesn't send: the scan goes past it and still catches UHF calls
  scan   four VHF and four UHF channels in turn, calls on UHF, the watch Off, A+B (B on 2 m) and A+B+C (APRS on 144.390)
  both   calls on 2 m too, from a second Ferrite radio beside this one with Dry TX on (--caller, its port on the ssh host:
         drycall.py): A on 70 cm and B on 2 m, with and without APRS, and A scanning both bands,
         with nothing else listened to also with Dual scan (SCAN-30) off and on
  watch  no scan: calls on A alone with B on 2 m, and on A and B with APRS on 144.390 (the everyday set-up)"""
import argparse
import json
import random
import subprocess
import threading
import time

import scantest as st
import scantorture as sc
import watchtorture as wt

WATCH_CENTRE, st.CENTRE = st.CENTRE, 443_600_000  # each test's own (watchtorture sets it for itself)

WX = [162.400, 162.425, 162.450, 162.475, 162.500, 162.525, 162.550]
VHF = ["145.495", "146.415", "147.585", "144.895"]
UHF = [("PLAIN", ""), ("T100", " rxtone=100.0"), ("D023N", " rxtone=D023N"), ("T88", " rxtone=88.5")]
MHZ = {n: m for _, n, m, _ in st.CHANS}


def zone(wx=None, tone=""):
    """VHF, UHF, VHF, UHF...: a chip swap at every step; then the weather channel."""
    z = []
    for i, (v, (u, t)) in enumerate(zip(VHF, UHF)):
        z += [(901 + 2 * i, f"V{i}", float(v), "mode=NFM"), (902 + 2 * i, u, MHZ[u], "mode=NFM" + t)]
    return z + ([(909, "WX", wx, "mode=NFM" + tone)] if wx else [])


def strongest_wx(radio):
    """The weather frequency that opens the squelch best: (MHz, times open of 12), or None."""
    best = None
    for f in WX:
        radio.cmd(f"slot A vfo {f:.3f} nfm")
        time.sleep(0.6)
        c = [radio.card() for _ in range(12)]
        n = sum(x.get("rx") == "1" for x in c)
        print(f"  weather {f:.3f}: open {n}/12, {c[-1].get('s')}", flush=True)
        if best is None or n > best[1]:
            best = (f, n)
    return best if best[1] >= 11 else None


V2M = 145.495


class Caller:
    """drycall.py on the ssh host: its calls start at "go"."""

    def __init__(self, port, events, check=False):
        spec = ",".join(f"{e['at']}:{e['len']}" for e in events)
        self.p = subprocess.Popen(["ssh", st.HOST, f"cd /tmp/drycall && {st.PY} tools/bench-blade/drycall.py {port} --mhz {V2M} --calls {spec}"
                                   + (" --check" if check else "")], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.said, self.go = [], None
        for line in self.p.stdout:
            self.said.append(line.strip())
            if line.strip() == "go":
                self.go = time.time()
                break
        if self.go is None:
            raise RuntimeError(f"the caller didn't start: {self.said[-3:]}")
        threading.Thread(target=lambda: self.said.extend(x.strip() for x in self.p.stdout), daemon=True).start()

    def end(self):
        self.p.wait(40)
        time.sleep(0.3)
        bad = [x for x in self.said if "REFUSED" in x or "not safe" in x or "Error" in x]
        if bad:
            print("  caller:", bad, flush=True)


def both(port, caller, note, match="", level=-10):
    """Calls on 2 m and 70 cm, turn about and apart, each at its own time."""
    def timed(length, gap, seed, uhf):
        r, t, ev, i = random.Random(seed), 2.0, [], 0
        while t + length + 2 < wt.SECS:
            ev.append({"at": round(t, 2), "len": length, "mhz": uhf if i % 2 else V2M})
            t += length + gap + r.uniform(-0.3, 0.3)
            i += 1
        return ev

    st.CENTRE = WATCH_CENTRE
    zone2 = [(901 + i, n, m, "mode=NFM") for i, (n, m) in enumerate(
        [("V0", V2M), ("PLAIN", wt.A), ("V1", 146.415), ("U1", 432.725), ("V2", 147.585), ("U2", 432.7375), ("V3", 144.895), ("U3", 432.75)])]
    cases = {}
    for ms, seed in ((300, 42), (600, 40), (1500, 41)):
        ev = timed(ms / 1000, 3.0, seed, wt.A)
        for how in ("watch", "watch+aprs", "scan", "scan+aprs", "scan-alone", "scan-dual"):
            cases[f"{how}-{ms}ms"] = (how, ev)
    cases = {n: c for n, c in cases.items() if match in n}
    with st.bench(port, base=zone2) as radio:
        spec = {n: ("", [{"at": e["at"], "len": e["len"], "off": e["mhz"] * 1e6 - st.CENTRE} for e in ev if e["mhz"] > 300]) for n, (_, ev) in cases.items()}
        dual = radio.get("0 1 6")
        blade = wt.Blade(level, spec)
        try:
            for name, (how, ev) in sorted(cases.items(), key=lambda c: "scan" not in c[1][0]):  # the scans first: A is on the zone
                aprs, scan = "aprs" in how, "scan" in how
                radio.scan(False)
                radio.cmd("set 0 5 3 " + ("On" if aprs else "Off"))
                radio.cmd("slot B vfo " + ("446.0" if scan else f"{V2M}") + " nfm")
                if not scan:
                    radio.cmd(f"slot A vfo {wt.A} nfm")
                alone = how in ("scan-alone", "scan-dual")  # nothing else listened to: what Dual scan needs (SCAN-30.3)
                radio.cmd("set 0 1 1 " + ("A+B+C" if aprs else "Off" if alone else "A+B"))
                radio.cmd("set 0 1 6 " + ("On" if how == "scan-dual" else "Off"))
                time.sleep(0.5)
                who = Caller(caller, [e for e in ev if e["mhz"] < 300])
                if scan:
                    radio.scan(True)
                blade.play(name)
                late = time.time() - who.go  # the 70 cm calls run this much behind the 2 m ones
                seen = wt.listen(radio, wt.SECS - 1)
                blade.stop()
                who.end()
                got = {V2M: [], wt.A: []}
                for e in ev:
                    at = e["at"] - (late if e["mhz"] < 300 else 0)
                    if at < 0:
                        continue
                    slot = "A" if scan or e["mhz"] > 300 else "B"
                    ok = any(abs((c.get(slot) or 0) - e["mhz"]) < 0.001 for t, c in seen if at - 0.6 <= t <= at + e["len"] + 1.0)
                    got[e["mhz"]].append((ok, round(at, 1)))
                note(test="both", case=name, vhf=f"{sum(o for o, _ in got[V2M])}/{len(got[V2M])}", uhf=f"{sum(o for o, _ in got[wt.A])}/{len(got[wt.A])}",
                     missed={"vhf": [a for o, a in got[V2M] if not o], "uhf": [a for o, a in got[wt.A] if not o]})
        finally:
            blade.close()
            radio.cmd(f"set 0 1 6 {dual}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--only", default="find,past,scan,watch")
    ap.add_argument("--wx", type=float)
    ap.add_argument("--match", default="", help="only `both`'s cases with this in their name")
    ap.add_argument("--caller", help="the second radio's port on the ssh host (usb: or a tty), for `both`")
    ap.add_argument("--level", type=int, default=-10)
    ap.add_argument("--out")
    a = ap.parse_args()
    parts, res = a.only.split(","), []

    def note(**k):
        res.append(k)
        print("  ".join(f"{x} {y}" for x, y in k.items()), flush=True)

    wx = a.wx
    if not wx and {"find", "past"} & set(parts):
        with st.bench(a.port, base=zone()) as radio:
            radio.cmd("set 0 1 1 Off")
            got = strongest_wx(radio)
        wx = got and got[0]
        if not wx:
            print("no weather station opens the squelch here: find and past are skipped")
            parts = [p for p in parts if p not in ("find", "past")]
    if "find" in parts:
        with st.bench(a.port, base=zone(wx)) as radio:
            for w in ("Off", "A+B"):
                radio.cmd("slot B vfo 145.495 nfm")
                radio.cmd(f"set 0 1 1 {w}")
                ok, after = 0, []
                for _ in range(10):
                    radio.scan(False)
                    radio.r.keys("DOWN")  # off the weather channel, where the last one ended
                    time.sleep(0.5)
                    radio.scan(True)
                    got, t, _, state = st.watch_scan(radio, 4.0)
                    f = radio.card().get("freq")
                    ok += f == f"{wx:.5f}"
                    after += [round(t, 1)] if t is not None else []
                note(test="find", watch=w, stopped_on_weather=ok, of=10, after=after)
    calls = {f"{ms}ms": (sc.calls(ms / 1000), None) for ms in (400, 700, 1500)}
    want = {"PLAIN", "T100", "D023N"}
    for part, base in (("past", zone(wx, " rxtone=100.0")), ("scan", zone())):
        if part not in parts:
            continue
        with st.bench(a.port, base=base) as radio:
            blade = st.Blade(a.level, calls, 3 * sc.PERIOD)
            try:
                for w in ("Off",) if part == "past" else ("Off", "A+B", "A+B+C"):
                    aprs = w == "A+B+C"
                    if aprs:
                        radio.cmd("set 0 5 3 On")
                    radio.cmd("slot B vfo 145.495 nfm")
                    radio.cmd(f"set 0 1 1 {w}")
                    for name in calls:
                        good, bad = sc.run(radio, blade, name, sc.SECS, want)
                        note(test=part, watch=w, calls=name, caught=good, of=int(sc.SECS / sc.PERIOD), wrong=bad)
            finally:
                blade.close()
    if "watch" in parts:
        st.CENTRE = WATCH_CENTRE
        group = {
            "uhf-a+vhf-b-300ms": ("vfo", wt.plan(["A"], 0.3, 3.0, 20)),
            "uhf-a+vhf-b-600ms": ("vfo", wt.plan(["A"], 0.6, 3.0, 21)),
            "uhf-ab+aprs-300ms": ("vfo", wt.plan(["A", "B"], 0.3, 2.6, 22)),
            "uhf-ab+aprs-600ms": ("vfo", wt.plan(["A", "B"], 0.6, 2.6, 23)),
            "uhf-ab+aprs-1500ms": ("vfo", wt.plan(["A", "B"], 1.5, 2.6, 24)),
        }
        with st.bench(a.port, base=wt.ZONE) as radio:
            blade = wt.Blade(a.level, group)
            try:
                for name, (_, events) in group.items():
                    aprs = "aprs" in name
                    radio.scan(False)
                    radio.cmd("set 0 5 3 " + ("On" if aprs else "Off"))
                    radio.cmd(f"slot A vfo {wt.A} nfm")
                    radio.cmd("slot B vfo " + (f"{wt.B} nfm" if aprs else "145.495 nfm"))
                    radio.cmd("set 0 1 1 " + ("A+B+C" if aprs else "A+B"))
                    time.sleep(1)
                    blade.play(name)
                    x = wt.judge(events, wt.listen(radio, wt.SECS - 1), ())
                    blade.stop()
                    note(test="watch", case=name, **{s: f"{x[s]['caught']}/{x[s]['calls']}" for s in "AB" if x[s]["calls"]},
                         missed={s: x[s]["missed at"] for s in "AB" if x[s]["missed at"]}, false=x["A"]["false opens"])
            finally:
                blade.close()
    if "both" in parts:
        if not a.caller:
            raise SystemExit("both needs --caller")
        both(a.port, a.caller, note, a.match, a.level)
    if a.out:
        json.dump(res, open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
