//! The location codes' drawing in Ferrite XL (`ui-rt950xl`): the RT-950's, its eight rows 22 px apart so three lines
//! of help fit under them.

use crate::screens::samecodes::*;
use crate::settings::SAME_CODES;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

/// [`SameCodes`]'s drawing.
pub(super) fn render(this: SameCodes, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, app.set.wx_region());
    if !app.set.wx_region() {
        app.list_head(lcd, b"Location codes", b"");
        app.empty(lcd, b"US and Canada only", b"SAME alerts aren't sent here");
        return;
    }
    let used = app.set.same_codes.iter().filter(|&&c| c != 0).count();
    let mut r = Buf::<16>::new();
    let _ = uwrite!(r, "{} of {}", used, SAME_CODES);
    let left: &[u8] = if app.set.region == 2 { b"CLC codes" } else { b"FIPS codes" };
    app.list_head(lcd, left, r.as_bytes());
    for k in 0..SAME_CODES {
        let mut name = Buf::<8>::new();
        let _ = uwrite!(name, "{}", k + 1);
        let mut v = Buf::<16>::new();
        let sel = k == this.cur as usize;
        if sel && this.edit {
            for j in 0..DIGITS {
                v.push(&[if j < this.n { b'0' + this.digit(j) } else { b'_' }]);
            }
        } else {
            match app.set.same_codes[k] {
                0 => v.set(b"-"),
                c => {
                    let _ = uwrite!(v, "{}", Zero(c, 6));
                }
            }
        }
        let r = ferrite_ui::widgets::Row { num: None, name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: sel, grey: false };
        app.list_row(lcd, k, crate::screens::lists::LIST_Y + ROW * k as i32, ROW, &r);
    }
    let help = if used == 0 {
        txt!("None set: every warning shows. Six digits each.")
    } else {
        txt!("A warning shows when one of its areas is here.")
    };
    const HY: i32 = crate::screens::lists::LIST_Y + SAME_CODES as i32 * ROW + 2;
    app.help_txt(lcd, HY, ferrite_ui::widgets::HINT_Y - 2 - HY, help, b"MENU 0 4 5 2");
}

/// The rows' pitch: the menus' 22 px.
const ROW: i32 = 22;
