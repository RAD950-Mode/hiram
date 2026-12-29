//! APRS messages (chapter 25): the list's states and keys, stopping and sending again, and compose's less
//! common keys and refusals.

use super::*;
use crate::data::{Data, Draft, Message, MsgState, Op};
use crate::screens::msgs::{self, Compose};
use ferrite_ui::text::Buf;

fn sel(t: &T) -> u16 {
    match t.screen() {
        Screen::Msgs(m) => m.cur.sel,
        s => panic!("not the messages: {}", s.name()),
    }
}

/// Compose on a draft to `to` with `text`, the cursor on the text.
fn compose(t: &mut T, to: &[u8], text: &[u8]) {
    let mut d = Draft::default();
    d.to.set(to);
    d.text.set(text);
    t.s.request(Op::Draft(d));
    t.open(Dest::Compose);
    assert_eq!(t.name(), "Compose message");
}

fn draft(t: &T) -> String {
    String::from_utf8_lossy(t.s.draft().text.as_bytes()).into_owned()
}

/// The message drawn as the readback says it: the line with `what` in it.
fn line(t: &T, what: &str) -> String {
    t.readback().into_iter().find(|l| l.contains(what)).unwrap_or_else(|| panic!("no {what} in {}", t.ui()))
}

/// Messages, the row with `what` selected.
fn pick(t: &mut T, what: &str) {
    t.open(Dest::AprsMessages);
    for _ in 0..40 {
        if t.readback().iter().any(|l| l.starts_with("msg ") && l.contains(what) && l.ends_with(" sel")) {
            return;
        }
        t.tap(Key::Down);
    }
    panic!("no row {what}: {}", t.ui());
}

/// The conversation with `call`, opened from the list.
fn chat(t: &mut T, call: &str) {
    pick(t, &std::format!("\"{call}"));
    t.tap(Key::Menu);
    assert_eq!(t.name(), "APRS chat");
    t.reads(&std::format!("with=\"{call}\""));
}

/// APRS-61.1, APRS-61.2: a row a station, the newest message first: its call and contact's name, the last message
/// ("You: " before one of ours), how many are new, else our message's state; the pages are one row (DEC-22). BACK
/// leaves.
#[test]
fn list_by_station() {
    let mut t = T::new();
    t.open(Dest::AprsMessages);
    t.shows("3 stations \u{b7} ");
    t.reads("title=\"Messages\"");
    t.reads("hints \"OK\" \"Open\" \"#\" \"New\" \"Hold MENU\" \"More\"");
    let l = line(&t, "VE3KPW-9");
    assert!(l.starts_with("msg \"VE3KPW-9 Mike\" \"On my way\" ") && l.ends_with(" \"1 new\" sel"), "{l}");
    t.shows("VE3KPW-9 Mike");
    t.shows("1 new");
    let rows: Vec<String> = t.readback().into_iter().filter(|l| l.starts_with("msg ")).collect();
    assert!(rows.iter().filter(|l| l.starts_with("msg tag=\"Page\"")).count() == 1, "the pages are one row: {rows:?}");
    assert_eq!(rows.iter().filter(|l| l.contains("VE3KPW-9")).count(), 1, "{rows:?}");
    let l = line(&t, "VA3RTX");
    assert!(l.contains("\"VA3RTX Ron\" \"You: Yes, 146.940 at 20:00\"") && l.ends_with("\"try 2/5\""), "{l}");
    let l = line(&t, "VE3JLH");
    assert!(l.contains("\"You: 73, thanks for the QSO\"") && l.ends_with("\"failed\""), "{l}");
    t.taps(&[Key::Down; 3]);
    t.shows("failed");
    t.tap(Key::Down); // the list wraps
    assert_eq!(sel(&t), 0);
    t.tap(Key::Digit(5)); // nothing
    assert_eq!(t.name(), "APRS messages");
    t.tap(Key::Exit);
    assert_eq!(t.screen(), Screen::Home);
}

/// APRS-61.2, DEC-22: OK on the pages' row opens Pages; BACK is the list, on that row.
#[test]
fn the_pages_row_opens_pages() {
    let mut t = T::new();
    pick(&mut t, "tag=\"Page\"");
    let at = sel(&t);
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Log(l) if l.filter == crate::screens::log::Log::pages().filter), "{}", t.name());
    t.tap(Key::Exit);
    assert_eq!((t.name(), sel(&t)), ("APRS messages", at));
}

