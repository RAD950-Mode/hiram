"""The pager's names (DEC-24): set over the link, shown in the capcode's place, and Named only."""
import struct
import time

import ferrite_link as fl

from .core import test


def name_rec(cap, name):
    return struct.pack("<I", cap) + name.encode().ljust(12, b"\x00")


def write_names(t, recs):
    """The pager's names (WRITE_MANY of record 17) as [(index, record or b"")]."""
    link = t.r.link
    s, a = link.ask(fl.BEGIN, struct.pack("<H", 1))
    t.check(s == 0, "BEGIN", fl.why(s, a))
    try:
        frame = bytes([fl.PAGER_NAME]) + b"".join(struct.pack("<HB", i, len(r)) + r for i, r in recs)
        s, a = link.ask(fl.WRITE_MANY, frame)
        t.check(s == 0, "WRITE_MANY pager names", fl.why(s, a[1:]))
    finally:
        link.ask(fl.END, b"")


def card_c(t):
    return t.home().cards["C"]


# Two tests, not one: the simulator sends a page every 20 s, so each waits about a minute, and side by side they no
# longer hold the whole suite up (ferrite#895).
@test("DEC-24", "DEC-24.1", "LINK-75", where="sim", slow=True, pages=("Home",))
def pager_names_on_the_rows(t):
    """A capcode named over the link (WRITE_MANY of record 17) reads back by READ_MANY; with Pager mode on, the
    simulator's pages to it show its name on C's card in the capcode's place. Name and Decode are put back after."""
    t.need(t.get("0 4 2 2") == "Off", "Pager mode is on already")
    write_names(t, [(0, name_rec(1_234_567, "Club net"))])
    got = dict(t.r.link.read_many(fl.PAGER_NAME, 0, 16)[0])
    t.eq(got.get(0), name_rec(1_234_567, "Club net"), "READ_MANY reads the name back")
    try:
        t.set("0 4 2 2", "On")
        seen = set()
        end = time.time() + 75
        while time.time() < end and not any(s.startswith("Club net") for s in seen):
            seen.add(card_c(t).get("last", ""))
            time.sleep(1)
        t.check(any(s.startswith("Club net ") for s in seen), "a page to 1234567 shows its name on C's card", seen)
    finally:
        t.set("0 4 2 2", "Off")
        write_names(t, [(0, b"")])


@test("DEC-24.2", "LINK-75", where="sim", slow=True, pages=("Home",))
def pager_named_only(t):
    """With Pager mode on, the simulator's pages come in; with Named only (0 4 2 6) on and only a capcode named that
    none of them is for, they stop. Names, Decode and Named only are put back after."""
    t.need(t.get("0 4 2 2") == "Off", "Pager mode is on already")
    try:
        t.set("0 4 2 2", "On")
        first = int(card_c(t).get("pages", 0))
        end = time.time() + 45
        while time.time() < end and int(card_c(t).get("pages", 0)) == first:
            time.sleep(1)
        t.check(int(card_c(t).get("pages", 0)) > first, "pages come in before Named only is on")
        write_names(t, [(1, name_rec(42, "Nobody"))])
        t.set("0 4 2 6", "On")
        n = int(card_c(t).get("pages", 0))
        time.sleep(45)  # two pages' time
        t.eq(int(card_c(t).get("pages", 0)), n, "Named only: no page from an unnamed capcode")
    finally:
        t.set("0 4 2 6", "Off")
        t.set("0 4 2 2", "Off")
        write_names(t, [(1, b"")])


def pager_gap(t):
    """The `mcu` line's decoder_gap (DEC-7.2): the longest gap between the chip decoders' turns in the last 10 s window, ms."""
    for line in t.r.ui_text(4).splitlines():
        if line.startswith("mcu "):
            for kv in line.split():
                if kv.startswith("decoder_gap="):
                    return int(kv.split("=", 1)[1])
    return None


@test("DEC-7.2", "DEC-23", where="radio", slow=True, pages=("Home",))
def pager_reads_through_sounds(t):
    """DEC-7.2: with Pager mode on, sounds (key beeps here, the message sound is the same wait) don't stop the
    pager reading its modem: the longest gap between reads stays well inside the BK4829's 8-word FIFO (about 93 ms
    at 1200 baud). Before, each key beep (30 ms, the beep, 30 ms) and the message sound (276 ms) stopped it, and
    pages sent back to back lost words (a Discord report on 0.9.12). Needs no signal: it reads the gap the radio
    measures."""
    t.need(t.get("0 4 2 2") == "Off", "Pager mode is on already")
    beep = t.get("0 7 5 1")
    try:
        t.set("0 7 5 1", "On")
        t.set("0 4 2 2", "On")
        t.home()
        # two whole 10 s windows of key beeps (OK opens the menu with a beep, BACK leaves it with another)
        end = time.time() + 21
        while time.time() < end:
            t.keys("OK", settle=0.3)
            t.keys("BACK", settle=0.3)
        gap = pager_gap(t)
        t.check(gap is not None and 0 < gap < 60, "the decoders' longest gap between turns, Pager mode on, key beeps playing (ms)", gap)
    finally:
        t.set("0 4 2 2", "Off")
        t.set("0 7 5 1", beep or "On")
        t.home()
