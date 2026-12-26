"""The mode screens by their readback (chapters 19, 20, 20a, 21: XB-*, BCR-*, HF-*, SCOPE-*): HF mode's `hf` line,
a broadcast card's report (decision 352: no FM screen), the band scope's `scope` line, crossband's start page, and
the `mode=`/`fm=` the state line gives (MODE-1: which exclusive mode runs).

HF mode keeps its own VFO (the settings record, not in `dump`): every HF test puts the frequency and mode back
(`HfVfo`).
"""
import struct
import time

import ferrite_link as fl

from .core import test

QUIET = "146.55"


# ---- HF mode ----

def hf_line(u):
    return u["hf"] or {}


def hf_open(t):
    """MENU 0 3 3, past the SSB patch's load (HF-3): the readback's `hf freq=...` line."""
    t.home()
    u = t.keys("OK 0 3 3")
    t.eq(u.id, "Hf", "MENU 0 3 3")
    return t.wait(hf_ready, timeout=20, what="HF mode loaded (the SSB patch streamed in)")


def hf_ready(u):
    """HF mode takes keys: its `hf freq=...` line, and past the load's hints (BACK "Cancel" alone, HF-3: keys are
    dropped then). Entering with the patch installed, the screen waits for the Radio task's first report before
    any `hf loading=N` shows, so the frequency line alone isn't enough."""
    return "freq" in hf_line(u) and [tuple(h) for h in u.hints] != [("BACK", "Cancel")]


def hf_type(t, mhz):
    """Types a frequency in MHz in HF mode: digits, * for the point, OK enters (VFO-24)."""
    whole, _, frac = f"{float(mhz):.5f}".partition(".")
    frac = frac.rstrip("0") or "0"
    seq = " ".join(whole) + " STAR " + " ".join(frac) + " OK"
    return t.keys(seq, settle=0.3)


def hf_loaded(t):
    """The screen once HF mode's SSB patch is in (HF-19: a change from AM to a sideband streams it, a few seconds on
    the radio; `hf loading=N` meanwhile, with no mode)."""
    return t.wait(hf_ready, timeout=20, what="HF loaded (the SSB patch streamed in)")


def need_patch(t):
    """The tests that go to a sideband need the SSB patch in the radio (without it: no_patch_no_ssb_modes)."""
    patch = t.keys("OK 0 9 8").row("SSB patch")["value"]
    t.home()
    t.need(patch == "Installed", f"no SSB patch in the radio ({patch!r}): AM only")


def hf_mode(t, want, tries=6):
    """SIDE2 until HF mode's mode is `want` (or it never comes: None; HF-12, decision 349), each change waited out
    past the patch's load."""
    u = hf_loaded(t)
    for _ in range(tries):
        if hf_line(u).get("mode") == want:
            return u
        t.keys("SIDE2", settle=0.25)
        u = hf_loaded(t)
    return u if hf_line(u).get("mode") == want else None


class HfVfo:
    """HF mode's VFO as a test found it, put back after (frequency, then the mode)."""

    def __init__(self, t):
        self.t = t
        h = hf_line(hf_open(t))
        self.freq, self.mode = h["freq"], h["mode"]

    def restore(self):
        t = self.t
        try:
            u = t.ui()
            if u.id != "Hf":
                u = hf_open(t)
            if hf_line(u).get("freq") != self.freq:
                hf_type(t, self.freq)
            hf_mode(t, self.mode)
            got = hf_line(t.ui())
            if (got.get("freq"), got.get("mode")) != (self.freq, self.mode):
                t.note(f"HF VFO left at {got.get('freq')} {got.get('mode')}, was {self.freq} {self.mode}")
        finally:
            t.home()


@test("HF-15", pages=("Hf",))
def hf_screen_shows_its_fields(t):
    """HF mode shows the frequency, band, mode, receiver, step, bandwidth and signal (SNR on the SI4732, an
    S-meter on chip 1), and the BFO offset in USB, LSB and CW only."""
    vfo = HfVfo(t)
    try:
        hf_type(t, 9.58)
        u = hf_mode(t, "AM")
        h = hf_line(u)
        t.eq((h["band"], h["rx"], h["mode"]), ("31 m", "SI4732", "AM"), "9.58 MHz AM")
        t.check(h["step"].endswith("kHz") and h["bw"].endswith("kHz"), "AM: a step and a bandwidth in kHz", h)
        t.check(h["signal"].startswith("S") and "SNR " in h["signal"], "the SI4732's signal: S units and its SNR", h["signal"])
        t.eq(h["bfo"], "", "no BFO in AM")
        u = hf_mode(t, "USB")
        if u is not None:
            t.check(hf_line(u)["bfo"].startswith("BFO "), "USB: the BFO offset", hf_line(u))
        else:
            t.note("no USB here (no SSB patch): the BFO line not checked")
        hf_type(t, 28.4)
        u = hf_mode(t, "FM")
        t.check(u is not None, "28.4 MHz offers FM", hf_line(t.ui()))
        h = hf_line(u)
        t.eq(h["rx"], "CHIP 1", "FM on 28.4 MHz: chip 1")
        t.check(h["signal"].startswith("S"), "chip 1's signal is an S-meter", h["signal"])
        t.eq(h["band"], "10 m", "the band")
    finally:
        vfo.restore()


