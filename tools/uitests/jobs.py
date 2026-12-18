"""The keys by job: the tests press jobs (OK, BACK, HOME, OPTIONS, SLOT, ...), and this table says what each radio
presses for it over the link (LINK-19's key names, `ferrite_link.KEY_CODES`), so one test runs on every radio.

    t.keys("OK 0 9 8")          # OK, then 0 9 8: MENU 0 9 8 on the RT-950, the knob's Push (or mic MENU) on the RM-08
    t.keys("HOME")              # hold BACK on the RT-950, hold the mic's EXIT on the RM-08
    t.press("SLOT", long=True)  # a job held: "SLOT:long" in a sequence; :down and :up as the link has them
    t.hk("OK")                  # the job's key in the hint bar as the readback names it

A job a radio doesn't have (the RM-08 has no LEFT key) or can't hold (its BAND key is RIGHT, short only) raises
NoKey: the test must say it needs that (`needs=("left_key",)`, FEATURES below) and is skipped on that radio.

The link's key codes are the RT-950's (stock's 0-21); the RM-08's mic sends the same keys (`ferrite_core::keys`:
the mic's MENU, EXIT, A/B, V/M, P1, P2, Up, Down and pad are the RT-950's MENU, BACK, SLOT, VM, SIDE1, SIDE2, UP,
DOWN and digits), while its front panel's own keys (MENU, EXIT, the knob's Push, BAND, "—") and the mic's APRS have
no link code: `ferrite_app::keys::rm08_logical` turns each press of them into the press of the key with its job,
and that key is what the table sends (BAND short is RIGHT short, the knob's Push is MENU, held too).

Hint keys: the readback (`hints "KEY" "label"`, uistate.rs) names a hint's key as the screen prints it
(`ferrite_ui::widgets::shown_key`): the RT-950's names on the RT-950, the RM-08's own for some (OK as Push, BACK as
EXIT, ...). `t.hk(job)` is that name on the radio under test: `PRINTED`'s, else `HINT`'s.
"""

RADIOS = {"rt950": "RT-950 Pro", "rm08": "RM-08", "rt950xl": "RT-950 Pro, Ferrite XL"}
# What the radio says it is: the simulator's `radio SLUG` line (the model) and HELLO's flavour (LINK-35.3). Ferrite
# XL is the RT-950 Pro's model with the flavour "xl": the same keys, words and parts, in 16 px text.
MODEL_SLUG = {"rt950": "rt950", "rm08": "rm08", "rt950xl": "rt950"}
FLAVOUR = {"rt950": "", "rm08": "", "rt950xl": "xl"}

DIGITS = tuple("0123456789")

# job -> (the link's key words, whether it can be held (:long, :down, :up), what is pressed on the radio)
RT950 = {
    "OK": ("MENU", True, "MENU/OK"),
    "BACK": ("BACK", True, "BACK"),
    "HOME": ("BACK:long", False, "hold BACK"),
    "OPTIONS": ("MENU:long", False, "hold MENU"),
    "SLOT": ("SLOT", True, "A/B/C"),
    "VM": ("VM", True, "V/M"),
    "SIDE1": ("SIDE1", True, "SIDE1 (PF1)"),
    "SIDE2": ("SIDE2", True, "SIDE2 (PF2)"),
    "UP": ("UP", True, "UP"),
    "DOWN": ("DOWN", True, "DOWN"),
    "LEFT": ("LEFT", True, "LEFT"),
    "RIGHT": ("RIGHT", True, "RIGHT"),
    "STAR": ("STAR", True, "*"),
    "HASH": ("HASH", True, "#"),
    **{d: (d, True, d) for d in DIGITS},
}

RM08 = {
    "OK": ("MENU", True, "the knob's Push, the mic's MENU (or the front MENU, short)"),
    "BACK": ("BACK", True, "the mic's EXIT (or the front EXIT, short)"),
    "HOME": ("BACK:long", False, "hold the mic's EXIT"),
    "OPTIONS": ("MENU:long", False, "hold the knob's Push (or the mic's MENU)"),
    "SLOT": ("SLOT", True, "the mic's A/B (or hold the front EXIT)"),
    "VM": ("VM", True, "the mic's V/M (or hold the front MENU)"),
    "SIDE1": ("SIDE1", True, "the mic's P1 (or the front —, short)"),
    "SIDE2": ("SIDE2", True, "the mic's P2"),
    "UP": ("UP", True, "the mic's Up"),
    "DOWN": ("DOWN", True, "the mic's Down"),
    "LEFT": (None, False, "none"),
    "RIGHT": ("RIGHT", False, "BAND (short; held it is radio mode)"),
    "STAR": ("STAR", True, "the mic's *"),
    "HASH": ("HASH", True, "the mic's #"),
    **{d: (d, True, f"the mic's {d}") for d in DIGITS},
}

