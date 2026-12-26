"""The status bar and the Status page (chapter 8, SBAR-*), About and its help pages (HELP-*)."""
import re

from . import jobs
from .core import test
from .restart import self_test_page

BAR_KEYS = {"lock", "scan", "watch", "inbox", "alert", "gps", "bt_on", "bt", "battery", "low", "cutoff", "dry", "lpm", "clock", "utc", "call", "mcu", "switches", "held_us", "why", "vox", "spk"}  # dry: SBAR-22; bt_on: SBAR-8; lpm: SBAR-24; vox: SBAR-25; spk: SBAR-26; mcu ... why: PWR-26.6
# A fixed supply (the RM-08): its volts in mV and their colour in place of the battery's %, low and cut-off.
SUPPLY_KEYS = BAR_KEYS - {"battery", "low", "cutoff"} | {"supply", "tier"}
CPU_KEYS = {"cpu", "cpu24", "cpu120", "at24"}  # SELF-9.1, SELF-9.3: once measured, and each speed only if it stayed there


@test("SBAR-14", "PWR-8", "SBAR-10", pages=("Status",))
def status_page_lists_states(t):
    """The Status page lists the states in words and follows them (Battery Save, GPS, VOX, Key lock); Battery
    Save shows there and never in the status bar."""
    u = t.keys("OK 0 0")
    power = "Battery" if jobs.has("battery", t.radio) else "Supply"
    # no Battery Save on the RM-08: Low Power Mode's row in its place
    save = "Battery Save" if jobs.has("battery_save", t.radio) else "Low Power Mode"
    for name in ("Transmit", "Region", "Watch", "Scan", save, "GPS", "Bluetooth", power, "Key lock",
                 "VOX", "Weather alerts"):
        t.check(u.row(name) is not None, f"a {name} row", u.names())
    if save != "Battery Save":
        t.check(u.row("Battery Save") is None, "no Battery Save row", u.names())
        t.eq(u.row(save)["value"], t.get("0 7 7 2").split(":")[0], "Low Power Mode follows the setting")
    else:
        t.eq(u.row("Battery Save")["value"], t.get("0 7 7 1"), "Battery Save follows the setting")
    t.check(u.row("Transmit")["value"], "the transmit state in words", u.row("Transmit"))
    unit = "%" if power == "Battery" else " V"
    # a supply above its sense's range reads "OK (above 12.3 V)" (SBAR-9.4), never a number then
    t.check(u.row(power)["value"].rstrip(")").endswith(unit), f"the {power.lower()} in {unit.strip()}", u.row(power))
    if save == "Battery Save":
        t.set("0 7 7 1", "Off")
        u = t.ui()
        t.eq(u.row("Battery Save")["value"], "Off", "Battery Save off: the row follows")
        t.set("0 7 7 1", "Level 2")
        u = t.ui()
        t.eq(u.row("Battery Save")["value"], "Level 2", "Level 2: the row follows")
    want = BAR_KEYS if jobs.has("battery", t.radio) else SUPPLY_KEYS
    t.eq(set(u.bar) - {"args"} - CPU_KEYS, want, "the status bar carries nothing for it")
    if t.sim:
        t.note("GPS off: the simulator's GPS ignores 0 6 1 (radio only)")
        return
    t.set("0 6 1", "Off")
    u = t.ui(0.5)
    t.check(u.row("GPS")["value"].startswith("Off"), "GPS off: the row", u.row("GPS"))
    t.eq(u.bar["gps"], "off", "GPS off: no GPS icon")


@test("SBAR-15", "SBAR-13", pages=("Gps", "Group", "Quick", "Status"))
def status_rows_open_their_setting(t):
    """OK on a Status row opens that row's setting: Battery Save, VOX, GPS; BACK returns to the row."""
    # the RM-08: Low Power Mode's row opens its list (0 7 7), on its first row
    save = ("Battery Save", "Battery Save") if jobs.has("battery_save", t.radio) else ("Low Power Mode", "Battery Save")
    for name, want in (save, ("GPS", "GPS"), ("VOX", "VOX")):
        t.home()
        u = t.keys("OK 0 0")
        i = u.names().index(name)
        u = t.keys(" ".join(["DOWN"] * i) + " OK" if i else "OK")
        t.check(u.id in ("Group", "Quick", "Value", "Gps"), f"{name}: a setting opens", u.id)
        if u.id != "Gps":  # the GPS row opens the GPS page (on/off, fix, position)
            t.eq(u.sel["name"] if u.sel else (u["value"] or {}).get("args", [None])[0], want, f"{name}: on its setting")
        u = t.keys("BACK")
        t.eq((u.id, u.sel and u.sel["name"]), ("Status", name), f"{name}: BACK to the row")


