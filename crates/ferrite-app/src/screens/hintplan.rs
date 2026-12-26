//! The hint bar (KEY-9) as Ferrite Large's 16 px text has room for it, settled by the build: [`crate::hints!`] hands its
//! packed set to [`planned`] in a const, so the image holds only what the bar shows, and neither this code nor its word
//! list. The RT-950 Pro's 12 px bar has room for every set as written (`hint_sets_fit`).
//!
//! When all the pairs don't fit: BACK's word goes (its name says it), then the others take their shorter words, from the
//! last back; still too long, one pair goes whole ([`spare`]): the first whose going is enough. No other key is ever
//! without its word, and no pair is left out that isn't one to spare: a set that would need it fails the build.

use super::shared::{HINT_COMMON, HINT_END, HINT_SEP};
use ferrite_ui::fonts::{BODY_ADV, LARGE};
use ferrite_ui::panel::W;
use ferrite_ui::widgets::{shown_key, HINT_GAP, HINT_MAX};

/// A hint's shorter word, for a bar its own is too long for.
const SHORT: &[(&str, &str)] = &[
    ("again: 4-digit MHz", "4 digits"),
    ("Calibration", "Cal"),
    ("Change", "Set"),
    ("Clear all", "Clear"),
    ("Delete", "Del"),
    ("Direction", "Dir"),
    ("Do it", "Do"),
    ("Full menu", "Menu"),
    ("Go on", "Next"),
    ("Insert", "Add"),
    ("Listen", "Hear"),
    ("Marker", "Mark"),
    ("Message", "Msg"),
    ("On/off", "On"),
    ("Picture", "Pic"),
    ("Prev/next", "Page"),
    ("Region default", "Region"),
    ("Release: done", "Done"),
    ("Satellite", "Sat"),
    ("Skip always", "Always"),
    ("Turn off", "Off"),
    ("Type it", "Type"),
    ("Use heard", "Use"),
];

type Pair = (&'static str, &'static str);

pub(crate) const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() && a[i] == b[i] {
        i += 1;
    }
    i == a.len() && i == b.len()
}

/// Which pair a bar too narrow for all does without first (0 first): the arrows move, the digits type or pick, and Hold
/// MENU is every screen's more; 4 is a pair the bar never leaves out.
const fn spare(k: &str) -> u8 {
    match k.as_bytes() {
        [0x18..=0x1b, ..] => 0,
        [b'0', b'-', ..] => 1,
        _ if same(k, "Any key") => 2,
        _ if same(k, "Hold MENU") => 3,
        _ => 4,
    }
}

const fn chars(s: &str) -> i32 {
    let (b, mut i, mut n) = (s.as_bytes(), 0, 0);
    while i < b.len() {
        n += (b[i] & 0xC0 != 0x80) as i32;
        i += 1;
    }
    n
}

/// A pair's width as `widgets::key_label` draws it (the text is monospaced).
const fn wide(p: Pair) -> i32 {
    let l = chars(p.1);
    BODY_ADV * (chars(shown_key(p.0)) + l) + if l > 0 { 4 } else { 0 }
}

struct Plan {
    items: [Pair; HINT_MAX],
    n: usize,
}

impl Plan {
    const fn over(&self) -> bool {
        self.over_without(self.n)
    }

    /// Too wide with pair `gone` left out.
    const fn over_without(&self, gone: usize) -> bool {
        let (mut i, mut w) = (0, -HINT_GAP);
        while i < self.n {
            if i != gone {
                w += wide(self.items[i]) + HINT_GAP;
            }
            i += 1;
        }
        w > W - 16
    }

    const fn fit(mut self) -> Plan {
        let mut step = 0;
        while step < 2 {
            let mut i = self.n;
            while i > 0 && self.over() {
                i -= 1;
                let (k, l) = self.items[i];
                if step == 1 {
                    self.items[i].1 = short(l);
                } else if same(k, "BACK") && !same(l, "Delete") {
                    self.items[i].1 = "";
                }
            }
            step += 1;
        }
        if self.over() {
            let (mut gone, mut least, mut i) = (0, 4, 0);
            while i < self.n {
                let s = spare(self.items[i].0);
                if s < least && !self.over_without(i) {
                    (gone, least) = (i, s);
                }
                i += 1;
            }
            if least == 4 {
                return self; // (`plan` fails the build)
            }
            while gone + 1 < self.n {
                self.items[gone] = self.items[gone + 1];
                gone += 1;
            }
            self.n -= 1;
        }
        self
    }
}

