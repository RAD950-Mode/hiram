//! The msgs screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::msgs::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::{App, Screen};
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// The quick messages' heading (TEXT-7).
pub(crate) const QUICK_HEAD: &[u8] = b"Shown on an empty message";

/// [`Compose`]'s drawing.
#[inline(never)]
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
    }
    let pending_tap = this.key != 0;
    // the recipient, or which quick message this is
    if app.dirty(R_TOP, Mix::new().h(&d.to).h(&this.field).h(&(pending_tap && this.field == 0)).h(&this.edit).get()) {
        if this.quick_edit_on() {
            ferrite_ui::canvas::banded(lcd, 0, 24, 240, 60, BG, move |lcd| {
                let mut b = Buf::<40>::new();
                if this.comment_on() {
                    b.push(b"Beacon comment"); // APRS-50
                } else if this.reply_on() {
                    b.push(b"Auto reply"); // APRS-57
                } else {
                    let _ = uwrite!(b, "Quick message {}", this.edit + 1);
                }
                lcd.text4(8, 36, b.as_bytes(), &UI_12B, TEXT, BG);
                let sub = if this.comment_on() {
                    "After every position report"
                } else if this.reply_on() {
                    "Sent to who messages you"
                } else {
                    "# in the list: back to factory"
                };
                lcd.text4(8, 56, sub.as_bytes(), &UI_12, SUB, BG);
            });
        } else {
            field_box(lcd, 24, 34, b"To", d.to.as_bytes(), this.field == 0, pending_tap && this.field == 0, "callsign-SSID".as_bytes());
        }
    }
    let (y, h) = (86, 120);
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
            ferrite_ui::canvas::banded(lcd, 0, y, 240, if full_box { h + 24 } else { 18 }, BG, move |lcd| {
                let label = if quick_list {
                    "Quick messages".as_bytes()
                } else if this.comment_on() {
                    b"Comment".as_slice()
                } else {
                    b"Message".as_slice()
                };
                lcd.text4(8, y + 12, label, &UI_12, SUB, BG);
                let mut c = Buf::<12>::new();
                let _ = uwrite!(c, "{}/{}", full.len() - drop + word.len(), this.max()); // TEXT-5, APRS-50
                let cw = text4_width(c.as_bytes(), &UI_12);
                lcd.text4(232 - cw, y + 12, c.as_bytes(), &UI_12, SUB, BG);
                if !full_box {
                    return;
                }
                lcd.fill_r(8, y + 18, 224, h, 2, bg);
                lcd.frame_r(8, y + 18, 224, h, 2, if focus { BLUE } else { LINE });
                if !quick_list {
                    let mut all = Buf::<84>::from(text.as_bytes());
                    all.push(word.as_bytes());
                    let at = all.len();
                    all.push(&full.as_bytes()[head.len().min(full.len())..]);
                    wrap_in(lcd, 14, y + 22, 212, y + 18 + h - 4, all.as_bytes(), bg);
                    if focus {
                        let under = if !word.is_empty() { text4_width(word.as_bytes(), &UI_12) } else if pending_tap { 7 } else { 0 };
                        caret(lcd, all.as_bytes(), at, 14, y + 22, 212, under, if matched { BLUE } else { AMBER });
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
    if app.dirty(R_NOTE, strip.get()) {
        let y = 236;
        ferrite_ui::canvas::banded(lcd, 0, y, 240, 60, BG, move |lcd| {
            if pred && this.field == 1 && !keys.is_empty() {
                candidate_strip(lcd, y + 2, keys.as_bytes(), head.as_bytes(), this);
            } else if marks {
                mark_strip(lcd, y + 2, this.punct);
            } else {
                let mut b = Buf::<40>::new();
                if let (Some(k), 1) = (crate::screens::contacts::service(d.to.as_bytes()), this.field) {
                    // APRS-39: the service's format
                    let _ = uwrite!(b, "Format: {}", crate::screens::contacts::SERVICES[k].2);
                    lcd.text4(8, y + 13, b.as_bytes(), &UI_12, AMBER, BG);
                    b.clear();
                } else if pred && this.field == 1 {
                    b.push(b"Typing: T9"); // TEXT-10
                } else {
                    let _ = uwrite!(b, "Typing: {}", ["abc", "ABC", "123"][this.case as usize % 3]);
                }
                if !b.is_empty() {
                    lcd.text4(8, y + 13, b.as_bytes(), &UI_12, SUB, BG);
                }
            }
            match callsign {
                Some(c) if !this.quick_edit_on() => {
                    let mut f = Buf::<40>::new();
                    let _ = uwrite!(f, "From {}", Txt(c.as_bytes()));
                    lcd.text4(8, y + 37, f.as_bytes(), &UI_12, SUB, BG);
                }
                None if !this.quick_edit_on() => {
                    lcd.text4(8, y + 37, "No callsign: set one to send".as_bytes(), &UI_12, AMBER, BG);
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
            lcd.text4(8, y + 55, help, &UI_12, DIM, BG);
        });
    }
}

pub(super) const LIST_VIS: usize = 6;

/// The address book on an empty recipient (APRS-38), in the message box's place: which group and where in it,
/// then six rows (group, callsign, and a name, age or what a service does), the highlighted one in blue.
#[allow(clippy::too_many_arguments)]
fn book_rows(app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data, b: &crate::screens::contacts::Book, sel: u16, y: i32, h: i32, ver: u32) {
    let n = b.len();
    let sel = sel.min(n - 1);
    let (g, from, len) = b.group(sel);
    if app.dirty(R_ROW, Mix::new().h(&3u8).h(&sel).h(&from).h(&len).h(&g).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y, 240, 18, BG, move |lcd| {
            lcd.text4(8, y + 12, "Address book".as_bytes(), &UI_12, SUB, BG);
            let mut c = Buf::<20>::new();
            let _ = uwrite!(c, "{}/{} {}", sel - from + 1, len, crate::screens::contacts::GROUPS[g]);
            let cw = text4_width(c.as_bytes(), &UI_12);
            lcd.text4(232 - cw, y + 12, c.as_bytes(), &UI_12, SUB, BG);
        });
    }
    if app.dirty(R_LIST_BOX, Mix::new().h(&3u8).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y + 18, 240, h + 6, BG, move |lcd| {
            lcd.fill_r(8, y + 18, 224, h, 2, focus_fill());
            lcd.frame_r(8, y + 18, 224, h, 2, BLUE);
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
        ferrite_ui::canvas::banded(lcd, 10, ry, 220, 19, focus_fill(), move |lcd| {
            let Some((g, call, sub)) = row else { return };
            if on {
                lcd.fill_r(10, ry, 220, 19, 1, BLUE);
            }
            lcd.text4(14, ry + 14, ["Saved", "Recent", "Heard", "Svc"][g].as_bytes(), &UI_12, dim, rb);
            lcd.text4(64, ry + 14, call.as_bytes(), &UI_12B, fg, rb);
            let cx = text4_width(call.as_bytes(), &UI_12B);
            let sw = text4_width(sub.as_bytes(), &UI_12);
            if 64 + cx + 8 + sw <= 226 {
                lcd.text4(226 - sw, ry + 14, sub.as_bytes(), &UI_12, dim, rb);
            }
        });
    }
}

/// A one-line field: label, a box with the value, a hint when empty.
fn field_box(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], v: &[u8], focus: bool, pending: bool, empty: &[u8]) {
    ferrite_ui::canvas::banded(lcd, 0, y, 240, h + 26, BG, move |lcd| {
        lcd.text4(8, y + 12, label, &UI_12, SUB, BG);
        let bg = if focus { focus_fill() } else { SURFACE };
        lcd.fill_r(8, y + 18, 224, h, 2, bg);
        lcd.frame_r(8, y + 18, 224, h, 2, if focus { BLUE } else { LINE });
        let base = y + 18 + h / 2 + 6;
        if v.is_empty() {
            lcd.text4(16, base, empty, &UI_12, DIM, bg);
            if focus {
                lcd.fill(14, base - 13, 1, 16, BLUE);
            }
        } else {
            let wv = lcd.text4(16, base - 1, v, &UI_15B, TEXT, bg);
            if focus {
                if pending {
                    let lw = text4_width(&v[v.len() - 1..], &UI_15B);
                    lcd.fill(16 + wv - lw, base + 4, lw, 2, BLUE);
                } else {
                    lcd.fill(16 + wv + 2, base - 15, 1, 18, BLUE);
                }
            }
        }
    });
}

/// A message's page: its rows under the two-line top row, its text under them (the RM-08's 16 px top row is taller).
pub(super) const DETAIL_Y: i32 = 58; // (under the message's header row) pub(super) const TEXT_Y0: i32 = 100;

pub(super) const TEXT_Y: i32 = 104;

pub(super) const TEXT_Y0: i32 = 100;
