//! The event log (MENU 0 4 1; manual chapters 24 and 27, INBOX-6 to INBOX-10, MENU-26), and one
//! event's detail (C1, C2). Newest first, unread marked; ◀▶ filter by source with that source's unread count
//! (INBOX-9); OK opens the detail and marks it read; # "Go" tunes the active slot to it (INBOX-10); hold MENU
//! for the log's options (mark all read, clear, decoder settings).

use super::lists::*;
use super::opts::Of;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Event, Op, Src};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Log {
    pub cur: Cursor,
    /// 0 every source, else Src::ALL[filter - 1].
    pub filter: u8,
    /// The detail of the selected event (C2).
    pub detail: bool,
}

crate::screens::shared::mix_fields!(Log { cur, filter, detail });

impl Log {
    pub fn new() -> Self {
        Log { cur: Cursor::default(), filter: 0, detail: false }
    }

    /// DEC-22: Pages, the log on its POCSAG filter.
    pub fn pages() -> Self {
        let i = Src::ALL.iter().position(|&s| s == Src::Pocsag).unwrap_or(0);
        Log { filter: i as u8 + 1, ..Log::new() }
    }

    fn src(self) -> Option<Src> {
        self.filter.checked_sub(1).map(|i| Src::ALL[i as usize])
    }
}

/// The filter: which events show. DEC-4.5: never a long page's later part (its first record shows the page; one
/// whose first record the log has dropped shows nowhere).
/// INBOX-6.2: by the record's head alone (14 bytes, not the whole record).
fn keep<'a>(store: &'a impl ChannelStore, src: Option<Src>) -> impl Fn(u16) -> bool + 'a {
    move |i| store.data().event_head(i).is_some_and(|h| !h.part && src.is_none_or(|s| h.src == s))
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("log");
pub(crate) use layout::LS;

impl View for Log {
    /// KEY-19: ◀▶ filter by source (INBOX-9); in a detail they are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    fn options(self, app: &mut App) -> bool {
        app.open_screen(Of::Log.screen());
        true
    }

    fn name(self) -> &'static str {
        if self.detail { "Event detail" } else { "Event log" }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.detail { b"Event" } else { b"Events" }); // SBAR-5: 8 characters at most
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let n = d.events();
        let k = keep(store, self.src());
        let sel = d.event(self.cur.sel).filter(|_| k(self.cur.sel));
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Left | Key::Right, Short | Repeat) if !self.detail => {
                // INBOX-9: filter by source
                let filter = (self.filter as i32 + if e.key == Key::Right { 1 } else { -1 }).rem_euclid(Src::ALL.len() as i32 + 1) as u8;
                let s = Log { filter, ..self };
                app.screen = Screen::Log(Log { cur: Cursor::first(n, &keep(store, s.src())), ..s });
            }
            (Key::Left | Key::Right, Short | Repeat) => self.knob(app, if e.key == Key::Right { 1 } else { -1 }, store),
            (Key::Menu, Short) if !self.detail && sel.is_some() => {
                d.request(Op::Read(self.cur.sel));
                if let Some(e) = sel {
                    app.event_read(&e); // INBOX-7, DEC-22
                }
                app.screen = Screen::Log(Log { detail: true, ..self });
            }
            // INBOX-10: Go
            (Key::Hash, Short) => match sel {
                Some(e) if e.freq != 0 => app.go_freq(e.freq),
                _ => {}
            },
            (Key::Exit, Short) if self.detail => app.screen = Screen::Log(Log { detail: false, ..self }),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let n = store.data().events();
        let cur = self.cur.step(d, n, ROWS2, &keep(store, self.src()));
        if self.detail && cur.sel != self.cur.sel {
            store.data().request(Op::Read(cur.sel));
            if let Some(e) = store.data().event(cur.sel) {
                app.event_read(&e); // INBOX-7, DEC-22
            }
        }
        app.screen = Screen::Log(Log { cur, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        if self.detail {
            hints!(UD "Next", "#" "Go", "BACK" "List")
        } else {
            hints!("OK" "Open", "#" "Go", LR "Source")
        }
    }
}

fn is_distress(e: &Event) -> bool {
    e.src == Src::Dsc && e.x == 3
}

/// The row's title: who or what. On a list's row a page's capcode is the number alone (DEC-22: the row's tag says
/// POCSAG); the detail names it. A named capcode's name takes its place on both (DEC-24.1: [`crate::pager::page_named`]).
fn title(e: &Event, b: &mut Buf<24>, row: bool) {
    b.clear();
    match e.src {
        Src::Aprs | Src::Ais | Src::Gps | Src::Cw => b.push(e.name.as_bytes()),
        Src::Pocsag if !e.name.is_empty() => b.push(e.name.as_bytes()),
        Src::Pocsag => {
            let _ = if row { uwrite!(b, "{}", e.id) } else { uwrite!(b, "Capcode {}", e.id) };
        }
        Src::Same => b.push(same(e.text.as_bytes()).event.as_bytes()),
        Src::Dsc => {
            let _ = uwrite!(b, "MMSI {}", e.id);
        }
        Src::Dtmf => b.push(e.text.as_bytes()),
        Src::Selcall => {
            let _ = uwrite!(b, "{} {}", Txt(e.name.as_bytes()), e.id);
        }
    }
}

/// The second line: what it said.
fn summary(e: &Event, b: &mut Buf<48>) {
    b.clear();
    match e.src {
        Src::Same => {
            let s = same(e.text.as_bytes());
            let _ = uwrite!(b, "{} areas \u{b7} {}", s.areas, Txt(s.purge.as_bytes()));
        }
        Src::Ais => {
            let _ = uwrite!(b, "{}\u{b0} \u{b7} {}.{} kn", e.x, e.y / 10, e.y % 10);
        }
        Src::Dtmf => {
            let _ = uwrite!(b, "Slot {}", w::LETTERS[e.slot as usize % 3] as char);
        }
        _ => b.push(e.text.as_bytes()),
    }
}

