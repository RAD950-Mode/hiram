//! First-run setup (manual chapter 4, SETUP-1 to SETUP-12; SetupCall, SetupRegion and SetupSummary mock-ups):
//! eight pages, one question each, every page with a default (OK, OK, OK gives a working radio). OK next, BACK
//! previous, # skips to the summary. Each answer writes its setting at once (SETUP-5). Also the Extend TX
//! warning ([`ExtendTx`], A19), shown once before Extend TX turns on (SETUP-8).
//!
//! The pages are data ([`PAGES`]: heading, text, what they ask); the drawing is the same few pieces for each.
//! Setup draws its own top bar ("Setup 2 of 8" and the progress dashes) in place of the status bar.
//!
//! Runs on first boot ([`App::first_boot`], BOOT-12) and from MENU 0 9 7 1; the callsign page alone is also the
//! callsign's editor (MENU 0 8 6 1).

use super::groups::set_extend;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::settings::*;
use crate::slot::Item;
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::fonts::BODY;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// What a page asks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Nothing,
    Callsign,
    Region,
    Owner,
    Time,
    Look,
    BatterySave,
    Summary,
}

/// The eight pages: heading, text, what they ask (SETUP-2).
const PAGES: [(&str, crate::text::Txt, Ask); 8] = [
    (
        "Welcome to Ferrite",
        txt!("A few questions, one per page. Each has a default, so OK on every page gives a working radio. OK goes on, BACK goes back, # skips the rest (where you type, # changes the letters).", rm08 = "A few questions, one per page. Each has a default, so Push or MENU on every page gives a working radio. Push or MENU goes on, EXIT goes back, # skips the rest (where you type, # changes the letters)."),
        Ask::Nothing,
    ),
    (
        "Your callsign",
        txt!("For APRS, CW ID and the power-on message. May be left empty (MENU 0 8 6 1)."),
        Ask::Callsign,
    ),
    ("Region", txt!("Where you may transmit, and defaults like weather alerts."), Ask::Region),
    (
        "Owner card",
        txt!("Optional. Boot screen (MENU 0 7 3 3) can show it; later, edit it in Ferrite Console.", xl = "Optional: the boot screen can show it (MENU 0 7 3 3); edit in Ferrite Console."),
        Ask::Owner,
    ),
    ("Time", txt!("Time zone, clock and units. The GPS sets the time once it has a fix."), Ask::Time),
    ("Look", txt!("What home shows, and the colours.", rm08 = "Home's layout and colours."), Ask::Look),
    (
        "Battery Save",
        txt!("The receivers sleep between checks: deeper lasts longer, but hears a call later.", xl = "The receivers sleep: deeper lasts longer, hears later."),
        Ask::BatterySave,
    ),
    ("All set", txt!(""), Ask::Summary),
];
const LAST: u8 = PAGES.len() as u8 - 1;

/// The region page's choices: every region, none chosen until OK on one (decided Oct 6, 2026; the mock-up's
/// "Other ..." row is gone). Extend TX is the row after them.
const REGION_ROWS: u8 = REGION_LIST.len() as u8;
/// How many regions show at once (each UI's `layout::REGION_VIS`: the RT-950's nine 17 px rows from y 94, above
/// Extend TX); the list scrolls past them (SETUP-3, decision 557: eleven regions no longer fit).
const REGION_VIS: u8 = layout::REGION_VIS;
const _: () = assert!(REGION_VIS <= REGION_ROWS);

