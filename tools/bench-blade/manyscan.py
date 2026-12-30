#!/usr/bin/env python3
"""Scans on one, two and three slots at once, and a long one: 512 channels, the most a
dual scan takes, or --long up to the radio full (SCAN-19, SCAN-25, SCAN-30.1).

    manyscan.py PORT [--parts slots,max,loose] [--call]        # a bench build with Dry TX on; nothing is keyed

slots: A, then A+B, then A+B+C, each on its own zone of 20 channels: every slot stays in its zone and walks all of it, and how
many channels a second each gets. --call (needs the bladeRF, FERRITE_XEON): a call on each slot's zone in turn stops that one only.
max: two full zones of 256, the second added with its digit; loose: the 512 in no zone,
on a radio without zones of its own. How long SIDE2 and a key take with 512 channels, the speed with Dual scan Off and On (Watch paused), a whole lap, and with --call a call found far down the list. What it adds is deleted after."""
import argparse
from collections import Counter
import re
import struct
import time

import scantest as st

fl = st.ferrite_link
MOST, DUAL_MAX = 4000, 512
ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
ap.add_argument("port")
ap.add_argument("--parts", default="slots,max")
ap.add_argument("--watch", default="", help="0 1 1 for the slots part; by default the choice with every slot scanning")
ap.add_argument("--split", action="store_true", help="slot A's zone on 2 m: the slots don't share one receiver")
ap.add_argument("--long", type=int, default=DUAL_MAX, help="channels in the long list; more than 512 with loose only, 4000 fills the radio")
ap.add_argument("--call", action="store_true")
a = ap.parse_args()
LONG = a.long
assert LONG <= 512 or "max" not in a.parts
bad = 0


def say(ok, text):
    global bad
    bad += not ok
    print(("ok   " if ok else "FAIL ") + text, flush=True)


def turns(r):
    x = r.cmd("bk turns")
    s = x[x.index("steps:"):]
    return {k: int(re.search(rf"{k} (\d+) ", s).group(1)) for k in "ABC"}


def slots(r):
    return {x[0]: x for x in r.cmd("slot").splitlines() if x[:1] in "ABC" and x[1:2] in " *"}


def quiet(r):
    """Every slot's scan stopped, A active."""
    r.r.keys("BACK:long")
    for s in "CBA":
        r.cmd(f"slot {s} active")
        time.sleep(0.4)
        if "scanning" in slots(r)[s]:
            r.r.keys("SIDE2 BACK:long")
            time.sleep(0.6)
    left = [x for x in slots(r).values() if "scanning" in x]
    if left:
        raise SystemExit(f"still scanning: {left}")


def fill(r, template, zone, nums, mhz):
    """Channels `nums` in zone number `zone`, copies of `template`'s record on `mhz(k)`."""
    recs = []
    for k, n in enumerate(nums):
        b = bytearray(template)
        struct.pack_into("<HHI", b, 0, n, zone - 1, round(mhz(k) * 100_000))
        b[8:24] = f"M{n:04}".encode().ljust(16, b"\0")
        recs.append((n, bytes(b)))
    t = time.time()
    n = r.r.link.write_many(fl.CHANNEL, recs)
    print(f"     {n} channels written in {time.time() - t:.1f} s", flush=True)


def moving(r):
    """Skips (\\*) what the scan of slot A stands on: 150 to 175 MHz has steady carriers (weather stations, a radio's own
    160.000), and every resume rule but the skip waits for them to drop."""
    for _ in range(8):
        c = r.card()
        if c.get("rx") != "1":
            return
        print(f"     stopped on {c.get('freq')} ({c.get('s')}): skipped", flush=True)
        r.r.keys("BACK")  # home: the scan's own screen, where * skips
        time.sleep(0.4)
        r.r.keys("STAR BACK:long")
        time.sleep(1)


