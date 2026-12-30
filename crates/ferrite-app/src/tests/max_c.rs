//! What comes in over the cable and Bluetooth, at its limits: a client gone in the middle of a write or a read, a
//! screen's readback that ends just at an answer's edge or changes between two answers, the terminal with more lines
//! and longer ones than it holds, KISS frames at their longest, and CAT with too many digits.
#![cfg_attr(not(feature = "line-cmds"), allow(unused))] // helpers for the tests gated on the line commands

use crate::ports::{Port, Ports, BT_IDLE_MS};
use crate::sample::Sample;
use crate::term::{Sink, Term};
use crate::App;
use ferrite_core::keys::Key;
use ferrite_core::link::{self as wire, msg, what, Status, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::msg::{Device, LiveAll};
use std::string::String;
use std::vec::Vec;

struct Out(Vec<u8>, usize);

impl Sink for Out {
    fn room(&self) -> usize {
        self.1.saturating_sub(self.0.len())
    }
    fn put(&mut self, b: &[u8]) {
        assert!(b.len() <= self.room());
        self.0.extend_from_slice(b);
    }
}

struct Rig {
    app: App,
    st: Sample,
    p: Ports,
    now: u32,
    out: [Out; 2],
}

impl Rig {
    fn new() -> Self {
        crate::link::radio::as_rt950();
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        app.set.bt = true;
        Rig { app, st: Sample::new(), p: Ports::new(), now: 1000, out: [Out(Vec::new(), 8192), Out(Vec::new(), 8192)] }
    }

    fn poll(&mut self) {
        self.now += 10;
        let [c, b] = &mut self.out;
        self.p.poll(&mut self.app, &self.st, &Device::default(), &LiveAll::default(), self.now, c, b);
        while let Some(w) = self.app.pop_write() {
            self.st.apply(w);
        }
    }

    fn send(&mut self, port: Port, ty: u8, p: &[u8]) {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 1, p, &mut w).unwrap();
        for &b in [0].iter().chain(&w[..n]) {
            let to = self.p.route(&self.app, port, b, self.now);
            self.p.feed(&mut self.app, &self.st, &Default::default(), &Default::default(), to, b, self.now);
        }
    }

    fn frames(&mut self, port: Port) -> Vec<(u8, Vec<u8>)> {
        let b = core::mem::take(&mut self.out[port.i()].0);
        b.split(|&c| c == 0).filter(|f| !f.is_empty()).map(|f| {
            let mut f = f.to_vec();
            let f = wire::parse(&mut f).unwrap();
            (f.ty, f.payload.to_vec())
        }).collect()
    }

    fn ask(&mut self, port: Port, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        self.send(port, ty, p);
        for _ in 0..300 {
            self.poll();
            if let Some((_, a)) = self.frames(port).into_iter().find(|f| f.0 == ty | wire::ANSWER) {
                return (a[0], a[1..].to_vec());
            }
        }
        panic!("no answer to {ty:#04x}");
    }

    fn hello(&mut self, port: Port) {
        assert_eq!(self.ask(port, msg::HELLO, &[wire::PROTOCOL]).0, 0);
    }

    fn key(&mut self, k: Key) {
        self.now += 100;
        self.app.key_down(k, self.now, &self.st);
        self.app.key_up(k, self.now + 50, &self.st);
        self.now += 100;
        self.app.tick(self.now, &LiveAll::default(), &self.st);
    }
}

/// The first 100 bytes of a 300-byte settings record.
fn half_a_record() -> Vec<u8> {
    let mut w = std::vec![what::SETTINGS, 0, 0, 0, 0];
    w.extend_from_slice(&300u16.to_le_bytes());
    w.extend_from_slice(&[0u8; 100]);
    w
}

