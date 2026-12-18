//! The editors' shared pieces' drawing in Ferrite XL (`ui-rt950xl`): the slot line at the top of an editor, in the
//! 16 px text (`screens::xl::slot_line`: the frequency first, the slot's head in the room left).

use crate::chan::ChannelStore;
use crate::screens::shared::*;
use crate::screens::Cx;
use crate::slot::{band_name, chan_label, mode_chip};
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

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
        crate::screens::xl::slot_line(lcd, a, head.as_bytes(), f, m.as_bytes());
    }
}
