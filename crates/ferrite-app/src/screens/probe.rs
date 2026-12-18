//! Tone search and the frequency counter (manual chapter 22; no mock-ups). Both run on the Radio task and
//! report through `ModeLive::Probe`.
//!
//! Tone search (MENU 0 3 5): the active slot's frequency and signal, the tone found or "searching"
//! with the time, the last hits (TSRCH-2). OK sets the RX tone, then asks before setting TX too (TSRCH-4); on a
//! channel the tone is loaded into the slot, not saved to the channel, and # saves it there (TSRCH-9). BACK leaves the tones as they
//! were (TSRCH-5).
//!
//! Counter (MENU 0 3 2): the strongest nearby transmitter's frequency and level, a hold, the last hits
//! (TSRCH-6); OK copies the frequency to the active slot's VFO (TSRCH-7). It only receives (TSRCH-8). It counts
//! 64–1300 MHz on both BK4829s without moving the relay (TSRCH-10); # holds the reading while it keeps listening
//! (TSRCH-11).

use super::activity::Hit;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, Param, RadioCmd};
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The slot card both screens open with: letter, VFO/channel and band, S-meter text; the frequency.
#[allow(dead_code)] // (Ferrite XL's tone search draws its own, shorter)
fn slot_card(app: &mut App, lcd: &mut impl Panel, live: &LiveAll, store: &impl ChannelStore, s: u8) {
    let lv = live.slots[s as usize];
    let mut head = Buf::<32>::new();
    app.head_text(s, live, store, &mut head);
    let st = w::s_text(lv.rssi);
    let (y, h) = (25, 70);
    if app.dirty(1, 1) {
        lcd.fill(6, y, W - 12, h, BG);
        lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
        lcd.frame_r(6, y, W - 12, h, 3, BLUE);
    }
    if app.dirty(2, Mix::new().h(&head).h(&st).h(&lv.squelch_open).get()) {
        w::badge(lcd, 14, y + 8, s, true, SURFACE);
        w::field(lcd, 34, W - 100, y + 7, y + 24, y + 20, w::fit(head.as_bytes(), &BODY, W - 100), const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
        let c = if lv.squelch_open { GREEN } else { DIM };
        w::field(lcd, W - 66, 52, y + 7, y + 24, y + 20, st.as_bytes(), &w::st(&BODY_B, c, SURFACE, Align::Right));
    }
    let f = app.slot(s).freq();
    if app.dirty(3, Mix::new().h(&f).get()) {
        w::freq(lcd, 15, W - 14, y + 60, f, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
    }
}

/// "100.0" or "023" (digits for the digit font) and what it is ("CTCSS, Hz", "DCS, normal").
fn tone_parts(t: u16, d: &mut Buf<16>, kind: &mut Buf<16>) {
    d.clear();
    if t & crate::slot::DCS_FLAG == 0 {
        let _ = uwrite!(d, "{}.{}", t / 10, t % 10);
        kind.set(b"CTCSS, Hz");
    } else {
        let c = t & 0x1FF;
        let _ = uwrite!(d, "{}{}{}", c >> 6, (c >> 3) & 7, c & 7);
        kind.set(if t & crate::slot::DCS_INV != 0 { b"DCS, inverted" } else { b"DCS, normal" });
    }
}

// ---- Tone search ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToneSearch {
    pub slot: u8,
    /// The RX tone is set and the screen asks about TX (TSRCH-4).
    pub ask_tx: bool,
}

/// MENU 0 3 5 (TSRCH-1): search on the active slot.
pub fn open_tone(app: &mut App) -> Screen {
    let slot = app.active; // MODE-2: the reconciler starts the search on it
    app.radio.t0 = app.now;
    app.radio.clear_hits();
    Screen::ToneSearch(ToneSearch { slot, ask_tx: false })
}

fn found(live: &LiveAll) -> u16 {
    match live.mode {
        ModeLive::Probe { tone, .. } => tone,
        _ => 0,
    }
}

impl ToneSearch {
    /// The tone the screen shows as found (0: searching): the search's, or while asking about TX the one set
    /// (the UI readback reads it too, LINK-19).
    pub(crate) fn shown(self, app: &App, live: &LiveAll) -> u16 {
        if self.ask_tx { app.radio.hits[0].what as u16 } else { found(live) }
    }
}

/// One tone on a slot, live, without saving a channel's record (TSRCH-9; the tone hint's too, TSRCH-16).
pub(crate) fn set_tone(app: &mut App, slot: u8, t: u16, tx: bool) {
    let c = app.slots[slot as usize].cfg_mut();
    if tx {
        c.tx_tone = t;
    } else {
        c.rx_tone = t;
    }
    let param = if tx { Param::TxTone } else { Param::RxTone };
    app.out.push(RadioCmd::SlotParam { slot, param, value: t as i32 });
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render_tone_search`, `render_counter`.
super::layout!("probe");

impl View for ToneSearch {
    fn name(self) -> &'static str {
        "Tone search"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Search");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        let t = app.radio.hits[0].what as u16;
        match (e.key, e.press, self.ask_tx) {
            (Key::Menu, Press::Short, false) if t != 0 => {
                set_tone(app, self.slot, t, false);
                app.screen = Screen::ToneSearch(ToneSearch { ask_tx: true, ..self });
            }
            (Key::Menu, Press::Short, true) => {
                set_tone(app, self.slot, t, true);
                done(app, self.slot, b"RX and TX tone set");
            }
            (Key::Exit, Press::Short, true) => done(app, self.slot, b"RX tone set"),
            // TSRCH-9: on a channel # saves the found tone into its record (with TX too if just set).
            (Key::Hash, Press::Short, _) if t != 0 && app.slot(self.slot).on_channel() => {
                if !self.ask_tx {
                    set_tone(app, self.slot, t, false);
                }
                app.save_channel(self.slot, None);
                app.back();
                app.toast_t(b"Tone saved", txt!("in the channel"));
            }
            (Key::Exit, Press::Short, false) => app.back(), // TSRCH-5: tones unchanged
            _ => {}
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        let t = found(live);
        if t != 0 && !self.ask_tx {
            let rssi = live.slots[self.slot as usize].rssi;
            app.radio.push_hit(Hit::new(t as u32, app.now, rssi), false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render_tone_search(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        let ch = app.slot(self.slot).on_channel();
        if self.ask_tx && ch {
            hints!("OK" "TX too", "#" "Save", "BACK" "RX only")
        } else if self.ask_tx {
            hints!("OK" "TX too", "BACK" "RX only")
        } else if app.radio.hits[0].what != 0 && ch {
            hints!("OK" "Apply", "#" "Save", "BACK" "Cancel")
        } else if app.radio.hits[0].what != 0 {
            hints!("OK" "Apply", "BACK" "Cancel")
        } else {
            hints!("BACK" "Cancel")
        }
    }
}

fn or_none(b: &Buf<16>) -> &str {
    if b.is_empty() { "none" } else { core::str::from_utf8(b.as_bytes()).unwrap_or("") }
}

/// Tones applied: home, with what happened (TSRCH-9: a channel's record is left alone).
fn done(app: &mut App, slot: u8, what: &[u8]) {
    applied(app, slot, what);
}

/// One level back (KEY-5) with what was set, and on a channel that it wasn't saved (TSRCH-9, TSRCH-16).
pub(crate) fn applied(app: &mut App, slot: u8, what: &[u8]) {
    let ch = app.slot(slot).on_channel();
    app.back();
    app.show_toast(what, if ch { b"loaded, not saved" } else { b"" }, false);
}

// ---- Counter ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Counter {
    /// TSRCH-11: the reading is held: new signals go to the list only.
    pub hold: bool,
    /// The held reading: frequency (0 none) and dBm.
    pub held: Freq10,
    pub held_rssi: i16,
}

/// TSRCH-10: what the counter reports: 64–1300 MHz, outside chip 1's 630–756 MHz gap. 18–64 MHz would need the
/// band relay, which the counter never moves (SAFE-20).
pub fn countable(f: Freq10) -> bool {
    use ferrite_core::freq::mhz;
    (mhz(64)..=mhz(1300)).contains(&f) && !(mhz(630) + 1..mhz(756)).contains(&f)
}

/// MENU 0 3 2 (TSRCH-6).
pub fn open_counter(app: &mut App) -> Screen {
    app.radio.clear_hits(); // MODE-2: the reconciler starts the counter
    Screen::Counter(Counter { hold: false, held: 0, held_rssi: 0 })
}

impl Counter {
    /// What the screen shows: frequency (0: listening), level, and whether it is the live reading (else the last
    /// hit's); the held one while held (TSRCH-11). The UI readback reads it too (LINK-19).
    pub(crate) fn shown(self, app: &App, live: &LiveAll) -> (Freq10, i16, bool) {
        let (f, rssi, now) = match live.mode {
            ModeLive::Probe { freq, rssi, .. } if countable(freq) => (freq, rssi, true),
            _ => (app.radio.hits[0].what, app.radio.hits[0].rssi(), false),
        };
        if self.hold { (self.held, self.held_rssi, now) } else { (f, rssi, now) }
    }
}

impl View for Counter {
    /// SQL-9.3: the counter has no audio to monitor; SIDE1 does nothing here.
    fn own_side1(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Frequency counter"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Counter");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Hash, Press::Short) => {
                // TSRCH-11: freeze the reading shown now (the newest hit), or release it.
                let (held, held_rssi) = if self.hold { (0, 0) } else { (app.radio.hits[0].what, app.radio.hits[0].rssi()) };
                app.screen = Screen::Counter(Counter { hold: !self.hold, held, held_rssi })
            }
            (Key::Menu, Press::Short) => {
                // TSRCH-7: to the active slot's VFO; the held reading while held.
                let f = if self.hold { self.held } else { app.radio.hits[0].what };
                if f == 0 {
                    return app.show_toast(b"Nothing heard yet", b"", false);
                }
                let a = app.active as usize;
                app.slots[a].vfo = f;
                app.slots[a].vfo_mode = true;
                app.go_home();
                app.send_slot(a as u8);
                let fq = w::freq3(f);
                app.show_toast(b"VFO set", fq.as_bytes(), false);
            }
            (Key::Exit, Press::Short) => app.back(),
            _ => {}
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        if let ModeLive::Probe { freq, rssi, .. } = live.mode {
            // TSRCH-11: a hold freezes the reading, not the listening; the list keeps filling.
            if countable(freq) {
                app.radio.push_hit(Hit::new(freq, app.now, rssi), false);
            }
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render_counter(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        if self.hold {
            hints!("OK" "To VFO", "#" "Release", "BACK" "Back")
        } else {
            hints!("OK" "To VFO", "#" "Hold", "BACK" "Back")
        }
    }
}
