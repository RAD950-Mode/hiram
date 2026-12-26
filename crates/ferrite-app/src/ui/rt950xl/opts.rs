//! The options pages' drawing in Ferrite XL (`ui-rt950xl`): the RT-950's rows, the help box under them reaching down
//! to the hint bar (the 16 px help needs its lines), the confirmation the lists' own (`layout_lists::confirm_box`).

use crate::screens::opts::*;
use crate::screens::nav::Dest;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::widgets as w;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::Row;

/// [`Options`]'s drawing.
pub(super) fn render(this: Options, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let all = rows(this.of);
    app.page(lcd, (this.of, this.confirm));
    let retries = retries_text(app.aprs_cfg().retries); // APRS-13.6: the row shows its value
    // APRS-59.10: the APRS list's Traffic row counts the packets dropped as malformed, its help says the last
    // one's reason
    let bad = malformed(this.of, cx.store.data());
    let right = |a: &Act| -> &[u8] {
        match a {
            Act::Open(Dest::AprsTraffic) if bad.0 > 0 => bad.1.as_bytes(),
            Act::Open(_) => b">",
            Act::Retries => retries.as_bytes(),
            _ => b"",
        }
    };
    options_page(app, lcd, &mut all.iter().map(|(l, a, _)| (l.as_bytes(), right(a))), this.row);
    let (label, _, help) = all[this.row as usize % all.len()];
    if this.confirm {
        let mut q = Buf::<32>::new();
        q.push(label.as_bytes());
        q.push(b"?");
        app.confirm_box_t(lcd, q.as_bytes(), help);
    } else {
        let mut p = Buf::<24>::new();
        p.set(title(this.of));
        p.push(b" MENU");
        // under the rows and "0 Full menu": six or seven rows push it down
        // under the rows and "0 Full menu", reaching down to the hint bar
        let y = (w::SBAR_H + row_h(all.len()) * (all.len() as i32 + 1) + 3).max(opts_help_y(5));
        let h = w::HINT_Y - 2 - y;
        match all[this.row as usize % all.len()].1 {
            Act::Open(Dest::AprsTraffic) if bad.0 > 0 => {
                if app.dirty(crate::screens::shared::R_HELP, crate::screens::shared::Mix::new().h(&3u8).h(&bad.2).h(&p).get()) {
                    w::help_box(lcd, y, h, bad.2.as_bytes(), p.as_bytes());
                }
            }
            _ => app.help_txt(lcd, y, h, help, p.as_bytes()),
        }
    }
}

/// An options page's rows, the one style (MENU-25): numbered 1-n with their values, the selected one
/// highlighted, then "0 Full menu".
#[inline(never)]
pub(crate) fn options_page<'a>(app: &mut App, lcd: &mut impl Panel, rows: &mut dyn ExactSizeIterator<Item = (&'a [u8], &'a [u8])>, sel: u8) {
    let h = row_h(rows.len());
    let mut n = 0;
    for (i, (name, value)) in rows.enumerate() {
        let r = Row { num: Some(i as u8 + 1), name, value, dot: false, selected: i as u8 == sel, grey: false };
        app.menu_row(lcd, i, w::SBAR_H + h * i as i32, h, &r);
        n = i + 1;
    }
    let r = Row { num: Some(0), name: b"Full menu", value: b">", dot: false, selected: false, grey: false };
    app.menu_row(lcd, n, w::SBAR_H + h * n as i32, h, &r);
}

/// The height of a page's `rows` rows and "0 Full menu": 22 px (the RT-950's 25), and 20 with nine (the APRS list), so
/// the help under them keeps its two lines and the page's path.
fn row_h(rows: usize) -> i32 {
    if rows > 8 { 20 } else { 22 }
}
