"""The walk tools/camera.py photographs: every screen keys can reach without changing what the radio keeps, in the order
a person might, so most screens come up over the one before and are redrawn in part (that is where stale pixels are).

A chain starts at home; each step is (name, keys) and is photographed after its keys. Nothing here sends PTT, starts
the crossband repeater (its # is never pressed), sends a beacon, runs a reset, or stays on the settings a UI test never
changes (uitests/core.py UNSAFE): a menu's rows are only stepped over. Settings the walk sets (themes, layouts) and the
slots are put back at the end, checked against the snapshot (uitest.State).
"""
import re
import time

import camera
import camlook

# What a walk leaves out, said in every report.
NOT_COVERED = [
    "Transmit, its refusals and emergency frequency (PTT): not keyed in a walk",
    "Crossband running (its start page is shown): it would transmit",
    "Setup, PIN entry, resets, installing and updating, power on and off: they change the radio or restart it",
    "FM broadcast and monitor: the speaker would play",
    "An event or message opened (opening one marks it read, which the radio keeps); their lists are shown",
    "Popups of things heard (a message, an alert, a page, DTMF, CW): nothing is sent to the radio",
]

GROUPS = {  # MENU 0 path: rows to step over with DOWN (none: only its list)
    "1": 6, "1 6": 4, "2": 6, "2 6": 4, "3": 8, "3 1": 6, "4": 8, "4 2": 6, "4 5": 2, "5": 9, "5 5": 7, "5 6": 6, "5 7": 3,
    "5 9": 9, "6": 9, "7": 9, "7 1": 2, "7 3": 4, "7 4": 7, "7 5": 9, "7 7": 3, "8": 8, "8 2": 3, "8 3": 2, "8 5": 5, "8 6": 2,
    "8 8": 9, "9": 9, "9 1": 4, "9 2": 3, "9 3": 3, "9 7": 2, "9 9": 3,
}


