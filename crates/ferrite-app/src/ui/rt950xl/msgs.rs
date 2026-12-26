//! The msgs screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::msgs::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::{App, Screen};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The quick messages' heading (TEXT-7).
pub(crate) const QUICK_HEAD: &[u8] = b"On an empty message";

/// [`Compose`]'s drawing.
pub(super) fn render_compose(this: Compose, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let d = cx.store.data().draft();
    let me = this.resolved(cx.store);
    if me != this {
        app.screen = Screen::Compose(me);
        return me.render(app, lcd, cx);
    }
    app.page(lcd, 0u8);
    let pred = this.pred(app);
    let keys = app.text;
    let head = text_of(app, cx.store, this);
    let full = full_of(app, cx.store, this);
    let (word, matched, drop) = if pred && !keys.is_empty() { pending(keys.as_bytes(), head.as_bytes(), this) } else { (Buf::new(), true, 0) };
    // a phrase's short form shows in place of the words it replaces (TEXT-4)
    let text = Buf::<67>::from(&head.as_bytes()[..head.len() - drop]);
    let quick_list = pred && this.field == 1 && full.is_empty() && keys.is_empty() && !this.quick_edit_on() && this.list & WRITE == 0;
    let listed = quick_list || this.book_up(cx.store);
    if listed != (this.list & LISTED != 0) {
        app.screen = Screen::Compose(Compose { list: this.list & (SVC | WRITE) | listed as u8, ..this });
        if const { W > ferrite_ui::panel::H } {
            relayout(app, lcd); // landscape: a list up has a layout of its own
        }
    }
    // landscape: a list up takes the content area, under a shorter recipient box, in place of the strip
    let land_list = const { W > ferrite_ui::panel::H } && listed;
    let pending_tap = this.key != 0;
    // the recipient, or which quick message this is
    if app.dirty(R_TOP, Mix::new().h(&d.to).h(&this.field).h(&(pending_tap && this.field == 0)).h(&this.edit).get()) {
        if this.quick_edit_on() {
            ferrite_ui::canvas::banded(lcd, 0, 24, W, 60, BG, |lcd| {
                let mut b = Buf::<40>::new();
                if this.comment_on() {
                    b.push(b"Beacon comment"); // APRS-50
                } else if this.reply_on() {
                    b.push(b"Auto reply"); // APRS-57
                } else {
                    let _ = uwrite!(b, "Quick message {}", this.edit + 1);
                }
                lcd.text4(8, 36, b.as_bytes(), &BODY_B, TEXT, BG);
                let sub = if this.comment_on() {
                    "After every position report"
                } else if this.reply_on() {
                    "Sent to who messages you"
                } else {
                    "# in the list: back to factory"
                };
                // (on two lines where it needs them: "After every position report")
                w::wrap(lcd, 8, W - 16, 40, 84, 57, BODY_STEP, sub.as_bytes(), &BODY, SUB, BG);
            });
        } else {
            let (ty, th) = if land_list { LAND_TO } else { (24, 34) };
            field_box(lcd, ty, th, b"To", d.to.as_bytes(), this.field == 0, pending_tap && this.field == 0, "callsign-SSID".as_bytes());
        }
    }
    let (y, h) = if land_list { LAND_LIST } else { (86, BOX_H) };
    let ver = cx.store.data().version();
    if this.book_up(cx.store) {
        // APRS-38, DISP-28: the book is built only when the pick or the data changed, and only the rows that
        // changed repaint (it was rebuilt from flash and its whole box repainted on every pass and step).
        if app.dirty(R_LIST_GATE, Mix::new().h(&1u8).h(&this.quick).h(&ver).get()) {
            let b = crate::screens::contacts::Book::new(cx.store.data());
            book_rows(app, lcd, cx.store.data(), &b, this.quick as u16, y, h, ver);
        }
    } else {
        app.forget(R_LIST_GATE, 1); // the book draws whole when it comes back
        let focus = this.field == 1;
        let bg = if focus { focus_fill() } else { SURFACE };
        let key = Mix::new().h(&full).h(&this.tail).h(&word).h(&this.field).h(&(pending_tap && this.field == 1)).h(&quick_list).get();
        // DISP-28: the quick list's box once; its rows below, each when it changes.
        let boxed = app.dirty(R_LIST_BOX, if quick_list { Mix::new().h(&2u8).h(&this.field).get() } else { Mix::new().h(&9u8).h(&key).get() });
        let full_box = boxed || !quick_list;
        if app.dirty(R_ROW, key) || boxed {
            ferrite_ui::canvas::banded(lcd, 0, y, W, if full_box { h + 24 } else { 18 }, BG, |lcd| {
                let label = if quick_list {
                    "Quick messages".as_bytes()
                } else if this.comment_on() {
                    b"Comment".as_slice()
                } else {
                    b"Message".as_slice()
                };
                lcd.text4(8, y + 13, label, &BODY, SUB, BG);
                let mut c = Buf::<12>::new();
                let _ = uwrite!(c, "{}/{}", full.len() - drop + word.len(), this.max()); // TEXT-5, APRS-50
                let cw = text4_width(c.as_bytes(), &BODY);
                lcd.text4(W - 8 - cw, y + 13, c.as_bytes(), &BODY, SUB, BG);
                if !full_box {
                    return;
                }
                lcd.fill_r(8, y + 18, W - 16, h, 2, bg);
                lcd.frame_r(8, y + 18, W - 16, h, 2, if focus { BLUE } else { LINE });
                if !quick_list {
                    let mut all = Buf::<84>::from(text.as_bytes());
                    all.push(word.as_bytes());
                    let at = all.len();
                    all.push(&full.as_bytes()[head.len().min(full.len())..]);
                    wrap_in(lcd, 14, y + 22, W - 28, y + 18 + h - 4, all.as_bytes(), bg);
                    if focus {
                        let under = if !word.is_empty() { text4_width(word.as_bytes(), &BODY) } else if pending_tap { 7 } else { 0 };
                        caret(lcd, all.as_bytes(), at, 14, y + 22, W - 28, under, if matched { BLUE } else { AMBER });
                    }
                }
            });
        }
        if full_box {
            app.forget(R_LIST_ROW, LIST_VIS);
        }
        if quick_list {
            quick_rows(app, cx.store, lcd, y + 20, this.quick as usize, bg, ver);
        }
    }
    let callsign = cx.store.data().callsign();
    let marks = pred && this.field == 1 && keys.is_empty() && this.punct > 0;
    let strip = Mix::new().h(&pred).h(&this.field).h(&keys).h(&this.pick).h(&this.pcase).h(&this.case).h(&callsign);
    let strip = strip.h(&quick_list).h(&head).h(&(this.list & SVC)).h(&(marks, this.punct, full.is_empty()));
    if !land_list && app.dirty(R_NOTE, strip.get()) {
        let y = STRIP_Y;
        ferrite_ui::canvas::banded(lcd, 0, y, W, w::HINT_Y - y, BG, |lcd| {
            if pred && this.field == 1 && !keys.is_empty() {
                candidate_strip(lcd, y + 2, keys.as_bytes(), head.as_bytes(), this);
            } else if marks {
                mark_strip(lcd, y + 2, this.punct);
            } else {
                let mut b = Buf::<40>::new();
                if let (Some(k), 1) = (crate::screens::contacts::service(d.to.as_bytes()), this.field) {
                    // APRS-39: the service's format
                    let f = crate::screens::contacts::SERVICES[k].2;
                    let _ = uwrite!(b, "Format: {}", f);
                    // ("Format: " left out where the line would pass the margin: SMSGTE's "@number message")
                    let t = if text4_width(b.as_bytes(), &BODY) > W - 16 { f.as_bytes() } else { b.as_bytes() };
                    lcd.text4(8, y + 17, t, &BODY, AMBER, BG);
                    b.clear();
                } else if pred && this.field == 1 {
                    b.push(b"Typing: T9"); // TEXT-10
                } else {
                    let _ = uwrite!(b, "Typing: {}", ["abc", "ABC", "123"][this.case as usize % 3]);
                }
                if !b.is_empty() {
                    lcd.text4(8, y + 17, b.as_bytes(), &BODY, SUB, BG);
                }
            }
            match callsign {
                Some(c) if !this.quick_edit_on() => {
                    let mut f = Buf::<40>::new();
                    let _ = uwrite!(f, "From {}", Txt(c.as_bytes()));
                    lcd.text4(8, y + 41, w::fit(f.as_bytes(), &BODY, W - 16), &BODY, SUB, BG);
                }
                None if !this.quick_edit_on() => {
                    // (two lines: the keys' help then has one)
                    w::wrap(lcd, 8, W - 16, y + 25, y + 64, y + 41, BODY_STEP, "No callsign: set one to send".as_bytes(), &BODY, AMBER, BG);
                }
                _ => {}
            }
            // TEXT-11.1: how to write your own, and the keys the hint bar has no room for
            let help: &[u8] = if quick_list {
                b"* or a letter: write your own"
            } else if pred && this.field == 1 && full.is_empty() && !this.quick_edit_on() {
                b"Knob: the quick messages again"
            } else if pred && this.field == 1 && !keys.is_empty() {
                b"1 mark   hold a digit: digit"
            } else if pred && this.field == 1 {
                b"* space   hold a digit: digit"
            } else {
                b"1 . , ? ! ' / - @ : +   * space"
            };
            // (on two lines where it needs them)
            if callsign.is_none() && !this.quick_edit_on() {
                lcd.text4(8, y + 79, w::fixed(help, &BODY, W - 16), &BODY, DIM, BG);
            } else {
                w::wrap(lcd, 8, W - 16, y + 44, w::HINT_Y, y + 60, BODY_STEP, help, &BODY, DIM, BG);
            }
        });
    }
}

