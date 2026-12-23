//! The alert screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::alert::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Alert`]'s drawing.
pub(super) fn render(this: Alert, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = *app.alert_info;
    let on = this.silenced || (app.now / FLASH_MS).is_multiple_of(2);
    if app.dirty(R_FRAME, Mix::new().h(&on).get()) {
        let c = if on { RED } else { ALERT_BG };
        lcd.frame_r(4, 24, W - 8, w::HINT_Y - 28, 3, c);
        lcd.frame_r(5, 25, W - 10, w::HINT_Y - 30, 2, c);
    }
    if app.dirty(R_TOP, Mix::new().h(&a.kind).h(&a.event).h(&a.areas).get()) {
        lcd.fill_r(6, 26, W - 12, w::HINT_Y - 32, 2, ALERT_BG);
        w::warn_icon(lcd, 16, 34, RED, ALERT_BG);
        lcd.text4(34, 45, KINDS[a.kind as usize % 3].as_bytes(), &BODY_B, RED, ALERT_BG);
        let ev: &[u8] = if a.event.is_empty() { b"Alert" } else { a.event.as_bytes() };
        // the event on up to three lines of the 20 px title ("Severe" / "thunderstorm" / "warning"), the areas under it
        w::wrap(lcd, 15, W - 30, 50, 124, 68, 24, ev, &TITLE, TEXT, ALERT_BG);
        w::field(lcd, 15, W - 30, 124, 146, 142, w::fit(a.areas.as_bytes(), &BODY_B, W - 30), const { &w::st(&BODY_B, TEXT, ALERT_BG, Align::Left) });
    }
    // Issued, until (minutes left), from, heard (WX-5).
    let now = cx.dev.clock_min;
    let mut rows = [Buf::<28>::new(); 4];
    if a.issued != NO_TIME {
        hhmm(&mut rows[0], a.issued);
    }
    if a.until != NO_TIME {
        hhmm(&mut rows[1], a.until);
        if let Some(n) = now {
            let left = (a.until as i32 - n as i32).rem_euclid(1440);
            let _ = uwrite!(rows[1], " ({} min)", left);
        }
    }
    rows[2].set(a.from.as_bytes());
    if a.freq != 0 {
        let _ = uwrite!(rows[3], "Slot {} \u{b7} ", w::LETTERS[a.slot as usize % 3] as char);
        rows[3].push(w::freq3(a.freq).as_bytes());
    }
    // Each row on its line, its value beside the label; one too long for that ("Slot C · 162.550") under it.
    let mut y = AR.0;
    for (i, (label, v)) in ["Issued", "Until", "From", "Heard"].iter().zip(&rows).enumerate() {
        let lw = text4_width(label.as_bytes(), &BODY) + 8;
        let under = 15 + lw + text4_width(v.as_bytes(), &BODY) > W - 14;
        let h = if under { 2 * AR.1 } else { AR.1 };
        if app.dirty(R_ROW + i, Mix::new().h(&v).h(&y).get()) {
            ferrite_ui::canvas::banded(lcd, 7, y, W - 14, h, ALERT_BG, |lcd| {
                lcd.text4_rows(15, y + AR.1 - 4, label.as_bytes(), &BODY, SUB, ALERT_BG, y, y + AR.1);
                let (vx, vy) = if under { (31, y + AR.1) } else { (15 + lw, y) };
                lcd.text4_rows(vx, vy + AR.1 - 4, w::fit(v.as_bytes(), &BODY, W - 14 - vx), &BODY, TEXT, ALERT_BG, vy, vy + AR.1);
            });
        }
        y += h;
    }
    if app.dirty(R_HELP, Mix::new().h(&this.silenced).get()) {
        let (c, t): (u16, &[u8]) = if this.silenced { (SUB, "Tone off \u{b7} in the event log".as_bytes()) } else { (ferrite_ui::theme::ALERT_TONE, b"Tone sounding") };
        // (two lines where it needs them, above the frame's bottom)
        ferrite_ui::canvas::banded(lcd, 7, w::HINT_Y - 44, W - 14, 38, ALERT_BG, |lcd| {
            w::bell(lcd, 16, w::HINT_Y - 40, c, ALERT_BG, this.silenced);
            w::wrap(lcd, 32, W - 44, w::HINT_Y - 44, w::HINT_Y - 6, w::HINT_Y - 30, BODY_STEP, t, &BODY, c, ALERT_BG);
        });
    }
}

/// The rows (Issued, Until, From, Heard): the first's top and a line's height.
const AR: (i32, i32) = (148, 20);
