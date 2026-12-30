#!/usr/bin/env python3
"""The scanner put through every kind of signal, on a radio: a bladeRF plays them (tone, no tone, the wrong tone, DCS both
ways round, AM on an FM channel, bursts, next-door carriers, several at once) while the radio scans a test zone, and each
case says whether the scan must stop, where, or must go past (SCAN-20.4, SCAN-28, SCAN-29).

    scantest.py PORT [--watch Off,A+B] [--only WORD] [--level DB]      # FERRITE_XEON: the ssh host with the bladeRF

The radio only listens (a bench build with Dry TX on). Amateur 70 cm only. The zone, channels and settings it changes are
put back at the end. Results: a line a case, then the failures."""
import argparse
import contextlib
import json
import os
import queue
import re
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
import ferrite_link  # noqa: E402

HOST = os.environ.get("FERRITE_XEON", "xeon")
PY = os.environ.get("FERRITE_XEON_PY", "python3")
CENTRE = 443_600_000
ZONE = "SCANTEST"
# (number, name, MHz, fields): none is the mirror of another about the centre (the bladeRF leaves a faint image there)
CHANS = [
    (901, "PLAIN", 443.200, "mode=NFM"),
    (902, "T100", 443.325, "mode=NFM rxtone=100.0"),
    (903, "D023N", 443.450, "mode=NFM rxtone=D023N"),
    (904, "AM", 443.700, "mode=AM"),
    (905, "T88", 443.825, "mode=FM rxtone=88.5"),
    (906, "D047I", 443.975, "mode=NFM rxtone=D047I"),
    (907, "QUIET2M", 145.495, "mode=NFM"),
    (908, "QUIETAIR", 118.950, "mode=AM"),
]
AT = {name: round(mhz * 1e6) - CENTRE for _, name, mhz, _ in CHANS}


def sig(at, off=0, **kw):
    return {"off": AT[at] + off, "mod": "fm", "tone": 1000, **kw}


# name: (signals, the channel it must stop on; None: it must go past; a set: any of these)
CASES = {
    # a channel without a tone stops on any carrier
    "plain-voice": ([sig("PLAIN")], "PLAIN"),
    "plain-silent-carrier": ([sig("PLAIN", tone=None)], "PLAIN"),
    "plain-with-ctcss": ([sig("PLAIN", ctcss=100.0)], "PLAIN"),
    "plain-with-dcs": ([sig("PLAIN", dcs="023N")], "PLAIN"),
    "plain-am-signal": ([sig("PLAIN", mod="am")], "PLAIN"),
    "plain-weak": ([sig("PLAIN", db=-12)], "PLAIN"),
    # a CTCSS channel: its own tone only
    "ctcss-right": ([sig("T100", ctcss=100.0)], "T100"),
    "ctcss-right-no-voice": ([sig("T100", tone=None, ctcss=100.0)], "T100"),
    "ctcss-right-weak": ([sig("T100", ctcss=100.0, db=-12)], "T100"),
    "ctcss-none": ([sig("T100")], None),
    "ctcss-silent-carrier": ([sig("T100", tone=None)], None),
    "ctcss-next-tone": ([sig("T100", ctcss=103.5)], None),
    "ctcss-far-tone": ([sig("T100", ctcss=162.2)], None),
    "ctcss-gets-dcs": ([sig("T100", dcs="023N")], None),
    "ctcss-gets-am": ([sig("T100", mod="am")], None),
    "ctcss-wide-right": ([sig("T88", ctcss=88.5)], "T88"),
    "ctcss-wide-wrong": ([sig("T88", ctcss=100.0)], None),
    "ctcss-late": ([sig("T100", ctcss=100.0, late=1.0)], "T100"),
    # a DCS channel (D047I and D023N are the same bits on the air, TONE-20.5): its own code, its own way round
    "dcs-right": ([sig("D023N", dcs="023N")], "D023N"),
    "dcs-right-no-voice": ([sig("D023N", tone=None, dcs="023N")], "D023N"),
    "dcs-inverted": ([sig("D023N", dcs="023I")], None),
    "dcs-other-code": ([sig("D023N", dcs="114N")], None),
    "dcs-none": ([sig("D023N")], None),
    "dcs-gets-ctcss": ([sig("D023N", ctcss=100.0)], None),
    "dcs-gets-am": ([sig("D023N", mod="am")], None),
    "dcs-inverted-channel": ([sig("D047I", dcs="047I")], "D047I"),
    "dcs-inverted-channel-gets-n": ([sig("D047I", dcs="047N")], None),
    # an AM channel
    "am-right": ([sig("AM", mod="am")], "AM"),
    "am-silent-carrier": ([sig("AM", mod="cw", tone=None)], "AM"),
    "am-gets-fm": ([sig("AM")], "AM"),
    # near misses
    "next-door-12k5": ([sig("PLAIN", 12_500)], None),
    "next-door-25k": ([sig("PLAIN", 25_000)], None),
    "between-channels": ([sig("PLAIN", 60_000)], None),
    "off-by-2k": ([sig("PLAIN", 2_000)], "PLAIN"),
    # coming and going
    "bursts-half-second": ([sig("PLAIN", on=0.5, period=1.0)], "PLAIN"),
    "bursts-150ms": ([sig("PLAIN", on=0.15, period=0.5)], "PLAIN"),
    # several at once: past the wrong ones, onto the right one
    "wrong-tone-then-right": ([sig("T100", ctcss=88.5), sig("T88", ctcss=88.5)], "T88"),
    "all-wrong": ([sig("T100"), sig("D023N", ctcss=100.0), sig("T88", dcs="023N"), sig("D047I", dcs="114N")], None),
    "wrong-everywhere-but-am": ([sig("T100"), sig("D023N"), sig("T88"), sig("AM", mod="am")], "AM"),
    "everything-right": ([sig("PLAIN"), sig("T100", ctcss=100.0), sig("D023N", dcs="023N"), sig("AM", mod="am")],
                         {"PLAIN", "T100", "D023N", "AM"}),
    "nothing": ([], None),
}


