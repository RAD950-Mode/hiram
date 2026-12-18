//! Talk permit (MENU 0 7 5 7, TONE-21; proposed, no mock-up yet): the six steps of the sequence
//! played on the speaker at a PTT key-up, each a pitch and a length. ▲▼ pick the step, ◀▶ pitch or length, the
//! knob changes it; OK plays it on the speaker (TONE-21.4), unkeyed, even while it is off; # turns it on or off
//! (the Sounds row shows which).
//!
//! - **Pitch:** Silence, then 300-3000 Hz in 10 Hz steps; turning down from 300 gives Silence.
//! - **Length:** 0-500 ms in 10 ms steps; 0 ends the sequence there (the steps after it show greyed). The whole
//!   sequence stays within 500 ms: a length that would pass it stops at what is left.
//!
//! Each change is live: the Radio task gets the sequence at once, and the settings save as any other change.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;
use ferrite_core::permit::{self, HZ_MAX, HZ_MIN, HZ_STEP, MAX_MS, MS_STEP, SLOTS};
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use crate::screens::geometry::permit::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Permit {
    /// The step, 0-5.
    pub row: u8,
    /// 0 the pitch, 1 the length.
    pub col: u8,
}

const _: () = assert!(ROW_Y + 6 * ROW_H <= TOTAL_Y.0);

/// A pitch one knob click on: Silence (0) below 300 Hz, 10 Hz steps, 3000 Hz the top.
pub(crate) fn step_hz(hz: u16, d: i32) -> u16 {
    let hz = permit::pitch(hz) as i32;
    let next = match (hz, d.signum()) {
        (0, 1) => HZ_MIN as i32,
        (0, _) => 0,
        (h, _) if (h + d * HZ_STEP as i32) < (HZ_MIN as i32) => 0,
        (h, _) => h + d * HZ_STEP as i32,
    };
    next.clamp(0, HZ_MAX as i32) as u16
}

/// A length one knob click on, 0-500 ms in 10 ms steps, kept so the sequence (the steps up to the first 0 ms)
/// stays within 500 ms.
pub(crate) fn step_ms(ms: &[u16; SLOTS], row: usize, d: i32) -> u16 {
    let want = (ms[row] as i32 + d * MS_STEP as i32).clamp(0, MAX_MS as i32) as u16;
    let mut next = *ms;
    next[row] = want;
    let run: u16 = next.iter().take_while(|&&m| m != 0).sum();
    if run > MAX_MS && row < next.iter().position(|&m| m == 0).unwrap_or(SLOTS) {
        want - (run - MAX_MS).min(want)
    } else {
        want
    }
}

/// The step's pitch as shown.
pub(crate) fn hz_text(hz: u16) -> Buf<12> {
    let mut b = Buf::new();
    match permit::pitch(hz) {
        0 => b.set(b"Silence"),
        h => {
            let _ = ufmt::uwrite!(b, "{} Hz", h);
        }
    }
    b
}

/// The step's length as shown: "End" for 0 ms.
pub(crate) fn ms_text(ms: u16) -> Buf<12> {
    let mut b = Buf::new();
    if ms == 0 {
        b.set(b"End");
    } else {
        let _ = ufmt::uwrite!(b, "{} ms", ms);
    }
    b
}

/// The line under the rows: the length played and what follows it.
pub(crate) fn total_text(app: &App) -> Buf<40> {
    let mut b = Buf::new();
    let raw = core::array::from_fn(|i| (app.set.permit_hz[i], app.set.permit_ms[i]));
    let _ = ufmt::uwrite!(b, "{} ms of {}, then the mic", permit::total_ms(&raw), MAX_MS);
    b
}

/// TONE-21.4: the sequence on the speaker now, as edited, even while talk permit is off: the steps sent as they are,
/// the preview, then the Radio task's own copy put back (none while it is off). At 0 7 5 8's volume (TONE-21.5),
/// sent first: 0 7 5 8's knob previews through here too.
pub(crate) fn preview(app: &mut App) {
    app.out.push(RadioCmd::PermitVol(app.set.permit_steps()));
    for i in 0..SLOTS {
        let (hz, ms) = (app.set.permit_hz[i], app.set.permit_ms[i]);
        app.out.push(RadioCmd::PermitStep { i: i as u8, hz, ms });
    }
    app.out.push(RadioCmd::PermitPreview);
    app.send_permit();
}

