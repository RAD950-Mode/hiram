//! UPD-21 – UPD-23 (decision 335): the simulator with no SPI parts (`--no-parts`), as a radio whose update file's
//! parts weren't written: every user of a part falls back. A menu note is left out, the self-test says the parts
//! are missing, the terminal's help and refusals say the text pack is missing, and the
//! boot screen shows the wordmark without its logo; a transmit refusal shows its number (TX-20.7). One test: the
//! parts are the process's.

mod common;

use common::Radio;
use ferrite_ui::fb::FrameBuffer;

/// UPD-21, UPD-22, UPD-23: no parts, every fallback.
#[test]
fn no_parts_every_fallback() {
    assert_eq!(ferrite_sim::parts::none(), 0);
    assert!(!ferrite_ui::logo::present() && !ferrite_app::text::present());
    // Without its part predictive text offers no words; the short forms and quick messages stay (decision 345).
    assert!(!ferrite_app::words::present() && ferrite_app::words::count(b"43") == 0);
    assert!(!ferrite_app::words::quick(0).is_empty() && ferrite_app::words::short(b"thanks").is_some());
    let mut r = Radio::new();
    // UPD-22 (ferrite#470): power on says the pack is missing, in a toast from the MCU's flash.
    r.expect_text("No text pack").expect_text(if ferrite_core::model::MODEL.id == 2 { "reinstall .ffw" } else { "reinstall the .ffw" }); // (the radio's wording)
    r.wait(3500);
    // A toast whose body is in the pack: its head alone.
    r.menu("0 1").type_("9").expect_text("No item").expect_no_text("with that number");
    r.menu("0 1").expect_text("Watch");
    assert!(!r.has_wrapped("Which slots are heard besides the active one."), "no help without the pack");
    r.menu("0 9").type_("8").press(ferrite_core::keys::Key::Left).expect_text("0 of 5").expect_wrapped("Text pack missing");
    r.menu("0 9").type_("8").expect_wrapped("PolyForm Noncommercial"); // About's licence: the MCU's flash (SELF-10)
    // TX-20.7, UPD-22 (ferrite#470): a transmit refusal without its text says its number; the fix still shows.
    r.home().run("type 1215; press OK; wait 300ms; down PTT; wait 300ms");
    r.expect_screen("Transmit refused").expect_text("TX refused (code 12)").expect_text("Mode");
    r.run("up PTT; press BACK; wait 200ms");
    // The terminal: the plain command line, `help` saying the pack is missing, a refusal's fallback.
    r.sim.term_feed(b"\r");
    r.wait(400);
    let s = String::from_utf8_lossy(&r.sim.term_take()).to_string();
    assert!(s.contains("terminal: type a command") && s.ends_with("> "), "{s:?}");
    r.sim.term_feed(b"help\r");
    r.wait(400);
    let s = String::from_utf8_lossy(&r.sim.term_take()).to_string();
    assert!(s.contains("the text pack is missing"), "{s:?}");
    r.sim.term_feed(b"ch\r");
    r.wait(400);
    let s = String::from_utf8_lossy(&r.sim.term_take()).to_string();
    assert!(s.contains("text pack is missing"), "{s:?}");
    // LINK-5, UPD-22 (ferrite#470): a link refusal whose sentence is in the pack says the pack is missing instead.
    link_refusal_without_pack(&mut r);
    r.sim.term_feed(b"get 0 7 1\r");
    r.wait(400);
    let s = String::from_utf8_lossy(&r.sim.term_take()).to_string();
    assert!(s.contains("0 7 1 1 Theme"), "commands still answer: {s:?}");
    // The boot screen: the wordmark, no logo (the logo's square is the background).
    let checks = [ferrite_ui::boot::Check { label: "MCU", value: "", state: ferrite_ui::boot::State::Ok }];
    let info = ferrite_ui::boot::BootInfo { version: "v0", callsign: None, line: None, owner: None, checks: &checks, note: None };
    let mut fb = FrameBuffer::new();
    ferrite_ui::widgets::clip_frame(); // a frame of its own: the boot screen has no hint bar
    ferrite_ui::boot::draw(&mut fb, &info);
    let bg = fb.at(2, 40);
    // (the logo's square: 64-176 x 28-140 on the RT-950 Pro; the wordmark's line 150-190 under it)
    use ferrite_ui::boot::{LOGO_X, LOGO_Y, NAME_BASE};
    use ferrite_ui::bootanim::SIZE;
    assert!((LOGO_X..LOGO_X + SIZE).all(|x| (LOGO_Y..LOGO_Y + SIZE).all(|y| fb.at(x, y) == bg)), "no logo");
    assert!((LOGO_X - 4..LOGO_X + SIZE + 4).any(|x| (NAME_BASE - 38..NAME_BASE + 2).any(|y| fb.at(x, y) != bg)), "the wordmark");
}

/// A channel written over the link with a name that isn't ASCII: `Invalid`, and the terminal's missing-pack line
/// as the reason (its own sentence is in the pack).
fn link_refusal_without_pack(r: &mut Radio) {
    use ferrite_core::link::{self as wire, msg, what, MAX_WIRE, PROTOCOL};
    let ask = |r: &mut Radio, ty: u8, seq: u8, payload: &[u8]| {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, seq, payload, &mut w).unwrap();
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&w[..n]);
        r.sim.term_feed(&bytes);
        let mut out = Vec::new();
        for _ in 0..50 {
            r.wait(20);
            out.extend(r.sim.term_take());
            if out.contains(&0) {
                break;
            }
        }
        let end = out.iter().position(|&b| b == 0).expect("an answer");
        wire::parse(&mut out[..end]).expect("a good frame").payload.to_vec()
    };
    let a = ask(r, msg::HELLO, 1, &[PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&a[..2], &[0, PROTOCOL]);
    let rd = ask(r, msg::READ_MANY, 2, &[what::CHANNEL, 0, 0, 1, 0]);
    let total = rd[5] as usize;
    let mut rec = rd[6..6 + total].to_vec();
    rec[8] = 0xC3; // not ASCII
    let mut p = vec![what::CHANNEL, 0, 0, total as u8];
    p.extend_from_slice(&rec);
    let a = ask(r, msg::WRITE_MANY, 3, &p);
    let s = String::from_utf8_lossy(&a).to_string();
    assert!(s.contains("text pack is missing"), "{s:?}");
    r.wait(11_000); // the link's hold: Enter is the terminal's again
}
