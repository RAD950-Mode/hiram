"""APRS chat (APRS-61): Messages by station, a conversation, its options.

The readback (APRS-61.10): `chat page="list" stations=3 new=2 sel=0` and a `msg` line a row, or `chat page="talk"
with="VE3KPW-9" n=2 new=0 sel=0` and a `msg in|out` line a message. On the simulator only: opening a conversation reads
its messages, and these tests delete."""
import re

from .core import test

# A simulator of its own, with the sample's messages: the resets other tests make (setupui) leave none. Any flag gives
# one; this one touches nothing here.
OWN = ("--no-ssb-patch",)


def chat(u):
    """(the `chat` line's fields, the `msg` lines)."""
    line = next((ln for ln in u.lines if ln.startswith("chat ")), "")
    f = {k: v.strip('"') for k, v in re.findall(r'(\w+)=("[^"]*"|\S+)', line)}
    return f, [ln for ln in u.lines if ln.startswith("msg ")]


def on(msgs):
    return next((m for m in msgs if m.endswith(" sel")), "")


def to_station(t, call):
    """Messages, the station's row selected."""
    t.home()
    u = t.keys("OK 0 5 2")
    for _ in range(20):
        if f'msg "{call}' in on(chat(u)[1]):
            return u
        u = t.keys("DOWN")
    t.check(False, f"a row for {call}", chat(u))


@test("APRS-61.1", "APRS-61.2", "APRS-61.3", "APRS-61.10", where="sim", pages=("Msgs",), sim_args=OWN)
def messages_by_station(t):
    """Messages has a row a station, the pages one row; OK opens the conversation with its messages read, up goes to
    the older ones and stops there, BACK is the list on the same station."""
    u = to_station(t, "VE3KPW-9")
    f, rows = chat(u)
    t.eq(f["page"], "list", "the list")
    t.check(sum('"VE3KPW-9' in r for r in rows) == 1, "one row for a station", rows)
    t.check(sum('tag="Page"' in r for r in rows) == 1, "the pages in one row", rows)
    u = t.keys("OK")
    f, msgs = chat(u)
    t.eq((u.id, u.name, f["page"], f["with"], f["new"], f["sel"]), ("Msgs", "APRS chat", "talk", "VE3KPW-9", "0", "0"), "its conversation, read")
    t.check(any(m.startswith("msg out ") for m in msgs) and any(m.startswith("msg in ") for m in msgs), "both ways", msgs)
    n = int(f["n"])
    u = t.keys(" ".join(["UP"] * (n + 1)))
    t.eq(chat(u)[0]["sel"], str(n - 1), "the oldest, no further")
    u = t.keys("BACK")
    t.check('"VE3KPW-9' in on(chat(u)[1]) and '" new"' not in on(chat(u)[1]), "the list on it, nothing new", chat(u))


@test("APRS-61.4", "APRS-61.8", where="sim", pages=("Msgs", "Compose", "Options"), sim_args=OWN)
def delete_a_conversation(t):
    """OK in a conversation is a reply to its station (remote keys never send it: LINK-19). Delete chat (hold MENU on
    the station) asks, then takes every message with it, and the list has one station fewer."""
    to_station(t, "VE3JLH")
    t.keys("OK")
    u = t.keys("OK")
    t.eq((u.id, (u["compose"] or {}).get("to")), ("Compose", "VE3JLH"), "OK: a reply to it")
    u = to_station(t, "VE3JLH")
    stations = int(chat(u)[0]["stations"])
    u = t.keys("OPTIONS")
    t.eq(u.sel["name"], "Delete chat", "hold MENU: Delete chat first")
    u = t.keys("OK")
    t.eq(u.id, "Options", "it asks")
    u = t.keys("OK")
    f, rows = chat(u)
    t.eq((u.id, int(f["stations"])), ("Msgs", stations - 1), "one station fewer")
    t.check(not any("VE3JLH" in r for r in rows), "gone from the list", rows)
