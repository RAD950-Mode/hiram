#!/usr/bin/env python3
"""A seeded soak: drive a radio (or the simulator) hard over the link, notice a restart, keep what led to it.

    tools/soak.py --sim modes --seed 1 --minutes 2                # a headless simulator for the run
    tools/soak.py --port PORT --list                             # the scenarios
    tools/soak.py --port PORT --fill                             # every table to its limit (4,000 channels, 512 zones, ...)
    tools/soak.py --port PORT pages modes --seed 7 --minutes 9    # scenarios mixed, a seed, a time
    tools/soak.py --port PORT --replay RUN/actions.json [--first N] [--last N] [--times K]   # part of a run again
    tools/soak.py --port PORT --script "set 0 9 9 3 Dynamic; k OK 0 2 3; knob 3; ptt A 1; wait 2" --times 5
    tools/soak.py --port PORT --bt ble:ID bt ...                 # a Bluetooth session too (0 9 2 1 on first)

A run is a list of actions made from its seed alone (never from what the radio answers), so a seed replays. After
each action a `status` request is timed: the link and the UI share the main loop, so its answer comes only when the
pass under way is over, and a slow answer is a long pass. The watchdog bites at 4.4 to 8.7 s (SAFE-8); over
NEAR_S (1 s) is a near miss. Every INFO_EVERY actions `ui radio` is read: a restart is the flash counters gone back
or a new `restart` line (SAFE-8.2); no answer for a while is one too, or a freeze.

On a restart the run stops with everything in bench-results/soak/<time>_<name>/: actions.json (all of them),
last.txt (the last 200 with times), crash.txt (the record), slow.txt. Then the radio is left alone for SETTLE_S
(three restarts without a minute between them stop it for good, SAFE-8.1); --keep-going goes on after that.

Transmitting: only `ptt`, only with Dry TX on (read before every key-up), only when both slots A and B are simplex
on 145.495, 446.475 or 145.575 MHz, not scanning, and no mode with a frequency of its own is up; through bench.py's
DutyLimiter. Never: a callsign, beacons, Tracker, digipeat, VOX, CW ID, Extend TX or Dry TX changed (SETTABLE is the
whole list of settings it may set). The keys go only where the scenarios say: no OK or value keys on a page that
could change another setting. The settings are put back at the end (uitest.State); tables filled stay filled.
"""
import argparse
import datetime
import json
import os
import random
import re
import struct
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import bench  # noqa: E402
import ferrite_link as fl  # noqa: E402
import uitest  # noqa: E402

NEAR_S, INFO_EVERY, SETTLE_S, DEAD_S = 1.0, 25, 100, 300
OK_MHZ = (145.495, 446.475, 145.575)
PTT_MODES = ("off", "tone", "acars")  # the others transmit on a frequency of their own (HF-23, SCOPE-12, SAT)
# The settings a run may set, and to what.
SETTABLE = {
    "0 1 1": ("Off", "A+B", "A+B+C"), "0 3 1 1": ("30", "60", "120", "240"), "0 3 1 3": ("0.1 ms", "1.0 ms", "10.0 ms"),
    "0 3 1 5": ("On", "Off"), "0 4 6": ("On", "Off"), "0 4 3": ("On", "Off"), "0 5 3": ("Off", "On", "KISS", "Pager"),
    "0 6 1": ("On", "Off", "Auto"), "0 6 3": ("DDM", "DMS", "Decimal", "Grid square"),
    "0 7 1 1": ("Dark", "Daylight", "Night red", "Cyberpunk", "Colour"), "0 7 2": ("Watch", "Single + scope", "Watch + activity"),
    "0 7 3 1": ("Bars", "dBm"), "0 7 4 1": ("5 s", "10 s", "1 min", "Never"), "0 7 4 4": ("Keys", "Keys and RX"),
    "0 7 4 6": ("On", "Off"), "0 7 7 1": ("Off", "Level 1", "Level 2", "Level 3"), "0 7 7 2": ("Off", "On", "Auto"),
    "0 9 2 1": ("On", "Off"), "0 9 5": ("Chip", "Software"), "0 9 9 3": ("Dynamic", "Fixed"), "0 9 9 4": ("On", "Off"),
}
CMDS = re.compile(r"^(set 0 [\d ]+ .+|slot( [ABC]( .+)?)?|get.*|dump|sat|xb( start| stop)?|gps|ui radio|help|ch \d+|zone \d+|choices .+|lcd|crash (fault|hang))$")
# Pages to open and only move on: (keys from home, the keys safe there). On a settings group the knob and the side
# arrows change values, so there only the up and down ones.
MOVE, ALL = ("UP", "DOWN"), ("UP", "DOWN", "LEFT", "RIGHT", "KNOB")
PAGES = [("0 1", MOVE), ("0 1 4", MOVE), ("0 2", MOVE), ("0 2 1", ALL), ("0 2 1 OK", ALL), ("0 2 1 DOWN OK", ALL),
         ("0 2 1 DOWN DOWN OK", ALL), ("0 2 1 UP OK", ALL), ("0 2 1 UP UP OK", ALL), ("0 2 3", ALL), ("0 2 3 OK", MOVE), ("0 3", MOVE), ("0 4", MOVE),
         ("0 4 1", ALL), ("0 4 2", MOVE), ("0 5", MOVE), ("0 5 1", ALL), ("0 5 2", MOVE), ("0 6", MOVE), ("0 6 2", ALL),
         ("0 6 7", MOVE), ("0 7", MOVE), ("0 7 5", MOVE), ("0 9", MOVE), ("0 9 1 3", MOVE), ("0 9 8", ALL), ("0 9 9 2", ALL),
         ("0 0", ALL), ("0 3 6", MOVE), ("0 3 8", MOVE)]