def chains():
    """[(chain, [(name, keys), ...])]."""
    out = [
        ("home", [("home", ""), ("home-slot-b", "SLOT"), ("home-slot-c", "SLOT"), ("home-slot-a", "SLOT")]),
        ("mute", [("home-off", "STAR STAR"), ("home-on", "STAR")]),
        ("mute-one", [("home-muted", "STAR")]),
        ("lock", [("home-locked", "HASH:long"), ("home-locked-key", "5"), ("home-unlocked", "HASH:long")]),
        ("vm", [("home-vm-1", "VM"), ("home-vm-2", "VM")]),
        ("edit", [("edit", "SLOT:long")] + [(f"edit-{i}", "RIGHT") for i in range(1, 5)] + [("edit-down", "DOWN"), ("edit-done", "BACK")]),
        ("quick-menu", [("options-home", "STAR:long"), ("options-home-gone", "BACK")]),
        ("quick", [("quick", "MENU")] + [(f"quick-{i}", "DOWN") for i in range(2, 11)] + [("quick-back", "BACK")]),
        ("more", [("more", "MENU:long")] + [(f"more-{i}", "DOWN") for i in range(2, 10)]),
        ("holds", [("holds", "HASH"), ("holds-2", "HASH"), ("holds-3", "HASH")]),
        ("squelch", [("hold-squelch", "3:long"), ("squelch-kept", "BACK")]),
        ("tones", [("hold-tones", "5:long"), ("tones-row", "DOWN"), ("tones-back", "BACK")]),
        ("offset", [("hold-offset", "8:long"), ("offset-back", "BACK")]),
        ("scope", [("hold-scope", "1:long"), ("scope-marker", "RIGHT"), ("scope-back", "BACK")]),
        ("entry", [("entry-1", "1"), ("entry-2", "4"), ("entry-3", "6"), ("entry-4", "DOWN"), ("entry-back", "BACK"), ("entry-gone", "BACK:long")]),
        ("zones", [("zones", "VM:long"), ("zones-down", "DOWN"), ("zones-no-options", "MENU:long")]),
        ("scan", [("scan", "SIDE2"), ("scan-hits", "MENU"), ("scan-back", "BACK"), ("scan-off", "SIDE2")]),
        ("counter", [("counter", "SIDE2:long")]),
    ]
    for g, rows in GROUPS.items():
        n = g.replace(" ", "")
        out.append((f"m0{n}", [(f"m0{n}", f"MENU 0 {g}")] + [(f"m0{n}-{i}", "DOWN") for i in range(2, rows + 1)]))
    more = [
        ("lists", [("ranges", "MENU 0 1 4"), ("ranges-back", "BACK"), ("skips", "5")]),
        ("browse", [("browse", "MENU 0 2 1"), ("browse-in", "MENU"), ("browse-down", "DOWN"), ("browse-options", "MENU:long"), ("browse-back", "BACK")]),
        ("repeater", [("add-repeater", "MENU 0 2 2"), ("add-repeater-down", "DOWN")]),
        ("zones-menu", [("zones-menu", "MENU 0 2 3"), ("zone-edit", "SLOT"), ("zone-edit-down", "DOWN")]),
        ("scope-menu", [("scope-open", "MENU 0 3 1 6")]),
        ("counter-menu", [("counter-menu", "MENU 0 3 2")]),
        ("hf", [("hf", "MENU 0 3 3"), ("hf-step", "RIGHT"), ("hf-tune", "UP"), ("hf-more", "MENU:long"), ("hf-back", "BACK")]),
        ("xb", [("crossband-start", "MENU 0 3 4"), ("crossband-down", "DOWN")]),
        ("tone-search", [("tone-search", "MENU 0 3 5")]),
        ("sats", [("satellites", "MENU 0 3 6"), ("satellites-right", "RIGHT")]),
        ("sstv", [("sstv", "MENU 0 3 7"), ("sstv-to-send", "RIGHT"), ("sstv-card", "RIGHT"), ("home-after-sstv", "BACK:long")]),
        ("acars", [("acars", "MENU 0 3 8")]),
        ("log", [("event-log", "MENU 0 4 1"), ("event-options", "MENU:long")]),
        ("pages", [("pages", "MENU 0 4 2 1")]),
        ("pager-entry", [("pager-freq", "MENU 0 4 2 3"), ("pager-freq-1", "4 3 9")]),
        ("capcodes", [("capcodes", "MENU 0 4 2 4"), ("capcodes-1", "1 2")]),
        ("same", [("same-codes", "MENU 0 4 5 2")]),
        ("fox", [("fox-hunt", "MENU 0 4 7")]),
        ("heard", [("aprs-heard", "MENU 0 5 1"), ("aprs-heard-options", "MENU:long"), ("aprs-options-down", "DOWN"), ("aprs-options-back", "BACK")]),
        ("traffic", [("aprs-traffic", "MENU 0 5 1 MENU:long 8")]),
        ("sent", [("aprs-sent", "MENU 0 5 1 MENU:long 3")]),
        ("messages", [("messages", "MENU 0 5 2"), ("messages-options", "MENU:long")]),
        ("quick-messages", [("quick-messages", "MENU 0 5 2 MENU:long 2"), ("quick-messages-down", "DOWN")]),
        ("contacts", [("contacts", "MENU 0 5 2 MENU:long 3")]),
        ("comment", [("aprs-comment", "MENU 0 5 5 3"), ("aprs-comment-typed", "4 4 3 3")]),
        ("fixed", [("fixed-position", "MENU 0 5 5 5"), ("fixed-position-typed", "4 5")]),
        ("smart", [("smart-beacon", "MENU 0 5 6 6"), ("smart-beacon-down", "DOWN")]),
        ("path", [("custom-path", "MENU 0 5 9 2")]),
        ("reply", [("auto-reply", "MENU 0 5 9 9")]),
        ("gps", [("gps", "MENU 0 6 2"), ("gps-sky", "RIGHT"), ("gps-3", "RIGHT"), ("gps-back", "LEFT"), ("gps-options", "MENU:long")]),
        ("waypoints", [("waypoints", "MENU 0 6 7"), ("waypoint", "MENU")]),
        ("permit", [("permit", "MENU 0 7 5 7"), ("permit-down", "DOWN")]),
        ("dtmf", [("dtmf-dialer", "MENU 0 8 5 1"), ("dtmf-typed", "1 2 3 STAR")]),
        ("dtmf-mem", [("dtmf-memories", "MENU 0 8 5 2"), ("dtmf-memories-down", "DOWN")]),
        ("keytest", [("key-test", "MENU 0 9 1 2"), ("key-test-5", "5"), ("key-test-up", "UP")]),
        ("shortcuts", [("shortcuts", "MENU 0 9 1 3"), ("shortcuts-down", "DOWN")]),
        ("linkpage", [("link-status", "MENU 0 9 2 2")]),
        ("ssb", [("ssb-patch", "MENU 0 9 6")]),
        ("about", [("about", "MENU 0 9 8")] + [(f"about-{i}", "RIGHT") for i in range(2, 9)]),
        ("advsq", [("advanced-squelch", "MENU 0 9 9 1"), ("advanced-squelch-down", "DOWN")]),
        ("cal", [("calibration", "MENU 0 9 9 2")]),
        ("status", [("status-knob", "HASH HASH")]),
    ]
    return out + more


