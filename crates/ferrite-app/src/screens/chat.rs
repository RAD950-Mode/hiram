//! APRS chat (chapter 25, APRS-61): the messages gathered by station, for Messages ([`super::msgs`]). The message
//! ring holds them in the order they came; here is which of them are each station's newest (the list's rows), and
//! which are with the station whose conversation is open. Both are sets of the store's message indexes, made in one
//! pass over the records' heads when the messages change, so a row is found without reading the ring.

use super::msgs::Msgs;
use super::shared::*;
use crate::data::{Data, Message, Src, AGO_UNKNOWN};
use crate::settings::Text;
use crate::{App, Screen};

/// The most messages the store keeps (its ring's 16 sectors of 31).
const MAX: usize = 496;
const WORDS: usize = MAX.div_ceil(32);

/// Message indexes, newest first.
#[derive(Clone, Copy)]
struct Set([u32; WORDS]);

impl Set {
    const NONE: Set = Set([0; WORDS]);

    fn add(&mut self, i: usize) {
        self.0[i / 32] |= 1 << (i % 32);
    }

    /// The `k`th of the set.
    fn nth(&self, k: u16) -> Option<u16> {
        let mut left = k as u32;
        for (w, &bits) in self.0.iter().enumerate() {
            let n = bits.count_ones();
            if left < n {
                let mut b = bits;
                for _ in 0..left {
                    b &= b - 1;
                }
                return Some((w * 32) as u16 + b.trailing_zeros() as u16);
            }
            left -= n;
        }
        None
    }
}

/// What a list row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum At {
    /// A message to everyone (APRS-6.4), above the rest.
    Notice(u16),
    /// A station: its newest message, as the store counts them.
    Station(u16),
    /// The pages (DEC-22), one row: the newest's place in the event log.
    Page(u16),
}

/// The conversations (176 bytes of RAM).
pub(crate) struct Chat {
    /// The station whose conversation is open.
    pub peer: Text<10>,
    /// Made for these messages ([`Data::msgs_version`]), and this newest page.
    ver: u32,
    page_seq: u32,
    made: bool,
    heads: Set,
    here: Set,
    pub stations: u16,
    /// The messages with `peer`, and those of them to us and unread; the unread ones of every station.
    pub n: u16,
    new_here: u16,
    pub new: u16,
    /// Unread ones asked of the store to be read, and not read yet.
    asked: u16,
    /// The stations above the pages' row (NO_PAGE: no pages), the notices, when the rows were last looked at.
    page: u16,
    notices: u16,
    /// A message came with the screen dark while the newest was selected: it stays below, unread (APRS-61.6).
    pub hold: bool,
}

const NO_PAGE: u16 = u16::MAX;
/// [`Msgs::at`] for the pages' row, a message or a station (the top two bits 01, a part of its sequence number or its
/// callsign's hash), and a message to everyone (the top bit). 0: just opened.
const PAGE_TAG: u16 = 1;
const TAG: u16 = 0x4000;
pub(crate) const NOTICE_TAG: u16 = 0x8000;

fn tag14(v: u32) -> u16 {
    TAG | v as u16 & 0x3FFF
}

/// A callsign's hash, any case.
fn call_hash(call: &[u8]) -> u32 {
    let mut b = [0u8; 10];
    let n = call.len().min(b.len());
    b[..n].copy_from_slice(&call[..n]);
    b.make_ascii_uppercase();
    Mix::new().b(&b[..n]).get() >> 1
}

impl Chat {
    pub const NONE: Chat = Chat {
        peer: Text::EMPTY,
        ver: 0,
        page_seq: u32::MAX,
        made: false,
        heads: Set::NONE,
        here: Set::NONE,
        stations: 0,
        n: 0,
        new_here: 0,
        new: 0,
        asked: 0,
        page: NO_PAGE,
        notices: 0,
        hold: false,
    };

    /// The conversation with `peer` next.
    pub fn with(&mut self, peer: &[u8]) {
        self.peer.set(peer);
        (self.made, self.asked, self.hold) = (false, 0, false);
    }

    /// The unread messages in the open conversation the user hasn't seen.
    pub fn unread(&self) -> u16 {
        self.new_here.saturating_sub(self.asked)
    }

