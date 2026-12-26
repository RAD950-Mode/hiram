//! The browse screen's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's, its help box three 16 px lines tall
//! under the picker's seven rows (the RT-950's one line holds 22 characters of the 16 px text).

use crate::screens::browse::*;
use crate::screens::Cx;
use crate::chan::{Channel, ChannelStore};
use crate::slot::{chan_label, shift_text, tone_text, MODES};
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// [`Browse`]'s drawing.
pub(super) fn render(this: Browse, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let store = cx.store;
    let data = store.data();
    let list = this.mode == Mode::List;
    // DISP-31: "No channel" is a page of its own: the channel deleted under its actions took their rows with it
    let gone = !list && view_of(store, &this, app).at(this.cur.sel).is_none();
    app.page(lcd, (this.view != PICKER, list, gone));
    // the fix only moves Nearby's rows: in another view a new fix redrew the list, and a full radio's count with it
    if !app.gate((this, store.records_version(), data.fix().map(|f| f.pos).filter(|_| this.view == V_NEARBY), recent_key(store, this.view))) {
        return;
    }
    if this.view == PICKER {
        return picker(app, lcd, store, this.cur);
    }
    let view = this.view;
    let v = view_of(store, &this, app);
    let n = v.n();
    let ch = v.at(this.cur.sel);
    if !list {
        return actions(app, lcd, store, this, ch);
    }
    let this = settled(this, app, &v);
    let mut name = Buf::<20>::new();
    name.set(if view == 0 { zone_name(store, this.zone) } else { Buf::from(VIEWS[view as usize - 1].as_bytes()) }.as_bytes());
    let shown = shown(app, &v) as usize;
    let mut r = Buf::<24>::new();
    match view {
        V_NEARBY => r.set(b"nearest first"),
        V_RECENT => r.set(b"newest first"),
        _ => {
            let _ = uwrite!(r, "{} {}", shown, if shown == 1 { "channel" } else { "channels" });
        }
    }
    app.list_head(lcd, name.as_bytes(), r.as_bytes());
    let rows = this.cur.rows(n, ROWS2, &|i| v.keep(i), |row, i| {
        let (c, db) = if view == V_NEARBY {
            match v.nearest(i) {
                Some((c, db)) => (Some(c), Some(db)),
                None => (None, None),
            }
        } else {
            (v.at(i), None)
        };
        if let Some(c) = c {
            let (mut f, mut sub, mut right) = (Buf::<16>::new(), Buf::<48>::new(), Buf::<12>::new());
            mhz_text(c.rx, &mut f);
            let mut l = Buf::<32>::new();
            chan_label(c.num, &mut l);
            sub.push(l.as_bytes());
            if let Some((m, _)) = db {
                dist_text(m, app.set.units, &mut right);
                let _ = uwrite!(sub, " \u{b7} {}", Txt(f.as_bytes()));
            } else {
                right.set(f.as_bytes());
            }
            if view != 0 {
                sub.push(" \u{b7} ".as_bytes());
                sub.push(zone_name(store, c.zone).as_bytes());
            }
            let mut t = Buf::<16>::new();
            tone_text(c.cfg.tx_tone, &mut t);
            if !t.is_empty() {
                let _ = uwrite!(sub, " \u{b7} {}", Txt(t.as_bytes()));
            }
            shift_text(&c.cfg, false, &mut t);
            if !t.is_empty() {
                let _ = uwrite!(sub, " {}", Txt(t.as_bytes()));
            }
            if c.cfg.mode != 0 {
                let _ = uwrite!(sub, " \u{b7} {}", MODES[c.cfg.mode as usize % MODES.len()]);
            }
            let r = Row2 {
                title: c.name(),
                right: right.as_bytes(),
                arrow: db.map(|d| Some(d.1)),
                sub: sub.as_bytes(),
                sub_right: if c.skip() { b"skip" } else { b"" },
                selected: i == this.cur.sel,
                ..Row2::default()
            };
            app.row2(lcd, row, &r);
        }
    });
    app.rows_end(lcd, rows, ROWS2, ROW2_H);
    app.list_cue(lcd, this.cur, n, ROWS2, ROW2_H, rows, &|i| v.keep(i));
    if rows == 0 {
        let (a, b): (&[u8], &[u8]) = match view {
            V_NEARBY if data.fix().is_none() => (b"Needs a GPS fix", b"Nearby sorts by distance from it"),
            V_NEARBY => (b"No channels with a position", b"Set them: ch N pos= or the link"),
            V_RECENT => (b"Nothing recent", b"Channels you tune, use or hear"),
            V_HF => (b"No HF memories", b"Hold 9 in HF mode saves one"),
            V_BROADCAST => (b"No stations saved", b"Hold 9 on broadcast saves one"),
            _ => (b"No channels here", b"Hold 9 on a VFO to save one"),
        };
        app.empty(lcd, a, b);
    }
    if app.drawn.hash[R_HELP] != 0 {
        // the box is gone: everything under it again
        app.drawn.hash[R_HELP] = 0;
        app.drawn.hash[R_PAGE] = 0;
    }
}

