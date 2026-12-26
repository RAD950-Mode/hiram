//! The editors' shared pieces' drawing on the RT-950 Pro (`ui-rt950`, the default UI): the slot line at the top of
//! an editor, upstream's (the other pieces are numbers alone: `geometry::forms`).

use crate::screens::forms::*;
use crate::chan::ChannelStore;
use crate::screens::shared::*;
use crate::screens::Cx;
use crate::slot::{band_name, chan_label, mode_chip};
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`App::editor_head`]'s drawing.
#[inline(always)]
pub(crate) fn editor_head(app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
    let a = app.active;
    let sl = app.slots[a as usize];
    let mut head = Buf::<32>::new();
    if sl.on_channel() {
        chan_label(sl.ch.map_or(0, |c| c.num), &mut head);
    } else {
        head.push("VFO \u{b7} ".as_bytes());
        head.push(band_name(sl.freq()).as_bytes());
    }
    let mut m = Buf::<16>::new();
    mode_chip(sl.cfg(), &mut m);
    let f = sl.freq();
    if app.dirty(R_TOP, Mix::new().h(&a).h(&head).h(&m).h(&f).get()) {
        w::badge(lcd, EH.3 - 18 - BADGE_DX, BADGE_Y, a, true, BG);
        w::field(lcd, EH.3 - 4, 4, EH.0, EH.1, EH.2, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
        // the frequency right after the head, whose width varies: "VFO · Airband" is 91 px (ferrite#144: a
        // fixed 66 cut it); "1300.000 00" still fits before the mode
        let fx = EH.3 + (text4_width(head.as_bytes(), &BODY) + 7).clamp(HC.0, HC.1) + HEAD_PAD;
        w::field(lcd, EH.3, fx - EH.3, EH.0, EH.1, EH.2, head.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        let mut fb = [0u8; 16];
        let n = ferrite_core::freq::format(f, &mut fb);
        w::field(lcd, fx, W - 40 - fx, EH.0, EH.1, EH.2, &fb[..n], const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        w::field(lcd, W - 40, 32, EH.0, EH.1, EH.2, m.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
        lcd.fill(0, 40, W, 1, LINE);
    }
}