    /// [`Chat::unread`], once: they are being read.
    pub fn read(&mut self) -> u16 {
        let n = self.unread();
        self.asked = self.new_here;
        n
    }

    /// The conversation's message `k`, newest first, as the store counts them.
    pub fn msg(&self, k: u16) -> Option<u16> {
        self.here.nth(k)
    }

    /// The list's rows.
    pub fn rows(&self) -> u16 {
        self.notices + self.stations + (self.page != NO_PAGE) as u16
    }

    fn row(&self, at: Row) -> u16 {
        match at {
            Row::Notice(i) => i,
            Row::Station(r) => self.notices + r + (r >= self.page) as u16,
            Row::Page => self.notices + self.page,
        }
    }

    fn at_row(&self, row: u16) -> Row {
        match row.checked_sub(self.notices) {
            None => Row::Notice(row),
            Some(r) if r == self.page => Row::Page,
            Some(r) => Row::Station(r - (r > self.page) as u16),
        }
    }

    /// What the list's row is, the pages' newest at `page` in the event log.
    pub fn at(&self, row: u16, page: u16) -> Option<At> {
        match self.at_row(row) {
            Row::Notice(i) => Some(At::Notice(i)),
            Row::Page => Some(At::Page(page)),
            Row::Station(r) => self.heads.nth(r).map(At::Station),
        }
    }

    /// One pass over the messages: the stations, newest first, and those with `peer`. Answers where the list's
    /// station (`open` false) or the conversation's message tagged `want` is now.
    #[inline(never)] // 2 KB of stack for the stations seen, for this pass alone
    fn gather(&mut self, d: &dyn Data, want: u16, open: bool) -> Option<u16> {
        let mut seen = [0u32; MAX];
        let mut found = None;
        let peer = call_hash(self.peer.as_bytes());
        (self.heads, self.here) = (Set::NONE, Set::NONE);
        (self.stations, self.n, self.new_here, self.new) = (0, 0, 0, 0);
        d.message_heads(&mut |i, m| {
            if i as usize >= MAX {
                return false;
            }
            let h = call_hash(m.peer.as_bytes());
            self.new += m.unread as u16;
            if h == peer {
                if open && tag14(m.seq) == want {
                    found = Some(self.n);
                }
                self.here.add(i as usize);
                self.n += 1;
                self.new_here += m.unread as u16;
            }
            if !seen[..self.stations as usize].contains(&h) {
                if !open && tag14(h) == want {
                    found = Some(self.stations);
                }
                seen[self.stations as usize] = h;
                self.heads.add(i as usize);
                self.stations += 1;
            }
            true
        });
        if self.new_here == 0 {
            self.asked = 0;
        }
        found
    }

    /// The stations above the pages' row: those with a message newer than the newest page (DEC-22).
    fn page_rank(&self, d: &dyn Data, ago_s: u32) -> u16 {
        (0..self.stations).find(|&r| self.heads.nth(r).and_then(|i| d.message(i)).map_or(AGO_UNKNOWN, |m| m.ago_s) > ago_s).unwrap_or(self.stations)
    }
}

/// [`At`] by place, not by record.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Notice(u16),
    Station(u16),
    Page,
}

/// The pages in the event log (DEC-22): how many, how many are unread, and the newest's index. INBOX-6.2: counted by
/// the records' heads once per data version, kept in the App between.
pub(crate) fn pages(app: &mut App, d: &dyn Data) -> (u16, u16, u16) {
    let v = d.version();
    if app.msg_pages.0 != v {
        let (mut n, mut new, mut first) = (0, 0, 0);
        for (i, h) in (0..d.events()).filter_map(|i| Some((i, d.event_head(i)?))).filter(|(_, h)| h.src == Src::Pocsag && !h.part) {
            if n == 0 {
                first = i;
            }
            n += 1;
            new += h.unread as u16;
        }
        app.msg_pages = (v, (n, new, first));
        if super::log::wrapped(d) {
            app.pages_unread = app.pages_unread.min(new.min(255) as u8); // unread ones the full log has dropped
        }
    }
    app.msg_pages.1
}