/// APRS-61.3, INBOX-3.1, INBOX-7.1: opening a conversation shows it from its newest message up, oldest first, ours
/// with their state, and reads every message to us in it. \u{25b2}\u{25bc} move by message and stop at its ends; BACK is the
/// list, on the station's row.
#[test]
fn a_conversation_opens_read() {
    let mut t = T::new();
    t.s.hear_message(b"VE3KPW-9", b"Here now");
    (t.app.inbox, t.app.log_unread) = (3, 5);
    chat(&mut t, "VE3KPW-9");
    t.reads("title=\"Messages\"");
    t.reads("hints \"OK\" \"Reply\"");
    assert_eq!((t.app.inbox, t.app.log_unread), (1, 3), "both read");
    assert!((0..t.s.messages()).all(|i| t.s.message(i).unwrap().state != MsgState::Unread));
    let l = line(&t, "chat ");
    assert!(l.ends_with("n=3 new=0 sel=0"), "{l}");
    let s = t.texts();
    let at = |w: &str| s.find(w).unwrap_or_else(|| panic!("{w} not in {s}"));
    assert!(at("Where are you?") < at("On my way") && at("On my way") < at("Here now"), "{s}");
    t.shows("Mike");
    t.shows("acked");
    assert!(line(&t, "Where are you?").starts_with("msg out "));
    t.taps(&[Key::Up; 5]);
    assert_eq!(sel(&t), 2, "the oldest, no further");
    t.taps(&[Key::Down; 5]);
    assert_eq!(sel(&t), 0);
    t.tap(Key::Hash); // nothing
    assert_eq!(t.name(), "APRS chat");
    t.tap(Key::Exit);
    assert_eq!((t.name(), sel(&t)), ("APRS messages", 0));
    chat(&mut t, "VE3JLH");
    t.tap(Key::Exit);
    assert!(line(&t, "VE3JLH").ends_with(" sel"), "{}", t.ui());
}

/// APRS-61.1: a station is one conversation whatever the case its messages have it in, and another SSID is another.
#[test]
fn a_station_is_its_call_and_ssid() {
    let mut t = T::new();
    t.s.hear_message(b"ve3jlh", b"lower case");
    t.s.hear_message(b"VE3JLH-7", b"the car");
    t.open(Dest::AprsMessages);
    t.shows("4 stations");
    chat(&mut t, "ve3jlh");
    t.reads(" n=2 ");
}

/// APRS-61.4: a long conversation scrolls by message, each whole on the page, the longest text and state too; the
/// selection is always on the page and the cue beside it.
#[test]
fn a_long_conversation_scrolls() {
    let mut t = T::new();
    let long = b"Seven words that wrap well, then onemuchlongerwordwithoutspaces end";
    for i in 0..9u8 {
        t.s.hear_message(b"VE3ABC-10", if i % 2 == 0 { long } else { b"Short" });
    }
    t.s.request(Op::SaveContact(crate::data::Contact { call: Buf::from(b"VE3ABC-10"), name: Buf::from(b"Twelve chars") }));
    chat(&mut t, "VE3ABC-10");
    t.shows("Twelve chars");
    for d in [Key::Up, Key::Down] {
        for _ in 0..9 {
            let on = t.readback().into_iter().filter(|l| l.starts_with("msg ") && l.ends_with(" sel")).count();
            assert_eq!(on, 1, "{}", t.ui());
            t.shows("Short");
            t.tap(d);
        }
    }
    assert_eq!(sel(&t), 0);
}

/// APRS-6.5: a message to us sent to another form of our address than the one we send as says which.
#[test]
fn the_other_address_shows() {
    let mut t = T::new();
    let mut m = Message { inbound: true, peer: Buf::from(b"VE7ABC"), text: Buf::from(b"hi"), ago_s: 0, state: MsgState::Read, to: Buf::from(b"VA7FER") };
    let meta = |t: &T, m: &Message| String::from_utf8_lossy(msgs::talk_meta(&t.app, m, Some(600)).0.as_bytes()).into_owned();
    t.app.set.set_callsign(b"VA7FER");
    t.app.set_aprs(crate::aprs::AprsCfg { ssid: 7, ..*t.app.aprs_cfg() });
    assert_eq!(meta(&t, &m), "to VA7FER 10:00");
    m.to = Buf::from(b"VA7FER-7");
    assert_eq!(meta(&t, &m), "10:00", "the address we send as: not said");
    m.to = Buf::new();
    assert_eq!(meta(&t, &m), "10:00", "not known");
}

