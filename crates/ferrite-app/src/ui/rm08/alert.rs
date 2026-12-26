//! The alert screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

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
        w::wrap(lcd, 15, W - 30, 52, 98, 70, 21 + LARGE as i32, ev, &TITLE, TEXT, ALERT_BG);
        w::field(lcd, 15, W - 30, 98, 116 + LARGE as i32, 112 + LARGE as i32, a.areas.as_bytes(), const { &w::st(&BODY_B, TEXT, ALERT_BG, Align::Left) });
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
    for (i, (label, v)) in ["Issued", "Until", "From", "Heard"].iter().zip(&rows).enumerate() {
        let y = AR.0 + AR.1 * i as i32;
        if app.dirty(R_ROW + i, Mix::new().h(&v).get()) {
            w::field(lcd, 15, AR.2, y, y + AR.1, y + AR.1 - 4 + LARGE as i32, label.as_bytes(), const { &w::st(&BODY, SUB, ALERT_BG, Align::Left) });
            w::field(lcd, AR.3, W - 10 - AR.3, y, y + AR.1, y + AR.1 - 4 + LARGE as i32, v.as_bytes(), const { &w::st(&BODY, TEXT, ALERT_BG, Align::Left) });
        }
    }
    if app.dirty(R_HELP, Mix::new().h(&this.silenced).get()) {
        let (c, t): (u16, &[u8]) = if this.silenced { (SUB, "Tone off \u{b7} in the event log".as_bytes()) } else { (ferrite_ui::theme::ALERT_TONE, b"Tone sounding") };
        w::bell(lcd, 16, w::HINT_Y - 28 + LARGE as i32 * 2, c, ALERT_BG, this.silenced);
        w::field(lcd, 32, W - 44, w::HINT_Y - 32 + LARGE as i32 * 2, w::HINT_Y - 14 + 2 * LARGE as i32, w::HINT_Y - 18 + LARGE as i32 * 3, t, &w::st(&BODY, c, ALERT_BG, Align::Left));
    }
}

/// The rows (Issued, Until, From, Heard): the first's top, the step, the label's width, the value's left edge (the
/// RM-08's 16 px: 17 apart, ending over the tone's line above its 24 px hint bar; a wider label).
const AR: (i32, i32, i32, i32) = if LARGE { (118, 17, 66, 84) } else { (122, 16, 52, 70) };