@test("HF-9", "HF-10", pages=("Hf",))
def hf_receiver_follows_frequency_and_mode(t):
    """HF mode's receiver by range and mode: LW, MW and shortwave AM on the SI4732; USB, LSB, CW on it too (with
    the patch); from 18 MHz chip 1, FM and AM (decision 322, as stock)."""
    vfo = HfVfo(t)
    try:
        for mhz, band in ((0.198, "LW"), (0.909, "MW"), (9.58, "31 m"), (15.4, "19 m")):
            hf_type(t, mhz)
            u = hf_mode(t, "AM")
            h = hf_line(u)
            t.eq((h["band"], h["rx"]), (band, "SI4732"), f"{mhz} MHz AM")
        hf_type(t, 7.074)
        u = hf_mode(t, "USB")
        if u is not None:
            t.eq(hf_line(u)["rx"], "SI4732", "USB on 40 m: the SI4732")
        for mhz in (27.185, 28.4, 50.125):
            hf_type(t, mhz)
            u = hf_mode(t, "FM")
            t.check(u is not None, f"{mhz} MHz offers FM", hf_line(t.ui()))
            t.eq(hf_line(u)["rx"], "CHIP 1", f"{mhz} MHz FM: chip 1")
        hf_type(t, 27.185)
        u = hf_mode(t, "AM")
        t.eq(hf_line(u)["rx"], "CHIP 1", "AM on CB: chip 1")
    finally:
        vfo.restore()


@test("HF-10", "HF-10.1", pages=("Hf",))
def hf_no_ssb_from_18_mhz(t):
    """From 18 MHz chip 1 receives AM and FM, AM on 6 m included (HF-10, decision 322: chip 1 has no SSB; as
    stock). USB stays on the SI4732 up to 30 MHz, marked as an experiment, and isn't offered from 30 MHz (HF-10.1,
    decision 446)."""
    need_patch(t)
    vfo = HfVfo(t)
    try:
        hf_type(t, 50.4)
        u = hf_mode(t, "AM")
        t.eq(hf_line(u)["rx"], "CHIP 1", "AM on 50.4 MHz")
        t.eq(hf_mode(t, "USB"), None, "no USB on 6 m")
        hf_type(t, 21.2)
        u = hf_mode(t, "USB")
        t.check(u is not None, "USB offered on 15 m (HF-10.1)")
        if u is not None:
            t.eq(hf_line(u)["rx"], "SI4732 EXP", "15 m USB: the SI4732, marked experimental")
    finally:
        vfo.restore()


# HF-12: the filters widest first, per receiver (BW_NAMES in screens/hf.rs): the SI4732's AM, its SSB, chip 1.
HF_FILTERS = (("6 kHz", "4 kHz", "3 kHz", "2 kHz"), ("3 kHz", "2.2 kHz", "1.2 kHz", "0.5 kHz"), ("Wide", "Narrow"))


def hf_rx(h):
    """Which receiver's steps and filters HF mode uses (`Hf::rx`): 0 the SI4732 in AM, 1 in SSB or CW, 2 chip 1."""
    return 2 if h["rx"] == "CHIP 1" else 1 if h["mode"] in ("USB", "LSB", "CW") else 0


def step_hz(step):
    """An HF step's name ("12.5 kHz", "100 Hz") in Hz."""
    n, unit = step.split()
    return float(n) * (1000 if unit == "kHz" else 1)