MODES = {"hf": "0 3 3", "scope": "0 3 1 6", "counter": "0 3 2", "tone": "0 3 5", "sat": "0 3 6", "sstv": "0 3 7",
         "acars": "0 3 8", "fox": "0 4 7"}


class Unsafe(Exception):
    pass


class Restarted(Exception):
    pass


# ---- The scenarios: each a generator of actions from a random.Random ----


def pick_set(g, *paths):
    p = g.choice(paths)
    return ["cmd", f"set {p} {g.choice(SETTABLE[p])}"]


def moves(g, keys, n):
    for _ in range(n):
        k = g.choice(keys)
        if k == "KNOB":
            yield ["knob", g.choice((-20, -5, -1, 1, 5, 20))]
        else:
            yield ["burst", " ".join([k] * g.choice((1, 1, 3, 8)))]


def s_pages(g):
    path, keys = g.choice(PAGES)
    yield ["k", "OK " + path]
    yield from moves(g, keys, g.randint(2, 8))
    yield ["home"]


def s_zones(g):
    """The heaviest lists of a full radio: the zone list, a zone's channels, all channels, nearby, waypoints."""
    path, keys = g.choice([p for p in PAGES if p[0].startswith(("0 2 1", "0 2 3", "0 6 7"))])
    yield ["k", "OK " + path]
    yield from moves(g, keys, g.randint(5, 20))
    if g.random() < 0.5:
        yield ["hold", g.choice(MOVE), g.choice((2, 5))]
    yield ["ui"]
    yield ["home"]


def s_home(g):
    """Home: tuning, slots, V/M, monitor, mute, scan, quick help, the quick menu's brightness."""
    for _ in range(g.randint(3, 12)):
        r = g.random()
        if r < 0.5:
            yield from moves(g, ALL, 1)
        elif r < 0.7:
            yield ["k", g.choice(("SLOT", "VM", "SIDE1", "SIDE2", "STAR", "HASH", "BACK"))]
        elif r < 0.8:
            yield ["k", "SIDE2:down"]
            yield ["knob", g.choice((-3, 3, 20))]
            yield ["k", "SIDE2:up"]
        elif r < 0.9:
            yield ["cmd", f"slot {g.choice('AB')} vfo {g.choice(('145.495', '446.475', '118.1', '121.5', '156.8', '162.55', '223.5', '99.9'))} active"]
        else:
            yield ["wait", g.choice((0.2, 1, 3))]
    yield ["home"]


def s_modes(g):
    """In and out of the exclusive modes, quickly."""
    for _ in range(g.randint(1, 4)):
        m = g.choice(list(MODES))
        yield ["k", "OK " + MODES[m]]
        yield ["wait", g.choice((0, 0, 0.1, 0.5, 2, 5))]
        if m in ("scope", "hf", "fox", "sat", "acars") and g.random() < 0.6:
            yield from moves(g, ("UP", "DOWN", "KNOB") if m in ("scope", "hf") else MOVE, g.randint(1, 5))
        if m == "sat" and g.random() < 0.5:
            yield ["k", "OK"]
            yield ["wait", g.choice((0.2, 2))]
        yield ["home"]


