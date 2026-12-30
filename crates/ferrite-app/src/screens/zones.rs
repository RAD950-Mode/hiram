//! Zones (MENU 0 2 3; manual chapters 10 and 14, CHAN-6, CHAN-11, CHAN-12, CHAN-27 to CHAN-30; C11) and one zone's
//! settings (A12): name, in "scan all", shown in ◀▶ on home, sort by distance, resume, dwell, priority 1 and 2. The
//! knob or ◀▶ change a setting at once (MENU-16, MENU-19); # resets it (MENU-18). On the list OK puts the active
//! slot on the zone and goes home (decision 178), SLOT opens the zone's editor, # makes a new zone, \* deletes one
//! after asking (CHAN-12: its channels go to no zone and stay in All).
//!
//! The page (CHAN-27, decision 155): a compact list, one line per zone (its name, chips for the active slot's zone,
//! "in scan all" and hidden, its channel count), and under it a preview of the selected zone: its name and state,
//! its first four channels (name, distance, frequency) and a footer. Location shows only where it exists (CHAN-29):
//! with a GPS fix (or the fixed position) and a channel with a position, a pinned Nearby row heads the list with
//! the nearest one's direction and distance, and a previewed channel with a position shows how far it is. Nothing
//! switches by itself: the page only informs.
//!
//! Cost: a move redraws the two rows that changed and the preview; the preview is one pass over the zone's
//! channels (the first four drawn, the rest for the bands they span). The Nearby row's nearest channel is found
//! again only when the fix moved about 100 m or the channels changed ([`NearCache`], 12 bytes in the App).

use super::lists::*;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::{Channel, ChannelStore, FLAG_HIDDEN, NO_ZONE, ZoneId};
use crate::data::{Op, Pos, ZoneCfg};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::local::LOCAL;
use crate::slot::chan_label;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_ui::assets::ICON_GPS;
use ferrite_ui::fonts::{BODY, BODY_ADV, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;
pub(crate) use crate::screens::geometry::zones::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Zones {
    pub cur: Cursor,
    /// 0 the list on a zone, 1 the list on the Nearby row (CHAN-29; deleting asks with the shared confirm), 2 + row:
    /// the zone editor (A12). One byte keeps the state six bytes.
    pub mode: u8,
}

crate::screens::shared::mix_fields!(Zones { cur, mode });

impl Zones {
    pub fn new() -> Self {
        Zones { cur: Cursor::default(), mode: 0 }
    }

    /// The editor's row, when the editor is up.
    pub fn edit(self) -> Option<u8> {
        self.mode.checked_sub(2)
    }

    /// On the Nearby row (while it shows).
    pub fn on_nearby(self) -> bool {
        self.mode == 1
    }
}

// ---- the page's layout (240 x 320) ----

/// The list: one-line rows of 21 px from [`LIST_Y`], as many as fit above the preview: seven on the RT-950 (six
/// zones under the Nearby row).
#[allow(dead_code)] // (Ferrite XL's rows are ZH)
pub(crate) const ZROW_H: i32 = 21;
pub(crate) const PV_HEAD_H: i32 = 20;
/// The preview's header band (CHAN-27, decision 178): LINE, the theme's strongest neutral fill, between the list's
/// BG and the channels' SURFACE, so the three parts read apart in every theme.
pub(crate) const PV_BAND: u16 = LINE;
/// Preview columns: the frequency right-aligned at 232 in a column for "439.9875" (8 characters), the distance
/// left-aligned in a column for the widest place ("NW 23.4km", 9), the name in what is left, clipped.
pub(crate) const FREQ_W: i32 = 8 * BODY_ADV;
pub(crate) const DIST_W: i32 = 9 * BODY_ADV;
const GAP: i32 = 6;
/// Regions: the list rows are R_ROW..; the preview's header, four rows and footer follow them.
const R_PV: usize = R_ROW + ZROWS as usize;

/// The nearest channel with a position (CHAN-29): its number, distance (m) and bearing (degrees).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Near {
    pub num: u16,
    pub m: u32,
    pub deg: u16,
}

/// The Nearby row's last answer and its preview's channels, and what they were found for (key 0: not yet; `n` of them
/// in all). The preview found them again for each draw and each readback: with Live View open a full radio did little
/// else. 32 bytes.
#[derive(Clone, Copy, Debug)]
pub struct NearCache {
    key: u32,
    at: Pos,
    m: u32,
    deg: u16,
    n: u16,
    nums: [u16; PV_ROWS],
}

impl NearCache {
    pub const NONE: NearCache = NearCache { key: 0, at: Pos { lat: 0, lon: 0 }, m: 0, deg: 0, n: 0, nums: [0; PV_ROWS] };

    fn near(&self) -> Option<Near> {
        (self.n != 0).then_some(Near { num: self.nums[0], m: self.m, deg: self.deg })
    }
}

/// What a zone's preview shows ([`preview_zone`]), for `key` (0: not yet): its bands, how many are listed, and the
/// first of them. 16 bytes.
#[derive(Clone, Copy, Debug)]
pub struct PvCache {
    key: u32,
    bits: u16,
    n: u16,
    nums: [u16; PV_ROWS],
}

impl PvCache {
    pub const NONE: PvCache = PvCache { key: 0, bits: 0, n: 0, nums: [0; PV_ROWS] };
}

