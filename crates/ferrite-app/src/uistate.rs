//! What the screen shows, as text (manual chapter 29, LINK-19; decision 150): the link's `UI` and the terminal's
//! `ui`. A PC script presses keys over the link and reads this back to check the radio's UI as a person would.
//!
//! It is built from the App's own state, the same values the drawing code draws (each screen's rows come from the
//! functions its `render` uses), never from pixels. One line at a time, by number ([`line`]): nothing is held, so
//! it costs no RAM, and a page of an answer is the next lines. The lines, in this order:
//!
//! - `screen ID "Name" title="..."`: the screen (ID is stable: its variant), its name and the status bar's title.
//! - `state frame=N ago=MS dark=0 locked=0 active=A keyed=- remote=0 mode=off fm=0 leave=0 theme=0`: redraws that changed
//!   something, the time since the last, the backlight off, the key lock, the active slot, the slot transmitting,
//!   remote PTT, the exclusive mode running (MODE-1: off, scope, strip, tone, counter, fm, hf, xb) and whether
//!   broadcast FM plays.
//! - `bar lock=0 scan=0 watch=0 inbox=0 alert=0 gps=fix bt_on=1 bt=0 battery=80 low=0 cutoff=0 dry=0 lpm=0 vox=0 clock=14:32 utc=0 call=""`: the status bar
//!   (`call` the callsign drawn in the clock's place with no time, SBAR-2); while locked `lockmode=keypad`,
//!   `allbutptt` or `all` follows `lock=1` (KEY-14). On a fixed supply (the RM-08) `supply=13800 tier=0` (the volts
//!   shown, mV, and their colour: 0 normal, 1 amber, 2 red) in place of `battery`, `low` and `cutoff`.
//! - `toast "head" "body"` or `popup "head" "body"` while one shows; `qmenu "PTT A" "Reverse" "off"` per row of the
//!   quick menu while it is up.
//! - The screen's own lines: home's `card` per slot (a broadcast card followed by its `bcast` report: the RDS
//!   text, `stereo`, `dbuv`, `snr`); a list's `row N "name" "value"` (with `sel`, `dot` changed from its default, `grey`), its `help`; an
//!   editor's `value`; a question's `ask`; the squelch screen's `squelch`; tone search's `tsearch` (the tone found,
//!   the slot's signal, the hits) and the counter's `counter` (frequency and level); a card's `hint` while it shows
//!   a tone hint; the PIN entry's `pin` (digits as
//!   stars); FM's `fm`, HF mode's `hf`, the band scope's `scope`, crossband's `xb`
//!   with its `check`s, setup's `setup`, compose's `compose`, the GPS position page's `gps`, `pos` and `near`
//!   (their option pages, grids and tiles as rows); and so on. A screen without its own lines yet shows only
//!   the rest.
//! - `hints "KEY" "label" ...`: the hint bar's pairs (under a toast, what it will show again); each key as the screen
//!   prints it (`ferrite_ui::widgets::shown_key`: the RM-08's `Push`, `EXIT`, ...).
//!
//! [`status_line`] is the compact one-line status (`UI` what=2, `ui status`).
//!
//! Strings are in double quotes, `"` and `\` escaped with `\`; the arrows are `^ v < >`.

use crate::chan::ChannelStore;
use crate::screens::{self, shared::Cx};
use crate::slot::{card_tone, mode_chip, shift_chip, QUICK};
use crate::term::cmd::Line;
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::{self as k, Key};
use ferrite_core::msg::{Device, LiveAll, SLOTS};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Line `i` of the description into `out`; false past the last.
#[cfg(not(feature = "pixel-mirror"))]
pub fn line<S: ChannelStore>(app: &App, st: &S, dev: &Device, live: &LiveAll, i: u16, out: &mut Line) -> bool {
    out.clear();
    let mut d = Desc { want: i, n: 0, out, got: false, bare: false };
    describe(app, &Cx { live, dev, store: st }, &mut d);
    d.got
}

/// LINK-19.5: line `i` of the readback with the screen as drawn when `texts`: the description without the screen's
/// own lines (its rows, values, help: the drawing says them), then `t` lines (see [`Listener`]); as [`line`] without
/// `texts`, and for home's default layout, which keeps its structured cards (its meters and card shapes aren't text).
#[cfg(not(feature = "pixel-mirror"))]
pub fn line_all<S: ChannelStore>(app: &mut App, st: &S, dev: &Device, live: &LiveAll, texts: bool, i: u16, out: &mut Line) -> bool {
    // Home's default layout keeps its structured cards; its other two (HOME-3) and Low Power Mode's are sent as drawn
    if !texts || matches!(app.screen, Screen::Home) && app.home_layout() == 0 && !app.lpm_home() {
        return line(app, st, dev, live, i, out);
    }
    out.clear();
    let mut d = Desc { want: i, n: 0, out, got: false, bare: true };
    describe(app, &Cx { live, dev, store: st }, &mut d);
    if d.got {
        return true;
    }
    let base = d.n;
    let mut d = Desc { want: i.wrapping_sub(base), n: 0, out: d.out, got: false, bare: true };
    let mut l = Listener { d: &mut d, k: 0, row: None, open: false, on: false, style: (0, 0, 0), win: (0, 0, 0, 0), bg: ferrite_ui::theme::map_bg(ferrite_ui::gfx::BG) };
    app.render_texts(&mut l, live, dev, st);
    d.got
}

/// The pixel mirror's build (`pixel-mirror`, the RM-08: its USB carries the screen's pixels, LINK-18): no description
/// of the screen; the readback's screen lines are refused by their callers.
#[cfg(feature = "pixel-mirror")]
pub fn line<S: ChannelStore>(_app: &App, _st: &S, _dev: &Device, _live: &LiveAll, _i: u16, out: &mut Line) -> bool {
    out.clear();
    false
}

#[cfg(feature = "pixel-mirror")]
pub fn line_all<S: ChannelStore>(_app: &mut App, _st: &S, _dev: &Device, _live: &LiveAll, _texts: bool, _i: u16, out: &mut Line) -> bool {
    out.clear();
    false
}

/// LINK-19.5: a `t` line holds one row of the screen: items whose top is inside its first full-height item's line
/// box (give or take [`ROW_PX`]), and thin ones (an edge, a rule) wherever they are, up to about [`LINE_BYTES`]
/// (Live View's LINE_ROOM). By row, so a change on one row (a selection moved) changes its line alone, not every
/// line after it; by each item's exact length (worked out, not written), so the lines break in the same places
/// whether or not this line is the one being written.
const ROW_PX: i32 = 8;
const LINE_BYTES: u32 = 225;
/// An item this thin (a rule, a frame's edge) joins whatever line is open.
const THIN_PX: i32 = 3;
/// A fill smaller than this many pixels (a meter's segment, a dot) isn't sent.
const RECT_MIN_PX: u32 = 64;

/// LINK-19.5: the panel the screen is drawn again into for the readback: nothing is drawn, each text and each
/// coloured fill is written, as it comes, into `t` lines by screen row ([`ROW_PX`]), in drawing order (a later one
/// over an earlier one). A text: `x,y,w,h,font,fg,bg,"text"` (its line box, the font's [`font_id`], RGB565 in hex);
/// a fill not in the screen's background colour: `x,y,w,h,colour`; an icon (a mask: a dot, a symbol) `x,y,w,h,colour,o`. A text's `bg` is `-` when it is the screen's. Nothing is kept but the one line being written.
struct Listener<'a, 'b> {
    d: &'a mut Desc<'b>,
    /// The open line's estimated bytes, and its row (the top and bottom of its first full-height item; None before
    /// one).
    k: u32,
    row: Option<(i32, i32)>,
    open: bool,
    on: bool,
    style: (u8, u16, u16),
    win: (i32, i32, i32, i32),
    bg: u16,
}

impl Listener<'_, '_> {
    /// The next item's place: its box (top `y`, height `h`) and estimated bytes `n`; a new line for another row, or
    /// when this one is full. Some(the line) if it is the one wanted.
    fn item(&mut self, y: i32, h: i32, n: u32) -> Option<&mut Line> {
        let thin = h <= THIN_PX;
        let same = match self.row {
            _ if !self.open => false,
            _ if thin => true,
            None => true,
            Some((t, b)) => y >= t - ROW_PX && y <= b.max(t + ROW_PX),
        };
        if !same || self.k + n > LINE_BYTES {
            (self.row, self.k, self.open) = (None, 0, true);
            self.on = self.d.ln().is_some();
            if self.on {
                self.d.out.push(b"t");
            }
        }
        if !thin && self.row.is_none() {
            self.row = Some((y, y + h));
        }
        self.k += n;
        if self.on {
            self.d.out.push(b" ");
            Some(self.d.out)
        } else {
            None
        }
    }
}

impl Listener<'_, '_> {
    /// A fill (LINK-19.5): an item when it is coloured and big enough. Out of line: the panel's methods are kept in
    /// fast flash by name (memory.x), and this isn't per-pixel work.
    #[inline(never)]
    fn fill_item(&mut self, color: u16, count: u32) {
        let (x0, y0, x1, y1) = self.win;
        let (w, h) = ((x1 - x0 + 1).max(0) as u32, (y1 - y0 + 1).max(0) as u32);
        if color == self.bg || count != w * h || count < RECT_MIN_PX {
            return;
        }
        // ` x,y,w,h,cccc`
        let n = 1 + digits(x0) + digits(y0) + digits(w as i32) + digits(h as i32) + 3 + 5;
        if let Some(l) = self.item(y0, h as i32, n) {
            let _ = uwrite!(l, "{},{},{},{},", x0, y0, w, h);
            hex4(l, color);
        }
    }

    /// An icon (LINK-19.5).
    #[inline(never)]
    fn icon_item(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u16) {
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        // ` x,y,w,h,cccc,o`
        let n = 1 + digits(x0) + digits(y0) + digits(w) + digits(h) + 3 + 5 + 2;
        if let Some(l) = self.item(y0, h, n) {
            let _ = uwrite!(l, "{},{},{},{},", x0, y0, w, h);
            hex4(l, c);
            l.push(b",o");
        }
    }

    /// A text (LINK-19.5).
    #[inline(never)]
    fn text_item(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, s: &[u8]) {
        let (f, fg, bg) = self.style;
        let own = bg == self.bg;
        // ` x,y,w,h,f,ffff,bbbb,"text"` (the text as `q` writes it, escapes and all)
        let n = 1 + digits(x0) + digits(y0) + digits(x1 - x0 + 1) + digits(y1 - y0 + 1) + digits(f as i32) + 5 + 4 + 1 + if own { 1 } else { 4 } + 1 + quoted_len(s);
        if let Some(l) = self.item(y0, y1 - y0 + 1, n) {
            let _ = uwrite!(l, "{},{},{},{},{},", x0, y0, x1 - x0 + 1, y1 - y0 + 1, f);
            hex4(l, fg);
            l.push(b",");
            if own {
                l.push(b"-"); // the screen's own background
            } else {
                hex4(l, bg);
            }
            l.push(b",");
            q(l, s);
        }
    }
}

impl ferrite_ui::panel::Panel for Listener<'_, '_> {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.win = (x0, y0, x1, y1);
    }

    fn push(&mut self, color: u16, count: u32) {
        self.fill_item(color, count);
    }

    fn push_buf(&mut self, _px: &[u16]) {}

    fn mask_hint(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u16) {
        self.icon_item(x0, y0, x1, y1, c);
    }

    fn text_style(&mut self, f: &'static ferrite_ui::font4::Font4, fg: u16, bg: u16) {
        self.style = (font_id(f), fg, bg);
    }

    fn text_hint(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, s: &[u8]) {
        self.text_item(x0, y0, x1, y1, s);
    }

    fn offscreen(&self) -> bool {
        true // the screens' regions draw straight through, no bands (ferrite_ui::canvas)
    }

    fn text_only(&self) -> bool {
        true
    }
}

/// The digits of `n` written in decimal (a minus counted).
fn digits(n: i32) -> u32 {
    let (mut d, mut v) = (if n < 0 { 2 } else { 1 }, n.unsigned_abs() / 10);
    while v > 0 {
        (d, v) = (d + 1, v / 10);
    }
    d
}

/// The bytes [`q`] writes for `s`, quotes included.
fn quoted_len(s: &[u8]) -> u32 {
    2 + s.iter().map(|&c| if c == b'"' || c == b'\\' { 2 } else { 1 }).sum::<u32>()
}

/// RGB565 as four hex digits.
fn hex4(l: &mut Line, c: u16) {
    const H: &[u8; 16] = b"0123456789abcdef";
    l.push(&[H[(c >> 12) as usize], H[(c >> 8 & 15) as usize], H[(c >> 4 & 15) as usize], H[(c & 15) as usize]]);
}

/// LINK-19.5: a font as the readback names it: 0 UI 12, 1 UI 12 bold, 2 UI 15 bold, 3 name 22, 4 name 26,
/// 5 digits 17, 6 digits 26, 7 digits 28, 8 digits 46, 9 the wordmark 40; 15 another.
#[inline(never)]
fn font_id(f: &'static ferrite_ui::font4::Font4) -> u8 {
    use ferrite_ui::assets::*;
    use ferrite_ui::fonts::*;
    let all: [&ferrite_ui::font4::Font4; 10] = [&BODY, &BODY_B, &TITLE, &NAME_22, &NAME_26, &DIG_17, &DIG_26, &DIG_28, &DIG_46, &WORD_40];
    all.iter().position(|a| core::ptr::eq(*a, f)).map_or(15, |i| i as u8)
}

/// One line of the description is wanted: the others are counted, not written.
struct Desc<'a> {
    want: u16,
    n: u16,
    out: &'a mut Line,
    got: bool,
    /// Without the screen's own lines (LINK-19.5: the screen as drawn follows).
    bare: bool,
}