@test("HF-12", pages=("More", "Hf", "Home", "Recall"))
def hf_keys(t):
    """HF mode's keys (decision 349): knob and ▲▼ tune by the step, SIDE2 + knob by 1 MHz, ◀▶ the step, SIDE1 the
    next band, SIDE2 the mode, * # the filter, digits a frequency (* point, OK enters), hold 7 the recent list, hold
    MENU the options (0 there the full menu); hold # stays key lock."""
    need_patch(t)
    vfo = HfVfo(t)

    def key(seq):  # a key, then the screen once loaded: a band or mode change may stream the SSB patch in (HF-19)
        t.keys(seq, settle=0.3)
        return t.wait(lambda u: "freq" in hf_line(u), timeout=20, what=f"{seq}: HF loaded")

    try:
        hf_type(t, 9.6)
        u = hf_mode(t, "AM")
        h = hf_line(u)
        step_khz = float(h["step"].split()[0]) if h["step"].endswith("kHz") else float(h["step"].split()[0]) / 1000
        f0 = float(h["freq"])
        u = t.keys("UP")
        t.check(abs(float(hf_line(u)["freq"]) - (f0 + step_khz / 1000)) < 1e-6, "▲: one step up", hf_line(u))
        u = t.knob(-2)
        t.check(abs(float(hf_line(u)["freq"]) - (f0 - step_khz / 1000)) < 1e-6, "knob -2: two steps down", hf_line(u))
        f1 = float(hf_line(u)["freq"])
        t.r.down("SIDE2")
        try:
            t.r.knob(1)
        finally:
            t.r.up("SIDE2")
        u = t.ui(0.3)
        t.check(abs(float(hf_line(u)["freq"]) - (f1 + 1.0)) < 1e-6, "SIDE2 + knob: 1 MHz", hf_line(u))
        b0 = hf_line(u).get("band", "")  # none between the broadcast bands (10.6 MHz here)
        u = key("SIDE1")
        t.check(hf_line(u).get("band", "") not in ("", b0), "SIDE1: the next band", (b0, hf_line(u)))
        # HF-12: ◀ a bigger step, ▶ a smaller, stopping at either end. The band may remember its largest step
        # (25 m in CW at 1 kHz on black): there ◀ stays put, ▶ goes down and ◀ comes back up.
        s0, rx = hf_line(u)["step"], hf_rx(hf_line(u))
        top = (10000, 1000, 25000)[rx]  # the largest of STEPS_AM, STEPS_SSB, STEPS_FM in screens/hf.rs
        if not t.can("LEFT"):
            t.note("no ◀ on this radio: the step keys not checked")
        elif step_hz(s0) >= top:
            u = key("LEFT")
            t.eq(hf_line(u)["step"], s0, f"◀ at the largest step ({s0}): stays put")
            u = key("RIGHT")
            t.check(step_hz(hf_line(u)["step"]) < step_hz(s0), "▶: a smaller step", (s0, hf_line(u)))
            u = key("LEFT")
            t.eq(hf_line(u)["step"], s0, "◀: the bigger step again")
        else:
            u = key("LEFT")
            t.check(step_hz(hf_line(u)["step"]) > step_hz(s0), "◀: a bigger step", (s0, hf_line(u)))
        # HF-12: * a narrower filter, # a wider one, stopping at either end (the band may remember its narrowest:
        # 25 m in CW at 0.5 kHz on black)
        bw0 = hf_line(u)["bw"]
        bws = HF_FILTERS[hf_rx(hf_line(u))]
        if bw0 == bws[-1]:
            u = key("STAR")
            t.eq(hf_line(u)["bw"], bw0, f"* at the narrowest filter ({bw0}): stays put")
            u = key("HASH")
            t.eq(hf_line(u)["bw"], bws[-2], "#: a wider filter")
            u = key("STAR")
            t.eq(hf_line(u)["bw"], bw0, "*: the narrower filter again")
        else:
            u = key("STAR")
            t.eq(hf_line(u)["bw"], bws[bws.index(bw0) + 1], "*: a narrower filter")
        m0 = hf_line(u)["mode"]
        u = key("SIDE2")
        t.check(hf_line(u)["mode"] != m0, "SIDE2: the next mode", (m0, hf_line(u)))
        u = t.keys("7 STAR 1")
        t.eq(hf_line(u)["entry"], "Go to 7.1 MHz", "digits and * type a frequency")
        u = t.keys("OK", settle=0.3)
        t.eq((hf_line(u)["freq"], hf_line(u)["entry"]), ("7.10000", ""), "OK enters it")
        u = t.press("7", long=True)
        t.eq(u.id, "Recall", "hold 7: the recent list")
        u = t.keys("BACK")
        t.eq(u.id, "Hf", "BACK: HF mode again")
        u = t.press("OK", long=True)
        t.eq([r["name"] for r in u.rows][:4], ["Step", "Bandwidth", "AGC", "Recent list"],
             "hold MENU: HF's options (LNA and fine tune hidden until SSB, HF-35)")
        u = t.keys("0")
        t.eq(u.id, "More", "0 there: the full menu")
        t.home()
        u = t.press("HASH", long=True)
        t.eq(u.bar["lock"], 1, "hold #: key lock, as everywhere")
        t.press("HASH", long=True)
    finally:
        vfo.restore()


@test("HF-31", pages=("Hf",))
def hf_seek(t):
    """Hold 3 seeks up, hold 1 down, in AM below 18 MHz (the SI4732's seek): it stops on a station and keeps the
    frequency, or gives up within 15 s; in USB or on chip 1 a toast says AM below 18 MHz only."""
    vfo = HfVfo(t)
    try:
        hf_type(t, 9.4)
        hf_mode(t, "AM")
        f0 = hf_line(t.ui())["freq"]
        u = t.press("3", long=True, settle=0.05)
        t.check(hf_line(u)["seek"] == 1 or hf_line(u)["freq"] != f0, "hold 3: seeking (or landed already)", hf_line(u))
        u = t.wait(lambda u: hf_line(u).get("seek") == 0, timeout=19, what="the seek ends (a station or 15 s)")
        f1 = hf_line(u)["freq"]
        t.note(f"seek up from {f0}: stopped at {f1}")
        t.check(float(f1) >= float(f0), "up: the frequency it stopped on is above (or it gave up there)", (f0, f1))
        time.sleep(0.5)
        t.eq(hf_line(t.ui())["freq"], f1, "HF mode keeps the frequency it stopped on")
        u = t.press("1", long=True)
        u = t.wait(lambda u: hf_line(u).get("seek") == 0, timeout=19, what="the seek down ends")
        t.check(float(hf_line(u)["freq"]) <= float(f1), "down: below", hf_line(u))
        if hf_mode(t, "USB") is not None:
            u = t.press("3", long=True)
            t.eq(u.toast, {"head": "Seek", "body": "AM below 18 MHz only"}, "USB: no seek, the toast says so")
            t.eq(hf_line(u)["seek"], 0, "and nothing seeks")
    finally:
        vfo.restore()


