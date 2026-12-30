#!/usr/bin/env python3
"""What arrives while transmitting leaves the Transmit screen alone (TX-22, TX-30), and an off slot is never a repeater side. Dry TX on.

    txscreen.py PORT [--n 3]

Low Power Mode set to On over the cable during a key-up on 446.475 at Low: the Transmit screen must stay, the mode comes in after the unkey."""
import argparse
import re
import time

import scantest as st

fl = st.ferrite_link
ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--n", type=int, default=3)
a = ap.parse_args()
r = st.Radio(a.port)
link, bad = r.r.link, 0
was, slot = r.get("0 7 7 2"), r.cmd("slot").splitlines()[0].lstrip()
m = re.match(r"A\*? +vfo ([\d.]+) mode=(\w+) power=(\w+)", slot)
assert m and was in ("Off", "Auto"), f"A must be on a VFO, active or not, and Low Power Mode not on: {slot}, {was}"
field = lambda ui, k: re.search(rf"\b{k}=(\S+)", ui).group(1)
try:
    r.cmd("slot A 446.475")
    r.cmd("slot A low")
    for i in range(a.n):
        now = r.cmd("slot").splitlines()[0]
        assert "446.47500" in now and "power=low" in now, now
        if not (fl.build_dry(fl.text(link.hello()[3:])[1]) and "On" in r.get("0 8 8 5")):
            raise SystemExit("Dry TX isn't on: nothing keyed")
        try:
            link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 0]))
            time.sleep(0.4)
            before = r.ui()
            link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ALIVE]))
            r.cmd("set 0 7 7 2 On")
            link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ALIVE]))
            time.sleep(0.4)
            during = r.ui()
        finally:
            link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
        time.sleep(1)
        after = r.ui()
        got = [(field(u, "keyed"), field(u, "lpm"), "transmit slot=A" in u) for u in (before, during, after)]
        ok = got == [("A", "0", True), ("A", "0", True), ("-", "1", False)] or (got[:2] == [("A", "0", True)] * 2 and got[2][1:] == ("1", False) and got[2][0] != "A")
        bad += not ok
        print(f"{i + 1}: (keyed, low power, Transmit screen) before {got[0]}, during {got[1]}, after {got[2]}: {'ok' if ok else 'BAD'}", flush=True)
        r.cmd("set 0 7 7 2 Off")
        time.sleep(2)
    # HOME-15.1, HOME-15.4: * * turns the active slot off; neither PTT nor the repeater uses it then
    r.r.keys("BACK:long")
    time.sleep(1.5)
    r.r.keys("STAR STAR")
    time.sleep(0.6)
    off = "off" in r.cmd("slot").splitlines()[0].lower() or 'state="Off"' in r.ui()
    link.answers()
    try:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, 0]))
        time.sleep(0.5)
        keyed = field(r.ui(), "keyed")
    finally:
        link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
    time.sleep(0.5)
    try:
        xb = r.cmd("xb start")
    except fl.RadioError as e:
        xb = f"refused: {e}"
    state = r.cmd("xb")
    if "refused" not in xb:
        r.cmd("xb stop")
    ok = off and keyed != "A" and "refused" in xb
    bad += not ok
    print(f"slot A off: {off}; PTT keyed={keyed}; repeater: {xb[:120]!r}, {state.splitlines()[0][:80]!r}: {'ok' if ok else 'BAD'}", flush=True)
    r.r.keys("BACK:long")
    time.sleep(1.5)
    r.r.keys("STAR")
    time.sleep(0.6)
finally:
    link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
    r.cmd(f"set 0 7 7 2 {was}")
    r.cmd(f"slot A {m[1]}")
    r.cmd(f"slot A {m[3]}")
    print(r.cmd("slot").splitlines()[0], "| 0 7 7 2", r.get("0 7 7 2"))
print("bad:", bad)