/// Moved from `at` by `step` (1e-7 degree) or more: 10,000 is about 100 m. From where it was last found, so a radio
/// standing still beside a line of a grid isn't found again at each fix.
fn moved(at: Pos, here: Pos, step: i32) -> bool {
    at.lat.abs_diff(here.lat) >= step as u32 || at.lon.abs_diff(here.lon) >= step as u32
}

/// The Nearby view's rows (CHAN-15): the numbers of the nearest [`NEAR_MAX`] listed channels with a position,
/// nearest first, and what they were found for ([`near_key`]). Found in one pass when the key changes, never per
/// draw: the view read its rows again on every redraw, a pass over the channels each, and a full radio (4000
/// channels with positions) spent seconds a frame (sim/tests/limits.rs). The browser's
/// band views and HF memories keep their few rows' indexes in it the same way (`browse::count`). 80 bytes.
#[derive(Clone, Copy, Debug)]
pub struct NearList {
    pub(crate) key: u32,
    pub(crate) at: Pos,
    pub n: u8,
    pub nums: [u16; NEAR_MAX],
}

/// The Nearby view's length: the nearest this many.
pub const NEAR_MAX: usize = 32;

impl NearList {
    pub const NONE: NearList = NearList { key: 0, at: Pos { lat: 0, lon: 0 }, n: 0, nums: [0; NEAR_MAX] };

    /// The list for the fix and records now, found again only when they changed.
    pub(crate) fn fresh(&mut self, store: &impl ChannelStore, hidden: bool) -> NearList {
        let Some(here) = here(store) else { return NearList::NONE };
        self.at(near_key(store, hidden), here, 10_000, store, hidden)
    }

    /// [`Self::fresh`] for the map (APRS-60.7), which stays up while driving: found again when the fix moved about
    /// 1 km, not 100 m (a pass over 4000 channels every few seconds); the rows' own positions are read as drawn.
    pub(crate) fn fresh_km(&mut self, store: &impl ChannelStore, hidden: bool) -> NearList {
        let Some(at) = here(store) else { return NearList::NONE };
        self.at(near_key(store, hidden) ^ 1, at, 100_000, store, hidden)
    }

    fn at(&mut self, key: u32, here: Pos, step: i32, store: &impl ChannelStore, hidden: bool) -> NearList {
        if self.key != key || moved(self.at, here, step) {
            *self = Self::find(store, here, hidden);
            (self.key, self.at) = (key, here);
        }
        *self
    }

    pub(crate) fn nums(&self) -> &[u16] {
        &self.nums[..self.n as usize]
    }

    #[inline(never)]
    fn find(store: &impl ChannelStore, here: Pos, hidden: bool) -> NearList {
        let mut buf = [None; NEAR_MAX];
        let total = nearest(store, here, hidden, &mut buf);
        let mut l = NearList { n: total.min(NEAR_MAX as u16) as u8, ..NearList::NONE };
        for (o, b) in l.nums.iter_mut().zip(buf.iter()) {
            *o = b.map_or(0, |b| b.num);
        }
        l
    }
}

/// What the Nearby answer depends on besides the place ([`moved`]): the records, show hidden.
fn near_key(store: &impl ChannelStore, hidden: bool) -> u32 {
    Mix::new().h(&store.chan_version()).h(&hidden).get()
}

/// The place the zones page measures from: the fix, or the fixed position standing in (GPS-3).
pub(crate) fn here(store: &impl ChannelStore) -> Option<Pos> {
    store.data().fix().map(|f| f.pos)
}

/// Whether a channel shows in the lists (CHAN-24: hidden ones only with "show hidden").
fn listed(c: &Channel, hidden: bool) -> bool {
    hidden || c.flags & FLAG_HIDDEN == 0
}

/// The `k` nearest listed channels with a position, by (distance, number), into `out`; how many have one. One
/// pass over the channels, a record read each (CHAN-15, CHAN-29).
pub(crate) fn nearest(store: &impl ChannelStore, here: Pos, hidden: bool, out: &mut [Option<Near>]) -> u16 {
    out.iter_mut().for_each(|o| *o = None);
    let mut n = 0u16;
    let mut reach = Reach::ALL; // the farthest of `out`, once full
    store.each_located(&mut |c, p| {
        if !listed(&c, hidden) {
            return;
        }
        let num = c.num;
        n += 1;
        if reach.past(here, p) {
            return;
        }
        let (m, deg) = dist_bearing(here, p);
        let new = Near { num, m, deg };
        // insert in order; a tie goes to the lower number, which came first
        if let Some(i) = out.iter().position(|o| o.is_none_or(|o| (m, num) < (o.m, o.num))) {
            for j in (i + 1..out.len()).rev() {
                out[j] = out[j - 1];
            }
            out[i] = Some(new);
            if let Some(Some(l)) = out.last() {
                reach = Reach::metres(l.m);
            }
        }
    });
    n
}

/// The Nearby row (CHAN-29): the nearest listed channel with a position, with a fix; None hides the row. Found
/// again only when [`near_key`] changed, whoever asks: the readback asks once a line, so Live View on this page
/// searched every channel for each of its lines (12 s on a full radio, a watchdog restart: found by the soak).
pub(crate) fn nearby(app: &App, store: &impl ChannelStore) -> Option<Near> {
    let here = here(store)?;
    let key = near_key(store, app.set.show_hidden);
    let was = app.near.get();
    if was.key != key || moved(was.at, here, 10_000) {
        let mut best = [None; PV_ROWS];
        let n = nearest(store, here, app.set.show_hidden, &mut best);
        let (m, deg) = best[0].map_or((0, 0), |b| (b.m, b.deg));
        app.near.set(NearCache { key, at: here, m, deg, n, nums: best.map(|b| b.map_or(0, |b| b.num)) });
    }
    app.near.get().near()
}

