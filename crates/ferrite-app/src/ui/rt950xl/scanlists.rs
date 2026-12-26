//! The scan lists' drawing in Ferrite XL (`ui-rt950xl`): the RT-950's, the preset editor's help box three 16 px lines
//! under its seven rows, and the skip list's "this scan only" under its rows (beside the count it has no room).

use crate::screens::scanlists::*;
use crate::screens::Cx;
use crate::slot::{band_of, MODES, STEPS};
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// [`ScanLists`]'s drawing.
pub(super) fn render(this: ScanLists, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let store = cx.store;
    let data = store.data();
    // DISP-31: a preset gone while its page is up takes the rows with it
    let gone = matches!(this.page, Page::Edit(_)) && data.preset(this.cur.sel as u8).is_none();
    app.page(lcd, (matches!(this.page, Page::Edit(_)), this.page == Page::Skips, gone));
    if !app.gate((this, data.version())) {
        return;
    }
    match this.page {
        Page::Presets => {
            let n = data.presets() as u16;
            let mut l = Buf::<24>::new();
            let _ = uwrite!(l, "{} of {} presets", n, PRESETS_MAX);
            app.list_head(lcd, l.as_bytes(), b"MENU 0 1 4");
            let rows = this.cur.rows(n, ROWS2, &ALL, |row, i| {
                if let Some(p) = data.preset(i as u8) {
                    let (mut r, mut sub) = (Buf::<24>::new(), Buf::<40>::new());
                    range_text(&p, &mut r);
                    r.push(b" MHz");
                    let _ = uwrite!(sub, "{} \u{b7} {}{}", STEPS[p.step as usize % STEPS.len()].1, MODES[p.mode as usize % MODES.len()], if p.narrow { "" } else { " wide" });
                    let mut sk = Buf::<12>::new();
                    if p.skips > 0 {
                        let _ = uwrite!(sk, "{} skips", p.skips);
                    }
                    let r2 = Row2 { title: p.name.as_bytes(), right: r.as_bytes(), sub: sub.as_bytes(), sub_right: sk.as_bytes(), selected: i == this.cur.sel, ..Row2::default() };
                    app.row2(lcd, row, &r2);
                }
            });
            app.rows_end(lcd, rows, ROWS2, ROW2_H);
            app.list_cue(lcd, this.cur, n, ROWS2, ROW2_H, rows, &ALL);
            if n == 0 {
                app.empty(lcd, b"No range presets", b"# makes one");
            }
        }
        Page::Edit(row) => {
            let Some(p) = data.preset(this.cur.sel as u8) else {
                return app.empty(lcd, b"No such preset", b"MENU 0 1 4 lists them");
            };
            let mut r = Buf::<24>::new();
            range_text(&p, &mut r);
            r.push(b" MHz");
            app.list_head(lcd, p.name.as_bytes(), r.as_bytes());
            for (i, (label, _)) in ROWS.iter().enumerate() {
                let mut v = Buf::<24>::new();
                let mut f = Buf::<16>::new();
                match i {
                    0 => v.set(p.name.as_bytes()),
                    1 | 2 => {
                        mhz_text(if i == 1 { p.start } else { p.end }, &mut f);
                        let _ = uwrite!(v, "{} MHz", Txt(f.as_bytes()));
                    }
                    3 => v.set(STEPS[p.step as usize % STEPS.len()].1.as_bytes()),
                    4 => v.set(MODES[p.mode as usize % MODES.len()].as_bytes()),
                    5 => {
                        let _ = match p.resume {
                            0 => uwrite!(v, "Global"),
                            11 => uwrite!(v, "Carrier drop"),
                            12 => uwrite!(v, "Stop on hit"),
                            s => uwrite!(v, "After {} s", s),
                        };
                    }
                    _ => {
                        let _ = uwrite!(v, "{} of 48", p.skips);
                    }
                }
                app.row1(lcd, i, label.as_bytes(), v.as_bytes(), false, i as u8 == row, i == 6);
            }
            // The help, or why this range won't scan (SCAN-14).
            let text = if crosses_relay(&p) {
                txt!("Crosses 64 MHz: a scan of it is refused (SCAN-14)")
            } else if band_of(p.start) != band_of(p.end.saturating_sub(1)) {
                txt!("Spans more than one band")
            } else {
                ROWS[row as usize].1
            };
            const HELP_Y: i32 = LIST_Y + 7 * ROW1_H + 4;
            app.help_txt(lcd, HELP_Y, ferrite_ui::widgets::HINT_Y - 2 - HELP_Y, text, b"MENU 0 1 4");
        }
        Page::Skips => {
            let n = data.skips();
            let mut l = Buf::<24>::new();
            let _ = uwrite!(l, "{} skipped", n);
            app.list_head(lcd, l.as_bytes(), b"");
            if app.dirty(crate::screens::shared::R_HELP, 3) {
                const Y: i32 = LIST_Y + ROWS2 as i32 * ROW2_H + 2;
                ferrite_ui::widgets::field(lcd, 8, ferrite_ui::panel::W - 16, Y, Y + 22, Y + 18, b"this scan only", const { &ferrite_ui::widgets::st(&ferrite_ui::fonts::BODY, ferrite_ui::gfx::SUB, ferrite_ui::gfx::BG, ferrite_ui::gfx::Align::Left) });
            }
            let rows = this.cur.rows(n, ROWS2, &ALL, |row, i| {
                if let Some(f) = data.skip(i) {
                    let mut t = Buf::<16>::new();
                    mhz_text(f, &mut t);
                    // the channel on it, if one is stored
                    let ch = (0..store.count()).filter_map(|k| store.by_number(k)).find(|c| c.rx == f);
                    let mut sub = Buf::<40>::new();
                    match ch {
                        Some(c) => {
                            let mut l = Buf::<32>::new();
                            crate::slot::chan_label(c.num, &mut l);
                            let _ = uwrite!(sub, "{} \u{b7} ", Txt(l.as_bytes()));
                            sub.push(c.name());
                        }
                        None => sub.set(crate::slot::band_name(f).as_bytes()),
                    }
                    let r2 = Row2 { title: t.as_bytes(), right: b"MHz", sub: sub.as_bytes(), selected: i == this.cur.sel, ..Row2::default() };
                    app.row2(lcd, row, &r2);
                }
            });
            app.rows_end(lcd, rows, ROWS2, ROW2_H);
            app.list_cue(lcd, this.cur, n, ROWS2, ROW2_H, rows, &ALL);
            if n == 0 {
                app.empty(lcd, b"Nothing skipped", b"* on a hit skips it this scan");
            }
        }
    }
}