@test("SBAR-11", "SBAR-4", pages=("Home", "Scan"))
def bar_shows_lock_and_scan(t):
    """States that change what a key does are in the bar: the padlock while locked, SCN while the active slot
    scans; each appears only when it applies."""
    u = t.ui()
    t.eq((u.bar["lock"], u.bar["scan"]), (0, 0), "nothing at rest")
    t.keys("SIDE2")
    u = t.ui(0.3)
    t.eq(u.bar["scan"], 1, "SIDE2 scan: SCN")
    t.keys("SIDE2")
    t.home()
    t.eq(t.ui(0.3).bar["scan"], 0, "scan stopped: no SCN")
    u = t.press("HASH", long=True)
    t.eq(u.bar["lock"], 1, "locked: the padlock")
    u = t.press("HASH", long=True)
    t.eq(u.bar["lock"], 0, "unlocked")


@test("SBAR-19", "SBAR-9", pages=("Group", "Home", "Info", "Status"))
def battery_icon_status_about(t):
    """The battery: an icon in the bar (always), the percentage on Status, the volts on System (SELF-9); no "Battery as"
    anywhere in Display. A fixed supply (the RM-08): its volts in the bar (`supply`, mV, in the normal colour at
    13.8 V: `tier=0`) and on Status's Supply row, no %."""
    u = t.ui()
    if jobs.has("battery", t.radio):
        t.check(isinstance(u.bar.get("battery"), int), "the bar always has the battery", u.bar)
        u = t.keys("OK 0 0")
        t.check(u.row("Battery")["value"].endswith("%"), "Status: %", u.row("Battery"))
    else:
        mv = u.bar.get("supply")
        # SBAR-9.4: the bar's supply in tenths of a volt (x100 here); 25400 (254, DV_ABOVE) is above the sense's
        # range (about 12.3 V), as a 13.8 V supply always is: the icon alone, no number
        above = mv == 25_400
        t.check(isinstance(mv, int) and (above or 9_000 <= mv <= 16_000), "the bar always has the supply", u.bar)
        t.check("battery" not in u.bar, "no battery in the bar", u.bar)
        if mv and mv > 11_500:
            t.eq(u.bar.get("tier"), 0, "above 11.5 V: the normal colour")
        u = t.keys("OK 0 0")
        v = u.row("Supply")["value"]
        t.check(v.rstrip(")").endswith(" V") and "%" not in v, "Status: volts, no %", u.row("Supply"))
        t.check(u.row("Battery") is None, "Status: no Battery row", u.names())
        t.eq(v, "OK (above 12.3 V)" if above else f"{mv // 1000}.{mv % 1000 // 100} V", "Status: the bar's supply")
    t.home()
    u = t.keys("OK 0 9 8 RIGHT")
    power = "Battery" if jobs.has("battery", t.radio) else "Supply"
    t.check(u.row(power)["value"].rstrip(")").endswith("V"), "System: volts", u.row(power))
    for path in ("OK 0 7", "OK 0 7 3"):
        t.home()
        u = t.keys(path)
        t.check(not any("Battery as" in n for n in u.names()), f"{path}: no Battery as", u.names())


