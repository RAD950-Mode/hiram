//! The confirm screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text, the title on two
//! lines where it needs them, the lines 18 px apart so the longest (Reset's) fit above the hint bar.

use crate::screens::confirm::*;
use crate::screens::forms::para;
use crate::screens::Cx;
use crate::slot::{chan_label, tone_text};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`Confirm`]'s drawing.
pub(super) fn render(this: Confirm, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (mut title, goes, kept, _) = words(this.ask);
    if this.since != 0 {
        title = ["Resetting in 3 s", "Resetting in 2 s", "Resetting in 1 s"][(app.now.wrapping_sub(this.since) / 1000).min(2) as usize];
    }
    // What it names: the channel (the one to delete, or the active slot's for the copy), the zone, the tone.
    let mut what = Buf::<40>::new();
    let chan = match this.ask {
        Ask::DeleteChannel(n) => Some(n),
        Ask::CopyToVfo => app.slot(app.active).ch.filter(|_| app.slot(app.active).on_channel()).map(|c| c.num),
        _ => None,
    };
    match this.ask {
        Ask::DeleteChannel(_) | Ask::CopyToVfo => {
            if let Some(n) = chan {
                let mut l = Buf::<32>::new();
                chan_label(n, &mut l);
                what.push(l.as_bytes());
                if let Some(c) = cx.store.get(n) {
                    what.push(" \u{b7} ".as_bytes());
                    what.push(c.name());
                    // the frequency too: the box takes a second line for it where it needs one
                    what.push(" \u{b7} ".as_bytes());
                    what.push(w::freq3(c.rx).as_bytes());
                }
            }
        }
        Ask::DeleteZone(z) => {
            what.set(cx.store.zone_label(z, b"?", b"?").as_bytes());
            let _ = ufmt::uwrite!(what, " \u{b7} {} channels", cx.store.zone_len(z));
        }
        Ask::DeletePreset(i) => what.set(cx.store.data().preset(i).map_or(Buf::<12>::new(), |p| p.name).as_bytes()),
        Ask::ToneTx(t) => {
            let mut b = Buf::<16>::new();
            tone_text(t, &mut b);
            what.set(b.as_bytes());
        }
        Ask::Reset { .. } | Ask::AcceptCal | Ask::ClearSkips | Ask::ClearRecent => {}
    }
    if app.dirty(R_TOP, Mix::new().h(&this.ask).h(&what).h(&title).get()) {
        lcd.fill(0, w::SBAR_H, W, w::HINT_Y - w::SBAR_H, BG);
        let col = if matches!(this.ask, Ask::ToneTx(_) | Ask::CopyToVfo) { TEXT } else { AMBER };
        const X: i32 = 12;
        const WD: i32 = W - 24;
        const STEP: i32 = 18;
        let top = w::SBAR_H + 8;
        let n = w::wrap(lcd, X, WD, top, top + 2 * BODY_STEP, top + BODY_ASC, BODY_STEP, title.as_bytes(), &BODY_B, col, BG);
        let mut y = top + BODY_STEP * n + 6;
        if !what.is_empty() {
            let n = crate::screens::xl::word_lines(what.as_bytes(), &BODY_B, W - 32).unwrap_or(2).clamp(1, 2);
            let h = 12 + BODY_STEP * n;
            lcd.fill_r(8, y, W - 16, h, 2, SURFACE);
            w::wrap(lcd, 16, W - 32, y + 4, y + h - 2, y + 4 + BODY_ASC, BODY_STEP, what.as_bytes(), &BODY_B, TEXT, SURFACE);
            y += h + 6;
        }
        if let Some(goes) = goes {
            w::field(lcd, X, WD, y, y + STEP, y + 15, b"Goes", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
            y += STEP + STEP * para(lcd, X, y + STEP, WD, 8, STEP, crate::text::load(goes).as_bytes(), &BODY, TEXT, BG);
            y += 4;
        }
        w::field(lcd, X, WD, y, y + STEP, y + 15, b"Kept", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
        let room = (w::HINT_Y - 2 - (y + STEP)) / STEP;
        para(lcd, X, y + STEP, WD, room, STEP, crate::text::load(kept).as_bytes(), &BODY, TEXT, BG);
    }
}