impl Desc<'_> {
    /// The next line: Some(its buffer) if it is the one wanted.
    fn ln(&mut self) -> Option<&mut Line> {
        let me = self.n == self.want;
        self.n += 1;
        if me {
            self.got = true;
            Some(self.out)
        } else {
            None
        }
    }
}

/// A string in double quotes: `"` and `\` escaped, the font's arrows as `^ v < >`, other control bytes as `?`.
fn q(l: &mut Line, s: &[u8]) {
    l.push(b"\"");
    for &c in s {
        match c {
            b'"' | b'\\' => l.push(&[b'\\', c]),
            0x18 => l.push(b"^"),
            0x19 => l.push(b"v"),
            0x1A => l.push(b">"),
            0x1B => l.push(b"<"),
            c if c < 0x20 => l.push(b"?"),
            c => l.push(&[c]),
        }
    }
    l.push(b"\"");
}

/// A space, then a quoted string.
#[inline(never)]
pub(crate) fn sq(l: &mut Line, s: &[u8]) {
    l.push(b" ");
    q(l, s);
}

/// ` key=` then a quoted string.
fn kq(l: &mut Line, key: &str, s: &[u8]) {
    l.push(b" ");
    l.push(key.as_bytes());
    l.push(b"=");
    q(l, s);
}

/// SAFE-8.4: after a hang, where it was: ` at=ui.draw irq=radio radio=decoders`.
fn hang_place(l: &mut Line, at: Option<u32>, band: u32) {
    if let Some(m) = at {
        let [t, s, i, r] = ferrite_core::hangmark::names(m);
        let _ = uwrite!(l, " at={}.{} irq={} radio={}", t, s, i, r);
        // #559: how far a redraw got (after the fields Console reads)
        let b = m.to_le_bytes();
        if b[ferrite_core::hangmark::THREAD] == ferrite_core::hangmark::task::UI && b[ferrite_core::hangmark::STEP] == ferrite_core::hangmark::ui::DRAW_RENDER {
            kn(l, "band", band);
        }
    }
}

/// [`ferrite_core::msg::GpsState`]'s names, in its order.
const GPS_WORDS: &str = "off searching fix";

/// ` key=n`.
fn kn(l: &mut Line, key: &str, n: u32) {
    let _ = uwrite!(l, " {}={}", key, n);
}

/// ` k1=v1 k2=v2 ...`: a run of [`kn`] in one call, `keys` space-separated, a value each.
#[inline(never)]
pub(crate) fn kns(l: &mut Line, keys: &str, vals: &[u32]) {
    for (k, &v) in keys.as_bytes().split(|&c| c == b' ').zip(vals) {
        l.push(b" ");
        l.push(k);
        let _ = uwrite!(l, "={}", v);
    }
}

/// `head` then word `i` of the space-separated `words` (an enum's names in one string, not a table of slices).
#[inline(never)]
pub(crate) fn kw(l: &mut Line, head: &str, words: &str, i: usize) {
    l.push(head.as_bytes());
    if let Some(w) = words.as_bytes().split(|&c| c == b' ').nth(i) {
        l.push(w);
    }
}

/// MHz with five decimals (10 Hz steps): "146.52000".
fn mhz(l: &mut Line, f: Freq10) {
    let frac = f % 100_000;
    let _ = uwrite!(l, "{}.", f / 100_000);
    let mut d = 10_000;
    while d > 0 {
        l.push(&[b'0' + (frac / d % 10) as u8]);
        d /= 10;
    }
}

fn letter(s: u8) -> u8 {
    b'A' + s
}

/// ` keyed=A remote=0 mode=off`: the slot transmitting (`-` none; HF for HF mode's transmitter, SAT for the satellite
/// uplink, LINK-19.7), remote PTT and the exclusive mode (MODE-1).
/// A data key-up (APRS, KISS: the UI's own `keyed` is voice only) counts too, from the Radio task's live state
/// (LINK-19), so a test sees and times every transmission.
fn keyed_remote_mode(app: &App, live: &LiveAll, l: &mut Line) {
    let keyed = app.radio.keyed.or(live.tx.keyed.then_some(live.tx.slot));
    match keyed {
        Some(s) if (s as usize) < SLOTS => {
            let _ = uwrite!(l, " keyed={}", letter(s) as char);
        }
        Some(crate::sat::SAT_SLOT) => l.push(b" keyed=SAT"), // LINK-19.7 (ferrite#146): the satellite uplink
        Some(_) => l.push(b" keyed=HF"),
        None => l.push(b" keyed=-"),
    }
    kn(l, "remote", app.remote_keyed() as u32);
    use screens::activity::Mode;
    l.push(b" mode=");
    l.push(match app.radio.mode {
        Mode::Off => b"off".as_slice(),
        Mode::Scope => b"scope",
        Mode::Strip => b"strip",
        Mode::Tone => b"tone",
        Mode::Counter => b"counter",
        Mode::Fm => b"fm",
        Mode::Hf => b"hf",
        Mode::Xb => b"xb",
        Mode::Sat => b"sat",
        Mode::Rad950 => b"rad950",
        Mode::Rtcw => b"rtcw",
        Mode::Rtssb => b"rtssb",
        Mode::Acars => b"acars",
        Mode::Rfi => b"rfi",
    });
}

/// The compact status (LINK-19, `UI` what=2; the terminal's `ui status`): one short line for a slow link
/// (Bluetooth, LINK-36), the facts tests poll, the same values as the full readback:
/// `st scr=Home act=A keyed=- remote=0 mode=off A=RX/20 B=heard/12 C=-/0 xb=0`. Per slot its card's state word
/// (`-` for idle, spaces as `_`: `RX_muted`) and its meter; `xb=1,STATE,PASSES` while the repeater runs. About
/// 70-85 bytes, 140 at the very most: always one answer.
pub fn status_line(app: &App, live: &LiveAll, l: &mut Line) {
    l.clear();
    l.push(b"st scr=");
    l.push(id(app.screen).as_bytes());
    let _ = uwrite!(l, " act={}", letter(app.active) as char);
    keyed_remote_mode(app, live, l);
    for s in 0..SLOTS as u8 {
        let _ = uwrite!(l, " {}=", letter(s) as char);
        match app.state(s, live).0 {
            "idle" => l.push(b"-"),
            w => {
                for &c in w.as_bytes() {
                    l.push(&[if c == b' ' { b'_' } else { c }]);
                }
            }
        }
        let _ = uwrite!(l, "/{}", w::meter_level(live.slots[s as usize].rssi));
    }
    match live.mode {
        ferrite_core::msg::ModeLive::Xb(x) if screens::xb::running(app) => {
            let _ = uwrite!(l, " xb=1,{},{}", x.state, x.passes);
        }
        _ if screens::xb::running(app) => l.push(b" xb=1,0,0"),
        _ => l.push(b" xb=0"),
    }
    if let Some(h) = app.rad950_host() {
        let _ = uwrite!(l, " dial={}", h.profile.dial() * 10);
    }
}

fn describe<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) {
    let sc = app.screen;
    if let Some(l) = d.ln() {
        l.push(b"screen ");
        l.push(if app.lpm_home() { b"LowPower".as_slice() } else { id(sc).as_bytes() }); // PWR-24.7
        sq(l, sc.name().as_bytes());
        let mut t = Buf::<10>::new();
        sc.title(app, &mut t);
        kq(l, "title", t.as_bytes());
    }
    if let Some(l) = d.ln() {
        l.push(b"state");
        kns(l, "frame ago dark locked", &[app.frames, app.now.wrapping_sub(app.drawn_at), app.dark() as u32, app.locked() as u32]);
        let _ = uwrite!(l, " active={}", letter(app.active) as char);
        keyed_remote_mode(app, cx.live, l);
        // PWR-24.4: leave, the SIDE1 + SIDE2 hold, thousandths.
        // LINK-19.8: the theme the screen is drawn in (0 7 1 1: 0 dark, 1 daylight, 2 night red, 3 cyberpunk, 4 Colour), so Live
        // View paints a `t` line's `-` (the screen's own background) and its own parts in the radio's colours
        kns(l, "fm leave theme", &[app.radio.fm_on as u32, app.lpm_leave_progress().unwrap_or(0) as u32, ferrite_ui::theme::get() as u32]);
    }
    // LINK-13.4: receive audio's blocks made, dropped in the radio's queue, and the times one waited for room in the
    // cable's ring (decision 290; once any).
    // TERM-32.1, LINK-13.8 (decision 294): PA2's counts at a rail, the last second's peak and the stream's gain.
    if cx.dev.audio[0] != 0 || cx.dev.audio[3] != 0 {
        if let Some(l) = d.ln() {
            l.push(b"audio");
            kns(l, "made dropped waits clips peak gain", &cx.dev.audio[..6]);
        }
    }
    // APRS-56: the packet decoder's counts (once it has heard anything): decoded, missed (bad FCS with an AX.25
    // address field), noise, FX.25 not corrected, dropped.
    let dc = cx.dev.decode;
    if dc[..4].iter().chain(&dc[7..]).any(|&n| n != 0) {
        if let Some(l) = d.ln() {
            l.push(b"decode");
            kns(l, "frames missed noise fx25_failed dropped", &dc[..5]);
            if dc[18] != 0 {
                kn(l, "capture_restarts", dc[18]); // APRS-56.7: in every build
            }
            // APRS-56.4: bench builds only (decision 363); a tx build leaves them 0 and they aren't printed
            if dc[5..].iter().any(|&n| n != 0) {
                // PWR-26.9.1: squelch open to capture, last and longest; APRS-56.4: the path's later stages;
                // `late`: capture halves the DSP task took too late (audio lost); a half's wait for the DSP task
                // and the task's work on it (8 ms halves); the executors that preempt it (one run each, longest);
                // the last capture's timeline: squelch lag, the tick then, first data
                kns(
                    l,
                    "capture_ms capture_max captures heard late wake_max_us work_max_us radio_max_us input_max_us long_runs sq_lag_ms tick_ms first_data_ms",
                    &dc[5..18],
                );
            }
        }
    }
    // SAFE-8.2: this start followed a fault (its address) or a hang, and the restarts in a row.
    if cx.dev.restart[0] != 0 {
        if let Some(l) = d.ln() {
            l.push(b"restart");
            if cx.dev.restart[0] == 1 {
                l.push(b" after=hang");
            } else {
                l.push(b" after=fault");
                let _ = uwrite!(l, " pc=0x{:x}", cx.dev.restart[0]);
            }
            kn(l, "in_a_row", cx.dev.restart[1]);
            hang_place(l, cx.dev.hung_at, cx.dev.hung_band);
        }
    }
    if let Some(l) = d.ln() {
        let b = app.status_bar(cx.live, cx.dev);
        l.push(b"bar");
        kn(l, "lock", b.locked as u32);
        // KEY-14: what the lock covers, while locked (`lock=` stays 0/1)
        if let Some(m) = app.lock_mode() {
            l.push(match m {
                crate::settings::Lock::Keypad => b" lockmode=keypad".as_slice(),
                crate::settings::Lock::AllButPtt => b" lockmode=allbutptt",
                crate::settings::Lock::All => b" lockmode=all",
            });
        }
        kns(l, "scan watch inbox alert", &[b.scan as u32, b.watch as u32, b.inbox as u32, b.alert as u32]);
        kw(l, " gps=", GPS_WORDS, b.gps as usize);
        // SBAR-8: bt_on (a grey icon), and bt connected (blue); dry TX-48, SBAR-22; lpm PWR-24, SBAR-24; vox SBAR-25;
        // spk SBAR-26
        if const { ferrite_core::model::FIXED_SUPPLY } {
            // a fixed supply (the RM-08): the volts shown, in mV, and their colour (0 normal, 1 amber, 2 red)
            let v = [b.bt_on as u32, b.bt as u32, b.battery as u32 * 100, b.battery_tier as u32, b.dry as u32, b.lpm as u32, b.vox as u32, b.spk as u32];
            kns(l, "bt_on bt supply tier dry lpm vox spk", &v);
        } else {
            let v = [b.bt_on as u32, b.bt as u32, cx.dev.battery_pct as u32, b.battery_low as u32, b.battery_cutoff as u32, b.dry as u32, b.lpm as u32, b.vox as u32, b.spk as u32];
            kns(l, "bt_on bt battery low cutoff dry lpm vox spk", &v);
        }
        if b.sat != 0 {
            // SAT-20: the pass alarm's mark: minutes to the rise, or up
            let m = b.sat & ferrite_ui::widgets::SAT_UP;
            if m == ferrite_ui::widgets::SAT_UP {
                kq(l, "sat", b"up");
            } else {
                kn(l, "sat", m as u32);
            }
        }
        // PWR-26.6: the MCU clock (MHz, 0 in the simulators), switches since power on, the longest interrupts-held
        // time (us), and the governor's reasons (clocktree::why bits).
        let m = cx.dev.mcu;
        kns(l, "mcu switches held_us why", &[m.mhz as u32, m.switches, m.held_us, m.why as u32]);
        // SAFE-8.5: only when a switch was given up (the hang mark's step name)
        if m.stuck != 0 {
            let _ = uwrite!(l, " clock_stuck={}", ferrite_core::hangmark::ui_step(m.stuck));
        }
        // SELF-9.1, SELF-9.3: the CPU over the last 10 s, awake at 24 MHz and at the build's speed, the time at 24
        for (k, v) in [("cpu", cx.dev.cpu_pct), ("cpu24", cx.dev.cpu_speeds[0]), ("cpu120", cx.dev.cpu_speeds[1]), ("at24", cx.dev.cpu_speeds[2])] {
            if let Some(v) = v {
                kn(l, k, v as u32);
            }
        }
        match b.clock {
            Some(m) => {
                let _ = uwrite!(l, " clock={}:{}{}", m / 60, (m % 60) / 10, m % 10);
            }
            None => l.push(b" clock=-"),
        }
        kn(l, "utc", b.utc as u32);
        l.push(b" call=");
        q(l, b.call.as_bytes());
    }
    if let Some(t) = app.toast {
        if let Some(l) = d.ln() {
            l.push(if t.center { b"popup ".as_slice() } else { b"toast " });
            q(l, t.head.as_bytes());
            sq(l, t.body.as_bytes());
        }
    }
    if app.qmenu.is_some() {
        for (key, name, v, _, _) in screens::qmenu::lines(app) {
            if let Some(l) = d.ln() {
                l.push(b"qmenu ");
                q(l, key.as_bytes());
                sq(l, name.as_bytes());
                sq(l, v.as_bytes());
            }
        }
    }
    if !d.bare {
        if matches!(app.screen, screens::Screen::Home) {
            body_home(app, cx, d);
        } else {
            body(app, cx, d);
        }
    }
    if let Some(l) = d.ln() {
        l.push(b"hints");
        for (k, v) in sc.hints(app).as_slice() {
            // the key as the screen prints it (the RM-08 prints some of the RT-950's names its own way)
            let k = if const { ferrite_core::model::MODEL.id == 2 } { ferrite_ui::widgets::shown_key(k) } else { k };
            sq(l, k.as_bytes());
            sq(l, v.as_bytes());
        }
    }
}