/// The first region row shown with `row` focused: the focus kept on the page, the last page on Extend TX.
fn region_top(row: u8) -> u8 {
    row.min(REGION_ROWS - 1).saturating_sub(REGION_VIS - 1).min(REGION_ROWS - REGION_VIS)
}
/// Battery Save levels and their trade-off (chapter 33's table).
const SAVE: [(&str, &str, crate::text::Txt); 4] = [
    ("Off", "always on", txt!("Receivers always on: hears everything, shortest battery life.")),
    ("Level 1", "38 % on", txt!("On 300 ms, off 500 ms: a signal can be heard up to 0.5 s late.")),
    ("Level 2", "20 % on", txt!("On 180 ms, off 700 ms: a signal can be heard up to 0.7 s late.")),
    ("Level 3", "18 % on", txt!("On 180 ms, off 800 ms: a signal can be heard up to 0.8 s late.")),
];
/// Owner card fields.
const OWNER: [&str; 3] = ["Name", "Phone", "E-mail"];
/// Text entry's layouts ([`super::text::legend`]): the digits, the station callsign's capitals (capitals, digits, -
/// and /: SETUP-12). The owner card's is `OWNER_KEYS`.
const DIGIT_KEYS: u8 = 2;
const CALL_KEYS: u8 = 6;

/// Flags.
const FIRST: u8 = 1; // first boot: BACK on page 1 does nothing
const SINGLE: u8 = 2; // one page on its own (the callsign from the menu): OK and BACK return
const LOWER: u8 = 4; // owner card: lower-case letters
const DIGITS: u8 = 8; // the digit keys type digits

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Setup {
    pub page: u8,
    pub row: u8,
    flags: u8,
    /// Multi-tap: the last key (digit + 1, 0 none), the place on it of the letter typed, and when (ms / 16, wrapping at 4 s).
    tap_key: u8,
    tap_n: u8,
    tap_at: u8,
}

/// The callsign: setup's callsign page on its own (SETUP-5: the same setting; MENU 0 8 6 1, and the fix for a
/// transmit refused for no callsign). OK and BACK return to the screen it was opened from.
pub(crate) fn callsign(app: &mut App) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    app.open(super::nav::Dest::Text(super::text::TextFor::Callsign));
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        app.open(super::nav::Dest::Setup);
        app.screen = Screen::Setup(Setup::single(1));
    }
}

impl Setup {
    /// From the start (MENU 0 9 7 1).
    pub fn new(first: bool) -> Self {
        Setup { page: 0, row: 0, flags: if first { FIRST } else { 0 }, tap_key: 0, tap_n: 0, tap_at: 0 }
    }

    /// One page on its own, as a setting's editor.
    pub fn single(page: u8) -> Self {
        Setup { page, flags: SINGLE, ..Setup::new(false) }
    }

    fn with(self, app: &mut App, f: impl FnOnce(&mut Setup)) {
        let mut s = self;
        f(&mut s);
        app.screen = Screen::Setup(s);
    }

    fn ask(self) -> Ask {
        PAGES[self.page as usize].2
    }

    fn rows(self) -> u8 {
        match self.ask() {
            Ask::Region => REGION_ROWS + 1,
            Ask::Owner | Ask::Time => 3,
            Ask::Look => 2,
            Ask::BatterySave => 4,
            _ => 1,
        }
    }

    /// The row a page opens on: the current value.
    fn first_row(app: &App, page: u8) -> u8 {
        match PAGES[page as usize].2 {
            Ask::Region => crate::settings::region_row(app.set.region),
            Ask::BatterySave => app.bsave,
            _ => 0,
        }
    }

    fn go(self, app: &mut App, page: u8) {
        // the RM-08 (no Battery Save): its page is passed over, either way
        let page = if crate::NO_BSAVE && page == BSAVE_PAGE { if page > self.page { page + 1 } else { page - 1 } } else { page };
        let row = Setup::first_row(app, page);
        self.with(app, |s| (s.page, s.row, s.tap_key, s.flags) = (page, row, 0, s.flags & (FIRST | SINGLE)));
    }

    fn finish(self, app: &mut App) {
        app.set.setup_done = true;
        app.region_steps(); // VFO-18: 5 kHz on 2 m in the US and Canada
        if self.flags & SINGLE != 0 {
            app.back();
        } else {
            app.go_home();
        }
    }

