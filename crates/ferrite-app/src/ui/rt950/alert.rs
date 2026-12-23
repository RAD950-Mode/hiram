//! The alert screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::alert::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Alert`]'s drawing.
pub(super) fn render(this: Alert, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let a = *app.alert_info;
    let on = this.silenced || (app.now / FLASH_MS).is_multiple_of(2);
    if app.dirty(R_FRAME, Mix::new().h(&on).get()) {
        let c = if on { RED } else { ALERT_BG };
        lcd.frame_r(4, 24, 232, 272, 3, c);
        lcd.frame_r(5, 25, 230, 270, 2, c);
    }
    if app.dirty(R_TOP, Mix::new().h(&a.kind).h(&a.event).h(&a.areas).get()) {
        lcd.fill_r(6, 26, 228, 268, 2, ALERT_BG);
        w::warn_icon(lcd, 16, 34, RED, ALERT_BG);
        lcd.text4(34, 45, KINDS[a.kind as usize % 3].as_bytes(), &UI_12B, RED, ALERT_BG);
        let ev: &[u8] = if a.event.is_empty() { b"Alert" } else { a.event.as_bytes() };
        w::wrap(lcd, 15, 210, 52, 96, 70, 21, ev, &UI_15B, TEXT, ALERT_BG);
        w::field(lcd, 15, 210, 98, 116, 112, a.areas.as_bytes(), const { &w::st(&UI_12B, TEXT, ALERT_BG, Align::Left) });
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
        let y = 122 + 16 * i as i32;
        if app.dirty(R_ROW + i, Mix::new().h(&v).get()) {
            w::field(lcd, 15, 52, y, y + 16, y + 12, label.as_bytes(), const { &w::st(&UI_12, SUB, ALERT_BG, Align::Left) });
            w::field(lcd, 70, 160, y, y + 16, y + 12, v.as_bytes(), const { &w::st(&UI_12, TEXT, ALERT_BG, Align::Left) });
        }
    }
    if app.dirty(R_HELP, Mix::new().h(&this.silenced).get()) {
        let (c, t): (u16, &[u8]) = if this.silenced { (SUB, "Tone off \u{b7} in the event log".as_bytes()) } else { (ferrite_ui::theme::ALERT_TONE, b"Tone sounding") };
        w::bell(lcd, 16, 272, c, ALERT_BG, this.silenced);
        w::field(lcd, 32, 196, 268, 286, 282, t, &w::st(&UI_12, c, ALERT_BG, Align::Left));
    }
}
