//! The confirm screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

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
                    // The frequency only when it fits whole: a cut-off number is worse than none.
                    let mut full = what;
                    full.push(" \u{b7} ".as_bytes());
                    full.push(w::freq3(c.rx).as_bytes());
                    if ferrite_ui::gfx::text4_width(full.as_bytes(), &BODY_B) <= W - 32 {
                        what = full;
                    }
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
        lcd.fill(0, w::SBAR_H + 1, W, w::HINT_Y - w::SBAR_H - 1, BG); // (21 on the RT-950)
        let col = if matches!(this.ask, Ask::ToneTx(_) | Ask::CopyToVfo) { TEXT } else { AMBER };
        // (from the top: the reset's list takes five lines, and all of it has to be read)
        w::field(lcd, 12, W - 24, 27, 45, 41, title.as_bytes(), &w::st(&BODY_B, col, BG, Align::Left));
        let mut y = 50;
        if !what.is_empty() {
            lcd.fill_r(8, y, W - 16, 30, 2, SURFACE);
            w::field(lcd, 12, W - 24, y + 6, y + 24, y + 20, what.as_bytes(), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Left) });
            y += 40;
        }
        if let Some(goes) = goes {
            w::field(lcd, 12, W - 24, y, y + 17, y + 13, b"Goes", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
            y += 18 + 17 * para(lcd, 12, y + 18, W - 24, 5, 17, crate::text::load(goes).as_bytes(), &BODY, TEXT, BG);
            y += 6;
        }
        w::field(lcd, 12, W - 24, y, y + 17, y + 13, b"Kept", const { &w::st(&BODY_B, SUB, BG, Align::Left) });
        para(lcd, 12, y + 18, W - 24, if w::SHORT { ((w::HINT_Y - y - 18) / 17).clamp(0, 4) } else { 4 }, 17, crate::text::load(kept).as_bytes(), &BODY, TEXT, BG);
    }
}