/// A list row: `row N "name" "value"` with `sel`, `dot`, `grey` when they apply. N is the number the row shows (0
/// for none).
fn row(d: &mut Desc, num: u8, name: &[u8], value: &[u8], sel: bool, dot: bool, grey: bool) {
    if let Some(l) = d.ln() {
        let _ = uwrite!(l, "row {} ", num);
        q(l, name);
        sq(l, value);
        for (on, w) in [(sel, " sel"), (dot, " dot"), (grey, " grey")] {
            if on {
                l.push(w.as_bytes());
            }
        }
    }
}

/// `help "where" "text"`: the help box.
fn help(d: &mut Desc, at: &[u8], text: &[u8]) {
    if let Some(l) = d.ln() {
        l.push(b"help ");
        q(l, at);
        sq(l, text);
    }
}

/// A label + value page ([`screens::table`]), row `sel` selected.
fn table<S: ChannelStore>(app: &App, cx: &Cx<S>, t: &screens::table::Table<()>, sel: Option<u8>, d: &mut Desc) {
    let ctx = screens::table::Ctx { app, live: cx.live, dev: cx.dev, x: &() };
    for (i, (label, val)) in t.rows.iter().enumerate() {
        let mut b = Buf::<40>::new();
        val(&ctx, &mut b);
        row(d, 0, label.as_bytes(), b.as_bytes(), sel == Some(i as u8), false, false);
    }
}

#[inline(never)]
fn body_home<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) {
    for s in 0..SLOTS as u8 {
        card(app, cx, s, d);
        bcast_line(app, cx, s, d);
    }
    aprs_card_line(app, cx, d);
    aprs_sq_line(app, cx, d);
}

