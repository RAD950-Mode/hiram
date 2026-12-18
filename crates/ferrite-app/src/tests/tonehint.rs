//! The tone hint (chapter 22, TSRCH-13 and TSRCH-16): the card's "Heard 88.5" in each home layout, and quick
//! settings' Tones row using it, with tone search's TX question and its # save on a channel.

use super::{store, T};
use crate::chan::ChannelStore;
use crate::screens::confirm::{Ask, Confirm};
use crate::screens::quick::Quick;
use crate::screens::shared::heard_text;
use crate::slot::{CTCSS, DCS, DCS_FLAG, DCS_INV};
use crate::Screen;
use ferrite_core::keys::Key;
use ferrite_core::msg::{Param, RadioCmd};
use ferrite_ui::fonts::BODY;
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::gfx::{text4_width, AMBER};
use ferrite_ui::text::Buf;
use ferrite_ui::theme::map;

/// TSRCH-13: "Heard 88.5" and "Heard D023I"; every standard tone and code, both polarities, fits the card's
/// state field on one line with the head text still readable (the widest, "Heard D023I/D047N", leaves "VFO · VHF").
#[test]
fn heard_text_fits() {
    let mut b = Buf::<24>::new();
    heard_text(885, 1000, &mut b);
    assert_eq!(b.as_bytes(), b"Heard 88.5");
    let all = CTCSS.iter().copied().chain(DCS.iter().flat_map(|&c| [DCS_FLAG | c, DCS_FLAG | DCS_INV | c]));
    let mut widest = 0;
    for t in all.chain([2541, 1300]) {
        heard_text(t, 0, &mut b);
        widest = widest.max(text4_width(b.as_bytes(), &BODY));
    }
    let head = text4_width("VFO \u{b7} VHF".as_bytes(), &BODY);
    let room = if ferrite_ui::fonts::LARGE { ferrite_ui::panel::W - 50 } else { 226 - 34 }; // (the RM-08: its row's width)
    if ferrite_ui::fonts::KV_WORDS {
        // Ferrite XL's 240 px of 16 px text: the hint without "Heard " beside 80 px of the head
        let bare = widest - text4_width(b"Heard ", &BODY);
        assert!(bare + 2 + 80 <= ferrite_ui::panel::W - 14 - 32, "the widest hint ({bare} px) leaves the head 80 px");
        return;
    }
    assert!(widest + 2 + head <= room, "the widest hint ({widest} px) leaves the head ({head} px) room");
}

/// TONE-20.5: a DCS code heard is also the other polarity's code sending the same bits: both show, the one with
/// the slot's own code number first (the receiving session, Oct 15, 2026: D023I sent to a D023N slot read
/// "Heard D047N").
#[test]
fn heard_dcs_names_both_polarities() {
    let mut b = Buf::<24>::new();
    let (d023n, d047n) = (DCS_FLAG | 0o023, DCS_FLAG | 0o047);
    heard_text(d047n, d023n, &mut b);
    assert_eq!(b.as_bytes(), b"Heard D023I/D047N", "on a D023N slot: its own code first");
    heard_text(d047n, 1000, &mut b);
    assert_eq!(b.as_bytes(), b"Heard D047N/D023I", "on a CTCSS slot: the normal code first");
    heard_text(DCS_FLAG | DCS_INV | 0o023, d047n, &mut b);
    assert_eq!(b.as_bytes(), b"Heard D047N/D023I", "on a D047N slot");
}