@test("HF-3", pages=("Group", "Hf"))
def hf_patch_load_back_cancels(t):
    """Opening HF mode on a sideband with the SSB patch streams it in behind a progress bar (`hf loading=N`); BACK
    during the load cancels and goes back one level (to Tools). Left in AM, entry streams nothing (HF-3), so the
    VFO goes to USB first and is put back after."""
    u = t.keys("OK 0 9")
    patch = u.row("SSB patch")["value"]
    t.need(patch == "Installed", f"no SSB patch to load ({patch!r}): nothing streams in")
    vfo = HfVfo(t)
    try:
        if float(vfo.freq) >= 30:
            hf_type(t, 14.2)
        t.check(hf_mode(t, "USB") is not None, "USB offered (left on a sideband, entry loads the patch)")
        t.home()
        t.keys("OK 0 3")
        u = t.keys("3", settle=0.05)
        t.check("loading" in hf_line(u), "the patch loading, with its progress", u.lines)
        u = t.keys("BACK")
        t.eq((u.id, u.title), ("Group", "Tools"), "BACK during the load: back one level")
        t.eq(u.state["mode"], "off", "HF mode stopped")
    finally:
        vfo.restore()


@test("INST-14", pages=("Group", "Hf"), sim_args=("--no-ssb-patch",))
def no_patch_no_ssb_modes(t):
    """Without the SSB patch HF mode offers no USB, LSB or CW: * cycles AM (and FM on chip 1's range) only; the
    rest works (tuning, bands)."""
    u = t.keys("OK 0 9")
    patch = u.row("SSB patch")["value"]
    t.need(patch != "Installed", "the SSB patch is installed (the check needs a radio without it)")
    vfo = HfVfo(t)
    try:
        for mhz in (7.074, 28.4):
            hf_type(t, mhz)
            seen = set()
            for _ in range(6):
                seen.add(hf_line(t.keys("SIDE2", settle=0.25))["mode"])
            t.check(not seen & {"USB", "LSB", "CW"}, f"{mhz} MHz: no USB, LSB or CW", seen)
        u = t.keys("SIDE1", settle=0.3)
        t.check(hf_line(u)["band"], "SIDE1 still steps the bands", hf_line(u))
    finally:
        vfo.restore()


# ---- FM broadcast ----

def bcast_line(u, slot="A"):
    """The broadcast card's report (`bcast A ...`, BCR-26): rds, stereo, dbuv, snr."""
    return u.bcast.get(slot, {})


def bcast_find_station(t, want=lambda b: b.get("rds"), seeks=12):
    """Slot A in the broadcast band and active: ▶ seeks (BCR-25) until its card has what `want` asks (RDS text by
    default); the readback then, or None. Decision 352: the slot is the receiver, there is no FM screen."""
    u = t.ui()
    for _ in range(seeks):
        if want(bcast_line(u)):
            return u
        f0 = u.cards["A"]["freq"]
        t.keys("RIGHT")
        u = t.wait(lambda u: u.cards["A"]["freq"] != f0, timeout=8, what="the seek lands")
        time.sleep(2.0)  # RDS needs a few seconds (BCR-30: radio text shown once complete)
        u = t.ui()
    return u if want(bcast_line(u)) else None


@test("BCR-2.2", "BCR-2.3", "BCR-26.2", "BCR-26.3", needs=("fm-station",), pages=("Home",))
def broadcast_rds_and_stereo(t):
    """A broadcast slot on a station with RDS shows its text (radio text, else the station name), and STEREO on a
    stereo station (the simulator's 98.1 MHz sends both)."""
    t.cmd("slot A vfo 98.1" if t.sim else "slot A vfo 88.1")
    t.home()
    u = bcast_find_station(t, lambda b: b.get("rds") and b.get("stereo") == 1)
    t.check(u is not None, "a station with RDS and the stereo pilot within 12 seeks", bcast_line(t.ui()))
    b = bcast_line(u)
    t.check(b["rds"].strip(), "its RDS text shows", b)
    t.eq(b["stereo"], 1, "STEREO")
    t.check(b["dbuv"] > 0, "a signal in dBuV", b)
    t.note(f"{u.cards['A']['freq']} MHz: {b['rds']!r}, {b['dbuv']} dBuV, SNR {b['snr']} dB")


def bcast_station(t):
    """A local station's frequency (MHz text): the simulator's 98.1, else one slot A's seek finds with RDS."""
    if t.sim:
        return "98.1"
    t.cmd("slot A vfo 88.1")
    t.home()
    u = bcast_find_station(t)
    t.need(u is not None, "no station with RDS found by seeking")
    return u.cards["A"]["freq"].split()[0]


@test("BCR-26.1", "BCR-26.2", "BCR-26.3", needs=("fm-station",), pages=("Fm", "Home"))
def broadcast_card_report(t):
    """A slot tuned to a local station: its card has the frequency, the signal (dBuV) and SNR, STEREO when the
    pilot is heard, and the RDS text (the radio text whole, else the station name, else none: "No RDS")."""
    f = bcast_station(t)
    t.cmd(f"slot A vfo {f}")
    t.home()
    t.wait(lambda u: u.bcast.get("A", {}).get("dbuv", 0) > 0, timeout=8, what="the broadcast card's report")
    time.sleep(3.0)  # the radio text whole (BCR-30)
    u = t.ui()
    a, b = u.cards["A"], u.bcast["A"]
    t.eq(a["kind"], "broadcast", f"A on {f}")
    t.check(a["freq"].startswith(f), "the card's frequency", a["freq"])
    t.check(b["dbuv"] > 0 and b["snr"] >= 0, "the signal and SNR", b)
    t.check(b["rds"], "the RDS text (radio text, else the station name)", b)


