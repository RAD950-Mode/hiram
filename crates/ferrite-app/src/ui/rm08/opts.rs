//! The opts screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::opts::*;
use crate::screens::nav::Dest;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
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
        let y = opts_help_y(all.len());
        if const { W > H } {
            // landscape: the help beside the rows
            match all[this.row as usize % all.len()].1 {
                Act::Open(Dest::AprsTraffic) if bad.0 > 0 => app.menu_help_text(lcd, ferrite_ui::widgets::SBAR_H, bad.2.as_bytes(), p.as_bytes(), b""),
                _ => app.menu_help(lcd, ferrite_ui::widgets::SBAR_H, crate::screens::groups::Help::Note(Some(help)), p.as_bytes(), b""),
            }
            return;
        }
        match all[this.row as usize % all.len()].1 {
            Act::Open(Dest::AprsTraffic) if bad.0 > 0 => {
                if app.dirty(crate::screens::shared::R_HELP, crate::screens::shared::Mix::new().h(&3u8).h(&bad.2).h(&p).get()) {
                    ferrite_ui::widgets::help_box(lcd, y, 46, bad.2.as_bytes(), p.as_bytes());
                }
            }
            _ => app.help_txt(lcd, y, 46, help, p.as_bytes()),
        }
    }
}

/// An options page's rows, the one style (MENU-25): numbered 1-n with their values, the selected one
/// highlighted, then "0 Full menu".
#[inline(never)]
pub(crate) fn options_page<'a>(app: &mut App, lcd: &mut impl Panel, rows: &mut dyn Iterator<Item = (&'a [u8], &'a [u8])>, sel: u8) {
    if const { W > H } {
        // the RM-08's menus: six rows, scrolling, "0 Full menu" the last
        let mut all: [(&[u8], &[u8]); 10] = [(b"", b""); 10];
        let mut n = 0;
        for r in rows.take(9) {
            all[n] = r;
            n += 1;
        }
        all[n] = (b"Full menu", b">");
        let last = n;
        app.menu_list(lcd, ferrite_ui::widgets::SBAR_H, crate::screens::land::M_ROWS, n + 1, sel as usize, |_, i| {
            (Some(if i == last { 0 } else { i as u8 + 1 }), crate::screens::land::nm(all[i].0), crate::screens::land::val(all[i].1), false, false)
        });
        return;
    }
    let mut n = 0;
    for (i, (name, value)) in rows.enumerate() {
        let r = Row { num: Some(i as u8 + 1), name, value, dot: false, selected: i as u8 == sel, grey: false };
        app.menu_row(lcd, i, 23 + OPTS_ROW_H * i as i32, OPTS_ROW_H, &r);
        n = i + 1;
    }
    let r = Row { num: Some(0), name: b"Full menu", value: b">", dot: false, selected: false, grey: false };
    app.menu_row(lcd, n, 23 + OPTS_ROW_H * n as i32, OPTS_ROW_H, &r);
}