/// A message's page: its rows under the two-line top row, its text under them (the RM-08's 16 px top row is taller).
pub(super) const DETAIL_Y: i32 = if LARGE { 22 + w::TOP_DY + crate::screens::lists::ROW2_H + 2 } else { 58 }; // (under the message's header row)
pub(super) const TEXT_Y0: i32 = if LARGE { 110 } else { 100 };

pub(super) const TEXT_Y: i32 = if LARGE { 114 } else { 104 };

pub(super) const LIST_VIS: usize = if W > ferrite_ui::panel::H { ((LAND_LIST.1 - 6) / 19) as usize } else if BOX_H >= 25 { ((BOX_H - 6) / 19) as usize } else { 1 };

/// The address book on an empty recipient (APRS-38), in the message box's place: which group and where in it,
/// then six rows (group, callsign, and a name, age or what a service does), the highlighted one in blue.
#[allow(clippy::too_many_arguments)]
fn book_rows(app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data, b: &crate::screens::contacts::Book, sel: u16, y: i32, h: i32, ver: u32) {
    let n = b.len();
    let sel = sel.min(n - 1);
    let (g, from, len) = b.group(sel);
    if app.dirty(R_ROW, Mix::new().h(&3u8).h(&sel).h(&from).h(&len).h(&g).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y, W, 18, BG, |lcd| {
            let mut c = Buf::<20>::new();
            let _ = uwrite!(c, "{}/{} {}", sel - from + 1, len, crate::screens::contacts::GROUPS[g]);
            let cw = text4_width(c.as_bytes(), &BODY);
            // ("Address" alone beside the longest group and count: "12/14 Services")
            let head: &[u8] = if text4_width(b"Address book", &BODY) + 4 + cw <= W - 16 { b"Address book" } else { b"Address" };
            lcd.text4(8, y + 13, w::fixed(head, &BODY, W - 16 - 4 - cw), &BODY, SUB, BG);
            lcd.text4(W - 8 - cw, y + 13, c.as_bytes(), &BODY, SUB, BG);
        });
    }
    if app.dirty(R_LIST_BOX, Mix::new().h(&3u8).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y + 18, W, h + 6, BG, |lcd| {
            lcd.fill_r(8, y + 18, W - 16, h, 2, focus_fill());
            lcd.frame_r(8, y + 18, W - 16, h, 2, BLUE);
        });
        app.forget(R_LIST_ROW, LIST_VIS);
    }
    let vis = LIST_VIS as u16;
    let top = sel.saturating_sub(vis - 1).min(n.saturating_sub(vis));
    for k in 0..LIST_VIS {
        let i = top + k as u16;
        let on = i == sel;
        // (its age is in the key: a row that stays when the pick moves showed the old one)
        let row = (i < n).then(|| b.row(d, i)).flatten();
        let age = row.as_ref().map_or(0, |(_, _, sub)| Mix::new().h(sub).get());
        if !app.dirty(R_LIST_ROW + k, Mix::new().h(&i).h(&on).h(&ver).h(&(i < n)).h(&age).get()) {
            continue;
        }
        let ry = y + 22 + k as i32 * 19;
        let (fg, dim, rb) = if on { (BLUE_FG, BLUE_FG, BLUE) } else { (TEXT, SUB, focus_fill()) };
        ferrite_ui::canvas::banded(lcd, 10, ry, W - 20, 19, focus_fill(), |lcd| {
            let Some((g, call, sub)) = row else { return };
            if on {
                lcd.fill_r(10, ry, W - 20, 19, 1, BLUE);
            }
            lcd.text4(14, ry + 14, ["Saved", "Recent", "Heard", "Svc"][g].as_bytes(), &BODY, dim, rb);
            // (the call after the kind's column: "Recent" whole in the RM-08's 16 px)
            const CX: i32 = if LARGE { 84 } else { 64 };
            lcd.text4(CX, ry + 14, call.as_bytes(), &BODY_B, fg, rb);
            let cx = text4_width(call.as_bytes(), &BODY_B);
            let sw = text4_width(sub.as_bytes(), &BODY);
            if CX + cx + 8 + sw <= W - 14 {
                lcd.text4(W - 14 - sw, ry + 14, sub.as_bytes(), &BODY, dim, rb);
            }
        });
    }
}

