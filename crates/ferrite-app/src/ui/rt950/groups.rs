//! The menu groups' drawing on the RT-950 Pro (`ui-rt950`, the default UI): a group's numbered rows, the help note
//! and path under them; upstream's, moved here whole.

use crate::screens::groups::*;
use crate::chan::ChannelStore;
use crate::screens::Cx;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets::Row;

/// A group's rows, its help and its path.
pub(super) fn draw(this: Group, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    for i in 0..this.items().len() {
        let (name, v, dot, grey) = this.row(app, cx.dev, cx.store, i as u8);
        let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot, selected: i as u8 == this.row, grey };
        app.menu_row(lcd, i, 23 + 25 * i as i32, 25, &r);
    }
    let (path, help) = this.help(app);
    app.help_note(lcd, 252, 44, help, path.as_bytes());
}

/// For the tests: whether a greyed row shows its reason as its value while another row is picked (the RT-950's rows have room for it).
#[cfg(test)]
pub(crate) const REASON_ON_ROW: bool = true;
