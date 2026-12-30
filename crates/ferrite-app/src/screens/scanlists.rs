//! The scan lists (manual chapter 14): range presets (MENU 0 1 4, up to 16; C12), one preset's editor (A11:
//! name, start, end, step, mode, bandwidth, skips; SCAN-4, SCAN-10) and this scan's nuisance skips (MENU 0 1
//! 8; SCAN-11; C13), which live in the Radio task's RAM for this scan only.

use super::lists::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Op, RangePreset};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::STEPS;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// The presets (deleting one asks with the shared confirm).
    Presets,
    /// One preset's editor, its row.
    Edit(u8),
    Skips,
}

crate::screens::shared::mix_variants!(Page { Presets, Edit(n), Skips });

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScanLists {
    pub page: Page,
    pub cur: Cursor,
}

crate::screens::shared::mix_fields!(ScanLists { page, cur });

impl ScanLists {
    pub fn new(page: Page) -> Self {
        ScanLists { page, cur: Cursor::default() }
    }
}

const ALL: fn(u16) -> bool = |_| true;
pub const PRESETS_MAX: u8 = 16;

/// The editor's rows and their help.
const ROWS: [(&str, crate::text::Txt); 7] = [
    ("Name", txt!("Up to 12 characters", rm08 = "Up to 12 letters")),
    ("Start", txt!("Knob 100 kHz, left and right 1 MHz", rm08 = "Knob 100 kHz, BAND 1 MHz up")),
    ("End", txt!("Knob 100 kHz, left and right 1 MHz", rm08 = "Knob 100 kHz, BAND 1 MHz up")),
    ("Step", txt!("The scan's step through the range")),
    ("Mode", txt!("FM wide, NFM narrow or AM (VFO-20)")),
    ("Resume", txt!("Global follows MENU 0 1 2; or this range's own")),
    ("Skips", txt!("Never stopped on (up to 48); * on a hit adds")),
];

fn range_text(p: &RangePreset, b: &mut Buf<24>) {
    let mut s = Buf::<16>::new();
    let mut e = Buf::<16>::new();
    mhz_text(p.start, &mut s);
    mhz_text(p.end, &mut e);
    b.clear();
    let _ = uwrite!(b, "{}-{}", Txt(trim_mhz(s.as_bytes())), Txt(trim_mhz(e.as_bytes())));
}

/// "144.000" as "144", "162.025" as is.
fn trim_mhz(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == b'.') {
        Some(p) if s[p + 1..].iter().all(|&c| c == b'0') => &s[..p],
        _ => s,
    }
}

