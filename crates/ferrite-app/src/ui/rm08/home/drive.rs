//! Home's drive view on the RM-08 (0 7 3 5, [`crate::drive`]; the drive mock-ups in ~/Code/rm08/mock): big and few
//! things, for a glance from the driver's seat. The active slot is one big card: its channel's name very large
//! with the frequency under it (or the frequency large), the slot's line (channel and zone, or VFO and band) and at
//! the right its state (the S reading and RX, TX) or, while idle, its power and tone; the whole card green while it
//! receives and red while it transmits. The other of the two rows' slots is one row under it (its name or
//! frequency, its line and state, green while it receives), and the third the strip along the bottom, as home's
//! landscape layout draws it ([`crate::screens::land`]). Only a drawing of home: the keys are home's.
//!
//! Each part is drawn whole, in bands, when anything on it changed; the card's state at the right alone when only
//! it did (the S reading). Nothing smaller than TITLE. [`crate::screens::home`]'s render hands over here only on a
//! landscape screen, a constant, so the RT-950's build never has this code.

use crate::screens::shared::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::card_tone;
use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::SLOTS;
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// The card from under the status bar's 2 px gap, the row under it, both above home's strip (24 px along the hint
/// bar), 2 px apart.
const CARD_Y: i32 = w::SBAR_H + 2;
const ROW_H: i32 = 52;
pub(crate) const ROW_Y: i32 = w::HINT_Y - 24 - 2 - ROW_H;
pub(crate) const CARD_H: i32 = ROW_Y - 2 - CARD_Y;
/// The card's state (or power and tone) at the header's right, a fixed box so a new reading draws it alone.
const RIGHT_W: i32 = 130;
/// The card's header line and a row's second line in the title role: box (top, bottom) and baseline.
const DH: (i32, i32, i32) = if LARGE { (3, 29, 24) } else { (4, 25, 20) };
const DL: (i32, i32, i32) = if LARGE { (30, 51, 48) } else { (31, 50, 46) };

/// The slot in the row while `a` is active: the one neither active nor along the bottom.
#[inline(always)]
pub(crate) fn row_slot(a: u8) -> u8 {
    let st = super::land::strip_slot(a);
    (0..SLOTS as u8).find(|&s| s != a && s != st).unwrap_or(0)
}

/// A box over home went: the card and the row (and the strip) are drawn again whole; they fill the content area
/// under the status bar's 2 px gap, so nothing else was under it.
#[inline(always)]
pub(crate) fn uncover(app: &mut App) -> bool {
    for p in 0..SLOTS {
        app.drawn.hash[R_FRAME + p] = 0;
        app.drawn.hash[R_INFO + p] = 0;
        app.drawn.meter[p] = None;
    }
    true
}

/// What a part shows: the fill (the state's colour, or the surface), the ink on it, the name, the frequency, the
/// slot's line, the state's text at the right and its colour.
struct Part {
    fill: u16,
    filled: bool,
    name: Buf<16>,
    f: Freq10,
    line: Buf<32>,
    right: Buf<24>,
    rc: u16,
    /// HOME-19: the channel's distance and direction, right of the frequency under its name (the card's only).
    place: Buf<12>,
}

impl Part {
    /// The ink for text: on a state's fill the dark ink (as a filled tag's), else `c`.
    #[inline(always)]
    fn ink(&self, c: u16) -> u16 {
        if self.filled { BLUE_FG } else { c }
    }
}