def s_ptt(g):
    """Key-ups at awkward moments: from a menu, right after a mode, with the screen dark, on a scan that just ended."""
    yield ["cmd", "slot B vfo 446.475 fm offset off tone off"]
    yield ["cmd", f"slot A vfo {g.choice(('145.495', '145.575'))} fm offset off tone off active"]
    how = g.choice(("home", "menu", "mode", "sleep", "slot", "acars", "tone"))
    if how == "menu":
        yield ["k", "OK " + g.choice(PAGES)[0]]
    elif how == "mode":
        yield ["k", "OK " + MODES[g.choice(("hf", "scope", "counter", "sat", "sstv"))]]
        yield ["wait", g.choice((0, 0.3, 2))]
        yield ["home"]
    elif how in ("acars", "tone"):
        yield ["k", "OK " + MODES[how]]
    elif how == "sleep":
        yield ["cmd", "set 0 7 4 1 5 s"]
        yield ["wait", 7]
    yield ["ptt", g.choice("AB") if how == "slot" else "A", g.choice((0.1, 0.3, 1, 2))]
    yield ["home"]


def s_xb(g):
    """The crossband repeater, short (Dry TX on; ptt's own checks before it)."""
    yield ["cmd", "slot A vfo 145.495 fm offset off tone off active"]
    yield ["cmd", "slot B vfo 446.475 fm offset off tone off"]
    yield ["xb", g.choice((0.2, 1, 3))]
    yield ["home"]


def s_settings(g):
    """The settings people really change."""
    yield pick_set(g, "0 7 1 1", "0 7 2", "0 7 3 1", "0 9 9 3", "0 5 3", "0 7 7 1", "0 6 1", "0 1 1", "0 6 3", "0 9 5",
                   "0 4 6", "0 7 4 6", "0 3 1 1")
    yield ["wait", g.choice((0, 0.5, 2))]


def s_lpm(g):
    yield ["cmd", "set 0 7 7 2 On"]
    yield ["wait", g.choice((0.3, 1.5, 4))]
    yield from moves(g, ("UP", "DOWN"), 3)
    yield ["cmd", "set 0 7 7 2 Off"]
    yield ["wait", g.choice((0, 1.5))]


def s_sleep(g):
    """The screen off and on again."""
    yield ["cmd", "set 0 7 4 1 5 s"]
    yield ["wait", g.choice((5.2, 7, 12))]
    yield ["k", g.choice(("BACK", "DOWN", "SLOT"))]
    yield ["cmd", "set 0 7 4 1 1 min"]


def s_air(g):
    """Airband on two slots, watched, on the Dynamic clock (ferrite#559's radio)."""
    yield ["cmd", "slot A vfo 118.1 am active"]
    yield ["cmd", "slot B vfo 121.5 am"]
    yield ["cmd", "set 0 9 9 3 Dynamic"]
    yield ["cmd", "set 0 1 1 A+B+C"]
    yield from moves(g, ("UP", "DOWN", "KNOB"), 4)
    yield ["wait", g.choice((1, 5, 10))]


def s_bulk(g):
    """Bulk reads and writes over the link while a scan runs and lists draw (the records are what --fill wrote)."""
    if g.random() < 0.5:
        yield ["k", "SIDE2"]
    for _ in range(g.randint(1, 4)):
        what, top = g.choice((("channel", 4000), ("position", 4000), ("zone", 512), ("contact", 1000)))
        yield [g.choice(("read", "read", "write")) if what != "contact" else "read", what, g.randrange(top - 60), g.choice((10, 60))]
        if g.random() < 0.5:
            yield ["k", "OK " + g.choice(("0 2 3", "0 2 1", "0 0"))]
            yield from moves(g, MOVE, 2)
    yield ["home"]


def s_look(g):
    """The pages whose readback searches the whole of a full radio, held arrows on long lists, read back whole."""
    path = g.choice(("0 2 3", "0 6 2", "0 6 7", "0 2 1", "0 5 2", "0 5 1", "0 4 1", "0 0"))
    yield ["k", "OK " + path]
    for _ in range(g.randint(1, 4)):
        yield ["ui"]
        yield ["hold", g.choice(MOVE), g.choice((1, 3, 6))]
        yield ["wait", g.choice((0, 0.5, 2))]
    yield ["home"]


def s_lists(g):
    """What Console reads: everything, one after another."""
    yield ["cmd", g.choice(("get", "slot", "sat", "gps", "help", "ui radio"))]
    yield [g.choice(("ui", "log", "heard", "msgs"))]


SCENARIOS = {f.__name__[2:]: f for f in (s_pages, s_zones, s_home, s_modes, s_ptt, s_xb, s_settings, s_lpm, s_sleep, s_air,
                                         s_bulk, s_look, s_lists)}