    /// A digit on a text page: types it (digits mode) or cycles the key's letters (KEY-12).
    fn tap(self, app: &mut App, d: u8) {
        let owner = self.ask() == Ask::Owner;
        let now = (app.now / 16) as u8;
        let again = self.tap_key == d + 1 && now.wrapping_sub(self.tap_at) as u32 * 16 < super::text::TAP_MS;
        let digits = self.flags & DIGITS != 0;
        // Callsigns: capitals, digits, - and / only (SETUP-12).
        let set = match (digits, owner) {
            (true, _) => super::text::legend(DIGIT_KEYS, d),
            (false, true) => super::text::legend(super::text::OWNER_KEYS, d),
            (false, false) => super::text::legend(CALL_KEYS, d),
        };
        let lower = self.flags & LOWER != 0;
        let (n, c) = super::text::letter(set, if again && !digits { self.tap_n as usize + 1 } else { 0 }, &|c| Some(if lower { c.to_ascii_lowercase() } else { c }));
        let ok = match (owner, again && !digits) {
            (false, true) => {
                app.set.callsign.set_last(c);
                true
            }
            (false, false) => app.set.callsign.push(c),
            (true, true) => owner_edit(app, self.row, &|t| {
                t.set_last(c);
                true
            }),
            (true, false) => owner_edit(app, self.row, &|t| t.push(c)),
        };
        if ok {
            self.with(app, |s| (s.tap_key, s.tap_n, s.tap_at) = (d + 1, n, now));
        }
    }

    /// Something is typed in the field with the focus: the callsign, or the owner card's line.
    #[inline(always)]
    fn typed(self, app: &App) -> bool {
        match self.ask() {
            Ask::Callsign => !app.set.callsign.is_empty(),
            Ask::Owner => !app.set.owner_line(self.row as usize % 3).is_empty(),
            _ => false,
        }
    }

    fn delete(self, app: &mut App) {
        match self.ask() {
            Ask::Callsign => app.set.callsign.pop(),
            Ask::Owner => _ = owner_edit(app, self.row, &|t| {
                t.pop();
                true
            }),
            _ => {}
        }
        self.with(app, |s| s.tap_key = 0);
    }