/// Slot `s`'s part: `card` for the big card (idle: its power and tone at the right; receiving: the S reading).
#[inline(always)]
fn part(app: &mut App, cx: &Cx<impl ChannelStore>, s: u8, card: bool) -> Part {
    let live = cx.live;
    let lv = live.slots[s as usize];
    let (state, sc) = app.state(s, live);
    let kind = crate::screens::home::card_kind(app, s);
    let (fill, filled) = match state {
        "TX" => (RED, true),
        "RX" | "RX muted" if kind != 3 => (GREEN, true),
        _ => (SURFACE, false),
    };
    let mut line = Buf::<32>::new();
    app.head_text(s, live, cx.store, &mut line);
    let mut name = app.card_name(s, live, cx.store);
    if kind == 1 && name.is_empty() {
        // the APRS slot: what holds C ("APRS Mode"), as its line begins
        let hb = line.as_bytes();
        let n = hb.windows(3).position(|x| x == " \u{b7}".as_bytes()).unwrap_or(hb.len());
        name.set(&hb[..n]);
    }
    let f = app.label(s, app.shown_freq(s, live));
    let mut right = Buf::<24>::new();
    let mut rc = sc;
    match state {
        "RX" | "RX muted" => {
            if lv.squelch_open && kind == 0 && card {
                right.push(w::s_text(lv.rssi).as_bytes());
                right.push(b"  ");
            }
            right.push(if state == "RX muted" { b"Muted RX".as_slice() } else { b"RX" });
        }
        "TX" => {
            right.push(b"TX");
            if card {
                right.push(b"  ");
                right.push(crate::screens::transmit::power_name(app, s).as_bytes());
            }
        }
        "idle" if card && kind == 0 => {
            right.push(crate::screens::transmit::power_name(app, s).as_bytes());
            let mut tone = Buf::<16>::new();
            card_tone(app.slots[s as usize].cfg(), &mut tone);
            if !tone.is_empty() {
                right.push(b"  ");
                right.push(tone.as_bytes());
            }
            rc = SUB;
        }
        "idle" => {}
        _ => right.set(state.as_bytes()),
    }
    let place = if card && !name.is_empty() { crate::screens::home::place(app, s, live, cx.store) } else { Buf::new() };
    Part { fill, filled, name, f, line, right, rc, place }
}

#[inline(always)]
pub(super) fn render(app: &mut App, lcd: &mut canvas::Band, cx: &Cx<impl ChannelStore>) {
    let a = app.active.min(SLOTS as u8 - 1);
    // the card first, where the eye goes (DISP-29), then the row, then the strip (home's own)
    let c = part(app, cx, a, true);
    let p = a as usize;
    let key = Mix::new().h(&(1u8, a, c.fill, c.name)).h(&(c.f, c.line, c.place)).get() | 1;
    let rkey = Mix::new().h(&(c.right, c.rc, c.fill)).get() | 1;
    let y = CARD_Y;
    if app.dirty(R_FRAME + p, key) {
        canvas::banded(lcd, 0, y, W, CARD_H + 2, BG, |b| {
            b.fill(0, y, W, CARD_H + 2, BG);
            b.fill_r(4, y, W - 8, CARD_H, 3, c.fill);
            if !c.filled {
                w::card_border(b, 4, y, W - 8, CARD_H, BLUE, true, BG);
            }
            card(b, y, a, &c);
            right(b, y, &c);
        });
        app.drawn.card[p] = 0;
        app.drawn.hash[R_INFO + p] = rkey;
    } else if app.dirty(R_INFO + p, rkey) {
        right(lcd, y, &c);
    }
    let s = row_slot(a);
    let q = s as usize;
    // HOME-13: while the knob turns only the active slot's card follows; the row waits in place
    if !app.held(R_FRAME + q) {
        let r = part(app, cx, s, false);
        let key = Mix::new().h(&(2u8, s, r.fill, r.name)).h(&(r.f, r.line)).h(&(r.right, r.rc)).get() | 1;
        if app.dirty(R_FRAME + q, key) {
            let y = ROW_Y;
            canvas::banded(lcd, 0, y, W, ROW_H + 2, BG, |b| {
                b.fill(0, y, W, ROW_H + 2, BG);
                b.fill_r(4, y, W - 8, ROW_H, 3, r.fill);
                if !r.filled {
                    w::card_border(b, 4, y, W - 8, ROW_H, LINE, false, BG);
                }
                row(b, y, s, &r);
            });
            app.drawn.card[q] = 0;
        }
    }
    // C (or B while C is active) along the bottom, as home's landscape layout draws it
    super::land::strip_row(app, lcd, cx);
}

