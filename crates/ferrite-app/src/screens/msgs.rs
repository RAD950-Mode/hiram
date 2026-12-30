//! APRS messages (MENU 0 5 2; manual chapter 25, APRS-6, APRS-8, APRS-13, APRS-61): a row a station, the newest first
//! (C5); the conversation with one, sent ones with their state (C6); and compose (A16), typed with multi-tap
//! (KEY-12: digits, # case and digits, * space, BACK deletes). The draft lives with the APRS task's outgoing
//! message ([`crate::data::Draft`]), so typing costs the App no buffer. Nothing sends without a callsign
//! (APRS-8).

use super::chat::{asked, back_to_list, list_moved, notice_at, open_notice, picked, row_at, synced, At};
use super::lists::*;
use super::log::{wrap, wrap_cut, LS};
use super::nav::Dest;
use super::opts::Of;
use super::shared::*;
use super::{Cx, HintList, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Draft, Message, MsgState, Op};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::LiveAll;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Messages (APRS chat, APRS-61): the list, a row a station with the messages to everyone above and one row for the
/// pages ([`super::chat`] gathers them); a station's conversation; or an open message to everyone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Msgs {
    /// The list's row; in a conversation the message, 0 the newest, `top` the one at the page's bottom.
    pub cur: Cursor,
    pub open: bool,
    /// What the selection is on, wherever newer ones move it ([`super::chat::synced`]); 0: just opened.
    pub at: u16,
}

crate::screens::shared::mix_fields!(Msgs { cur, open, at });

impl Msgs {
    pub(crate) const LIST: Msgs = Msgs { cur: Cursor { sel: 0, top: 0 }, open: false, at: 0 };

    /// A message to everyone, opened (APRS-6.4).
    pub(crate) fn notice(self) -> bool {
        self.open && self.at & super::chat::NOTICE_TAG != 0
    }

    /// The conversation with [`super::chat::Chat::peer`].
    pub(crate) fn chat(self) -> bool {
        self.open && !self.notice()
    }
}