/// Whether a set put together at run time (home's) is wider than Ferrite Large's bar.
pub(crate) fn too_wide(items: &[Pair]) -> bool {
    LARGE && items.iter().map(|&p| wide(p) + HINT_GAP).sum::<i32>() - HINT_GAP > W - 16
}

const fn short(l: &'static str) -> &'static str {
    let mut i = 0;
    while i < SHORT.len() {
        if same(l, SHORT[i].0) {
            return SHORT[i].1;
        }
        i += 1;
    }
    l
}

/// `s` from `i` to the next separator, and where the next part starts.
const fn part(s: &'static str, i: usize) -> (&'static str, usize) {
    let mut e = i;
    while s.as_bytes()[e] != HINT_SEP {
        e += 1;
    }
    (s.split_at(e).0.split_at(i).1, e + 1)
}

/// The pairs a set shows, for the tests.
#[cfg(test)]
pub(crate) fn shown(items: &[Pair]) -> std::vec::Vec<Pair> {
    let mut p = Plan { items: [("", ""); HINT_MAX], n: items.len() };
    p.items[..items.len()].copy_from_slice(items);
    let p = if LARGE { p.fit() } else { p };
    p.items[..p.n].to_vec()
}

const fn plan(s: &'static str) -> Plan {
    let mut p = Plan { items: [("", ""); HINT_MAX], n: 0 };
    let mut i = 0;
    while s.as_bytes()[i] != HINT_END {
        let c = s.as_bytes()[i] as usize;
        assert!(p.n < HINT_MAX, "at most three hints (KEY-9)");
        if c >= 1 && c <= HINT_COMMON.len() {
            p.items[p.n] = HINT_COMMON[c - 1];
            i += 1;
        } else {
            let (k, at) = part(s, i);
            let (l, at) = part(s, at);
            p.items[p.n] = (k, l);
            i = at;
        }
        p.n += 1;
    }
    if LARGE {
        p = p.fit();
        assert!(!p.over(), "the hint bar is too long for Ferrite Large, with no pair to spare: a shorter word in SHORT");
    }
    p
}

/// The common pair's byte ([`HINT_COMMON`]), or 0.
const fn common(p: Pair) -> u8 {
    let mut i = 0;
    while i < HINT_COMMON.len() {
        if same(p.0, HINT_COMMON[i].0) && same(p.1, HINT_COMMON[i].1) {
            return i as u8 + 1;
        }
        i += 1;
    }
    0
}

/// How long [`planned`]'s set is.
pub const fn planned_len(s: &'static str) -> usize {
    let p = plan(s);
    let (mut i, mut n) = (0, 1);
    while i < p.n {
        n += if common(p.items[i]) != 0 { 1 } else { p.items[i].0.len() + p.items[i].1.len() + 2 };
        i += 1;
    }
    n
}

/// A packed hint set as this radio's bar shows it, packed again.
pub const fn planned<const N: usize>(s: &'static str) -> [u8; N] {
    let p = plan(s);
    let mut out = [HINT_END; N];
    let (mut i, mut n) = (0, 0);
    while i < p.n {
        let c = common(p.items[i]);
        if c != 0 {
            out[n] = c;
            n += 1;
        } else {
            let mut j = 0;
            while j < 2 {
                let b = if j == 0 { p.items[i].0 } else { p.items[i].1 }.as_bytes();
                let mut k = 0;
                while k < b.len() {
                    out[n] = b[k];
                    n += 1;
                    k += 1;
                }
                out[n] = HINT_SEP;
                n += 1;
                j += 1;
            }
        }
        i += 1;
    }
    out
}