@test("BCR-26.6", "BCR-26.7", needs=("fm-station",), pages=("Home",))
def broadcast_text_on_each_layout(t):
    """The RDS text and the signal row on each home layout with the broadcast slot active (single + scope: the
    signal in dBuV with the SNR and STEREO, the text under them)."""
    f = bcast_station(t)
    t.cmd(f"slot A vfo {f}")
    time.sleep(3)
    for layout in ("Watch", "Watch + activity", "Single + scope"):
        t.set("0 7 2", layout)
        t.home()
        u = t.ui(1.0)
        t.eq(u.cards["A"]["kind"], "broadcast", f"{layout}: A is the broadcast card")
        b = u.bcast.get("A", {})
        t.check(b.get("rds") and b.get("dbuv", 0) > 0, f"{layout}: the RDS text and the signal", b)


@test("BCR-29.1", pages=("Counter", "Hf", "Home", "Scope", "ToneSearch"))
def mode_screens_stop_the_broadcast(t):
    """A broadcast slot playing (mode=fm): the band scope, tone search, the counter and HF mode each stop it while
    up (their own mode runs, fm=0); home again, it plays."""
    stopped = t.stop_scans()
    try:
        t.cmd(f"slot A vfo {'98.1' if t.sim else '100.1'}")
        u = t.wait(lambda u: u.state.get("mode") == "fm" and u.state.get("fm") == 1, timeout=5,
                   what="the broadcast slot plays")
        for keys, want in (("1:long", "scope"), ("OK 0 3 5", "tone"), ("OK 0 3 2", "counter"),
                           ("OK 0 3 3", "hf")):
            t.home()
            u = t.keys(keys, settle=0.5)
            u = t.wait(lambda u: u.state.get("mode") == want, timeout=5, what=f"{keys}: {want} runs")
            t.eq(u.state["fm"], 0, f"{keys}: the broadcast stopped")
            u = t.home()
            u = t.wait(lambda u: u.state.get("mode") == "fm" and u.state.get("fm") == 1, timeout=5,
                       what=f"after {keys}: the broadcast again")
    finally:
        t.put_back(stopped)


@test("BCR-29.2", pages=("Home",))
def strip_beside_the_broadcast(t):
    """Single + scope: with the broadcast slot active the broadcast takes the strip's place (mode=fm); with a
    normal slot active the strip sweeps (mode=strip) beside the broadcast, which plays on (fm=1)."""
    stopped = t.stop_scans()
    try:
        t.set("0 7 2", "Single + scope")
        t.cmd("slot A vfo 98.1" if t.sim else "slot A vfo 100.1")
        t.cmd(f"slot B vfo {QUIET}")
        t.cmd("slot A active")
        u = t.home()
        u = t.wait(lambda u: u.state.get("fm") == 1, timeout=5, what="A plays broadcast")
        time.sleep(1.5)
        u = t.ui()
        t.eq(u.state["mode"], "fm", "the broadcast slot active: no strip")
        t.cmd("slot B active")
        u = t.wait(lambda u: u.state.get("mode") == "strip", timeout=6, what="B active: the strip sweeps")
        t.eq(u.state["fm"], 1, "the broadcast plays on beside it")
    finally:
        t.put_back(stopped)


@test("BCR-29.4", "BCR-5", where="radio", slow=True, pages=("Home",))
def sleep_timer_mutes_the_broadcast_slot(t):
    """The sleep timer at its shortest quick-mutes the broadcast slot once its time is up (BCR-5, decision 352: there
    is no FM screen; ferrite#610: this test still opened one); tuned out of the band, the broadcast ends. Radio
    only: a quarter of an hour of wall clock; the host test (ferrite-app tests::bcast::sleep_timer_mutes_the_
    broadcast_slot) runs it on the simulated clock."""
    u = t.keys("OK 0 2 6 4")
    t.eq(u.sel["name"], "Sleep timer", "MENU 0 2 6 4")
    t.knob(1)
    shortest = t.get("0 2 6 4")
    t.note(f"sleep timer {shortest}")
    mins = float(shortest.split()[0])
    t.home()
    try:
        t.cmd("slot A vfo 98.1" if t.sim else "slot A vfo 100.1")
        t.cmd("slot A active")
        t.check(t.ui(1.0).state.get("fm") == 1, "slot A plays the broadcast", t.ui().state)
        u = t.wait(lambda u: u.cards["A"].get("state", "").lower() == "muted", timeout=mins * 60 + 10,
                   what="the sleep timer mutes the broadcast slot", every=2.0)
        t.cmd(f"slot A vfo {QUIET}")
        t.eq(t.ui(0.5).state["fm"], 0, "tuned out: it ends")
    finally:
        t.cmd("set 0 2 6 4 Off")
        t.cmd(f"slot A vfo {QUIET}")