/// APRS-13.1, APRS-13.2: hold MENU in a conversation on one being sent or one that ended opens its own options;
/// stopping one being sent cancels it (drawn "cancelled"), and one that ended goes again as the newest.
#[test]
fn stop_and_send_again() {
    let mut t = T::new();
    chat(&mut t, "VA3RTX"); // retrying
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::MsgSending), "{}", t.name());
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Not sending / VA3RTX", "the sample's own rows can't change");
    t.tap(Key::Menu); // OK: a reply
    assert_eq!(t.name(), "Compose message");
    t.tap(Key::Exit);
    compose(&mut t, b"VA3RTX", b"Test");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Message queued / VA3RTX");
    chat(&mut t, "VA3RTX");
    t.hold(Key::Menu);
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Sending stopped / VA3RTX");
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Cancelled);
    t.draw();
    t.shows("cancelled");
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::MsgEnded), "{}", t.name());
    t.tap(Key::Exit);
    // Send again: refused without a callsign, or while KISS holds APRS; then queued as the newest.
    t.s.call.set(None);
    msgs::stop_or_resend(&mut t.app, &t.s, false);
    assert_eq!(t.toast(), "Not sent / MENU 0 8 6 1");
    t.s.call.set(Some(Buf::from(b"VA7FER")));
    t.app.set.bt = true;
    t.app.set.kiss_port = 2;
    msgs::stop_or_resend(&mut t.app, &t.s, false);
    assert_eq!(t.toast(), "Not sent / KISS on: the app sends");
    t.app.set.kiss_port = 0;
    let n = t.s.messages();
    msgs::stop_or_resend(&mut t.app, &t.s, false);
    assert_eq!(t.toast(), "Message queued / VA3RTX");
    assert_eq!(t.s.messages(), n + 1);
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Pending);
    t.draw();
    assert!(line(&t, "pending").ends_with(" sel"), "the new one is selected: {}", t.ui());
}

/// APRS-61.5: a reply sent from a conversation shows at its end, selected, though an older message was before.
#[test]
fn a_reply_shows_at_the_end() {
    let mut t = T::new();
    chat(&mut t, "VE3KPW-9");
    t.tap(Key::Up);
    t.tap(Key::Menu);
    assert_eq!(t.s.draft().to.as_bytes(), b"VE3KPW-9");
    let mut d = t.s.draft();
    d.text.set(b"See you there");
    t.s.request(Op::Draft(d));
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Message queued / VE3KPW-9");
    assert_eq!((t.name(), sel(&t)), ("APRS chat", 0));
    assert!(line(&t, "See you there").ends_with("pending\" sel"), "{}", t.ui());
}

/// KEY-12: multi-tap compose: * cycles the case, # is a space, \u{25b2}\u{25bc} move between the fields, BACK on an
/// empty message goes to the recipient, OK on the recipient to the message; the 67th character is the last.
#[test]
fn multitap_keys() {
    let mut t = T::new();
    t.app.set.predictive = false;
    compose(&mut t, b"VE3KPW-9", b"");
    t.tap(Key::Digit(2)); // a
    t.tap(Key::Hash); // capitals
    t.tap(Key::Digit(3)); // D
    t.tap(Key::Star);
    t.tap(Key::Hash); // digits
    t.tap(Key::Digit(7));
    assert_eq!(draft(&t), "aD 7");
    t.reads("compose");
    t.reads("\"aD 7\"");
    t.tap(Key::Up); // to the recipient
    assert!(matches!(t.screen(), Screen::Compose(c) if c.field == 0));
    t.tap(Key::Menu); // OK: on to the message
    assert!(matches!(t.screen(), Screen::Compose(c) if c.field == 1));
    for _ in 0..4 {
        t.tap(Key::Exit);
    }
    assert_eq!(draft(&t), "");
    t.tap(Key::Exit); // an empty message: BACK goes to the recipient
    assert!(matches!(t.screen(), Screen::Compose(c) if c.field == 0));
    t.tap(Key::Down);
    // TEXT-5: full at 67.
    let mut d = t.s.draft();
    d.text.set(&[b'x'; 67]);
    t.s.request(Op::Draft(d));
    t.tap(Key::Star); // no room: nothing
    t.tap(Key::Digit(2));
    assert_eq!(t.toast(), "67 characters / the APRS limit");
    assert_eq!(draft(&t).len(), 67);
}

/// KEY-12 (ferrite#466: Compose on text entry's multi-tap step): a key tapped again goes round its letters and
/// back to the first; on the recipient 1 types only "-" and 1, round again, and letters are capitals.
#[test]
fn multitap_goes_round() {
    let mut t = T::new();
    t.app.set.predictive = false;
    compose(&mut t, b"VE3KPW-9", b"");
    for _ in 0..5 {
        t.tap(Key::Digit(2)); // a b c 2 a
    }
    assert_eq!(draft(&t), "a");
    t.wait(1100);
    for _ in 0..12 {
        t.tap(Key::Digit(1)); // . , ? ! ' / - @ : + 1, then . again
    }
    assert_eq!(draft(&t), "a.");
    t.tap(Key::Up); // the recipient
    for _ in 0..4 {
        t.tap(Key::Exit);
    }
    t.wait(1100);
    let to = |t: &T| t.s.draft().to;
    t.tap(Key::Digit(1));
    assert_eq!(to(&t).as_bytes(), b"VE3K-");
    t.tap(Key::Digit(1));
    assert_eq!(to(&t).as_bytes(), b"VE3K1");
    t.tap(Key::Digit(1));
    assert_eq!(to(&t).as_bytes(), b"VE3K-");
    t.wait(1100);
    t.tap(Key::Digit(0)); // " 0": only the 0, a second tap stays on it
    t.tap(Key::Digit(0));
    assert_eq!(to(&t).as_bytes(), b"VE3K-0");
}

