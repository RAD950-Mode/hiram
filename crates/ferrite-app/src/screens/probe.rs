//! Tone search and the frequency counter (manual chapter 22; no mock-ups). Both run on the Radio task and
//! report through `ModeLive::Probe`.
//!
//! Tone search (MENU 0 3 5): the active slot's frequency and signal, the tone found or "searching"
//! with the time, the last hits (TSRCH-2). OK sets the RX tone, then asks before setting TX too (TSRCH-4); on a
//! channel the tone is loaded into the slot, not saved to the channel, and # saves it there (TSRCH-9). BACK leaves the tones as they
//! were (TSRCH-5).
//!
//! Counter (MENU 0 3 2): the strongest nearby transmitter's frequency and level, a hold, the last hits
//! (TSRCH-6), and its tone (TSRCH-18); OK copies both to the active slot's VFO (TSRCH-7). It only receives (TSRCH-8). It counts
//! 64–1300 MHz on both BK4829s without moving the relay (TSRCH-10); # holds the reading while it keeps listening
//! (TSRCH-11).

use super::activity::{mmss, Hit};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::tone_text;
use crate::{App, Screen};
use ferrite_core::counttone;
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, Param, RadioCmd};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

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

/// One screen for both tools: the counter finds a frequency and its tone; tone search the tone on a slot's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Probe {
    /// The frequency counter (TSRCH-6); else tone search, on `slot`.
    pub count: bool,
    pub slot: u8,
    /// The RX tone is set and the screen asks about TX (TSRCH-4).
    pub ask_tx: bool,
    /// TSRCH-11: the counter's reading is held: new signals go to the list only.
    pub hold: bool,
    /// The held reading (while asking, the one copied): frequency (0 none), dBm and tone.
    pub held: Freq10,
    pub held_rssi: i16,
    pub held_tone: u16,
}

/// What the screen shows (the UI readback reads it too, LINK-19).
pub(crate) struct Shown {
    pub f: Freq10,
    pub rssi: i16,
    /// The tone word; 0 not known yet, [`counttone::NONE`] none heard (the counter).
    pub tone: u16,
    /// A signal is there now (else the last reading).
    pub now: bool,
}

impl Shown {
    /// The tone word when there is one.
    pub fn word(&self) -> Option<u16> {
        (self.tone > counttone::NONE).then_some(self.tone)
    }
}

/// MENU 0 3 5 (TSRCH-1): search on the active slot.
pub fn open_tone(app: &mut App) -> Screen {
    open(app, false)
}

/// MENU 0 3 2 (TSRCH-6).
pub fn open_counter(app: &mut App) -> Screen {
    open(app, true)
}

fn open(app: &mut App, count: bool) -> Screen {
    app.radio.t0 = app.now;
    app.radio.hits_slot = super::activity::NO_SCAN;
    app.radio.clear_hits(); // MODE-2: the reconciler starts the mode
    app.radio.probe_tone = 0;
    Screen::Probe(Probe { count, slot: app.active, ask_tx: false, hold: false, held: 0, held_rssi: 0, held_tone: 0 })
}

/// TSRCH-10: what the counter reports: 64–1300 MHz, outside chip 1's 630–756 MHz gap. 18–64 MHz would need the
/// band relay, which the counter never moves (SAFE-20).
pub fn countable(f: Freq10) -> bool {
    use ferrite_core::freq::mhz;
    (mhz(64)..=mhz(1300)).contains(&f) && !(mhz(630) + 1..mhz(756)).contains(&f)
}

impl Probe {
    pub(crate) fn shown(self, app: &App, live: &LiveAll) -> Shown {
        let hit = &app.radio.hits[0];
        if !self.count {
            let lv = live.slots[self.slot as usize];
            let tone = match live.mode {
                _ if self.ask_tx => hit.what as u16,
                ModeLive::Probe { tone, .. } => tone,
                _ => 0,
            };
            return Shown { f: app.slot(self.slot).freq(), rssi: lv.rssi, tone, now: lv.squelch_open };
        }
        let live = match live.mode {
            ModeLive::Probe { freq, rssi, tone } if countable(freq) => Some(Shown { f: counttone::channel(freq), rssi, tone, now: true }),
            _ => None,
        };
        if self.hold || self.ask_tx {
            Shown { f: self.held, rssi: self.held_rssi, tone: self.held_tone, now: live.is_some() }
        } else {
            live.unwrap_or(Shown { f: hit.what, rssi: hit.rssi(), tone: app.radio.probe_tone, now: false })
        }
    }