# ---- The band scope ----

def scope_line(u):
    return u["scope"] or {}


@test("SCOPE-5", pages=("Home", "Scope"))
def scope_leaves_other_path_points_blank(t):
    """A sweep across 64 MHz (or 300 MHz) leaves the points needing the other relay state (or chip) blank: from
    63.9 MHz at 25 kHz, the 26 bars past 64 MHz; the relay (PC4, bench builds) doesn't move."""
    t.need(t.get("0 3 1 1") == "60" and t.get("0 3 1 2") == "25 kHz", "the scope's default 60 bars of 25 kHz")
    stopped = t.stop_scans()
    try:
        for f, need_blank in (("63.9", 26), ("299.9", 26)):
            t.cmd(f"slot A vfo {f}")
            t.cmd("slot A active")
            t.home()
            pc4 = t.pin("PC4") if t.r.bench and not t.sim else None
            t.press("1", long=True)
            u = t.wait(lambda u: scope_line(u).get("sweeps", 0) >= 2, timeout=10, what=f"{f}: two sweeps")
            s = scope_line(u)
            t.eq(s["blank"], need_blank, f"{f} MHz: the bars on the far side blank")
            if pc4 is not None:
                t.eq(t.pin("PC4"), pc4, f"{f} MHz: PC4 as before the sweep")
            t.home()
    finally:
        t.put_back(stopped)


@test("SCOPE-12.2", needs=("keyup",), pages=("Home", "Scope"))
def scope_ignores_ptt_while_sweeping(t):
    """The scope sweeping, a remote key-up: refused, the toast "Listen first: SIDE1 at the marker", keyed=- and
    never the Transmit screen (tx-dry or the simulator, on 145.495 MHz)."""
    stopped = t.stop_scans()
    try:
        t.cmd("slot A vfo 145.495 offset off")
        t.cmd("slot A active")
        t.home()
        t.press("1", long=True)
        t.wait(lambda u: scope_line(u).get("sweeps", 0) >= 1, timeout=10, what="the scope sweeping")
        refused, why = t.keyup_refused()
        u = t.ui(0.1)
        t.check(u.id == "Scope", "still the scope, not the Transmit screen", u.id)
        t.eq(u.state["keyed"], "-", "nothing keyed")
        t.check(u.toast and "Listen first" in u.toast["head"] + " " + u.toast["body"], "the toast", u.toast)
        t.note(f"refused: {why}")
    finally:
        t.put_back(stopped)


@test("SCOPE-13", pages=("Home", "Scope"))
def scope_pauses_watch_and_scan(t):
    """While the scope is open, watch and the scans pause (the bar's watch and scan icons go, mode=scope);
    leaving resumes them."""
    t.set("0 1 1", "A+B")
    u = t.home()
    w0 = u.bar["watch"]
    t.check(w0, "watch A+B shows in the bar", u.bar)
    u = t.press("1", long=True)
    u = t.wait(lambda u: u.state.get("mode") == "scope", timeout=5, what="the scope runs")
    t.eq((u.bar["watch"], u.bar["scan"]), (0, 0), "the scope open: watch and scan paused")
    u = t.home()
    u = t.wait(lambda u: u.bar["watch"] == w0, timeout=5, what="home: watch resumes")


@test("LINK-84", "LINK-84.1", "LINK-84.2", "LINK-84.4", pages=("More", "Home", "Scan", "Scope"))
def scope_by_the_link(t):
    """A remote head's scope: SCOPE start opens the radio's own scope at the centre asked for, its sweeps arrive as
    events with every bar in them, a new centre moves it, and stop goes back home; opened again, BACK on the radio
    leaves it and the head is told; a start from a menu is refused."""
    link = t.r.link
    start = lambda mhz: link.ask(fl.SCOPE, struct.pack("<BIHB", fl.SCOPE_START, round(mhz * 1e5), 0, 0))
    read = lambda: fl.parse_scope(link.ok(fl.SCOPE))

    def sweep(h0, what):
        join, end = fl.ScopeJoin(), time.time() + 10
        while time.time() < end:
            link.answers()
            while link.events:
                _, p = link.events.pop(0)
                if p[0] == fl.EV_SCOPE:
                    h = fl.parse_scope(p[1:])
                    if h["centre"] != h0["centre"]:
                        continue  # a sweep of the centre before, on its way when it moved
                    whole = h["sweep"] and join.add(h)
                    if whole:
                        t.eq((h["centre"], h["bars"]), (h0["centre"], h0["bars"]), what)
                        return whole["sweep"]
            time.sleep(0.05)
        t.check(False, f"{what}: a sweep within 10 s")

    stopped = t.stop_scans()
    try:
        t.home()
        t.check(not read()["running"], "off at home")
        s, rest = start(145.0)
        t.eq(s, 0, "started")
        h = fl.parse_scope(rest)
        t.eq((h["running"], h["yours"], h["centre"]), (True, True, 145_000_000), "it runs, this session's")
        u = t.wait(lambda u: u.id == "Scope" and u.state.get("mode") == "scope", timeout=5, what="the radio's scope is up")
        _, per, _, levels = sweep(h, "145 MHz")
        t.eq(len(levels) * per, h["bars"], "every bar")
        h = fl.parse_scope(start(146.0)[1])
        t.eq(h["centre"], 146_000_000, "moved")
        sweep(h, "146 MHz")
        t.check(not fl.parse_scope(link.ok(fl.SCOPE, bytes([fl.SCOPE_STOP])))["running"], "stopped")
        t.wait(lambda u: u.id == "Home", timeout=3, what="back home")
        start(145.0)
        link.events.clear()
        u = t.keys("BACK")
        t.eq(u.id, "Home", "BACK leaves it")
        t.check(not read()["running"], "and the head knows")
        t.keys("OK 0")
        s, rest = start(145.0)
        t.eq((s, bytes(rest)), (9, b"the radio is in a menu: home first"), "refused from a menu")
    finally:
        link.ask(fl.SCOPE, bytes([fl.SCOPE_STOP]))
        t.home()
        t.put_back(stopped)


