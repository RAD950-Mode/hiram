#!/usr/bin/env python3
"""A Ferrite radio beside the one under test, making timed calls with Dry TX on (the PA held at 0: only its leak is heard, a
metre or so away): the VHF calls the bladeRF can't make. Run where that radio's cable is.

    drycall.py PORT --mhz 145.495 --calls "2.0:0.6,8.5:0.6,..." [--check]     # START:LENGTH in s; prints "go" at zero

It uses slot A (put back after). Before EVERY key-up the radio itself must say Dry TX is on, slot A is active, on the
approved frequency, simplex, at Low; otherwise nothing keys and the run ends. Calls are 3 s at most, with a rest of twice
their length after each, a quarter of the time keyed at most. KEY off is always sent. --check: every step but the key."""
import argparse
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import ferrite_link as fl  # noqa: E402

APPROVED = (145.495, 145.575, 446.475)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--mhz", type=float, required=True)
    ap.add_argument("--calls", required=True)
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    if a.mhz not in APPROVED:
        sys.exit(f"{a.mhz} isn't an approved frequency: {APPROVED}")
    calls = [tuple(map(float, c.split(":"))) for c in a.calls.split(",")]
    for (s, n), (t, _) in zip(calls, calls[1:] + [(1e9, 0)]):
        if n > 3 or t - s < 3 * (n + 0.5):
            sys.exit(f"the call at {s} is too long, or the next too soon after it")
    if sum(n + 0.5 for _, n in calls) > 0.25 * max(60, calls[-1][0]):
        sys.exit("keyed more than a quarter of the time")
    r = fl.Radio(a.port)
    link = r.link

    def cmd(line):
        o = r.cmd(line)
        return "\n".join(map(str, o)) if isinstance(o, (list, tuple)) else str(o)

    def safe():
        """The radio's own word, or an end to the run."""
        held = fl.build_dry(fl.text(link.hello()[3:])[1])  # asked afresh: "the PA drive is held at 0 now" (TX-48)
        slot = next((x for x in cmd("slot").splitlines() if x.startswith("A")), "")
        ok = (held and slot.startswith("A*") and f" {a.mhz:.5f} " in slot and "power=low" in slot
              and " tx=" not in slot and "offset=" not in slot and "scanning" not in slot and "On" in cmd("get 0 8 8 5"))
        if not ok:
            raise RuntimeError(f"not safe to key: Dry TX {held}, {slot}")

    before = cmd("slot").splitlines()
    watch = cmd("get 0 1 1").split(": ")[-1].split(" (")[0]
    act = next(x[0] for x in before if x[1:2] == "*")
    old = re.match(r"A\*?\s+vfo\s+(\S+)\s*mode=(\S+)", before[0])
    if not old:
        sys.exit(f"slot A isn't on a VFO, so it couldn't be put back: {before[0]}")
    try:
        cmd("set 0 8 8 5 On")
        cmd("set 0 1 1 Off")
        cmd(f"slot A vfo {a.mhz} fm low")
        cmd("slot A active")
        time.sleep(0.5)
        safe()
        print("go", flush=True)
        t0 = time.time()
        for at, n in calls:
            time.sleep(max(0, at - 0.35 - (time.time() - t0)))
            safe()
            time.sleep(max(0, at - (time.time() - t0)))
            if a.check:
                print(f"would key at {time.time() - t0:.2f} for {n}", flush=True)
                continue
            on = time.time() - t0
            try:
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 0]))
                end = time.time() + n
                while time.time() < end:
                    time.sleep(min(0.4, max(0, end - time.time())))
                    if time.time() < end:
                        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ALIVE]))
            finally:
                link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
            bad = []
            end = time.time() + 0.8
            while time.time() < end:
                bad += [fl.why(st, rest) for t, _, st, rest in link.answers() if t == fl.KEY | 0x80 and st != 0]
            print(f"keyed {on:.2f} {n}" + (f" REFUSED {bad}" if bad else ""), flush=True)
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
        time.sleep(1)
        list(link.answers())
        cmd(f"slot A vfo {old.group(1)} {old.group(2).lower()}")
        cmd(f"slot {act} active")
        cmd(f"set 0 1 1 {watch}")
        print("put back:", cmd("slot").splitlines()[0], "| Dry TX stays", cmd("get 0 8 8 5").split(": ")[-1], "(off only on the radio)", flush=True)


main()