// ---- the list's rows ----

/// A zone row's chips (CHAN-30): the active slot's zone, "in scan all", hidden from ◀▶.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Chip {
    Slot(u8),
    Scan,
    Hidden,
}

crate::screens::shared::mix_variants!(Chip { Slot(n), Scan, Hidden });

impl Chip {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Chip::Slot(s) => ["A", "B", "C"][s as usize % 3],
            Chip::Scan => "SCAN",
            Chip::Hidden => "HID",
        }
    }
}

/// What a zone's row shows: name, chips, channel count, and whether it is empty (dimmed).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ZoneRow {
    pub name: crate::chan::Name,
    pub chips: [Option<Chip>; 3],
    pub count: u16,
}

crate::screens::shared::mix_fields!(ZoneRow { name, chips, count });

impl ZoneRow {
    pub(crate) fn of(app: &App, store: &impl ChannelStore, z: ZoneId) -> ZoneRow {
        let s = app.slot(app.active);
        if z == LOCAL {
            // CHAN-34: no settings of its own, so no SCAN or HID; dimmed while empty (no position, none in range)
            let chip = (s.on_channel() && s.zone == LOCAL).then_some(Chip::Slot(app.active));
            return ZoneRow { name: crate::chan::Name::from(b"Local".as_slice()), chips: [chip, None, None], count: app.local.len() };
        }
        // CHAN-37: the implicit zone has no settings of its own either
        let c = if z == NO_ZONE { DEFAULT } else { store.data().zone_cfg(z) };
        ZoneRow {
            name: store.zone_label(z, NO_ZONE_NAME, b""),
            // only the active slot's: B and C on a zone say nothing here (decision 155)
            chips: [(s.on_channel() && s.zone == z).then_some(Chip::Slot(app.active)), c.scan_all.then_some(Chip::Scan), (!c.shown).then_some(Chip::Hidden)],
            count: store.zone_len(z),
        }
    }

    /// "A SCAN HID": the chips as words (the readback).
    pub(crate) fn chip_words(&self, b: &mut Buf<16>) {
        for c in self.chips.iter().flatten() {
            if !b.is_empty() {
                b.push(b" ");
            }
            b.push(c.text().as_bytes());
        }
    }
}

/// A chip's width at BODY_B: text plus 4 px each side; the slot's has its dot too.
fn chip_w(c: Chip) -> i32 {
    text4_width(c.text().as_bytes(), &BODY_B) + 8 + if matches!(c, Chip::Slot(_)) { 9 } else { 0 }
}

/// A chip at x on the row at y (15 px tall, the 9 px capitals centred: DISP-19). The active slot's is filled in its
/// colour with a dot ("● A"); SCAN is amber, HID dim, outlined. On a selected row they take the row's dark text.
fn chip(lcd: &mut impl Panel, x: i32, y: i32, c: Chip, selected: bool, bg: u16) -> i32 {
    let wd = chip_w(c);
    // (17 px around the 16 px text's 12 px capitals, which touched a 15 px frame)
    let (cy, h) = (y + CHIP_BOX.0, CHIP_BOX.1);
    let base = cy + h - 3;
    match c {
        Chip::Slot(s) => {
            let (fill, fg) = if selected { (BLUE_FG, w::slot_colour(s)) } else { (w::slot_colour(s), BLUE_FG) };
            lcd.fill_r(x, cy, wd, h, 2, fill);
            lcd.fill_r(x + 4, base - 7, 6, 6, 3, fg);
            lcd.text4_rows(x + 13, base, c.text().as_bytes(), &BODY_B, fg, fill, cy + 1, cy + h - 1);
        }
        _ => {
            let fg = if selected { BLUE_FG } else if c == Chip::Scan { AMBER } else { DIM };
            lcd.text4_rows(x + 4, base, c.text().as_bytes(), &BODY_B, fg, bg, cy + 1, cy + h - 1);
            lcd.frame_r(x, cy, wd, h, 2, fg);
        }
    }
    wd
}

/// One zone's line (CHAN-27): name, chips after it, the count at the right; an empty zone dimmed. In bands, with its
/// part of the scroll cue (DISP-25). The channel browser's zone list draws its zones with it too, `h` tall.
pub(crate) fn zone_row(lcd: &mut impl Panel, y: i32, h: i32, r: &ZoneRow, selected: bool, cue: w::Cue) {
    // the list's column (the whole width on the RT-950)
    const W: i32 = ZW;
    ferrite_ui::canvas::banded(lcd, 0, y, W, h, BG, move |b| {
        let bg = if selected { BLUE } else { BG };
        let grey = r.count == 0;
        let (fg, sub) = if selected { (BLUE_FG, BLUE_FG) } else if grey { (DIM, DIM) } else { (TEXT, SUB) };
        b.fill(0, y, W, h, bg);
        let base = y + h / 2 + 5;
        let mut cnt = Buf::<8>::new();
        let _ = uwrite!(cnt, "{}", r.count);
        let cw = text4_width(cnt.as_bytes(), &BODY);
        b.text4_rows(W - 8 - cw, base, cnt.as_bytes(), &BODY, sub, bg, y, y + h);
        // the chips keep their room; the name is clipped to what is left
        let chips: i32 = r.chips.iter().flatten().map(|&c| chip_w(c) + 4).sum();
        let room = W - 8 - cw - 8 - 8 - chips;
        let name = w::fit_name(r.name.as_bytes(), &BODY, room);
        let mut x = 8 + b.text4_rows(8, base, name, &BODY, fg, bg, y, y + h) + 6;
        for &c in r.chips.iter().flatten() {
            x += chip(b, x, base + 3 - CHIP_BOX.0 - CHIP_BOX.1, c, selected, bg) + 4; // on the name's baseline
        }
        cue.draw(b);
    });
}