/// APRS-17.8: V/M in compose sends a beacon (asked of the APRS task); the draft stays.
#[test]
fn vm_in_compose_is_a_beacon() {
    let mut t = T::new();
    t.app.set_aprs_mode(true);
    compose(&mut t, b"VE3KPW-9", b"Hi");
    t.tap(Key::VfoMem);
    assert!(t.s.beacon_asked());
    assert_eq!(draft(&t), "Hi");
}

/// TEXT-2: in predictive entry * cycles the next word's case; \u{25b2}\u{25bc} go through the candidates; OK takes the
/// word and sends.
#[test]
fn predictive_case_pick_and_ok() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"");
    for k in [4, 6, 6, 3] {
        t.tap(Key::Digit(k)); // home / good / gone...
    }
    t.tap(Key::Down);
    t.tap(Key::Up);
    t.reads("compose");
    let n = t.s.messages();
    t.tap(Key::Menu); // the word goes in, then sends
    assert_eq!(t.s.messages(), n + 1);
    let m = t.s.message(0).unwrap();
    assert!(m.text.as_bytes()[0].is_ascii_uppercase(), "a capital starts it: {:?}", core::str::from_utf8(m.text.as_bytes()));
}

/// TEXT-3: OK with keys that spell nothing doesn't send: "No word"; the same for PTT's send.
#[test]
fn predictive_no_word_does_not_send() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"Hi ");
    for _ in 0..4 {
        t.tap(Key::Digit(9));
    }
    let n = t.s.messages();
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "No word / # to spell it");
    assert_eq!(t.s.messages(), n);
    msgs::send(&mut t.app, &t.s);
    assert_eq!(t.s.messages(), n, "send refuses the same");
    // TEXT-10: # with keys that spell nothing: they go, and multi-tap's abc starts
    t.tap(Key::Hash);
    assert!(!t.app.set.predictive);
    assert!(t.app.text.is_empty());
}

/// TEXT-3, TEXT-12: keys that spell nothing stop a held digit, 1's mark and \u{25c0} too ("No word"); PTT's send takes
/// a word being predicted as it stands.
#[test]
fn predictive_no_word_other_keys() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"Hi ");
    for _ in 0..4 {
        t.tap(Key::Digit(9));
    }
    for k in [Key::Digit(1), Key::Left] {
        t.app.toast = None;
        t.tap(k);
        assert_eq!(t.toast(), "No word / # to spell it", "{k:?}");
    }
    t.app.toast = None;
    t.hold(Key::Digit(7));
    assert_eq!(t.toast(), "No word / # to spell it");
    assert_eq!(draft(&t), "Hi ");
    for _ in 0..4 {
        t.tap(Key::Exit);
    }
    for k in [4, 6, 6, 3] {
        t.tap(Key::Digit(k));
    }
    let n = t.s.messages();
    msgs::send(&mut t.app, &t.s);
    assert_eq!(t.s.messages(), n + 1, "sent with the word in it");
    assert!(t.s.message(0).unwrap().text.as_bytes().starts_with(b"Hi "));
}

/// TEXT-5: holding a digit, or 1's mark, past the limit beeps and says so; a word too long for the room too.
#[test]
fn predictive_limit_paths() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", &[b'x'; 67]);
    t.hold(Key::Digit(7));
    assert_eq!(t.toast(), "67 characters / the APRS limit");
    t.app.toast = None;
    t.tap(Key::Digit(1));
    assert_eq!(t.toast(), "67 characters / the APRS limit");
    assert_eq!(draft(&t).len(), 67);
    // a word typed with one place left: its keys beep at the second
    compose(&mut t, b"VE3KPW-9", &[b'x'; 66]);
    t.tap(Key::Digit(4));
    t.app.toast = None;
    t.tap(Key::Digit(6));
    assert_eq!(t.toast(), "67 characters / the APRS limit");
}

/// SETUP-13.1, KISS-10, APRS-8: send refuses a callsign over 6, KISS holding APRS, and an empty message.
#[test]
fn send_refusals() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"");
    t.tap(Key::Menu); // empty: the quick list's first goes in (TEXT-6)
    let mut d = t.s.draft();
    d.text.clear();
    t.s.request(Op::Draft(d));
    t.app.set.predictive = false;
    t.tap(Key::Menu);
    assert_eq!(t.toast(), by_radio!("Nothing to send / write a message", rm08 = "Nothing to send / type a message"));
    t.s.call.set(Some(Buf::from(b"VA7FERXY")));
    msgs::send(&mut t.app, &t.s);
    assert_eq!(t.toast(), "Callsign over 6 / no APRS");
    t.app.set.bt = true;
    t.app.set.kiss_port = 2;
    msgs::send(&mut t.app, &t.s);
    assert_eq!(t.toast(), "Not sent / KISS on: the app sends");
}