/// The big card: the letter and the slot's line, the name very large with the frequency under it (and the channel's
/// distance and direction at the right, HOME-19), or the frequency large.
#[inline(always)]
fn card(b: &mut canvas::Band, y: i32, s: u8, c: &Part) {
    w::badge(b, 12, y + 7, s, true, c.fill);
    let lw = W - 12 - RIGHT_W - 8 - 32;
    w::field(b, 32, lw, y + DH.0, y + DH.1, y + DH.2, w::fit_name(c.line.as_bytes(), &TITLE, lw), &w::st(&TITLE, c.ink(SUB), c.fill, Align::Left));
    const MW: i32 = W - 28;
    if c.name.is_empty() {
        w::freq(b, 14, 14 + MW, y + 92, c.f, &DIG_46, &DIG_28, c.ink(FREQ), c.ink(SUB), c.fill);
    } else {
        let nb = c.name.as_bytes();
        let font = if text4_width(nb, &NAME_26) <= MW { &NAME_26 } else { &NAME_22 };
        w::field(b, 14, MW, y + 30, y + 66, y + 57, w::fit(nb, font, MW), &w::st(font, c.ink(TEXT), c.fill, Align::Left));
        let pw = if c.place.is_empty() { 0 } else { text4_width(c.place.as_bytes(), &TITLE) + 10 };
        w::freq(b, 14, 14 + MW - pw, y + 100, c.f, &DIG_28, &DIG_17, c.ink(SUB), c.ink(SUB), c.fill);
        if pw > 0 {
            w::field(b, 14 + MW - pw, pw, y + 78, y + 104, y + 100, c.place.as_bytes(), &w::st(&TITLE, c.ink(SUB), c.fill, Align::Right));
        }
    }
}

/// The card's state at the header's right (the S reading and RX, TX and the power), or while idle its power and
/// tone, in a fixed box.
#[inline(always)]
fn right(b: &mut canvas::Band, y: i32, c: &Part) {
    let st = w::st(&TITLE, c.ink(c.rc), c.fill, Align::Right);
    w::field(b, W - 12 - RIGHT_W, RIGHT_W, y + DH.0, y + DH.1, y + DH.2, w::fit(c.right.as_bytes(), &TITLE, RIGHT_W), &st);
}

/// The other slot's row: the letter, its name (with the frequency at the right) or its frequency, and under them
/// its line and state.
#[inline(always)]
fn row(b: &mut canvas::Band, y: i32, s: u8, r: &Part) {
    w::badge(b, 12, y + 8, s, false, r.fill);
    let fb = w::freq3(r.f);
    let (x, wd) = (34, W - 12 - 34);
    if r.name.is_empty() {
        w::field(b, x, wd, y + 3, y + 31, y + 29, fb.as_bytes(), &w::st(&DIG_26, r.ink(TEXT), r.fill, Align::Left));
    } else {
        let fw = text4_width(fb.as_bytes(), &DIG_17);
        let nw = wd - fw - 10;
        w::field(b, x, nw, y + 3, y + 31, y + 25, w::fit(r.name.as_bytes(), &NAME_22, nw), &w::st(&NAME_22, r.ink(TEXT), r.fill, Align::Left));
        w::field(b, x + nw, wd - nw, y + 3, y + 31, y + 25, fb.as_bytes(), &w::st(&DIG_17, r.ink(SUB), r.fill, Align::Right));
    }
    let sw = if r.right.is_empty() { 0 } else { text4_width(r.right.as_bytes(), &TITLE).min(120) };
    let lw = wd - sw - if sw > 0 { 10 } else { 0 };
    w::field(b, x, lw, y + DL.0, y + DL.1, y + DL.2, w::fit(r.line.as_bytes(), &TITLE, lw), &w::st(&TITLE, r.ink(SUB), r.fill, Align::Left));
    if sw > 0 {
        w::field(b, x + lw, wd - lw, y + DL.0, y + DL.1, y + DL.2, w::fit(r.right.as_bytes(), &TITLE, sw), &w::st(&TITLE, r.ink(r.rc), r.fill, Align::Right));
    }
}