/// LINK-28, LINK-9: an app that sends half its settings and goes away (the phone out of range, the cable pulled) left
/// that half waiting for ever: every write from the other port was `busy` until the radio was switched off. It ends
/// after the same 5 s as a write session.
#[test]
fn half_a_record_left_behind_frees_the_other_port() {
    for (gone, other) in [(Port::Bt, Port::Cable), (Port::Cable, Port::Bt)] {
        let mut r = Rig::new();
        r.hello(gone);
        r.hello(other);
        assert_eq!(r.ask(gone, msg::WRITE, &half_a_record()).0, 0);
        assert_eq!(r.ask(other, msg::BEGIN, &[1, 0]).0, Status::Busy as u8, "one port's write at a time");
        for _ in 0..600 {
            r.poll();
        }
        assert_eq!(r.ask(other, msg::BEGIN, &[1, 0]).0, 0, "free after 6 s of nothing");
        assert_eq!(r.ask(other, msg::END, &[]).0, 0);
        // the client that comes back starts its record over
        let mut second = half_a_record();
        second[3] = 100;
        assert_eq!(r.ask(gone, msg::WRITE, &second).0, Status::BadArg as u8);
        assert_eq!(r.ask(gone, msg::WRITE, &half_a_record()).0, 0);
    }
}

/// LINK-29, LINK-50: a Bluetooth client that asked for the whole channel list and went away with its port full: once
/// that connection is over nothing more of the list is sent, so the next client (which may owe a PIN) is not handed it.
#[test]
fn a_stream_ends_with_its_connection() {
    let mut r = Rig::new();
    r.hello(Port::Bt);
    r.out[1].1 = MAX_WIRE;
    r.send(Port::Bt, msg::STREAM, &[msg::READ_MANY, what::CHANNEL, 0, 0, 0xFF, 0xFF]);
    for _ in 0..5 {
        r.poll();
    }
    assert_eq!(r.frames(Port::Bt).len(), 1, "one frame, then no room");
    r.out[1].0.resize(MAX_WIRE, 1); // the module takes nothing
    r.now += BT_IDLE_MS;
    r.poll();
    r.poll();
    r.out[1].0.clear(); // the next connection
    for _ in 0..20 {
        r.poll();
    }
    assert_eq!(r.frames(Port::Bt), [], "the last connection's list");
}

/// LINK-19.5, LINK-34: a screen's readback over the link is the readback itself, line for line, however its lines fall
/// against the 240-byte answer: on every menu page, both ways of asking. A line longer than an answer is cut, never lost.
#[test]
fn readback_pages_join_to_the_whole() {
    let mut r = Rig::new();
    r.hello(Port::Cable);
    let (mut paged, mut full) = (0, 0);
    let mut paths: Vec<Vec<Key>> = std::vec![std::vec![], std::vec![Key::Menu]];
    for a in 1..10u8 {
        paths.push(std::vec![Key::Menu, Key::Digit(0), Key::Digit(a)]);
        for b in 1..10u8 {
            paths.push(std::vec![Key::Menu, Key::Digit(0), Key::Digit(a), Key::Digit(b)]);
        }
    }
    for path in paths {
        r.app.go_home();
        for &k in &path {
            r.key(k);
        }
        for (w, texts) in [(0u8, false), (3, true)] {
            let mut want: Vec<Vec<u8>> = Vec::new();
            let mut l = crate::term::cmd::Line::new();
            crate::uistate::each_line(&mut r.app, &r.st, &Device::default(), &LiveAll::default(), texts, &mut l, &mut |x| want.push(x.to_vec()));
            let mut got = Vec::new();
            let (s, mut a) = r.ask(Port::Cable, msg::UI, &[w]);
            assert_eq!(s, 0);
            let mut pages = 1;
            loop {
                assert!(a.len() < MAX_PAYLOAD);
                assert_eq!(a.last(), Some(&b'\n'), "whole lines: {path:?}");
                full += (a.len() + 1 == MAX_PAYLOAD) as u32;
                got.extend_from_slice(&a[1..]);
                if a[0] == 0 {
                    break;
                }
                pages += 1;
                assert!(pages < 200, "{path:?} never ends");
                a = r.ask(Port::Cable, msg::MORE, &[]).1;
            }
            paged += (pages > 1) as u32;
            let got: Vec<&[u8]> = got.split(|&c| c == b'\n').collect();
            assert_eq!(got.len() - 1, want.len(), "{path:?}");
            for (g, x) in got.iter().zip(&want) {
                // `ago` moves on with the clock between the two
                if !x.starts_with(b"state ") {
                    assert_eq!(String::from_utf8_lossy(g), String::from_utf8_lossy(&x[..x.len().min(MAX_PAYLOAD - 3)]), "{path:?}");
                }
            }
        }
    }
    assert!(paged > 50, "{paged}");
    assert!(full > 0, "an answer full to the byte");
}

