"""The pager's names (DEC-24): set over the link, shown in the capcode's place, and Named only."""
import struct
import time

import ferrite_link as fl

from .core import test


def name_rec(cap, name):
    return struct.pack("<I", cap) + name.encode().ljust(12, b"\x00")


@test("DEC-24", "DEC-24.1", "DEC-24.2", "LINK-75", where="sim", slow=True, pages=("Home",))
def pager_names_on_the_rows(t):
    """A capcode named over the link (WRITE_MANY of record 17) reads back by READ_MANY; with Pager mode on, the
    simulator's pages to it show its name on C's card in the capcode's place; with Named only (0 4 2 6) on and only
    another capcode named, its pages stop coming in. Names, Decode and Named only are put back after."""
    link = t.r.link

    def write(recs):
        s, a = link.ask(fl.BEGIN, struct.pack("<H", 1))
        t.check(s == 0, "BEGIN", fl.why(s, a))
        try:
            frame = bytes([fl.PAGER_NAME]) + b"".join(struct.pack("<HB", i, len(r)) + r for i, r in recs)
            s, a = link.ask(fl.WRITE_MANY, frame)
            t.check(s == 0, "WRITE_MANY pager names", fl.why(s, a[1:]))
        finally:
            link.ask(fl.END, b"")

    def card_c():
        return t.home().cards["C"]

    t.need(t.get("0 4 2 2") == "Off", "Pager mode is on already")
    write([(0, name_rec(1_234_567, "Club net"))])
    got = dict(link.read_many(fl.PAGER_NAME, 0, 16)[0])
    t.eq(got.get(0), name_rec(1_234_567, "Club net"), "READ_MANY reads the name back")
    try:
        t.set("0 4 2 2", "On")
        seen = set()
        end = time.time() + 75
        while time.time() < end and not any(s.startswith("Club net") for s in seen):
            seen.add(card_c().get("last", ""))
            time.sleep(1)
        t.check(any(s.startswith("Club net ") for s in seen), "a page to 1234567 shows its name on C's card", seen)
        # Named only, with only an unheard capcode named: nothing more comes in
        write([(0, b""), (1, name_rec(42, "Nobody"))])
        t.set("0 4 2 6", "On")
        n = int(card_c().get("pages", 0))
        time.sleep(45)
        t.eq(int(card_c().get("pages", 0)), n, "Named only: no page from an unnamed capcode")
    finally:
        t.set("0 4 2 6", "Off")
        t.set("0 4 2 2", "Off")
        write([(0, b""), (1, b"")])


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
        # two whole 10 s windows of key beeps (MENU opens the menu with a beep, EXIT leaves it with another)
        end = time.time() + 21
        while time.time() < end:
            t.keys("MENU", settle=0.3)
            t.keys("EXIT", settle=0.3)
        gap = pager_gap(t)
        t.check(gap is not None and 0 < gap < 60, "the decoders' longest gap between turns, Pager mode on, key beeps playing (ms)", gap)
    finally:
        t.set("0 4 2 2", "Off")
        t.set("0 7 5 1", beep or "On")
        t.home()
