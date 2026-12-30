//! The SSTV screen (chapter 27a): the picture scaled to 240 wide at the top (240 x 192 for 256 lines), drawn from
//! the SPI flash a few dozen rows a pass, and as a received picture's lines come in; what it is below. ◀▶ step
//! through the pictures, OK opens Send (the knob picks the mode, OK sends), # picks the receive mode (Auto, or one by hand: SSTV-2.5).

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::sstv::{header, headers, mode_secs, views, SEND_MODES, VIEW_CARD};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::sstv::{self, LINES, ROW_LEN, SLOTS, TEST_CARD, WIDTH};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Bytes, Zero};
use ferrite_ui::widgets as w;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sstv {
    /// The Send page: the mode picked (an index into [`SEND_MODES`]).
    pub send: Option<u8>,
}

/// The picture area: its top and its height (256 lines at [`SCALE`]: three quarters, 192; the RM-08's two thirds).
const TOP: i32 = 22 + w::TOP_DY;
const H: i32 = LINES as i32 * SCALE.0 / SCALE.1;
/// The picture's width (320 columns at [`SCALE`]), centred across the screen.
const PIC_W: i32 = ferrite_core::sstv::WIDTH as i32 * SCALE.0 / SCALE.1;
/// SSTV-5.5: the picture while sending, half size: 160 x 128 at x 40.
const TX_W: i32 = 160;
const TX_H: i32 = 128;
/// A picture coming in: the source rows drawn again each time more arrive (more than come between two passes).
const RECENT: i32 = 16;

/// SSTV-1: refused while transmitting or repeating, as the satellite screen (SAT-1); a running scan stops.
pub fn open(app: &mut App) -> Screen {
    if app.radio.keyed.is_some() || app.radio.mode == super::activity::Mode::Xb {
        app.show_toast(b"SSTV", if app.radio.keyed.is_some() { b"not keyed" } else { b"stop repeater first" }, false);
        return app.screen;
    }
    app.sstv_enter();
    Screen::Sstv(Sstv { send: None })
}

impl Sstv {
    fn step_view(app: &mut App, st: &impl ChannelStore, d: i32) {
        let hs = headers(st);
        let mut v = [0u8; SLOTS as usize + 1];
        let n = views(&hs, &mut v);
        let at = v[..n].iter().position(|&x| x == app.sstv.view).unwrap_or(0) as i32;
        app.sstv.view = v[(at + d).rem_euclid(n as i32) as usize];
    }

    /// The picture shown can't be sent: an empty slot, or one still coming in.
    fn nothing(app: &App, st: &impl ChannelStore) -> bool {
        let v = app.sstv.view;
        v != VIEW_CARD && header(st, v).is_none_or(|h| h.lines.is_none())
    }

    /// The picture's lines that can be drawn now: a received one's so far (the last a row behind, for the store
    /// to write it), a stored one's, the test card's 256.
    fn avail(app: &App, st: &impl ChannelStore) -> (u16, u16) {
        let v = app.sstv.view;
        if v == VIEW_CARD {
            return (LINES as u16, LINES as u16);
        }
        if let Some(rx) = app.sstv.rx.filter(|r| r.slot == v) {
            let total = ferrite_core::usstv::Mode::by_vis(rx.vis).map_or(LINES as u16, |m| m.lines);
            return (rx.lines.saturating_sub(1), total);
        }
        match header(st, v) {
            Some(h) => {
                // SSTV-3.2: a picture just ended whose header isn't finished yet: the lines it ended with
                let l = h.lines.or((app.sstv.ended.0 == v && v != 0).then_some(app.sstv.ended.1)).unwrap_or(0);
                (l, l)
            }
            None => (0, 0),
        }
    }