/// LINK-34: the screen changes between a readback's answers, to one with more lines, one with fewer, and the backlight
/// off: each `MORE` still answers whole lines, the readback ends, and the next one starts at its first line.
#[test]
fn readback_of_a_screen_that_changes_between_pages() {
    let menu = [Key::Menu, Key::Digit(0), Key::Digit(5)];
    for texts in [0u8, 3] {
        for back in [false, true] {
            let mut r = Rig::new();
            r.hello(Port::Cable);
            if back {
                menu.iter().for_each(|&k| r.key(k));
            }
            let (_, mut a) = r.ask(Port::Cable, msg::UI, &[texts]);
            assert_eq!(a[0], 1, "more than one answer");
            for turn in 0..100 {
                if back {
                    r.app.go_home();
                } else if let Some(&k) = menu.get(turn) {
                    r.key(k);
                }
                let (s, m) = r.ask(Port::Cable, msg::MORE, &[]);
                assert_eq!(s, 0);
                assert!(m.len() == 1 || m.last() == Some(&b'\n'));
                a = m;
                if a[0] == 0 {
                    break;
                }
                assert!(turn < 99, "never ends");
            }
            assert_eq!(r.ask(Port::Cable, msg::MORE, &[]).1.len().min(1), r.ask(Port::Cable, msg::MORE, &[]).1.len(), "nothing more");
            assert!(r.ask(Port::Cable, msg::UI, &[texts]).1[1..].starts_with(b"screen "));
        }
    }
}

struct T {
    app: App,
    st: Sample,
    term: Term,
    out: Out,
    now: u32,
}

impl T {
    fn new() -> Self {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        let mut t = T { app, st: Sample::new(), term: Term::new(), out: Out(Vec::new(), usize::MAX), now: 1000 };
        t.send(b"\r");
        t
    }

    fn poll(&mut self) {
        self.now += 100;
        self.term.poll(&mut self.app, &self.st, &Device::default(), &LiveAll::default(), self.now, &mut self.out);
        while let Some(w) = self.app.pop_write() {
            self.st.apply(w);
        }
        while self.app.pop_cmd().is_some() {}
    }

    fn send(&mut self, b: &[u8]) -> String {
        self.out.0.clear();
        for &c in b {
            while !self.term.ready() {
                self.poll();
            }
            self.term.feed(&mut self.app, c, self.now, &self.st, &Device::default(), &LiveAll::default());
        }
        for _ in 0..4 {
            self.poll();
        }
        String::from_utf8_lossy(&self.out.0).into()
    }
}

/// TERM-13: a paste of more than 65,535 lines into `load` (a log piped in by mistake): the count stops at its top
/// instead of starting over from 0, and the radio goes on.
#[cfg(feature = "line-cmds")]
#[test]
fn a_load_past_65535_lines() {
    let mut t = T::new();
    t.send(b"load\r");
    for _ in 0..66 {
        t.send(&b"x\r".repeat(1000));
    }
    let s = t.send(b"end\r");
    assert!(s.contains("65535"), "{s:?}");
    assert!(t.send(b"set 0 7 1 Daylight\r").contains("Daylight"));
}