/// What each screen adds: the same values its `render` draws.
#[inline(never)]
fn body<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) {
    use screens::*;
    match app.screen {
        Screen::Home => {}
        Screen::Quick(qk) => {
            if quick::fm_rows(app) {
                // BCR-28, BCR-31: FM's own rows, then the saved stations and More
                for (i, (name, ..)) in fm::OPTIONS.iter().enumerate() {
                    let mut v = Buf::<24>::new();
                    let changed = fm::option_text(app, cx.dev, i as u8, &mut v);
                    row(d, i as u8 + 1, name.as_bytes(), v.as_bytes(), i as u8 == qk.row, changed, false);
                }
                let n = fm::OPTIONS.len() as u8;
                row(d, n + 1, b"Saved stations", b">", qk.row == n, false, false);
                row(d, 0, b"More", b">", qk.row > n, false, false);
                return;
            }
            for (i, item) in QUICK.into_iter().enumerate() {
                if crate::NO_BSAVE && item == crate::slot::Item::BatterySave {
                    continue; // the RM-08 has no such row
                }
                let v = quick::row_value(app, item);
                row(d, ((i + 1) % 10) as u8, item.name().as_bytes(), v.as_bytes(), i as u8 == qk.row, !app.is_default(item), app.greyed(item).is_some());
            }
        }
        Screen::Advanced(a) => {
            if let Some(l) = d.ln() {
                l.push(b"recent");
                for r in app.recent.iter().flatten() {
                    sq(l, r.label().as_bytes());
                }
                if a.row >= advanced::RECENT {
                    kn(l, "sel", (a.row - advanced::RECENT) as u32 + 1);
                }
            }
            for (i, (name, _)) in advanced::GROUPS.iter().enumerate() {
                let v = advanced::group_value(app, cx.store.count(), cx.dev, i);
                row(d, i as u8 + 1, name.as_bytes(), v.as_bytes(), i as u8 == a.row, false, false);
            }
        }
        Screen::Group(g) => {
            for i in 0..g.items().len() as u8 {
                let (name, v, dot, grey) = g.row(app, cx.dev, cx.store, i);
                row(d, i + 1, name.as_bytes(), v.as_bytes(), i == g.row, dot, grey);
            }
            let (path, h) = g.help(app);
            help(d, path.as_bytes(), h.load().as_bytes());
        }
        Screen::QGrid(g) => {
            for (i, (label, p)) in g.page.cells().iter().enumerate() {
                let (v, dot, grey) = screens::qgrid::QGrid::value(app, cx.dev, p);
                row(d, i as u8 + 1, label.as_bytes(), v.as_bytes(), i as u8 == g.cell, dot, grey);
            }
            let (path, h) = g.help(app);
            help(d, path.as_bytes(), h.load().as_bytes());
        }
        Screen::Options(o) => {
            let all = opts::rows(o.of);
            let bad = opts::malformed(o.of, cx.store.data()); // APRS-59.10
            for (i, (label, act, _)) in all.iter().enumerate() {
                let v: &[u8] = match act {
                    opts::Act::Open(screens::nav::Dest::AprsTraffic) if bad.0 > 0 => bad.1.as_bytes(),
                    opts::Act::Open(_) => b">",
                    _ => b"",
                };
                row(d, i as u8 + 1, label.as_bytes(), v, i as u8 == o.row, false, false);
            }
            row(d, 0, b"Full menu", b">", false, false, false);
            let (label, _, h) = all[o.row as usize % all.len()];
            let h = crate::text::load(h);
            if o.confirm {
                ask(d, label.as_bytes(), b"?", h.as_bytes());
            } else if bad.0 > 0 && matches!(all[o.row as usize % all.len()].1, opts::Act::Open(screens::nav::Dest::AprsTraffic)) {
                help(d, opts::title(o.of), bad.2.as_bytes());
            } else {
                help(d, opts::title(o.of), h.as_bytes());
            }
        }
        Screen::Status(s) => table(app, cx, &status::PAGE, Some(s.row), d),
        Screen::Link(l) if l.page == link::LinkPage::Status => table(app, cx, &link::STATUS, None, d),
        Screen::Info(i) => {
            let mut b = Buf::<40>::new();
            if let Some((head, text, _)) = info::message(i.page, cx.dev, app.transferring(), &mut b) {
                if let Some(l) = d.ln() {
                    l.push(b"message ");
                    q(l, head.as_bytes());
                    sq(l, b.as_bytes());
                    sq(l, text.as_bytes());
                }
            } else if !matches!(i.page, info::Page::Help(_)) {
                let p = info::def(i.page);
                let t = screens::table::Table { rows: p.rows, go: &[], y: 0, h: 0, style: w::KV_STATUS };
                table(app, cx, &t, None, d);
                if !matches!(p.note, info::Note::None) {
                    help(d, p.title.as_bytes(), info::note_text(i.page, p.note).as_bytes()); // the page's note under its rows
                }
            }
        }
        Screen::Value(v) => {
            if let Some(l) = d.ln() {
                let (cur, _) = value::cur(app, v.item);
                let mut t = Buf::<16>::new();
                value::text_of(app, v.item, cur, &mut t);
                l.push(b"value ");
                q(l, v.item.name().as_bytes());
                sq(l, t.as_bytes());
                if let Some(why) = app.greyed(v.item) {
                    kq(l, "grey", why.as_bytes());
                }
            }
        }
        Screen::Confirm(c) => {
            let (title, goes, kept, _) = confirm::words(c.ask);
            if let Some(l) = d.ln() {
                l.push(b"ask ");
                q(l, title.as_bytes());
                kq(l, "goes", goes.map(crate::text::load).as_ref().map_or(&b""[..], |t| t.as_bytes()));
                kq(l, "kept", crate::text::load(kept).as_bytes());
            }
        }
        Screen::Coming(c) => {
            if let Some(l) = d.ln() {
                let mut h = Buf::<32>::new();
                c.dest.heading(&mut h);
                l.push(b"coming ");
                q(l, h.as_bytes());
            }
        }
        Screen::TxRefused(t) => {
            if let Some(l) = d.ln() {
                l.push(b"refused");
                slot_word(l, t.slot);
                kq(l, "why", transmit::short(t.why).as_bytes());
                kn(l, "beeps", app.refusal_beeps as u32); // SND-4: refusal beeps sent since power-on
                if let Some((path, name, _)) = transmit::fix(app, t.why) {
                    kq(l, "fix", path.as_bytes()); // TX-20: the menu path that fixes it, and what it is
                    kq(l, "fixes", name.as_bytes());
                }
            }
        }
        Screen::Transmit(t) => {
            if let Some(l) = d.ln() {
                l.push(b"transmit");
                slot_word(l, t.slot);
                // TX-48: dry, "Dry TX: no RF" shown
                kns(l, "remote dial secs dry", &[app.remote_keyed() as u32, t.dial as u32, app.now.wrapping_sub(app.radio.t0) / 1000, app.dry_tx() as u32]);
            }
        }
        Screen::Emergency(e) => {
            if let Some(l) = d.ln() {
                l.push(if e.aprs { b"aprs" as &[u8] } else { b"emergency" });
                slot_word(l, e.slot);
            }
        }
        Screen::Entry(e) => {
            // LINK-19.4: what the entry screen draws: the digits, the slot and what they are for, the rows under them,
            // the amber note and the help (the screen's own `Entry::info`, so the two can't differ).
            let info = e.info(app, cx.store, cx.dev);
            if let Some(l) = d.ln() {
                l.push(b"entry ");
                q(l, &e.buf[..e.n as usize % (e.buf.len() + 1)]);
                slot_word(l, app.active);
                kq(l, "what", e.what());
                if !info.note.is_empty() {
                    kq(l, "note", info.note);
                }
            }
            for (label, v, _) in info.rows.iter().filter(|r| !r.0.is_empty()) {
                row(d, 0, label, v.as_bytes(), false, false, false);
            }
            help(d, b"", crate::text::load(e.tip()).as_bytes());
        }
        Screen::Zones(z) => zones_lines(app, cx, z, d),
        Screen::Text(_) => {
            if let Some(l) = d.ln() {
                l.push(b"text ");
                q(l, app.text.as_bytes());
            }
        }
        Screen::Hf(h) => hf_lines(app, cx, h, d),
        Screen::Sat(s) => sat_lines(app, cx, &s, d),
        Screen::Rad950(s) => rad950_lines(app, s, d),
        Screen::Rfi(_) => {
            if let Some(h) = app.rfi_host() {
                if let Some(l) = d.ln() {
                    let st = match h.state {
                        crate::rfi::RfiState::Scanning => "scan",
                        crate::rfi::RfiState::Hunting => "hunt",
                    };
                    let _ = ufmt::uwrite!(
                        l,
                        "rfi state={} range=\"{}\" step={}/{} count={} idx={} harm={}x khz={} rssi={} pk={} flr={}",
                        st,
                        h.range.label(),
                        h.scan_idx,
                        h.scan_len,
                        h.count,
                        h.idx,
                        h.harmonic,
                        h.target_freq() / 100,
                        h.live_rssi,
                        h.peak_rssi,
                        h.floor_dbm
                    );
                }
            }
        }
        Screen::Rtcw(_) => {
            let r = &app.rtcw;
            if let Some(l) = d.ln() {
                let _ = ufmt::uwrite!(
                    l,
                    "rtcw freq10={} wpm={} prac={} bw500={} tx={} key={} rx_wpm={} tune={} err={} pitch={} atten={} rxdsp={} notch={} corr={} skim={}",
                    r.vfo.tx_freq10,
                    r.keyer.cfg.wpm,
                    r.keyer.cfg.practice as u8,
                    r.bw_idx,
                    r.tx_hold as u8,
                    r.rf_key_down as u8,
                    r.meter.wpm_est,
                    r.meter.tune_err,
                    r.tune_err_hz,
                    r.pitch_hz,
                    r.rf_atten_live,
                    r.rx_dsp,
                    r.notch_hz,
                    r.rx_corr_hz,
                    r.skim_on as u8
                );
            }
            if r.rx_len > 0 {
                if let Some(l) = d.ln() {
                    let txt = core::str::from_utf8(&r.rx_buf[..r.rx_len as usize]).unwrap_or("");
                    let _ = ufmt::uwrite!(l, "rx text=\"{}\"", txt);
                }
            }
            for s in &r.skim {
                if s.len > 0 {
                    if let Some(l) = d.ln() {
                        let txt = core::str::from_utf8(s.text()).unwrap_or("");
                        let _ = ufmt::uwrite!(l, "skim hz={} text=\"{}\"", s.freq_hz, txt);
                    }
                }
            }
        }
        Screen::Rtssb(_) => {
            let r = &app.rtssb;
            if let Some(l) = d.ln() {
                let _ = ufmt::uwrite!(
                    l,
                    "rtssb freq10={} sb={} bw={} cessb={} pwr={} mic={} gate={} tx={} atten={} notch={} corr={} notch_hz={} shift={} agc={} nr={} step={}",
                    r.freq10,
                    if r.lsb { "LSB" } else { "USB" },
                    r.bw_idx,
                    r.cessb as u8,
                    r.tx_power,
                    r.mic_gain,
                    r.gate,
                    r.tx_active as u8,
                    app.rtcw.rf_atten_live,
                    r.auto_notch as u8,
                    r.rx_corr_hz,
                    app.rtcw.notch_hz,
                    r.shift_hz,
                    r.agc as u8,
                    r.nr as u8,
                    r.step_hz()
                );
            }
        }
        Screen::HiramHub(h) => {
            if let Some(l) = d.ln() {
                let _ = ufmt::uwrite!(l, "hiram_hub sel={}", h.sel);
            }
        }
        #[cfg(not(target_os = "none"))]
        Screen::Sstv(s) => sstv_lines(app, cx, &s, d),
        #[cfg(not(target_os = "none"))]
        Screen::Acars(a) => acars_lines(app, cx, &a, d),
        #[cfg(target_os = "none")]
        Screen::Sstv(_) | Screen::Acars(_) => {}
        Screen::Phased(_) => {
            if let Some(l) = d.ln() {
                let p = &app.phased;
                let _ = ufmt::uwrite!(l, "phased on={} bt={} rate={} pkts={} ref={} rms={}", p.streaming as u8, p.over_bt as u8, p.rate_hz, p.pkts, p.ref_state, p.iq_rms);
            }
        }
        Screen::Pin(p) => {
            // PIN-2, PIN-3: the heading, a star per digit typed (never the digits), the wait or attempts left
            if let Some(l) = d.ln() {
                let (head, n, note) = p.shown(app);
                l.push(b"pin ");
                q(l, head.as_bytes());
                kq(l, "typed", &b"******"[..(n as usize).min(6)]);
                kq(l, "note", note.as_bytes());
            }
        }
        Screen::ToneSearch(ts) => {
            // TSRCH-2: the tone found ("" while searching), the slot's signal, the question, the last hits
            if let Some(l) = d.ln() {
                let mut t = Buf::<16>::new();
                crate::slot::tone_text(ts.shown(app, cx.live), &mut t);
                l.push(b"tsearch");
                slot_word(l, ts.slot);
                kq(l, "found", t.as_bytes());
                let lv = cx.live.slots[ts.slot as usize];
                kn(l, "open", lv.squelch_open as u32);
                kq(l, "s", w::s_text(lv.rssi).as_bytes());
                kn(l, "ask", ts.ask_tx as u32);
                l.push(b" hits=");
                let mut hits = Buf::<64>::new();
                for h in app.radio.hits.iter().filter(|h| h.what != 0) {
                    crate::slot::tone_text(h.what as u16, &mut t);
                    if !hits.is_empty() {
                        hits.push(b",");
                    }
                    hits.push(t.as_bytes());
                }
                q(l, hits.as_bytes());
            }
        }
        Screen::Fox(fx) => {
            // fox hunt: the level and peak, the bar's and the graph's scales (bottom,top), the history's length
            if let Some(l) = d.ln() {
                use super::screens::fox::{dbm, range};
                let st = &app.fox;
                l.push(b"fox");
                kq(l, "level", dbm(st.cur).as_bytes());
                kq(l, "peak", dbm(st.peak).as_bytes());
                kq(l, "bar", range(st.bar_scale(fx.col_ms()), b",").as_bytes());
                kq(l, "scale", range(st.scale(), b",").as_bytes());
                kn(l, "length", fx.secs() as u32);
            }
        }
        Screen::Counter(c) => {
            // TSRCH-6, TSRCH-11: the frequency (0 while listening) and level shown, live or the last hit's, held
            if let Some(l) = d.ln() {
                let (f, rssi, now) = c.shown(app, cx.live);
                l.push(b"counter freq=");
                mhz(l, f);
                kq(l, "s", if f == 0 { Buf::new() } else { w::s_text(rssi) }.as_bytes());
                kns(l, "meter live hold", &[if f == 0 { 0 } else { w::meter_level(rssi) as u32 }, now as u32, c.hold as u32]);
            }
        }
        Screen::Permit(p) => {
            // TONE-21: each step's pitch and length, the one picked, and the length played
            for i in 0..ferrite_core::permit::SLOTS {
                let (hz, ms) = (app.set.permit_hz[i], app.set.permit_ms[i]);
                let mut v = Buf::<28>::new();
                v.push(super::screens::permit::hz_text(hz).as_bytes());
                v.push(b" ");
                v.push(super::screens::permit::ms_text(ms).as_bytes());
                let mut name = Buf::<8>::new();
                let _ = uwrite!(name, "Step {}", i + 1);
                row(d, i as u8 + 1, name.as_bytes(), v.as_bytes(), p.row as usize == i, false, false);
            }
            if let Some(l) = d.ln() {
                let _ = uwrite!(l, "permit on={} col={}", app.set.permit_on as u8, p.col);
                kq(l, "total", super::screens::permit::total_text(app).as_bytes());
            }
        }
        Screen::Squelch(sq) => {
            // SQL-7, SQL-12: the level, open or closed, the live signal and the noise floor beside it
            if let Some(l) = d.ln() {
                let lv = cx.live.slots[app.active as usize];
                let _ = uwrite!(l, "squelch level={}", app.sq_level(app.active));
                kn(l, "open", lv.squelch_open as u32);
                kq(l, "s", w::s_text(lv.rssi).as_bytes());
                kq(l, "floor", sq.floor_text(lv.rssi, lv.squelch_open).as_bytes());
            }
        }
        #[cfg(not(target_os = "none"))]
        Screen::Scope(sc) => {
            if let Some(l) = d.ln() {
                l.push(b"scope centre=");
                mhz(l, app.radio.centre);
                kn(l, "step", scope::step_of(app) as u32 * 10);
                let n = scope::bars_n(app);
                kn(l, "bars", n as u32);
                let mut floor = 0;
                if let ferrite_core::msg::ModeLive::Scope { bars, n: swept, sweeps, .. } = cx.live.mode {
                    let swept = (swept as usize).min(n);
                    kns(l, "swept blank sweeps", &[swept as u32, bars[..swept].iter().filter(|&&b| b == 0).count() as u32, sweeps as u32]);
                    floor = scope::floor_peak(&bars[..swept]).0;
                }
                // SCOPE-15: the scale as the header shows it, and whether it is set by hand
                let (lo, hi) = sc.scale(floor);
                kq(l, "scale", scope::scale_text(lo, hi, sc.lo != 0).as_bytes());
                kn(l, "manual", (sc.lo != 0) as u32);
                l.push(b" marker=");
                mhz(l, scope::bar_freq(app.radio.centre, scope::step_of(app), n, sc.marker as i32));
                kn(l, "listen", sc.listen as u32);
            }
        }
        Screen::Crossband(c) => xb_lines(app, cx, c, d),
        Screen::Setup(s) => {
            let mut rows = [(Buf::<20>::new(), Buf::<40>::new(), false); 10]; // 40: the owner card's e-mail (SETUP-11)
            let mut k = 0;
            let (page, of, head, note) = s.shown(app, cx.store.count(), &mut |name, v, sel| {
                if k < rows.len() {
                    rows[k] = (Buf::from(name), Buf::from(v), sel);
                    k += 1;
                }
            });
            if let Some(l) = d.ln() {
                let _ = uwrite!(l, "setup page={} of={}", page, of);
                kq(l, "head", head.as_bytes());
            }
            for (name, v, sel) in &rows[..k] {
                row(d, 0, name.as_bytes(), v.as_bytes(), *sel, false, false);
            }
            if !note.is_empty() {
                help(d, b"summary", note.as_bytes());
            }
        }
        #[cfg(not(target_os = "none"))]
        Screen::Compose(c) => {
            if let Some(l) = d.ln() {
                let (to, count, text, field) = c.shown(app, cx.store);
                l.push(b"compose");
                kq(l, "to", to.as_bytes());
                kq(l, "count", count.as_bytes());
                kq(l, "text", text.as_bytes());
                kn(l, "field", field as u32);
            }
            // APRS-38: the address book on an empty recipient, its highlighted row and group
            if c.book_up(cx.store) {
                let data = cx.store.data();
                let b = crate::screens::contacts::Book::new(data);
                let at = (c.quick as u16).min(b.len() - 1);
                if let (Some(l), Some((g, call, sub))) = (d.ln(), b.row(data, at)) {
                    l.push(b"book");
                    kq(l, "group", crate::screens::contacts::GROUPS[g].as_bytes());
                    kq(l, "sel", call.as_bytes());
                    kq(l, "sub", sub.as_bytes());
                    kn(l, "rows", b.len() as u32);
                }
            }
            if let Some(k) = crate::screens::contacts::service(cx.store.data().draft().to.as_bytes()) {
                if let Some(l) = d.ln() {
                    l.push(b"service");
                    kq(l, "format", crate::screens::contacts::SERVICES[k].2.as_bytes());
                }
            }
        }
        Screen::Gps(g) if g.page == gps::Page::Position => {
            gps::visit_position_shown(app, cx.store.data(), cx.dev, &mut |kind, a, b, deg| match kind {
                0 => {
                    if let Some(l) = d.ln() {
                        l.push(b"gps ");
                        q(l, a);
                        kq(l, "age", b);
                    }
                }
                1 => {
                    if let Some(l) = d.ln() {
                        l.push(b"pos ");
                        q(l, a);
                        l.push(b" ");
                        q(l, b);
                    }
                }
                2 => row(d, 0, a, b, false, false, false),
                3 => {
                    if let Some(l) = d.ln() {
                        l.push(b"near ");
                        q(l, a);
                        l.push(b" ");
                        q(l, b);
                        kn(l, "deg", deg as u32);
                    }
                }
                _ => {
                    if let Some(l) = d.ln() {
                        l.push(b"near \"\" \"None: # marks one here\"");
                    }
                }
            });
        }
        // APRS-59.8: the Traffic page's rows on the page, as the screen says them, uncut:
        // `traffic "VE7GPL-1 > TEST" "\"6\"" "4 min"`, with ` sel` on the selected one
        #[cfg(not(target_os = "none"))]
        Screen::AprsTraffic(st) => {
            let data = cx.store.data();
            let t = data.traffic();
            st.cur.rows(t.map_or(0, |t| t.len()), screens::lists::ROWS2C, &|_| true, |_, i| {
                if let (Some(r), Some(l)) = (t.and_then(|t| t.get(i)), d.ln()) {
                    let (title, sub, age, _) = aprs::traffic_row(&r, data, app.set.units);
                    l.push(b"traffic ");
                    q(l, title.as_bytes());
                    sq(l, sub.as_bytes());
                    sq(l, age.as_bytes());
                    if i == st.cur.sel {
                        l.push(b" sel");
                    }
                }
            });
        }
        // APRS-53: the Sent page's rows on the page: `row 0 "4 min ago" "by VE3RSB-1"`, `grey` when not heard back
        #[cfg(not(target_os = "none"))]
        Screen::AprsSent(st) => {
            let data = cx.store.data();
            st.cur.rows(data.beacons_sent(), screens::lists::ROWS2, &|_| true, |_, i| {
                if let Some(e) = data.beacon_sent(i) {
                    let (ago, by, heard) = aprs::sent_row(&e);
                    row(d, 0, ago.as_bytes(), by.as_bytes(), i == st.cur.sel, false, !heard);
                }
            });
        }
        _ => {}
    }
}

/// ACARS (chapter 27b, ACARS-9): `acars page=list n=10 sel=0 freq=131.550 [slot=A] [scan=131.725] strip=0 airlines=10 text=0 radio=1` (text:
/// only messages with text listed, ACARS-4.2; slot: on the active slot's frequency, ACARS-3.1; scan: a scan on that frequency, ACARS-12; radio: the decoder listening on the frequency, ACARS-11); on a
/// message's page also its fields: ` flight="AC0115" reg="C-FIUA" label="H1" up=0 crc=1 blocks=2 data=0 line=0`
/// (data: a data report, ACARS-4.3), and on a ground station's squitter ` airport="YVR CYVR"` (ACARS-7.1: the
/// IATA and ICAO codes; `-` when its text doesn't decode).
#[cfg(not(target_os = "none"))]
fn acars_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, s: &screens::acars::Acars, d: &mut Desc) {
    let Some(l) = d.ln() else { return };
    let live = cx.store.data().acars();
    l.push(b"acars");
    kq(l, "page", if s.detail { b"message" } else { b"list" });
    kns(l, "n sel", &[live.map_or(0, |a| a.len()) as u32, s.cur.sel as u32]);
    let mut f = Buf::<16>::new();
    screens::lists::mhz_text(app.acars_pick(), &mut f);
    kq(l, "freq", f.as_bytes());
    if app.set.acars_freq == crate::acars::SLOT {
        kq(l, "slot", &[b'A' + app.active() % 3]); // ACARS-3.1: the active slot's frequency
        if app.acars_slot_off_band() {
            kq(l, "warn", b"not airband");
        }
    }
    if app.radio.acars_scan.is_some() {
        // ACARS-12: the frequency the scan is on
        f.clear();
        screens::lists::mhz_text(app.acars_freq(), &mut f);
        kq(l, "scan", f.as_bytes());
    }
    kn(l, "strip", s.strip as u32);
    if s.air != u16::MAX {
        kn(l, "airlines", s.air as u32);
    }
    kns(l, "text radio", &[app.set.acars_text as u32, app.acars_decoding(cx.live) as u32]);
    let mut t = [0u8; 32];
    if let Some((m, n)) = live.filter(|_| s.detail).and_then(|a| a.get(s.cur.sel, &mut t)) {
        kq(l, "flight", m.flight());
        kq(l, "reg", m.reg());
        kq(l, "label", &ferrite_core::acars::label_text(m.label));
        kns(l, "up crc blocks data line", &[m.up() as u32, m.crc_ok() as u32, m.blocks as u32, m.is_data() as u32, s.line as u32]);
        if m.label == *b"SQ" {
            let mut b = Buf::<8>::new();
            match ferrite_core::acars::squitter(&t[..n.min(t.len())]) {
                Some(q) => {
                    b.push(&q.iata);
                    b.push(b" ");
                    b.push(&q.icao);
                }
                None => b.set(b"-"),
            }
            kq(l, "airport", b.as_bytes());
        }
    }
}