TABLES = {"rt950": RT950, "rm08": RM08, "rt950xl": RT950}

# A job's key in the hint bar as the RT-950 prints it, and where a radio prints it otherwise (the readback names
# what the screen prints).
HINT = {"OK": "OK", "BACK": "BACK", "SLOT": "ABC", "SIDE1": "SIDE1", "SIDE2": "SIDE2", "LEFT_RIGHT": "<>", "PICK": "<^v>",
        "OPTIONS": "Hold MENU", "HOME": "Hold BACK"}
PRINTED = {"rt950": {}, "rt950xl": {}, "rm08": {"OK": "Push", "BACK": "EXIT", "SLOT": "A/B", "SIDE1": "P1", "SIDE2": "P2",
                                 "LEFT_RIGHT": "BAND", "OPTIONS": "Hold Push", "HOME": "Hold mic EXIT",
                                 "PICK": "^v"}}  # no ◀ on the RM-08: ▲▼ pick

# Words the radio shows that name its own keys (the RM-08's are its own: help.rs, lpm.rs): a test expects them
# through `t.word(key)`, so one test reads either radio's screen.
WORDS = {
    "rt950": {"keys_page": "Side+PTT", "lpm_off": "SIDE1+2", "update_route": ("PF1 + PF2", "switching on")},
    "rt950xl": {"keys_page": "Side+PTT", "lpm_off": "SIDE1+2", "update_route": ("PF1 + PF2", "switching on")},
    # the RM-08's About leaves how to update to the manual (three lines of 16 px text): no words to find
    "rm08": {"keys_page": "Mic keys", "lpm_off": "P1+P2", "update_route": ()},
}

# What a test may need that only some radios have (needs=("left_key",)): the radios that have it, and what it is.
FEATURES = {
    "left_key": (("rt950", "rt950xl"), "a LEFT key (the RM-08's only sideways key is BAND, RIGHT)"),
    "arrow_holds": (("rt950", "rt950xl"), "LEFT/RIGHT held (the RM-08's BAND held is radio mode)"),
    "battery": (("rt950", "rt950xl"), "a battery (the RM-08 is a mobile on a 13.8 V supply: volts, no %)"),
    "battery_save": (("rt950", "rt950xl"), "Battery Save, the receivers' sleep (none on the RM-08: 0 7 7 1 greyed, no quick row 9)"),
    "leds_help": (("rt950", "rt950xl"), "the LEDs help page, HELP-6 (the RT-950's battery colours; the RM-08 has none)"),
    "low_power": (("rt950", "rt950xl"), "Low Power Mode (the RM-08 has none since Dec 15, 2026: 0 7 7 2 and 0 7 7 3 greyed)"),
}


class NoKey(Exception):
    """A job this radio doesn't have, or not held: the test is missing a needs= for it."""


def link_word(word, radio):
    """One job word ("OK", "SLOT:long", "SIDE1:down") as the link's key word on this radio."""
    job, _, how = word.partition(":")
    table = TABLES[radio]
    if job not in table:
        raise ValueError(f"{word}: not a job ({', '.join(table)})")
    link, holds, _ = table[job]
    if link is None:
        raise NoKey(f"{job}: the {RADIOS[radio]} has no such key (the test needs a needs= for it: FEATURES)")
    if how:
        if ":" in link:
            raise ValueError(f"{word}: {job} is already a hold")
        if how != "short" and not holds:
            raise NoKey(f"{word}: the {RADIOS[radio]}'s {table[job][2]} can't be held (needs= for it: FEATURES)")
        return f"{link}:{how}"
    return link


def link_seq(seq, radio, long=False):
    """A sequence of job words as the link's key words."""
    return " ".join(link_word(w + (":long" if long and ":" not in w else ""), radio) for w in seq.split())


def hint_key(job, radio):
    """A job's key in the hint bar as the readback names it: as this radio prints it (see the module's doc)."""
    return PRINTED[radio].get(job, HINT[job])


def has(feature, radio):
    return radio in FEATURES[feature][0]