const ALL: fn(u16) -> bool = |_| true;

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render_compose`.
super::layout!("msgs");
use layout::{DETAIL_Y, LIST_VIS, TEXT_Y, TEXT_Y0};

/// `tries`: how often a message is tried in all now (APRS-13.6), for "try 2/5".
fn state_text(m: &Message, tries: u8, b: &mut Buf<16>) -> u16 {
    b.clear();
    match m.state {
        MsgState::Unread => {
            b.set(b"new");
            BLUE
        }
        MsgState::Read => SUB,
        MsgState::Pending => {
            b.set(b"pending");
            SUB
        }
        MsgState::Acked => {
            b.set(b"acked");
            GREEN
        }
        MsgState::Retrying(n) => {
            // APRS-13: the try it's on of its tries (APRS-13.6; "retry 2" read as a second retry on the first)
            let _ = uwrite!(b, "try {}/{}", n, tries.max(n));
            AMBER
        }
        MsgState::Failed => {
            b.set(b"failed");
            RED
        }
        MsgState::Rejected => {
            b.set(b"rejected");
            RED
        }
        MsgState::Cancelled => {
            b.set(b"cancelled");
            SUB
        }
    }
}

/// APRS-36: one of ours heard back, repeated by `by`: said once in a toast.
pub fn digipeated(app: &mut App, by: &[u8]) {
    let mut b = Buf::<16>::from(b"by ");
    b.push(by);
    app.show_toast(b"Digipeated", b.as_bytes(), false);
}

/// APRS-34: one of ours was rejected by `peer`: said in a toast (an ack only moves the state).
pub fn rejected(app: &mut App, peer: &[u8]) {
    app.show_toast(b"Message rejected", peer, false);
}

/// A draft addressed to `to` (empty: a new message), then compose.
pub(crate) fn compose(app: &mut App, store: &impl ChannelStore, to: &[u8]) {
    let d = store.data();
    let mut t = Buf::<9>::new();
    t.set(to);
    d.request(Op::Draft(Draft { to: t, ..d.draft() }));
    app.open(Dest::Compose);
}

/// Opens Messages on the conversation with `peer`: BACK is its list, then where it was opened from.
pub(crate) fn open_chat(app: &mut App, d: &dyn crate::data::Data, peer: &[u8]) {
    app.open(Dest::AprsMessages);
    talk_with(app, d, peer);
}

/// The conversation with `peer`, on its newest message.
fn talk_with(app: &mut App, d: &dyn crate::data::Data, peer: &[u8]) {
    app.chat.with(peer);
    app.screen = Screen::Msgs(Msgs { open: true, ..Msgs::LIST });
    read_shown(app, d);
}

/// APRS-61.3: a conversation's newest message selected on a lit screen: every one to us in it is read (when it opens, one
/// that comes, and moving down to it).
pub(crate) fn read_shown(app: &mut App, d: &dyn crate::data::Data) -> Msgs {
    let s = synced(app, d);
    if !s.chat() || s.cur.sel > 0 || app.chat.unread() == 0 || app.unlit() {
        return s;
    }
    let peer = Buf::from(app.chat.peer.as_bytes());
    if !d.request(Op::MessagesReadFrom(peer)) {
        return s; // the store's queue is full: at the next frame
    }
    let n = app.chat.read();
    app.mail_read(n.min(255) as u8, peer.as_bytes(), None);
    synced(app, d)
}

/// The conversation's newest message selected (one of ours was just sent).
fn to_newest(app: &mut App) {
    if let Screen::Msgs(s) = app.screen {
        if s.chat() {
            app.screen = Screen::Msgs(Msgs { open: true, ..Msgs::LIST });
        }
    }
}

/// The message selected in the conversation under the options page: stop sending it (APRS-13.1) or send it again
/// (APRS-13.2), and say so. Sending again refuses as compose does (LINK-19, KISS-10, APRS-8, APRS-13.3).
pub(crate) fn stop_or_resend(app: &mut App, store: &impl ChannelStore, stop: bool) {
    let data = store.data();
    let Some(s) = asked(app, data) else { return };
    let Some((k, m)) = picked(app, s, data).filter(|_| s.chat()) else { return };
    if stop {
        let ok = data.request(Op::StopMessage(k));
        return app.show_toast(if ok { b"Sending stopped" } else { b"Not sending" }, m.peer.as_bytes(), false);
    }
    if app.remote_tx_refused() {
        return;
    }
    if let Some(why) = app.kiss_holds_aprs() {
        return app.show_toast(b"Not sent", why.as_bytes(), false);
    }
    if !data.callsign().is_some_and(|c| crate::data::ax25_call_ok(c.as_bytes())) {
        return app.toast_t(b"Not sent", txt!("MENU 0 8 6 1")); // APRS-8, SETUP-13.1
    }
    if !data.send_room() {
        return app.toast_t(b"Not sent", txt!("4 messages sending"));
    }
    if data.request(Op::ResendMessage(k)) {
        to_newest(app);
        app.show_toast(b"Message queued", m.peer.as_bytes(), false);
    } else {
        app.toast_t(b"Not sent", txt!("try again"));
    }
}

/// APRS-46.1: the message selected in the conversation deleted; the next older one is selected. The last one gone,
/// the list again.
pub(crate) fn delete(app: &mut App, store: &impl ChannelStore) {
    let data = store.data();
    let Some(s) = asked(app, data) else { return };
    let Some((k, m)) = picked(app, s, data).filter(|_| s.chat()) else { return };
    if !data.request(Op::DeleteMessage(k)) {
        return app.toast_t(b"Not deleted", txt!("try again"));
    }
    app.card_done(m.peer.as_bytes(), Some(m.text.as_bytes()));
    if m.inbound && m.state == MsgState::Unread {
        app.inbox = app.inbox.saturating_sub(1); // INBOX-3.1: one unread fewer
    }
    app.screen = Screen::Msgs(if app.chat.n <= 1 { Msgs::LIST } else { Msgs { at: 0, ..s } });
    app.show_toast(b"Message deleted", m.peer.as_bytes(), false);
}

/// APRS-61.8: every message with the station under the page (the list's, or the open conversation's) deleted.
pub(crate) fn delete_chat(app: &mut App, store: &impl ChannelStore) {
    let data = store.data();
    let Some(s) = asked(app, data) else { return };
    let Some(peer) = peer_of(app, s, data) else { return };
    let mut new = 0u8;
    data.message_heads(&mut |_, m| {
        new = new.saturating_add((m.unread && m.peer.as_bytes().eq_ignore_ascii_case(peer.as_bytes())) as u8);
        true
    });
    if !data.request(Op::DeleteFrom(peer)) {
        return app.toast_t(b"Not deleted", txt!("try again"));
    }
    app.inbox = app.inbox.saturating_sub(new); // INBOX-3.1
    app.card_done(peer.as_bytes(), None);
    app.screen = Screen::Msgs(if s.open { Msgs::LIST } else { Msgs { at: 0, ..s } });
    app.show_toast(b"Chat deleted", peer.as_bytes(), false);
}

/// The station of the open conversation, or of the list's row.
fn peer_of(app: &App, s: Msgs, d: &dyn crate::data::Data) -> Option<Buf<10>> {
    if s.notice() {
        return None;
    }
    if s.open {
        return Some(Buf::from(app.chat.peer.as_bytes()));
    }
    match row_at(app, s.cur.sel) {
        Some(At::Station(i)) => d.message(i).map(|m| m.peer),
        _ => None,
    }
}

/// APRS-61.7: whom a PTT on the APRS slot writes to here: the open conversation's station, or the sender of the open
/// message to everyone.
pub(crate) fn ptt_to(app: &App, d: &dyn crate::data::Data) -> Option<Buf<10>> {
    match app.screen {
        Screen::Msgs(s) if s.notice() => notice_at(s.cur.sel, d).map(|n| n.from),
        Screen::Msgs(s) if s.open => peer_of(app, s, d),
        _ => None,
    }
}

impl View for Msgs {
    /// Hold MENU: the list's or the conversation's options; Stop sending or Send again first on one of ours
    /// (APRS-13.1, 13.2).
    fn own_hold_menu(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        match (self.open, self.notice()) {
            (false, _) => "APRS messages",
            (_, true) => "APRS message",
            _ => "APRS chat",
        }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.notice() { b"Message" } else { b"Messages" });
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let this = synced(app, d);
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => this.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Long) => {
                let of = if this.chat() {
                    match picked(app, this, d).map(|(_, m)| (m.inbound, m.state)) {
                        Some((false, MsgState::Pending | MsgState::Retrying(_))) => Of::MsgSending,
                        Some((false, MsgState::Failed | MsgState::Cancelled)) => Of::MsgEnded,
                        Some(_) => Of::Msg,
                        None => Of::Messages,
                    }
                } else if peer_of(app, this, d).is_some() {
                    Of::Chat
                } else {
                    Of::Messages
                };
                app.open_screen(of.screen());
            }
            (Key::Menu, Short) if this.notice() => {
                if let Some(n) = notice_at(this.cur.sel, d) {
                    compose(app, store, n.from.as_bytes()); // APRS-6.4: a reply goes to its sender
                }
            }
            (Key::Menu, Short) if this.open => {
                let peer = app.chat.peer;
                compose(app, store, peer.as_bytes());
            }
            (Key::Menu, Short) => match row_at(app, this.cur.sel) {
                Some(At::Notice(i)) => {
                    if let Some(s) = open_notice(i, d) {
                        app.screen = Screen::Msgs(s);
                    }
                }
                Some(At::Page(_)) => app.open(Dest::Pages), // DEC-22
                Some(At::Station(i)) => {
                    if let Some(m) = d.message(i) {
                        talk_with(app, d, m.peer.as_bytes());
                    }
                }
                None => {}
            },
            (Key::Hash, Short) if !this.open => compose(app, store, b""),
            (Key::Exit, Short) if this.open => app.screen = Screen::Msgs(back_to_list(app, this)),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    /// The list wraps, as every list; a conversation stops at its ends, up to the oldest.
    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let data = store.data();
        let mut s = synced(app, data);
        if s.notice() {
            let n = data.notices();
            let i = if n > 0 { (s.cur.sel as i32 + d).rem_euclid(n as i32) as u16 } else { 0 };
            s = open_notice(i, data).unwrap_or(s);
        } else if s.open {
            s.cur.sel = (s.cur.sel as i32 - d).clamp(0, app.chat.n.max(1) as i32 - 1) as u16;
            s.at = 0;
        } else {
            s.cur = s.cur.step(d, app.chat.rows(), ROWS2, &ALL);
            s = list_moved(s, app, data);
        }
        app.screen = Screen::Msgs(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let data = cx.store.data();
        let s = synced(app, data);
        let note = notice_at(s.cur.sel, data).filter(|_| s.notice());
        // DISP-31: the list, a notice, each station's conversation and "No such message" draw their own regions, so each
        // is its own page (ferrite#507)
        let page = match (s.open, s.notice()) {
            (false, _) => Mix::new().n(0),
            (_, true) => Mix::new().n(1 + note.is_some() as u32),
            _ => Mix::new().n(3 + (app.chat.n == 0) as u32).b(app.chat.peer.as_bytes()),
        };
        app.new_page(lcd, page.get());
        if !app.gate((s, data.version(), cx.dev.clock_min)) {
            return;
        }
        if s.notice() {
            return match note {
                Some(n) => notice_page(app, lcd, cx.dev.clock_min, &n),
                None => app.empty(lcd, b"No such message", b""),
            };
        }
        if s.open {
            return s.talk(app, lcd, data, cx.dev.clock_min);
        }
        let mut l = Buf::<24>::new();
        let (st, new) = (app.chat.stations, list_new(app, data));
        let _ = uwrite!(l, "{} {}", st, if st == 1 { "station" } else { "stations" });
        if new > 0 {
            let _ = uwrite!(l, " \u{b7} {} new", new);
        }
        app.list_head(lcd, l.as_bytes(), b"");
        let n = app.chat.rows();
        let unread = row_news(app, s.cur.top, data);
        let rows = s.cur.rows(n, ROWS2, &ALL, |r, i| {
            if let Some(t) = list_row(app, i, unread[r], data, cx.dev.clock_min) {
                app.row2(lcd, r, &Row2 { tag: t.tag.as_bytes(), title: t.title.as_bytes(), big: true, right: t.time.as_bytes(), sub: t.sub.as_bytes(), sub_right: t.state.as_bytes(), sub_c: t.state_c, dot: t.new, selected: i == s.cur.sel, ..Row2::default() });
            }
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, s.cur, n, ROWS2, ROW2_H, rows, &ALL);
        if n == 0 {
            app.empty(lcd, b"No messages", b"# writes one");
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.open {
            hints!("OK" "Reply", UD "Next", "BACK" "List")
        } else {
            hints!("OK" "Open", "#" "New", "Hold MENU" "More")
        }
    }
}

// ---- the list (APRS-61.1, APRS-61.2) ----

/// What the list says is new: the messages to us, the pages and the messages to everyone.
pub(crate) fn list_new(app: &App, d: &dyn crate::data::Data) -> u16 {
    app.chat.new + app.msg_pages.1 .1 + (0..d.notices()).filter(|&i| d.notice(i).is_some_and(|m| m.unread)).count() as u16
}

/// How many messages to us are unread from the station of each row on the page.
#[inline(never)]
pub(crate) fn row_news(app: &App, top: u16, d: &dyn crate::data::Data) -> [u16; ROWS2 as usize] {
    let mut n = [0; ROWS2 as usize];
    let mut left = app.chat.new;
    if left == 0 {
        return n;
    }
    let peers: [Buf<10>; ROWS2 as usize] = core::array::from_fn(|r| match row_at(app, top + r as u16) {
        Some(At::Station(i)) => d.message(i).map_or(Buf::new(), |m| m.peer),
        _ => Buf::new(),
    });
    d.message_heads(&mut |_, m| {
        if m.unread {
            if let Some(r) = peers.iter().position(|p| p.as_bytes().eq_ignore_ascii_case(m.peer.as_bytes())) {
                n[r] += 1;
            }
            left -= 1;
        }
        left > 0
    });
    n
}

/// A list row's texts, for the screen and its readback.
#[derive(Default)]
pub(crate) struct ListRow {
    pub tag: Buf<6>,
    pub title: Buf<24>,
    pub time: Buf<12>,
    pub sub: Buf<96>,
    pub state: Buf<16>,
    pub state_c: u16,
    pub new: bool,
}

/// The list's row `i`, `unread` messages to us in it.
#[inline(never)]
pub(crate) fn list_row(app: &App, i: u16, unread: u16, d: &dyn crate::data::Data, clock: Option<u16>) -> Option<ListRow> {
    let mut t = ListRow::default();
    match row_at(app, i)? {
        At::Notice(i) => {
            // APRS-6.4: a message to everyone: its addressee as the tag, the sender, how long ago
            let n = d.notice(i)?;
            t.tag.push(n.to.as_bytes());
            t.title.push(n.from.as_bytes());
            t.sub.push(n.text.as_bytes());
            t.new = n.unread;
            clock_text(clock, n.ago_s, &mut t.time);
        }
        At::Page(j) => {
            // DEC-22: the pages: the newest's capcode for a sender (DEC-24.1: or its name), how long ago, its text
            let mut e = d.event(j)?;
            crate::pager::page_named(d, &mut e);
            t.tag.push(b"Page");
            if e.name.is_empty() {
                let _ = uwrite!(t.title, "{}", e.id);
            } else {
                t.title.push(e.name.as_bytes());
            }
            t.sub.push(e.text.as_bytes());
            let new = app.msg_pages.1 .1;
            t.new = new > 0;
            if new > 0 {
                let _ = uwrite!(t.state, "{} new", new);
            }
            clock_text(clock, e.ago_s, &mut t.time);
        }
        At::Station(k) => {
            let m = d.message(k)?;
            clock_text(clock, m.ago_s, &mut t.time);
            t.title.push(m.peer.as_bytes());
            // APRS-43: a saved contact's name beside its callsign, or at the start of the line under it
            if let Some(c) = d.contact_of(m.peer.as_bytes()) {
                let mut both = t.title;
                both.push(b" ");
                both.push(c.name.as_bytes());
                if text4_width(both.as_bytes(), big_font()) <= W - 16 - 10 - text4_width(t.time.as_bytes(), &BODY_B) - 6 {
                    t.title = both;
                } else {
                    t.sub.push(c.name.as_bytes());
                    t.sub.push(" \u{b7} ".as_bytes());
                }
            }
            if !m.inbound {
                t.sub.push(b"You: ");
            }
            t.sub.push(m.text.as_bytes());
            t.new = unread > 0;
            if unread > 0 {
                let _ = uwrite!(t.state, "{} new", unread);
            } else {
                let c = state_text(&m, app.aprs_cfg().tries(), &mut t.state);
                t.state_c = if matches!(m.state, MsgState::Failed | MsgState::Rejected) { c } else { 0 };
            }
        }
    }
    Some(t)
}

// ---- the conversation (APRS-61.3 - APRS-61.5) ----

/// The messages drawn on a page at most: each is a region of its own.
const TALK: usize = 12;
/// Ours start this far in from the edge, on a tint.
const INDENT: i32 = W / 12;
/// Above and below a message's lines.
const PAD: i32 = 3;

/// The messages on a page, from the newest (`top`, at the bottom) up, with their heights, and where the first starts.
struct Talk {
    top: u16,
    n: usize,
    h: [i32; TALK],
}

/// A message's lines and its width, and whether its time and state need a line of their own.
fn talk_lines(m: &Message, meta: i32) -> (i32, i32, bool) {
    let w = W - 16 - if m.inbound { 0 } else { INDENT };
    let (mut rest, mut lines, mut last) = (m.text.as_bytes(), 0, 0);
    while !rest.is_empty() {
        let cut = wrap_cut(rest, w);
        last = text4_width(&rest[..cut], &BODY);
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        lines += 1;
    }
    let own = last + BODY_ADV + meta > w || lines == 0;
    (lines + own as i32, w, own)
}

/// A message's time and state as the conversation says them ("14:31", "14:29 acked"), the state's place and colour.
/// APRS-6.5: one sent to another form of our address than the one we send as says which ("to VE7GPL 14:31").
pub(crate) fn talk_meta(app: &App, m: &Message, clock: Option<u16>) -> (Buf<40>, usize, u16) {
    let mut b = Buf::<40>::new();
    if m.inbound && !m.to.is_empty() && m.to.as_bytes() != app.aprs_call().as_bytes() {
        b.push(b"to ");
        b.push(m.to.as_bytes());
        b.push(b" ");
    }
    let mut t = Buf::<12>::new();
    clock_text(clock, m.ago_s, &mut t);
    b.push(t.as_bytes());
    let mut st = Buf::<16>::new();
    let c = state_text(m, app.aprs_cfg().tries(), &mut st);
    // on its way to being read
    let st: &[u8] = if m.state == MsgState::Unread && app.chat.unread() == 0 { b"" } else { st.as_bytes() };
    if !st.is_empty() {
        b.push(b" ");
    }
    let at = b.as_bytes().len();
    b.push(st);
    (b, at, c)
}

impl Msgs {
    /// The page with the selection on it, as little moved as can be: from `top` up as many messages as fit whole.
    #[inline(never)]
    fn talk_page(self, app: &App, d: &dyn crate::data::Data, clock: Option<u16>) -> Talk {
        let room = w::HINT_Y - LIST_Y;
        let height = |k: u16| {
            let m = app.chat.msg(k).and_then(|i| d.message(i));
            m.map_or(0, |m| talk_lines(&m, text4_width(talk_meta(app, &m, clock).0.as_bytes(), &BODY)).0 * LS.0 + 2 * PAD)
        };
        let (n, sel) = (app.chat.n, self.cur.sel);
        let mut t = Talk { top: self.cur.top.min(sel), n: 0, h: [0; TALK] };
        loop {
            let mut used = 0;
            t.n = 0;
            while t.n < TALK && t.top + (t.n as u16) < n {
                let h = height(t.top + t.n as u16);
                if used + h > room {
                    break;
                }
                (t.h[t.n], used, t.n) = (h, used + h, t.n + 1);
            }
            if t.n == 0 || sel < t.top + t.n as u16 {
                // the oldest on it with room to spare: the newer ones too
                let mut more = 0;
                while more < t.top && t.top + t.n as u16 == n && t.n + (more as usize) < TALK {
                    let h = height(t.top - more - 1);
                    if used + h > room {
                        break;
                    }
                    (used, more) = (used + h, more + 1);
                }
                if more == 0 {
                    return t;
                }
                t.top -= more;
                continue;
            }
            // the selection is above it: at the page's top, and what fits under it
            let (mut k, mut used) = (sel, height(sel));
            while k > 0 && (sel - k) < TALK as u16 - 1 {
                used += height(k - 1);
                if used > room {
                    break;
                }
                k -= 1;
            }
            t.top = k;
        }
    }

    /// How many messages the conversation's page has, for the readback.
    pub(crate) fn shown(self, app: &App, d: &dyn crate::data::Data, clock: Option<u16>) -> u16 {
        self.talk_page(app, d, clock).n as u16
    }

    /// The conversation: the station's line, then its messages, oldest at the top.
    fn talk(self, app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data, clock: Option<u16>) {
        talk_head(app, lcd, d);
        let n = app.chat.n;
        if n == 0 {
            return app.empty(lcd, b"No messages", by_radio!("OK writes one", rm08 = "Push writes one").as_bytes());
        }
        let t = self.talk_page(app, d, clock);
        app.screen = Screen::Msgs(Msgs { cur: Cursor { top: t.top, ..self.cur }, ..self });
        let used: i32 = t.h[..t.n].iter().sum();
        // the conversation's start is at the top of the page, else its end at the bottom
        let first = t.top as usize + t.n == n as usize;
        let y0 = if first { LIST_Y } else { w::HINT_Y - used };
        let (gap, gap_h) = if first { (y0 + used, w::HINT_Y - y0 - used) } else { (LIST_Y, y0 - LIST_Y) };
        if app.dirty(R_NOTE, Mix::new().h(&gap).h(&gap_h).get()) {
            lcd.fill(0, gap, W, gap_h, BG);
        }
        let mut y = y0;
        for j in 0..t.n {
            let (k, h) = (t.top + (t.n - 1 - j) as u16, t.h[t.n - 1 - j]);
            if let Some(m) = app.chat.msg(k).and_then(|i| d.message(i)) {
                let (meta, at, c) = talk_meta(app, &m, clock);
                let on = k == self.cur.sel;
                if app.dirty(R_ROW + j, Mix::new().h(&y).h(&h).h(&on).h(&m.inbound).h(&m.text).h(&meta).h(&c).get()) {
                    talk_msg(lcd, y, h, &m, (&meta, at, c), on, app.cue());
                }
            }
            y += h;
        }
        app.forget(R_ROW + t.n, TALK - t.n);
        app.scroll_cue(lcd, (0, TALK), LIST_Y, w::HINT_Y - LIST_Y, t.n < n as usize, (n - t.top) as u32 - t.n as u32, t.n as u32, n as u32);
    }
}

/// The conversation's line: the callsign and its contact's name, and at the right what is new below ("1 new"), else how
/// far away and which way it is (as the message card's). The callsign is always whole; the rest is there when it fits.
fn talk_head(app: &mut App, lcd: &mut impl Panel, d: &dyn crate::data::Data) {
    let peer = app.chat.peer;
    let mut right = Buf::<16>::new();
    let new = app.chat.unread();
    if new > 0 {
        let _ = uwrite!(right, "{} new", new);
    } else {
        right = super::msgcard::where_from(app, peer.as_bytes(), d);
    }
    let name = d.contact_of(peer.as_bytes()).map_or(Buf::new(), |c| c.name);
    if !app.dirty(R_TOP, Mix::new().h(&peer).h(&name).h(&right).h(&new).get()) {
        return;
    }
    let cw = text4_width(peer.as_bytes(), &BODY_B);
    let nw = if name.is_empty() { 0 } else { BODY_ADV + text4_width(name.as_bytes(), &BODY) };
    let rw = BODY_ADV + text4_width(right.as_bytes(), &BODY);
    let room = W - 16 - cw;
    let show_right = rw + if new > 0 { 0 } else { nw } <= room && !right.is_empty();
    let show_name = nw + if show_right { rw } else { 0 } <= room;
    let base = HEAD_Y + LS.1 + 1;
    ferrite_ui::canvas::banded(lcd, 0, HEAD_Y, W, LIST_Y - HEAD_Y, BG, |b| {
        let end = LIST_Y - 1;
        b.text4_rows(8, base, peer.as_bytes(), &BODY_B, TEXT, BG, HEAD_Y, end);
        if show_name {
            b.text4_rows(8 + cw + BODY_ADV, base, name.as_bytes(), &BODY, SUB, BG, HEAD_Y, end);
        }
        if show_right {
            b.text4_rows(W - 8 - rw + BODY_ADV, base, right.as_bytes(), &BODY, if new > 0 { BLUE } else { SUB }, BG, HEAD_Y, end);
        }
        b.fill(0, end, W, 1, LINE);
    });
}

/// One message of the conversation: theirs from the left edge, ours set in on a tint; the selection a bar at the left.
fn talk_msg(lcd: &mut impl Panel, y: i32, h: i32, m: &Message, meta: (&Buf<40>, usize, u16), on: bool, cue: w::Cue) {
    ferrite_ui::canvas::banded(lcd, 0, y, W, h, BG, |b| {
        talk_msg_now(b, y, h, m, meta, on);
        cue.draw(b);
    });
}

fn talk_msg_now(lcd: &mut impl Panel, y: i32, h: i32, m: &Message, (meta, at, c): (&Buf<40>, usize, u16), on: bool) {
    let mw = text4_width(meta.as_bytes(), &BODY);
    let (lines, w_, own) = talk_lines(m, mw);
    let x = W - 8 - w_;
    let bg = if m.inbound { BG } else { SURFACE };
    lcd.fill(0, y, W, h, BG);
    if !m.inbound {
        lcd.fill_r(x - 4, y + 1, w_ + 7, h - 2, 2, bg);
    }
    if on {
        lcd.fill(1, y + 1, 3, h - 2, BLUE);
    }
    let (y0, y1) = (y + 1, y + h - 1);
    let base = |line: i32| y + PAD + LS.1 - 1 + line * LS.0;
    let mut rest = m.text.as_bytes();
    for line in 0..lines - own as i32 {
        let cut = wrap_cut(rest, w_);
        // under the line above's last rows: the 16 px lines are closer than their boxes, and would cut its descenders
        let top = if line > 0 { base(line - 1) + BODY_LINE - BODY_ASC } else { y0 };
        lcd.text4_rows(x, base(line), &rest[..cut], &BODY, TEXT, bg, top, y1);
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
    }
    let (time, state) = meta.as_bytes().split_at(at);
    let tx = W - 8 - mw;
    let top = if lines > 1 { base(lines - 2) + BODY_LINE - BODY_ASC } else { y0 };
    lcd.text4_rows(tx, base(lines - 1), time, &BODY, SUB, bg, top, y1);
    lcd.text4_rows(tx + text4_width(time, &BODY), base(lines - 1), state, &BODY, c, bg, top, y1);
}

/// APRS-6.4: a message to everyone, opened: the header row (its addressee, CQ, QST or ALL, under the sender), how long
/// ago, the text.
fn notice_page(app: &mut App, lcd: &mut impl Panel, clock_min: Option<u16>, n: &crate::data::Notice) {
    let mut time = Buf::<12>::new();
    clock_text(clock_min, n.ago_s, &mut time);
    let mut sub = Buf::<16>::new();
    sub.push(b"To ");
    sub.push(n.to.as_bytes());
    let top = Row2 { tag: b"From", title: n.from.as_bytes(), big: true, right: time.as_bytes(), sub: sub.as_bytes(), ..Row2::default() };
    if app.dirty(R_TOP, Mix::new().h(&top).get()) {
        row2(lcd, 22 + w::TOP_DY, &top, w::Cue::default());
    }
    let (mut age, mut b) = (Buf::<12>::new(), Buf::<40>::new());
    age_text(n.ago_s, &mut age);
    // (the text under the age: on Ferrite XL "Before restart" takes two lines)
    let y = app.kv(lcd, 0, DETAIL_Y, 0, &w::KV_DETAIL, b"Age", if n.ago_s == crate::data::AGO_UNKNOWN { &b"Before restart"[..] } else { ferrite_ui::v!(b, "{} ago", Txt(age.as_bytes())) }, TEXT, false).max(TEXT_Y0);
    if app.dirty(R_NOTE, Mix::new().h(&n.text).h(&y).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y, W, w::HINT_Y - y, BG, |b| {
            wrap(b, 8, y + TEXT_Y - TEXT_Y0, W - 16, w::HINT_Y - 4, n.text.as_bytes(), TEXT);
        });
    }
}

// ---- compose (A16) ----

// Multi-tap letters per digit (KEY-12): text entry's `MESSAGE_KEYS` layout; 1 has the punctuation, the same marks as
// predictive's (TEXT-2.1). The same key again within text entry's TAP_MS changes the last letter instead of adding one.
use super::text::TAP_MS;
/// APRS limits: an addressee of 9, a message of 67 characters.
const TO_MAX: usize = 9;
const TEXT_MAX: usize = 67;
/// Predictive: what 1 cycles through (TEXT-2.1). Printable ASCII, none of APRS's | ~ { (TEXT-13).
const PUNCT: &[u8] = b".,?!'/-@:+";
/// Compose's text is the draft's, unless a quick message is being edited (TEXT-7) or the comment (APRS-50).
const DRAFT: u8 = 255;
const COMMENT: u8 = 254;
/// APRS-57: auto reply's text (0 5 9 9).
const REPLY: u8 = 253;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Compose {
    /// 0 the recipient, 1 the text.
    pub field: u8,
    /// Multi-tap: 0 lower case, 1 capitals, 2 digits (# cycles).
    pub case: u8,
    /// The last multi-tap key (its digit + 1, 0 none), the place on it of the letter typed, and when (ms / 64).
    pub key: u8,
    pub taps: u8,
    pub at: u16,
    /// Predictive (TEXT-2): the candidate picked for the keys typed (the matches best first, each followed by
    /// its short form), the case of the next word (0 Capital, 1 CAPS, 2 lower; set by what comes before it), the punctuation mark + 1 when 1 was
    /// the last key, and the quick message highlighted on an empty message (TEXT-6). The keys typed for the
    /// word in progress are the App's text buffer, as digits.
    pub pick: u8,
    pub pcase: u8,
    pub punct: u8,
    pub quick: u8,
    /// [`DRAFT`], the quick message being edited (TEXT-7), or [`COMMENT`] (APRS-50). `quick` is also the address book's row while the
    /// recipient is empty (APRS-38): the two lists are never up together.
    pub edit: u8,
    /// [`LISTED`]: the quick list, or the address book (APRS-38), is on screen; [`SVC`]: the recipient is a
    /// service (APRS-39: its format shown, multi-tap whatever TEXT-10's choice). Set when resolved and drawn: the
    /// hint bar has no store to ask.
    pub list: u8,
    /// The cursor (TEXT-12): how many characters of the message are after it; 0 at the end. Kept as the count
    /// after it, it stays put while the text before it changes.
    pub tail: u8,
}

const LISTED: u8 = 1;
const SVC: u8 = 2;
/// The quick list put away (TEXT-6.1): * ("Write") or any key that types; the knob on an empty message brings it back.
const WRITE: u8 = 4;

/// Not decided yet: the first key or draw puts the cursor on the text when the draft has a recipient.
const UNSET: u8 = 255;

impl Compose {
    pub fn new() -> Self {
        Compose { field: UNSET, case: 0, key: 0, taps: 0, at: 0, pick: 0, pcase: 0, punct: 0, quick: 0, edit: DRAFT, list: 0, tail: 0 }
    }

    /// Quick message `i` in the editor (TEXT-7).
    pub fn quick_edit(i: u8) -> Self {
        Compose { field: 1, edit: i, ..Compose::new() }
    }

    fn resolved(self, store: &impl ChannelStore) -> Self {
        let d = store.data().draft();
        let svc = !self.quick_edit_on() && super::contacts::service(d.to.as_bytes()).is_some();
        let list = self.list & (LISTED | WRITE) | if svc { SVC } else { 0 };
        if self.field != UNSET {
            return Compose { list, ..self };
        }
        let to_set = !d.to.is_empty();
        // a message already begun goes on in lower case; a new one (or after . ? !) starts with a capital
        Compose { field: to_set as u8, case: if to_set { 0 } else { 1 }, pcase: next_case(d.text.as_bytes(), 2), list, ..self }
    }

    /// Predictive entry for this message: TEXT-10's choice, but never to a service (APRS-39).
    fn pred(self, app: &App) -> bool {
        app.set.predictive && self.list & SVC == 0
    }

    /// The address book is up (APRS-38): an empty recipient being typed.
    pub(crate) fn book_up(self, store: &impl ChannelStore) -> bool {
        self.field == 0 && !self.quick_edit_on() && store.data().draft().to.is_empty()
    }

    /// The editor holds a quick message or the comment (APRS-50), not the draft: no recipient, OK keeps it.
    pub(crate) fn quick_edit_on(self) -> bool {
        self.edit != DRAFT
    }

    /// 0 5 5 3's comment in the editor (APRS-50).
    pub fn comment_edit() -> Self {
        Compose { field: 1, edit: COMMENT, ..Compose::new() }
    }

    fn comment_on(self) -> bool {
        self.edit == COMMENT
    }

    /// APRS-57: auto reply's text in the editor (0 5 9 9).
    pub fn reply_edit() -> Self {
        Compose { field: 1, edit: REPLY, ..Compose::new() }
    }

    fn reply_on(self) -> bool {
        self.edit == REPLY
    }

    /// The text's limit: 67 characters (TEXT-5), the comment's 40 (APRS-50).
    fn max(self) -> usize {
        if self.comment_on() {
            crate::aprs::COMMENT_LEN
        } else if self.reply_on() {
            crate::aprs::REPLY_TEXT_LEN
        } else {
            TEXT_MAX
        }
    }
}

impl Compose {
    /// What compose shows, for the UI readback (LINK-19): the recipient, the count against the 67 (TEXT-5), the
    /// message as drawn (the word being predicted in it), and which field has the cursor (0 to, 1 text).
    pub(crate) fn shown(self, app: &App, store: &impl ChannelStore) -> (Buf<16>, Buf<12>, Buf<84>, u8) {
        let me = self.resolved(store);
        let d = store.data().draft();
        let keys = app.text;
        let head = text_of(app, store, me);
        let full = full_of(app, store, me);
        let (word, _, drop) = if me.pred(app) && !keys.is_empty() { pending(keys.as_bytes(), head.as_bytes(), me) } else { (Buf::new(), true, 0) };
        let mut c = Buf::<12>::new();
        let _ = uwrite!(c, "{}/{}", full.len() - drop + word.len(), me.max());
        let mut all = Buf::<84>::from(&head.as_bytes()[..head.len() - drop]);
        all.push(word.as_bytes());
        all.push(&full.as_bytes()[head.len().min(full.len())..]);
        let to = if me.quick_edit_on() { Buf::new() } else { Buf::from(d.to.as_bytes()) };
        (to, c, all, me.field)
    }
}

/// Quick message `i` (TEXT-7): the owner's, kept with the APRS store, or the factory text.
pub(crate) fn quick_text(store: &impl ChannelStore, i: usize) -> Buf<67> {
    store.data().quick(i).unwrap_or_else(|| Buf::from(crate::words::quick(i)))
}

/// The text being composed: the draft's, the quick message being edited, or the comment (APRS-50).
fn full_of(app: &App, store: &impl ChannelStore, s: Compose) -> Buf<67> {
    if s.comment_on() {
        Buf::from(app.aprs_cfg().comment_text())
    } else if s.reply_on() {
        Buf::from(app.aprs_cfg().reply_text())
    } else if s.quick_edit_on() {
        quick_text(store, s.edit as usize)
    } else {
        store.data().draft().text
    }
}

/// The text before the cursor (TEXT-12): what typing and deleting work on.
fn text_of(app: &App, store: &impl ChannelStore, s: Compose) -> Buf<67> {
    let t = full_of(app, store, s);
    Buf::from(&t.as_bytes()[..t.len() - (s.tail as usize).min(t.len())])
}

/// The text before the cursor back in, with what was after the cursor after it.
fn put_text(app: &mut App, store: &impl ChannelStore, s: Compose, head: Buf<67>) {
    let full = full_of(app, store, s);
    let mut t = head;
    t.push(&full.as_bytes()[full.len() - (s.tail as usize).min(full.len())..]);
    let data = store.data();
    if s.comment_on() {
        app.set_aprs_comment(t.as_bytes());
    } else if s.reply_on() {
        app.set_aprs_reply_text(t.as_bytes());
    } else if s.quick_edit_on() {
        data.request(Op::Quick(s.edit, Some(t)));
    } else {
        data.request(Op::Draft(Draft { text: t, ..data.draft() }));
    }
}

/// A candidate: the word, whether it is shown in capitals, and how many bytes before it a phrase's short form
/// replaces (0 for a word).
type Cand = (Buf<16>, bool, usize);

/// Candidate `i` for `keys` after `head` (TEXT-2, TEXT-4): the dictionary's matches best first, each followed by
/// its short form, and by a phrase's when the words before it in `head` complete one (see you + later → CUL).
fn candidate(keys: &[u8], head: &[u8], i: usize) -> Option<Cand> {
    let mut k = i;
    for n in 0.. {
        let w = crate::words::nth(keys, n)?;
        if k == 0 {
            return Some((w.text, w.caps, 0));
        }
        k -= 1;
        // the word's short form, then a phrase's, each when there is one; only the one picked is copied out
        let short = crate::words::short(w.text.as_bytes()).map(|s| (s, 0));
        let phrase = crate::words::phrase(head, w.text.as_bytes());
        for (s, d) in [short, phrase].into_iter().flatten() {
            if k == 0 {
                return Some((Buf::from(s), true, d));
            }
            k -= 1;
        }
    }
    None
}

fn candidates(keys: &[u8], head: &[u8]) -> usize {
    (0..).take_while(|&i| candidate(keys, head, i).is_some()).count()
}

/// A word as it goes in: capitals for Q-codes and shorthand, else the case chosen (Capital, CAPS, lower).
fn cased(w: &[u8], caps: bool, pcase: u8) -> Buf<16> {
    let mut b = Buf::<16>::from(w);
    let mut t = [0u8; 16];
    for (i, (o, &c)) in t.iter_mut().zip(b.as_bytes()).enumerate() {
        *o = if caps || pcase == 1 || (pcase == 0 && i == 0) { c.to_ascii_uppercase() } else { c };
    }
    let n = b.len();
    b.set(&t[..n]);
    b
}

/// What the word in progress shows as: the picked candidate, or the keys as digits when nothing matches; and
/// how many bytes of `head` it replaces (a phrase's short form).
fn pending(keys: &[u8], head: &[u8], s: Compose) -> (Buf<16>, bool, usize) {
    match candidate(keys, head, s.pick as usize) {
        Some((w, caps, drop)) => (cased(w.as_bytes(), caps, s.pcase), true, drop),
        None => (Buf::from(keys), false, 0),
    }
}

/// After a word or a mark: the next word's case. Capital starts a message and follows . ? !; CAPS stays.
fn next_case(t: &[u8], pcase: u8) -> u8 {
    let end = t.iter().rev().find(|&&c| c != b' ');
    match (pcase, end) {
        (1, _) => 1,
        (_, None | Some(b'.' | b'?' | b'!')) => 0,
        _ => 2,
    }
}

/// The 67-character limit (TEXT-5), or the comment's 40 (APRS-50): a short beep, and why in a toast.
fn refuse_full(app: &mut App, s: Compose) {
    app.beep_refused();
    if s.comment_on() {
        app.toast_t(b"40 characters", txt!("the comment limit", rm08 = "comment limit"));
    } else if s.reply_on() {
        app.toast_t(b"45 characters", txt!("the reply limit"));
    } else {
        app.toast_t(b"67 characters", txt!("the APRS limit"));
    }
}

/// Room before the cursor: the 67 characters (the comment's 40) less what is after it.
fn room(s: Compose) -> usize {
    s.max().saturating_sub(s.tail as usize)
}

/// The word in progress goes into the text (no space); false when it can't (no word, or no room).
fn accept(app: &mut App, s: &mut Compose, t: &mut Buf<67>) -> bool {
    if app.text.is_empty() {
        return true;
    }
    let keys = app.text;
    let (w, ok, drop) = pending(keys.as_bytes(), t.as_bytes(), *s);
    if !ok {
        app.toast_t(b"No word", txt!("# to spell it")); // TEXT-3
        return false;
    }
    if t.len() - drop + w.len() > room(*s) {
        refuse_full(app, *s);
        return false;
    }
    let head = *t;
    t.set(&head.as_bytes()[..head.len() - drop]);
    t.push(w.as_bytes());
    app.text.clear();
    s.pick = 0;
    s.pcase = next_case(t.as_bytes(), if s.pcase == 0 { 2 } else { s.pcase });
    true
}

impl Compose {
    /// Predictive keys on the message text (TEXT-2 to TEXT-6). True when the key was taken.
    #[inline(never)]
    fn pred_key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) -> bool {
        use Press::*;
        let mut s = self;
        let mut t = text_of(app, store, s);
        let keys = app.text;
        let quick_list = t.is_empty() && s.tail == 0 && keys.is_empty() && !s.quick_edit_on() && s.list & WRITE == 0;
        match (e.key, e.press) {
            (Key::Digit(d @ 2..=9), Short) => {
                if t.len() + keys.len() + 1 > room(s) || keys.len() >= crate::words::WORD_MAX {
                    refuse_full(app, s);
                    return true;
                }
                app.text.push(&[b'0' + d]);
                s.pick = 0;
                s.punct = 0;
            }
            // hold a digit: the digit itself (73, 146.52)
            (Key::Digit(d), Long) => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                if t.len() + 1 > room(s) {
                    refuse_full(app, s);
                    return true;
                }
                t.push(&[b'0' + d]);
                s.punct = 0;
            }
            // 1: punctuation after a word, again for the next mark
            (Key::Digit(1), Short) => {
                if s.punct > 0 && keys.is_empty() {
                    let i = s.punct as usize % PUNCT.len();
                    pop(&mut t);
                    t.push(&PUNCT[i..i + 1]);
                    s.punct = i as u8 + 1;
                } else {
                    if !accept(app, &mut s, &mut t) {
                        return true;
                    }
                    if t.len() + 1 > room(s) {
                        refuse_full(app, s);
                        return true;
                    }
                    t.push(&PUNCT[..1]);
                    s.punct = 1;
                }
                s.pcase = next_case(t.as_bytes(), s.pcase);
            }
            // * (marked _, and 0): the word, then a space (KEY-12)
            // TEXT-6.1: * on the quick list puts it away for an empty editor
            (Key::Star, Short) if quick_list => {}
            (Key::Star | Key::Digit(0), Short) => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                if !t.is_empty() && t.len() < room(s) {
                    t.push(b" ");
                }
                s.punct = 0;
                s.pcase = next_case(t.as_bytes(), s.pcase);
            }
            // TEXT-10: # (marked ^) goes on to multi-tap's abc, the word in progress taken first; T9's case stays
            // automatic (a capital starts a message and follows . ? !, Q-codes in capitals)
            (Key::Hash, Short) => {
                // keys that spell nothing go (TEXT-3: # to spell it), as does a word with no room
                if pending(keys.as_bytes(), t.as_bytes(), s).1 && !accept(app, &mut s, &mut t) {
                    app.text.clear();
                }
                app.text.clear();
                app.set.predictive = false;
                (s.case, s.key, s.pick, s.punct) = (0, 0, 0, 0);
            }
            (Key::Up | Key::Down, Short | Repeat) if !keys.is_empty() || quick_list => {
                let d = if e.key == Key::Up { -1 } else { 1 };
                return self.pred_knob(app, d, store);
            }
            (Key::Exit, Short) if !keys.is_empty() => {
                let mut k = keys;
                pop(&mut k);
                app.text = k;
                s.pick = 0;
            }
            (Key::Menu, Short) if quick_list => {
                // TEXT-6: the quick message goes in; OK again sends
                t = quick_text(store, s.quick as usize);
                s.pcase = next_case(t.as_bytes(), 2);
            }
            (Key::Menu, Short) if !keys.is_empty() => {
                if !accept(app, &mut s, &mut t) {
                    return true;
                }
                put_text(app, store, s, t);
                app.screen = Screen::Compose(s);
                return false; // OK goes on to send (or keep the quick message)
            }
            _ => return false,
        }
        // TEXT-6.1: whatever typed (or * on the list) puts the quick list away until the knob brings it back
        s.list |= WRITE;
        put_text(app, store, s, t);
        app.screen = Screen::Compose(s);
        true
    }

    /// The knob or ▲▼ in predictive entry: through the candidates, or the quick list (TEXT-2, TEXT-6).
    fn pred_knob(self, app: &mut App, d: i32, store: &impl ChannelStore) -> bool {
        let keys = app.text;
        if !keys.is_empty() {
            let n = candidates(keys.as_bytes(), text_of(app, store, self).as_bytes()).max(1) as i32;
            let pick = (self.pick as i32 + d).rem_euclid(n) as u8;
            app.screen = Screen::Compose(Compose { pick, ..self });
            return true;
        }
        if full_of(app, store, self).is_empty() && !self.quick_edit_on() {
            if self.list & WRITE != 0 {
                // TEXT-6.1: the quick list back on an empty message
                app.screen = Screen::Compose(Compose { list: self.list & !WRITE, tail: 0, ..self });
                return true;
            }
            let quick = (self.quick as i32 + d).rem_euclid(crate::words::QUICK as i32) as u8;
            app.screen = Screen::Compose(Compose { quick, ..self });
            return true;
        }
        false
    }
}

/// OK on the text, or PTT in compose (APRS-18): the message goes to the APRS task's queue, a word being
/// predicted taken as it stands.
pub(crate) fn send(app: &mut App, store: &impl ChannelStore) {
    let Screen::Compose(c) = app.screen else { return };
    if app.remote_tx_refused() {
        return; // LINK-19: a message is a transmission
    }
    if let Some(why) = app.kiss_holds_aprs() {
        return app.show_toast(b"Not sent", why.as_bytes(), false); // KISS-10
    }
    let mut s = c.resolved(store);
    if s.field == 1 && s.pred(app) && !app.text.is_empty() {
        let mut t = text_of(app, store, s);
        if !accept(app, &mut s, &mut t) {
            return; // it said why
        }
        put_text(app, store, s, t);
        app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
    }
    let data = store.data();
    let d = data.draft();
    // APRS-8: nothing sends without a callsign.
    if data.callsign().is_none() {
        return app.toast_t(b"No callsign", txt!("MENU 0 8 6 1"));
    }
    if !data.callsign().is_some_and(|c| crate::data::ax25_call_ok(c.as_bytes())) {
        return app.toast_t(b"Callsign over 6", txt!("no APRS")); // SETUP-13.1
    }
    let text = full_of(app, store, s);
    if d.to.is_empty() || text.is_empty() {
        return app.toast_t(b"Nothing to send", if d.to.is_empty() { txt!("add a recipient", rm08 = "add a callsign") } else { txt!("write a message", rm08 = "type a message") });
    }
    if !data.send_room() {
        // APRS-13.3: four being tried already; the draft stays for later
        return app.toast_t(b"Not sent", txt!("4 messages sending"));
    }
    if data.request(Op::Send) {
        app.back();
        to_newest(app);
        app.show_toast("Message queued".as_bytes(), d.to.as_bytes(), false);
    } else {
        app.toast_t(b"Not sent", txt!("try again"));
    }
}

impl View for Compose {
    fn name(self) -> &'static str {
        if self.comment_on() {
            "Comment"
        } else if self.reply_on() {
            "Auto reply text"
        } else if self.quick_edit_on() {
            "Quick message"
        } else {
            "Compose message"
        }
    }

    /// ◀▶ move the cursor in the message (TEXT-12); ▲▼ and the knob stay on the words.
    fn own_arrows(self) -> bool {
        true
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.comment_on() {
            b"Comment"
        } else if self.reply_on() {
            b"Reply"
        } else if self.quick_edit_on() {
            b"Quick"
        } else {
            b"Compose"
        });
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let mut s = self.resolved(store);
        // APRS-38: the address book on an empty recipient.
        if s.book_up(store) {
            let d = store.data();
            let b = super::contacts::Book::new(d);
            let n = b.len();
            let at = super::held::book_row(app, d, (s.quick as u16).min(n - 1)).min(n - 1);
            let book = match (e.key, e.press) {
                (Key::Up | Key::Down, Short | Repeat) => Some((at as i32 + if e.key == Key::Up { -1 } else { 1 }).rem_euclid(n as i32) as u16),
                (Key::Left | Key::Right, Short | Repeat) => Some(b.jump(at, if e.key == Key::Left { -1 } else { 1 })),
                (Key::Menu, Short) => {
                    if let Some((_, call, _)) = b.row(d, at) {
                        let mut to = Buf::<9>::new();
                        to.set(call.as_bytes());
                        d.request(Op::Draft(Draft { to, ..d.draft() }));
                        app.screen = Screen::Compose(Compose { field: 1, case: 0, key: 0, tail: 0, quick: 0, ..s });
                    }
                    return;
                }
                _ => None,
            };
            if let Some(k) = book {
                app.screen = Screen::Compose(Compose { quick: k as u8, ..s });
                return;
            }
        }
        // TEXT-12: ◀▶ move the cursor in the message; a word being predicted goes in first.
        if s.field == 1 && matches!((e.key, e.press), (Key::Left | Key::Right, Short | Repeat)) {
            let mut t = text_of(app, store, s);
            if s.pred(app) && !accept(app, &mut s, &mut t) {
                return;
            }
            put_text(app, store, s, t);
            let n = full_of(app, store, s).len() as u8;
            s.tail = if e.key == Key::Left { (s.tail + 1).min(n) } else { s.tail.saturating_sub(1) };
            app.screen = Screen::Compose(Compose { key: 0, pick: 0, punct: 0, ..s });
            return;
        }
        if s.field == 1 && s.pred(app) && s.pred_key(app, e, store) {
            return;
        }
        if let Screen::Compose(c) = app.screen {
            s = c.resolved(store); // pred_key may have stored the accepted word
        }
        let data = store.data();
        let mut d = data.draft();
        let now = (app.now / 64) as u16;
        let to = s.field == 0;
        // the field being typed in, as one buffer
        let mut cur: Buf<67> = if to { Buf::from(d.to.as_bytes()) } else { text_of(app, store, s) };
        let max = if to { TO_MAX } else { room(s) };
        s.punct = 0; // 1 starts a new mark after anything else (a BACK, too)
        match (e.key, e.press) {
            (Key::Digit(k), Short) => {
                let set = super::text::legend(if s.case == 2 { 2 } else { super::text::MESSAGE_KEYS }, k);
                let again = s.key == k + 1 && now.wrapping_sub(s.at) < (TAP_MS / 64) as u16 && s.case != 2 && !cur.is_empty();
                let caps = s.case == 1 || to;
                // the recipient takes capitals, digits and "-" only
                let (i, c) = super::text::letter(set, if again { s.taps as usize + 1 } else { 0 }, &|c| {
                    let c = if caps { c.to_ascii_uppercase() } else { c };
                    (!to || c.is_ascii_alphanumeric() || c == b'-').then_some(c)
                });
                s.taps = i;
                let before = cur.len();
                if again {
                    pop(&mut cur);
                    cur.push(&[c]);
                } else if cur.len() < max {
                    cur.push(&[c]);
                } else if !to {
                    refuse_full(app, s);
                }
                // TEXT-5: a refused key added nothing: the key again is refused too, it doesn't change the last letter
                s.key = if again || cur.len() > before { k + 1 } else { 0 };
                s.at = now;
            }
            // APRS-17.8: V/M sends a beacon; the draft stays as it is
            (Key::VfoMem, Short) => return super::opts::beacon_now(app, store),
            // TEXT-10: # goes round abc, ABC, 123, then T9 on the message (never to a service, APRS-39: back to abc)
            (Key::Hash, Short) if !to && s.case == 2 && s.list & SVC == 0 => {
                put_text(app, store, s, cur);
                app.set.predictive = true;
                app.text.clear();
                let t = text_of(app, store, s);
                app.screen = Screen::Compose(Compose { case: 0, key: 0, pick: 0, punct: 0, pcase: next_case(t.as_bytes(), 2), ..s });
                return;
            }
            (Key::Hash, Short) => {
                // (a recipient: capitals and digits only, SETUP-12)
                s.case = if to { 1 + (s.case == 1) as u8 } else { (s.case + 1) % 3 };
                s.key = 0;
            }
            (Key::Star, Short) if !to && cur.len() < max => {
                cur.push(b" ");
                s.key = 0;
            }
            (Key::Exit, Short) => {
                if !cur.is_empty() {
                    pop(&mut cur);
                } else if !to && s.tail > 0 {
                    // at the start with text after the cursor: nothing before it to delete
                } else if to || s.quick_edit_on() {
                    return app.back(); // the draft stays with the APRS task
                } else {
                    s.field = 0;
                    s.case = 1;
                }
                s.key = 0;
            }
            // (`quick` was the address book's row on the recipient: the quick messages start at the first, TEXT-6)
            (Key::Down | Key::Up, Short) if !s.quick_edit_on() => {
                s.field ^= 1;
                (s.key, s.tail, s.quick) = (0, 0, 0);
                s.case = if s.field == 0 { 1 } else { 0 };
            }
            (Key::Menu, Short) if to => {
                s.field = 1;
                (s.key, s.tail, s.quick) = (0, 0, 0);
                s.case = 0;
            }
            // APRS-50: the comment as typed is kept, an empty one is none; APRS-57: the reply as typed, an empty
            // one sends none; a quick message (TEXT-7) is kept
            (Key::Menu, Short) if s.quick_edit_on() => {
                app.back();
                let cfg = app.aprs_cfg();
                let (what, gone): (&str, _) = if s.comment_on() {
                    ("Comment", cfg.comment_text().is_empty())
                } else if s.reply_on() {
                    ("Auto reply", cfg.reply_text().is_empty())
                } else {
                    ("Quick message", false)
                };
                return app.toast_t(what.as_bytes(), if gone { txt!("cleared") } else { txt!("kept") });
            }
            (Key::Menu, Short) => return send(app, store),
            _ => return,
        }
        if to {
            d.to.set(cur.as_bytes());
            data.request(Op::Draft(d));
        } else {
            put_text(app, store, s, cur);
        }
        app.screen = Screen::Compose(s);
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let s = self.resolved(store);
        if s.book_up(store) {
            let n = super::contacts::Book::new(store.data()).len() as i32;
            app.screen = Screen::Compose(Compose { quick: (s.quick as i32 + d).rem_euclid(n) as u8, ..s });
        } else if s.field == 1 && s.pred(app) {
            s.pred_knob(app, d, store);
        }
    }

    fn tick(self, app: &mut App, _: &LiveAll) {
        // The pending letter is kept once the tap time has passed: its underline goes.
        if self.key != 0 && ((app.now / 64) as u16).wrapping_sub(self.at) >= (TAP_MS / 64) as u16 {
            app.screen = Screen::Compose(Compose { key: 0, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let mut s = self;
        if s.book_up(cx.store) {
            // the station picked, wherever a packet has moved it
            let at = super::held::book_row(app, cx.store.data(), s.quick as u16);
            if let (Ok(q), true) = (u8::try_from(at), at != s.quick as u16) {
                s.quick = q;
                app.screen = Screen::Compose(s);
            }
        }
        layout::render_compose(s, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        Hints::NONE // built by hint_list (Screen::hints)
    }
}

impl Compose {
    /// The hint bar (KEY-9): built at run time, so not a packed set ([`super::Screen::hints`]).
    pub(crate) fn hint_list(self, app: &App) -> HintList {
        let pred = self.pred(app) && self.field == 1;
        if self.field == 0 && self.list & LISTED != 0 {
            hints!("Knob" "Pick", "OK" "Use", LR "Group").list() // APRS-38
        } else if self.field == 0 {
            hints!("OK" "Next", "#" "Case", "BACK" "Delete").list()
        } else if pred && !app.text.is_empty() {
            hints!("Knob" "Word", "*" "Space", "#" "T9").list() // TEXT-11
        } else if pred && self.list & LISTED != 0 {
            hints!("Knob" "Pick", "OK" "Insert", "*" "Write").list() // TEXT-6.1
        } else {
            // TEXT-10: # names the mode in use (it named the next one, read as the one chosen: ferrite#844)
            let now = if pred { "T9" } else { ["abc", "ABC", "123"][self.case as usize % 3] };
            let ok = if self.quick_edit_on() { ("OK", "Keep") } else { ("OK", "Send") };
            if pred { HintList::new(&[ok, ("1", "Mark"), ("#", now)]) } else { HintList::new(&[ok, ("#", now), ("BACK", "Delete")]) }
        }
    }
}

/// DISP-28: compose's lists repaint by row, as the channel list does: the header, the box, and each of the
/// [`LIST_VIS`] rows in its own region.
const R_LIST_BOX: usize = R_ROW + 1;
const R_LIST_ROW: usize = R_ROW + 2;
const R_LIST_GATE: usize = R_ROW + 2 + LIST_VIS;

/// The quick messages on an empty message (TEXT-6): the highlighted one in blue, scrolled to keep it in view; each
/// row repaints only when it changes (DISP-28).
#[allow(clippy::too_many_arguments)]
fn quick_rows(app: &mut App, store: &impl ChannelStore, lcd: &mut impl Panel, y: i32, sel: usize, bg: u16, ver: u32) {
    let top = sel.saturating_sub(LIST_VIS - 1).min(crate::words::QUICK - LIST_VIS);
    for k in 0..LIST_VIS {
        let i = top + k;
        let on = i == sel;
        if !app.dirty(R_LIST_ROW + k, Mix::new().h(&i).h(&on).h(&ver).h(&bg).get()) {
            continue;
        }
        let ry = y + 2 + k as i32 * 19;
        let (fg, rb) = if on { (BLUE_FG, BLUE) } else { (TEXT, bg) };
        ferrite_ui::canvas::banded(lcd, 10, ry, W - 20, 19, bg, move |lcd| {
            if on {
                lcd.fill_r(10, ry, W - 20, 19, 1, BLUE);
            }
            let mut n = Buf::<4>::new();
            let _ = uwrite!(n, "{}", i + 1);
            lcd.text4(16, ry + 14, n.as_bytes(), &BODY, if on { BLUE_FG } else { SUB }, rb);
            lcd.text4(32, ry + 14, w::fit_name(quick_text(store, i).as_bytes(), &BODY, W - 48), &BODY, fg, rb);
        });
    }
}

/// The candidate strip (TEXT-11): three at a time, the picked one selected, and where it is in the list; or
/// "no word" (TEXT-3).
fn candidate_strip(lcd: &mut impl Panel, y: i32, keys: &[u8], head: &[u8], s: Compose) {
    let n = candidates(keys, head);
    if n == 0 {
        lcd.text4(8, y + 11, "No word: # to spell it".as_bytes(), &BODY, AMBER, BG);
        return;
    }
    let from = s.pick as usize / 3 * 3;
    let mut words = [Buf::<16>::new(); 3];
    let mut k = 0;
    for (i, w) in words.iter_mut().enumerate() {
        if let Some((c, caps, _)) = candidate(keys, head, from + i) {
            *w = cased(c.as_bytes(), caps, s.pcase);
            k += 1;
        }
    }
    let items: [&[u8]; 3] = [words[0].as_bytes(), words[1].as_bytes(), words[2].as_bytes()];
    w::chips_sel(lcd, 8, y, W - 56, &items[..k], Some(s.pick as usize - from), BG);
    let mut c = Buf::<12>::new();
    let _ = uwrite!(c, "{}/{}", s.pick as usize + 1, n);
    let cw = text4_width(c.as_bytes(), &BODY);
    lcd.text4(W - 8 - cw, y + 13, c.as_bytes(), &BODY, SUB, BG);
}

#[cfg(test)]
pub(crate) fn marks() -> &'static [u8] {
    PUNCT
}

#[cfg(test)]
pub(crate) fn taps() -> [&'static [u8]; 10] {
    core::array::from_fn(|d| super::text::legend(super::text::MESSAGE_KEYS, d as u8))
}

/// While 1 cycles the marks (TEXT-2.1): every mark, the one in the text highlighted.
fn mark_strip(lcd: &mut impl Panel, y: i32, punct: u8) {
    let mut items: [&[u8]; PUNCT.len()] = [b""; PUNCT.len()];
    for (i, it) in items.iter_mut().enumerate() {
        *it = &PUNCT[i..i + 1];
    }
    w::chips_sel(lcd, 8, y, W - 16, &items, Some(punct as usize - 1), BG);
}

/// The focused field's and list's fill (DISP-18.2): FOCUS, but none in night red, where FOCUS is solid red and
/// the selected row's red bar was lost in it (a Discord report, ferrite#119): red text on black, the selection the
/// one red bar.
fn focus_fill() -> u16 {
    if ferrite_ui::theme::get() == ferrite_ui::theme::NIGHT_RED { BG } else { FOCUS }
}

fn pop<const N: usize>(b: &mut Buf<N>) {
    let t = *b;
    b.set(&t.as_bytes()[..t.len().saturating_sub(1)]);
}

/// Wrapped text on a box's colour; returns the lines used.
fn wrap_in(lcd: &mut impl Panel, x: i32, y: i32, w_: i32, y_end: i32, text: &[u8], bg: u16) -> i32 {
    let mut rest = text;
    let mut line = 0;
    while !rest.is_empty() && y + (line + 1) * 17 <= y_end {
        let cut = cut_line(rest, w_);
        // (13 rows up and 4 down: the 16 px text's box would cut the line above, and the field's border)
        let base = y + 13 + line * 17;
        lcd.text4_rows(x, base, &rest[..cut], &BODY, TEXT, bg, base - 13, base + 4);
        rest = &rest[cut..];
        line += 1;
    }
    if !rest.is_empty() {
        w::clip_note(|| ("ended", text, w_ * line, text4_width(text, &BODY)));
    }
    line
}

/// Where a wrapped line ends: after the last space that fits, or where it no longer fits.
fn cut_line(s: &[u8], w_: i32) -> usize {
    if text4_width(s, &BODY) <= w_ {
        return s.len();
    }
    let fit = w::fit(s, &BODY, w_).len().max(1);
    match s[..fit].iter().rposition(|&c| c == b' ') {
        Some(p) if p > 0 => p + 1,
        _ => fit,
    }
}

/// The caret at `at` in the wrapped text (TEXT-12; the end when nothing is after the cursor): an underline under
/// the `under` pixels before it (a letter still being tapped, or the predicted word in progress), else a bar.
fn caret(lcd: &mut impl Panel, text: &[u8], at: usize, x: i32, y: i32, w_: i32, under: i32, c: u16) {
    // the line the cursor is on, and its text up to the cursor
    let (mut rest, mut start, mut line) = (text, 0, 0);
    let mut last: &[u8] = b"";
    while !rest.is_empty() {
        let cut = cut_line(rest, w_);
        last = &text[start..at.clamp(start, start + cut)];
        if at < start + cut || rest.len() == cut {
            break;
        }
        (rest, start, line) = (&rest[cut..], start + cut, line + 1);
    }
    let lw = text4_width(last, &BODY);
    let base = y + 13 + line * 17;
    if under > 0 && !last.is_empty() {
        lcd.fill(x + lw - under.min(lw), base + crate::screens::geometry::forms::TAP_DY, under.min(lw), 2, c); // under the descenders
    } else {
        let _caret = w::over_screen(); // between two letters, against the next
        lcd.fill(x + lw + 1, base - 12, 1, 15, BLUE);
    }
}

// ---- quick messages (TEXT-7) ----

/// The nine quick messages, from the Messages screen's options: OK edits one, # puts the factory text back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QuickMsgs {
    pub cur: Cursor,
}

crate::screens::shared::mix_fields!(QuickMsgs { cur });

impl View for QuickMsgs {
    fn name(self) -> &'static str {
        "Quick messages"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Quick");
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let i = self.cur.sel as usize;
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Short) => {
                app.text.clear();
                app.open_screen(Screen::Compose(Compose::quick_edit(i as u8)));
            }
            (Key::Hash, Short) => {
                store.data().request(Op::Quick(i as u8, None));
                app.show_toast("Factory text".as_bytes(), crate::words::quick(i), false);
            }
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let cur = self.cur.step(d, crate::words::QUICK as u16, ROWS2, &ALL);
        app.screen = Screen::QuickMsgs(QuickMsgs { cur });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, 0u8);
        if !app.gate((self, cx.store.data().version())) {
            return;
        }
        app.list_head(lcd, layout::QUICK_HEAD, b"");
        let rows = self.cur.rows(crate::words::QUICK as u16, ROWS2, &ALL, |r, i| {
            let mut n = Buf::<4>::new();
            let _ = uwrite!(n, "{}", i + 1);
            let own = cx.store.data().quick(i as usize).is_some();
            let q = quick_text(cx.store, i as usize);
            let r2 = Row2 {
                tag: n.as_bytes(),
                title: q.as_bytes(),
                sub: if own { b"yours" } else { b"factory" },
                selected: i == self.cur.sel,
                ..Row2::default()
            };
            app.row2(lcd, r, &r2);
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, self.cur, crate::words::QUICK as u16, ROWS2, ROW2_H, rows, &ALL);
    }

    fn hints(self, _: &App) -> Hints {
        hints!("OK" "Edit", "#" "Factory", "BACK" "Back")
    }
}