@test("SCOPE-3", "SCOPE-8", "SCOPE-15", pages=("Home", "Scope"))
def scope_gain_and_setting_keys(t):
    """On the scope: up lowers the scale 5 dB by hand (manual=1, the readout's two ends 5 dB down), 9 is autogain
    again; 1 steps Bars (60 to 120) and 3 steps Step (25 to 50 kHz), each with its popup; 0 opens an empty centre
    entry."""
    t.need(t.get("0 3 1 1") == "60" and t.get("0 3 1 2") == "25 kHz", "the scope's default 60 bars of 25 kHz")
    try:
        t.home()
        t.press("1", long=True)
        u = t.wait(lambda u: scope_line(u).get("sweeps", 0) >= 1, timeout=10, what="a sweep")
        t.eq(scope_line(u).get("manual"), 0, "autogain at first")
        u = t.keys("UP")
        s = scope_line(u)
        t.eq(s.get("manual"), 1, "up: manual gain")
        lo, hi = (int(x) for x in s["scale"].split()[0].split("/"))
        t.eq(hi - lo, 56, "autogain's 56 dB span kept")
        u = t.keys("9")
        t.eq(scope_line(u).get("manual"), 0, "9: autogain again")
        u = t.keys("1")
        t.eq(scope_line(u).get("bars"), 120, "1: the next Bars")
        t.check(u.toast and u.toast["head"] == "Bars", "the Bars popup", u.toast)
        u = t.keys("3")
        t.eq(scope_line(u).get("step"), 50000, "3: the next Step")
        u = t.keys("0")
        t.eq((u.id, u["entry"]["args"][0]), ("Entry", ""), "0: the centre's entry, empty")
    finally:
        t.home()
        t.set("0 3 1 1", "60")
        t.set("0 3 1 2", "25 kHz")


# ---- The crossband repeater's start page ----

def xb_checks(u):
    return [ln.split(" ", 2)[1:] for ln in u.lines if ln.startswith("check ")]


@test("XB-18", "SAFE-12.3", needs=("tx", "tx-dry"), pages=("Crossband",))
def crossband_start_checks(t):
    """The crossband start page checks transmit on each side's receive frequency: a side with a shift warns
    "Simplex: shifts are ignored" and the check is on the receive frequency; a side outside the band plan
    (160.000 MHz) fails, naming the side, and # can't start it (a remote # meets the same checks: XB-20.2). On
    1.25 m the band plan allows it."""
    t.cmd("slot A vfo 145.495 offset -0.6")
    t.cmd("slot B vfo 446.475 offset off")
    u = t.keys("OK 0 3 4")
    t.eq(u.id, "Crossband", "MENU 0 3 4")
    rows = {r["name"]: r["value"] for r in u.rows}
    t.need(rows.get("Side 1", "").startswith("A ") and rows.get("Side 2", "").startswith("B "),
           f"crossband's sides are A and B here ({rows.get('Side 1')}, {rows.get('Side 2')})")
    t.eq(rows["Side 1"], "A 145.49500", "side 1 shows A's receive frequency")
    checks = xb_checks(u)
    t.check(["warn", '"Simplex: shifts are ignored"'] in checks, "A's shift: the simplex warning", checks)
    t.check(not any(k == "fail" for k, _ in checks), "145.495 with a -600 kHz shift: the receive frequency is "
            "checked (144.895 would be checked too, and both are in the band plan)", checks)
    t.home()
    t.cmd("slot A vfo 160.000 offset off")
    u = t.keys("OK 0 3 4")
    checks = xb_checks(u)
    t.check(["fail", '"Side 1 can\'t transmit there"'] in checks, "side 1 on 160.000 MHz: refused, naming it", checks)
    u = t.keys("HASH")
    t.eq(u.state["mode"], "off", "# starts nothing")
    t.home()
    t.cmd("slot A vfo 222.000 offset off")
    u = t.keys("OK 0 3 4")
    t.note(f"222.000 MHz: {xb_checks(u)}")


def xb_line(u):
    return u["xb"] or {}


def xb_sides(t):
    """The repeater's sides on the two approved test frequencies (A 145.495, B 446.475, no tones, low power), so a
    start from the PC can only ever relay there; the runner puts the slots back."""
    t.cmd("slot A vfo 145.495 fm low tone off offset off")
    t.cmd("slot B vfo 446.475 fm low tone off offset off")