# Themes and layouts: each with these chains, so the colours of the parts are seen in every theme.
LOOKS = [("0 7 1 1", t) for t in ("Daylight", "Night red", "Cyberpunk", "Colour")] + [("0 7 2", t) for t in ("Watch + activity", "Single + scope")]
LOOK_CHAINS = [("look", [("home", ""), ("quick", "MENU"), ("menu", "BACK:long MENU:long"), ("group", "7"), ("about", "BACK:long MENU 0 9 8")])]


def redraw(booth, args):
    """`camera.py redraw KEYS`: three times the keys' redraw measured."""
    key = " ".join(args) or "MENU"
    for times in measure(booth, key):
        booth.log(times)
    return 0


def measure(booth, key, n=3, exposure=160):
    """A key's redraw in short exposures, n times from home: per time the ms from the key to the first and to the last
    change, and how many frames showed neither the old nor the new screen (a redraw under way). 30 frames a second:
    good to about 35 ms."""
    cam, out = booth.cam, []
    keep = (cam.exposure, cam.gain)
    cam.gain = min(255, int(cam.gain * cam.exposure / exposure))
    cam.set_exposure(exposure)
    time.sleep(1)
    import numpy as np
    try:
        for _ in range(n):
            booth.home()
            booth.settle()
            time.sleep(0.3)
            t0 = time.time()
            booth.keys(key)
            done = time.time()
            frames = [(t, camlook.box(cam.pixels(j), 2)) for t, j in cam.since(t0 - 0.2, 45)]
            old = np.mean([f for t, f in frames if t < t0][:5], axis=0)
            new = np.mean([f for _, f in frames[-6:]], axis=0)
            far = lambda a, b: float((np.abs(a - b).max(-1) > 25).mean())  # noqa: E731
            whole = max(far(old, new), 1e-6)
            moved = [t for t, f in frames if far(f, old) > 0.05 * whole and t > t0]
            settled = [t for t, f in frames if far(f, new) > 0.05 * whole]
            between = sum(1 for _, f in frames if far(f, old) > 0.05 * whole and far(f, new) > 0.05 * whole)
            out.append(dict(key=key, answered_ms=round((done - t0) * 1000), first_ms=round((moved[0] - t0) * 1000) if moved else None,
                            last_ms=round((settled[-1] - t0) * 1000) if settled else None, between=between))
    finally:
        cam.gain = keep[1]
        cam.set_exposure(keep[0])
        time.sleep(0.5)
    return out


def walk(booth, only=(), log=None):
    """Every chain (or those with a name in `only`), then the themes and layouts; the settings and slots put back."""
    import uitest
    log = log or booth.log
    state = uitest.State(booth.r)
    state.base_nd = state.nondefault()
    want = lambda c, steps: not only or any(o in c or any(o in n for n, _ in steps) for o in only)  # noqa: E731
    try:
        booth.home()
        booth.base_marks = camera.marks(booth.r)
        booth.walk_state = state
        booth.cmd("set 0 7 5 1 Off")  # no key beeps in the room
        for c, steps in chains():
            if want(c, steps):
                run(booth, steps)
        for path, value in LOOKS:
            sets = [(c, [(f"{value.lower().replace(' + ', '-').replace(' ', '-')}-{n}", k) for n, k in steps]) for c, steps in LOOK_CHAINS]
            if not any(want(c, steps) for c, steps in sets):
                continue
            booth.home()
            was = booth.cmd(f"get {path}")
            booth.cmd(f"set {path} {value}")
            for _, steps in sets:
                run(booth, steps)
            booth.home()
            booth.cmd(f"set {path} {was.split(': ', 1)[1].replace(' (not the default)', '').strip()}")
            booth.steps = [s for s in booth.steps if s[0] != "cmd" or s[1].split()[1:4] != path.split()]
    except KeyboardInterrupt:
        log("stopped: what was seen is reported")
    finally:
        notes = []
        booth.r.press("BACK", long=True)
        put = state.restore(notes, state.base_nd)
        booth.r.press("BACK", long=True)
        notes += camera.set_marks(booth.r, booth.base_marks)
        left = uitest.dump_diff(state.dump, booth.r.cmd("dump")) + notes
        log(f"put back: {', '.join(put) or 'nothing'}" + (f"; LEFT CHANGED: {'; '.join(left)}" if left else ""))
        booth.left = left