def rate(r, letters, secs=6):
    if letters == "A":
        moving(r)
    n0, t0 = turns(r), time.time()
    last, at, each, stood = n0, t0, [], []
    t_moving, n_moving = 0.0, Counter()
    for _ in range(secs):
        time.sleep(1)
        n1, now = turns(r), time.time()
        each.append((n1[letters[0]] - last[letters[0]]) / (now - at))
        if letters == "A" and each[-1] < 20:
            c = r.card()
            stood.append(f"{c.get('freq')} rx={c.get('rx')} {c.get('s')} {c.get('state')} hits={c.get('hits')}")
            # a call, or the resume wait after one, is what a scan stands still for: the radio counts it
            if c.get("hits") in (None, "0"):
                say(False, f"stood still with no call: {stood[-1]}")
        else:
            t_moving += now - at
            n_moving += {k: n1[k] - last[k] for k in letters}
        last, at = n1, now
    dt = at - t0
    if stood:
        print(f"     each second: {' '.join(f'{x:.0f}' for x in each)}; slow on: {', '.join(stood)}", flush=True)
    if letters == "A" and t_moving:
        return {"A": n_moving["A"] / t_moving}  # while it scans
    return {k: (n1[k] - n0[k]) / dt for k in letters}


def freqs(r, letters, secs):
    """Each slot's frequencies on its home card, and the count of its scan's steps a second."""
    seen, t0, still = {k: set() for k in letters}, time.time(), 0
    while time.time() - t0 < secs:
        ui = r.ui()
        # a signal that never ends holds the scan (SCAN-5.1): skipped after 2 s, as a person would
        still = still or time.time() if re.search(r"^card A .*\brx=1\b", ui, re.M) else 0
        if still and time.time() - still > 2:
            print(f"     held by {re.search(r'^card A .*?freq=([0-9.]+)', ui, re.M)[1]}: skipped", flush=True)
            r.r.keys("STAR")
            t0, still = t0 + 2, 0
        for k in letters:
            m = re.search(rf'^card {k} .*?freq=([\d.]+)', ui, re.M)
            if m:
                seen[k].add(round(float(m.group(1)), 5))
    # the speed with the radio left alone: reading its screen takes the time its answers to the scan need
    return seen, rate(r, letters)


def held(r):
    ui = r.ui()
    return {k for k in "ABC" if re.search(rf'^card {k} .*\brx=1\b', ui, re.M)}


def part_slots(r, template, mine, blade):
    zones, f = {}, {}
    base = {"A": 149.0 if a.split else 443.15, "B": 443.425, "C": 443.75}
    for i, k in enumerate("ABC"):
        z = len(re.findall(r"^zone ", r.cmd("dump"), re.M)) + 1
        r.cmd(f'zone {z} "MANY{k}"')
        nums = [n for n in range(MOST) if n not in mine][100 + 20 * i: 120 + 20 * i]
        fill(r, template, z, nums, lambda j, k=k: base[k] + 0.0125 * j)
        mine.update(nums)
        zones[k], f[k] = z, {round(base[k] + 0.0125 * j, 5) for j in range(20)}
    for k in "ABC":
        r.cmd(f"slot {k} active")
        time.sleep(0.4)
        assert r.pick_zone(f"MANY{k}"), k
        r.r.keys("OK")
        time.sleep(0.8)
        assert "ch " in slots(r)[k], slots(r)
    for on in ("A", "AB", "ABC"):
        quiet(r)
        r.cmd(f"set 0 1 1 {a.watch or {1: 'Off', 2: 'A+B', 3: 'A+B+C'}[len(on)]}")
        for k in on:
            r.cmd(f"slot {k} active")
            time.sleep(0.4)
            r.r.keys("SIDE2 BACK:long")
            time.sleep(0.6)
        now = {k for k, x in slots(r).items() if "scanning" in x}
        say(now == set(on), f"{on}: scanning {sorted(now)}")
        time.sleep(1)
        seen, rate = freqs(r, on, 12)
        for k in on:
            say(seen[k] <= f[k], f"{on}: {k} stays in its zone ({len(seen[k])} of 20 seen{'' if seen[k] <= f[k] else ', outside ' + str(sorted(seen[k] - f[k])[:4])})")
            say(rate[k] > 1, f"{on}: {k} {rate[k]:.1f} channels a second")
        print(f"     {on}: {sum(rate.values()):.1f} channels a second together", flush=True)
        if blade:
            for k in on:
                blade.play(k)
                t0, got = time.time(), set()
                while time.time() - t0 < 8 and not got:
                    got = held(r)
                after = time.time() - t0
                time.sleep(0.5)
                x = slots(r)
                say(got == {k} and all("scanning" in x[j] for j in on), f"{on}: a call in {k}'s zone stops {sorted(got)} after {after:.1f} s, all still scanning")
                blade.stop()
                time.sleep(3.5)
    quiet(r)


