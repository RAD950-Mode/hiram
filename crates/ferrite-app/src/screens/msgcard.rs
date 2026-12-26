//! The message card (APRS-6.6): with Popups on (0 4 4), a message to you shows on a card over home in place of the
//! toast: "Message", the sender, its distance and direction when the heard list has its position (as Traffic's rows,
//! APRS-59.1) and the text whole, wrapped. It opens only on home ([`App::notify_message`] keeps it waiting until home
//! is back, and until the unkey) and stays until a key: OK replies, hold MENU opens its conversation (APRS-61.9), BACK closes it.
//! OK and hold MENU mark the message read; BACK leaves it unread (ferrite#739).

use super::lists::{compass_name, dist_bearing, dist_text, Txt};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Data, MsgState, Op};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::settings::Text;
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// The newest message to you for the card (RAM: 78 bytes, kept until the next one), and whether it waits to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub from: Text<10>,
    pub text: Text<67>,
    /// It came while away from home or keyed: it opens once home is back ([`App::card_tick`]).
    pub wait: bool,
}

impl Card {
    pub const NONE: Card = Card { from: Text::EMPTY, text: Text::EMPTY, wait: false };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MsgCard;

/// The sender's distance and direction from the GPS fix ("2.1 km NE", APRS-59.1's), empty when the heard list has
/// no position for it or there is no fix.
#[inline(never)]
pub(crate) fn where_from(app: &App, call: &[u8], d: &dyn Data) -> Buf<16> {
    let mut b = Buf::new();
    let st = super::aprs::heard_index(d, call);
    if let (Some(p), Some(f)) = (st.and_then(|(_, s)| s.pos), d.fix()) {
        let (m, deg) = dist_bearing(f.pos, p);
        let mut t = Buf::<12>::new();
        dist_text(m, app.set.units, &mut t);
        let _ = uwrite!(b, "{} {}", Txt(t.as_bytes()), compass_name(deg));
    }
    b
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render(app, lcd, at)`, `at` from [`where_from`].
super::layout!("msgcard");

/// APRS-6.6 (ferrite#739): the card's message read, as opening it in Messages reads it (INBOX-3.1, INBOX-7.1: one
/// fewer in the inbox, its log entry read with it): the newest unread message to us from the card's sender with its
/// text. Nothing when it is read already (in Messages, or over the link).
#[inline(never)]
fn read_it(app: &mut App, d: &dyn Data) {
    let (from, text) = (app.card.from, app.card.text);
    let k = (0..d.messages()).rev().find(|&i| {
        d.message(i).is_some_and(|m| m.inbound && m.state == MsgState::Unread && m.peer.as_bytes() == from.as_bytes() && m.text.as_bytes() == text.as_bytes())
    });
    if k.is_some_and(|k| d.request(Op::MessageRead(k))) {
        app.mail_read(1, from.as_bytes(), Some(text.as_bytes()));
    }
}

impl View for MsgCard {
    fn own_hold_menu(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Message"
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        match (e.key, e.press) {
            // OK: the reply, as Messages' OK Reply; BACK from it comes home, as the card has gone
            (Key::Menu, Press::Short) => {
                let to = app.card.from;
                read_it(app, store.data());
                app.go_home();
                super::msgs::compose(app, store, to.as_bytes());
            }
            (Key::Menu, Press::Long) => {
                let from = app.card.from;
                app.go_home();
                super::msgs::open_chat(app, store.data(), from.as_bytes()); // APRS-61.9: read there, with the rest of it
            }
            (Key::Exit, Press::Short) => app.back(), // home: it opened over home
            _ => {}
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let at = where_from(app, app.card.from.as_bytes(), cx.store.data());
        if app.dirty(R_TOP, Mix::new().h(&app.card.from).h(&app.card.text).b(at.as_bytes()).get()) {
            layout::render(app, lcd, at.as_bytes());
        }
    }

    fn hints(self, _: &App) -> Hints {
        hints!("OK" "Reply", "Hold MENU" "Chat") // BACK closes, as everywhere
    }
}
