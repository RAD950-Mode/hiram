//! The menu groups' drawing in Ferrite XL (`ui-rt950xl`): a group's numbered rows 22 px apart (as quick settings'),
//! as many as leave the help note under them four lines of the 16 px text; the rows scroll.

use crate::screens::groups::*;
use crate::chan::ChannelStore;
use crate::screens::Cx;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets as w;
use ferrite_ui::widgets::Row;

/// A group's rows, its help and its path.
pub(super) fn draw(this: Group, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let mut gone = ferrite_ui::text::Buf::<24>::new();
    let n = this.items().len();
    let top = crate::screens::xl::menu_top(this.row as usize, n, SHOWN);
    for (k, i) in (top..n.min(top + SHOWN)).enumerate() {
        let (name, v, dot, grey) = this.row(app, cx.dev, cx.store, i as u8);
        if i as u8 == this.row && !grey && !fits(name.as_bytes(), v.as_bytes()) {
            gone.set(v.as_bytes());
        }
        let r = Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot, selected: i as u8 == this.row, grey };
        app.menu_row(lcd, k, ROWS_Y + 22 * k as i32, 22, &r);
    }
    // DISP-24: the cue at the right when rows are out of sight
    app.scroll_cue(lcd, (0, SHOWN), ROWS_Y, SHOWN as i32 * 22, n > SHOWN, top as u32, SHOWN as u32, n as u32);
    let (path, help) = this.help(app);
    let h = w::HINT_Y - 2 - HELP_Y;
    if gone.is_empty() {
        app.help_note(lcd, HELP_Y, h, help, path.as_bytes());
    } else {
        // the picked row's value its row had no room for ("Not installed"), first, as the More menu's
        let mut t = ferrite_ui::text::Buf::<160>::new();
        t.set(gone.as_bytes());
        t.push(" \u{b7} ".as_bytes());
        t.push(help.load().as_bytes());
        app.help_box(lcd, HELP_Y, h, t.as_bytes(), path.as_bytes());
    }
}

/// Whether a menu row shows `value` beside `name` (`widgets::list_row`'s 16 px rule).
fn fits(name: &[u8], value: &[u8]) -> bool {
    use ferrite_ui::fonts::MENU;
    use ferrite_ui::gfx::text4_width;
    value.is_empty() || 25 + text4_width(name, &MENU) + 8 + text4_width(value, &MENU) <= ferrite_ui::panel::W - 8
}

/// The rows' top (under the status bar), how many show (they scroll), and the help box's top: what the rows leave
/// above the hint bar, five lines or more.
const ROWS_Y: i32 = w::SBAR_H;
const SHOWN: usize = ((w::HINT_Y - 2 - crate::screens::xl::HELP_H - 2 - ROWS_Y) / 22) as usize;
const HELP_Y: i32 = ROWS_Y + SHOWN as i32 * 22 + 2;

/// For the tests: whether a greyed row shows its reason as its value while another row is picked (Ferrite XL's 16 px rows have no room beside the name: the help says it when the row is picked).
#[cfg(test)]
pub(crate) const REASON_ON_ROW: bool = false;