def part_loose(r, template, mine, blade):
    part_max(r, template, mine, blade, True)


def part_max(r, template, mine, blade, loose=False):
    # what the slots part or the bench wrote is in the 4000 too
    z = len(re.findall(r"^zone ", r.cmd("dump"), re.M)) + 1
    if not loose:
        r.cmd(f'zone {z} "MANY"')
        r.cmd(f'zone {z + 1} "MANY2"')
    have = set(r.r.link.used(fl.CHANNEL))
    # (loose: what is there already, scantest's template, is in the list too, and 513 is no dual scan)
    nums = [n for n in range(MOST) if n not in have][: LONG - (len(have) if loose else 0)]
    half = len(nums) // 2
    # (not the weather stations, 162.400 to 162.550: always on the air, a scan that waits for the carrier to drop stays there)
    # (nor 160.000, a carrier of the radio's own: green, Dec 29, 2026)
    # (nor 444.4375 and 444.72: the bladeRF's own images, 1 MHz above its call and its centre)
    mhz = lambda k: 150.0 + 0.0125 * k + 0.5 * (k >= 780) + 0.5 * (k >= 940) if k < half else 442.0 + 0.0125 * (k - half) + 0.5 * (190 <= k - half < 1800)  # noqa: E731
    r.cmd("set 0 1 2 5 s")
    mine.update(nums)
    if loose:
        fill(r, template, 0x10000, nums, mhz)
    else:
        fill(r, template, z, nums[:half], mhz)
        fill(r, template, z + 1, nums[half:], lambda k: mhz(k + half))
    n = len(set(r.r.link.used(fl.CHANNEL)) - have)
    say(n == len(nums), f"{n} channels in {'no zone' if loose else 'two zones'}")
    r.cmd("slot A active")
    if loose:
        r.drop_zones(st.ZONE)  # CHAN-37: one list of all channels is there only with no zones on the radio
    if not r.pick_zone("No zone" if loose else "MANY"):
        print("\n".join(x[:120] for x in r.ui().splitlines() if x.startswith("row ")))
        raise SystemExit("can't pick it")
    r.r.keys("OK")
    time.sleep(1.5)
    r.cmd("set 0 1 1 A+B")
    for dual in ("Off", "On"):
        quiet(r)
        r.cmd(f"set 0 1 6 {dual}")
        t = time.time()
        r.r.keys("SIDE2")
        while time.time() - t < 10 and "scanning" not in slots(r)["A"]:
            pass
        start = time.time() - t
        if not loose:
            t = time.time()
            r.r.keys(str(z + 1))
            r.ui()
            took = time.time() - t
            say(took < 1.5, f"Dual {dual}: the second zone added in {took:.2f} s")
        t = time.time()
        r.r.keys("BACK:long")
        while time.time() - t < 10 and "screen Home" not in r.ui():
            pass
        say(start < (1.5 if n <= 512 else 2.5), f"Dual {dual}: SIDE2 to scanning {start:.2f} s, home after {time.time() - t:.2f} s")
        time.sleep(2 if dual == "Off" else 15)  # a dual scan learns every channel's band first
        b = r.card("B").get("state")
        say(("aused" in str(b)) == (dual == "On" and LONG <= DUAL_MAX), f"Dual {dual}: card B says {b}")
        if r.card().get("rx") == "1":
            print(f"     stopped on {r.card().get('freq')}", flush=True)
        waits = []
        for _ in range(6):
            t = time.time()
            r.r.keys("MENU")
            while time.time() - t < 5 and "screen Home" in r.ui():
                pass
            waits.append(time.time() - t)
            r.r.keys("BACK:long")
            time.sleep(0.4)
        say(max(waits) < 1.0, f"Dual {dual}: a key while scanning, worst of 6: {max(waits):.2f} s")
        seen, rate = freqs(r, "A", 15)
        say(rate["A"] > (40 if dual == "Off" or LONG > DUAL_MAX else 85), f"Dual {dual}: {rate['A']:.1f} channels a second with Watch A+B")
    r.cmd("set 0 1 6 Off")
    r.cmd("set 0 1 1 Off")
    seen, rate = freqs(r, "A", 10)
    say(rate["A"] > 50, f"nothing else watched: {rate['A']:.1f} channels a second, a lap in {len(nums) / max(rate['A'], .1):.0f} s")
    allf = {round(mhz(k), 5) for k in range(len(nums))}
    seen, rate = freqs(r, "A", len(nums) / max(rate["A"], 5) * 1.15)
    q = [mhz(round(len(nums) * x / 4)) for x in range(4)] + [mhz(len(nums) - 1) + 0.001]
    q = [(q[0], q[1]), (q[1], mhz(half - 1) + 0.001), (q[2], q[3]), (q[3], q[4])]
    third = [sum(1 for x in seen["A"] if lo <= x < hi) for lo, hi in q]
    say(seen["A"] <= allf and all(third), f"a whole lap: seen at {len(seen['A'])} places, all in the zone, by quarter {third}")
    if blade:
        blade.play("B")
        want, t0, got = 443.4375, time.time(), None
        while time.time() - t0 < 100 and not got:
            c = r.card()
            got = c.get("rx") == "1" and c.get("freq")
        say(bool(got) and abs(float(got) - want) < 0.0126, f"a call on {want}: stopped on {got} after {time.time() - t0:.0f} s")
        blade.stop()
    quiet(r)