/// A SAME header, decoded: `ZCZC-ORG-EEE-PSSCCC(-PSSCCC)*+TTTT-JJJHHMM-LLLLLLLL-`.
struct Same<'a> {
    org: &'a str,
    event: Buf<32>,
    first_area: &'a [u8],
    areas: usize,
    purge: Buf<12>,
    issued: Buf<24>,
    sender: &'a [u8],
}

/// A SAME event's name for the log (WX-12): the alert's own name (`same::event_name`, one table for both) with each
/// word capitalized, as the detail has always shown it ("Required Weekly Test"); "Alert" for a code not named.
fn same_event(code: &[u8]) -> Buf<32> {
    let mut b = Buf::from(b"Alert");
    if let Some(n) = <&[u8; 3]>::try_from(code).ok().and_then(ferrite_core::same::event_name) {
        b.clear();
        let mut up = true;
        for &c in n.as_bytes() {
            b.push(&[if up { c.to_ascii_uppercase() } else { c }]);
            up = c == b' ';
        }
    }
    b
}

fn same(h: &[u8]) -> Same<'_> {
    let mut s = Same { org: "", event: same_event(b""), first_area: b"", areas: 0, purge: Buf::new(), issued: Buf::new(), sender: b"" };
    let (head, tail) = match h.iter().position(|&c| c == b'+') {
        Some(p) => (&h[..p], &h[p + 1..]),
        None => (h, &b""[..]),
    };
    for (i, part) in head.split(|&c| c == b'-').enumerate() {
        match i {
            0 => {}
            1 => {
                s.org = match part {
                    b"WXR" => "Weather service",
                    b"CIV" => "Civil authority",
                    b"EAS" => "Broadcast station",
                    b"PEP" => "Primary entry point",
                    _ => "",
                }
            }
            2 => s.event = same_event(part),
            _ => {
                if s.areas == 0 {
                    s.first_area = part;
                }
                s.areas += 1;
            }
        }
    }
    let mut t = tail.split(|&c| c == b'-');
    if let Some(p) = t.next().filter(|p| p.len() == 4) {
        let v = |a: &[u8]| a.iter().fold(0u32, |n, &c| n * 10 + c.wrapping_sub(b'0') as u32);
        let (hh, mm) = (v(&p[..2]), v(&p[2..]));
        let _ = match (hh, mm) {
            (0, m) => uwrite!(s.purge, "{} min", m),
            (h, 0) => uwrite!(s.purge, "{} h", h),
            (h, m) => uwrite!(s.purge, "{} h {}", h, m),
        };
    }
    if let Some(p) = t.next().filter(|p| p.len() == 7) {
        let _ = uwrite!(s.issued, "{}:{} UTC, day {}", Txt(&p[3..5]), Txt(&p[5..7]), Txt(&p[..3]));
    }
    s.sender = t.next().unwrap_or(b"");
    s
}

impl Event {
    /// The detail's sub line: the source's long name.
    fn src_text(&self) -> &'static [u8] {
        match self.src {
            Src::Aprs => b"APRS message",
            Src::Pocsag => b"POCSAG pager",
            Src::Same => b"Weather alert (SAME)",
            Src::Dsc => b"Marine DSC",
            Src::Ais => b"AIS position",
            Src::Dtmf => b"DTMF sequence",
            Src::Selcall => b"Selcall",
            Src::Gps => b"Waypoint arrival",
            Src::Cw => b"CW ID",
        }
    }
}

/// Where a wrapped line of `s` ends: before the last space that leaves it whole in `px`, else (a word longer than the
/// line) where it no longer fits. The next line starts after that space.
#[inline(never)]
pub(crate) fn wrap_cut(s: &[u8], px: i32) -> usize {
    let fit = w::start_of(s, &BODY, px).len();
    if fit == s.len() {
        return fit;
    }
    match s[..=fit].iter().rposition(|&c| c == b' ') {
        Some(p) if p > 0 => p,
        _ => fit.max(1),
    }
}

/// Text wrapped on words in the box from (x, y) to (x + w, y_end), 17 px lines; returns the lines used.
pub(crate) fn wrap(lcd: &mut impl Panel, x: i32, y: i32, w: i32, y_end: i32, text: &[u8], c: u16) -> i32 {
    let mut rest = text;
    let mut line = 0;
    while !rest.is_empty() && y + (line + 1) * LS.0 <= y_end {
        let cut = wrap_cut(rest, w);
        let base = y + LS.1 + line * LS.0;
        lcd.text4_rows(x, base, &rest[..cut], &BODY, c, BG, base - INK_UP, base + INK_DOWN); // clear of the line above
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        line += 1;
    }
    line
}

#[cfg(test)]
mod tests {
    /// WX-12: the log names a SAME event from the alerts' one table, each word capitalized as the detail always
    /// showed it; a code the table lacks is "Alert", as is a header without one.
    #[test]
    fn same_event_names_from_the_one_table() {
        for (code, want) in [(&b"TOR"[..], "Tornado Warning"), (b"EAN", "Emergency Action Notification"), (b"RWT", "Required Weekly Test"), (b"TOA", "Tornado Watch")] {
            assert_eq!(super::same_event(code).as_bytes(), want.as_bytes());
        }
        // named for the alert screen, so now in the log too (it said "Alert" for these before)
        assert_eq!(super::same_event(b"FFA").as_bytes(), b"Flash Flood Watch");
        for code in [&b"XYZ"[..], b"", b"TO"] {
            assert_eq!(super::same_event(code).as_bytes(), b"Alert");
        }
    }
}