/// The Nearby row (CHAN-29): the GPS mark in green, "Nearby", and only the nearest channel's place at the right.
/// Never beside the scroll cue, which starts at the zones under it: `_cue` may still be the one of before the fix came.
fn nearby_row(lcd: &mut impl Panel, y: i32, place: &[u8], selected: bool, _cue: w::Cue) {
    // the list's column and row height (the whole width, 21 px, on the RT-950)
    const W: i32 = ZW;
    const ZROW_H: i32 = ZH;
    ferrite_ui::canvas::banded(lcd, 0, y, W, ZROW_H, BG, move |b| {
        let bg = if selected { BLUE } else { BG };
        let (fg, sub, mark) = if selected { (BLUE_FG, BLUE_FG, BLUE_FG) } else { (TEXT, SUB, GREEN) };
        b.fill(0, y, W, ZROW_H, bg);
        let base = y + ZROW_H / 2 + 5;
        b.mask4(8, y + (ZROW_H - 13) / 2, &ICON_GPS, mark, None, bg);
        b.text4_rows(24, base, b"Nearby", &BODY, fg, bg, y, y + ZROW_H);
        let pw = text4_width(place, &BODY);
        b.text4_rows(W - 8 - pw, base, place, &BODY, sub, bg, y, y + ZROW_H);
    });
}

// ---- the preview ----

/// One previewed channel: name, place (empty without a position or a fix) and frequency (CHAN-27, CHAN-28).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct PvRow {
    pub name: crate::chan::Name,
    pub place: Buf<12>,
    pub freq: Buf<16>,
}

crate::screens::shared::mix_fields!(PvRow { name, place, freq });

/// The preview of a zone or of Nearby: header (name in capitals, state), up to four rows, the footer, and whether
/// the distance column shows (a row has a place).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct Preview {
    pub head: crate::chan::Name,
    /// (28: three bands of the longest names and "+N", CHAN-27)
    pub state: Buf<28>,
    pub rows: [Option<PvRow>; PV_ROWS],
    pub foot: Buf<40>,
}

impl Preview {
    pub(crate) fn dist_col(&self) -> bool {
        self.rows.iter().flatten().any(|r| !r.place.is_empty())
    }
}

/// The bands a zone spans, as the header names them (CHAN-27): in frequency order.
const BAND_LABELS: [(&str, Freq10, Freq10); 9] = [
    ("HF", 0, mhz(50)),
    ("6m", mhz(50), mhz(54)),
    ("air", mhz(108), mhz(137)),
    ("2m", mhz(144), mhz(148)),
    ("marine", mhz(156), mhz(163)),
    ("1.25m", mhz(220), mhz(225)),
    ("70cm", mhz(420), mhz(450)),
    ("VHF", mhz(54), mhz(300)),
    ("UHF", mhz(300), u32::MAX),
];

fn band_bit(f: Freq10) -> u16 {
    // the first label that holds it: a ham or service band before the plain VHF and UHF
    BAND_LABELS.iter().position(|&(_, lo, hi)| f >= lo && f < hi).map_or(0, |i| 1 << i)
}

/// "2m · 70cm": at most three, then "+N".
fn bands_text(bits: u16, b: &mut Buf<28>) {
    // frequency order: HF, 6m, VHF (54-300 outside the named bands sorts by its low edge), ...
    const ORDER: [usize; 9] = [0, 1, 7, 2, 3, 4, 5, 6, 8];
    let total = bits.count_ones();
    for (shown, &i) in ORDER.iter().filter(|&&i| bits & 1 << i != 0).enumerate() {
        if shown == 3 {
            let _ = uwrite!(b, " +{}", total - 3);
            break;
        }
        if shown > 0 {
            b.push(" \u{b7} ".as_bytes());
        }
        b.push(BAND_LABELS[i].0.as_bytes());
    }
}

fn caps(s: &[u8]) -> crate::chan::Name {
    let mut n = crate::chan::Name::new();
    for &c in s {
        n.push(&[c.to_ascii_uppercase()]);
    }
    n
}

/// A previewed row for channel `c`: its place from `here` when both it and the fix have a position.
fn pv_row(app: &App, store: &impl ChannelStore, c: &Channel, here: Option<Pos>, near: Option<Near>) -> PvRow {
    let mut r = PvRow { name: crate::chan::Name::from(c.name()), ..PvRow::default() };
    if r.name.is_empty() {
        let mut l = Buf::<32>::new();
        chan_label(c.num, &mut l);
        r.name.set(l.as_bytes());
    }
    mhz_text(c.rx, &mut r.freq);
    let place = match near {
        Some(n) => Some((n.m, n.deg)),
        None => here.zip(store.position(c.num)).map(|(h, p)| dist_bearing(h, p)),
    };
    if let Some((m, deg)) = place {
        place_text(m, deg, app.set.units, &mut r.place);
    }
    r
}

