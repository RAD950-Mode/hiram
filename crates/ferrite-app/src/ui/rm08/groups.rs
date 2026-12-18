//! The menu groups' drawing on the RM-08 (`ui-rm08`): six rows, scrolling, the help and MENU number beside them;
//! Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::groups::*;
use crate::chan::ChannelStore;
use crate::screens::Cx;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets as w;

/// A group's rows (six, scrolling), its help and MENU number beside them.
pub(super) fn draw(this: Group, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    use crate::screens::land::{nm, val};
    let gone = app.menu_list(lcd, w::SBAR_H, crate::screens::land::M_ROWS, this.items().len(), this.row as usize, |app, i| {
        let (name, v, dot, grey) = this.row(app, cx.dev, cx.store, i as u8);
        (Some(i as u8 + 1), nm(name.as_bytes()), val(v.as_bytes()), dot, grey)
    });
    let (path, help) = this.help(app);
    app.menu_help(lcd, w::SBAR_H, help, path.as_bytes(), gone.as_bytes());
}

/// For the tests: whether a greyed row shows its reason as its value while another row is picked (the RM-08's: its start beside the name).
#[cfg(test)]
pub(crate) const REASON_ON_ROW: bool = true;