    /// Rows `from..to` of the picture area: source row `d * 4 / 3`, source column `x * 4 / 3` (at three quarters).
    fn draw_rows(app: &App, lcd: &mut impl Panel, st: &impl ChannelStore, from: i32, to: i32) {
        let v = app.sstv.view;
        let call = app.set.callsign.as_bytes();
        let mut src = [0u8; ROW_LEN];
        let mut px = [0u16; PIC_W as usize];
        // only the rows of the band being drawn (`banded`: each band calls this again)
        let (r0, r1) = lcd.rows();
        for d in from.max(r0 - TOP)..to.min(r1 - TOP + 1) {
            let sy = (d * SCALE.1 / SCALE.0) as u16;
            if v == VIEW_CARD {
                let card = sstv::CardRow::new(sy as usize, call);
                for (x, p) in px.iter_mut().enumerate() {
                    let (r, g, b) = card.px(x * SCALE.1 as usize / SCALE.0 as usize);
                    *p = ferrite_core::usstv::color::rgb565(r, g, b);
                }
            } else {
                if !st.data().data_read(sstv::row_addr(v, sy), &mut src) {
                    return;
                }
                for (x, p) in px.iter_mut().enumerate() {
                    let sx = (x * SCALE.1 as usize / SCALE.0 as usize).min(WIDTH - 1);
                    *p = u16::from_le_bytes([src[2 * sx], src[2 * sx + 1]]);
                }
            }
            lcd.window(PIC_X, TOP + d, PIC_X + PIC_W - 1, TOP + d);
            lcd.push_buf(&px);
        }
    }

    /// SSTV-5.5: while sending, the picture at half size (160 x 128 for 256 lines), centred: rows `from..to` of it,
    /// source row and column `d * 2` and `x * 2`.
    fn draw_small(app: &App, lcd: &mut impl Panel, st: &impl ChannelStore, from: i32, to: i32) {
        let v = app.sstv.view;
        let call = app.set.callsign.as_bytes();
        let mut src = [0u8; ROW_LEN];
        let mut px = [0u16; TX_W as usize];
        let (r0, r1) = lcd.rows();
        for d in from.max(r0 - TOP)..to.min(r1 - TOP + 1) {
            let sy = (d * 2) as u16;
            if v == VIEW_CARD {
                let card = sstv::CardRow::new(sy as usize, call);
                for (x, p) in px.iter_mut().enumerate() {
                    let (r, g, b) = card.px(x * 2);
                    *p = ferrite_core::usstv::color::rgb565(r, g, b);
                }
            } else {
                if !st.data().data_read(sstv::row_addr(v, sy), &mut src) {
                    return;
                }
                for (x, p) in px.iter_mut().enumerate() {
                    let sx = (x * 2).min(WIDTH - 1);
                    *p = u16::from_le_bytes([src[2 * sx], src[2 * sx + 1]]);
                }
            }
            lcd.window(TX_X, TOP + d, TX_X + TX_W - 1, TOP + d);
            lcd.push_buf(&px);
        }
    }

    /// SSTV-5.5: the screen while a picture goes out: the picture small, the mode with the slot and power, the TX
    /// frequency large, a progress bar, the line and the time left (TEXT, not dimmed).
    fn render_tx(app: &mut App, lcd: &mut impl Panel, st: &impl ChannelStore, t: crate::sstv::Tx) {
        layout::render_tx(app, lcd, st, t)
    }

    /// SSTV-5.5: what a picture goes out on: the active slot's transmit frequency (its offset applied) and the level
    /// that keys there (TX-9: 1.25 m keys Low whatever is chosen).
    pub(crate) fn sends_on(app: &App) -> (ferrite_core::freq::Freq10, &'static str) {
        let f = super::transmit::tx_freq(app, app.active);
        let p = app.slot(app.active).cfg().power;
        (f, ["Low", "Mid", "High"][ferrite_core::txcal::band_power(f, p) as usize % 3])
    }