/// TSRCH-13: a hint replaces the slot's state on its card, in amber, in all three home layouts; it changes no
/// slot and opens no screen.
#[test]
fn hint_shows_on_the_card() {
    // Amber pixels in the state's corner of slot A's header (the widened field at the right, top of the card).
    let amber = |t: &mut T| {
        let mut fb = FrameBuffer::new();
        t.render(&mut fb);
        let (rows, x0) = super::ui::home::hint_area(t.app.home_layout());
        rows.flat_map(|y| (x0..ferrite_ui::panel::W - 8).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) == map(AMBER)).count()
    };
    for layout in 0..3 {
        let mut t = T::new();
        t.app.set_layout(layout);
        t.live.slots[0].squelch_open = true;
        t.wait(200);
        let without = amber(&mut t);
        t.live.slots[0].heard_tone = 885;
        t.wait(200);
        let (state, colour) = t.app.state(0, &t.live);
        assert_eq!((state, colour), ("heard", AMBER));
        assert_eq!((t.app.screen(), t.app.active()), (Screen::Home, 0), "nothing moves (decision 81)");
        let with = amber(&mut t);
        assert!(with > without + 20, "layout {layout}: the hint in amber ({without} -> {with} px)");
    }
}

/// Quick settings with the active slot's Tones row highlighted (MENU 4).
fn tones_row(t: &mut T) {
    t.tap(Key::Menu);
    t.tap(Key::Digit(4));
    assert_eq!(t.app.screen(), Screen::Quick(Quick { row: 3 }));
}

/// TSRCH-16: with a hint, OK on Tones sets the heard tone as RX and asks about TX (tone search's question); OK
/// sets TX too. Without one, OK opens the tone editor as before.
#[test]
fn quick_tones_uses_the_hint() {
    let mut t = T::new();
    tones_row(&mut t);
    t.tap(Key::Menu);
    assert!(!matches!(t.app.screen(), Screen::Confirm(_)), "no hint: the editor");
    let mut t = T::new();
    t.live.slots[0].squelch_open = true;
    t.live.slots[0].heard_tone = 885;
    t.wait(100);
    tones_row(&mut t);
    t.cmds();
    t.tap(Key::Menu);
    assert_eq!(t.app.slot(0).cfg().rx_tone, 885);
    assert!(t.cmds().contains(&RadioCmd::SlotParam { slot: 0, param: Param::RxTone, value: 885 }));
    assert!(matches!(t.app.screen(), Screen::Confirm(Confirm { ask: Ask::ToneTx(885), .. })));
    assert_eq!(t.app.slot(0).cfg().tx_tone, 0, "TX only after the question");
    t.tap(Key::Menu);
    assert_eq!(t.app.slot(0).cfg().tx_tone, 885);
    assert_eq!(t.app.screen(), Screen::Quick(Quick { row: 3 }), "back where it was asked");
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"RX and TX tone set"));
    // BACK at the question: RX only.
    let mut t = T::new();
    t.live.slots[0].heard_tone = 1000;
    t.wait(100);
    tones_row(&mut t);
    t.tap(Key::Menu);
    t.tap(Key::Exit);
    assert_eq!((t.app.slot(0).cfg().rx_tone, t.app.slot(0).cfg().tx_tone), (1000, 0));
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"RX tone set"));
}

/// TSRCH-16, TSRCH-9: on a channel the heard tone loads into the slot without touching the record; # in the
/// question saves it there.
#[test]
fn quick_tones_on_a_channel() {
    let mut t = T::new();
    t.tap(Key::VfoMem);
    assert!(t.app.slot(0).on_channel());
    t.live.slots[0].heard_tone = 1000;
    t.wait(100);
    tones_row(&mut t);
    t.tap(Key::Menu);
    t.tap(Key::Exit);
    assert_eq!(t.app.slot(0).cfg().rx_tone, 1000, "loaded");
    assert_eq!(store().zone_at(0, 0).unwrap().cfg.rx_tone, 0, "the record unchanged");
    assert!(t.app.toast.is_some_and(|x| x.body.as_bytes() == b"loaded, not saved"));
    let mut t = T::new();
    t.tap(Key::VfoMem);
    t.live.slots[0].heard_tone = 1000;
    t.wait(100);
    tones_row(&mut t);
    t.tap(Key::Menu);
    t.cmds();
    t.tap(Key::Hash);
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"Tone saved"));
    assert_eq!(t.app.screen(), Screen::Quick(Quick { row: 3 }));
}