/// The preview of zone `z` (CHAN-27): one pass over its channels in number order (CHAN-10): the first four listed
/// ones drawn, every one counted for "+N more" and the bands. Header right: "scan on", else the bands; footer: "+N
/// more", then "★ NAME" for the first priority channel while in scan (the star, not the word "priority", so a full
/// name fits 240 px without scrolling: decision 157), or "scan off".
pub(crate) fn preview_zone(app: &App, store: &impl ChannelStore, z: ZoneId) -> Preview {
    if z == LOCAL {
        return preview_local(app, store);
    }
    let hidden = app.set.show_hidden;
    let here = here(store);
    let cfg = if z == NO_ZONE { DEFAULT } else { store.data().zone_cfg(z) }; // CHAN-37: no settings of its own
    let mut p = Preview { head: caps(store.zone_label(z, NO_ZONE_NAME, b"").as_bytes()), ..Preview::default() };
    // the zone's own channels in order (decision 333: a slot's list, or paged through flash)
    // "No zone" can be the whole radio: past a zone's most, the rest is only counted. 4000 flash reads for each draw and
    // each readback held the keys, then the watchdog restarted the radio.
    // Kept until the channels or the zone change: with Live View open the readback asks several times a second.
    let key = Mix::new().h(&z).h(&store.chan_version()).h(&hidden).get() | 1;
    let mut pv = app.pv.get();
    if pv.key != key {
        pv = PvCache { key, ..PvCache::NONE };
        let len = store.zone_len(z);
        let read = len.min(crate::chan::ZONE_CAP);
        for c in (0..read).filter_map(|i| store.zone_at(z, i)) {
            pv.bits |= band_bit(c.rx);
            if listed(&c, hidden) {
                if let Some(o) = pv.nums.get_mut(pv.n as usize) {
                    *o = c.num;
                }
                pv.n += 1;
            }
        }
        pv.n += len - read;
        app.pv.set(pv);
    }
    let bits = pv.bits;
    let mut filled = 0;
    for c in pv.nums.iter().take(pv.n as usize).filter_map(|&n| store.get(n)) {
        p.rows[filled] = Some(pv_row(app, store, &c, here, None));
        filled += 1;
    }
    if cfg.scan_all {
        p.state.set(b"scan on");
    } else if bits == 0 {
        p.state.set(b"empty");
    } else {
        bands_text(bits, &mut p.state);
    }
    let more = pv.n.saturating_sub(filled as u16);
    if more > 0 {
        let _ = uwrite!(p.foot, "+{} more", more);
    }
    let tail: Option<Buf<24>> = if z == NO_ZONE {
        None // CHAN-37: it can't join "scan all"; SIDE2 still scans it
    } else if cfg.scan_all {
        cfg.pri[0].and_then(|n| store.get(n)).map(|c| {
            let mut t = Buf::<24>::from("\u{2605} ".as_bytes());
            t.push(pv_row(app, store, &c, None, None).name.as_bytes());
            t
        })
    } else {
        Some(Buf::from(b"scan off".as_slice()))
    };
    if let Some(t) = tail {
        if !p.foot.is_empty() {
            p.foot.push(" \u{b7} ".as_bytes());
        }
        p.foot.push(t.as_bytes());
    }
    p
}

/// The preview of Local (CHAN-34): "within 50 km" and its four nearest with their places, "+N more" for the rest;
/// without a position "no position" and what it needs; none in range says so.
fn preview_local(app: &App, store: &impl ChannelStore) -> Preview {
    let l = app.local;
    let mut p = Preview { head: crate::chan::Name::from(b"LOCAL".as_slice()), ..Preview::default() };
    let km = crate::local::range_km(app);
    match l.state() {
        crate::local::State::Ready => _ = uwrite!(p.state, "within {} km", km),
        _ => {
            p.state.set(b"no position");
            p.foot.set(if ferrite_ui::fonts::UI == "rt950xl" { b"GPS fix or MENU 0 6 9" } else { b"Needs a GPS fix, or set 0 6 9".as_slice() });
            return p;
        }
    }
    let here = here(store);
    let mut filled = 0;
    for c in (0..l.len()).filter_map(|i| app.zat(store, LOCAL, i)).filter(|c| listed(c, app.set.show_hidden)) {
        if filled < PV_ROWS {
            p.rows[filled] = Some(pv_row(app, store, &c, here, None));
        }
        filled += 1;
    }
    if filled > PV_ROWS {
        let more = if ferrite_ui::fonts::UI == "rt950xl" { "" } else { " more" }; // (16 px: "nearest first" whole)
        let _ = uwrite!(p.foot, "+{}{} \u{b7} nearest first", filled - PV_ROWS, more);
    } else if filled == 0 {
        let _ = uwrite!(p.foot, "None with a position in {} km", km);
    } else {
        p.foot.set(b"nearest first");
    }
    p
}

/// The preview of Nearby (CHAN-29): the four nearest channels with a position, "+N more" for the rest.
pub(crate) fn preview_nearby(app: &App, store: &impl ChannelStore) -> Preview {
    let mut p = Preview { head: crate::chan::Name::from(b"NEARBY".as_slice()), state: Buf::from(b"nearest first".as_slice()), ..Preview::default() };
    if nearby(app, store).is_none() {
        return p;
    }
    let NearCache { at, n, nums, .. } = app.near.get();
    for (slot, &num) in p.rows.iter_mut().zip(&nums[..PV_ROWS.min(n as usize)]) {
        *slot = store.located(num).map(|(c, pos)| {
            let (m, deg) = dist_bearing(at, pos);
            pv_row(app, store, &c, None, Some(Near { num, m, deg }))
        });
    }
    let shown = p.rows.iter().flatten().count() as u16;
    if n > shown {
        let _ = uwrite!(p.foot, "+{} more", n - shown);
    }
    p
}