def make(names, seed, count):
    g, out = random.Random(f"{'+'.join(names)}/{seed}"), [["home"]]
    while len(out) < count:
        out += SCENARIOS[g.choice(names)](g)
    return out[:count]


# ---- A full radio (the records of crates/ferrite-store/tests/limits.rs) ----


def tag(t, i, n):
    return f"{t}{i:04} WXYZWXYZWXYZ".encode()[:n]


def channel(n):
    zone = 0 if n < 256 else 1 + (n - 256) % 511
    return (struct.pack("<HHI", n, zone, 43_000_000 + n * 250) + tag("CH", n, 16)).ljust(41, b"\0")


def position(i):
    return struct.pack("<ii", 490_000_000 + (i % 60) * 100_000, -1_230_000_000 - (i // 60) * 100_000)


def zone(i):
    return tag("ZN", i, 16) + bytes([0, 1, 0, 0, 255, 0]) + b"\xff" * 4


def contact(i):
    call = f"V{chr(65 + i // 676)}7{chr(65 + i // 26 % 26)}{chr(65 + i % 26)}{chr(65 + i % 7)}-15".encode()
    return call.ljust(10, b"\0") + tag("CT", i, 12) + b"\0"


def satellite(i, epoch):
    """Low orbits with five transponders each, receive only (uplink 0): this tool never works a satellite."""
    b = struct.pack("<BBBBI", 0, 0, 5, 0, 90_000 + i) + f"SOAK SAT {i:02}".encode().ljust(16, b"\0")
    deg = 10_000_000
    b += struct.pack("<IHHIIIIIIf12x", epoch, 0, 0, 98 * deg - i * deg, (i * 11 % 360) * deg, 90 * deg, (i * 37 % 360) * deg, 10_000,
                     1_480_000_000 + i * 2_000_000, 0.0001)
    for k in range(5):
        b += struct.pack("<IIHHB3x", 0, 43_500_000 + 1000 * i + 100 * k, 0, 0, 0)
    return b


MAKERS = {"channel": (fl.CHANNEL, channel, 4000), "position": (fl.POSITION, position, 4000), "zone": (fl.ZONE, zone, 512),
          "contact": (fl.CONTACT, contact, 1016)}


def fill(run, only=None):
    link, now = run.r.link, int(time.time()) - 946_684_800
    for w, name in ((fl.WAYPOINT, "waypoints"), (fl.CONTACT, "contacts")):  # added, not by number: start from none
        have = link.read_many(w)[0] if not only or name in only else []
        # newest waypoint, last callsign first: a sector rewritten each; the other end rewrites the whole list (~3 s)
        gone = [(0, b"")] * len(have) if w == fl.WAYPOINT else [(0xFFFF, rec[:-1] + b"\1") for _, rec in reversed(have)]
        for at in range(0, len(gone), 20):
            link.write_many(w, gone[at:at + 20])
    todo = [("zones", fl.ZONE, [(i, zone(i)) for i in range(512)]), ("channels", fl.CHANNEL, [(i, channel(i)) for i in range(4000)]),
            ("positions", fl.POSITION, [(i, position(i)) for i in range(4000)]),
            ("contacts", fl.CONTACT, [(0xFFFF, contact(i)) for i in range(1016)]),
            ("waypoints", fl.WAYPOINT, [(0xFFFF, tag("WP", i, 16) + position(i) + b"\2") for i in range(2032)]),
            ("satellites", 12, [(0xFFFF, b"")] + [(i, satellite(i, now)) for i in range(32)])]
    for name, what, recs in todo:
        if only and name not in only:
            continue
        t0, at = time.time(), 0
        while at < len(recs):
            n = 60 if what != 12 else 1
            part = recs[at:at + n]
            for _ in range(60):
                try:
                    link.write_many(what, part)
                    break
                except (TimeoutError, OSError) as e:  # the store catching up: how long the link was silent
                    run.lost(f"{name} {at}: {e}")
                    link = run.r.link
                    if recs[0][0] == 0xFFFF and what != 12:  # added, not by number: go on from how many it holds
                        at = len(link.read_many(what)[0]) - n
                        break
                except SystemExit as e:  # busy: the record before is still being written
                    if "busy" not in str(e):
                        raise
                    time.sleep(0.2)
            at += n
            if at // n % 10 == 0:
                try:
                    run.check_alive()
                except (TimeoutError, OSError) as e:
                    run.lost(f"{name} {at}: {e}")
                    link = run.r.link
        run.say(f"filled {name}: {len(recs)} in {time.time() - t0:.0f} s")


# ---- A run ----


class Run:
    def __init__(self, a, name):
        self.a = a
        stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
        self.dir = os.path.join(a.out, f"{stamp}_{name}")
        os.makedirs(self.dir, exist_ok=True)
        self.logf = open(os.path.join(self.dir, "run.log"), "a")
        self.t0 = time.time()
        self.r = uitest.Radio(a.port)
        self.lock = threading.Lock()
        self.hist, self.slow, self.info0, self.bt_err = [], [], None, []
        self.stack, self.quiet, self.live_at, self.events = None, False, 0, 0
        self.duty = bench.DutyLimiter(None, time, out=lambda *_: None)
        self.last_info = self.info()
        self.say(f"build {self.r.build} bench={self.r.bench}; {self.last_info['restart']}; stack_free {self.stack}")

    def say(self, *x):
        line = f"{time.time() - self.t0:8.1f} " + " ".join(str(y) for y in x)
        print(line, flush=True)
        self.logf.write(line + "\n")
        self.logf.flush()

    def info(self):
        """`ui radio` as {first word: line}, and the numbers a restart shows in."""
        t = self.r.cmd("ui radio")
        d = {ln.split()[0]: ln for ln in t.splitlines() if ln.strip()}
        m = re.search(r"reads=(\d+)", d.get("flashwork", ""))
        d["reads"] = int(m.group(1)) if m else 0
        m = re.search(r"stack_free=(\d+)", d.get("mcu", ""))
        if m and int(m.group(1)):
            self.stack = min(self.stack or 1 << 30, int(m.group(1)))
        d["dry"] = " dry=1" in d.get("firmware", "")
        return d

    def check_alive(self):
        was, now = self.last_info, self.info()
        self.last_info = now
        if now["reads"] < was["reads"] or now.get("restart") != was.get("restart") and "in_a_row=0" not in now.get("restart", ""):
            raise Restarted(now.get("restart", "?"))
        return now

    # -- the actions --

    def safe_to_key(self):
        if not self.info()["dry"] and not self.a.sim:
            raise Unsafe("Dry TX is off")
        st = self.r.status()
        if st["mode"] not in PTT_MODES or st["keyed"]:
            return f"mode {st['mode']}, keyed {st['keyed']}"
        for ln in self.r.cmd("slot").splitlines():
            m = re.match(r"([ABC])\S*\s+(.*)", ln)
            if not m or m.group(1) == "C":
                continue
            f = re.match(r"vfo ([\d.]+) mode=(\w+)", m.group(2))
            if not f or float(f.group(1)) not in OK_MHZ or re.search(r"offset=(?!simplex)|split|tx=|scan", m.group(2)):
                return f"slot {ln.strip()!r}"
        if st["active"] == "C":
            return "slot C is active"
        return None

    def may_aprs(self):
        """APRS mode answers messages to the radio's callsign and may beacon: only with no callsign and all of it off."""
        if not self.quiet:
            call = self.r.link.read(fl.SETTINGS, 0)[:10].strip(b"\0")
            c = fl.aprs_cfg(self.r.link.read(fl.APRS, 0))
            if not self.a.sim and (call or c["beacon_mode"] or c["digipeater"] or c["beacon_after_voice"]):
                raise Unsafe("APRS mode on needs no callsign (it acks messages) and beacons and digipeat off")
            self.quiet = True

    def ptt(self, slot, secs):
        why = self.safe_to_key()
        if why:
            return f"not keyed: {why}"
        self.duty.admit(self.duty.planned(secs), "burst", "soak")
        # the wait may have been long: look again
        why = self.safe_to_key()
        if why:
            return f"not keyed: {why}"
        link, t, ev, ans = self.r.link, time.time(), {"accepted": None}, None
        try:
            seq = link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ON, fl.SLOTS["b" if slot == "B" else "active"]]))
            nxt = t + 0.5
            while time.time() < t + secs:
                for ty, s, status, rest in link.answers():
                    if ty == fl.KEY | 0x80 and s == seq:
                        ans, ev["accepted"] = (status, bytes(rest)), status == 0
                if ev["accepted"] is False:
                    break
                if time.time() > nxt:
                    link.send(fl.KEY, bytes([fl.PTT, fl.PTT_ALIVE]))
                    nxt += 0.5
                time.sleep(0.01)
        finally:
            off = link.send(fl.KEY, bytes([fl.PTT, fl.PTT_OFF]))
            ev["t_off"], end, done = time.time(), time.time() + 3, False
            while time.time() < end and not done:
                done = any(ty == fl.KEY | 0x80 and s == off for ty, s, _, _ in link.answers())
            self.duty.record("soak", "burst", ev, t)
        if not done:
            return "KEY off not answered"
        return "keyed" if ans is None or ans[0] == 0 else f"refused: {fl.why(*ans)}"

    def crossband(self, secs):
        why = self.safe_to_key()
        if why:
            return f"not started: {why}"
        self.duty.admit(self.duty.planned(secs), "burst", "soak xb")
        why = self.safe_to_key()
        if why:
            return f"not started: {why}"
        t = time.time()
        try:
            out = self.r.cmd("xb start").strip()
            time.sleep(secs)
        finally:
            try:
                stop = self.r.cmd("xb stop").strip()
            except fl.RadioError as e:
                stop = str(e)
            self.duty.record("soak xb", "burst", {"t_off": time.time()}, t)
        return f"{out[:60]} / {stop[:60]}"

    def do(self, act):
        op, args, r = act[0], act[1:], self.r
        if op == "k":
            r.keys(args[0])
        elif op == "burst":  # keys as fast as they go, the status asked once after them
            r.keys(args[0])
        elif op == "hold":  # held, its repeats running (KEY-4), then let go
            r.down(args[0])
            try:
                time.sleep(args[1])
            finally:
                r.up(args[0])
        elif op == "home":
            r.keys("BACK:long")
        elif op == "knob":
            r.knob(args[0])
        elif op == "cmd":
            line = args[0]
            if not CMDS.match(line) or line.startswith("set ") and not any(line == f"set {k} {v}" for k, vs in SETTABLE.items() for v in vs):
                raise Unsafe(f"not a line this tool sends: {line!r}")
            if line == "set 0 5 3 On":
                self.may_aprs()
            return r.cmd(line)[:200] if line != "xb start" else self.crossband(1)
        elif op == "wait":
            time.sleep(args[0])
        elif op == "ptt":
            return self.ptt(*args)
        elif op == "xb":
            return self.crossband(args[0])
        elif op == "ui":
            return r.ui_text().splitlines()[0]
        elif op == "log":
            r.link.log(200)
        elif op in ("heard", "msgs"):
            r.link.ask(fl.HEARD if op == "heard" else fl.MSGS, b"\0\0")
        elif op == "read":
            r.link.read_many(MAKERS[args[0]][0], args[1], args[2])
        elif op == "write":
            what, f, _ = MAKERS[args[0]]
            r.link.write_many(what, [(i, f(i)) for i in range(args[1], args[1] + args[2])])
        elif op == "pos":  # LINK-72: the phone's position, used on the radio only, never beaconed
            r.link.ask(fl.PHONE_POS, bytes.fromhex(args[0]))
        else:
            raise Unsafe(f"no such action: {act}")
        return None

    def step(self, i, act):
        """One action and the status after it, each timed. Raises Restarted."""
        t = time.time()
        said = None
        rec = dict(i=i, at=round(t - self.t0, 2), act=act)
        self.hist.append(rec)
        try:
            with self.lock:
                try:
                    said = self.do(act)
                except (fl.RadioError, SystemExit) as e:  # refused: an answer too
                    said = f"refused: {e}"
                rec["took"] = round(time.time() - t, 3)
                self.live()
                t1 = time.time()
                st = self.r.status_text()
                rec["pass"], rec["st"] = round(time.time() - t1, 3), st[3:60]
                if i % INFO_EVERY == INFO_EVERY - 1:
                    self.check_alive()
        except (TimeoutError, OSError) as e:
            rec["error"] = str(e)
            self.say(f"#{i} {act}: {e}")
            self.lost(str(e))
        if said:
            rec["said"] = str(said).strip()[:160]
        # what the action takes by itself: waits, holds, a key-up's rest, many frames
        fair = {"wait": args_wait(act), "ptt": 1e9, "xb": 1e9, "hold": args_wait(act), "read": 1e9, "write": 1e9, "log": 1e9}.get(act[0], 0)
        words = len(act[1].split()) if act[0] in ("k", "burst") else 1
        own = (rec["took"] - fair - (0.8 if act[0] == "home" or "long" in str(act) else 0)) / words
        worst = max(rec["pass"], own)
        if worst >= 0.4:
            self.slow.append((worst, rec))
        if worst >= NEAR_S:
            self.say(f"NEAR MISS {worst:.2f} s at #{i} {act} ({st[3:40]})")

    def live(self):
        """Live View as Console keeps it (LINK-46): every kind of event, renewed; what comes is thrown away."""
        if not self.a.live:
            return
        if time.time() - self.live_at > 4:
            first = not self.live_at
            mask = fl.SUB_UI | fl.SUB_HEARD | fl.SUB_MSGS | fl.SUB_LOG
            self.r.link.ok(fl.SUBSCRIBE, bytes([mask] if first else [mask, 0, fl.RENEW]))
            self.live_at = time.time()
        self.events += len(self.r.link.events)
        self.r.link.events.clear()

    def lost(self, why):
        """No answer: the radio restarted, froze, or a frame was lost."""
        t = time.time()
        while time.time() - t < DEAD_S:
            try:
                self.r.reopen(settle=2.0, timeout=10.0)
                self.live_at = 0
                self.check_alive()
                self.say(f"answers again after {time.time() - t:.0f} s without a restart ({why}): a lost frame or a long pass")
                return
            except (TimeoutError, OSError, fl.RadioError, SystemExit):
                time.sleep(3)
        raise Restarted(f"no answer for {DEAD_S} s: stopped or frozen ({why})")

    def crashed(self, e):
        self.say(f"RESTART after #{self.hist[-1]['i']}: {e}")
        with open(os.path.join(self.dir, "crash.txt"), "a") as f:
            f.write(f"{datetime.datetime.now().isoformat(timespec='seconds')} {e}\n")
            for k, v in self.last_info.items():
                f.write(f"  {v}\n" if isinstance(v, str) else f"  {k}={v}\n")
        with open(os.path.join(self.dir, "last.txt"), "w") as f:
            for h in self.hist[-200:]:
                f.write(json.dumps(h) + "\n")

    def save(self, acts, meta):
        with open(os.path.join(self.dir, "actions.json"), "w") as f:
            json.dump(dict(meta, actions=acts), f)

    def report(self):
        self.slow.sort(key=lambda x: -x[0])
        with open(os.path.join(self.dir, "slow.txt"), "w") as f:
            for w, h in self.slow[:100]:
                f.write(f"{w:.2f} {json.dumps(h)}\n")
        ps = sorted(h["pass"] for h in self.hist if "pass" in h)
        if ps:
            self.say(f"{len(ps)} actions; the status after each: median {ps[len(ps) // 2] * 1000:.0f} ms, 99 % "
                     f"{ps[int(len(ps) * 0.99)] * 1000:.0f} ms, longest {ps[-1]:.2f} s; stack_free at least {self.stack}")
        for w, h in self.slow[:8]:
            self.say(f"  {w:.2f} s: #{h['i']} {h['act']} {h.get('st', '')[:36]}")
        if any(e["keyed_s"] for e in self.duty.log):
            self.say(self.duty.report())
        if self.a.live:
            self.say(f"live view: {self.events} events")
        for e in self.bt_err[-3:]:
            self.say(f"bluetooth: {e}")