/// A range crossing 64 MHz needs the relay switched mid-scan: SCAN-14 refuses it when the scan starts.
fn crosses_relay(p: &RangePreset) -> bool {
    p.start < mhz(64) && p.end > mhz(64)
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("scanlists");

impl View for ScanLists {
    /// KEY-19: ◀▶ step a range edge by 1 MHz; otherwise they are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        match self.page {
            Page::Presets => "Range presets",
            Page::Edit(_) => "Range preset",
            Page::Skips => "Skip list",
        }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(match self.page {
            Page::Presets => b"Ranges".as_slice(),
            Page::Edit(_) => b"Range",
            Page::Skips => b"Skips",
        });
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let mut s = self;
        let n = match self.page {
            Page::Skips => crate::chanscan::skipped_count(app, store),
            _ => d.presets() as u16,
        };
        match (e.key, e.press, self.page) {
            (Key::Up | Key::Down, Short | Repeat, Page::Edit(r)) => {
                s.page = Page::Edit((r as i32 + if e.key == Key::Up { -1 } else { 1 }).rem_euclid(ROWS.len() as i32) as u8);
            }
            (Key::Up | Key::Down, Short | Repeat, _) => s.cur = self.cur.step(if e.key == Key::Up { -1 } else { 1 }, n, ROWS2, &ALL),
            (Key::Left | Key::Right, Short | Repeat, page) => {
                let big = matches!(page, Page::Edit(1 | 2));
                return self.knob(app, if e.key == Key::Right { 1 } else { -1 } * if big { 10 } else { 1 }, store);
            }
            (Key::Menu, Short, Page::Presets) if n > 0 => s.page = Page::Edit(0),
            // SCAN-27 (ferrite#83): SIDE2 scans the selected preset on the active slot
            (Key::Side(2), Short, Page::Presets) if n > 0 => return super::scan::preset(app, self.cur.sel as u8, store),
            (Key::Hash, Short, Page::Presets) => {
                if d.presets() < PRESETS_MAX && d.request(Op::NewPreset) {
                    // (`n` before it: the radio's store writes it later, and in the first place free)
                    return super::held::wait_new(app, false, n, store);
                } else {
                    app.toast_t(b"16 presets", txt!("delete one first"));
                }
            }
            // MENU-23: the shared confirm asks.
            (Key::Star, Short, Page::Presets) if n > 0 => return super::confirm::ask(app, super::confirm::Ask::DeletePreset(self.cur.sel as u8)),
            (Key::Menu, Short, Page::Edit(0)) => return super::text::open(app, super::text::TextFor::Preset(self.cur.sel as u8), store),
            // MENU-31: OK on an edge types it in the frequency entry box; the knob and ◀▶ still step it.
            (Key::Menu, Short, Page::Edit(r @ (1 | 2))) => {
                let i = self.cur.sel as u8;
                let fs = if r == 1 { super::entry::FreqSet::RangeStart(i) } else { super::entry::FreqSet::RangeEnd(i) };
                return super::entry::open_setting(app, fs);
            }
            // C13: OK lets one back in; # clears them all, asked first as the lists beside it ask (SCAN-17.1).
            (Key::Menu, Short, Page::Skips) if n > 0 => {
                if d.skips() != 0 {
                    d.request(Op::Unskip(self.cur.sel));
                } else {
                    crate::chanscan::unskip(app, Some(self.cur.sel));
                }
                s.cur = Cursor { sel: self.cur.sel.min(n.saturating_sub(2)), ..self.cur }.shown(n - 1, ROWS2, &ALL);
            }
            (Key::Hash, Short, Page::Skips) if n > 0 => return super::confirm::ask(app, super::confirm::Ask::ClearSkips),
            (Key::Exit, Short, Page::Edit(_)) => s.page = Page::Presets,
            (Key::Exit, Short, _) => return app.back(),
            _ => return,
        }
        app.screen = Screen::ScanLists(s);
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let data = store.data();
        match self.page {
            Page::Edit(r) => {
                let i = self.cur.sel as u8;
                let Some(mut p) = data.preset(i) else { return };
                let khz100: i32 = 10_000; // 100 kHz in 10 Hz units
                match r {
                    1 => p.start = (p.start as i32 + d * khz100).clamp(mhz(18) as i32, p.end as i32 - khz100) as Freq10,
                    2 => p.end = (p.end as i32 + d * khz100).clamp(p.start as i32 + khz100, mhz(1300) as i32) as Freq10,
                    3 => p.step = (p.step as i32 + d).rem_euclid(STEPS.len() as i32) as u8,
                    4 => {
                        // FM, NFM, AM, NAM (CHAN-23)
                        let i = crate::slot::PRESET_MODES.iter().position(|&m| m == p.mode).unwrap_or(0) as i32;
                        p.mode = crate::slot::PRESET_MODES[(i + d).rem_euclid(crate::slot::PRESET_MODES.len() as i32) as usize];
                        p.narrow = crate::slot::mode_narrow(p.mode); // VFO-20
                    }
                    5 => p.resume = (p.resume as i32 + d).rem_euclid(13) as u8, // SCAN-24
                    _ => return,
                }
                // SCAN-14: a span across the band relay's edges (18 and 64 MHz) can't be scanned; refused here, when
                // the edge is set, not at scan time (decided Oct 7, 2026). The editor stays open.
                if let Some(&e) = [mhz(18), mhz(64)].iter().find(|&&e| p.start < e && p.end > e) {
                    let head: &[u8] = if e == mhz(18) { b"Can't span 18 MHz" } else { b"Can't span 64 MHz" };
                    return app.show_toast(head, b"one side only", false);
                }
                data.request(Op::Preset(i, p));
            }
            Page::Presets => {
                let cur = self.cur.step(d, data.presets() as u16, ROWS2, &ALL);
                app.screen = Screen::ScanLists(ScanLists { cur, ..self });
            }
            Page::Skips => {
                let cur = self.cur.step(d, crate::chanscan::skipped_count(app, store), ROWS2, &ALL);
                app.screen = Screen::ScanLists(ScanLists { cur, ..self });
            }
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        match self.page {
            Page::Presets => hints!("OK" "Edit", "SIDE2" "Scan", "#" "New"),
            Page::Edit(1 | 2) => hints!("OK" "Type", "Knob" "Change", "BACK" "Done"), // MENU-31
            Page::Edit(_) => hints!(UD "Move", "Knob" "Change", "BACK" "Done"),
            Page::Skips => hints!("OK" "Unskip", "#" "Clear all", "BACK" "Back"),
        }
    }
}