@test("HELP-1", "SBAR-5", "SELF-9", pages=("Group", "Info"))
def about_pages_go_round(t):
    """◀▶ on About go round its pages: About, System, Manual, Keys, Side+PTT, Holds, Menu nos, LEDs (HELP-6), Self-test; the hint
    bar names the page ▶ goes to; every name fits 8 characters; BACK leaves."""
    u = t.keys("OK 0 9 8")
    # the RM-08 has no LEDs page (jobs.FEATURES "leds_help"): ▶ passes it over
    leds = ["LEDs"] if jobs.has("leds_help", t.radio) else []
    want = ["About", "System", "Manual", "Keys", t.word("keys_page"), "Holds", "Menu nos"] + leds + ["Checks", "About"]
    pages, lasts = [u], []  # each page's first screen, and its last (a page in parts: Ferrite XL)
    for _ in range(len(want) - 1):
        last, u = t.next_page("RIGHT", u)
        lasts.append(last)
        pages.append(u)
    titles = [p.title for p in pages]
    t.eq(titles, want, "the pages")
    t.check(all(len(x) <= 8 for x in titles), "names fit 8 characters", titles)
    odd = []
    for cur, nxt in zip(lasts, pages[1:]):
        label = cur.hint(t.hk("LEFT_RIGHT"))
        if label is None and (cur.hint("#") or t.radio == "rt950xl"):
            continue  # (Ferrite XL's bar may have no room for it) a help page's hint names #'s next help page (HOME-10)
        if label not in (nxt.name, nxt.title):
            odd.append(f"{cur.title}: hint {label!r}, next {nxt.name!r}")
    t.eq(odd, [], "each hint names the next page")
    if t.can("LEFT"):
        u = t.keys("LEFT")
        t.eq(u.title, "Checks", "◀ goes back")
    else:
        t.note(f"no ◀ on the {jobs.RADIOS[t.radio]}: going back not checked")
    u = t.keys("BACK")
    t.eq((u.id, u.sel and u.sel["name"]), ("Group", "About"), "BACK leaves to System, on About")


@test("BOOT-11", "SELF-5", "SELF-8", "SELF-9", pages=("Info",))
def about_rows(t):
    """About: version, MCU, the unique ID (one row, base32), SPI flash, calibration, the transmit state, self-test, the
    SI4732's revisions, SSB patch (installed or the path to install it); System (▶): CPU, RAM, stack free, MCU temp,
    battery, uptime."""
    u = t.keys("OK 0 9 8")
    want = ["Version", "MCU", "ID", "SPI flash", "Calibration", "Transmit", "Self-test", "SI4732", "SSB patch"]
    if t.radio == "rm08":  # its 16 px text: the rows people read first, first (ui/rm08/info.rs ABOUT_LARGE)
        want = ["Version", "Transmit", "Self-test", "Calibration", "ID", "MCU", "SPI flash", "SI4732", "SSB patch"]
    elif t.radio == "rt950xl":  # Ferrite XL's (ui/rt950xl/info.rs ABOUT_XL)
        want = ["Version", "Transmit", "Calibration", "Self-test", "ID", "MCU", "SPI flash", "SI4732", "SSB patch"]
    t.eq(u.names(), want, "the About rows")
    t.check(re.fullmatch(r"(?:[0-9A-HJKMNP-TV-Z]{5} ){3}[0-9A-HJKMNP-TV-Z]{5}|Not read", u.row("ID")["value"] or ""),
            "the unique ID, base32 on one row", u.row("ID"))
    t.check(u.row("Version")["value"].startswith("v"), "the version", u.row("Version"))
    t.check(u.row("Transmit")["value"], "the transmit state", u.row("Transmit"))
    t.check(u.row("SSB patch")["value"], "the SSB patch state", u.row("SSB patch"))
    t.check(re.fullmatch(r"FW \w\.\w, rev \w, cmp \w\.\w|Not read", u.row("SI4732")["value"] or ""), "the SI4732's revisions",
            u.row("SI4732"))
    t.note(f"About: {[(r['name'], r['value']) for r in u.rows]}")
    u = t.keys("RIGHT")
    power = "Battery" if jobs.has("battery", t.radio) else "Supply"  # the RM-08's supply row says Supply
    t.eq(u.names(), ["CPU", "RAM", "Stack free", "MCU temp", power, "Uptime", "Clock"], "the System rows")
    t.note(f"System: {[(r['name'], r['value']) for r in u.rows]}")


@test("SBAR-7", pages=("Status",))
def gps_icon_follows_the_fix(t):
    """The GPS icon shows only with GPS on: outline (gps=searching) while it searches, solid (gps=fix) with a
    fix, none (gps=off) with GPS off; the Status page's GPS row says the same."""
    u = t.keys("OK 0 0")
    row = u.row("GPS")["value"]
    gps = u.bar["gps"]
    want = "off" if row.startswith("Off") else "fix" if row.startswith("Fix") else "searching"
    t.eq(gps, want, f"the bar's icon for GPS {row!r}")
    # Off: no icon; Auto can have the receiver off too (it says so in the GPS row, checked above)
    if t.get("0 6 1") == "Off":
        t.eq(gps, "off", "GPS set Off: no icon")
    if t.sim:
        t.note("GPS off and on: the simulator's GPS ignores 0 6 1 (radio only)")
        return
    t.set("0 6 1", "Off")
    u = t.ui(0.8)
    t.eq((u.bar["gps"], u.row("GPS")["value"]), ("off", "Off"), "GPS off: no icon")
    t.set("0 6 1", "On")
    u = t.wait(lambda u: u.bar["gps"] != "off", timeout=5, what="GPS on: the icon back")
    t.check(u.bar["gps"] in ("searching", "fix"), "outline or solid", u.bar)