/// APRS-39, TEXT-10: a message to a service stays in multi-tap: # goes round abc, ABC, 123 without T9, and the
/// choice of T9 is kept for the next message.
#[test]
fn service_recipient_stays_multitap() {
    let mut t = T::new();
    compose(&mut t, b"WXBOT", b"");
    for _ in 0..4 {
        t.tap(Key::Hash);
        assert!(t.app.set.predictive, "the choice is kept");
    }
    // abc, ABC, 123, abc, ABC (the service's format shows where the mode would)
    assert!(matches!(t.app.screen, Screen::Compose(c) if c.case == 1), "{:?}", t.app.screen);
}

/// TEXT-10 (Daria, an alpha tester): # goes round T9, abc, ABC, 123 and back to T9 on a message, the hint bar
/// naming the next; hold * no longer switches.
#[test]
fn hash_cycles_t9_and_multitap() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"");
    // (landscape: the quick messages take the strip's place while they are up)
    t.shows(if ferrite_ui::panel::W > ferrite_ui::panel::H { "Quick messages" } else { "Typing: T9" });
    for want in ["abc", "ABC", "123", "T9"] {
        t.tap(Key::Hash);
        t.shows(&std::format!("Typing: {want}"));
        assert_eq!(t.app.set.predictive, want == "T9");
    }
    t.hold(Key::Star);
    assert!(t.app.set.predictive, "hold * changes nothing");
    // a word in progress goes in before multi-tap starts
    for k in [4, 6, 6, 3] {
        t.tap(Key::Digit(k));
    }
    t.tap(Key::Hash);
    assert!(!t.app.set.predictive && t.app.text.is_empty());
    let d = t.s.draft();
    assert_eq!(d.text.len(), 4, "the word kept: {:?}", core::str::from_utf8(d.text.as_bytes()));
}

/// APRS-39: GWALL, the graffiti wall (suggested by Daria, an alpha tester): a service, its format shown.
#[test]
fn gwall_is_a_service() {
    let k = crate::screens::contacts::service(b"GWALL").expect("GWALL is a service");
    assert_eq!(crate::screens::contacts::SERVICES[k].1, "Graffiti wall");
    for (call, _, f) in crate::screens::contacts::SERVICES {
        // (Ferrite XL: the format alone where "Format: " and it don't fit)
        let line = if ferrite_ui::fonts::KV_WORDS { std::string::String::from(f) } else { std::format!("Format: {f}") };
        let w = ferrite_ui::gfx::text4_width(line.as_bytes(), &ferrite_ui::fonts::BODY);
        assert!(w <= ferrite_ui::panel::W - 16, "{call}'s format line is {w} px");
    }
    let mut t = T::new();
    compose(&mut t, b"GWALL", b"");
    t.draw();
    // (Ferrite XL: the format alone, "Format: " and it being wider than the line)
    t.shows(if ferrite_ui::fonts::KV_WORDS { "message (? for help)" } else { "Format: message (? for help)" });
}

/// APRS-38: on an empty recipient the knob moves through the address book.
#[test]
fn knob_moves_the_address_book() {
    let mut t = T::new();
    compose(&mut t, b"", b"");
    let q = |t: &T| match t.screen() {
        Screen::Compose(c) => c.quick,
        _ => panic!(),
    };
    let q0 = q(&t);
    t.knob(1);
    assert_eq!(q(&t), q0 + 1);
    t.knob(-2);
    assert_ne!(q(&t), q0 + 1, "wraps backwards");
}

/// APRS-50: the comment's editor holds 40 characters and says so at the limit.
#[test]
fn comment_limit() {
    let mut t = T::new();
    t.app.set.predictive = false;
    t.open(Dest::AprsMessages); // the APRS settings load from their owner at the first tick
    t.app.set_aprs_comment(&[b'c'; 40]);
    t.app.screen = Screen::Compose(Compose::comment_edit());
    t.draw();
    assert_eq!(t.name(), "Comment");
    t.reads("title=\"Comment\"");
    t.wait(1100);
    t.tap(Key::Digit(2));
    assert_eq!(t.toast(), by_radio!("40 characters / the comment limit", rm08 = "40 characters / comment limit"));
}

/// APRS-46.1, MENU-23: hold MENU on a message, then Delete message and OK again: that one goes (an unread one
/// leaves the mail badge too), the list closes up under the cursor; from an open message, the list again.
#[test]
fn delete_one() {
    let mut t = T::new();
    t.app.inbox = 1;
    chat(&mut t, "VE3KPW-9");
    let n = t.s.messages();
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::Msg), "{}", t.name());
    t.shows("Delete message");
    t.tap(Key::Menu);
    assert_eq!(t.s.messages(), n, "asks first");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Message deleted / VE3KPW-9");
    assert_eq!(t.s.messages(), n - 1);
    assert_eq!((t.name(), sel(&t)), ("APRS chat", 0), "the conversation goes on");
    t.hides("On my way");
    // The last one: the list again, without the station.
    t.hold(Key::Menu);
    option(&mut t, "Delete message");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Message deleted / VE3KPW-9");
    assert_eq!(t.name(), "APRS messages");
    t.shows("2 stations");
}

