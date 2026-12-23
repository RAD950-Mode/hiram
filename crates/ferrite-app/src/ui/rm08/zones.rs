//! The zones screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::zones::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::{BODY, LARGE};
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Zones`]'s drawing.
pub(super) fn render(this: Zones, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let store = cx.store;
    let data = store.data();
    app.page(lcd, this.edit().is_some());
    // what the page shows besides its state: the records, the fix (to ~100 m), the active slot's zone, the units
    // and "show hidden"
    let s = app.slot(app.active);
    let at = (app.active, s.on_channel().then_some(s.zone));
    let fix = here(store).map(|p| (p.lat / 10_000, p.lon / 10_000));
    if !app.gate((this, store.records_version(), fix, at, app.set.units, app.set.show_hidden, app.local)) {
        return;
    }
    let z = this.cur.sel;
    if let Some(row) = this.edit() {
        let c = data.zone_cfg(z);
        let mut r = Buf::<16>::new();
        let _ = uwrite!(r, "{} channels", store.zone_len(z));
        app.list_head(lcd, store.zone_name(z).unwrap_or_default().as_bytes(), r.as_bytes());
        for (i, (label, _)) in ROWS.iter().enumerate() {
            let mut v = Buf::<24>::new();
            value(store, z, &c, i, &mut v);
            let mut dv = Buf::<24>::new();
            value(store, z, &DEFAULT, i, &mut dv);
            if const { W > H } {
                app.land_row1(lcd, i, LIST_Y + ZE_H * i as i32, ZE_H, label.as_bytes(), v.as_bytes(), i > 0 && v != dv, i as u8 == row, false);
            } else {
                app.row1(lcd, i, label.as_bytes(), v.as_bytes(), i > 0 && v != dv, i as u8 == row, false);
            }
        }
        let mut p = Buf::<16>::new();
        let _ = uwrite!(p, "MENU 0 2 3");
        if const { W > H } {
            return app.land_help(lcd, LIST_Y, crate::screens::groups::Help::Note(Some(ROWS[row as usize].1)), p.as_bytes());
        }
        app.help_txt(lcd, w::HINT_Y - 38, 34, ROWS[row as usize].1, p.as_bytes());
        return;
    }
    let near = nearby(app, store);
    let s = this.settled(near.is_some());
    let (n, local) = list_n(app, store);
    let k = keep(store, local);
    app.list_head(lcd, head_text(store).as_bytes(), b"");
    let mut first = 0;
    if let Some(nr) = near {
        let mut place = Buf::<12>::new();
        place_text(nr.m, nr.deg, app.set.units, &mut place);
        if app.dirty(R_ROW, Mix::new().h(&1u8).h(&place).h(&s.on_nearby()).get()) {
            nearby_row(lcd, LIST_Y, place.as_bytes(), s.on_nearby(), app.cue());
        }
        first = 1;
    }
    let vis = zone_rows(near.is_some());
    let cur = s.cur.shown(n, vis, &k);
    let rows = cur.rows(n, vis, &k, |row, i| {
        let r = ZoneRow::of(app, store, zid(store, i));
        let sel = !s.on_nearby() && i == cur.sel;
        let at = first + row;
        if app.dirty(R_ROW + at, Mix::new().h(&2u8).h(&r).h(&sel).get()) {
            zone_row(lcd, LIST_Y + at as i32 * ZH, ZH, &r, sel, app.cue());
        }
    });
    for i in first + rows..ZROWS as usize {
        if app.dirty(R_ROW + i, 1) {
            lcd.fill(0, LIST_Y + i as i32 * ZH, ZW, ZH, BG);
        }
    }
    let more = cur.more(n, vis, rows, &k);
    if const { W > H } {
        // the cue at the list column's edge, not the screen's (the preview is there)
        if app.dirty(R_SCROLL, Mix::new().h(&more).h(&cur.top).h(&n).h(&first).get() | 1) {
            let (y, h) = (LIST_Y + first as i32 * ZH, vis as i32 * ZH);
            let c = w::Cue::new(y, h, cur.top as u32, vis as u32, n as u32);
            lcd.fill(ZW, y, 3, h, if more { LINE } else { BG });
            if more {
                lcd.fill(ZW, c.ty as i32, 3, c.th as i32, SUB);
            }
        }
    } else {
        app.scroll_cue(lcd, (first, vis as usize), LIST_Y + first as i32 * ZROW_H, vis as i32 * ZROW_H, more, cur.top as u32, vis as u32, n as u32);
    }
    if rows == 0 {
        app.empty(lcd, b"No zones", b"# makes one");
    } else {
        app.drawn.hash[R_NOTE] = 0;
    }
    let p = if s.on_nearby() {
        preview_nearby(app, store)
    } else if rows > 0 {
        preview_zone(app, store, zid(store, cur.sel))
    } else {
        Preview::default()
    };
    app.preview(lcd, &p);
}

/// A preview row's columns (CHAN-27): the name from 8 to its end, the place from its x, the frequency from its x to
/// 232; none overlaps, whatever the name's length (it is clipped) or the frequency's.
pub(crate) fn pv_columns(r: &PvRow, dist_col: bool) -> (&[u8], i32, i32) {
    if const { W > H } {
        return pv_columns_land(r);
    }
    let fw = text4_width(r.freq.as_bytes(), &BODY);
    let fx = W - 8 - fw.max(FREQ_W);
    let dx = if dist_col { fx - GAP - DIST_W } else { fx };
    (w::fit(r.name.as_bytes(), &BODY, dx - GAP - 8), dx, W - 8 - fw)
}

pub(crate) fn pv_row_draw(lcd: &mut impl Panel, y: i32, r: Option<&PvRow>, dist_col: bool) {
    if const { W > H } {
        return pv_row_land(lcd, y, r);
    }
    ferrite_ui::canvas::banded(lcd, 0, y, W, PV_ROW_H, SURFACE, |b| {
        b.fill(0, y, W, PV_ROW_H, SURFACE);
        let Some(r) = r else { return };
        let base = y + 13;
        let (name, dx, fx) = pv_columns(r, dist_col);
        b.text4_rows(8, base, name, &BODY, TEXT, SURFACE, y, y + PV_ROW_H);
        if dist_col && !r.place.is_empty() {
            let place = w::fit(r.place.as_bytes(), &BODY, fx - GAP - dx);
            b.text4_rows(dx, base, place, &BODY, GREEN, SURFACE, y, y + PV_ROW_H);
        }
        b.text4_rows(fx, base, r.freq.as_bytes(), &BODY, SUB, SURFACE, y, y + PV_ROW_H);
    });
}

/// [`pv_row_draw`] on a landscape screen: two lines in the preview's column.
#[inline(always)]
fn pv_row_land(lcd: &mut impl Panel, y: i32, r: Option<&PvRow>) {
    ferrite_ui::canvas::banded(lcd, PV_X, y, W - PV_X, PV_ROW_H, SURFACE, |b| {
        b.fill(PV_X, y, W - PV_X, PV_ROW_H, SURFACE);
        let Some(r) = r else { return };
        let (name, dx, fx) = pv_columns_land(r);
        // (the RM-08's 16 px lines: 19 apart)
        const L: (i32, i32, i32) = if LARGE { (15, 18, 33) } else { (13, 16, 28) };
        b.text4_rows(PV_X + 8, y + L.0, name, &BODY, TEXT, SURFACE, y, y + L.1);
        if !r.place.is_empty() {
            let place = w::fit(r.place.as_bytes(), &BODY, fx - GAP - dx);
            b.text4_rows(dx, y + L.2, place, &BODY, GREEN, SURFACE, y + L.1, y + PV_ROW_H);
        }
        b.text4_rows(fx, y + L.2, r.freq.as_bytes(), &BODY, SUB, SURFACE, y + L.1, y + PV_ROW_H);
    });
}

/// [`pv_columns`] on a landscape screen: the name on its own line across the column, then the place from its left
/// and the frequency against its right (the place clipped to what the frequency leaves).
#[inline(always)]
fn pv_columns_land(r: &PvRow) -> (&[u8], i32, i32) {
    let fw = text4_width(r.freq.as_bytes(), &BODY);
    (w::fit(r.name.as_bytes(), &BODY, PV_R - PV_X - 8), PV_X + 8, PV_R - fw)
}

/// The preview panel (CHAN-27): each part redrawn when it changed.
pub(crate) fn preview(this: &mut App, lcd: &mut impl Panel, p: &Preview) {
    if this.dirty(R_PV, Mix::new().h(&p.head).h(&p.state).get()) {
        // A filled band (decision 178): the list (BG) above it and the channels (SURFACE) under it can't be
        // mistaken for each other; a DIM rule on its top edge ends the list.
        ferrite_ui::canvas::banded(lcd, PV_X, PV_Y, W - PV_X, PV_HEAD_H, PV_BAND, |b| {
            b.fill(PV_X, PV_Y, W - PV_X, PV_HEAD_H, PV_BAND);
            b.fill(PV_X, PV_Y, W - PV_X, 2, DIM);
            // (the RM-08's narrower preview: the state fitted to what the zone's name leaves)
            let state = if LARGE { w::fit(p.state.as_bytes(), &BODY, W - 16 - PV_X - 50) } else { p.state.as_bytes() };
            let sw = text4_width(state, &BODY);
            b.text4_rows(W - 8 - sw, PV_Y + 16, state, &BODY, SUB, PV_BAND, PV_Y + 2, PV_Y + PV_HEAD_H);
            let name = w::fit(p.head.as_bytes(), &BODY_B, W - 8 - sw - 8 - 8 - PV_X);
            b.text4_rows(PV_X + 8, PV_Y + 16, name, &BODY_B, TEXT, PV_BAND, PV_Y + 2, PV_Y + PV_HEAD_H);
        });
    }
    let dist = p.dist_col();
    for (i, r) in p.rows.iter().enumerate() {
        if this.dirty(R_PV + 1 + i, Mix::new().h(&r).h(&dist).get()) {
            pv_row_draw(lcd, PV_Y + PV_HEAD_H + i as i32 * PV_ROW_H, r.as_ref(), dist);
        }
    }
    let fy = PV_Y + PV_HEAD_H + PV_ROWS as i32 * PV_ROW_H;
    if this.dirty(R_PV + 1 + PV_ROWS, Mix::new().h(&p.foot).get()) {
        ferrite_ui::canvas::banded(lcd, PV_X, fy, W - PV_X, w::HINT_Y - fy, SURFACE, |b| {
            b.fill(PV_X, fy, W - PV_X, w::HINT_Y - fy, SURFACE);
            if const { W > H } {
                // two lines in the column: "+N more", then the rest ("★ NAME", "nearest first")
                let f = p.foot.as_bytes();
                let cut = f.windows(4).position(|x| x == " \u{b7} ".as_bytes()).unwrap_or(f.len());
                let rest = f.get(cut + 4..).unwrap_or(&[]);
                b.text4_rows(PV_X + 8, fy + 13, w::fit(&f[..cut], &BODY, PV_R - PV_X - 8), &BODY, DIM, SURFACE, fy, fy + 15);
                b.text4_rows(PV_X + 8, fy + 28, w::fit(rest, &BODY, PV_R - PV_X - 8), &BODY, DIM, SURFACE, fy + 15, w::HINT_Y);
                return;
            }
            b.text4_rows(PV_X + 8, fy + 14, w::fit(p.foot.as_bytes(), &BODY, W - 16 - PV_X), &BODY, DIM, SURFACE, fy, w::HINT_Y);
        });
    }
}