@test("BOOT-8", "SELF-2", "BACKUP-4", "TX-15", pages=("Info", "Status"))
def transmit_lock_follows_the_checks(t):
    """Transmit is Ready only when the MCU and calibration checks pass (Self-test page), and About and Status say
    the same; the calibration page's CRC at install matches while it reads Valid, and a lock names its reason."""
    u = t.keys("OK 0 9 8")
    tx = u.row("Transmit")["value"]
    cal = u.row("Calibration")["value"]
    u = self_test_page(t)
    t.eq(u.title, "Checks", "◀ from About (▶ round without ◀): the self-test page")
    checks = {r["name"]: r["value"] for r in u.rows}
    t.check({"MCU", "Calibration"} <= set(checks), "the MCU and calibration checks", checks)
    passed = checks["MCU"] == "OK" and checks["Calibration"] == "OK"
    if tx == "Ready":
        t.check(passed, "Ready: the MCU and calibration checks passed", checks)
    else:
        t.check(len(tx) > 5 and tx != "Locked", "locked: the reason in words", tx)
    if not passed:
        t.check(tx != "Ready", "a failed MCU or calibration check locks transmit", (tx, checks))
    t.home()
    u = t.keys("OK 0 0")
    t.eq(u.row("Transmit")["value"], tx, "Status says what About says")
    t.home()
    u = t.keys("OK 0 9 9 2 OK")
    t.eq(u.id, "Info", "OK on 0 9 9 2: the calibration page")
    page = {r["name"]: r["value"] for r in u.rows}
    t.eq(page.get("Status"), cal, "its status is About's")
    if cal == "Valid":
        t.eq(page.get("CRC at install"), "Matches", "valid: the CRC recorded at install matches")
    t.note(f"transmit {tx!r}, calibration {cal!r}, checks {checks}")


@test("UPD-8", "SAFE-2", "UPD-7", pages=("Group", "Info"))
def no_pending_update_on_a_clean_radio(t):
    """About on a radio with nothing at 0x300000: no "pending stock update" line; there is no update screen in
    the menus (System has no update row)."""
    u = t.keys("OK 0 9 8")
    t.check(not any("pending" in (r["name"] + r["value"]).lower() or "update" in r["name"].lower() for r in u.rows),
            "no pending-update line", [(r["name"], r["value"]) for r in u.rows])
    t.home()
    u = t.keys("OK 0 9")
    t.check(not any("update" in r["name"].lower() for r in u.rows), "System: no update row", u.names())


@test("GPS-28", where="radio", slow=True, pages=("Gps",))
def gps_screen_keeps_the_module_running(t):
    """With the GPS position page (0 6 2) open the module keeps running: its sentences keep coming (the terminal's
    `gps` age stays a few seconds) for two minutes; no standby while the page is open. On Auto the module may be
    between wakes when the page opens: it gets 15 s to send its first sentence before the two minutes start."""
    t.need(t.get("0 6 1") != "Off", "GPS is off")
    import re
    import time
    u = t.keys("OK 0 6 2")
    t.eq(u.id, "Gps", "MENU 0 6 2")
    woke = time.time() + 15
    while time.time() < woke:
        m = re.search(r"(\d+) s ago", t.cmd("gps"))
        if m and int(m.group(1)) <= 5:
            break
        time.sleep(1)
    worst = 0
    end = time.time() + 120
    while time.time() < end:
        out = t.cmd("gps")
        m = re.search(r"(\d+) s ago", out)
        t.check(m, "the GGA sentence and its age", out)
        worst = max(worst, int(m.group(1)))
        t.check(worst <= 5, "a sentence within 5 s all along (no standby)", out)
        time.sleep(10)
    t.eq(t.ui().id, "Gps", "still on the page")
    t.note(f"oldest sentence seen: {worst} s")