/// TERM-12, TERM-13: a line of 254 and 255 characters is taken, one of 256 in a load is refused and changes nothing; the
/// line after works.
#[cfg(feature = "line-cmds")]
#[test]
fn longest_lines() {
    for n in [254usize, 255, 256, 5000] {
        let mut t = T::new();
        t.send(b"load\r");
        let mut l = b"set 0 7 1 Daylight".to_vec();
        l.resize(n, b' ');
        l.push(b'\r');
        let s = t.send(&l);
        assert_eq!(s.contains("too long"), n > 255, "{n}: {s:?}");
        let s = t.send(b"set 0 7 1 Daylight\rend\r");
        assert!(s.contains(if n > 255 { "1 applied, 1 refused" } else { "2 applied, 0 refused" }), "{n}: {s:?}");
    }
}

/// TERM-12: every command with the largest and smallest numbers, a word of 200 characters and none at all; escape
/// sequences cut anywhere; windows from 1x1 to 65535x65535. The terminal always comes back to its prompt.
#[cfg(feature = "line-cmds")]
#[test]
fn commands_with_extreme_words() {
    let long = "9".repeat(200);
    let q = std::format!("\"{}\"", "Q".repeat(200));
    let words = ["", "0", "-1", "255", "256", "65535", "65536", "4000", "4001", "4294967295", "4294967296", "-2147483648", "-2147483649", "99999999999999999999", long.as_str(), q.as_str(), "\"", "=", "0 0", "9 9 9 9 9 9 9 9 9"];
    let mut t = T::new();
    for c in ["ch", "zone", "preset", "get", "set", "home", "knob", "key", "slot", "quick", "sat del", "contact", "wp", "ui", "gps", "help", "clear", "xb", "dtmf", "mem", "bk", "si", "ch 1", "zone 1", "ch 4000 rx=145", "ch 5 offset=", "ch 5 pos=", "set 0 6 9", "slot A", "beacon", "msg", "dump"] {
        for w in words {
            t.send(std::format!("{c} {w}\r").as_bytes());
            for _ in 0..3 {
                t.poll();
            }
            t.send(&[0x1B]);
        }
    }
    for (cols, rows) in [(1u16, 1u16), (200, 64), (0, 0), (65535, 65535)] {
        t.term.set_size(cols, rows);
        let cpr = std::format!("\x1b[{rows};{cols}R");
        for cut in 0..=cpr.len() {
            t.send(&cpr.as_bytes()[..cut]);
            t.send(&cpr.as_bytes()[cut..]);
        }
        t.send(b"\x03");
        t.send(b"\r");
        t.send(b"\x1b");
        let s = t.send(b"get 0 7 1\r");
        assert!(s.contains("Theme"), "{cols}x{rows}: {s:?}");
    }
}

/// KISS-4: a heard frame of the longest length goes to the app whole or not at all. The part that fitted went out with
/// no end: KISS has no checksum, so the app took it for a frame, run together with the start of the next.
#[test]
fn a_heard_frame_is_whole_or_not_sent() {
    use crate::aprs_live::{kiss_out, uaprs::kiss, FRAME_MAX};
    let mut dec = kiss::Decoder::<330>::new();
    let (mut sent, mut got) = (Vec::new(), Vec::new());
    for (fill, len, room) in [(0xC0u8, FRAME_MAX, 511), (0x41, FRAME_MAX, 511), (0x41, FRAME_MAX, 330), (0x41, FRAME_MAX, 331), (0xDB, FRAME_MAX, 659), (0xDB, FRAME_MAX, 658), (0x41, 20, 0)] {
        let f = std::vec![fill; len];
        let mut wire = Vec::new();
        let ok = kiss_out(&f, room, &mut |b| wire.push(b));
        assert!(wire.len() <= room && ok != wire.is_empty(), "{} of {room}", wire.len());
        if ok {
            sent.push(f);
        }
        for b in wire {
            if let Some(r) = dec.push(b) {
                got.push(r.data.to_vec());
            }
        }
    }
    assert_eq!(sent.len(), 3);
    assert!(got == sent);
}