/// SSTV (chapter 27a, SSTV-3): `sstv view=2 page=main slot="rx" mode="Robot 36" lines=240 complete=1`: the picture
/// shown (a slot, or `card` for the test card: then no slot, mode or lines), what it is (`rx`, `send` or `empty`), its
/// mode, lines and whether it came in whole, from its header; `page=send send="Martin M1"` on the Send page; then while
/// one comes in ` rx="Robot 36" rx_slot=2 rx_lines=20` (lines so far), while one goes out ` tx="PD90" frame=12`, a mode
/// started by hand ` forced="PD90"`, and ` held=1` while a picture holds the squelch open (SSTV-2.6).
#[cfg(not(target_os = "none"))]
fn sstv_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, s: &screens::sstv::Sstv, d: &mut Desc) {
    use crate::sstv::{headers, SEND_MODES, VIEW_CARD};
    let st = &app.sstv;
    let Some(l) = d.ln() else { return };
    l.push(b"sstv");
    if st.view == VIEW_CARD {
        kq(l, "view", b"card");
    } else {
        kn(l, "view", st.view as u32);
        let h = headers(cx.store)[st.view as usize % ferrite_core::sstv::SLOTS as usize];
        match h {
            None => kq(l, "slot", b"empty"),
            Some(h) => {
                kq(l, "slot", if st.view < ferrite_core::sstv::FIRST_RX { b"send" } else { b"rx" });
                kq(l, "mode", ferrite_core::sstv::mode_name(h.vis).as_bytes());
                match h.lines {
                    Some(n) => kns(l, "lines complete", &[n as u32, h.complete as u32]),
                    None => kq(l, "lines", b"open"),
                }
            }
        }
    }
    match s.send {
        Some(i) => {
            kq(l, "page", b"send");
            kq(l, "send", ferrite_core::sstv::mode_name(SEND_MODES[i as usize % SEND_MODES.len()]).as_bytes());
        }
        None => kq(l, "page", b"main"),
    }
    if let Some(rx) = st.rx {
        kq(l, "rx", ferrite_core::sstv::mode_name(rx.vis).as_bytes());
        kns(l, "rx_slot rx_lines", &[rx.slot as u32, rx.lines as u32]);
    }
    if let Some(tx) = st.tx {
        kq(l, "tx", ferrite_core::sstv::mode_name(tx.vis).as_bytes());
        kn(l, "frame", st.frame as u32);
    }
    if let Some(vis) = st.forced_vis() {
        kq(l, "forced", ferrite_core::sstv::mode_name(vis).as_bytes());
    }
    if st.held != 0 {
        kn(l, "held", 1);
    }
}

/// HF mode (HF-15): `hf loading=N` while the SSB patch loads; its options page as rows; else `hf freq=MHz
/// band="31 m" rx="SI4732" mode="AM" step="5 kHz" bw="6 kHz" bfo="" signal="SNR 12 dB" entry="" tx=0 seek=0`.
/// Satellite mode (chapter 28a): `sat state=ready done=4 all=4 passes=25`, the list's rows on the page
/// (`row N "ISS" "15:02 72° 11"`, the selected one `sel`; " bell=5" with an alarm), or on a pass `pass "ISS"
/// down=437.8042 up=145.9886 tone=67.0 hd=0 trim=0 tp=1 power=0 uhf_only=0 up_now=1`; the options (SAT-22) as
/// numbered rows, as the options pages give theirs.
#[inline(never)]
fn rad950_lines(app: &App, s: screens::rad950::Rad950Scr, d: &mut Desc) {
    use crate::rad950::Rad950Store;
    use ferrite_core::rad950::urad950::{frame::decode_grid4, Callsign, GRID_UNKNOWN};
    use ferrite_core::rad950::{ActivityRow, MAX_PEERS};
    let mut rows = [ActivityRow {
        peer: Callsign::from_raw(0).unwrap(),
        suffix: 0,
        grid4: GRID_UNKNOWN,
        snr_db: 0,
        last_seen_slot: 0,
        window: 0,
        owed_reply: None,
        logged: false,
    }; MAX_PEERS];
    let n = app.rad950_host().map_or(0, |h| h.engine.activity_rows(&mut rows));
    if let Some(l) = d.ln() {
        l.push(b"rad950 ");
        l.push(screens::rad950::page_id(&s).as_bytes());
        if let Some(h) = app.rad950_host() {
            let slot_ms = (h.utc_sec % 10) * 1000 + h.utc_ms_in_sec as u32;
            let coop_s = match h.profile.coop_rx {
                crate::rad950::CoopRxMode::Off => "off",
                crate::rad950::CoopRxMode::Capture => "capture",
            };
            let link_s = match h.profile.coop_link {
                crate::rad950::CoopLink::Usb => "usb",
                crate::rad950::CoopLink::Bluetooth => "bt",
            };
            let clk_s = match h.clock_src {
                crate::rad950::ClockSource::None => "none",
                crate::rad950::ClockSource::Bench => "bench",
                crate::rad950::ClockSource::Manual => "set",
                crate::rad950::ClockSource::Ota => "ota",
                crate::rad950::ClockSource::Wwv => "wwv",
                crate::rad950::ClockSource::GpsHoldover => "hold",
                crate::rad950::ClockSource::Gps => "gps",
            };
            let call_s = core::str::from_utf8(h.profile.base_call_bytes()).unwrap_or("-");
            let unc_disp = if h.utc_uncert_ms == u16::MAX { 9999 } else { h.utc_uncert_ms };
            let _ = ufmt::uwrite!(
                l,
                " utc={} clk={} unc={} ota_l={} ssb={} call={} dial={} pwr={} bw={} mon={}",
                h.utc_ready() as u8,
                clk_s,
                unc_disp,
                h.ota_sync.locked as u8,
                app.radio.ssb_patch as u8,
                if call_s.is_empty() { "-" } else { call_s },
                h.active_dial(),
                h.profile.tx_power,
                (h.aux_pwr >> 2) & 0x03,
                h.spk_monitor as u8
            );
            let _ = ufmt::uwrite!(
                l,
                " slot_ms={} rx={} saved={} tx={} coop={} link={} fin={} sym={} trk={} dec={}",
                slot_ms,
                n,
                h.store.count(),
                h.tx_in_flight as u8,
                coop_s,
                link_s,
                h.diag[0],
                h.diag[1],
                h.diag[2],
                h.diag[3]
            );
            if h.notice_len > 0 {
                kq(l, "notice", &h.notice[..h.notice_len as usize]);
            }
            if h.last_tx_err != 0 {
                let _ = ufmt::uwrite!(l, " err={}", h.last_tx_err);
            }
            if h.profile.mode60 && !h.ft8_mode {
                l.push(b" m60=1");
            }
            if h.profile.rx_corr_hz != 0 || h.profile.rx_ppm != 0 || h.profile.tx_ppm != 0 || h.freq_offset_warn {
                let _ = ufmt::uwrite!(
                    l,
                    " rxoff={} rxppm={} txppm={} warn={}",
                    h.profile.rx_corr_hz,
                    h.profile.rx_ppm,
                    h.profile.tx_ppm,
                    h.freq_offset_warn as u8
                );
            }
            if h.aux_rx_mode {
                let _ = ufmt::uwrite!(l, " aux_m={} aux_n={} hell_ink={}", h.aux_mode % 6, h.aux_rx_count, h.hell_ink_cols);
                if h.aux_rx_len > 0 {
                    kq(l, "aux_rx", &h.aux_rx_text[..h.aux_rx_len as usize]);
                }
            }
            if h.chat.is_open() {
                let _ = ufmt::uwrite!(l, " chat_n={}", h.chat.entry_count);
            }
            if h.wwv_active {
                let _ = ufmt::uwrite!(l, " wwv_on=1 wwv_p={}", h.wwv_preset);
                if let Some(ws) = h.wwv_status {
                    let _ = ufmt::uwrite!(
                        l,
                        " wwv_s={} wwv_tk={} wwv_rat={} wwv_car={}Hz({})",
                        ws.secs,
                        ws.tick_locked as u8,
                        ws.ratio_x10,
                        ws.carrier_hz,
                        ws.carrier_locked as u8
                    );
                }
            }
        }
    }
    if let Some(h) = app.rad950_host() {
        let pid = screens::rad950::page_id(&s);
        if h.ft8_mode || h.ft8.cal_corr.is_some() || h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
            if let Some(fl) = d.ln() {
                fl.push(b"ft8");
                if h.ft8_mode {
                    let st_s = match h.ft8.stage {
                        crate::ft8::Ft8Stage::Idle => "idle",
                        crate::ft8::Ft8Stage::Cq => "cq",
                        crate::ft8::Ft8Stage::Call => "call",
                        crate::ft8::Ft8Stage::Report => "rpt",
                        crate::ft8::Ft8Stage::RReport => "rrpt",
                        crate::ft8::Ft8Stage::Rr73 => "rr73",
                        crate::ft8::Ft8Stage::Send73 => "73",
                        crate::ft8::Ft8Stage::FreeText => "ftxt",
                    };
                    let _ = ufmt::uwrite!(
                        fl,
                        " on=1 stage={} hz={} rows={} slot_ms={} tries={} par={} auto={}",
                        st_s,
                        h.ft8.tx_audio_hz,
                        h.ft8.row_count,
                        (h.utc_sec % 15) * 1000 + h.utc_ms_in_sec as u32,
                        h.ft8.tries,
                        h.ft8.tx_parity,
                        h.auto_answer as u8
                    );
                    if h.ft8.peer_len > 0 {
                        fl.push(b" peer=");
                        q(fl, h.ft8.peer_bytes());
                    }
                    if h.ft8.last_tx_len > 0 {
                        fl.push(b" txmsg=");
                        q(fl, h.ft8.last_tx_bytes());
                    }
                }
                if let Some((cd, corr)) = h.ft8.cal_corr {
                    if cd == h.active_dial() {
                        let _ = ufmt::uwrite!(fl, " cal_hz={} cal_snr={}", corr, h.ft8.cal_last_snr);
                    }
                }
                if h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
                    fl.push(b" cal_busy=1");
                }
            }
        }
        if (h.ft8_mode && (pid == "rad950.operate" || pid == "rad950.active"))
            || h.scatter_mode
            || (h.aux_rx_mode && h.aux_mode % 6 == 0)
        {
            for i in 0..(h.ft8.row_count as usize).min(8) {
                let r = &h.ft8.rows[i];
                if let Some(fl) = d.ln() {
                    let _ = ufmt::uwrite!(fl, "ft8_row {} {}dB {}Hz ", i, r.snr_db, r.audio_hz);
                    q(fl, r.text_bytes());
                }
            }
        }
        if h.wspr_mode {
            if let Some(wl) = d.ln() {
                let _ = ufmt::uwrite!(
                    wl,
                    "wspr on=1 bcn={} hz={} dbm={} duty={} rows={} slot_ms={} tx_n={} drift={} mon={}",
                    h.wspr.beacon_on as u8,
                    h.wspr.tx_audio_hz,
                    h.wspr.tx_dbm,
                    h.wspr.duty.label(),
                    h.wspr.row_count,
                    (h.utc_sec % 120) * 1000 + h.utc_ms_in_sec as u32,
                    h.wspr.tx_count,
                    h.wspr_drift_mhpm,
                    h.spk_monitor as u8
                );
                if let Some((cd, corr)) = h.ft8.cal_corr {
                    if cd == h.active_dial() {
                        let _ = ufmt::uwrite!(wl, " cal_hz={} cal_snr={}", corr, h.ft8.cal_last_snr);
                    }
                }
                if h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
                    wl.push(b" cal_busy=1");
                }
            }
            if pid == "rad950.operate" || pid == "rad950.active" {
                for i in 0..(h.wspr.row_count as usize).min(6) {
                    let r = &h.wspr.rows[i];
                    if let Some(wl) = d.ln() {
                        let cs = core::str::from_utf8(r.call_bytes()).unwrap_or("?");
                        let gs = core::str::from_utf8(&r.grid).unwrap_or("----");
                        let _ = ufmt::uwrite!(
                            wl,
                            "wspr_row {} {} {} {}dBm {}dB {}Hz drift={}",
                            i,
                            cs,
                            gs,
                            r.dbm,
                            r.snr_db,
                            r.audio_dhz / 10,
                            r.drift_hz
                        );
                    }
                }
            }
        }
        if h.scatter_mode {
            if let Some(sl) = d.ln() {
                let sub = h.scatter_sub % 7;
                let mut msg_b = [0u8; 32];
                let msg_n = h.scatter_format_msg(&mut msg_b);
                let _ = ufmt::uwrite!(
                    sl,
                    "scatter sub={} band_idx={} odd={} arm={} mon={} tx={} msg=",
                    sub,
                    h.scatter_dial_idx % (crate::rad950::SCATTER_DIALS.len() as u8),
                    h.scatter_tx_odd as u8,
                    h.scatter_tx_armed as u8,
                    h.spk_monitor as u8,
                    h.tx_in_flight as u8
                );
                q(sl, &msg_b[..msg_n]);
            }
        }
        if pid == "rad950.active" {
            if let Some(al) = d.ln() {
                let mode_s = match h.engine.mode() {
                    ferrite_core::rad950::OpMode::Monitor => "monitor",
                    ferrite_core::rad950::OpMode::AutoCq { .. } => "cq",
                    ferrite_core::rad950::OpMode::Pounce => "pounce",
                };
                let mut tb = [0u8; 6];
                let tn = h.target_peer.map_or(0, |p| p.decode(&mut tb));
                let ts = if tn > 0 { core::str::from_utf8(&tb[..tn]).unwrap_or("?") } else { "-" };
                let _ = ufmt::uwrite!(
                    al,
                    "rad950_active mode={} target={} kind={} saved_ack={}",
                    mode_s,
                    ts,
                    h.tx_frame_kind,
                    h.saved_ack as u8
                );
            }
        } else if pid.starts_with("rad950.chat") || h.chat.is_open() {
            if let Some(cl) = d.ln() {
                let ph = match h.chat.phase {
                    crate::rad950_chat::ChatPhase::Idle => "idle",
                    crate::rad950_chat::ChatPhase::Inviting => "inviting",
                    crate::rad950_chat::ChatPhase::IncomingInvite => "incoming",
                    crate::rad950_chat::ChatPhase::Active => "active",
                };
                let mut pb = [0u8; 6];
                let pn = if h.chat.peer.raw() != 0 { h.chat.peer.decode(&mut pb) } else { 0 };
                let ps = if pn > 0 { core::str::from_utf8(&pb[..pn]).unwrap_or("?") } else { "-" };
                let _ = ufmt::uwrite!(
                    cl,
                    "rad950_chat phase={} peer={} call_dial={} chat_dial={} n={} top={} sel={}",
                    ph,
                    ps,
                    h.chat.calling_dial_hz10,
                    h.chat.chat_dial_hz10,
                    h.chat.entry_count,
                    s.top,
                    s.sel
                );
            }
            for i in 0..(h.chat.entry_count as usize).min(crate::rad950_chat::CHAT_LOG_CAP) {
                let e = &h.chat.entries[i];
                if let Some(ml) = d.ln() {
                    let dir = if e.from_me { "out" } else { "in" };
                    let st = match e.status {
                        crate::rad950_chat::ChatDelivery::None => "-",
                        crate::rad950_chat::ChatDelivery::Queued => "queued",
                        crate::rad950_chat::ChatDelivery::Sending { .. } => "sending",
                        crate::rad950_chat::ChatDelivery::AwaitingAck => "wait_ack",
                        crate::rad950_chat::ChatDelivery::Delivered => "delivered",
                        crate::rad950_chat::ChatDelivery::Incomplete => "incomplete",
                        crate::rad950_chat::ChatDelivery::Cancelled => "cancelled",
                    };
                    let _ = ufmt::uwrite!(ml, "rad950_msg {} {} ", dir, st);
                    q(ml, e.bytes());
                }
            }
        } else if pid == "rad950.log" || pid == "rad950.log_detail" {
            let mut page = [None; 4];
            let cnt = h.store.read_newest(s.top as u16, h.log_grid_filter, &mut page);
            for rec in page.iter().take(cnt).flatten() {
                if let Some(ll) = d.ln() {
                    let ps = core::str::from_utf8(rec.peer_bytes()).unwrap_or("?");
                    let gs = core::str::from_utf8(&rec.peer_grid).unwrap_or("----");
                    let _ = ufmt::uwrite!(
                        ll,
                        "rad950_log {} {} rx={}dB tx={}dB",
                        ps,
                        gs,
                        rec.rx_snr_db,
                        rec.tx_snr_db
                    );
                }
            }
        } else if pid == "rad950.menu" || pid == "rad950.setup" {
            if let Some(sl) = d.ln() {
                let _ = ufmt::uwrite!(sl, "rad950_nav sel={} top={} sub={}", s.sel, s.top, s.sub);
            }
        }
    }
    if let Some((soft_slot, sc)) = app.rad950_host().and_then(|h| {
        (h.profile.coop_rx == crate::rad950::CoopRxMode::Capture).then_some(h.last_soft).flatten()
    }) {
        if let Some(sl) = d.ln() {
            let _ = ufmt::uwrite!(
                sl,
                "rad950_soft slot={} hz={} ms={} snr={} sc={} llr=",
                soft_slot,
                sc.audio_hz,
                sc.time_offset_ms,
                sc.snr_db,
                sc.sync_score
            );
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for &b in &sc.llrs_4bit {
                sl.push(&[HEX[(b >> 4) as usize], HEX[(b & 0x0F) as usize]]);
            }
        }
    }
    for r in &rows[..n.min(4)] {
        if let Some(pl) = d.ln() {
            let mut cb = [0u8; 6];
            let cn = r.peer.decode(&mut cb);
            let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
            let gb = decode_grid4(r.grid4).unwrap_or(*b"----");
            let gs = core::str::from_utf8(&gb).unwrap_or("----");
            let _ = ufmt::uwrite!(pl, "rad950_peer {} {} {}dB", cs, gs, r.snr_db);
        }
    }
}