impl App {
    /// The preview panel (CHAN-27): each part redrawn when it changed.
    fn preview(&mut self, lcd: &mut impl Panel, p: &Preview) {
        layout::preview(self, lcd, p)
    }
}

/// "6 zones · 21 ch": the zones shown and every channel stored.
pub(crate) fn head_text(store: &impl ChannelStore) -> Buf<32> {
    let n = store.zones();
    let mut l = Buf::<32>::new();
    if n == 0 {
        let _ = uwrite!(l, "No zones \u{b7} {} ch", store.count()); // CHAN-37: the implicit zone isn't counted
    } else {
        let _ = uwrite!(l, "{} {} \u{b7} {} ch", n, if n == 1 { "zone" } else { "zones" }, store.count());
    }
    l
}

/// The zone list's page: with the Nearby row, one row fewer for zones.
pub(crate) fn zone_rows(near: bool) -> u16 {
    if near { ZROWS - 1 } else { ZROWS }
}

/// The editor's rows: label and help (layout as data; values from [`value`]).
const ROWS: [(&str, crate::text::Txt); 8] = [
    ("Name", txt!("Up to 16 characters", rm08 = "Up to 16 letters")),
    ("Scan all", txt!("In the set \"zones in scan all\" scans")),
    ("Shown on home", txt!("Home's left and right stop on it (CHAN-11)", rm08 = "Home's BAND key stops on it")),
    ("Sort by distance", txt!("Nearest channel first, with a GPS fix")),
    ("Resume", txt!("After a hit; the radio's rule unless set")),
    ("Dwell", txt!("Wait before resuming")),
    ("Priority 1", txt!("Checked during scans (SCAN-12)", rm08 = "Checked during scans")),
    ("Priority 2", txt!("Checked during scans (SCAN-12)", rm08 = "Checked during scans")),
];

/// The implicit zone's name (CHAN-37), as the browser calls channels in no zone.
pub(crate) const NO_ZONE_NAME: &[u8] = b"No zone";

/// The defaults, for the dot (MENU-12) and # (MENU-18).
const DEFAULT: ZoneCfg = ZoneCfg { scan_all: false, shown: true, by_distance: false, resume: 0, dwell: 255, pri: [None, None] };

/// How many list rows the zones take before Local: the stored zones, or with none the implicit "No zone" (CHAN-37).
fn zone_n(store: &impl ChannelStore) -> u16 {
    if crate::chan::implicit_zone(store) { 1 } else { store.zones() }
}

/// The list's rows that exist: the stored zones (or the implicit one, CHAN-37), and Local after them when it is on
/// (CHAN-34).
pub(crate) fn keep(store: &impl ChannelStore, local: bool) -> impl Fn(u16) -> bool {
    let n = zone_n(store);
    move |i| i < n || local && i == n
}

/// The list's length and whether Local is in it (after the stored zones, CHAN-34).
pub(crate) fn list_n(app: &App, store: &impl ChannelStore) -> (u16, bool) {
    let local = crate::local::on(app);
    (zone_n(store) + local as u16, local)
}

/// The zone on list row `i`: a stored zone's number (or with none the implicit one, CHAN-37), or Local after them
/// (CHAN-34).
pub(crate) fn zid(store: &impl ChannelStore, i: u16) -> ZoneId {
    match i {
        _ if i == zone_n(store) => LOCAL,
        0 if crate::chan::implicit_zone(store) => NO_ZONE,
        _ => i,
    }
}

fn value(store: &impl ChannelStore, z: ZoneId, c: &ZoneCfg, row: usize, b: &mut Buf<24>) {
    let on = |v: bool| if v { "On" } else { "Off" };
    b.clear();
    let _ = match row {
        0 => {
            b.set(store.zone_name(z).unwrap_or_else(|| crate::chan::Name::from(b"")).as_bytes());
            Ok(())
        }
        1 => uwrite!(b, "{}", on(c.scan_all)),
        2 => uwrite!(b, "{}", on(c.shown)),
        3 => uwrite!(b, "{}", on(c.by_distance)),
        4 => match c.resume {
            0 => uwrite!(b, "Radio's"),
            11 => uwrite!(b, "Carrier drop"),
            12 => uwrite!(b, "Stop on hit"),
            s => uwrite!(b, "After {} s", s),
        },
        5 => match c.dwell {
            255 => uwrite!(b, "Radio's"),
            s => uwrite!(b, "{} s", s),
        },
        _ => match c.pri[row - 6].and_then(|n| store.get(n)).filter(|ch| ch.zone == z) {
            // the channel's name (the number and name together didn't fit beside "Priority 1" at 14 px); the
            // number when it has none
            Some(ch) if !ch.name().is_empty() => {
                b.push(ch.name());
                Ok(())
            }
            Some(ch) => {
                let mut l = Buf::<32>::new();
                chan_label(ch.num, &mut l);
                b.push(l.as_bytes());
                Ok(())
            }
            None => uwrite!(b, "None"),
        },
    };
}

/// The editor's rows, for the readback (LINK-19).
pub(crate) const EDITOR_ROWS: usize = ROWS.len();