/// A one-line field: label, a box with the value, a hint when empty.
fn field_box(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], v: &[u8], focus: bool, pending: bool, empty: &[u8]) {
    ferrite_ui::canvas::banded(lcd, 0, y, W, h + 26, BG, |lcd| {
        // (the RM-08's 16 px label: 4 px lower, its line box under the status bar)
        lcd.text4(8, y + 12 + 4 * LARGE as i32, label, &BODY, SUB, BG);
        let bg = if focus { focus_fill() } else { SURFACE };
        lcd.fill_r(8, y + 18, W - 16, h, 2, bg);
        lcd.frame_r(8, y + 18, W - 16, h, 2, if focus { BLUE } else { LINE });
        let base = y + 18 + h / 2 + 6;
        if v.is_empty() {
            lcd.text4(16, base, empty, &BODY, DIM, bg);
            if focus {
                lcd.fill(14, base - 13, 1, 16, BLUE);
            }
        } else {
            let wv = lcd.text4_rows(16, base + 1, v, &TITLE, TEXT, bg, y + 20, y + 17 + h); // inside the frame
            if focus {
                if pending {
                    let lw = text4_width(&v[v.len() - 1..], &TITLE);
                    lcd.fill(16 + wv - lw, base + 6, lw, 2, BLUE);
                } else {
                    lcd.fill(16 + wv + 2, base - 14, 1, 18, BLUE);
                }
            }
        }
    });
}

/// The message box's height: what is left between the recipient and the strip at the bottom (120 on the RT-950).
const BOX_H: i32 = STRIP_Y - 30 - 86;

/// The strip under the message box: four 16 px lines (what typing does or the candidates' chips, who it is from,
/// the keys' help on two).
const STRIP_Y: i32 = w::HINT_Y - 83;

const LAND_LIST: (i32, i32) = (LAND_TO.0 + LAND_TO.1 + 26, w::HINT_Y - 24 - (LAND_TO.0 + LAND_TO.1 + 26));

/// Landscape, the address book or the quick messages up (APRS-38, TEXT-6): the recipient's box shorter, at the
/// top (y, height; [`field_box`] clears 26 px more), and the list under it to the hint bar in the strip's place (its
/// heading's y, the box's height): six rows instead of one.
const LAND_TO: (i32, i32) = (w::SBAR_H + 2, 26);

/// Landscape: a list came up or went, so the content area is laid out afresh (as a new page is).
#[inline(always)]
fn relayout(app: &mut App, lcd: &mut impl Panel) {
    lcd.fill(0, w::SBAR_H, W, w::HINT_Y - w::SBAR_H, BG);
    app.drawn.hash[R_HINT + 1..R_PAGE].fill(0);
}
