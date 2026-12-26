#!/usr/bin/env python3
"""What the real radio's screen shows against what the simulator draws, by a webcam aimed at the radio.

    tools/camera.py calibrate --port black          # find the panel in the picture, fit the camera's colours, save both
    tools/camera.py walk --port black               # every screen of the walk (tools/camwalk.py), then the report
    tools/camera.py walk --port black --only home,status
    tools/camera.py walk --port sim                 # the same walk between two simulators, no camera (the tool's own check)
    tools/uitest.py --port black --camera           # a UI test run: every new screen its tests reach is photographed
    tools/camera.py replay DIR [NAME ...]           # a saved run's screens again in the simulator: pictures, no radio
    tools/camera.py redraw --port black "MENU"      # a key's redraw in short exposures: when it starts and ends, tearing
    tools/camera.py judge DIR                       # a run's saved pictures compared again by today's camlook.py
    tools/camera.py report DIR                      # the report again from a run's folder

For each screen: the keys go to the radio and to a simulator started on the radio's own flash (tools/twin.py); the
radio's readback becomes the simulator's world (battery, signals, GPS, clock); the panel is photographed; the readback
is taken again, and what changed meanwhile is masked as moving; the simulator's picture is drawn as the camera would
see it and compared with the photo (tools/camlook.py). Two things are reported apart: `drawn`, where the radio says it
drew something else than the simulator (its own list of texts and fills, LINK-19.5: a state the simulator doesn't have),
and `panel`, where the picture differs though the lists agree (stale pixels, colours, a drawing fault).

A screen is `match` only when its photo was compared and nothing differed. `skipped` says why it wasn't compared.

The camera is a Logitech C920 on another computer (FERRITE_CAMERA=user@host:/dev/videoN). Only the panel's rectangle
(CROP) ever leaves ffmpeg there: whatever else is in the frame is never written, sent or shown.

Results: bench-results/<time>_camera_<build>/: report.html, results.json, shots/, and replay/ (the flash image, the keys
and the readbacks: not for publishing, it holds the radio's own settings and messages).
"""
import argparse
import base64
import concurrent.futures
import datetime
import html
import io
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import camlook  # noqa: E402
import ferrite_link as fl  # noqa: E402
import twin  # noqa: E402

FERRITE = os.path.dirname(HERE)
ROOT = os.path.dirname(FERRITE)
RESULTS = os.path.join(ROOT, "bench-results")
CAMERA = os.environ.get("FERRITE_CAMERA", "")  # user@host:/dev/videoN
CAL = os.path.expanduser("~/.config/ferrite/camera.json")
# The panel's rectangle in the 1920 x 1080 frame (w, h, x, y), with a few pixels of the bezel round it.
# FERRITE_CAMERA_CROP=w,h,x,y sets another when the camera or the radio has moved.
CROP = tuple(int(v) for v in os.environ.get("FERRITE_CAMERA_CROP", "700,760,340,80").split(","))
# The panel's corners in that rectangle, from the top left clockwise, as measured in the box (Dec 23, 2026): where
# `calibrate` starts looking.
QUAD = [[150, 48], [642, 28], [652, 725], [35, 730]]

# The RM-08's own: its panel lies on its side, and the camera stands elsewhere (Dec 23, 2026, in the box).
RM08_CROP = (960, 720, 520, 0)
RM08_QUAD = [[47, 30], [927, 21], [898, 690], [55, 678]]


def aim(radio):
    """The panel's shape, where the camera sees it and its calibration, for the radio in front of it."""
    global CROP, QUAD, CAL
    if radio == "rm08":
        camlook.panel(320, 240)
        CROP = CROP if "FERRITE_CAMERA_CROP" in os.environ else RM08_CROP
        QUAD, CAL = RM08_QUAD, os.path.expanduser("~/.config/ferrite/camera-rm08.json")


SLOWEST = 600  # the longest exposure `calibrate` takes: dark greys show, a full blue row isn't burnt out yet
# The focus is a little short of the sharpest (`find_focus`): there the panel's own pixels make stripes with the camera's
# in every filled row, 30 levels deep (measured Dec 23, 2026; in the box 7 short still showed them).
SHORT = 11


def say(*a):
    print(*a, flush=True)


# ---- The camera ----

class Camera:
    """The panel's rectangle of the camera's picture, streamed: `shot()` the mean of the next whole frames."""

    def __init__(self, where=CAMERA, exposure=500, gain=40, focus=57):
        if ":" not in where:
            sys.exit("FERRITE_CAMERA=user@host:/dev/videoN says where the camera is")
        self.host, _, self.dev = where.rpartition(":")
        self.focus, self.gain = focus, gain
        self.ctl = ["ssh", "-o", "BatchMode=yes", "-o", "ControlMaster=auto", "-o", "ControlPersist=60",
                    "-o", "ControlPath=~/.ssh/ferrite-cam-%C", self.host]
        self.set_exposure(exposure)
        w, h, x, y = CROP
        cmd = (f"exec ffmpeg -nostdin -loglevel error -f v4l2 -input_format mjpeg -video_size 1920x1080 -framerate 30 "
               f"-i {self.dev} -vf crop={w}:{h}:{x}:{y} -c:v mjpeg -q:v 2 -f image2pipe -")
        self.proc = subprocess.Popen(["ssh", "-o", "BatchMode=yes", self.host, cmd], stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL)
        self.frames, self.cond, self.dead = [], threading.Condition(), False
        threading.Thread(target=self._read, daemon=True).start()
        self.shot(after=time.time() + 1.5)  # the first frames come before the controls take

    def _v4l2(self, **kw):
        args = ",".join(f"{k}={v}" for k, v in kw.items())
        r = subprocess.run(self.ctl + [f"v4l2-ctl -d {self.dev} -c {args}"], capture_output=True, text=True, timeout=20)
        if r.returncode:
            raise OSError(f"camera: {r.stderr.strip() or 'no answer'}")

    def set_exposure(self, exposure):
        """In the camera's 0.1 ms steps (over 333 it sends fewer frames a second). Everything automatic off, the
        white balance too: its drift would read as a colour difference."""
        self._v4l2(focus_automatic_continuous=0, auto_exposure=1, white_balance_automatic=0)
        self._v4l2(focus_absolute=self.focus, exposure_time_absolute=exposure, gain=self.gain, white_balance_temperature=5000)
        self.exposure = exposure

    def _read(self):
        buf = b""
        while True:
            b = self.proc.stdout.read1(1 << 16)
            if not b:
                break
            buf += b
            while True:
                end = buf.find(b"\xff\xd9")
                if end < 0:
                    break
                jpg, buf = buf[buf.find(b"\xff\xd8"):end + 2], buf[end + 2:]
                with self.cond:
                    self.frames.append((time.time(), jpg))
                    del self.frames[:-240]
                    self.cond.notify_all()
        with self.cond:
            self.dead = True
            self.cond.notify_all()

    def lag(self):
        """How long after a change a frame that shows only what came after it arrives: its whole exposure, one frame
        waiting in the driver, the way here."""
        return max(self.exposure / 10000, 1 / 30) * 2 + 0.12

    def since(self, t, n):
        """The first `n` frames received after `t`."""
        end = time.time() + 6 + n * self.exposure / 5000
        with self.cond:
            while True:
                got = [f for f in self.frames if f[0] > t]
                if len(got) >= n:
                    return got[:n]
                if self.dead or time.time() > end:
                    raise OSError("the camera stopped")
                self.cond.wait(0.5)

    @staticmethod
    def pixels(jpg):
        return np.asarray(Image.open(io.BytesIO(jpg)).convert("RGB")).astype(float)

    def shot(self, after=None, n=6):
        """The panel's rectangle as it is from now on (or from `after`): the mean of `n` frames."""
        t = (after or time.time()) + self.lag()
        return np.mean([self.pixels(j) for _, j in self.since(t, n)], axis=0)

    def close(self):
        self.proc.kill()
        self.proc.wait()