/// The message to everyone at list row `i`, when it is one (APRS-6.4).
pub(crate) fn notice_at(i: u16, d: &dyn Data) -> Option<crate::data::Notice> {
    (i < d.notices()).then(|| d.notice(i)).flatten()
}

/// A message to everyone by what it says: they have no number.
fn notice_tag(i: u16, d: &dyn Data) -> Option<u16> {
    notice_at(i, d).map(|n| NOTICE_TAG | Mix::new().b(n.from.as_bytes()).b(n.text.as_bytes()).get() as u16)
}

/// What the list's row is ([`Chat::at`]).
pub(crate) fn row_at(app: &App, row: u16) -> Option<At> {
    app.chat.at(row, app.msg_pages.1.2)
}

/// The message selected in the conversation, with its index in the store.
pub(crate) fn picked(app: &App, s: Msgs, d: &dyn Data) -> Option<(u16, Message)> {
    let i = app.chat.msg(s.cur.sel)?;
    Some((i, d.message(i)?))
}

/// Messages' state brought up to the records (APRS-61.6): the selection stays on the station, message, pages or notice
/// it was on, wherever newer ones have moved it. In a conversation with its newest message selected a newer one is
/// selected in its place, unless it came with the screen dark. What is gone leaves the selection where it was.
pub(crate) fn synced(app: &mut App, d: &dyn Data) -> Msgs {
    let Screen::Msgs(s) = app.screen else { return Msgs::LIST };
    let s = follow(s, app, d);
    app.screen = Screen::Msgs(s);
    s
}

/// [`synced`] for what the options page under the selection does to it: the message (or station) it was opened on, not a
/// newer one that has come in, and none, with a toast, when it has gone.
pub(crate) fn asked(app: &mut App, d: &dyn Data) -> Option<Msgs> {
    let Screen::Msgs(was) = app.screen else { return None };
    let hold = core::mem::replace(&mut app.chat.hold, true); // the newest isn't selected in its place
    let s = synced(app, d);
    app.chat.hold = hold && s.cur.sel > 0;
    if was.at != 0 && s.at != was.at {
        app.show_toast(if was.open { b"Message" } else { b"Chat" }, b"no longer there", false);
        return None;
    }
    Some(s)
}

fn follow(mut s: Msgs, app: &mut App, d: &dyn Data) -> Msgs {
    let g = d.notices();
    if s.notice() {
        if notice_tag(s.cur.sel, d) != Some(s.at) {
            s.cur.sel = (0..g).find(|&i| notice_tag(i, d) == Some(s.at)).unwrap_or(u16::MAX);
        }
        return s;
    }
    if s.open && app.chat.peer.is_empty() {
        // opened by its own address in the menus' list ([`super::nav::Dest::AprsMessage`]): the newest message's
        if let Some(m) = d.message(0) {
            app.chat.with(m.peer.as_bytes());
        }
    }
    // the list's alone: a full log's heads take 70 ms to read, and a conversation has no pages
    let (pages, _, first) = if s.open { (0, 0, 0) } else { pages(app, d) };
    let c = &mut app.chat;
    let page_seq = match pages {
        _ if s.open => c.page_seq,
        0 => u32::MAX,
        _ => d.event_seq(first).unwrap_or(0),
    };
    let (fresh, old, old_rows) = (s.at == 0, c.at_row(s.cur.sel), c.notices);
    let mut found = None;
    let gathered = !c.made || c.ver != d.msgs_version() || c.page_seq != page_seq;
    if gathered {
        (c.ver, c.page_seq, c.made) = (d.msgs_version(), page_seq, true);
        found = c.gather(d, s.at, s.open);
        // INBOX-3.1: unread ones the full ring has dropped are in the envelope's count no more
        if d.messages() as usize > MAX - 32 {
            app.inbox = app.inbox.min(c.new.saturating_sub(c.asked).min(255) as u8);
        }
        c.page = if pages > 0 { c.page_rank(d, d.event(first).map_or(AGO_UNKNOWN, |e| e.ago_s)) } else { NO_PAGE };
    }
    c.notices = g;
    if !fresh && !gathered && old_rows == g {
        return s;
    }
    let was = s.cur.sel;
    if s.open {
        match found {
            Some(k) if was == 0 && k > 0 && !c.hold => s.cur.sel = 0,
            Some(k) => s.cur.sel = k,
            None => {}
        }
        c.hold &= found.is_none_or(|k| k == 0);
        if s.cur.sel > was {
            s.cur.top += s.cur.sel - was;
        }
        s.cur.sel = s.cur.sel.min(c.n.saturating_sub(1));
        s.at = c.msg(s.cur.sel).and_then(|i| d.message_seq(i)).map_or(0, tag14);
        return s;
    }
    if !fresh {
        let at = match s.at {
            PAGE_TAG => Row::Page,
            t if t & NOTICE_TAG != 0 => Row::Notice((0..g).find(|&i| notice_tag(i, d) == Some(t)).unwrap_or(0)),
            _ => match (found, old) {
                (Some(r), _) | (None, Row::Station(r)) => Row::Station(r),
                _ => Row::Station(0),
            },
        };
        s.cur.sel = if at == Row::Page && c.page == NO_PAGE { was } else { c.row(at) };
        if s.cur.top > 0 && s.cur.sel > was {
            s.cur.top += s.cur.sel - was; // the page scrolled down keeps its rows
        }
    }
    list_moved(s, app, d)
}