    /// TSRCH-17: the counter's reading as measured, while one is live and the screen follows it (0: none).
    pub(crate) fn measured(self, live: &LiveAll) -> Freq10 {
        match live.mode {
            ModeLive::Probe { freq, .. } if self.count && !self.hold && countable(freq) => freq,
            _ => 0,
        }
    }

    /// TSRCH-7: the counter's frequency, and its tone when known, to the active slot's VFO.
    fn to_vfo(self, app: &mut App) {
        let (f, rssi, tone) = if self.hold { (self.held, self.held_rssi, self.held_tone) } else { (app.radio.hits[0].what, app.radio.hits[0].rssi(), app.radio.probe_tone) };
        if f == 0 {
            return app.show_toast(b"Nothing heard yet", b"", false);
        }
        let a = app.active;
        app.slots[a as usize].vfo = f;
        app.slots[a as usize].vfo_mode = true;
        if tone > counttone::NONE {
            set_tone(app, a, tone, false);
            app.send_slot(a);
            app.screen = Screen::Probe(Probe { slot: a, ask_tx: true, held: f, held_rssi: rssi, held_tone: tone, ..self });
        } else {
            app.send_slot(a);
            self.copied(app, f);
        }
    }

    fn copied(self, app: &mut App, f: Freq10) {
        app.go_home();
        let fq = w::freq3(f);
        app.show_toast(b"VFO set", fq.as_bytes(), false);
    }

    /// The question answered.
    fn answered(self, app: &mut App, what: &[u8]) {
        if self.count { self.copied(app, self.held) } else { applied(app, self.slot, what) }
    }
}

/// The tone's part of the screen: a tone in large digits with its kind, or two lines (amber, grey).
struct ToneLines {
    d: Buf<16>,
    kind: Buf<16>,
    a: &'static [u8],
    b: &'static [u8],
}

fn tone_lines(this: Probe, app: &App, sh: &Shown) -> ToneLines {
    let mut t = ToneLines { d: Buf::new(), kind: Buf::new(), a: b"", b: b"" };
    if let Some(w) = sh.word() {
        tone_parts(w, &mut t.d, &mut t.kind);
    } else if !this.count {
        t.kind.set(b"Searching ");
        let mut m = Buf::<16>::new();
        mmss(app.now.wrapping_sub(app.radio.t0) / 1000, &mut m);
        t.kind.push(m.as_bytes());
        t.b = b"Listening for CTCSS and DCS";
    } else if sh.f == 0 {
        (t.a, t.b) = (b"Key the other radio", b"Close by, for a few seconds");
    } else if sh.tone == counttone::NONE {
        t.a = b"No tone heard";
    } else if sh.now {
        (t.a, t.b) = (b"Checking for a tone", b"Keep the other radio keyed");
    } else {
        (t.a, t.b) = (b"Tone not checked", b"Key the other radio longer");
    }
    t
}

/// The line under the tone: the question, the slot's tones, or the counter's reading as measured (TSRCH-17).
fn under_line(this: Probe, app: &App, live: &LiveAll) -> Buf<40> {
    let mut l = Buf::<40>::new();
    if this.ask_tx {
        l.set(b"RX set. Set the TX tone too?"); // 224 px: 32 characters
    } else if this.count {
        let raw = this.measured(live);
        if raw != 0 {
            let mut b = [0u8; 16];
            let n = ferrite_core::freq::format(raw, &mut b);
            l.push(b"Measured ");
            l.push(&b[..n]);
        }
    } else {
        let c = *app.slot(this.slot).cfg();
        let (mut rx, mut tx) = (Buf::<16>::new(), Buf::<16>::new());
        tone_text(c.rx_tone, &mut rx);
        tone_text(c.tx_tone, &mut tx);
        let _ = uwrite!(l, "Now: RX {} \u{b7} TX {}", or_none(&rx), or_none(&tx));
    }
    l
}

/// A last hit's text: a frequency (the counter), else a tone.
fn hit_text(this: Probe, h: &Hit, b: &mut Buf<32>) {
    if this.count {
        return b.set(w::freq3(h.what).as_bytes());
    }
    let mut t = Buf::<16>::new();
    tone_text(h.what as u16, &mut t);
    b.set(t.as_bytes());
}