impl View for Permit {
    fn name(self) -> &'static str {
        "Talk permit"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        b.set(b"Permit");
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS) // MENU-28, as the menus
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        let mut s = self;
        match (e.key, e.press) {
            (Key::Up, Press::Short | Press::Repeat) => s.row = (s.row + SLOTS as u8 - 1) % SLOTS as u8,
            (Key::Down, Press::Short | Press::Repeat) => s.row = (s.row + 1) % SLOTS as u8,
            (Key::Left | Key::Right, Press::Short) => s.col ^= 1,
            (Key::Menu, Press::Short) => return preview(app),
            (Key::Hash, Press::Short) => {
                app.set.permit_on = !app.set.permit_on;
                return app.send_permit();
            }
            (Key::Exit, Press::Short) => return app.back(),
            _ => return,
        }
        app.screen = Screen::Permit(s);
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let r = self.row as usize % SLOTS;
        if self.col == 0 {
            app.set.permit_hz[r] = step_hz(app.set.permit_hz[r], d);
        } else {
            app.set.permit_ms[r] = step_ms(&app.set.permit_ms, r, d);
        }
        app.send_permit();
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        let on = app.set.permit_on;
        if app.dirty(1, Mix::new().h(&on).get()) {
            let t: &[u8] = if on { b"On: plays at each PTT key-up" } else { b"Off: # turns it on" };
            if STATE_LINES > 1 {
                w::wrap(lcd, 8, W - 16, STATE_Y.0, STATE_Y.1 + (STATE_LINES - 1) * BODY_STEP, STATE_Y.2, BODY_STEP, t, &BODY, SUB, BG);
            } else {
                w::field(lcd, 8, W - 16, STATE_Y.0, STATE_Y.1, STATE_Y.2, t, const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
            let (y0, y1, b) = HEAD_Y;
            w::field(lcd, 8, 40, y0, y1, b, b"Step", const { &w::st(&BODY, DIM, BG, Align::Left) });
            w::field(lcd, 56, 96, y0, y1, b, b"Pitch", const { &w::st(&BODY, DIM, BG, Align::Left) });
            w::field(lcd, 160, 72, y0, y1, b, b"Length", const { &w::st(&BODY, DIM, BG, Align::Right) });
        }
        let end = app.set.permit_ms.iter().position(|&m| m == 0).unwrap_or(SLOTS);
        for i in 0..SLOTS {
            let (hz, ms) = (app.set.permit_hz[i], app.set.permit_ms[i]);
            let sel = (self.row as usize == i).then_some(self.col);
            let after = i > end; // greyed: past the step that ends the sequence
            if !app.dirty(10 + i, Mix::new().h(&hz).h(&ms).h(&sel).h(&after).get()) {
                continue;
            }
            let y = ROW_Y + i as i32 * ROW_H;
            let ink = if after { DIM } else { TEXT };
            let mut n = Buf::<4>::new();
            let _ = ufmt::uwrite!(n, "{}", i + 1);
            w::field(lcd, 8, 40, y, y + ROW_FH, y + ROW_BASE, n.as_bytes(), &w::st(&BODY_B, if sel.is_some() { BLUE } else { SUB }, BG, Align::Left));
            for (col, x, wd, text, align) in [(0u8, 52, 104, hz_text(hz), Align::Left), (1, 160, 72, ms_text(ms), Align::Right)] {
                let picked = sel == Some(col);
                let (fg, bg) = if picked { (BLUE_FG, BLUE) } else { (ink, BG) };
                w::field(lcd, x, wd, y, y + ROW_FH, y + ROW_BASE, text.as_bytes(), &w::st(&BODY_B, fg, bg, align));
            }
        }
        let total = total_text(app);
        if app.dirty(2, Mix::new().h(&total).get()) {
            if TOTAL_LINES > 1 {
                // (a narrow screen's big text: the total wraps onto the lines under it)
                w::wrap(lcd, 8, W - 16, TOTAL_Y.0, TOTAL_Y.1 + (TOTAL_LINES - 1) * BODY_STEP, TOTAL_Y.2, BODY_STEP, total.as_bytes(), &BODY, SUB, BG);
            } else {
                w::field(lcd, 8, W - 16, TOTAL_Y.0, TOTAL_Y.1, TOTAL_Y.2, total.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
            if NOTE {
                w::field(lcd, 8, W - 16, 262, 280, 275, b"Never sent on air.", const { &w::st(&BODY, DIM, BG, Align::Left) });
            }
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.col == 0 {
            hints!("Knob" "Pitch", "OK" "Hear", "#" "On/off")
        } else {
            hints!("Knob" "Length", "OK" "Hear", "#" "On/off")
        }
    }
}