@test("XB-20.1", "XB-20.2", "XB-20.4", "XB-20.5", needs=("tx-dry", "keyup"), pages=("Crossband", "Home"))
def crossband_from_the_link(t):
    """`xb start` from home opens the repeater's screen and starts it (`xb running=1`, by=cmd:...); `xb` says so;
    SIDE1 held listens without stopping it (listen=1); a digit stops it and does nothing else (the start page stays,
    a toast); remote keys' # on the start page starts it again (by=keys:...), and `xb stop` stops it. On the radio
    only on tx-dry (PA held at 0) and on the two approved test frequencies."""
    xb_sides(t)
    t.home()
    ok, out = t.cmd_err("xb start")
    t.check(ok, "xb start", out)
    u = t.ui()
    t.eq(u.id, "Crossband", "its screen is up (XB-20.4)")
    x = xb_line(u)
    t.eq(x.get("running"), 1, "running")
    t.check(str(x.get("by", "")).startswith("cmd:"), "started by the command (XB-20.6's by=)", x)
    t.eq(u.hint("Any key"), "Stop", "any key stops")
    t.check(t.cmd("xb").startswith("Crossband: running"), "xb tells", t.cmd("xb"))
    u = t.keys("SIDE1:down")
    t.eq(xb_line(u).get("listen"), 1, "SIDE1 held: listening (XB-15)")
    t.eq(xb_line(u).get("running"), 1, "SIDE1 doesn't stop it")
    u = t.keys("SIDE1:up")
    t.eq(xb_line(u).get("listen"), 0, "let go: not listening")
    u = t.keys("5")
    t.eq(xb_line(u).get("running"), 0, "a digit stops it (XB-20.5)")
    t.eq(u.id, "Crossband", "and does nothing else: the start page")
    t.check(u.toast and u.toast["head"] == "Repeater stopped", "a toast says so", u.toast)
    u = t.keys("HASH")
    x = xb_line(u)
    t.eq(x.get("running"), 1, "remote keys' # starts it (XB-20.2)")
    t.check(str(x.get("by", "")).startswith("keys:"), "started by remote keys", x)
    t.check(t.cmd("xb stop").startswith("Crossband stopped"), "xb stop", None)
    t.eq(xb_line(t.ui()).get("running"), 0, "stopped")
    ok, out = t.cmd_err("xb stop")
    t.check(not ok and "isn't running" in out, "xb stop again: refused", out)
    t.home()


@test("XB-20.6", needs=("tx-dry", "cablelog"), where="radio", pages=("Crossband", "Home"))
def crossband_starts_and_stops_logged(t):
    """Over Bluetooth with the cable log on: `xb start` logs "xb: started by cmd:bt", a remote digit "xb: stopped by
    keys:bt: a key", a remote # "xb: started by keys:bt" and `xb stop` "xb: stopped by cmd:bt: xb stop"."""
    import re
    xb_sides(t)
    t.home()
    log = t.cable_log()
    steps = (("cmd", "xb start", r"xb: started by cmd:bt"), ("keys", "5", r"xb: stopped by keys:bt: a key"),
             ("keys", "HASH", r"xb: started by keys:bt"), ("cmd", "xb stop", r"xb: stopped by cmd:bt: xb stop"))
    for how, what, want in steps:
        t0 = time.time()
        if how == "cmd":
            t.cmd(what)
        else:
            t.keys(what)
        t.check(log.wait(re.escape(want), t0, 5), f"{what}: {want!r} in the cable log",
                [ln for _, ln in log.since(t0)][-6:])
    t.home()


@test("HF-19", pages=("Group", "Hf"))
def hf_patch_streams_on_each_entry(t):
    """With the SSB patch installed every entry into HF mode streams it in (the load's progress, `hf loading=N`,
    shows each time); a change between USB, LSB and CW keeps it (no load), and only a change from AM back to a
    sideband loads it again (HF-19: AM powers the chip up without it)."""
    u = t.keys("OK 0 9")
    t.need(u.row("SSB patch")["value"] == "Installed", "no SSB patch")
    vfo = HfVfo(t)
    try:
        # A sideband to enter on: an HF VFO left in AM (by an earlier test or by hand) powers up without the patch.
        hf_type(t, 7.1)
        t.check(hf_mode(t, "USB") is not None, "USB on 7.1 MHz (the patch installed)", hf_line(t.ui()))
        for i in range(2):
            t.home()
            t.keys("OK 0 3")
            u = t.keys("3", settle=0.05)
            t.check("loading" in hf_line(u), f"entry {i + 1}: the patch streams in", u.lines)
            t.wait(lambda u: "freq" in hf_line(u), timeout=20, what="loaded")
        bad = []
        for _ in range(5):
            was = hf_line(t.ui(0.05)).get("mode")
            t.r.press("SIDE2")
            got = [hf_line(t.ui(0.05)) for _ in range(3)]
            if was != "AM" and any("loading" in h for h in got):
                bad.append((was, got))
            t.wait(lambda u: "freq" in hf_line(u), timeout=20, what="loaded")
        t.check(not bad, "USB, LSB and CW changes: no load again (only from AM)", bad[:2])
    finally:
        vfo.restore()