class NoCamera:
    """The tool's own check (--port sim): the second simulator's picture instead of a photo."""
    exposure = 0

    def close(self):
        pass


# ---- The readbacks ----

# Numbers that move by themselves and aren't on the screen: left out when two readbacks are compared.
QUIET = re.compile(r" (?:frame|ago|mcu|switches|held_us|why|cpu|cpu24|cpu120|at24)=\S+")


def plain(text, texts=False):
    """A readback's lines to compare: the screen's own, without the counters; `texts`: only what was drawn (`t`)."""
    out = []
    for ln in text.splitlines():
        kind = ln.split(" ", 1)[0]
        if kind in ("audio", "decode", "restart") or (kind == "t") != texts:
            continue
        out.append(QUIET.sub("", ln))
    return out


# Live levels the simulator has no copy of (the radio's readback doesn't give them, or they change faster than a
# photograph): masked, only where they are drawn, each with its reason. By the readback's screen id; boxes are
# x0, y0, x1, y1, for the flavour named or for both.
LIVE = {
    "Scope": [dict(box=(0, 42, 240, 123), why="the band's levels, off the air"),
              dict(box=(0, 138, 240, 222), only="rt950", why="the waterfall: the same levels over time"),
              dict(box=(0, 137, 240, 184), only="rt950xl", why="the waterfall: the same levels over time"),
              dict(box=(172, 230, 228, 248), only="rt950", why="the marker's level"),
              dict(box=(72, 248, 122, 262), only="rt950", why="the strongest frequency now"),
              dict(box=(168, 191, 232, 211), only="rt950xl", why="the marker's level"),
              dict(box=(104, 213, 186, 231), only="rt950xl", why="the strongest frequency now")],
    "Squelch": [dict(box=(8, 216, 224, 234), only="rt950", why="the noise floor: each radio smooths its own while the page is open (SQL-12)"),
                dict(box=(8, 214, 232, 236), only="rt950xl", why="the noise floor: each radio smooths its own while the page is open (SQL-12)")],
    "SquelchLevel": [dict(box=(13, 152, 227, 166), only="rt950", why="the noise bar: finer than the S unit the radio reads back"),
                dict(box=(13, 187, 227, 200), only="rt950xl", why="the noise bar: finer than the S unit the radio reads back"),
                dict(box=(80, 202, 93, 216), only="rt950xl", why="the S unit's digit: it moves between the readback and the photograph")],
    "ToneSearch": [dict(box=(8, 102, 200, 114), only="rt950", why="the S meter: finer than the S unit the radio reads back"),
                   dict(box=(8, 97, 168, 110), only="rt950xl", why="the S meter: finer than the S unit the radio reads back"),
                   dict(box=(218, 92, 236, 110), only="rt950xl", why="the S unit: it moves between the readback and the photograph")],
    "Hf": [dict(box=(155, 104, 240, 119), why="the short-wave chip's S and SNR, changing faster than a photograph"),
           dict(box=(8, 155, 212, 168), why="the short-wave S meter, the same")],
    "Fox": [dict(box=(188, 22, 240, 44), why="the peak level of the last seconds"),
            dict(box=(50, 46, 152, 100), why="the level, in digits"),
            dict(box=(8, 103, 232, 126), why="the level's bar"),
            dict(box=(8, 128, 232, 270), why="the graph of the last seconds' levels"),
            dict(box=(8, 274, 130, 292), why="the graph's scale, set by those levels")],
}
# The RM-08's, on its 320 x 240 panel.
LIVE_RM08 = {
    "Scope": [dict(box=(0, 44, 320, 91), why="the band's levels, off the air"),
              dict(box=(0, 110, 320, 151), why="the waterfall: the same levels over time"),
              dict(box=(234, 156, 308, 174), why="the marker's level"),
              dict(box=(114, 174, 190, 192), why="the strongest frequency now")],
    "Value/Squelch": [dict(box=(53, 153, 267, 166), why="the noise bar: finer than the S unit the radio reads back"),
                      dict(box=(74, 167, 96, 184), why="the S unit's digit: it moves between the readback and the photograph")],
    "ToneSearch": [dict(box=(8, 103, 208, 113), why="the S meter: finer than the S unit the radio reads back"),
                   dict(box=(290, 98, 314, 119), why="the S unit: it moves between the readback and the photograph")],
    "Hf": [dict(box=(208, 103, 316, 119), why="the short-wave chip's S and SNR, changing faster than a photograph"),
           dict(box=(8, 150, 312, 166), why="the short-wave S meter, the same")],
    "Fox": [dict(box=(220, 24, 314, 46), why="the peak level of the last seconds"),
            dict(box=(60, 48, 234, 102), why="the level, in digits"),
            dict(box=(8, 106, 314, 120), why="the level's bar"),
            dict(box=(8, 122, 314, 190), why="the graph of the last seconds' levels"),
            dict(box=(8, 192, 170, 214), why="the graph's scale, set by those levels")],
    "Info/System": [dict(box=(200, 135, 314, 155), why="the time since power on: each has its own")],
    "Strip": [dict(box=(0, 146, 320, 178), why="the band strip's levels, off the air")],
    "Scanning": [dict(box=(12, 54, 306, 92), why="the frequency a running scan is on: many a second, each radio at its own")],
}
STRIP = [dict(box=(0, 200, 240, 235), why="the band strip's levels, off the air")]

SCANNING = [dict(box=(12, 50, 234, 94), why="the frequency a running scan is on: many a second, each radio at its own")]


def live(ui, radio):
    """The masks for the screen a readback shows (LIVE, and home's band strip while it sweeps)."""
    if radio == "rm08":
        name = ui["screen"].get("id")
        if ui.get("state", {}).get("mode") == "strip" and name == "Home":
            name = "Strip"
        elif str(ui.get("bar", {}).get("scan", "0")) == "1" and name == "Scan":
            name = "Scanning"
        return LIVE_RM08.get(name) or LIVE_RM08.get(f"{name}/{ui['screen'].get('title')}", [])
    if ui.get("state", {}).get("mode") == "strip":
        return STRIP
    if str(ui.get("bar", {}).get("scan", "0")) == "1" and ui["screen"].get("id") in ("Scan", "Home"):
        return SCANNING
    if ui["screen"].get("title") == "Squelch":
        return [m for m in LIVE["Squelch" if ui["screen"].get("id") == "Squelch" else "SquelchLevel"] if m["only"] == radio]
    if ui["screen"].get("title") == "System" and ui["screen"].get("id") == "Info":
        return [dict(box=(150, 123, 236, 142) if radio == "rt950" else (120, 134, 236, 156), why="the time since power on: each has its own")]
    return [m for m in LIVE.get(ui["screen"].get("id"), ()) if m.get("only", radio) == radio]


def marks(r):
    """Each slot's Off or Muted, and the active one, from home's cards: {A: "", B: "Off", ..., "active": "A"}. No
    `slot` line says them, so a UI test run's own snapshot doesn't hold them."""
    out = {}
    for m in re.finditer(r'^card ([ABC]) active=(\d) head="[^"]*" state="([^"]*)"', r.ui_text(), re.M):
        out[m.group(1)] = m.group(3) if m.group(3) in ("Off", "Muted") else ""
        if m.group(2) == "1":
            out["active"] = m.group(1)
    return out