def args_wait(act):
    return act[1] if act[0] == "wait" else act[2] if act[0] == "hold" else 0


def bt_worker(run, spec, seed, stop):
    """A second session over Bluetooth, connected and dropped again and again."""
    g = random.Random(f"bt/{seed}")
    n = 0
    while not stop.is_set():
        try:
            r = fl.Radio(spec, name=b"soak.py bt")
            try:
                for _ in range(g.randint(0, 12)):
                    if stop.is_set():
                        break
                    g.choice((r.status_text, r.ui_text, lambda: r.cmd("ui radio"), lambda: r.link.read_many(fl.CHANNEL, g.randrange(3900), 20)))()
            finally:
                r.close()
            n += 1
        except (Exception, SystemExit) as e:  # noqa: BLE001 (a dropped connection is the point)
            run.bt_err.append(f"{time.time() - run.t0:.0f} s: {type(e).__name__} {e}")
        stop.wait(g.choice((0.1, 1, 5)))
    run.say(f"bluetooth: {n} sessions, {len(run.bt_err)} failed")


def script(text):
    out = []
    for part in text.split(";"):
        op, _, rest = part.strip().partition(" ")
        if op in ("wait", "xb"):
            out.append([op, float(rest)])
        elif op == "knob":
            out.append([op, int(rest)])
        elif op == "ptt":
            s, secs = rest.split()
            out.append([op, s, float(secs)])
        elif op in ("read", "write"):
            w, i, n = rest.split()
            out.append([op, w, int(i), int(n)])
        elif op == "set":
            out.append(["cmd", part.strip()])
        elif rest:
            out.append([op, rest])
        elif op:
            out.append([op])
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("scenarios", nargs="*")
    p.add_argument("--port", help="the radio (a cable; always named, no default)")
    p.add_argument("--sim", action="store_true", help="a headless simulator for the run")
    p.add_argument("--bt", help="a Bluetooth session beside it: ble:ID")
    p.add_argument("--live", action="store_true", help="Live View subscribed all the while, as Console's (LINK-47)")
    p.add_argument("--list", action="store_true")
    p.add_argument("--fill", action="store_true")
    p.add_argument("--only", help="--fill: only these tables (zones,channels,positions,contacts,waypoints,satellites)")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--minutes", type=float, default=5)
    p.add_argument("--count", type=int, default=20000)
    p.add_argument("--first", type=int, default=0)
    p.add_argument("--last", type=int)
    p.add_argument("--replay")
    p.add_argument("--script")
    p.add_argument("--times", type=int, default=1)
    p.add_argument("--with", dest="with_", default="", help="settings for the whole run: '0 9 9 3 Dynamic; 0 6 1 On'")
    p.add_argument("--pos", help="LAT,LON: a phone's position, moving (LINK-72; used on the radio only)")
    p.add_argument("--no-restore", action="store_true", help="leave the settings as the run left them")
    p.add_argument("--keep-going", action="store_true")
    p.add_argument("--out", default=os.path.join(uitest.RESULTS, "soak"))
    a = p.parse_args()
    if a.list:
        for n, f in SCENARIOS.items():
            print(f"{n:10} {(f.__doc__ or '').strip()}")
        return 0
    names = a.scenarios or list(SCENARIOS)
    for n in names:
        if n not in SCENARIOS:
            p.error(f"no scenario {n}: {' '.join(SCENARIOS)}")
    sim = None
    if a.sim:
        sim, a.port, sim_bt = uitest.start_sim("rt950", int(a.minutes * 60 + 600), build=True)
        a.bt = a.bt and sim_bt
    if not a.port:
        p.error("--port or --sim")
    crashes, stop = 0, threading.Event()
    run = Run(a, "fill" if a.fill else "script" if a.script else "replay" if a.replay else "+".join(names)[:60] + f"_s{a.seed}")
    try:
        if a.fill:
            fill(run, a.only and a.only.split(","))
            return 0
        if a.script:
            acts = script(a.script) * a.times
        elif a.replay:
            with open(a.replay) as f:
                acts = json.load(f)["actions"][a.first:a.last] * a.times
        else:
            acts = make(names, a.seed, a.count)
        state = None if a.no_restore else uitest.State(run.r)
        base = state and state.nondefault()
        if a.pos:
            lat, lon = (round(float(x) * 1e7) for x in a.pos.split(","))
            acts = [x for i, y in enumerate(acts) for x in ([["pos", struct.pack("<iihHH", lat + i * 500, lon + i * 900, 70, 10, 0).hex()], y] if i % 10 == 0 else [y])]
        run.save(acts, dict(scenarios=names, seed=a.seed, build=run.r.build, with_=a.with_))
        for s in filter(None, (x.strip() for x in a.with_.split(";"))):
            run.do(["cmd", "set " + s])
        bt = None
        if a.bt:
            bt = threading.Thread(target=bt_worker, args=(run, a.bt, a.seed, stop), daemon=True)
            bt.start()
        end = time.time() + a.minutes * 60
        try:
            for i, act in enumerate(acts):
                if time.time() > end:
                    break
                try:
                    run.step(i, act)
                except Restarted as e:
                    crashes += 1
                    run.crashed(e)
                    if not a.keep_going or "no answer" in str(e):
                        break
                    time.sleep(SETTLE_S)
                    run.last_info = run.info()
            else:
                i += 1
            if not crashes:
                try:
                    run.check_alive()
                except Restarted as e:
                    crashes += 1
                    run.crashed(e)
        finally:
            stop.set()
            if bt:
                bt.join(60)
            run.report()
            if state and not (crashes and "no answer" in open(os.path.join(run.dir, "crash.txt")).read()):
                if crashes:
                    time.sleep(SETTLE_S)
                notes = []
                run.r.keys("BACK:long")
                put = state.restore(notes, base)
                run.say(f"put back {len(put)} settings and slots" + "".join(f"; {n}" for n in notes))
        run.say(f"{crashes} restarts; {run.dir}")
        return 1 if crashes else 0
    finally:
        run.r.close()
        if sim:
            sim.terminate()


if __name__ == "__main__":
    sys.exit(main())
