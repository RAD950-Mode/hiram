"""The frequency counter's tone on a radio with the bladeRF (TSRCH-17, TSRCH-18; ferrite#775): carriers a few hundred
Hz off their channel, with and without a tone, on 70 cm.

  counttone.py PORT [--p DB] [--repeat N]

The files (sqgen.py, 6 s of carrier each, copied to XEON:/tmp/sq/):
  (all with --db 3: the counter needs it at bench distance)
  for x in "ct100 --ctcss 100" "ct88 --ctcss 88.5" "ct218 --ctcss 218.1" "ctd23 --dcs 023" "ctd23i --dcs 023 --inv" "ctnone"

At bench distance the bladeRF is weak for the counter, and the chip then reads some kHz low (446.475: 5; 440.1: 14 on
Dec 22, 2026; `raw` in the readback), so a row takes a channel within 7.5 kHz. A radio keyed close by reads within a few
hundred Hz. Amateur frequencies only.

D023 inverted is D047 normal on the air. The chip's scan doesn't lock on 233.6 Hz and up.

Each row: how long after the carrier the frequency and the tone showed. Then a copy: OK sets the frequency and RX tone,
BACK leaves TX. Never keys. Slot A is left changed: what it was is printed at the end.
"""
import argparse, sys, time

from sqreg import Bench, blade, counter_line

CASES = [("ct88s", "T 88.5"), ("ct100", "T 100.0"), ("ct88", "T 88.5"), ("ct218", "T 218.1"), ("ctd23", "D023N"), ("ctd23i", "D047N"), ("ctnone", "none")]
CH, OFF = 446.475, 0.00027


def fields(b):
    import shlex
    for ln in b.r.ui_text().splitlines():
        if ln.startswith("counter "):
            return dict(x.split("=", 1) for x in shlex.split(ln)[1:] if "=" in x)
    return {}


def case(b, name, want, p):
    proc = blade(name, p, mhz=CH + OFF)
    t0, tf, tt, freqs, raws, tone, keyed = time.time(), None, None, set(), set(), "", False
    while proc.poll() is None:
        c = fields(b)
        now = time.time() - t0
        if c.get("live") == "1" and float(c.get("freq", 0)):
            tf = tf or now
            freqs.add(c["freq"])
            raws.add(round(int(c.get("raw", 0)) / 100 - (CH + OFF) * 1000, 1))
            if c.get("tone") and not tt:
                tt, tone = now, c["tone"]
        keyed |= b.status()["keyed"] is not None
        time.sleep(0.03)
    after = fields(b)
    ok = bool(freqs) and all(abs(float(f) - CH) <= 0.0075 for f in freqs) and tone == want and after.get("tone") == want and not keyed
    dt = f"{tt - tf:.2f} s later" if tt else "never"
    b.record(f"{name}: {want}", ok, f"freq {sorted(freqs)} ({sorted(raws)} kHz off) at {tf and round(tf, 2)} s, tone {tone!r} {dt}, after it {after.get('tone')!r}, keyed {keyed}")
    time.sleep(2.6)  # the carrier forgotten


def main():
    a = argparse.ArgumentParser()
    a.add_argument("port")
    a.add_argument("--p", type=int, default=21)
    a.add_argument("--only", default="", help="comma list of files")
    a.add_argument("--repeat", type=int, default=1)
    o = a.parse_args()
    b = Bench(o.port)
    was = b.r.cmd("slot A")
    try:
        b.cmd("slot A vfo 446.0 nfm low tone off offset off")
        b.cmd("slot A active")
        b.home()
        b.r.keys("MENU 0 3 2")
        time.sleep(0.8)
        for _ in range(o.repeat):
            for name, want in [c for c in CASES if (c[0] in o.only.split(",") if o.only else c[0] != "ct88s")]:
                case(b, name, want, o.p)
        proc = blade("ct100", o.p, mhz=CH + OFF)
        t0 = time.time()
        while time.time() - t0 < 9 and fields(b).get("tone") != "T 100.0":
            time.sleep(0.05)
        b.r.keys("MENU")
        time.sleep(0.4)
        c = fields(b)
        ask, f = c.get("ask"), c.get("freq", "?")
        b.r.keys("BACK")
        time.sleep(0.4)
        s = b.r.cmd("slot A").strip()
        proc.wait()
        b.record("OK copies the channel and the RX tone, BACK leaves TX", ask == "1" and f in s and "rxtone=100.0" in s and "txtone=off" in s, f"ask {ask}; {s}")
    finally:
        b.home()
        print("slot A was:", was.strip())
    return any(not r["ok"] for r in b.results)


if __name__ == "__main__":
    sys.exit(main())
