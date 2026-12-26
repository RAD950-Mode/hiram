//! The zones screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's list and preview in the 16 px text, seven
//! 22 px rows and two previewed channels (`geometry::zones`).

use crate::screens::zones::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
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
            // the eight rows 22 px apart (the menus' pitch), so three lines of help fit under them
            let r = w::Row { num: None, name: label.as_bytes(), value: v.as_bytes(), dot: i > 0 && v != dv, selected: i as u8 == row, grey: false };
            app.list_row(lcd, i, crate::screens::lists::LIST_Y + ED_ROW * i as i32, ED_ROW, &r);
        }
        let mut p = Buf::<16>::new();
        let _ = uwrite!(p, "MENU 0 2 3");
        const HY: i32 = crate::screens::lists::LIST_Y + 8 * ED_ROW + 2;
        app.help_txt(lcd, HY, w::HINT_Y - 2 - HY, ROWS[row as usize].1, p.as_bytes());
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
            lcd.fill(0, LIST_Y + i as i32 * ZH, W, ZH, BG);
        }
    }
    let more = cur.more(n, vis, rows, &k);
    app.scroll_cue(lcd, (first, vis as usize), LIST_Y + first as i32 * ZH, vis as i32 * ZH, more, cur.top as u32, vis as u32, n as u32);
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
    let fw = text4_width(r.freq.as_bytes(), &BODY);
    if dist_col && text4_width(r.name.as_bytes(), &BODY) > W - 8 - fw.max(FREQ_W) - 2 * GAP - DIST_W - 8 {
        // the whole name and where it is, without the frequency ("Nort" was "North hill")
        let dx = W - 8 - text4_width(r.place.as_bytes(), &BODY);
        return (w::fit_name(r.name.as_bytes(), &BODY, dx - GAP - 8), dx, W);
    }
    let fx = W - 8 - fw.max(FREQ_W);
    let dx = if dist_col { fx - GAP - DIST_W } else { fx };
    (w::fit_name(r.name.as_bytes(), &BODY, dx - GAP - 8), dx, W - 8 - fw)
}

pub(crate) fn pv_row_draw(lcd: &mut impl Panel, y: i32, r: Option<&PvRow>, dist_col: bool) {
    ferrite_ui::canvas::banded(lcd, 0, y, W, PV_ROW_H, SURFACE, |b| {
        b.fill(0, y, W, PV_ROW_H, SURFACE);
        let Some(r) = r else { return };
        let base = y + PV_ROW_H / 2 + BODY_MID;
        let (name, dx, fx) = pv_columns(r, dist_col);
        b.text4_rows(8, base, name, &BODY, TEXT, SURFACE, y, y + PV_ROW_H);
        if dist_col && !r.place.is_empty() {
            let place = w::fit_name(r.place.as_bytes(), &BODY, fx.min(W - 8 + GAP) - GAP - dx);
            b.text4_rows(dx, base, place, &BODY, GREEN, SURFACE, y, y + PV_ROW_H);
        }
        if fx < W {
            b.text4_rows(fx, base, r.freq.as_bytes(), &BODY, SUB, SURFACE, y, y + PV_ROW_H);
        }
    });
}

/// The preview panel (CHAN-27): each part redrawn when it changed.
pub(crate) fn preview(this: &mut App, lcd: &mut impl Panel, p: &Preview) {
    if this.dirty(R_PV, Mix::new().h(&p.head).h(&p.state).get()) {
        // A filled band (decision 178): the list (BG) above it and the channels (SURFACE) under it can't be
        // mistaken for each other; a DIM rule on its top edge ends the list.
        ferrite_ui::canvas::banded(lcd, 0, PV_Y, W, PV_HEAD_H, PV_BAND, |b| {
            b.fill(0, PV_Y, W, PV_HEAD_H, PV_BAND);
            b.fill(0, PV_Y, W, 2, DIM);
            // the zone's name first, then as many of the state's parts as fit beside it (to the band's last row but
            // one: night red outlines the band)
            let nw = text4_width(p.head.as_bytes(), &BODY_B).min(W / 2);
            let state = w::fit_name(p.state.as_bytes(), &BODY, W - 32 - nw);
            let sw = text4_width(state, &BODY);
            b.text4_rows(W - 8 - sw, PV_Y + 15, state, &BODY, SUB, PV_BAND, PV_Y + 2, PV_Y + PV_HEAD_H - 1);
            let name = w::fit_name(p.head.as_bytes(), &BODY_B, W - 8 - sw - 8 - 8);
            b.text4_rows(8, PV_Y + 15, name, &BODY_B, TEXT, PV_BAND, PV_Y + 2, PV_Y + PV_HEAD_H - 1);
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
        ferrite_ui::canvas::banded(lcd, 0, fy, W, w::HINT_Y - fy, SURFACE, |b| {
            b.fill(0, fy, W, w::HINT_Y - fy, SURFACE);
            b.text4_rows(8, fy + 19, w::fit_name(p.foot.as_bytes(), &BODY, W - 16), &BODY, DIM, SURFACE, fy, w::HINT_Y);
        });
    }
}

/// The zone editor's rows: 22 px.
const ED_ROW: i32 = 22;