/// APRS-61.8: Delete chat, after a confirm, on a station in the list or in its conversation: every message
/// with it goes, an unread one off the mail badge; the others stay, and the list closes up under the cursor.
#[test]
fn delete_a_conversation() {
    let mut t = T::new();
    t.open(Dest::AprsMessages);
    let n = t.s.messages();
    t.app.inbox = 1;
    t.hold(Key::Menu); // VE3KPW-9, one unread
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::Chat), "{}", t.name());
    t.shows("Delete chat");
    t.tap(Key::Menu);
    assert_eq!(t.s.messages(), n, "asks first");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Chat deleted / VE3KPW-9");
    assert_eq!((t.s.messages(), t.app.inbox), (n - 2, 0));
    assert_eq!((t.name(), sel(&t)), ("APRS messages", 0));
    t.shows("2 stations");
    t.hides("VE3KPW-9");
    // from the conversation: the list again
    chat(&mut t, "VA3RTX");
    t.hold(Key::Menu);
    option(&mut t, "Delete chat");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Chat deleted / VA3RTX");
    assert_eq!(t.name(), "APRS messages");
    t.shows("1 station");
    // the pages' row and an empty list have none
    pick(&mut t, "tag=\"Page\"");
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::Messages), "{}", t.name());
}

/// APRS-61.9, APRS-13.6: every row of the list's options is there with a station selected too (nearly always).
#[test]
fn a_stations_options_have_the_lists() {
    let mut t = T::new();
    t.open(Dest::AprsMessages);
    t.hold(Key::Menu);
    for name in ["Delete chat", "Write a message", "Quick messages", "Contacts", "Mark all read", "Delete all messages", "APRS settings", "Message retries"] {
        assert!(t.readback().iter().any(|l| l.contains("sel") && l.contains(name)), "{name}: {}", t.ui());
        t.tap(Key::Down);
    }
}

/// APRS-6.4: a message to everyone shows above the stored messages (its addressee as the tag, unread dot); OK opens
/// it ("To CQ") and reads it without touching the envelope's count; OK again replies to its sender. The stored
/// messages below keep their own actions: hold MENU and delete takes the stored one under the cursor.
#[test]
fn notices_above_the_inbox() {
    let mut t = T::new();
    t.s.add_notice(crate::data::Notice { from: Buf::from(b"VE7GPL-7"), to: Buf::from(b"CQ"), text: Buf::from(b"anyone on?"), ago_s: 60, unread: true });
    t.app.inbox = 1;
    t.open(Dest::AprsMessages);
    t.shows("anyone on?");
    t.shows("VE7GPL-7");
    assert_eq!(sel(&t), 0);
    // Hold MENU on it: the messages' general options (nothing to stop, resend or delete)
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::Messages), "{}", t.name());
    t.tap(Key::Exit);
    // OK opens it, read; the envelope keeps its count (a notice isn't in it)
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Msgs(m) if m.open), "{}", t.name());
    t.draw();
    t.shows("To CQ");
    t.shows("anyone on?");
    assert!(!t.s.notice(0).unwrap().unread);
    assert_eq!(t.app.inbox, 1);
    // OK again: a reply to its sender
    t.tap(Key::Menu);
    assert_eq!(t.name(), "Compose message");
    assert_eq!(t.s.draft().to.as_bytes(), b"VE7GPL-7");
    // the first station is the next row: deleting there deletes its messages, not the notice
    t.open(Dest::AprsMessages);
    let n = t.s.messages();
    t.tap(Key::Down);
    assert_eq!(sel(&t), 1);
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Options(o) if o.of == crate::screens::opts::Of::Chat), "{}", t.name());
    t.taps(&[Key::Menu, Key::Menu]); // Delete chat, asked first
    assert_eq!(t.toast(), "Chat deleted / VE3KPW-9");
    assert_eq!(t.s.messages(), n - 2);
    assert_eq!(t.s.notices(), 1, "the notice stays");
}

/// Picks the row that says `label` on the options page.
fn option(t: &mut T, label: &str) {
    for _ in 0..12 {
        if t.readback().iter().any(|l| l.contains("sel") && l.contains(label)) {
            return t.tap(Key::Menu);
        }
        t.tap(Key::Down);
    }
    panic!("no option {label}: {}", t.ui());
}

/// The arrival of a message to us, as the APRS task passes it on: the store has it, then the App says so.
fn arrives(t: &mut T, from: &[u8], text: &[u8]) {
    t.s.hear_message(from, text);
    t.app.notify_message(from, text);
    t.wait(200);
}