/// C8: the zones and views, with how many channels each holds.
fn picker(app: &mut App, lcd: &mut impl Panel, store: &impl ChannelStore, cur: Cursor) {
    let mut l = Buf::<24>::new();
    let _ = uwrite!(l, "{} channels", store.count());
    app.list_head(lcd, l.as_bytes(), b"zones and views");
    let z = store.zones();
    let rows = cur.rows(picker_n(store), ROWS1, &|i| picker_keep(store, i), |row, i| {
        let mut v = Buf::<12>::new();
        let name: Buf<16> = if i < z {
            // a zone as the zones page shows it: chips and count, dimmed when empty (CHAN-27, CHAN-30)
            let r = crate::screens::zones::ZoneRow::of(app, store, i);
            let sel = i == cur.sel;
            if app.dirty(R_ROW + row, Mix::new().h(&2u8).h(&r).h(&sel).get()) {
                crate::screens::zones::zone_row(lcd, LIST_Y + row as i32 * ROW1_H, ROW1_H, &r, sel, app.cue());
            }
            return;
        } else {
            let k = (i - z) as u8 + 1;
            match k {
                V_ALL => {
                    let _ = uwrite!(v, "{}", store.count());
                }
                V_RECENT | V_NEARBY => v.set(b">"),
                _ => {
                    let _ = uwrite!(v, "{}", band_counts(app, store)[k as usize - 2]);
                }
            }
            Buf::from(VIEWS[k as usize - 1].as_bytes())
        };
        app.row1(lcd, row, name.as_bytes(), v.as_bytes(), false, i == cur.sel, false);
    });
    app.rows_end(lcd, rows, ROWS1, ROW1_H);
    app.list_cue(lcd, cur, picker_n(store), ROWS1, ROW1_H, rows, &|i| picker_keep(store, i));
    let help = if cur.sel < z { txt!("A zone's channels, by number", rm08 = "A zone's channels in order") } else {
        match (cur.sel - z) as u8 + 1 {
            V_ALL => txt!("Every channel, zoned or not"),
            V_RECENT => txt!("Channels heard lately, from the event log"),
            V_NEARBY => txt!("Channels with a position, nearest first", rm08 = "Channels with a place, nearest first"),
            V_BROADCAST => txt!("Saved FM stations: the FM screen's OK", rm08 = "FM stations saved with Push or MENU on the FM screen"),
            _ => txt!("Every channel on this band"),
        }
    };
    app.help_txt(lcd, HELP_Y, ferrite_ui::widgets::HINT_Y - 2 - HELP_Y, help, b"MENU 0 2 1");
}

/// C10: the actions for one channel, or picking a zone or number for it.
fn actions(app: &mut App, lcd: &mut impl Panel, store: &impl ChannelStore, b: Browse, ch: Option<Channel>) {
    let Some(c) = ch else {
        return app.empty(lcd, b"No channel", b"");
    };
    let mut l = Buf::<32>::new();
    chan_label(c.num, &mut l);
    app.list_head(lcd, c.name(), l.as_bytes());
    // seven rows fit over the help box: the page follows the picked one, so the eighth (Delete) is never under the box
    let sel = match b.mode {
        Mode::Actions(a) => a as usize,
        _ => 0,
    };
    let top = (sel + 1).saturating_sub(ROWS1 as usize);
    for (i, (name, _)) in ACTIONS.iter().enumerate().skip(top).take(ROWS1 as usize) {
        let mut v = Buf::<20>::new();
        match i {
            2 => v.set(zone_name(store, c.zone).as_bytes()),
            5 => v.set(if c.skip() { b"On" } else { b"Off" }),
            _ => {}
        }
        if i == 3 {
            let mut t = Buf::<32>::new();
            chan_label(c.num, &mut t);
            v.set(t.as_bytes());
        }
        let (sel, val) = match b.mode {
            Mode::Actions(a) => (a as usize == i, v),
            Mode::Move if i == 2 => (true, Buf::from(zone_name(store, b.cur.top).as_bytes())),
            Mode::Renumber if i == 3 => {
                let mut t = Buf::<32>::new();
                chan_label(b.cur.top, &mut t);
                (true, Buf::from(t.as_bytes()))
            }
            _ => (false, v),
        };
        app.row1(lcd, i - top, name.as_bytes(), val.as_bytes(), false, sel, false);
    }
    app.scroll_cue(lcd, (0, ROWS1 as usize), LIST_Y, ROWS1 as i32 * ROW1_H, true, top as u32, ROWS1 as u32, ACTIONS.len() as u32);
    let help = match b.mode {
        Mode::Actions(a) => ACTIONS[a as usize].1,
        Mode::Move => txt!("Knob picks the zone; OK moves it", rm08 = "Knob picks the zone; Push or MENU moves it"),
        _ => txt!("Knob steps 1, left and right 10; OK sets it", rm08 = "Knob steps 1, BAND 10 up; Push or MENU sets it"),
    };
    app.help_txt(lcd, HELP_Y, ferrite_ui::widgets::HINT_Y - 2 - HELP_Y, help, b"");
}

/// The picker's rows: as many as fit above its help box; on a landscape screen, with the help beside them, as many
/// as fit (22 px).
pub(super) const PICK_ROWS: u16 = ROWS1;

/// The help box: under the picker's seven rows, three lines down to the hint bar.
const HELP_Y: i32 = crate::screens::lists::LIST_Y + crate::screens::lists::ROWS1 as i32 * crate::screens::geometry::lists::ROW1_H + 4;