#[inline(never)]
fn sat_emit_passes(app: &App, d: &mut Desc, cur_p: Option<ferrite_core::sat::pass::Pass>) {
    let now = app.sat_now().unwrap_or(0);
    let alarm = app.sat_data().alarm();
    for i in 0..8usize {
        let Some(pp) = screens::sat::shown_all_nth(app, i) else { break };
        let Some(so) = app.sat_data().sat(pp.sat) else { continue };
        let pr = app.sat_data().prefs(pp.sat);
        let lin = so.tp(pr.tp).or(so.tp(0)).is_some_and(|tp| tp.kind == ferrite_core::sat::Kind::Linear) as u8;
        let sel = cur_p.is_some_and(|c| c.sat == pp.sat && c.aos.abs_diff(pp.aos) < 120) as u8;
        let bell = if alarm.is_some_and(|a| a.sat == pp.sat && a.aos.abs_diff(pp.aos) < 120) { app.sat.alarm_lead } else { 0 };
        if let Some(pl) = d.ln() {
            let _ = uwrite!(pl, "sat_pass {} ", i);
            q(pl, so.name());
            let _ = uwrite!(
                pl,
                " up={} aos={} los={} max={} dur={} lin={} sel={} bell={}",
                pp.up(now) as u8,
                pp.aos,
                pp.los(),
                pp.max_el,
                (pp.dur as u32 + 30) / 60,
                lin,
                sel,
                bell
            );
        }
    }
}

#[inline(never)]
fn sat_emit_pass_detail<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) -> Option<ferrite_core::sat::pass::Pass> {
    use ferrite_core::sat::look;
    let (p, sat, t, pr) = app.sat_cur()?;
    let now = app.sat_now().unwrap_or(0);
    if let Some(l) = d.ln() {
        l.push(b"pass ");
        q(l, sat.name());
        if let Some((down, up)) = screens::sat::pass_freqs(app) {
            l.push(b" down=");
            mhz(l, down);
            l.push(b" up=");
            mhz(l, up);
        }
        let _ = uwrite!(l, " tone={}.{}", t.tone / 10, t.tone % 10);
        kn(l, "hd", pr.hd as u32);
        let _ = uwrite!(l, " trim={}", pr.trim as i32 * 10);
        kns(l, "tp power uhf_only up_now max", &[pr.tp as u32 + 1, pr.power as u32, pr.uhf_only as u32, p.up(now) as u32, p.max_el as u32]);
    }
    let at = if p.up(now) || now > p.los() { now } else { p.aos };
    let lk = app.sat_data().look(p.sat, at).unwrap_or_default();
    let lk1 = app.sat_data().look(p.sat, at.saturating_add(1)).unwrap_or(lk);
    let mut daz = lk1.az - lk.az;
    if daz > 180.0 { daz -= 360.0; } else if daz < -180.0 { daz += 360.0; }
    let az_i = ((lk.az + 0.5) as i32).rem_euclid(360);
    let el_i = lk.el.max(-90.0).min(90.0) as i32;
    let daz_10 = (daz * 10.0) as i32;
    let mag_i = match app.sat_data().declination() {
        Some(dc) => look::magnetic(lk.az, dc) as i32,
        None => -1,
    };
    let (sun_a, sun_u) = match app.sat.here.map(|(a, o, h)| look::Observer::new(a, o, h).sun(at)).filter(|sp| sp.1 > 10.0) {
        Some(sp) => {
            let (ac, ud) = look::from_sun((lk.az, lk.el), sp);
            (ac as i32, ud as i32)
        }
        None => (999, 999),
    };
    let (rssi, open) = match cx.live.mode {
        ferrite_core::msg::ModeLive::Sat { rssi, open } => (rssi, open as u8),
        _ => (-127, 0),
    };
    let lin = (t.kind == ferrite_core::sat::Kind::Linear) as u8;
    let keyed = (app.radio.keyed == Some(crate::sat::SAT_SLOT)) as u8;
    if let Some(l) = d.ln() {
        let _ = uwrite!(
            l,
            "sat_look az={} el={} daz={} mag={} sun_a={} sun_u={} aos={} los={} now={} tmax={} rssi={} open={} lin={} ntp={} arm={}.{} keyed={}",
            az_i, el_i, daz_10, mag_i, sun_a, sun_u, p.aos, p.los(), now, p.tmax, rssi, open, lin, sat.ntp, t.arm / 10, t.arm % 10, keyed
        );
    }
    if let Some(l) = d.ln() {
        l.push(b"sat_nom dn=");
        mhz(l, t.down);
        l.push(b" up=");
        mhz(l, t.up);
        l.push(b" tps=\"");
        for i in 0..sat.ntp.min(5) {
            if let Some(tp) = sat.tp(i) {
                if i > 0 { l.push(b"|"); }
                let _ = uwrite!(l, "{}:{}", i + 1, tp.kind.name());
            }
        }
        l.push(b"\"");
    }
    if let Some(l) = d.ln() {
        l.push(b"sat_arc \"");
        let dur = (p.dur as u32).max(6);
        for k in 0..7u32 {
            let ts = p.aos + (dur * k) / 6;
            let lp = app.sat_data().look(p.sat, ts).unwrap_or_default();
            if k > 0 { l.push(b","); }
            let _ = uwrite!(l, "{}:{}", ((lp.az + 0.5) as i32).rem_euclid(360), lp.el.max(0.0) as i32);
        }
        l.push(b"\"");
    }
    Some(p)
}

#[inline(never)]
fn sat_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, s: &screens::sat::SatScr, d: &mut Desc) {
    use ferrite_core::sat::data::State;
    let sh = screens::sat::shown_list(app, s);
    if let Some(l) = d.ln() {
        l.push(b"sat");
        let st: &[u8] = match sh.state {
            State::Ready => b"ready",
            State::Busy => b"busy",
            State::NoSats => b"no-sats",
            State::NoPosition => b"no-position",
            State::NoClock => b"no-clock",
        };
        kq(l, "state", st);
        kn(l, "done", sh.done as u32);
        kn(l, "all", sh.all as u32);
        kn(l, "passes", sh.rows as u32);
        kn(l, "alarm", app.sat.alarm_lead as u32);
        kn(l, "picker", s.picker as u32);
        kn(l, "min_el", app.min_el() as u32);
    }
    // SAT-22: the satellite's options, as the options pages give theirs
    if s.opt != 0 {
        for (i, (name, _)) in screens::sat::OPT_ROWS.iter().enumerate() {
            let mut v = Buf::<16>::new();
            screens::sat::opt_value(app, s.sat, i as u8 + 1, &mut v);
            row(d, i as u8 + 1, name.as_bytes(), v.as_bytes(), i as u8 + 1 == s.opt, false, false);
        }
        row(d, 0, b"Full menu", b">", false, false, false);
        return;
    }
    if screens::sat::page_id(s) == "SatList" || screens::sat::page_id(s) == "SatAlarm" {
        for i in sh.top as usize..(sh.top as usize + 11).min(sh.rows as usize) {
            let (mut n, mut v) = (Buf::<16>::new(), Buf::<32>::new());
            if screens::sat::row_text(app, s, i, &mut n, &mut v) {
                row(d, i as u8 + 1, n.as_bytes(), v.as_bytes(), i == sh.sel as usize, false, false);
            }
        }
        sat_emit_passes(app, d, None);
        return;
    }
    let cur = sat_emit_pass_detail(app, cx, d);
    sat_emit_passes(app, d, cur);
}

fn hf_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, h: screens::hf::Hf, d: &mut Desc) {
    let v = h.shown(app, cx.live);
    if let Some(pct) = v.loading {
        if let Some(l) = d.ln() {
            l.push(b"hf");
            kn(l, "loading", pct as u32);
        }
        return;
    }
    if let Some((sel, vals)) = &v.menu {
        for (i, (name, val)) in screens::hf::option_names().zip(vals).enumerate() {
            row(d, i as u8 + 1, name.as_bytes(), val.as_bytes(), i as u8 == *sel, false, false);
        }
        row(d, 0, b"Full menu", b">", false, false, false);
        return;
    }
    if let Some(l) = d.ln() {
        l.push(b"hf freq=");
        mhz(l, app.settings().hf.freq);
        kq(l, "band", v.band.as_bytes());
        kq(l, "rx", v.rx.as_bytes());
        kq(l, "mode", v.mode.as_bytes());
        kq(l, "step", v.step.as_bytes());
        kq(l, "bw", v.bw.as_bytes());
        kq(l, "bfo", v.bfo.as_bytes());
        kq(l, "signal", v.signal.as_bytes());
        kq(l, "entry", v.entry.as_bytes());
        kns(l, "tx seek", &[v.tx as u32, v.seeking as u32]);
    }
}