class Blade:
    """One bladeRF-cli kept open on the ssh host, so a signal starts in a fraction of a second."""
    DIR = "/tmp/scantest"

    def __init__(self, level, cases=None, secs=3):
        self.cases = CASES if cases is None else cases
        self.secs = secs
        self.make()
        self.p = subprocess.Popen(["ssh", HOST, "stdbuf -oL bladeRF-cli -i 2>&1"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True)
        self.out = queue.Queue()
        threading.Thread(target=lambda: [self.out.put(x) for x in self.p.stdout], daemon=True).start()
        self.say(f"set frequency tx {CENTRE}", "set samplerate tx 1000000", "set bandwidth tx 1500000",
                 f"set txvga1 {level}", "set txvga2 0")
        self.on = False
        self.must("Idle")

    def say(self, *lines):
        self.p.stdin.write("".join(x + "\n" for x in lines))
        self.p.stdin.flush()

    def make(self):
        """The cases' files, made on the machine with the bladeRF."""
        subprocess.run(["scp", "-q", os.path.join(HERE, "scangen.py"), f"{HOST}:/tmp/scangen.py"], check=True)
        spec = json.dumps({n: s for n, (s, _) in self.cases.items() if s})
        subprocess.run(["ssh", HOST, f"{PY} /tmp/scangen.py {self.DIR} {self.secs}"], input=spec, text=True, check=True)

    def must(self, state):
        """The transmitter's own word that it is Running or Idle; a refused command ends the test (a start is refused
        until a "tx wait" follows the stop, and a case would play nothing)."""
        self.say("tx")
        end = time.time() + 12
        while time.time() < end:
            try:
                x = self.out.get(timeout=0.5)
            except queue.Empty:
                continue
            if "rror:" in x and "None" not in x:
                raise RuntimeError(f"bladeRF: {x.strip()}")
            if "State:" in x:
                if state in x:
                    return
                raise RuntimeError(f"bladeRF: {x.strip()}, not {state}")
        raise RuntimeError("bladeRF: no answer")

    def play(self, name):
        self.stop()
        if self.cases[name][0]:
            self.say(f"tx config file={self.DIR}/{name}.sc16 format=bin repeat=0 samples=8192 buffers=32 xfers=16", "tx start")
            self.on = True
            self.must("Running")
            time.sleep(0.5)

    def stop(self):
        if self.on:
            self.say("tx stop", "tx wait")
            self.on = False
            self.must("Idle")

    def close(self):
        self.stop()
        try:
            self.say("quit")
            self.p.wait(5)
        except Exception:
            self.p.kill()
        subprocess.run(["ssh", HOST, f"rm -rf {self.DIR} /tmp/scangen.py /tmp/watchgen.py /tmp/aprsgen.py"])


class Radio:
    def __init__(self, port):
        self.r = ferrite_link.Radio(port)

    def cmd(self, line):
        o = self.r.cmd(line)
        return "\n".join(map(str, o)) if isinstance(o, (list, tuple)) else str(o)

    def ui(self):
        o = self.r.ui_text(0)
        return "\n".join(map(str, o)) if isinstance(o, (list, tuple)) else str(o)

    def card(self, letter="A"):
        for line in self.ui().splitlines():
            if line.startswith(f"card {letter} "):
                d = dict(re.findall(r'(\w+)="([^"]*)"', line))
                d.update(re.findall(r'(\w+)=([^"\s]+)', line))
                return d
        return {}

    def scanning(self):
        return "scanning" in self.cmd("slot").splitlines()[0]

    def scan(self, on):
        if self.scanning() != on:
            self.r.keys("SIDE2")
        self.r.keys("BACK:long")

    def get(self, path):
        # (Low Power Mode reads "Auto: on" while it is in it; the choice is "Auto")
        return re.sub(r" \(.*\)$|: on$", "", self.cmd(f"get {path}").split(": ", 1)[-1].strip())

    def pick_zone(self, name):
        """The Zones page with the last zone called `name` selected; False when there is none."""
        self.r.keys("BACK:long")
        time.sleep(0.6)
        self.r.keys("MENU 0 2 3")
        time.sleep(0.6)
        rows = [x for x in self.ui().splitlines() if x.startswith("row ")]
        at = [i for i, x in enumerate(rows) if f'"{name}" ' in x]
        sel = [i for i, x in enumerate(rows) if re.search(r"\bsel\b", x)]
        if not at or not sel:
            return False
        for _ in range(abs(at[-1] - sel[0])):
            self.r.keys("DOWN" if at[-1] > sel[0] else "UP")
            time.sleep(0.2)
        rows = [x for x in self.ui().splitlines() if x.startswith("row ")]
        return bool(re.search(rf'"{name}" .*\bsel\b', rows[at[-1]]))

    def zone_number(self, name):
        m = re.search(rf'^zone (\d+) "{name}"', self.cmd("dump"), re.M)
        return int(m.group(1)) if m else None

    def drop_zones(self, name):
        """Every zone of this name deleted, by keys on the Zones page, only ever with it selected: the last first (the
        store frees a zone's number only at the end of the list)."""
        for _ in range(8):
            if self.zone_number(name) is None or not self.pick_zone(name):
                break
            self.r.keys("STAR")
            time.sleep(0.4)
            self.r.keys("OK")
            time.sleep(0.8)
        self.r.keys("BACK:long")


def watch_scan(radio, secs):
    """What the scan did: (stopped on, after s, the longest it stood on one channel)."""
    names = {f"{mhz:.5f}": name for _, name, mhz, _ in CHANS}
    t0, last, since, longest = time.time(), None, time.time(), 0
    while time.time() - t0 < secs:
        c = radio.card()
        f = c.get("freq")
        if not f:
            continue
        now = time.time()
        if f != last:
            last, since = f, now
        stood = now - since
        longest = max(longest, stood)
        if stood > 1.2:
            rx = [radio.card() for _ in range(6)]  # is it receiving there, or only sitting on it?
            at = {x.get("freq") for x in rx}
            return names.get(f, f), since - t0, stood, f"rx {sum(x.get('rx') == '1' for x in rx)}/6" + ("" if at == {f} else ", left")
    return None, None, longest, None


def parked(radio, name):
    """Does the channel open with the radio sitting on it, no scan? What a scan can be asked to catch."""
    n = next(n for n, x, *_ in CHANS if x == name)
    radio.scan(False)
    here = f"{next(m for i, _, m, _ in CHANS if i == n):.5f}"
    for _ in range(len(CHANS) + 1):
        if radio.card().get("freq") == here:
            break
        radio.r.keys("UP")
        time.sleep(0.4)
    time.sleep(1)
    c = []
    for _ in range(12):
        c.append(radio.card())
        time.sleep(0.2)
    if c[-1].get("freq") != here:
        return f"parked: not on {name} ({c[-1].get('freq')})"
    return f"parked there: rx {sum(x.get('rx') == '1' for x in c)}/12, S {c[-1].get('s')}"


@contextlib.contextmanager
def bench(port, extra=(), base=CHANS):
    """The radio on the test zone (`base` and `extra`), scanning nothing yet; everything put back after."""
    radio = Radio(ferrite_link.resolve_port(port, cable_only=True))
    if "On" not in radio.get("0 8 8 5"):
        sys.exit("Dry TX is off: not on this radio")
    slots = radio.cmd("slot").splitlines()
    before = {p: radio.get(p) for p in ("0 1 1", "0 5 4", "0 5 9 7", "0 5 3", "0 1 3", "0 1 2", "0 7 7 2")}
    chans = [*base, *extra]
    radio.drop_zones(ZONE)  # a cut-short run's
    z = len(re.findall(r"^zone ", radio.cmd("dump"), re.M)) + 1
    try:
        for p, v in (("0 5 3", "Off"), ("0 7 7 2", "Off"), ("0 1 3", "Off"), ("0 1 2", "Carrier drop")):
            radio.cmd(f"set {p} {v}")
        radio.cmd(f'zone {z} "{ZONE}"')
        for n, name, mhz, rest in chans:
            radio.cmd(f'ch {n} "{name}" {mhz} {rest} rxonly=on zone={z}')
        radio.cmd("slot B vfo 446.0 fm")
        radio.cmd("slot A active")
        assert radio.pick_zone(ZONE), "the test zone isn't on the Zones page"
        radio.r.keys("OK")
        time.sleep(1)
        assert "ch 90" in radio.cmd("slot").splitlines()[0], "slot A isn't on the test zone"
        yield radio
    finally:
        radio.scan(False)
        for x in slots:
            m = re.match(r"([ABC])\*?\s+vfo\s+(\S+)\s*mode=(\S+)", x)
            if m:
                radio.cmd(f"slot {m.group(1)} vfo {m.group(2)} {m.group(3).lower()}")
        for n, *_ in chans:
            radio.cmd(f"ch {n} delete")
        for p, v in before.items():
            try:
                radio.cmd(f"set {p} {v}")
            except ferrite_link.RadioError as e:
                print(f"not put back: {p} = {v}: {e}")
        radio.drop_zones(ZONE)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("port")
    ap.add_argument("--watch", default="Off,A+B")
    ap.add_argument("--only", default="")
    ap.add_argument("--level", type=int, default=-14, help="TXVGA1, dB")
    a = ap.parse_args()
    bad, ran = [], 0
    blade = None
    with bench(a.port) as radio:
        try:
            blade = Blade(a.level)
            for w in a.watch.split(","):
                radio.cmd(f"set 0 1 1 {w}")
                for name, (_, want) in CASES.items():
                    if a.only not in name:
                        continue
                    radio.scan(False)
                    blade.stop()
                    time.sleep(0.3)
                    blade.play(name)
                    radio.scan(True)
                    c = radio.card()
                    if c.get("scan") != "1":
                        sys.exit(f"{name}: the radio isn't scanning at home: {radio.ui().splitlines()[0]} {c}")
                    got, after, stood, state = watch_scan(radio, 4.0)
                    ok = got in want if isinstance(want, set) else got == want
                    ran += 1
                    line = (f"{'ok  ' if ok else 'FAIL'} {w:5} {name:28} want {str(want):8} got {str(got):9}"
                            + (f" after {after:.1f} s, {state}" if got else f" (longest stand {stood:.1f} s)"))
                    print(line, flush=True)
                    if not ok:
                        for x in sorted({got, *(want if isinstance(want, set) else [want])} & set(AT)):
                            line += f"\n         {x} {parked(radio, x)}"
                            print(line.splitlines()[-1], flush=True)
                        bad.append(line)
        finally:
            if blade:
                blade.close()
    print(f"\n{ran - len(bad)} of {ran} right")
    for x in bad:
        print(x)
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