/// The list shows once it says more than the screen does: always for the counter, for tone search once two
/// different tones were heard (TSRCH-2).
fn lists(this: Probe, app: &App) -> bool {
    this.count || app.radio.hits[1].what != 0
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

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render_probe`.
super::layout!("probe");

impl View for Probe {
    /// SQL-9.3: the counter has no audio to monitor; SIDE1 does nothing here.
    fn own_side1(self) -> bool {
        self.count
    }

    fn name(self) -> &'static str {
        if self.count { "Frequency counter" } else { "Tone search" }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.count { b"Counter" } else { b"Search" });
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        if e.press != Press::Short {
            return;
        }
        let t = if self.count { self.held_tone } else { app.radio.hits[0].what as u16 };
        match (e.key, self.ask_tx) {
            (Key::Menu, true) => {
                set_tone(app, self.slot, t, true);
                self.answered(app, b"RX and TX tone set");
            }
            (Key::Exit, true) => self.answered(app, b"RX tone set"),
            (Key::Exit, false) => app.back(), // TSRCH-5: tones unchanged
            (Key::Menu, false) if self.count => self.to_vfo(app),
            (Key::Menu, false) if t != 0 => {
                set_tone(app, self.slot, t, false);
                app.screen = Screen::Probe(Probe { ask_tx: true, ..self });
            }
            (Key::Hash, false) if self.count => {
                // TSRCH-11: freeze the reading shown now (the newest hit), or release it.
                let h = &app.radio.hits[0];
                let (held, held_rssi, held_tone) = if self.hold { (0, 0, 0) } else { (h.what, h.rssi(), app.radio.probe_tone) };
                app.screen = Screen::Probe(Probe { hold: !self.hold, held, held_rssi, held_tone, ..self });
            }
            // TSRCH-9: on a channel # saves the found tone into its record (with TX too if just set).
            (Key::Hash, _) if !self.count && t != 0 && app.slot(self.slot).on_channel() => {
                if !self.ask_tx {
                    set_tone(app, self.slot, t, false);
                }
                app.save_channel(self.slot, None);
                app.back();
                app.toast_t(b"Tone saved", txt!("in the channel"));
            }
            _ => {}
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        let ModeLive::Probe { freq, rssi, tone } = live.mode else { return };
        if !self.count {
            if tone != 0 && !self.ask_tx {
                let rssi = live.slots[self.slot as usize].rssi;
                app.radio.push_hit(Hit::new(tone as u32, app.now, rssi), false);
            }
        } else if countable(freq) {
            // TSRCH-11: a hold freezes the reading, not the listening; the list keeps filling.
            let f = counttone::channel(freq);
            // a tone once known stays with its frequency (a new look says 0 until it ends)
            if app.radio.hits[0].what != f || tone != 0 {
                app.radio.probe_tone = tone;
            }
            app.radio.push_hit(Hit::new(f, app.now, rssi), false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render_probe(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        let ch = !self.count && app.slot(self.slot).on_channel();
        let found = app.radio.hits[0].what != 0;
        match (self.ask_tx, self.count) {
            (true, _) if ch => hints!("OK" "TX too", "#" "Save", "BACK" "RX only"),
            (true, _) => hints!("OK" "TX too", "BACK" "RX only"),
            (_, true) if self.hold => hints!("OK" "To VFO", "#" "Release", "BACK" "Back"),
            (_, true) => hints!("OK" "To VFO", "#" "Hold", "BACK" "Back"),
            _ if found && ch => hints!("OK" "Apply", "#" "Save", "BACK" "Cancel"),
            _ if found => hints!("OK" "Apply", "BACK" "Cancel"),
            _ => hints!("BACK" "Cancel"),
        }
    }
}

fn or_none(b: &Buf<16>) -> &str {
    if b.is_empty() { "none" } else { ferrite_core::strtab::utf8(b.as_bytes()).unwrap_or("") }
}

/// One level back (KEY-5) with what was set, and on a channel that it wasn't saved (TSRCH-9, TSRCH-16).
pub(crate) fn applied(app: &mut App, slot: u8, what: &[u8]) {
    let ch = app.slot(slot).on_channel();
    app.back();
    app.show_toast(what, if ch { b"loaded, not saved" } else { b"" }, false);
}