    /// The knob or ◀▶ on the focused row.
    fn turn(self, app: &mut App, d: i32) {
        let cyc = |v: u8, n: usize| (v as i32 + d).rem_euclid(n as i32) as u8;
        let s = &mut app.set;
        match self.ask() {
            // The knob moves through the regions; OK chooses (nothing is chosen for you).
            Ask::Region if self.row < REGION_ROWS => {
                let r = cyc(self.row, REGION_ROWS as usize);
                self.with(app, |st| st.row = r);
            }
            Ask::Region => set_extend(app, !app.set.extend_tx),
            Ask::Time => match self.row {
                0 => s.tz = cyc(s.tz, TIME_ZONES.len()),
                1 => s.clock = cyc(s.clock, CLOCKS.len()),
                _ => s.units = cyc(s.units, UNITS.len()),
            },
            Ask::Look => match self.row {
                0 => s.layout = cyc(s.layout, LAYOUTS.len()),
                _ => s.theme = cyc(s.theme, THEMES.len()),
            },
            Ask::BatterySave if crate::NO_BSAVE => {}
            Ask::BatterySave => {
                let r = cyc(self.row, SAVE.len());
                app.change(Item::BatterySave, r as i32 - app.bsave as i32);
                self.with(app, |st| st.row = r);
            }
            _ => {}
        }
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render(setup, app, lcd, cx)` (a page),
// `render_extend_tx(app, lcd)` (Extend TX's warning), `REGION_VIS` (how many regions show at once).
super::layout!("setup");

impl View for Setup {
    /// KEY-19: ◀ deletes in text; otherwise ◀▶ are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Setup"
    }

    fn mockup(self) -> Option<&'static str> {
        match self.page {
            0 => Some("SetupWelcome.png"),
            1 => Some("SetupCall.png"),
            2 => Some("SetupRegion.png"),
            3 => Some("SetupOwner.png"),
            4 => Some("SetupTime.png"),
            5 => Some("SetupLook.png"),
            6 => Some("SetupBattery.png"),
            7 => Some("SetupSummary.png"),
            _ => None,
        }
    }

    fn bar(self) -> bool {
        false
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let single = self.flags & SINGLE != 0;
        let ask = self.ask();
        let text = matches!(ask, Ask::Callsign | Ask::Owner);
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) if self.rows() > 1 => {
                let n = self.rows();
                let row = if e.key == Key::Up { (self.row + n - 1) % n } else { (self.row + 1) % n };
                self.with(app, |s| (s.row, s.tap_key) = (row, 0));
                if let (Ask::BatterySave, r) = (ask, row) {
                    app.change(Item::BatterySave, r as i32 - app.bsave as i32);
                }
            }
            (Key::Left, Short | Repeat) if text => self.delete(app),
            // KEY-12: the RM-08 has no ◀, so its EXIT deletes until nothing is left, then leaves as below
            (Key::Exit, Short) if crate::UD_ONLY && self.typed(app) => self.delete(app),
            (Key::Left | Key::Right, Short | Repeat) => self.turn(app, if e.key == Key::Right { 1 } else { -1 }),
            (Key::Digit(d), Short) if text => self.tap(app, d),
            // KEY-12: * (marked _) is the space on the owner card (a callsign has none, SETUP-12).
            (Key::Star, Short) if ask == Ask::Owner => {
                let _ = owner_edit(app, self.row, &|t| t.push(b' '));
                self.with(app, |s| s.tap_key = 0);
            }
            (Key::Hash, Short) if text => {
                // KEY-12: # (marked ^) changes the letters: callsign letters / digits; owner card ABC / abc / 123.
                let next = match (ask, self.flags & (LOWER | DIGITS)) {
                    (Ask::Callsign, 0) => DIGITS,
                    (Ask::Callsign, _) => 0,
                    (_, 0) => LOWER,
                    (_, LOWER) => DIGITS,
                    _ => 0,
                };
                self.with(app, |s| (s.flags, s.tap_key) = (s.flags & (FIRST | SINGLE) | next, 0));
            }
            // OK on a region chooses it and goes on: no region is chosen for you (SETUP-3).
            (Key::Menu, Short) if ask == Ask::Region && self.row < REGION_ROWS => {
                app.set.region = crate::settings::region_at(self.row);
                app.region_start(); // VFO-25: off the US factory frequencies
                app.region_steps(); // VFO-18
                if single {
                    self.finish(app);
                } else {
                    self.go(app, self.page + 1);
                }
            }
            (Key::Menu, Short) if single => self.finish(app),
            (Key::Menu, Short) if ask == Ask::Region && self.row == REGION_ROWS => self.turn(app, 1),
            (Key::Menu, Short) if self.page == LAST => self.finish(app),
            (Key::Menu, Short) => self.go(app, self.page + 1),
            (Key::Exit, Short) if single => app.back(),
            (Key::Exit, Short) if self.page == 0 && self.flags & FIRST == 0 => app.back(),
            (Key::Exit, Short) if self.page > 0 => self.go(app, self.page - 1),
            (Key::Hash, Short) if !single && self.page == LAST => self.finish(app),
            (Key::Hash, Short) if !single => self.go(app, LAST), // SETUP-4: the rest keep their defaults
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        self.turn(app, d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        let single = self.flags & SINGLE != 0;
        if crate::UD_ONLY && self.typed(app) {
            // KEY-12 on the RM-08: EXIT deletes while there is something to delete
            if single {
                hints!("OK" "Done", "BACK" "Delete", "#" "Mode")
            } else {
                hints!("OK" "Next", "BACK" "Delete", "#" "Mode")
            }
        } else if single {
            hints!("OK" "Done", "BACK" "Back")
        } else if self.page == LAST {
            hints!("OK" "Start", "BACK" "Previous")
        } else if matches!(self.ask(), Ask::Callsign | Ask::Owner) {
            // KEY-12: where you type, # is the letters' mode, not Skip
            hints!("OK" "Next", "BACK" "Previous", "#" "Mode")
        } else {
            hints!("OK" "Next", "BACK" "Previous", "#" "Skip")
        }
    }
}

/// The summary's rows (SETUP-10).
const SUMMARY: [&str; 7] = ["Callsign", "Region", "Extend TX", "Time zone", "Home", "Battery Save", "Channels"];

/// The summary's values and its note (SETUP-10: the transmit state, no channels yet and how to add them), with
/// `n` channels stored.
fn summary(app: &App, n: u16) -> [Buf<32>; 7] {
    let s = *app.set;
    let mut v = [Buf::<32>::new(); 7];
    v[0].set(if s.callsign.is_empty() { b"none".as_slice() } else { s.callsign.as_bytes() });
    v[1].set(s.region_name().as_bytes());
    v[2].set(ON_OFF[s.extend_tx as usize].as_bytes());
    let mut tz = Buf::<16>::new();
    s.tz_text(&mut tz);
    v[3].set(tz.as_bytes());
    if s.clock_gps {
        v[3].push(b", GPS");
    }
    let _ = uwrite!(v[4], "{} \u{b7} {}", LAYOUTS.at(s.layout as usize % 3), THEMES.at(s.theme as usize % THEMES.len()));
    // (too long for its row: the layout whole, not its colours)
    if text4_width(v[4].as_bytes(), &BODY) > layout::LOOK_W {
        v[4].set(LAYOUTS.at(s.layout as usize % 3).as_bytes());
    }
    let mut bs = Buf::<16>::new();
    app.item_text(Item::BatterySave, true, &mut bs);
    v[5].set(bs.as_bytes());
    if n == 0 {
        v[6].set(b"none yet");
    } else {
        let _ = uwrite!(v[6], "{}", n);
    }
    v
}

/// The summary's note (from the text pack, UPD-22: read when drawn).
fn summary_note(app: &App) -> Buf<160> {
    let mut note = Buf::<160>::new();
    if app.set.callsign.is_empty() {
        note.push(crate::text::load(txt!("No callsign: automatic transmissions stay off. ", rm08 = "", xl = "No callsign: no automatic TX. ")).as_bytes());
    }
    note.push(crate::text::load(txt!("Add channels with hold 9 on a VFO, or load them with Ferrite Console. Run setup again: MENU 0 9 7 1.", rm08 = "Add channels: hold 9 on a VFO, or Ferrite Console.", xl = "Add channels: hold 9 on a VFO, or Ferrite Console. Setup again: MENU 0 9 7 1.")).as_bytes());
    note
}

/// A row of a setup page for the readback: name, value, focused.
pub(crate) type RowOut<'a> = &'a mut dyn FnMut(&[u8], &[u8], bool);

impl Setup {
    /// What the page shows, for the UI readback (LINK-19): its heading, then each choice or field as a row
    /// (name, value, focused) through `row`, and the summary's note; `n` channels stored. Returns the page (1-8),
    /// how many pages, the heading and the note.
    pub(crate) fn shown(self, app: &App, n: u16, row: RowOut) -> (u8, u8, &'static str, Buf<160>) {
        let mut note = Buf::<160>::new();
        match self.ask() {
            Ask::Nothing => {}
            Ask::Callsign => row(b"Callsign", app.set.callsign.as_bytes(), true),
            Ask::Region => {
                let top = region_top(self.row);
                for i in top..top + REGION_VIS {
                    let r = crate::settings::region_at(i);
                    row(REGION_LIST[r as usize - 1].as_bytes(), if app.set.region == r { b"chosen" } else { b"" }, self.row == i);
                }
                row(b"Extend TX", ON_OFF[app.set.extend_tx as usize].as_bytes(), self.row == REGION_ROWS);
            }
            Ask::Owner => {
                for (i, name) in OWNER.iter().enumerate() {
                    row(name.as_bytes(), app.set.owner_line(i).as_bytes(), self.row as usize == i);
                }
            }
            Ask::Time => {
                let st = *app.set;
                let mut tz = Buf::<16>::new();
                st.tz_text(&mut tz);
                let vals: [&[u8]; 3] = [tz.as_bytes(), CLOCKS[st.clock as usize % 2].as_bytes(), UNITS.at(st.units as usize % 3).as_bytes()];
                for (i, (name, v)) in ["Time zone", "Clock", "Units"].iter().zip(vals).enumerate() {
                    row(name.as_bytes(), v, self.row as usize == i);
                }
            }
            Ask::Look => {
                row(b"Home", LAYOUTS.at(app.set.layout as usize % 3).as_bytes(), self.row == 0);
                row(b"Theme", THEMES.at(app.set.theme as usize % THEMES.len()).as_bytes(), self.row == 1);
            }
            Ask::BatterySave => {
                for (i, (name, on, _)) in SAVE.iter().enumerate() {
                    row(name.as_bytes(), if app.bsave as usize == i { b"chosen" } else { on.as_bytes() }, self.row as usize == i);
                }
            }
            Ask::Summary => {
                let vals = summary(app, n);
                for (i, (l, v)) in SUMMARY.iter().zip(&vals).enumerate() {
                    if crate::NO_BSAVE && i == SUMMARY_BSAVE {
                        continue; // the RM-08: no Battery Save
                    }
                    row(l.as_bytes(), v.as_bytes(), false);
                }
                note = summary_note(app);
            }
        }
        (shown_page(self.page), SHOWN_PAGES as u8, PAGES[self.page as usize].0, note)
    }
}

/// The Battery Save page, passed over where there is none (the RM-08, `crate::NO_BSAVE`), and its summary row.
const BSAVE_PAGE: u8 = 6;
const SUMMARY_BSAVE: usize = 5;
const _: () = assert!(matches!(PAGES[BSAVE_PAGE as usize].2, Ask::BatterySave) && SUMMARY[SUMMARY_BSAVE].len() == 12);
/// How many pages the top bar counts: seven where the Battery Save page is passed over.
const SHOWN_PAGES: usize = PAGES.len() - crate::NO_BSAVE as usize;

/// Page `page`'s number in the top bar (from 1), the Battery Save page not counted where it is passed over.
#[inline(always)]
fn shown_page(page: u8) -> u8 {
    page + 1 - (crate::NO_BSAVE && page > BSAVE_PAGE) as u8
}

/// A text field in a box: label above, the text with a cursor when focused (SetupCall); `big` for the callsign.
/// Owner card line `row` changed by `f` on its whole text, kept when it still fits the line's length (SETUP-11:
/// 40 for the e-mail, ferrite#378); false when `f` refused or it would not fit.
#[inline(never)]
fn owner_edit(app: &mut App, row: u8, f: &dyn Fn(&mut Text<40>) -> bool) -> bool {
    let i = row as usize % 3;
    let mut t = app.set.owner_line(i);
    let ok = f(&mut t) && t.len() <= crate::settings::OWNER_MAX[i];
    if ok {
        app.set.set_owner_line(i, t.as_bytes());
    }
    ok
}

/// The Extend TX warning (A19, SETUP-8, TX-2), shown once before Extend TX turns on. OK turns it on, BACK keeps
/// it off; both return where it was asked from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExtendTx;

/// The warning's lines: text and colour.
// (the RM-08's 16 px: shorter, so all four fit above the hint bar)
#[allow(dead_code)] // (Ferrite XL's drawing has its own, in shorter words)
const WARNING: [(&str, u16); 4] = [
    (by_radio!("Transmit wherever the radio can, not only on your region's amateur bands.", rm08 = "Transmit anywhere the radio can, not only on ham bands."), TEXT),
    (by_radio!("This may be illegal where you are, and it can interfere with services people rely on.", rm08 = "This may be illegal where you are, and can disrupt services."), AMBER),
    (by_radio!("You are responsible for every transmission.", rm08 = "Every transmission is yours."), TEXT),
    ("Emergency frequencies still ask for a second PTT.", SUB),
];

impl View for ExtendTx {
    fn name(self) -> &'static str {
        "Extend TX"
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Menu, Press::Short) => {
                (app.set.extend_tx, app.set.extend_warned) = (true, true);
                app.back();
                app.show_toast(b"Extend TX", b"on", false);
            }
            (Key::Exit, Press::Short) => app.back(),
            _ => {}
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        layout::render_extend_tx(app, lcd);
    }

    fn hints(self, _: &App) -> Hints {
        hints!("OK" "Turn on", "BACK" "Keep off")
    }
}