/// The crossband repeater (XB-2, XB-17): `xb running=0 cell=N`, each side (`row 0 "Side 1" "A 145.49500"`), the
/// grid as rows and XB-2's checks (`check ok|warn|fail "text"`); running, `xb running=1 state=N by=WHO side1=A
/// side2=B pass=S passes=N listen=0|1 ab=N ba=N` (XB-20.6, XB-15, XB-16: the strip's columns each way) and the four
/// cells as rows.
fn xb_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, c: screens::xb::Crossband, d: &mut Desc) {
    use screens::xb;
    if xb::running(app) {
        let x = match cx.live.mode {
            ferrite_core::msg::ModeLive::Xb(x) => x,
            _ => Default::default(),
        };
        let cfg = app.settings().xb;
        if let Some(l) = d.ln() {
            // XB-20.6: who started it; XB-15: SIDE1 listening; XB-16: the strip's columns each way
            l.push(b"xb running=1");
            kn(l, "state", x.state as u32);
            let _ = uwrite!(l, " by={} side1={} side2={}", xb::by_word(app.radio.xb_by), letter(cfg.side1) as char, letter(cfg.side2) as char);
            let (ab, ba) = (x.strip.iter().filter(|&&v| v > 0).count() as u32, x.strip.iter().filter(|&&v| v < 0).count() as u32);
            kns(l, "pass passes listen ab ba", &[x.pass_s as u32, x.passes as u32, (app.radio.xb_by & xb::LISTEN != 0) as u32, ab, ba]);
        }
        for (name, v) in xb::CELLS.iter().zip(xb::cells(&cfg, &x)) {
            row(d, 0, name, v.as_bytes(), false, false, false);
        }
        return;
    }
    let (sides, grid, checks) = xb::start_shown(app, if const { ferrite_core::model::FIXED_SUPPLY } { ferrite_core::model::decivolts(cx.dev.battery_mv) } else { cx.dev.battery_pct });
    if let Some(l) = d.ln() {
        l.push(b"xb running=0");
        kn(l, "cell", c.cell as u32);
    }
    for (i, s) in sides.iter().enumerate() {
        if let Some(l) = d.ln() {
            let _ = uwrite!(l, "row 0 \"Side {}\" \"{} ", i + 1, letter(*s) as char);
            mhz(l, app.slot(*s).freq());
            l.push(b"\"");
            if c.cell == i as u8 {
                l.push(b" sel");
            }
        }
    }
    for (i, (name, v)) in xb::grid_names().iter().zip(&grid).enumerate() {
        row(d, 0, name.as_bytes(), v.as_bytes(), c.cell as usize == 2 + i, false, false);
    }
    for (k, t) in &checks {
        if let Some(l) = d.ln() {
            l.push(["check ok ", "check warn ", "check fail "][*k as usize % 3].as_bytes());
            q(l, t.as_bytes());
        }
    }
}

/// The zones page (CHAN-27 to CHAN-30): `head`, the Nearby row and the zone rows on the page (`row 0 "name" "value"`
/// with `kind=nearby` or `kind=zone` and `chips="A SCAN HID"`), the preview (`preview "NAME" "state"`, a `pvrow
/// "name" "place" "freq"` per channel, `pvfoot "..."`); the zone editor's rows as a list's.
fn zones_lines<S: ChannelStore>(app: &App, cx: &Cx<S>, z: screens::zones::Zones, d: &mut Desc) {
    use screens::zones::*;
    let st = cx.store;
    if let Some(r) = z.edit() {
        for i in 0..EDITOR_ROWS {
            let (label, v, dot) = editor_row(st, z.cur.sel, i);
            row(d, 0, label.as_bytes(), v.as_bytes(), i as u8 == r, dot, false);
        }
        return;
    }
    if let Some(l) = d.ln() {
        l.push(b"head ");
        q(l, head_text(st).as_bytes());
    }
    let near = nearby_now(app, st);
    let on_near = z.on_nearby() && near.is_some();
    if let Some(n) = near {
        if let Some(l) = d.ln() {
            let mut p = Buf::<12>::new();
            crate::screens::lists::place_text(n.m, n.deg, app.settings().units, &mut p);
            l.push(b"row 0 \"Nearby\" ");
            q(l, p.as_bytes());
            if on_near {
                l.push(b" sel");
            }
            l.push(b" kind=nearby");
        }
    }
    let (n, local) = list_n(app, st);
    let keep = keep(st, local);
    let vis = zone_rows(near.is_some());
    let cur = z.cur.shown(n, vis, &keep);
    cur.rows(n, vis, &keep, |_, i| {
        let zone = zid(st, i);
        let r = ZoneRow::of(app, st, zone);
        if let Some(l) = d.ln() {
            l.push(b"row 0 ");
            q(l, r.name.as_bytes());
            let _ = uwrite!(l, " \"{}\"", r.count);
            if !on_near && i == cur.sel {
                l.push(b" sel");
            }
            if r.count == 0 {
                l.push(b" grey");
            }
            l.push(if zone == crate::local::LOCAL { b" kind=local" } else { b" kind=zone" }); // CHAN-34
            let mut c = Buf::<16>::new();
            r.chip_words(&mut c);
            kq(l, "chips", c.as_bytes());
        }
    });
    let p = if on_near {
        preview_nearby(app, st)
    } else if (0..n).any(keep) {
        preview_zone(app, st, zid(st, cur.sel))
    } else {
        return;
    };
    if let Some(l) = d.ln() {
        l.push(b"preview ");
        q(l, p.head.as_bytes());
        sq(l, p.state.as_bytes());
    }
    for r in p.rows.iter().flatten() {
        if let Some(l) = d.ln() {
            l.push(b"pvrow ");
            q(l, r.name.as_bytes());
            sq(l, r.place.as_bytes());
            sq(l, r.freq.as_bytes());
        }
    }
    if let Some(l) = d.ln() {
        l.push(b"pvfoot ");
        q(l, p.foot.as_bytes());
    }
}

/// A question with its options in the hint bar: `ask "title" ...`.
fn ask(d: &mut Desc, what: &[u8], tail: &[u8], text: &[u8]) {
    if let Some(l) = d.ln() {
        l.push(b"ask ");
        let mut t = Buf::<48>::new();
        t.push(what);
        t.push(tail);
        q(l, t.as_bytes());
        kq(l, "text", text);
    }
}

/// ` slot=A` (or HF).
fn slot_word(l: &mut Line, s: u8) {
    if (s as usize) < SLOTS {
        let _ = uwrite!(l, " slot={}", letter(s) as char);
    } else {
        l.push(b" slot=HF");
    }
}

/// Home's card for slot `s`, as [`screens::home`] draws it (HOME-4): the header, the state, the frequency or
/// the channel's name, the chips and the S-meter.
/// APRS-17.4 (decision 313): the large APRS card's rows on their own line while C is the APRS slot: `aprs_card`
/// with `priority=` (beside the state while C shares the VHF chip, APRS-21), `r1=` – `r3=` (the station rows as
/// "call|age|distance"), `unread=` and `from=` (APRS-17.2.4), `fate=` (APRS-17.2.3), `bottom=` (the beacon row),
/// `nofix=1` (APRS-17.2.5). The card line is near its room.
#[inline(never)]
fn aprs_card_line<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) {
    let Some(k) = app.aprs_card(cx.store.data()) else { return };
    let Some(l) = d.ln() else { return };
    l.push(b"aprs_card");
    if let Some((t, _)) = app.aprs_priority() {
        kq(l, "priority", t.as_bytes());
    }
    for (i, r) in k.rows[..k.rows_n as usize].iter().enumerate() {
        let mut b = Buf::<40>::new();
        let _ = uwrite!(b, "{}|{}|{}", screens::lists::Txt(r.call.as_bytes()), screens::lists::Txt(r.age.as_bytes()), screens::lists::Txt(r.right.as_bytes()));
        kq(l, ["r1", "r2", "r3"][i], b.as_bytes());
    }
    if k.unread > 0 {
        kn(l, "unread", k.unread as u32);
        kq(l, "from", k.unread_from.as_bytes());
    }
    if !k.fate.is_empty() {
        kq(l, "fate", k.fate.as_bytes());
    }
    kq(l, "bottom", k.bottom.as_bytes());
    if k.nofix {
        kn(l, "nofix", 1);
    }
}

/// SQL-19.4: `aprs_sq opens=N short=N spikes=N settle=N`, the APRS squelch's counts since power-on, on its own
/// line (the card C line is near Live View's room), while C is the APRS slot.
#[inline(never)]
fn aprs_sq_line<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) {
    if app.aprs_holder().is_none() {
        return;
    }
    let Some(l) = d.ln() else { return };
    let q = cx.live.aprs_sq;
    l.push(b"aprs_sq");
    kns(l, "opens short spikes settle", &[q.opens as u32, q.short as u32, q.spikes as u32, q.settle as u32]);
}

#[inline(never)]
fn card<S: ChannelStore>(app: &App, cx: &Cx<S>, s: u8, d: &mut Desc) {
    let Some(l) = d.ln() else { return };
    let lv = cx.live.slots[s as usize];
    let cfg = app.card_cfg(s, *app.slot(s).cfg(), cx.live, cx.store); // SCAN-28: a channel scan's stop
    let _ = uwrite!(l, "card {}", letter(s) as char);
    kn(l, "active", (s == app.active) as u32);
    let mut head = Buf::<32>::new();
    app.head_text(s, cx.live, cx.store, &mut head);
    kq(l, "head", head.as_bytes());
    let state = app.state(s, cx.live).0;
    kq(l, "state", state.as_bytes());
    // TSRCH-13, DEC-6.1: the tone hint or the DTMF heard as the card draws it ("Heard 88.5", "DTMF 101#")
    let mut h = Buf::<24>::new();
    if screens::shared::wide_state(state, &lv, cfg.rx_tone, &mut h) {
        kq(l, "hint", h.as_bytes());
    }
    l.push(b" freq=");
    mhz(l, app.shown_freq(s, cx.live));
    let name = app.card_name(s, cx.live, cx.store);
    kq(l, "name", name.as_bytes());
    if lv.hits > 0 && !app.aprs_slot(s) {
        // LINK-19.4: the scan's hits, as the card shows them ("4 hits"); the APRS card shows none (APRS-17), and
        // without them APRS-29.2's Tracker line fits Live View (LINE_ROOM)
        kn(l, "hits", lv.hits as u32);
    }
    // LINK-19.4, HOME-4.1: the scan's last hit as the value line draws it ("last 119.500" or the channel's name)
    if lv.scanning && lv.hits > 0 && lv.last_hit != app.shown_freq(s, cx.live) {
        let hn = app.hit_name(s, cx.live, cx.store);
        if hn.is_empty() {
            kq(l, "lasthit", w::freq3(lv.last_hit).as_bytes());
        } else {
            kq(l, "lasthit", hn.as_bytes());
        }
    }
    let kind = screens::home::card_kind(app, s);
    if kind == 1 {
        // APRS-17: the APRS card shows no mode, tone or shift chips, but the last heard and the beacon lines and
        // the stations heard; C's own VFO (AM, say) is put aside meanwhile, so its chips would mislead.
        let data = cx.store.data();
        let mut last = Buf::<80>::new();
        match app.aprs_card(data).filter(|k| matches!(k.holder, crate::aprs::Holder::Mode | crate::aprs::Holder::Frames | crate::aprs::Holder::Pager)) {
            // LINK-19.4: APRS mode's bottom line as drawn (the last heard since power-on, APRS-17.2)
            Some(k) => last.push(k.line.as_bytes()),
            None => crate::aprs::last_text(data, &mut last),
        }
        let mut beacon = Buf::<28>::new();
        app.beacon_text(data, &mut beacon);
        // APRS-29.2: Tracker decodes nothing, so its card has no last heard and no counts (its rows are `line=`)
        let tracker = app.aprs_holder() == Some(crate::aprs::Holder::Beacon);
        let pager = app.aprs_holder() == Some(crate::aprs::Holder::Pager); // DEC-20.2: `last` is the newest page
        if !tracker {
            kq(l, "last", last.as_bytes());
        }
        kq(l, "beacon", beacon.as_bytes());
        if !tracker && !pager {
            let (boot, hour, _) = app.heard_counts(data);
            kns(l, "heard hour", &[boot as u32, hour as u32]); // APRS-17.2: the card's counts, since power-on and in the last hour
        }
        let digi = data.beacon().digi;
        if !digi.is_empty() {
            kq(l, "digi", digi.as_bytes()); // APRS-36
        }
        // APRS-17 (decision 181): what holds C, the beacon power, the beacon's countdown "m:ss" or why there is
        // none (`next`, only while automatic beacons are on); KISS's port and counts; beacons' bottom line.
        // Short, as the line holds 256 bytes and `last` may take 80.
        if let Some(k) = app.aprs_card(data) {
            l.push(b" holder=");
            l.push(k.holder.word().as_bytes());
            kq(l, "power", k.power.as_bytes());
            if !k.next.is_empty() {
                kq(l, "next", k.next.as_bytes());
            }
            match k.holder {
                crate::aprs::Holder::Kiss => {
                    let (sent, heard) = data.kiss_counts();
                    kq(l, "port", k.right.as_bytes());
                    kns(l, "sent frames", &[sent as u32, heard as u32]);
                }
                crate::aprs::Holder::Beacon => kq(l, "line", k.line.as_bytes()),
                crate::aprs::Holder::Pager => kn(l, "pages", app.pages_boot as u32), // DEC-20.2
                // LINK-19.4: which count the small card shows now (APRS-17.2: "14 heard", 1 "3 /hr")
                crate::aprs::Holder::Mode | crate::aprs::Holder::Frames => kn(l, "turn", 0), // LINK-83: APRS mode's card // APRS-17.2.1: the small card no longer flips
            }
            if app.aprs_shared().is_some() {
                // 1 APRS first, 2 A·B first (APRS-21, WATCH-17.3; the header says which, `aprs_card priority=`)
                kn(l, "shared", 1 + (app.settings().aprs_share != 0) as u32);
            }
        }
    }
    let (mut m, mut t, mut o) = (Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new());
    mode_chip(&cfg, &mut m);
    card_tone(&cfg, &mut t);
    shift_chip(&cfg, &mut o);
    if kind != 1 {
        kq(l, "mode", m.as_bytes());
        kq(l, "tone", t.as_bytes());
        kq(l, "shift", o.as_bytes());
        // HOME-4.2: the chip as drawn, "No TX" where PTT can never transmit
        kq(l, "power", crate::screens::transmit::power_name(app, s).as_bytes());
    }
    // HOME-19: the channel's distance and direction as drawn ("NE 2.3km"): under a name on the watch and single
    // layouts, on the value line where it fits on the activity layout (a landscape screen's rows: under a name)
    let pl = screens::home::place_now(app, s, cx.live, cx.store);
    let fits = match app.home_layout() {
        2 if const { ferrite_ui::panel::W <= ferrite_ui::panel::H } => screens::layouts::place_fits(pl.as_bytes(), t.as_bytes(), crate::screens::transmit::power_name(app, s).as_bytes()),
        // the watch layout's big card: after a split's TX frequency where it fits (ferrite#682)
        0 if const { ferrite_ui::panel::W <= ferrite_ui::panel::H } && s == app.active => {
            !name.is_empty() && screens::home::place_beside(app.label(s, app.shown_freq(s, cx.live)), screens::home::split_tx(&cfg, lv.scanning).as_bytes(), pl.as_bytes(), ferrite_ui::panel::W - 14)
        }
        0..=2 => !name.is_empty(),
        _ => false,
    };
    if !pl.is_empty() && fits {
        kq(l, "place", pl.as_bytes());
    }
    // SQL-12.3: the card's signal as drawn, S-units or dBm (0 7 3 1)
    if app.set.smeter_dbm {
        kq(l, "s", w::dbm_text(lv.rssi).as_bytes());
    } else {
        kq(l, "s", w::s_text(lv.rssi).as_bytes());
    }
    kns(l, "meter rx scan", &[w::meter_level(lv.rssi) as u32, lv.squelch_open as u32, lv.scanning as u32]);
    l.push(match kind {
        1 => b" kind=aprs".as_slice(),
        2 => b" kind=broadcast",
        _ => b" kind=slot",
    });
}