    /// The three lines under the picture: what it is (l1, l2) and the slot listened on or the mode # picked (l3).
    pub fn info(app: &App, st: &impl ChannelStore, send: Option<u8>, l1: &mut Buf<40>, l2: &mut Buf<40>, l3: &mut Buf<40>) {
        let v = app.sstv.view;
        if let Some(t) = app.sstv.tx {
            let _ = ufmt::uwrite!(l1, "Sending {}", sstv::mode_name(t.vis));
            let frames = ferrite_core::usstv::Mode::by_vis(t.vis).map_or(1, |m| m.frames);
            let left = mode_secs(t.vis).saturating_sub(app.now.wrapping_sub(t.at_ms) / 1000);
            let _ = ufmt::uwrite!(l2, "Line {} of {}, {}:{} left", app.sstv.frame + 1, frames, left / 60, Zero(left % 60, 2));
            l3.set(by_radio!(b"BACK stops", rm08 = b"EXIT stops"));
            return;
        }
        if app.sstv.send.is_some() {
            l1.set(b"Keying...");
            return;
        }
        if let Some(i) = send {
            let vis = SEND_MODES[i as usize % SEND_MODES.len()];
            let _ = ufmt::uwrite!(l1, "Send in {}", sstv::mode_name(vis));
            let s = mode_secs(vis);
            let f = w::freq3(Self::sends_on(app).0);
            let _ = ufmt::uwrite!(l2, "{}:{} on {}, {}", s / 60, Zero(s % 60, 2), ["A", "B", "C"][app.active as usize % 3], Bytes(f.as_bytes()));
            l3.set(by_radio!(b"OK sends, BACK goes back", rm08 = b"Push or MENU sends, EXIT back"));
            return;
        }
        let listening = |l: &mut Buf<40>| {
            let f = w::freq3(app.tuned_freq(app.active));
            let _ = ufmt::uwrite!(l, "Listening on {}, {}", ["A", "B", "C"][app.active as usize % 3], Bytes(f.as_bytes()));
        };
        if let Some(rx) = app.sstv.rx.filter(|r| r.slot == v && r.lines == 0 && app.sstv.forced_vis().is_some()) {
            // SSTV-2.5: the mode # picked, waiting for its first sync (no picture yet)
            let _ = ufmt::uwrite!(l1, "{}, waiting for sync", sstv::mode_name(rx.vis));
            listening(l2);
        } else if let Some(rx) = app.sstv.rx.filter(|r| r.slot == v) {
            let _ = ufmt::uwrite!(l1, "{}, receiving", sstv::mode_name(rx.vis));
            let total = ferrite_core::usstv::Mode::by_vis(rx.vis).map_or(LINES as u16, |m| m.lines);
            let _ = ufmt::uwrite!(l2, "Line {} of {}", rx.lines, total);
        } else if v == VIEW_CARD {
            l1.set(b"Test card");
            l2.set(b"Drawn with your callsign");
        } else {
            match header(st, v) {
                Some(h) if h.kind == sstv::KIND_SEND => {
                    let _ = ufmt::uwrite!(l1, "To send {}", v + 1);
                    let n = h.name.iter().position(|&c| c == 0).unwrap_or(16);
                    l2.push(&h.name[..n]);
                }
                Some(h) => {
                    l1.push(sstv::mode_name(h.vis).as_bytes());
                    l1.push(b", received");
                    if h.freq != 0 {
                        l2.push(w::freq3(h.freq).as_bytes());
                    }
                    if !h.complete {
                        l2.push(if l2.is_empty() { b"incomplete" } else { b", incomplete" });
                    }
                }
                None if v < sstv::FIRST_RX => {
                    l1.set(b"Nothing to send yet");
                    l2.set(b"Console writes pictures here");
                }
                None => l1.set(b"Nothing received yet"),
            }
        }
        if matches!(app.screen, Screen::Sat(_)) {
            // SAT-14.5: a pass's picture page: where to point first, then the line or the frequency
            core::mem::swap(l2, l3);
            *l2 = Buf::new();
            return super::sat::track(app, l2);
        }
        // SSTV-2.5: once # is pressed, the mode it picked (Auto: the VIS picks) and what the next press does
        match app.sstv.forced_vis() {
            None if !app.sstv.picked() => listening(l3),
            None => l3.set(b"Mode: Auto (# next)"),
            Some(vis) => {
                let _ = ufmt::uwrite!(l3, "Mode: {} (# next)", sstv::mode_name(vis));
            }
        }
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("sstv");
pub(crate) use layout::{PIC_X, SCALE, TX_X};

impl View for Sstv {
    fn name(self) -> &'static str {
        "SSTV"
    }

    fn key(self, app: &mut App, e: KeyEvent, st: &impl ChannelStore) {
        use Press::*;
        // SSTV-5.4: BACK stops a picture going out
        if app.sstv.tx.is_some() || app.sstv.send.is_some() {
            if (e.key, e.press) == (Key::Exit, Short) {
                app.sstv.stop = true;
            }
            return;
        }
        if let Some(i) = self.send {
            match (e.key, e.press) {
                (Key::Left | Key::Up, Short | Repeat) => return self.knob(app, -1, st),
                (Key::Right | Key::Down, Short | Repeat) => return self.knob(app, 1, st),
                // the picture picked was written over meanwhile (a received one, by the next: SSTV-4.1)
                (Key::Menu, Short) if Self::nothing(app, st) => {
                    app.screen = Screen::Sstv(Sstv { send: None });
                    app.show_toast(b"Nothing to send", b"", false);
                }
                (Key::Menu, Short) => {
                    app.sstv_send(SEND_MODES[i as usize % SEND_MODES.len()], if app.sstv.view == VIEW_CARD { TEST_CARD } else { app.sstv.view });
                    app.screen = Screen::Sstv(Sstv { send: None });
                }
                (Key::Exit, Short) => {
                    app.screen = Screen::Sstv(Sstv { send: None });
                    if let Some(rx) = app.sstv.rx {
                        app.sstv.view = rx.slot; // one that came in meanwhile
                    }
                }
                _ => {}
            }
            return;
        }
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) if crate::UD_ONLY => Self::step_view(app, st, if e.key == Key::Up { -1 } else { 1 }), // SSTV-3
            (Key::Left, Short | Repeat) => Self::step_view(app, st, -1),
            (Key::Right, Short | Repeat) => Self::step_view(app, st, 1),
            (Key::Menu, Short) => {
                if Self::nothing(app, st) {
                    return app.show_toast(b"Nothing to send", b"", false);
                }
                app.screen = Screen::Sstv(Sstv { send: Some(0) });
            }
            (Key::Hash, Short) => app.sstv_force_next(),
            (Key::Exit, Short) => {
                app.sstv_close(st);
                app.back();
            }
            _ => {}
        }
    }

    /// SSTV-5.6: PTT while a picture keys up or goes out is refused: the picture carries on and the screen stays
    /// (BACK still stops it); otherwise PTT transmits as from any screen (KEY-7).
    fn ptt(self, app: &mut App, down: bool) {
        if app.sstv.tx.is_some() || app.sstv.send.is_some() {
            if down {
                app.show_toast(b"Sending SSTV", by_radio!(b"BACK stops it", rm08 = b"EXIT stops it"), false);
            }
            return;
        }
        if down {
            super::nav::transmit(app);
        }
    }

    fn knob(self, app: &mut App, d: i32, st: &impl ChannelStore) {
        match self.send {
            Some(i) => app.screen = Screen::Sstv(Sstv { send: Some((i as i32 + d).rem_euclid(SEND_MODES.len() as i32) as u8) }),
            None if app.sstv.tx.is_none() => Self::step_view(app, st, d.signum()),
            None => {}
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if app.sstv.tx.is_some() || app.sstv.send.is_some() {
            hints!("BACK" "Stop")
        } else if self.send.is_some() {
            hints!("Knob" "Mode", "OK" "Send", "BACK" "Back")
        } else {
            hints!(LR "Picture", "OK" "Send", "#" "Mode")
        }
    }
}