def run(booth, steps):
    """One chain from home, a photograph after each step's keys. A step the two answer differently (the simulator on
    another screen) ends the chain's rest as skipped, then both start level again."""
    try:
        chain(booth, steps)
        back(booth)
    except (OSError, TimeoutError, booth.lost) as e:
        done = {r["name"] for r in booth.results}
        skip(booth, [n for n, _ in steps if n not in done], f"{type(e).__name__}: {e}")
        time.sleep(1)
        booth.r.press("BACK", long=True)
        booth.resync()


def back(booth):
    """What the chain's keys changed on the slots (off, muted, the active one, a channel) put back on both, so that the
    next chain starts where the replay does: at the flash read, plus the settings in its steps."""
    booth.home()
    st = booth.walk_state
    if camera.marks(booth.r) == booth.base_marks and st.slot_lines() == st.slots and \
            camera.marks(booth.sim.r) == booth.base_marks:
        return
    left = camera.set_marks(booth.r, booth.base_marks)
    st.restore_slots(left)
    booth.r.press("BACK", long=True)
    left += camera.set_marks(booth.r, booth.base_marks)
    if left:
        booth.log(f"  not put back after a chain: {'; '.join(left)}")
    booth.level()


def skip(booth, names, why):
    for n in names:
        booth.results.append(dict(name=n, what="", steps=list(booth.steps), at=time.time(), result="skipped", screen="?", title="", why=why))
        booth.log(f"  [skipped] {n}: {why}")


# Rows that change what the radio keeps, restart it or transmit, whatever page they are on.
ACTS = re.compile(r"(?i)\b(mark|delete|clear|reset|erase|wipe|remove|restore|send|sending|resend|beacon now|transmit|key up|run setup|update|install|"
                  r"power off|restart|start)\b")
# Where # and * only show something: elsewhere they clear a list's row, a filter or a memory, or start a message.
PAGES = ("Setup and reset", "Transmit")  # groups: they only list rows, each looked at itself
HASH_STAR = ("Home", "Info", "Dtmf", "Dialer")


def refused(key, ui):
    """Why the walk doesn't press `key` on the page the readback `ui` shows, or None. It only looks: a row that
    deletes, clears, resets, sends or transmits is never pressed, nor an options row that opens no page (Dec 23, 2026:
    a wrong digit pressed "Mark all read" on the bench radio)."""
    screen = ui["screen"].get("id")
    if "PTT" in key:
        return "PTT transmits"
    k = key.split(":")[0]
    if k in ("HASH", "STAR"):
        return None if screen in HASH_STAR else f"{k} can clear or send on {screen}"
    if k.isdigit():
        row = next((r for r in ui["rows"] if str(r["num"]) == k), None)
    elif key in ("MENU", "OK"):
        row = next((r for r in ui["rows"] if r["sel"]), None)
    else:
        return None
    if row and row["name"] not in PAGES and ACTS.search(row["name"]):
        return f"{row['name']!r} changes the radio or transmits"
    if screen == "Options" and (not row or row["value"] != ">"):
        return f"the options' row {row and row['name']!r} opens no page"
    return None


def press(booth, keys):
    """A step's keys on both, each looked at first ([`refused`])."""
    for key in keys.split():
        k = key.split(":")[0]
        if k.isdigit() or k in ("MENU", "OK", "HASH", "STAR", "PTT", "PTTB"):
            booth.settle()
            why = refused(key, booth.r.ui())
            if why:
                raise OSError(f"{keys}: {key} left alone, {why}")
        booth.keys(key)


def chain(booth, steps):
    booth.home()
    for k, (name, keys) in enumerate(steps):
        if keys:
            press(booth, keys)
        if name == "scan-off":
            booth.level()  # each scan stopped at a frequency of its own
        masks = camera.live(booth.r.ui(), booth.radio)
        res = booth.shoot(name, masks=masks)
        if res["result"] == "skipped" and "another screen" in res["why"]:
            skip(booth, [n for n, _ in steps[k + 1:]], f"not reached: the two went apart at {name}")
            booth.r.press("BACK", long=True)
            booth.resync()
            return