def set_marks(r, want):
    """The slots off, muted and active as `want` (from marks), by the `*` key. What couldn't be, as text."""
    now = marks(r)
    for s in "ABC":
        if s in want and s in now and want[s] != now[s]:
            r.cmd(f"slot {s} active")
            if now[s]:
                r.keys("STAR")  # back on
                time.sleep(1.5)  # a quick second * would be "off"
            if want[s]:
                r.keys("STAR STAR" if want[s] == "Off" else "STAR")
                time.sleep(1.5)
    if want.get("active") and marks(r).get("active") != want["active"]:
        r.cmd(f"slot {want['active']} active")
    now = marks(r)
    return [f"slot {k}: was {want[k] or 'on'}, now {now.get(k) or 'on'}" for k in want if now.get(k) != want[k]]


def verdict(res, c):
    """A comparison (camlook.compare) as a screen's result."""
    res["clumps"] = [dict(px=n, box=b) for n, b in c["clumps"]]
    res["masked"] = [dict(px=n, box=b, why=y) for n, b, y in c["masked"]]
    res["heat"] = round(float(c["heat"].max()), 1)
    res["result"] = "match" if c["ok"] else "differ"
    res.pop("kind", None)
    # the lists differ though the pictures don't: said, never passed over
    res["why"] = "same picture, other list: " + res["drawn"][0][:90] if res["drawn"] else ""
    if not c["ok"]:
        res["kind"] = "drawn" if res["drawn"] or res["said"] else "panel"
        n, box = c["clumps"][0]
        res["why"] = f"{res['kind']}: {len(c['clumps'])} places, the largest {n} px at {tuple(int(v) for v in box)}"
    elif res.get("earlier"):
        res["why"] = "; ".join(filter(None, [res["why"], f"matched on try {len(res['earlier']) + 1}, before it: {res['earlier'][0]}"]))


def several(f, items):
    """f of each, on several cores, in order (numpy lets go of Python's lock while it works)."""
    with concurrent.futures.ThreadPoolExecutor(min(6, os.cpu_count() or 1)) as pool:
        yield from pool.map(f, items)


MIRRORED = "the panel mirrors the room (a light on, or someone in front of it): the photograph wasn't kept"

# Screens the camera's look fits less well, with what more is let pass (levels of 255), and why.
LOOSE = {"Sstv": (10, "a picture's own colours and shades: the camera's look is learnt from the menus' few"),
         "Crossband": (10, "its wide grey button: the camera sees that dark grey bluer at the panel's foot, on both builds alike")}


def loose(res):
    return LOOSE.get(res.get("screen"), (0, ""))[0] / 2  # (compare allows twice the noise)


