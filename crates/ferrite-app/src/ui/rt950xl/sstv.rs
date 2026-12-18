//! The sstv screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::sstv::*;
use ferrite_ui::fonts::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`Sstv`]'s drawing.
pub(super) fn render(this: Sstv, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let st = cx.store;
    if let Some(t) = app.sstv.tx {
        return Sstv::render_tx(app, lcd, st, t);
    }
    // the picture: all of it when the view or its picture changed (about 30 ms), else a received picture's
    // newest rows as they come
    // SSTV-3.2: the lines the picture has are in the key too, should they change under the same view (a header
    // finished later than `ended` covers)
    let (avail, total) = Sstv::avail(app, st);
    let key = Mix::new().h(&app.sstv.view).h(&app.sstv.ver).h(&total).get();
    let height = (total as i32 * SCALE.0 / SCALE.1).min(if ferrite_ui::fonts::LARGE { w::HINT_Y - TOP } else { H }); // (the RM-08: its last rows under the hint bar)
    let target = (avail as i32 * SCALE.0 / SCALE.1).min(height);
    if app.dirty(R_FRAME, key) {
        ferrite_ui::canvas::banded(lcd, 0, TOP, PIC_BW, target, BG, |b| Sstv::draw_rows(app, b, st, 0, target));
        // what a shorter picture (or none) leaves, cleared
        if height < H || target < height {
            let top = if total == 0 { 0 } else { target };
            // (the RM-08's: to its hint bar, not over it)
            let hh = if ferrite_ui::fonts::LARGE { (w::HINT_Y - TOP - top).min(H - top) } else { H - top };
            ferrite_ui::canvas::banded(lcd, 0, TOP + top, PIC_BW, hh, BG, |lcd| {
                if total == 0 {
                    w::field(lcd, 8, PIC_BW - 16, TOP + 80, TOP + 104, TOP + 97, b"No picture", const { &w::st(&BODY, DIM, BG, Align::Center) });
                }
            });
        }
        app.dirty(R_HEAD, Mix::new().h(&key).h(&avail).get());
    } else if app.dirty(R_HEAD, Mix::new().h(&key).h(&avail).get()) {
        let from = ((avail as i32 - RECENT).max(0) * SCALE.0 / SCALE.1).min(target);
        ferrite_ui::canvas::banded(lcd, 0, TOP + from, PIC_BW, target - from, BG, |b| Sstv::draw_rows(app, b, st, from, target));
    }
    let (mut l1, mut l2, mut l3) = (Buf::<40>::new(), Buf::<40>::new(), Buf::<40>::new());
    Sstv::info(app, st, this.send, &mut l1, &mut l2, &mut l3);
    if w::SHORT {
        return info_short(app, lcd, [&l1, &l2, &l3], this.send.is_some());
    }
    // under the picture: the first line bold, the others on two lines each where they need them
    let y0 = TOP + H + 3;
    if app.dirty(R_INFO, Mix::new().h(&l1).h(&this.send.is_some()).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y0, W, 20, BG, |lcd| {
            w::field(lcd, 8, W - 16, y0, y0 + 20, y0 + 16, w::fit(l1.as_bytes(), &BODY_B, W - 16), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        });
    }
    for (k, (l, c, r)) in [(&l2, SUB, R_SUB), (&l3, DIM, R_NOTE)].into_iter().enumerate() {
        let y = y0 + 20 + 2 * BODY_STEP * k as i32;
        if app.dirty(r, Mix::new().h(l).get()) {
            ferrite_ui::canvas::banded(lcd, 0, y, W, 2 * BODY_STEP, BG, |lcd| {
                w::wrap(lcd, 8, W - 16, y, y + 2 * BODY_STEP, y + BODY_ASC - 1, BODY_STEP, l.as_bytes(), &BODY, c, BG);
            });
        }
    }
}

/// (On the short screen the picture at the left, what it is in a column beside it: [`SIDE_X`].)
pub(crate) const PIC_X: i32 = if w::SHORT { 0 } else { (W - PIC_W) / 2 };

/// The picture's band: the screen's width, or the picture's on the short screen.
const PIC_BW: i32 = if w::SHORT { PIC_W } else { W };

pub(crate) const TX_X: i32 = if w::SHORT { 8 } else { (W - TX_W) / 2 };

/// The picture's scale: two thirds (213 x 170), so the 16 px lines under it have room for two lines each.
pub(crate) const SCALE: (i32, i32) = (2, 3);

const SIDE_X: i32 = PIC_W + 4;
/// The three lines beside the picture: each one's top and lines, the title's three, the others' four.
const SIDE: [(i32, i32); 3] = [(TOP + 2, 3), (TOP + 54, 4), (TOP + 122, 4)];

/// The three lines on the short screen: beside the picture, each on up to three lines.
#[inline(always)]
fn info_short(app: &mut App, lcd: &mut impl Panel, l: [&Buf<40>; 3], send: bool) {
    for (i, (l, f, c)) in [(l[0], &BODY_B, TEXT), (l[1], &BODY, SUB), (l[2], &BODY, DIM)].into_iter().enumerate() {
        let key = if i == 0 { Mix::new().h(l).h(&send).get() } else { Mix::new().h(l).get() };
        if app.dirty([R_INFO, R_SUB, R_NOTE][i], key) {
            let (y, n) = SIDE[i];
            ferrite_ui::canvas::banded(lcd, SIDE_X, y, W - SIDE_X, 16 * n + 2, BG, |lcd| {
                crate::screens::parts::wrap(lcd, SIDE_X, W - 8 - SIDE_X, y + 14, 16, n, l.as_bytes(), f, c, BG);
            });
        }
    }
}