/// APRS-61.6: a message from another station while a conversation is open: it stays on the screen, OK replies to its
/// station, and the new one says so as anywhere (its card on home, or a toast) and stays unread. (Before conversations
/// the page remembered a place in the list, so the newer message took over the page and OK replied to its sender.)
#[test]
fn an_arrival_from_another_station() {
    let mut t = T::new();
    chat(&mut t, "VE3KPW-9");
    t.app.inbox = 0;
    arrives(&mut t, b"VA3RTX", b"Different station");
    t.shows("On my way");
    t.hides("Different station");
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Unread, "not shown, so not read");
    assert!(t.app.card.wait, "its card waits for home");
    assert_eq!(t.app.inbox, 1);
    t.app.set.msg_card = false;
    arrives(&mut t, b"VA3RTX", b"And again");
    assert_eq!(t.toast(), "VA3RTX / And again");
    t.tap(Key::Menu);
    assert_eq!(t.s.draft().to.as_bytes(), b"VE3KPW-9", "the reply goes to the station on the screen");
}

/// APRS-61.6: one from the station whose conversation is open shows under the others, selected and read, with no card
/// or toast; with an older message selected the page stays, the new one unread and said in the heading, until the
/// selection comes down to it.
#[test]
fn an_arrival_in_the_open_conversation() {
    let mut t = T::new();
    chat(&mut t, "VE3KPW-9");
    t.app.inbox = 0;
    arrives(&mut t, b"VE3KPW-9", b"Parking now");
    assert!(line(&t, "Parking now").ends_with(" sel"), "{}", t.ui());
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Read);
    assert_eq!((t.app.inbox, t.app.card.wait, t.toast().as_str()), (0, false, ""));
    t.tap(Key::Up); // "On my way"
    arrives(&mut t, b"VE3KPW-9", b"At the door");
    assert!(line(&t, "On my way").ends_with(" sel"), "{}", t.ui());
    t.shows("1 new");
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Unread);
    assert_eq!(t.app.inbox, 1);
    t.taps(&[Key::Down, Key::Down]);
    assert_eq!((t.s.message(0).unwrap().state, t.app.inbox, t.app.card.wait), (MsgState::Read, 0, false));
    t.hides("1 new");
}

/// APRS-61.6: with the screen dark nothing is read: the message waits below, unread and in the mail badge, until the
/// selection comes down to it on a lit screen.
#[test]
fn an_arrival_with_the_screen_dark() {
    let mut t = T::new();
    t.app.set.wake_on = 0; // nothing but a key wakes it
    chat(&mut t, "VE3KPW-9");
    t.app.inbox = 0;
    for _ in 0..40 {
        if t.app.dark() {
            break;
        }
        t.wait(60_000);
    }
    assert!(t.app.dark(), "the light goes out in the conversation");
    arrives(&mut t, b"VE3KPW-9", b"Are you asleep?");
    assert_eq!((t.s.message(0).unwrap().state, t.app.inbox), (MsgState::Unread, 1));
    t.tap(Key::Down); // wakes it
    assert!(!t.app.dark());
    assert!(line(&t, "On my way").ends_with(" sel"), "{}", t.ui());
    t.shows("1 new");
    assert_eq!(t.s.message(0).unwrap().state, MsgState::Unread, "the waking key reads nothing");
    t.tap(Key::Down);
    assert_eq!((t.s.message(0).unwrap().state, t.app.inbox), (MsgState::Read, 0));
    assert!(line(&t, "Are you asleep?").ends_with(" sel"), "{}", t.ui());
}

/// APRS-61.6: in the list a new message leaves the selection on its station (or on the pages, or a message to
/// everyone), wherever that row goes.
#[test]
fn an_arrival_keeps_the_lists_row() {
    let mut t = T::new();
    for what in ["VA3RTX", "tag=\"Page\"", "VE3JLH"] {
        pick(&mut t, what);
        arrives(&mut t, b"VE7NEW", b"New here");
        assert!(line(&t, what).ends_with(" sel"), "{what}: {}", t.ui());
        t.s.add_notice(crate::data::Notice { from: Buf::from(b"VA7IF"), to: Buf::from(b"CQ"), text: Buf::from(what.as_bytes()), ago_s: 0, unread: true });
        t.draw();
        assert!(line(&t, what).contains(what) && t.readback().iter().any(|l| l.contains(what) && l.ends_with(" sel")), "{what}: {}", t.ui());
    }
    pick(&mut t, "msg \"VE3JLH");
    arrives(&mut t, b"VE3JLH", b"To the top");
    let l = line(&t, "To the top");
    assert!(l.ends_with(" sel"), "it goes with its station: {l}");
}

/// APRS-61.7, APRS-18: with C the APRS slot active, PTT in a conversation writes to its station; elsewhere the message
/// editor opens as before.
#[test]
fn ptt_writes_to_the_station() {
    let mut t = T::ready();
    t.app.set.set_callsign(b"VA7FER");
    t.app.set_aprs_mode(true);
    t.wait(300);
    t.app.active = 2;
    chat(&mut t, "VA3RTX");
    t.ptt(true);
    t.ptt(false);
    assert_eq!(t.name(), "Compose message");
    assert_eq!(t.s.draft().to.as_bytes(), b"VA3RTX");
    assert!(t.app.radio.keyed.is_none());
}

