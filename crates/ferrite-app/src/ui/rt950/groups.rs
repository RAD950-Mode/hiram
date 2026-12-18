//! The menu groups' drawing on the RT-950 Pro (`ui-rt950`, the default UI): a group's numbered rows, the help note
//! and path under them; upstream's, moved here whole.

use crate::screens::groups::*;
use crate::chan::ChannelStore;
use crate::screens::Cx;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets::Row;

/// Maximum rows visible above the help note (`23 + 25 * 9 = 248`, help at `252`).
const SHOWN: usize = 9;

/// A group's rows, its help and its path (scrolls cleanly when a group has more than [`SHOWN`] rows, e.g. Hiram Tools).
pub(super) fn draw(this: Group, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let n = this.items().len();
    let row = this.row as usize;
    let top = if n <= SHOWN {
        0
    } else {
        row.saturating_sub(SHOWN / 2).min(n - SHOWN)
    };
    for (k, i) in (top..n.min(top + SHOWN)).enumerate() {
        let (name, v, dot, grey) = this.row(app, cx.dev, cx.store, i as u8);
        let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot, selected: i as u8 == this.row, grey };
        app.menu_row(lcd, k, 23 + 25 * k as i32, 25, &r);
    }
    if n > SHOWN {
        app.scroll_cue(lcd, (0, SHOWN), 23, SHOWN as i32 * 25, true, top as u32, SHOWN as u32, n as u32);
    }
    let (path, help) = this.help(app);
    app.help_note(lcd, 252, 44, help, path.as_bytes());
}

/// For the tests: whether a greyed row shows its reason as its value while another row is picked (the RT-950's rows have room for it).
#[cfg(test)]
pub(crate) const REASON_ON_ROW: bool = true;