/// Editor row `i`: its label, value and whether it differs from the default (MENU-12).
pub(crate) fn editor_row(store: &impl ChannelStore, z: ZoneId, i: usize) -> (&'static str, Buf<24>, bool) {
    let c = store.data().zone_cfg(z);
    let (mut v, mut dv) = (Buf::<24>::new(), Buf::<24>::new());
    value(store, z, &c, i, &mut v);
    value(store, z, &DEFAULT, i, &mut dv);
    (ROWS[i].0, v, i > 0 && v != dv)
}

/// A setting stepped by d.
fn change(store: &impl ChannelStore, z: ZoneId, c: &mut ZoneCfg, row: usize, d: i32) {
    match row {
        1 => c.scan_all = !c.scan_all,
        2 => c.shown = !c.shown,
        3 => c.by_distance = !c.by_distance,
        4 => c.resume = (c.resume as i32 + d).rem_euclid(13) as u8,
        5 => {
            // the radio's, then 0-5 s
            let i = (if c.dwell == 255 { 0 } else { c.dwell as i32 + 1 } + d).rem_euclid(7);
            c.dwell = if i == 0 { 255 } else { i as u8 - 1 };
        }
        6 | 7 => {
            // None, then the zone's channels in order
            let n = store.zone_len(z) as i32;
            let at = c.pri[row - 6].and_then(|n| store.by_num(n)).filter(|(ch, _)| ch.zone == z).map(|x| x.1);
            let i = (at.map_or(-1, |p| p as i32) + d + 1).rem_euclid(n + 1) - 1;
            c.pri[row - 6] = if i < 0 { None } else { store.zone_at(z, i as u16).map(|ch| ch.num) };
        }
        _ => {}
    }
}

impl Zones {
    /// One row up (-1) or down (+1) through the Nearby row (when it shows) and the zones, wrapping (CHAN-29).
    fn step(self, near: bool, app: &App, store: &impl ChannelStore, dir: i32) -> Zones {
        let (n, local) = list_n(app, store);
        let k = keep(store, local);
        let vis = zone_rows(near);
        let first = (0..n).find(|&i| k(i));
        let last = (0..n).rev().find(|&i| k(i));
        if self.on_nearby() && near {
            return match if dir > 0 { first } else { last } {
                Some(i) => Zones { cur: Cursor { sel: i, top: self.cur.top }.shown(n, vis, &k), mode: 0 },
                None => self,
            };
        }
        if near && (dir < 0 && Some(self.cur.sel) == first || dir > 0 && Some(self.cur.sel) == last) {
            return Zones { mode: 1, ..self };
        }
        Zones { cur: self.cur.step(dir, n, vis, &k).shown(n, vis, &k), mode: 0 }
    }

    /// The list `s` on zone `z`, just made.
    pub(crate) fn on(z: ZoneId, s: Zones, app: &App, store: &impl ChannelStore) -> Zones {
        let near = nearby(app, store).is_some();
        let (n, local) = list_n(app, store);
        Zones { cur: Cursor { sel: z, top: s.cur.top }.shown(n, zone_rows(near), &keep(store, local)), mode: 0 }
    }