/// APRS-61.9: hold MENU on the message card opens the sender's conversation, read; BACK is the list, then home.
#[test]
fn the_card_opens_its_conversation() {
    let mut t = T::new();
    t.app.inbox = 1; // the sample's
    arrives(&mut t, b"VE3KPW-9", b"Turn around");
    assert_eq!(t.name(), "Message");
    t.reads("\"Hold MENU\" \"Chat\"");
    t.hold(Key::Menu);
    assert_eq!(t.name(), "APRS chat");
    t.shows("Turn around");
    t.shows("On my way");
    assert_eq!(t.app.inbox, 0, "all of it read");
    t.tap(Key::Exit);
    assert_eq!((t.name(), sel(&t)), ("APRS messages", 0));
    t.tap(Key::Exit);
    assert_eq!(t.name(), "Home");
}

/// APRS-6.4: the same for an open message to everyone when another comes.
#[test]
fn an_arrival_leaves_the_open_notice() {
    let mut t = T::new();
    let cq = |from: &[u8], text: &[u8]| crate::data::Notice { from: Buf::from(from), to: Buf::from(b"CQ"), text: Buf::from(text), ago_s: 60, unread: true };
    t.s.add_notice(cq(b"VE7GPL-7", b"anyone on?"));
    t.open(Dest::AprsMessages);
    t.tap(Key::Menu);
    t.s.add_notice(cq(b"VA7IF", b"net at 8"));
    t.draw();
    t.shows("anyone on?");
    t.tap(Key::Menu);
    assert_eq!(t.s.draft().to.as_bytes(), b"VE7GPL-7");
}

/// APRS-6.6: a message read before its card could show (it came away from home) has no card on home any more.
#[test]
fn a_read_message_shows_no_card() {
    let mut t = T::new();
    t.open(Dest::EventLog);
    arrives(&mut t, b"VE3KPW-9", b"Read me first");
    t.open(Dest::AprsMessages);
    t.tap(Key::Menu); // read here
    t.shows("Read me first");
    t.hold(Key::Exit);
    t.wait(300);
    assert_eq!(t.name(), "Home", "no card for a message read already");
    // by Mark all read, or deleted: the same (over the link: link/sub/tests.rs)
    for all in [true, false] {
        t.open(Dest::EventLog);
        arrives(&mut t, b"VE3KPW-9", b"And me");
        t.open(Dest::AprsMessages);
        if all {
            t.hold(Key::Menu);
            option(&mut t, "Mark all read");
        } else {
            msgs::delete_chat(&mut t.app, &t.s);
        }
        t.app.go_home();
        t.wait(300);
        assert_eq!(t.name(), "Home", "all: {all}");
    }
    // one from another station still has its card
    t.open(Dest::EventLog);
    arrives(&mut t, b"VA3RTX", b"Mine");
    t.app.mail_read(0, b"VE3KPW-9", None);
    t.app.go_home();
    t.wait(300);
    assert_eq!(t.name(), "Message");
}

/// TEXT-10, TEXT-11.1 (ferrite#844): the hint bar names the typing mode the keys type in, as the "Typing:" line does
/// ("# ABC" while they typed small letters, the next mode, was read as the mode chosen).
#[test]
fn compose_hints_name_the_mode_in_use() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW-9", b"");
    for (mode, typed) in [("abc", "a"), ("ABC", "A"), ("123", "2")] {
        t.tap(Key::Hash);
        t.tap(Key::Digit(2));
        t.wait(1500);
        t.shows(&std::format!("Typing: {mode}"));
        assert!(draft(&t).ends_with(typed), "{mode} typed {:?}", draft(&t));
        assert!(t.app.screen.hints(&t.app).as_slice().contains(&("#", mode)), "typing {mode}: {:?}", t.app.screen.hints(&t.app).as_slice());
    }
    t.tap(Key::Hash);
    t.shows("Typing: T9");
    assert!(t.app.screen.hints(&t.app).as_slice().contains(&("#", "T9")));
    t.tap(Key::Digit(4)); // a word in progress
    assert!(t.app.screen.hints(&t.app).as_slice().contains(&("#", "T9")));
}

/// KEY-12, SETUP-12: a recipient takes capitals and digits, so # there goes between ABC and 123: "Typing: abc" was
/// shown while capitals went in.
#[test]
fn recipient_mode_is_what_it_types() {
    let mut t = T::new();
    compose(&mut t, b"VE3KPW", b"");
    t.tap(Key::Exit); // from the empty message to the recipient
    for (mode, typed) in [("ABC", b'A'), ("123", b'2'), ("ABC", b'A')] {
        t.shows(&std::format!("Typing: {mode}"));
        t.tap(Key::Digit(2));
        t.wait(1500);
        assert_eq!(t.s.draft().to.as_bytes().last(), Some(&typed), "typing {mode}");
        t.tap(Key::Hash);
    }
}