with st.bench(a.port, base=[(901, "TEMPLATE", 443.2, "mode=NFM")]) as r:
    link = r.r.link
    template = next(x for n, x in link.read_many(fl.CHANNEL, 900, 1)[0] if n == 900)
    theirs, mine = set(link.used(fl.CHANNEL)), set()
    dual, blade = r.get("0 1 6"), None
    c0 = slots(r)["C"]
    try:
        if a.call:
            st.CENTRE = 443_720_000  # within 0.5 MHz of every call, and no call's mirror image in a zone
            st.AT.update({k: round(m * 1e6) - st.CENTRE for k, m in (("A", 443.3), ("B", 443.4375), ("C", 443.7625))})
            blade = st.Blade(-8, {k: ([st.sig(k)], k) for k in "ABC"})
        r.cmd("set 0 1 1 Off")
        for p in a.parts.split(","):
            {"slots": part_slots, "max": part_max, "loose": part_loose}[p](r, template, set() if p == "max" else mine, blade)
    finally:
        if blade:
            blade.close()
        quiet(r)
        r.cmd(f"set 0 1 6 {dual}")
        extra = sorted(set(link.used(fl.CHANNEL)) - theirs)
        t = time.time()
        for s in "BC":
            r.cmd(f"slot {s} vfo 446.0 fm")
        link.delete_many(fl.CHANNEL, extra)
        print(f"     {len(extra)} deleted in {time.time() - t:.1f} s", flush=True)
        for z in ("MANY2", "MANY", "MANYC", "MANYB", "MANYA"):
            r.drop_zones(z)
        say(set(link.used(fl.CHANNEL)) == theirs, "the radio's own channels are as they were")
        m = re.match(r"C\*?\s+vfo\s+(\S+)\s*mode=(\S+)", c0)
        if m:
            r.cmd(f"slot C vfo {m.group(1)} {m.group(2).lower()}")
print("bad:", bad)