/// KISS-2, KISS-11: from an app: frames of 328 bytes, every one escaped, back to back with one end byte between; one
/// over is dropped, a frame that never ends too, and the frame after each still goes.
#[test]
fn kiss_frames_at_the_limit() {
    use crate::aprs_live::{kiss_frame, uaprs::kiss, KissQueue, FRAME_MAX};
    let mut wire = Vec::new();
    for (fill, len) in [(0xC0u8, FRAME_MAX), (0xDB, FRAME_MAX), (0x41, FRAME_MAX + 1), (0x42, FRAME_MAX), (0x43, FRAME_MAX + 2), (0x44, 100_000), (0x45, 15), (0x46, 14)] {
        kiss::encode(0, &std::vec![fill; len], |b| wire.push(b));
        wire.pop(); // the next frame's first byte ends it
    }
    wire.push(kiss::FEND);
    let (mut dec, mut params) = (kiss::Decoder::<330>::new(), kiss::Params::default());
    let mut got = Vec::new();
    let mut q = KissQueue::<1024>::new();
    for b in wire {
        if let Some(d) = dec.push(b).and_then(|f| kiss_frame(&f, &mut params).map(<[u8]>::to_vec)) {
            got.push((d[0], d.len()));
            q.push(&d, 10);
        }
    }
    assert_eq!(got, [(0xC0, 328), (0xDB, 328), (0x42, 328), (0x45, 15)]);
    // the queue holds three of the longest; the short one still fits behind them
    let mut out = [0u8; FRAME_MAX];
    let n: Vec<usize> = core::iter::from_fn(|| q.pop(&mut out).map(|p| p.0)).collect();
    assert_eq!(n, [328, 328, 328, 15]);
}

/// LINK-81: CAT frequencies of too many digits, the largest number, cut short and 100,000 bytes with no end: refused, the
/// slot stays, and the next command works; a flood of tunes nobody takes off the queue leaves the last frequency.
#[cfg(feature = "cat")]
#[test]
fn cat_at_its_limits() {
    let (mut app, st) = (App::new(crate::tests::set(), crate::tests::alert()), Sample::new());
    let mut cat = ferrite_core::cat::Cat::new();
    let mut run = |app: &mut App, s: &[u8]| {
        let mut o = Vec::new();
        for &b in s {
            crate::cat::feed(&mut cat, app, &st, &LiveAll::default(), b, &mut |a| o.extend_from_slice(a));
        }
        String::from_utf8(o).unwrap()
    };
    assert_eq!(run(&mut app, b"FA00145500000;FA;"), "FA00145500000;");
    for bad in ["FA99999999999;", "FA04294967296;", "FA04440467296;", "FA001455200000;", "FA0014552000;", "FA00145520000000000000000000;", "FA-0145520000;", "FR9;", "MD;MD99;"] {
        let a = run(&mut app, bad.as_bytes());
        assert!(a.ends_with("?;"), "{bad}: {a}");
        assert_eq!(run(&mut app, b"FA;"), "FA00145500000;", "{bad}");
    }
    assert_eq!(run(&mut app, &std::vec![b'F'; 100_000]), "");
    assert_eq!(run(&mut app, b";ID;"), "?;ID019;");
    for k in 0..5000u32 {
        run(&mut app, std::format!("FA{:011};", 144_000_000 + (k % 300) * 5_000).as_bytes());
    }
    assert_eq!(run(&mut app, b"FA;"), "FA00144995000;");
    let mut n = 0;
    while app.pop_cmd().is_some() {
        n += 1;
    }
    assert!(n < 100, "{n} commands left for the radio");
}