    /// The list as it shows now: off the Nearby row when it has gone.
    fn settled(self, near: bool) -> Zones {
        if self.on_nearby() && !near { Zones { mode: 0, ..self } } else { self }
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("zones");
#[cfg(test)]
use layout::pv_columns;

impl View for Zones {
    fn name(self) -> &'static str {
        if self.edit().is_some() { "Zone editor" } else { "Zones" }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.edit().is_some() { b"Zone" } else { b"Zones" });
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let near = self.edit().is_none() && nearby(app, store).is_some();
        let mut s = self.settled(near);
        let z = if s.edit().is_some() { s.cur.sel }  else { zid(store, s.cur.sel) };
        let d = store.data();
        match (e.key, e.press, s.edit()) {
            (Key::Up | Key::Down, Short | Repeat, _) => {
                let dir = if e.key == Key::Up { -1 } else { 1 };
                match s.edit() {
                    Some(r) => s.mode = 2 + (r as i32 + dir).rem_euclid(ROWS.len() as i32) as u8,
                    None => s = s.step(near, app, store, dir),
                }
            }
            // OK on Nearby: the channel browser's Nearby view (CHAN-29)
            (Key::Menu, Short, None) if s.on_nearby() => {
                let b = super::browse::nearby_view(store, app);
                return app.open_screen(Screen::Browse(b));
            }
            // OK on a zone: the active slot takes it and home shows it (CHAN-27, decision 178)
            (Key::Menu, Short, None) if store.has_zone(z) || z == LOCAL || z == NO_ZONE => return accept(app, store, z),
            // SLOT on Local: its setting, MENU 0 2 5 (CHAN-34: Local has no zone settings); BACK returns here
            (Key::Slot, Short, None) if z == LOCAL && !s.on_nearby() => return app.open_screen(Screen::Group(super::groups::Group { g: 2, sub: 0, row: 4 })),
            // SLOT on a zone: its editor (A12); SLOT edits, as hold SLOT on home and EDIT-6
            (Key::Slot, Short, None) if !s.on_nearby() && store.has_zone(z) => s.mode = 2,
            (Key::Menu, Short, Some(0)) => return super::text::open(app, super::text::TextFor::Zone(z), store), // rename (A7)
            (Key::Hash, Short, None) => {
                let made = store.zones();
                if d.request(Op::NewZone) {
                    let mut m = Buf::<16>::new();
                    let _ = uwrite!(m, "Zone {}", made + 1);
                    app.show_toast(b"New zone", m.as_bytes(), false);
                    s.mode = 0;
                    app.screen = Screen::Zones(s);
                    // (the radio's store writes it later)
                    return super::held::wait_new(app, true, made, store);
                } else {
                    let mut m = Buf::<24>::new();
                    let _ = uwrite!(m, "{} zones at most", crate::chan::MAX_ZONES);
                    app.show_toast(b"No room", m.as_bytes(), false);
                }
            }
            // CHAN-12, MENU-23: the shared confirm asks.
            (Key::Star, Short, None) if !s.on_nearby() && store.has_zone(z) => return super::confirm::ask(app, super::confirm::Ask::DeleteZone(z)),
            (Key::Hash, Short, Some(r)) => {
                // MENU-18: back to the default
                let mut c = d.zone_cfg(z);
                match r {
                    1 => c.scan_all = DEFAULT.scan_all,
                    2 => c.shown = DEFAULT.shown,
                    3 => c.by_distance = DEFAULT.by_distance,
                    4 => c.resume = DEFAULT.resume,
                    5 => c.dwell = DEFAULT.dwell,
                    6 | 7 => c.pri[r as usize - 6] = None,
                    _ => {}
                }
                d.request(Op::Zone(z, c));
            }
            // BACK, or SLOT again (EDIT-6): back to the list on the zone
            (Key::Exit | Key::Slot, Short, Some(_)) => s.mode = 0,
            (Key::Exit, Short, None) => return app.back(),
            _ => return,
        }
        app.screen = Screen::Zones(s);
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        match self.edit() {
            Some(r) if r > 0 => {
                let z = self.cur.sel;
                let mut c = store.data().zone_cfg(z);
                change(store, z, &mut c, r as usize, d);
                store.data().request(Op::Zone(z, c));
            }
            Some(_) => {}
            None => {
                let near = nearby(app, store).is_some();
                let mut s = self.settled(near);
                for _ in 0..d.unsigned_abs().min(255) {
                    s = s.step(near, app, store, d.signum());
                }
                app.screen = Screen::Zones(s);
            }
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        match self.edit() {
            Some(_) => hints!(UD "Move", "Knob" "Change", "#" "Reset"),
            None if self.on_nearby() => hints!("OK" "Open", "#" "New", "BACK" "Back"),
            None => hints!("OK" "Use", "ABC" "Edit", "#" "New"), // KEY-9: three; \* still deletes (CHAN-12)
        }
    }
}

/// Where OK on zone `z` puts the active slot (CHAN-27, decision 178): its position in the zone. The slot's own last
/// channel there when it was last on this zone (`zone` and `pos` stay while it is on its VFO), else the channel last
/// used there (CHAN-11.1), else the zone's first
/// channel a slot can sit on in number order (CHAN-10): listed (CHAN-24: hidden ones only with "show hidden") and
/// not one below 18 MHz (CHAN-26). None: no such channel.
pub(crate) fn accept_pos(app: &App, store: &impl ChannelStore, z: ZoneId) -> Option<u16> {
    let hidden = app.set.show_hidden;
    let usable = |p: u16| app.zat(store, z, p).is_some_and(|c| !c.hf_mode_only() && listed(&c, hidden));
    let s = app.slot(app.active);
    if s.zone == z && s.ch.is_some() && usable(s.pos) {
        return Some(s.pos);
    }
    // CHAN-11.1: the channel last used there by any slot
    if let Some(p) = super::home::last_slot_channel(app, store, z).filter(|&p| usable(p)) {
        return Some(p);
    }
    (0..app.zlen(store, z)).find(|&p| usable(p))
}

/// OK on zone `z` (CHAN-27, decision 178): the active slot goes to channel mode on [`accept_pos`] and the page goes
/// home, where ◀▶ and the knob go on from there (NAV-1). The APRS slot refuses (APRS-19, KISS-9) and an empty zone
/// says so; both stay on the page. A retune ends a scan on the slot, as ◀▶ on home does; a slot already on that
/// channel is left as it is.
fn accept(app: &mut App, store: &impl ChannelStore, z: ZoneId) {
    let a = app.active;
    if app.aprs_refuse(a) {
        return;
    }
    let Some(pos) = accept_pos(app, store, z) else {
        return if z == LOCAL && app.local.is_empty() {
            crate::local::refuse(app) // CHAN-34: no position, or none in range
        } else if app.zlen(store, z) == 0 {
            app.toast_t(b"No channels", txt!("in this zone"))
        } else {
            app.toast_t(b"No channels", txt!("<18 MHz or hidden")) // CHAN-26.1: below 18 MHz is HF mode's
        };
    };
    let s = *app.slot(a);
    if !(s.on_channel() && s.zone == z && s.pos == pos) {
        app.set_channel(a, z, pos, store);
    }
    app.go_home();
    let mut h = Buf::<20>::new();
    let _ = uwrite!(h, "Slot {}", w::LETTERS[a as usize] as char);
    app.show_toast(h.as_bytes(), store.zone_label(z, NO_ZONE_NAME, b"").as_bytes(), false);
}

/// After the shared confirm deleted a zone: the list again from its first zone.
pub(crate) fn after_delete(store: &impl ChannelStore) -> Zones {
    Zones { mode: 0, cur: Cursor::first(zone_n(store), &keep(store, false)) }
}

#[cfg(test)]
#[path = "zones_tests.rs"]
mod tests;