/// A broadcast card's report after its `card` line (BCR-26): `bcast A "RDS text" stereo=1 dbuv=48 snr=24` (the
/// text empty: "No RDS"; while another slot plays it, where it plays).
#[inline(never)]
fn bcast_line<S: ChannelStore>(app: &App, cx: &Cx<S>, s: u8, d: &mut Desc) {
    if screens::home::card_kind(app, s) != 2 {
        return;
    }
    let Some(l) = d.ln() else { return };
    let (stereo, rssi, snr, text, _, _) = screens::home::bcast_shown(app, cx.live, s);
    let _ = uwrite!(l, "bcast {} ", letter(s) as char);
    q(l, text.as_bytes());
    kns(l, "stereo dbuv snr", &[stereo as u32, rssi as u32, snr as u32]);
}

/// The screen's stable id: its [`Screen`] variant.
pub fn id(s: Screen) -> &'static str {
    match s {
        Screen::Home => "Home",
        Screen::Edit(_) => "Edit",
        Screen::QGrid(_) => "AprsQuick",
        Screen::Quick(_) => "Quick",
        Screen::Advanced(_) => "More",
        Screen::Status(_) => "Status",
        Screen::Entry(_) => "Entry",
        Screen::ChEdit(_) => "ChEdit",
        Screen::Value(_) => "Value",
        Screen::Tones(_) => "Tones",
        Screen::Sstv(_) => "Sstv",
        Screen::Acars(_) => "Acars",
        Screen::Fox(_) => "Fox",
        Screen::Text(_) => "Text",
        Screen::Save(_) => "Save",
        Screen::Confirm(_) => "Confirm",
        Screen::Shortcut(_) => "Shortcut",
        Screen::Transmit(_) => "Transmit",
        Screen::TxRefused(_) => "TxRefused",
        Screen::Emergency(_) => "Emergency",
        Screen::Scan(_) => "Scan",
        Screen::Scope(_) => "Scope",
        Screen::ToneSearch(_) => "ToneSearch",
        Screen::Counter(_) => "Counter",
        Screen::Crossband(_) => "Crossband",
        Screen::Squelch(_) => "Squelch",
        Screen::Permit(_) => "Permit",
        Screen::Group(_) => "Group",
        Screen::Setup(_) => "Setup",
        Screen::ExtendTx(_) => "ExtendTx",
        Screen::Pin(_) => "Pin",
        Screen::Info(_) => "Info",
        Screen::KeyTest(_) => "KeyTest",
        Screen::Link(_) => "Link",
        Screen::Hf(_) => "Hf",
        Screen::Alert(_) => "Alert",
        Screen::MsgCard(_) => "MsgCard",
        Screen::Coming(_) => "Coming",
        Screen::Log(_) => "Log",
        Screen::Options(_) => "Options",
        Screen::Aprs(_) => "Aprs",
        Screen::AprsSent(_) => "AprsSent",
        Screen::AprsTraffic(_) => "AprsTraffic",
        Screen::Msgs(_) => "Msgs",
        Screen::Compose(_) => "Compose",
        Screen::QuickMsgs(_) => "QuickMsgs",
        Screen::Contacts(_) => "Contacts",
        Screen::Gps(_) => "Gps",
        Screen::Browse(_) => "Browse",
        Screen::Zones(_) => "Zones",
        Screen::ScanLists(_) => "ScanLists",
        Screen::Recall(_) => "Recall",
        Screen::PosEntry(_) => "PosEntry",
        Screen::SameCodes(_) => "SameCodes",
        Screen::AutoReply(_) => "AutoReply",
        Screen::SmartBeacon(_) => "SmartBeacon",
        Screen::Dtmf(_) => "Dtmf",
        Screen::Sat(s) => screens::sat::page_id(&s),
        Screen::Rad950(s) => screens::rad950::page_id(&s),
        Screen::Rtcw(_) => "rtcw",
        Screen::Rfi(_) => "rfi",
        Screen::Phased(_) => "Phased",
        Screen::Rtssb(_) => "rtssb",
        Screen::HiramHub(_) => "HiramHub",
    }
}

// ---- Key names (the terminal's `key`, `ui keys`; tools/ferrite_link.py has the same) ----

/// A key's name: MENU (OK too), BACK, UP, DOWN, LEFT, RIGHT, SLOT, VM, 0-9, STAR, HASH, SIDE1, SIDE2.
pub fn key_name(code: u8) -> &'static str {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    match k::key(code) {
        Some(Key::Menu) => "MENU",
        Some(Key::Exit) => "BACK",
        Some(Key::Up) => "UP",
        Some(Key::Down) => "DOWN",
        Some(Key::Left) => "LEFT",
        Some(Key::Right) => "RIGHT",
        Some(Key::Slot) => "SLOT",
        Some(Key::VfoMem) => "VM",
        Some(Key::Digit(d)) => DIGITS[d as usize % 10],
        Some(Key::Star) => "STAR",
        Some(Key::Hash) => "HASH",
        Some(Key::Side(1)) => "SIDE1",
        Some(Key::Side(_)) => "SIDE2",
        // PTT, the RM-08's front panel and APRS keys: no stock RT-950 code (the RM-08's codes come with its board)
        Some(Key::Ptt(_) | Key::FrontMenu | Key::FrontExit | Key::Push | Key::Band | Key::Dash | Key::Aprs) | None => "",
    }
}

/// Other names a key answers to.
const ALIASES: [(&str, u8); 8] = [("OK", 6), ("EXIT", 9), ("*", 13), ("#", 21), ("PF1", 0), ("PF2", 1), ("ABC", 3), ("V/M", 2)];

/// A key's stock code by name, any case.
pub fn key_code(name: &[u8]) -> Option<u8> {
    let is = |n: &str| n.as_bytes().eq_ignore_ascii_case(name);
    (0..=ferrite_core::link::key::LAST_CODE).find(|&c| is(key_name(c))).or_else(|| ALIASES.iter().find(|(n, _)| is(n)).map(|a| a.1))
}

/// `ui keys`, line `i`: each key's name, its stock code and its other names; then the knob.
pub fn key_line(i: u16, out: &mut Line) -> bool {
    out.clear();
    let codes = ferrite_core::link::key::LAST_CODE as u16 + 1;
    if i == codes {
        out.push(b"knob +N|-N (1-20 steps; + clockwise)");
        return true;
    }
    if i > codes {
        return false;
    }
    let c = i as u8;
    let _ = uwrite!(out, "{} {}", key_name(c), c);
    for (n, a) in ALIASES {
        if a == c {
            out.push(b" ");
            out.push(n.as_bytes());
        }
    }
    true
}

/// LINK-19.6: line `i` of what the radio knows about itself (`ui radio`, the link's `UI` what=4), for Ferrite
/// Console's debug info: the build, the MCU, the SPI flash and the store's mount, calibration, the chips, what is
/// stored, power, GPS, Bluetooth and the last restart. No callsign, position or other personal data. False past the
/// last line.
pub fn radio_line<S: ChannelStore>(app: &App, st: &S, dev: &Device, i: u16, l: &mut Line) -> bool {
    use ferrite_core::msg::{CalFault, CalState};
    let t = &dev.selftest;
    l.clear();
    match i {
        0 => {
            l.push(b"firmware version=");
            l.push(ferrite_core::VERSION.as_bytes());
            l.push(b" build=");
            l.push(ferrite_core::build().as_bytes());
            // SELF-5.1: official
            kns(l, "official tx bench dry region", &[ferrite_core::OFFICIAL as u32, dev.tx_built as u32, dev.bench as u32, app.dry_tx() as u32, app.set.region as u32]);
        }
        1 => {
            let _ = uwrite!(l, "mcu idcode=0x{:x}", t.idcode);
            kn(l, "ok", t.mcu_ok as u32);
            l.push(b" uid=");
            q(l, &ferrite_core::uid::text(t.uid));
            kn(l, "mhz", dev.mcu.mhz as u32);
            if let Some(c) = dev.mcu_temp {
                let _ = uwrite!(l, " temp={}", c);
            }
            kns(l, "stack_free ram_statics decoder_gap", &[dev.stack_free, dev.ram_statics, dev.decoder_gap_ms]);
        }
        2 => {
            let _ = uwrite!(l, "flash id=0x{:x}", t.flash_id);
            kn(l, "mb", t.flash_mb as u32);
            l.push(match t.store {
                1 => b" store=mounted".as_slice(),
                2 => b" store=first_boot",
                3 => b" store=FAILED",
                4 => b" store=other_layout",
                _ => b" store=unknown",
            });
            let own = ferrite_core::layout::LAYOUT_VERSION as u32;
            let found = match st.data().layout_found() {
                0 => own,
                v => v as u32,
            };
            kns(l, "layout found", &[own, found]);
        }
        3 => {
            const _: () = assert!(CalState::CrcMismatch as usize == 4 && CalFault::Unchecked as usize == 6);
            kw(l, "cal state=", "unknown ok blank invalid crc_mismatch", t.cal as usize);
            kw(l, " fault=", "none pa_curve level_order windows trim tone_gain unchecked", t.cal_fault as usize);
            let _ = uwrite!(l, " at={},{},{}", t.cal_at[0], t.cal_at[1], t.cal_at[2]);
            let _ = uwrite!(l, " battery_trim={}", t.battery_trim);
        }
        4 => {
            let _ = uwrite!(l, "chips bk4829=0x{:x}", t.chips);
            kn(l, "si4732", t.si4732 as u32);
            l.push(b" si_rev=");
            let rev = t.si_rev.map(|c| if c.is_ascii_graphic() { c } else { b'.' });
            q(l, &rev);
            kn(l, "ssb_patch", t.ssb_patch as u32);
        }
        5 => {
            l.push(b"data");
            kns(l, "channels zones presets lists_gen", &[st.count() as u32, st.zones() as u32, st.data().presets() as u32, crate::link::lists_gen(st)]);
        }
        6 => {
            l.push(b"power");
            kns(l, "mv pct low cutoff spkmic", &[dev.battery_mv as u32, dev.battery_pct as u32, dev.battery_low as u32, dev.battery_cutoff as u32, dev.spkmic as u32]);
        }
        7 => {
            kw(l, "gps state=", GPS_WORDS, dev.gps as usize);
            kns(l, "sats clock bt_on bt", &[dev.sats as u32, dev.clock_min.is_some() as u32, app.bt_on() as u32, dev.bt as u32]);
        }
        9 => {
            // where the flash's time goes (counters since power-on)
            let [r, rb, p, e, s, w, ps, lf] = ferrite_core::flashstats::all();
            l.push(b"flashwork");
            let spins = ferrite_core::flashstats::SPINS.load(core::sync::atomic::Ordering::Relaxed); // SAFE-8.6
            kns(l, "reads read_kb programs erases suspends wait_ms passes local_finds spins", &[r, rb / 1024, p, e, s, w / 1000, ps, lf, spins]);
        }
        8 => {
            l.push(b"restart");
            l.push(match dev.restart[0] {
                0 => b" after=start".as_slice(),
                1 => b" after=hang",
                _ => b" after=fault",
            });
            if dev.restart[0] > 1 {
                let _ = uwrite!(l, " pc=0x{:x}", dev.restart[0]);
            }
            kn(l, "in_a_row", dev.restart[1]);
            hang_place(l, dev.hung_at, dev.hung_band);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ui::panel::Panel;

    /// SAFE-8.3: the readback's text listener is off the screen, so the regions drawn for it go straight through and
    /// no band buffer (3.75 KB) is made under `App::render_texts`. `tools/stackcheck.py` leaves the bands out of that
    /// path on this account (its `NOT_UNDER`): were the listener on the screen, the readback would stack a band on
    /// the link's frames.
    #[test]
    fn readback_panel_is_offscreen() {
        let mut out = Line::new();
        let mut d = Desc { want: 0, n: 0, out: &mut out, got: false, bare: true };
        let l = Listener { d: &mut d, k: 0, row: None, open: false, on: false, style: (0, 0, 0), win: (0, 0, 0, 0), bg: 0 };
        assert!(l.offscreen());
    }
}