def judge_all(pairs, rim, noise, pictures, log):
    """Every screen of a run, (its result, the photo's panel, the simulator's picture, the masks), judged by a look
    fitted on all of them. Returns the look and what the comparison catches (caught())."""
    look = camlook.Looks().fit([(p, w, r["theme"]) for r, p, w, _ in pairs])
    look.noise = noise
    shine = 0 if look.glint is None else float(look.glint.max())
    log(f"the camera's look over {len(pairs)} screens: left {look.left:.1f} levels; the room's light at the panel's edge up to {shine:.0f}")
    good = []

    def one(pair):
        res, panel, want, masks = pair
        seen = look.draw(want, res["theme"], panel)
        return seen, camlook.compare(panel, seen, noise + loose(res), masks, rim)
    for (res, panel, want, masks), (seen, c) in zip(pairs, several(one, pairs)):
        was = res["result"]
        verdict(res, c)
        pictures(res, want, panel, seen, c["heat"])
        if res["result"] != was:
            log(f"  [{res['result']:7s}] {res['name']} (was {was}){': ' + res['why'] if res['why'] else ''}")
        if c["ok"]:
            good.append((res, panel, want, masks))
    got = caught(good[:: max(1, len(good) // 60)], look, rim)
    log("faults put into the simulator's pictures of matching screens, caught: " + ", ".join(f"{k} {a} of {b}" for k, (a, b) in got.items()))
    return look, got


def caught(pairs, look, rim):
    """How much this run's comparison sees: small faults put into the simulator's picture of screens that match, each
    compared with the same photograph. {what: [caught, tried]}. A match says no more than this."""
    rng, out, faults = np.random.default_rng(7), {}, []
    for res, panel, want, masks in pairs:
        plain_ = np.median(want, axis=(0, 1))
        text = np.argwhere(camlook.box(np.abs(want - plain_).max(-1), 1)[25:camlook.H - 25, 12:camlook.W - 12] > 100)
        if not len(text):
            continue
        y, x = text[rng.integers(len(text))] + np.array([25, 12])
        line, spot = rng.integers(30, camlook.H - 30, 2)
        for what, change in {
            "a letter gone": lambda s: s.__setitem__((slice(y - 7, y + 7), slice(x - 4, x + 4)), want[y - 7, x - 4]),
            "20 x 14 px moved by 1": lambda s: s.__setitem__((slice(y - 7, y + 7), slice(x - 10, x + 10)), np.roll(want[y - 7:y + 7, x - 10:x + 10], 1, 1)),
            "a grey line 120 x 1": lambda s: s.__setitem__((slice(line, line + 1), slice(60, 180)), (90.0, 99.0, 107.0)),
            "a grey spot 4 x 4": lambda s: s.__setitem__((slice(spot, spot + 4), slice(60, 64)), (156.0, 160.0, 172.0)),
            "a fill 25 of 255 bluer": lambda s: s.__setitem__((slice(line, line + 14), slice(60, 160)), np.clip(want[line:line + 14, 60:160] + (0, 20, 25), 0, 255)),
        }.items():
            s = want.copy()
            change(s)
            if np.abs(s - want).max() < 20:
                continue
            faults.append((what, s, res["theme"], panel, masks, look.noise + loose(res)))
    for what, seen in several(lambda f: (f[0], not camlook.compare(f[3], look.draw(f[1], f[2], f[3]), f[5], f[4], rim)["ok"]), faults):
        got = out.setdefault(what, [0, 0])
        got[0] += seen
        got[1] += 1
    return out


def judge(folder, log=say):
    """A finished run's screens judged again from its saved pictures, by the comparison as it is now; no radio."""
    with open(os.path.join(folder, "results.json")) as f:
        d = json.load(f)
    aim(d.get("radio"))
    rim = rim_map(d["rim_map"]) if d.get("rim_map") else (saved() or {}).get("rim") and rim_map(saved()["rim"])
    pairs, read = [], lambda p: np.asarray(Image.open(p).convert("RGB")).astype(np.float32)
    for r in d["screens"]:
        p = os.path.join(folder, "shots", r.get("files", "none"))
        if r["result"] != "skipped" and os.path.exists(p + ".photo.png"):
            pairs.append((r, read(p + ".photo.png"), read(p + ".sim.png"), r.get("masks", [])))
    kept = Booth.__new__(Booth)
    kept.out = folder
    look, d["caught"] = judge_all(pairs, rim, 1.0, kept._pictures, log)
    d.update(counts=counts(d["screens"]), look_left=look.left, straight=look.straight())
    with open(os.path.join(folder, "results.json"), "w") as f:
        json.dump(d, f, indent=1, default=float)
    log(counts_line(d["counts"]))
    return report(folder)


class Booth:
    """The radio, the simulator beside it and the camera: `shoot` compares the screen shown now."""

    def __init__(self, r, sim_exe, camera, cal, out, log=say, port_sim=None):
        self.r, self.exe, self.cam, self.cal, self.out, self.log = r, sim_exe, camera, cal, out, log
        self.radio = flavour(r)
        self.port_sim = port_sim  # the simulator standing in for the radio (its panel instead of photos)
        self.quad = cal and cal["quad"]
        self.rim = cal and rim_map(cal["rim"])
        lamp = cal and cal.get("light")
        camlook.light(np.frombuffer(base64.b64decode(lamp), np.uint8).reshape(camlook.H, camlook.W, 3) / 4 if lamp else None)
        self.look = cal and camlook.Looks(**cal["look"])
        self.results, self.steps, self.base, self.pairs = [], [], [], []
        os.makedirs(os.path.join(out, "shots"), exist_ok=True)
        self.flash = twin.read_flash(r, log=log)
        self.sim = None
        self.fresh_sim()

    # -- both radios --
    def fresh_sim(self):
        """The simulator started again on the radio's flash as it is now."""
        if self.sim:
            self.sim.close()
        self.sim = twin.Sim(self.exe, self.flash)
        self.world()
        self.level()

    def level(self):
        """What the radio holds in RAM and hasn't saved yet (settings and slots are written some seconds after a
        change), given to the simulator."""
        import uitest
        if self.state is None:
            self.state = uitest.State(self.r)
        st, notes = self.state, []
        st.r = self.r
        nd, st.slots = st.nondefault(), st.slot_lines()
        st.r = self.sim.r
        try:
            for path, value in nd.items():
                st.paths[path] = value
            st.restore(notes, nd)
        finally:
            st.r = self.r
        self.sim.r.press("BACK", long=True)
        self.r.press("BACK", long=True)
        notes += set_marks(self.sim.r, marks(self.r))
        if notes:
            self.log(f"the simulator isn't level with the radio: {'; '.join(notes)[:300]}")

    def scan_ended(self):
        """Each radio's scan stops where it is: the simulator's slots on the frequencies the radio's stopped at. Only
        after a scan: any other difference in tuning is a fault to show."""
        import uitest
        self.scanned = False
        for s in "ABC":
            w, h = (uitest.slot_fields(r.cmd(f"slot {s}").strip()) for r in (self.r, self.sim.r))
            if w["ch"] is None and h["ch"] is None and w["freq"] != h["freq"]:
                line = f"slot {s} vfo {w['freq']} {w['mode'].lower()} {w['power']}"
                self.steps.append(["cmd", line, time.time()])
                self.sim.r.cmd(line)

    scanned = False
    mirrors = 0  # photographs in a row with the room in them

    def resync(self):
        """After the two went apart: the radio's flash read again (what changed), a new simulator on it."""
        self.flash = twin.read_flash(self.r, self.flash)
        self.steps = []
        self.fresh_sim()

    def both(self, f):
        """`f(radio)` on the radio and on the simulator at once; the radio's answer. The simulator's refusals are kept
        for the shot's report."""
        def other():
            try:
                f(self.sim.r)
            except (fl.RadioError, OSError, TimeoutError) as e:
                self.behind = f"{type(e).__name__}: {e}"
        t = threading.Thread(target=other)
        t.start()
        try:
            return f(self.r)
        finally:
            t.join()

    behind = None
    caught = None
    state = None
    lost = fl.RadioError

    def keys(self, seq, long=False):
        self.steps.append(["long" if long else "keys", seq, time.time()])
        self.both(lambda r: r.keys(seq, long=long))

    def knob(self, n):
        self.steps.append(["knob", n, time.time()])
        self.both(lambda r: r.knob(n))

    def cmd(self, line):
        self.steps.append(["cmd", line, time.time()])
        return self.both(lambda r: r.cmd(line))

    def home(self):
        self.keys("BACK:long")
        self.steps = [s for s in self.steps if s[0] == "cmd"]  # settings and slots stay as set

    def world(self, text=None):
        """The radio's readback as the simulator's world. Returns the text."""
        text = text or self.r.ui_text() + self.r.ui_text(4)
        text += self.r.ui_text(3)  # some things are only in what it draws: the squelch editor's level, the GPS module's sleep
        self.sim.world(text)
        t = twin.radio_clock(self.r)
        if t:
            self.sim.clock(t)
        self.clock = t
        return text

    def settle(self, timeout=1.5):
        """The radio's readback once two in a row agree on the screen."""
        end, was = time.time() + timeout, None
        while True:
            now = self.r.ui_text()
            if plain(now) == was or time.time() > end:
                return now
            was = plain(now)
            time.sleep(0.03)

    # -- one screen --
    def shoot(self, name, what="", masks=(), tries=2):
        """The screen the radio shows now against the simulator's. Tried again when it differed (a value that moved
        between the readbacks and the photo); the last try counts, and what the earlier ones showed is kept in the
        report: a fault that lasts a second would be there. A screen still changing (a toast going, the SSB patch
        loading) is waited for."""
        earlier, left, waits = [], tries, 5
        while True:
            res = self._shoot(name, what, masks)
            moved = res["result"] == "skipped" and "changed while" in res["why"]
            if moved and waits:
                waits -= 1
                time.sleep(1.5)
                continue
            left -= 1
            if res["result"] == "differ" and res["said"] and not earlier:
                left = max(left, 1)  # (the two say different things: a level or a clock that moved is level again by now)
            turned = self.clock and not 3 <= self.clock % 60 <= 56  # the minute: the panel's bar is a moment behind the readback
            if res["result"] != "differ" or left <= 0 or not (res["said"] or res["drawn"] or turned):
                break  # (the lists agree: the panel's own fault, another photograph would show it again)
            earlier.append(res["why"])
        res["earlier"] = earlier
        if earlier and res["result"] == "match":
            res["why"] = "; ".join(filter(None, [res["why"], f"matched on try {len(earlier) + 1}, before it: {earlier[0]}"]))
        self.results.append(res)
        self.log(f"  [{res['result']:7s}] {name}" + (f": {res['why']}" if res.get("why") else ""))
        return res

    def _shoot(self, name, what, masks):
        res = dict(name=name, what=what, steps=list(self.steps), at=time.time(), why="")
        first = self.settle()
        now = re.search(r"^bar .* scan=1", first, re.M) is not None
        if self.scanned and not now:
            self.scan_ended()
        self.scanned = now
        m = re.match(r'screen (\S+) "([^"]*)"(?: title="([^"]*)")?', first)
        res["screen"], res["title"] = (m.group(1), m.group(3) or m.group(2)) if m else ("?", "")
        res["theme"] = (re.findall(r" theme=(\d+)", first) or ["0"])[0]
        if " dark=1" in first:
            return dict(res, result="skipped", why="the radio's screen is dark")
        w1 = self.world(first + self.r.ui_text(4))
        res["world"], res["clock"] = w1, self.clock
        time.sleep(0.15)
        t0 = time.time()
        a = self.sim.frame()
        photo = None if self.port_sim else self.cam.shot(after=t0)
        if self.port_sim:
            seen_px, _ = self.port_sim.frame()
        drawn, drawn_sim = self.r.ui_text(3), self.sim.r.ui_text(3)
        second = self.r.ui_text()
        self.world(second + self.r.ui_text(4))
        time.sleep(0.15)
        b = self.sim.frame()
        want, want2 = camlook.rgb565(a[0]), camlook.rgb565(b[0])
        sim_ui = self.sim.r.ui_text()
        mine, theirs = plain(sim_ui), plain(second)
        res["said"] = diff_lines(theirs, mine)
        res["drawn"] = diff_lines(plain(drawn, True), plain(drawn_sim, True))
        res["behind"], self.behind = self.behind, None
        if not mine or not theirs or mine[0] != theirs[0]:
            res.update(result="skipped", why=f"the simulator is on another screen ({mine[0] if mine else 'none'})")
            return self._pictures(res, want, None, None, None)
        # what moved while the photo was taken: between the simulator's pictures of the two readbacks
        moving = np.abs(want - want2).max(-1) > 8
        masks = [dict(m) for m in masks]
        for m in re.finditer(r'(\d+),(\d+),(\d+),(\d+),[^" ]*,"Sleep \d+ s"', drawn):  # GPS-26, on the Status page
            x, y, w, h = map(int, m.groups())
            masks.append(dict(box=(x, y, x + w, y + h), why="the GPS module's sleep, counting down each second"))
        for _, box in camlook.clumps(camlook.blur(moving.astype(float), 1.5) > 0.05):
            masks.append(dict(box=box, why="moved while it was photographed"))
        if moving.mean() > 0.1:
            res.update(result="skipped", why=f"{100 * moving.mean():.0f} % of the screen changed while it was photographed")
            return self._pictures(res, want, None, None, None)
        res["masks"] = masks
        if self.port_sim:
            panel, seen, noise = camlook.rgb565(seen_px), want, 0.5
        else:
            dx, dy = camlook.nudge(photo, self.quad, want)
            panel, seen, noise = camlook.warp(photo, self.quad, dx, dy), None, self.look.noise
            seen = self.look.draw(want, res["theme"], panel)
            res["nudge"] = [dx, dy]
            if camlook.mirrored(panel, want):
                res.update(result="skipped", masks=[], why=MIRRORED)
                self.mirrors += 1
                if self.mirrors >= 5:
                    self.log(f"stopped: {MIRRORED} ({self.mirrors} screens running)")
                    raise KeyboardInterrupt  # (the callers put the radio back and report what there is)
                return self._pictures(res, want, None, None, None)
            self.mirrors = 0
        self.pairs.append((res, panel.astype(np.float32), want.astype(np.float32), masks))
        self._judge(res, camlook.compare(panel, seen, noise + loose(res), masks, self.rim))
        return self._pictures(res, want, panel, seen, self.heat)

    def _judge(self, res, c):
        self.heat = c["heat"]
        verdict(res, c)

    def refit(self):
        """The camera's look fitted again on every screen of the run, and each judged again by it: colours no
        calibration screen had are in now. A fault on some screens can't bend it (pixels that don't fit count less),
        and a panel whose channels are swapped fails outright (Look.straight)."""
        kept = {id(r) for r in self.results}  # a first try that was shot again isn't
        pairs = [p for p in self.pairs if id(p[0]) in kept]
        if self.port_sim or len(pairs) < 20:
            return
        self.look, self.caught = judge_all(pairs, self.rim, self.look.noise, self._pictures, self.log)

    def _pictures(self, res, want, panel, seen, heat):
        base = re.sub(r"[^A-Za-z0-9._-]+", "-", res["name"])
        path = os.path.join(self.out, "shots", base)
        save(want, path + ".sim.png")
        if panel is not None and panel.shape[:2] == (camlook.H, camlook.W):
            save(panel, path + ".photo.png")
        if seen is not None:
            save(seen, path + ".seen.png")
        if heat is not None:
            save(np.repeat(np.clip(heat * 6, 0, 255)[..., None], 3, -1), path + ".diff.png")
        res["files"] = base
        return res

    def finish(self, info):
        """results.json, the report and the replay folder."""
        self.refit()
        if self.look is not None:
            info = dict(info, caught=self.caught, rim_map=self.rim is not None and pack(self.rim) or None, rim=int(self.rim.sum()) if self.rim is not None else 0, straight=self.look.straight(), look_left=getattr(self.look, "left", None))
        slim = [{k: v for k, v in r.items() if k not in ("world",)} for r in self.results]
        with open(os.path.join(self.out, "results.json"), "w") as f:
            json.dump(dict(info, counts=counts(self.results), screens=slim), f, indent=1, default=float)
        twin.save(os.path.join(self.out, "replay"), self.flash, dict(info, base=self.base),
                  [dict(name=r["name"], steps=r["steps"], world=r.get("world", ""), clock=r.get("clock"), at=r["at"]) for r in self.results])
        return report(self.out)

    def close(self):
        if self.sim:
            self.sim.close()
        self.cam.close()


class Watched:
    """The radio as tools/uitest.py --camera gives it to the tests: their keys, knob and settings go to the simulator
    too, and each screen a test reads back that this run hasn't photographed yet is shot (core.T.ui calls `seen`).
    A shot takes about a second, so a test that counts on something shown for less can fail in such a run: its verdict
    is the screens', not the tests'."""

    def __init__(self, booth):
        self.booth, self.shown, self.test, self.shooting, self.started = booth, set(), "", False, 0

    def __getattr__(self, name):
        return getattr(self.booth.r, name)

    def reopen(self, *a, **k):
        self.started = time.time()
        return self.booth.r.reopen(*a, **k)

    def press(self, name, long=False):
        self.booth.keys(name + (":long" if long else ""))

    def down(self, name):
        self.booth.keys(name + ":down")

    def up(self, name):
        self.booth.keys(name + ":up")

    def keys(self, seq, long=False):
        self.booth.keys(seq, long=long)

    def knob(self, n):
        self.booth.knob(n)

    def cmd(self, line):
        w = line.split()
        if w[:1] == ["set"] or w[:1] == ["slot"] and len(w) > 2:
            return self.booth.cmd(line)
        out = self.booth.r.cmd(line)
        if w[:1] in (["ch"], ["zone"]) and len(w) > 2:  # a test's own channels and zones, once the radio has taken them
            self.booth.steps.append(["cmd", line, time.time()])
            try:
                self.booth.sim.r.cmd(line)
            except fl.RadioError as e:
                self.booth.log(f"  the simulator refused {line!r}: {e}")
        return out

    def begin(self, test):
        """Before a test: both on the same home, or the simulator started again on the radio's flash."""
        self.test, b = test, self.booth
        try:
            b.home()
            twin.set_clock(b.r)  # a restart loses it, and the satellite tests need one
            b.world()
            time.sleep(0.1)
            level = lambda r: [re.sub(r' (?:s="[^"]*"|(?:meter|rx|battery|sats)=\S+)', "", x) for x in plain(r.ui_text())]  # noqa: E731
            if level(b.r) != level(b.sim.r) or b.r.cmd("get") != b.sim.r.cmd("get"):
                b.resync()
        except (OSError, TimeoutError, fl.RadioError) as e:
            b.log(f"  {test}: the simulator couldn't be put level: {e}")

    def seen(self, u):
        self.booth.scanned |= str(u.bar.get("scan")) == "1"
        if self.shooting or u.state.get("keyed", "-") != "-":
            return
        bar = {k: v for k, v in u.bar.items() if k in ("lock", "scan", "watch", "lpm", "vox", "sat")}
        sign = (u.id, u.title, tuple(u.names()), u.sel and u.sel["name"], str(u.toast), str(u.popup), len(u.qmenu or ()),
                u.state.get("theme"), tuple(sorted(bar.items())), tuple(c.get("state") for c in u.cards.values()))
        if sign in self.shown or u.id in ("", "Boot"):
            return
        self.shown.add(sign)
        self.shooting = True
        try:
            masks = live(u.d, self.booth.radio)
            if time.time() - self.started < 30:
                masks = masks + [dict(box=(camlook.W - 38, 3, camlook.W - 1, 17), why="the battery just after a restart: dashes until its reading settles (SBAR-9.3), "
                                                                 "which the readback doesn't say")]
            self.booth.shoot(f"{self.test}-{len(self.shown):03d}-{u.id}", masks=masks, tries=1)
        except (OSError, TimeoutError, fl.RadioError) as e:
            self.booth.results.append(dict(name=f"{self.test}-{u.id}", what="", steps=list(self.booth.steps), at=time.time(),
                                           screen=u.id, title=u.title, result="skipped", why=f"{type(e).__name__}: {e}"))
        finally:
            self.shooting = False


def diff_lines(theirs, mine, most=8):
    """What the radio said and the simulator didn't (`radio ...`), and the other way round (`sim ...`)."""
    a, b = set(theirs), set(mine)
    out = [f"radio {x}" for x in theirs if x not in b] + [f"sim   {x}" for x in mine if x not in a]
    return out[:most]


def counts(results):
    c = {k: sum(1 for r in results if r["result"] == k) for k in ("match", "differ", "skipped")}
    c["compared"] = c["match"] + c["differ"]
    c["masked"] = sum(1 for r in results if r.get("masked"))
    c["retried"] = sum(1 for r in results if r.get("earlier") and r["result"] == "match")
    return c


def counts_line(c):
    return (f"camera: {c['compared']} screens compared, {c['match']} match, {c['differ']} differ, {c['skipped']} skipped"
            + (f"; {c['masked']} with a difference under a mask" if c["masked"] else "")
            + (f"; {c.get('retried')} matched only on a second try" if c.get("retried") else ""))


def save(img, path):
    Image.fromarray(np.clip(img, 0, 255).astype(np.uint8)).save(path)


# ---- Calibration ----

CAL_SCREENS = ["BACK:long", "MENU 0", "BACK:long MENU 0 1", "BACK:long MENU 0 7", "DOWN DOWN", "DOWN DOWN", "DOWN DOWN", "DOWN DOWN",
               "BACK:long MENU 0 9 8", "RIGHT", "BACK:long HASH", "HASH", "BACK:long MENU", "DOWN DOWN DOWN", "DOWN DOWN DOWN", "BACK:long"]


def saved():
    """The calibration kept from the last `calibrate`, or None (an older kind counts as none)."""
    if not os.path.exists(CAL):
        return None
    with open(CAL) as f:
        cal = json.load(f)
    return cal if "rim" in cal else None


def pack(rim):
    return base64.b64encode(np.packbits(rim).tobytes()).decode()


def rim_map(s):
    return np.unpackbits(np.frombuffer(base64.b64decode(s), np.uint8)).reshape(camlook.H, camlook.W).astype(bool)


def find_focus(cam, log=say):
    """The camera's focus for where the radio stands now: the sharpest picture, then SHORT of it."""
    def sharp(f):
        cam.focus = int(f)
        cam.set_exposure(cam.exposure)
        time.sleep(0.4)
        p = cam.shot(n=3).astype(float).mean(-1)
        return (np.diff(p, axis=0) ** 2).mean() + (np.diff(p, axis=1) ** 2).mean()

    got = {f: sharp(f) for f in range(30, 121, 10)}
    top = max(got, key=got.get)
    got.update({f: sharp(f) for f in (top - 5, top + 5)})
    top = max(got, key=got.get)
    cam.focus = top - SHORT
    cam.set_exposure(cam.exposure)
    time.sleep(0.5)
    log(f"  focus {cam.focus}: the sharpest is {top}")


def reflected(booth, quad, log=say):
    """The panel photographed with its backlight off: only what the glass mirrors (camlook.LIGHT). None when the radio
    doesn't go dark."""
    was = booth.r.cmd("get 0 7 4 1").split(": ", 1)[1].replace(" (not the default)", "").strip()
    booth.r.cmd("set 0 7 4 1 5 s")
    try:
        for _ in range(30):
            time.sleep(0.5)
            if booth.r.ui()["state"]["dark"]:
                time.sleep(1.5)  # faded out
                return camlook.blur(camlook.warp(booth.cam.shot(n=8), quad), 0.7)
        log("  the screen didn't go dark: reflections aren't taken off")
        return None
    finally:
        booth.r.cmd(f"set 0 7 4 1 {was}")
        booth.r.press("BACK", long=True)
        time.sleep(1)


def calibrate(booth, log=say):
    """The exposure, the panel's corners and the camera's look, from a few screens; needs only a radio and simulator
    that show the same thing. Returns the calibration (saved by the caller)."""
    cam = booth.cam
    camlook.light(None)
    booth.home()
    time.sleep(0.5)
    booth.world(booth.settle())
    want = camlook.rgb565(booth.sim.frame()[0])
    quad = booth.quad or QUAD
    # the exposure: the brightest text just under the camera's limit
    for _ in range(6):
        top = float(np.percentile(camlook.warp(cam.shot(), quad, over=1).max(-1), 99.7))
        log(f"  exposure {cam.exposure}, gain {cam.gain}: the brightest {top:.0f}")
        if 205 <= top <= 240:
            break
        by = 1.6 if top < 120 else 0.6 if top > 252 else (222 / top) ** 2
        if by > 1 and cam.exposure >= SLOWEST or by < 1 and cam.gain > 40:
            cam.gain = int(min(160, max(40, cam.gain * by)))
            cam.set_exposure(SLOWEST)
        else:
            cam.set_exposure(int(min(SLOWEST, max(80, cam.exposure * by))))
        time.sleep(0.5)
    find_focus(cam, log)
    quad, s = camlook.fit_quad(cam.shot(n=8), quad, want, log)
    log(f"  the panel's corners: {[[round(v, 1) for v in c] for c in quad]}, {s:.3f}")
    if s < 0.8:
        raise SystemExit(f"the panel isn't where it was, or shows something else (the pictures agree by {s:.2f} only)")
    mirror = reflected(booth, quad, log)
    if mirror is not None:
        g = mirror.max(-1)
        log(f"  reflected in the glass: {np.median(g):.1f} levels, at most {g.max():.0f}; taken off every photograph")
    camlook.light(mirror)
    pairs, noise = [], []
    for k in CAL_SCREENS:
        booth.keys(k)
        time.sleep(0.4)
        booth.world(booth.settle())
        time.sleep(0.15)
        want = camlook.rgb565(booth.sim.frame()[0])
        one, two = cam.shot(), cam.shot()
        at = camlook.nudge(one, quad, want)
        p, q = camlook.warp(one, quad, *at), camlook.warp(two, quad, *at)
        noise.append(np.abs(p - q).mean() * 1.2533)
        pairs.append((p, want, "0"))
    booth.home()
    # what the radio's front hides of the panel's edge: from a white screen
    was = booth.cmd("get 0 7 1 1").split(": ", 1)[1].replace(" (not the default)", "").strip()
    booth.cmd("set 0 7 1 1 Daylight")
    booth.keys("MENU 0 7")
    time.sleep(0.5)
    booth.world(booth.settle())
    time.sleep(0.2)
    rim = camlook.under_rim(camlook.warp(cam.shot(), quad), camlook.rgb565(booth.sim.frame()[0]))
    booth.home()
    booth.cmd(f"set 0 7 1 1 {was}")
    share = 100 * rim.mean()
    if share > 10:  # (4 to 7 % on black, by the camera's angle; what is under the rim isn't compared)
        raise SystemExit(f"{share:.0f} % of the panel is hidden from the camera: aim it again")
    rows, cols = ([i for i, v in enumerate(rim.mean(k)) if v > 0.5] for k in (1, 0))
    log(f"  under the radio's rim, not compared: {share:.1f} % of the panel; whole rows {rows}, whole columns {cols}")
    booth.rim = rim
    look = camlook.Looks().fit(pairs)
    look.noise = float(max(1.0, np.mean(noise)))
    log(f"  the look: left {look.left:.1f} levels, noise {look.noise:.1f}")
    booth.quad, booth.look = quad, look
    return dict(quad=quad, rim=pack(rim), light=None if mirror is None else base64.b64encode(np.clip(mirror * 4, 0, 255).astype(np.uint8).tobytes()).decode(), look=look.dump(), exposure=cam.exposure, focus=cam.focus, gain=cam.gain, crop=CROP,
                at=datetime.datetime.now().isoformat(timespec="seconds"), score=s, left=look.left)


# ---- The report ----

def picture(path, wide=240):
    if not os.path.exists(path):
        return "<td class=none>none</td>"
    im = Image.open(path).convert("RGB")
    b = io.BytesIO()
    im.save(b, "JPEG", quality=88)
    return f"<td><img width={wide} src='data:image/jpeg;base64,{base64.b64encode(b.getvalue()).decode()}'></td>"


CSS = """body{font:14px system-ui;margin:24px;background:#f6f6f4;color:#222}h1{font-size:22px}h2{font-size:16px;margin:28px 0 6px}
table{border-spacing:8px 0}td{vertical-align:top}img{display:block;image-rendering:auto;border:1px solid #999}
.s{background:#fff;border:1px solid #ddd;border-radius:8px;padding:10px 14px;margin:12px 0}.match{color:#0a6b2d}.differ{color:#b00020}
.skipped{color:#8a5a00}pre{white-space:pre-wrap;font-size:11px;margin:6px 0}small{color:#666}th{font-weight:500;text-align:left;font-size:12px}
.none{width:240px;color:#999}@media(prefers-color-scheme:dark){body{background:#1b1b1b;color:#ddd}.s{background:#262626;border-color:#444}
.match{color:#6fd08c}.differ{color:#ff8a8a}.skipped{color:#e5b35c}small{color:#aaa}}"""


def report(folder):
    """report.html from the folder's results.json: the differences first, then the skipped, then the matches."""
    with open(os.path.join(folder, "results.json")) as f:
        d = json.load(f)
    e, c = html.escape, d["counts"]
    order = {"differ": 0, "skipped": 1, "match": 2}
    out = [f"<!doctype html><html lang=en-CA><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Radio "
           f"and simulator, by camera</title><style>{CSS}</style><h1>The radio's screen and the simulator's</h1>",
           f"<p><b>{e(counts_line(c))}</b><br>{e(d.get('label', ''))} · {e(d.get('started', ''))}</p>"]
    if d.get("straight") is False:
        out.append("<p class=differ><b>The camera's fit has the colours crossed: the panel may have red and blue swapped.</b></p>")
    if d.get("not_covered"):
        out.append("<h2>Not covered</h2><ul>" + "".join(f"<li>{e(x)}</li>" for x in d["not_covered"]) + "</ul>")
    used = {}
    for r in d["screens"]:
        for m in r.get("masks", ()):
            moved = m["why"].startswith("moved")  # a place of its own each time: counted, not listed one by one
            used.setdefault((r["screen"], "small places, per screen below" if moved else str(tuple(m["box"])), m["why"]), []).append(r["name"])
    out.append("<h2>Masked places</h2>" + ("<table><tr><th>screen<th>x0, y0, x1, y1<th>why<th>screens</tr>" + "".join(
        f"<tr><td>{e(a)}<td>{e(b)}<td>{e(w)}<td>{len(set(n))}</tr>" for (a, b, w), n in sorted(used.items())) + "</table>"
        if used else "<p>None.</p>"))
    for name in sorted({r["screen"] for r in d["screens"]} & set(LOOSE)):
        out.append(f"<p>{e(name)}: {LOOSE[name][0]} levels of 255 more let pass, {e(LOOSE[name][1])}.</p>")
    if d.get("caught"):
        out.append("<p>What a match means here: small faults put into the simulator's pictures of matching screens, and how many this "
                   "comparison caught: " + ", ".join(f"{e(k)} {a} of {b}" for k, (a, b) in d["caught"].items()) + ".</p>")
    if d.get("rim"):
        out.append(f"<p>{d['rim']} of 76800 pixels at the panel's edge are under the radio's rim, out of the camera's sight: not compared.</p>")
    for r in sorted(d["screens"], key=lambda r: order[r["result"]]):
        p = os.path.join(folder, "shots", r.get("files", "none"))
        notes = [f"mask: {tuple(m['box'])}, {m['why']}" for m in r.get("masks", [])]
        notes += [f"hidden by a mask: {m['px']} px at {tuple(m['box'])}" for m in r.get("masked", [])]
        notes += [f"drawn: {x}" for x in r.get("drawn", [])] + [f"said: {x}" for x in r.get("said", [])]
        keys = " ".join(str(s[1]) for s in r["steps"])
        out.append(f"<div class=s><b class={r['result']}>{r['result']}</b> <b>{e(r['name'])}</b> <small>{e(r['screen'])} · {e(keys)}</small>"
                   + (f"<br>{e(r['why'])}" if r.get("why") else "")
                   + "<table><tr><th>photo<th>simulator<th>simulator as the camera sees it<th>difference</tr><tr>"
                   + "".join(picture(f"{p}.{k}.png") for k in ("photo", "sim", "seen", "diff")) + "</tr></table>"
                   + (f"<pre>{e(chr(10).join(notes))}</pre>" if notes else "") + "</div>")
    path = os.path.join(folder, "report.html")
    with open(path, "w") as f:
        f.write("".join(out))
    return path


# ---- The commands ----

def sim_exe(radio, build=None, bench=False):
    """The simulator a radio is compared with: its flavour, saying its build ID (About shows it), with the bench
    features when its build has them (a bench build has menu rows a user's hasn't)."""
    import uitest
    was = os.environ.get("FERRITE_COMMIT")
    if build:
        os.environ["FERRITE_COMMIT"] = build
    keep = uitest.SIM_FEATURES[radio]
    # the RM-08 a camera looks at runs its screen test build (mkbinx.sh tx-ui), dry only
    more = ["ferrite-sim/bench"] * bool(bench) + ["ferrite-core/dry-only"] * (radio == "rm08")
    if more:
        f = [x for x in keep if x != "--features"]
        uitest.SIM_FEATURES[radio] = ["--features", ",".join(f + more)]
    try:
        exe = uitest.build_sim(radio)
        # its own copy: another build of the simulator goes over the file while a run lasts
        own = f"{exe}-twin{'-bench' if bench else ''}"
        shutil.copy2(exe, own + ".new")
        os.replace(own + ".new", own)
        return own
    finally:
        uitest.SIM_FEATURES[radio] = keep
        if build:
            os.environ.pop("FERRITE_COMMIT")
            if was is not None:
                os.environ["FERRITE_COMMIT"] = was


def twin_exe(r, radio, build=None):
    return sim_exe(radio, build or commit(r), r.bench)


def commit(r):
    """The build ID the radio's About page says (SELF-5); no request or command gives it."""
    r.press("BACK", long=True)
    r.keys("MENU 0 9 8")
    time.sleep(0.3)
    m = re.search(r"v\d+\.\d+\.\d+\S* ([0-9a-f]{7,}\+?|unknown)", r.ui_text() + r.ui_text(3))
    r.press("BACK", long=True)
    if not m:
        say("the radio's build ID isn't on its About page as read back: the simulator says its own")
    return m and m.group(1)


def flavour(r):
    rest = fl.text(r.hello[3:])[1]
    return "rm08" if fl.hello_model(rest) == 2 else "rt950xl" if fl.hello_flavour(rest) == "xl" else "rt950"


class Rig:
    """Everything a run needs, from the port: the radio (or a simulator standing in), the camera, the booth."""

    def __init__(self, a, out=None):
        self.stand_in = None
        if a.port == "sim":
            exe = sim_exe(a.radio)
            self.stand_in = twin.Sim(exe, open(a.flash, "rb").read() if a.flash else sample_flash(exe))
            self.r, self.port = self.stand_in.r, "a simulator"
            self.stand_in.clock(int(time.time()))
        else:
            import uitest
            self.port = fl.resolve_port(a.port)
            self.r = uitest.Radio(self.port)
            twin.set_clock(self.r)
        self.radio = flavour(self.r)
        aim(self.radio)
        info = self.r.link.ok(fl.INFO)
        self.info = dict(label=f"{'Ferrite XL ' if self.radio == 'rt950xl' else 'RM-08, Ferrite ' if self.radio == 'rm08' else 'Ferrite '}{fl.text(info)[0]} {self.r.build}, "
                               f"{'the radio' if not self.stand_in else 'a simulator standing in'}", radio=self.radio,
                         build=self.r.build, commit=commit(self.r), bench=self.r.bench, started=datetime.datetime.now().isoformat(timespec="seconds"))
        cal = None
        if self.stand_in is None and a.what != "calibrate":
            cal = saved()
        self.out = out or os.path.join(RESULTS, f"{datetime.datetime.now():%Y%m%d-%H%M%S}_camera_{self.radio}_{self.r.build}".replace("+", "-"))
        cam = NoCamera() if self.stand_in else Camera(exposure=cal["exposure"], gain=cal["gain"], focus=cal["focus"]) if cal else Camera()
        self.booth = Booth(self.r, twin_exe(self.r, self.radio, self.info["commit"]), cam, cal, self.out, port_sim=self.stand_in)

    def close(self):
        self.booth.close()
        if self.stand_in:
            self.stand_in.close()
        else:
            self.r.close()


STAND_IN = None  # a twin.Sim in the radio's place: the check of this tool on itself (no camera)


def for_tests(r, radio, out=None, log=say):
    """The booth for tools/uitest.py --camera: this radio, the saved calibration (or one made now)."""
    aim(radio)
    sim = not isinstance(getattr(r, "spec", ""), str) or r.spec.startswith("tcp:")
    cal = None
    if not sim:
        cal = saved()
    out = os.path.join(out, "camera") if out else os.path.join(RESULTS, f"{datetime.datetime.now():%Y%m%d-%H%M%S}_camera_uitest_{radio}")
    if STAND_IN:
        return Booth(r, twin_exe(r, radio), NoCamera(), None, out, log=log, port_sim=STAND_IN)
    if sim:
        raise SystemExit("--camera photographs a radio's screen: camera.py walk --port sim checks the tool itself")
    twin.set_clock(r)
    booth = Booth(r, twin_exe(r, radio), Camera(exposure=cal["exposure"], gain=cal["gain"], focus=cal["focus"]) if cal else Camera(), cal, out, log=log)
    if cal is None:
        calibrate(booth)
    return booth


def sample_flash(exe):
    """The flash of a simulator on its sample data, read over the link (what stands in for a radio's)."""
    import uitest
    port = uitest.free_port()
    p = subprocess.Popen([exe, "--term-headless", "600", "--term-tcp", str(port)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        time.sleep(3)
        with fl.Radio(f"tcp:127.0.0.1:{port}") as r:
            return twin.read_flash(r)
    finally:
        p.terminate()
        p.wait()


def replay(folder, names=(), out=None, log=say):
    """A saved run's screens in the simulator, from its flash, keys and readbacks: {name: picture}."""
    flash, d = twin.load(folder)
    out = out or os.path.join(folder, "pictures")
    os.makedirs(out, exist_ok=True)
    aim(d.get("radio"))
    exe, got = sim_exe(d.get("radio", "rt950"), d.get("commit"), d.get("bench", False)), {}

    def one(sc):
        # a simulator for each: what another screen's keys left (the active slot, a theme) isn't in this one's way
        with twin.Sim(exe, flash) as s:
            s.r.press("BACK", long=True)
            last = None
            for how, what, *at in sc["steps"]:
                if at and last and how != "cmd":
                    # the pauses of the run, up to a few seconds: a notice goes, a page finishes loading
                    time.sleep(min(4, max(0, at[0] - last)))
                last = at[0] if at and how != "cmd" else last
                if how == "cmd":
                    s.r.cmd(what)
                elif how == "knob":
                    s.r.knob(what)
                else:
                    s.r.keys(what, long=how == "long")
            if sc.get("world"):
                s.world(sc["world"])
            if sc.get("clock"):
                s.clock(sc["clock"])
            time.sleep(min(6, max(0.3, sc.get("at", 0) - last)) if last else 0.3)
            if sc.get("clock"):
                s.clock(sc["clock"])
                time.sleep(0.1)
            return camlook.rgb565(s.frame()[0])

    from concurrent.futures import ThreadPoolExecutor
    todo = [sc for sc in d["screens"] if not names or sc["name"] in names]
    with ThreadPoolExecutor(8) as pool:
        for sc, pic in zip(todo, pool.map(one, todo)):
            got[sc["name"]] = pic
            path = os.path.join(out, re.sub(r"[^A-Za-z0-9._-]+", "-", sc["name"]) + ".png")
            save(pic, path)
            log(path)
    missing = set(names) - set(got)
    if missing:
        raise SystemExit(f"not in {folder}: {', '.join(sorted(missing))}")
    return got


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=["calibrate", "walk", "replay", "redraw", "report", "judge"])
    ap.add_argument("args", nargs="*")
    ap.add_argument("--port", help="the radio: a cable, a name from radios.toml, or `sim`: a simulator stands in (no camera)")
    ap.add_argument("--radio", default="rt950", choices=["rt950", "rt950xl", "rm08"], help="--port sim: which one")
    ap.add_argument("--flash", help="--port sim: its flash image (default: the sample data)")
    ap.add_argument("--only", help="walk: names with one of these (comma list)")
    ap.add_argument("--out", help="the results folder")
    a = ap.parse_args(argv)
    if a.what == "judge":
        say(judge(a.args[0]))
        return 0
    if a.what == "report":
        say(report(a.args[0]))
        return 0
    if a.what == "replay":
        replay(a.args[0], a.args[1:], a.out)
        return 0
    rig = Rig(a, a.out)
    try:
        if a.what == "calibrate" or a.what == "walk" and not rig.stand_in and rig.booth.look is None:
            cal = calibrate(rig.booth)
            os.makedirs(os.path.dirname(CAL), exist_ok=True)
            with open(CAL, "w") as f:
                json.dump(cal, f)
            say(f"calibration: {CAL}")
        if a.what == "calibrate":
            return 0
        if a.what == "redraw":
            import camwalk
            return camwalk.redraw(rig.booth, a.args)
        import camwalk
        camwalk.walk(rig.booth, [x for x in (a.only or "").split(",") if x])
        page = rig.booth.finish(dict(rig.info, not_covered=camwalk.NOT_COVERED))
        c = counts(rig.booth.results)
        say(counts_line(c))
        say(page)
        return 0 if c["compared"] and not c["differ"] and not c["skipped"] else 1
    finally:
        rig.close()


if __name__ == "__main__":
    sys.exit(main())