/// SSTV-5.5: the screen while a picture goes out: the picture small, the mode with the slot and power, the TX
/// frequency large, a progress bar, the line and the time left (TEXT, not dimmed).
pub(crate) fn render_tx(app: &mut App, lcd: &mut impl Panel, st: &impl ChannelStore, t: crate::sstv::Tx) {
    let (_, total) = Sstv::avail(app, st);
    let height = (total as i32 / 2).min(TX_H);
    if app.dirty(R_FRAME, Mix::new().h(&0x55u8).h(&app.sstv.view).h(&app.sstv.ver).h(&total).get()) {
        // (on the short screen only the picture's rows: the progress is under it, the title beside it)
        ferrite_ui::canvas::banded(lcd, 0, TOP, if w::SHORT { TX_X + TX_W } else { W }, if w::SHORT { TX_H } else { w::HINT_Y - 4 - TOP }, BG, |b| Sstv::draw_small(app, b, st, 0, height));
        app.dirty(R_HEAD, 0);
    }
    let f = app.tuned_freq(app.active);
    let mut pw = Buf::<16>::new();
    app.item_text(Item::Power, false, &mut pw);
    let mut side = Buf::<24>::new();
    let _ = ufmt::uwrite!(side, "{} \u{b7} {}", ["A", "B", "C"][app.active as usize % 3], Bytes(pw.as_bytes()));
    let mut title = Buf::<40>::new();
    let _ = ufmt::uwrite!(title, "Sending {}", sstv::mode_name(t.vis));
    if w::SHORT && app.dirty(R_INFO, Mix::new().h(&0x55u8).h(&title).h(&f).h(&side).get()) {
        tx_info_short(lcd, &title, &side, f);
    }
    if !w::SHORT && app.dirty(R_INFO, Mix::new().h(&0x55u8).h(&title).h(&f).h(&side).get()) {
        ferrite_ui::canvas::banded(lcd, 0, TOP + TX_H + 4, W, 62, BG, |lcd| {
            let y = TOP + TX_H + 4;
            lcd.text4(8, y + 18, title.as_bytes(), &TITLE, TEXT, BG);
            let sw = text4_width(side.as_bytes(), &BODY);
            lcd.text4(W - 8 - sw, y + 17, side.as_bytes(), &BODY, SUB, BG);
            w::freq(lcd, 8, W - 8, y + 54, f, &DIG_28, &DIG_17, TEXT, SUB, BG);
        });
    }
    let frames = ferrite_core::usstv::Mode::by_vis(t.vis).map_or(1, |m| m.frames).max(1);
    let line = (app.sstv.frame + 1).min(frames);
    let left = mode_secs(t.vis).saturating_sub(app.now.wrapping_sub(t.at_ms) / 1000);
    if app.dirty(R_SUB, Mix::new().h(&line).h(&frames).h(&left).get()) {
        let y = if w::SHORT { TOP + TX_H + 8 } else { TOP + TX_H + 70 };
        ferrite_ui::canvas::banded(lcd, 0, y, W, 40, BG, |lcd| {
            lcd.fill_r(8, y + 2, W - 16, 8, 4, LINE);
            let wd = ((W - 16) * line as i32 / frames as i32).clamp(8, W - 16);
            lcd.fill_r(8, y + 2, wd, 8, 4, BLUE);
            let mut a = Buf::<24>::new();
            let _ = ufmt::uwrite!(a, "Line {} of {}", line, frames);
            lcd.text4(8, y + 30, a.as_bytes(), &BODY, TEXT, BG);
            let mut b = Buf::<16>::new();
            let _ = ufmt::uwrite!(b, "{}:{}{} left", left / 60, if left % 60 < 10 { "0" } else { "" }, left % 60);
            let bw = text4_width(b.as_bytes(), &BODY);
            lcd.text4(W - 8 - bw, y + 30, b.as_bytes(), &BODY, TEXT, BG);
        });
    }
}

/// A picture going out, on the short screen: beside the picture the title over the slot and power, the frequency.
/// (The short-screen parts are functions of their own, so the RT-950's build of the screen stays as it was.)
#[inline(always)]
fn tx_info_short(lcd: &mut impl Panel, title: &Buf<40>, side: &Buf<24>, f: ferrite_core::freq::Freq10) {
    const X: i32 = TX_X + TX_W + 8;
    ferrite_ui::canvas::banded(lcd, X, TOP, W - X, TX_H, BG, |lcd| {
        crate::screens::parts::wrap(lcd, X, W - 8 - X, TOP + 18, 18, 2, title.as_bytes(), &TITLE, TEXT, BG);
        lcd.text4(X, TOP + 62, side.as_bytes(), &BODY, SUB, BG);
        w::freq(lcd, X, W - 8, TOP + 100, f, &DIG_28, &DIG_17, TEXT, SUB, BG);
    });
}