/// The list's cursor within its rows, and what it is on ([`Msgs::at`]).
pub(crate) fn list_moved(mut s: Msgs, app: &App, d: &dyn Data) -> Msgs {
    let n = app.chat.rows();
    s.cur.sel = s.cur.sel.min(n.saturating_sub(1));
    s.cur = s.cur.shown(n, super::lists::ROWS2, &|_| true);
    s.at = match row_at(app, s.cur.sel) {
        Some(At::Notice(i)) => notice_tag(i, d).unwrap_or(0),
        Some(At::Page(_)) => PAGE_TAG,
        Some(At::Station(i)) => d.message(i).map_or(0, |m| tag14(call_hash(m.peer.as_bytes()))),
        None => 0,
    };
    s
}

/// BACK in a conversation, or in a message to everyone: the list, on its row.
pub(crate) fn back_to_list(app: &mut App, s: Msgs) -> Msgs {
    if s.notice() {
        return Msgs { cur: super::lists::Cursor { sel: s.cur.sel, top: 0 }, open: false, ..s };
    }
    app.chat.made = false; // its row is found as the stations are gathered again
    Msgs { at: tag14(call_hash(app.chat.peer.as_bytes())), ..Msgs::LIST }
}

/// An open message to everyone: what it is, and the one `d` further on.
pub(crate) fn open_notice(i: u16, d: &dyn Data) -> Option<Msgs> {
    let at = notice_tag(i, d)?;
    d.notice_read(i); // APRS-6.4: not in the envelope's count, so nothing to take off
    Some(Msgs { cur: super::lists::Cursor { sel: i, top: 0 }, open: true, at })
}

impl App {
    /// The screen is off, or dimmed (DISP-15.8): what comes on it isn't seen.
    pub(crate) fn unlit(&self) -> bool {
        self.dark() || self.dimmed()
    }

    /// APRS-61.6: a message from `from` shows in the conversation that is open, its newest message selected: no card
    /// and no toast. With the screen dark it is kept below, unread, and says so as any other.
    pub(crate) fn in_chat(&mut self, from: &[u8]) -> bool {
        let here = matches!(self.screen, Screen::Msgs(s) if s.chat() && s.cur.sel == 0) && self.chat.peer.as_bytes().eq_ignore_ascii_case(from);
        if here && self.unlit() {
            self.chat.hold = true;
            return false;
        }
        here
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_count_in_order() {
        let mut s = Set::NONE;
        for i in [0, 31, 32, 100, 495] {
            s.add(i);
        }
        assert_eq!((0..6).map(|k| s.nth(k)).collect::<std::vec::Vec<_>>(), [Some(0), Some(31), Some(32), Some(100), Some(495), None]);
    }

    #[test]
    fn callsigns_match_in_any_case() {
        assert_eq!(call_hash(b"ve3kpw-9"), call_hash(b"VE3KPW-9"));
        assert_ne!(call_hash(b"VE3KPW-9"), call_hash(b"VE3KPW"));
        assert_ne!(call_hash(b"VE3KPW-9"), call_hash(b"VE3KPW-7"));
    }
}
