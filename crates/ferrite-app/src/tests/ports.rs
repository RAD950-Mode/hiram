//! The two remote ports (roadmap 3d): the terminal and the link on Bluetooth, the cable's priority for the
//! terminal, a link session on each port at once (LINK-28), KISS beside them, and the PIN Bluetooth gives
//! (TERM-25, LINK-7, LINK-30).
#![cfg_attr(not(feature = "line-cmds"), allow(unused))] // helpers for the tests gated on the line commands

use crate::link;
use crate::chan::ChannelStore;
use ferrite_core::link::what;
use crate::ports::{Port, Ports, To, BT_IDLE_MS};
use crate::sample::Sample;
use crate::term::Sink;
use crate::{App, Screen};
use ferrite_core::link::{self as wire, msg, Status, MAX_WIRE};
use ferrite_core::msg::{Device, LiveAll};
use std::vec::Vec;

#[derive(Default)]
struct Out(Vec<u8>);

impl Sink for Out {
    fn room(&self) -> usize {
        8192
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Rig {
    app: App,
    st: Sample,
    p: Ports,
    now: u32,
    cable: Out,
    bt: Out,
}

impl Rig {
    fn new() -> Self {
        #[cfg(feature = "flavour-hiram")]
        link::voice_tx_test_reset();
        crate::link::radio::as_rt950(); // the write and audio paths, on every radio's tests
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        app.set.bt = true;
        Rig { app, st: Sample::new(), p: Ports::new(), now: 1000, cable: Out::default(), bt: Out::default() }
    }

    /// Bytes from a port, each routed and fed; then a few polls. What each byte was routed to.
    fn send(&mut self, port: Port, bytes: &[u8]) -> Vec<To> {
        let mut to = Vec::new();
        for &b in bytes {
            let t = self.p.route(&self.app, port, b, self.now);
            to.push(t);
            self.p.feed(&mut self.app, &self.st, &Default::default(), &Default::default(), t, b, self.now);
            while let Some(w) = self.app.pop_write() {
                self.st.apply(w);
            }
            self.poll();
        }
        for _ in 0..3 {
            self.poll();
        }
        to
    }

    fn poll(&mut self) {
        self.now = self.now.wrapping_add(10); // the firmware's count wraps (fuzz_ports_recover starts anywhere in it)
        self.p.poll(&mut self.app, &self.st, &Device::default(), &LiveAll::default(), self.now, &mut self.cable, &mut self.bt);
        while let Some(w) = self.app.pop_write() {
            self.st.apply(w);
        }
    }

    /// One link request from `port`: its answer's status.
    fn ask(&mut self, port: Port, ty: u8, payload: &[u8]) -> u8 {
        self.ask_full(port, ty, payload).0
    }

    /// One link request from `port`: its answer's status and the rest of the payload; nothing reaches the other port.
    fn ask_full(&mut self, port: Port, ty: u8, payload: &[u8]) -> (u8, Vec<u8>) {
        let before = if port == Port::Bt { self.cable.0.len() } else { self.bt.0.len() };
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 1, payload, &mut w).unwrap();
        let mut f = std::vec![0u8];
        f.extend_from_slice(&w[..n]);
        self.send(port, &f);
        let out = if port == Port::Bt { &mut self.bt } else { &mut self.cable };
        let mut a = core::mem::take(&mut out.0);
        assert_eq!(a.last(), Some(&0), "one delimited answer");
        let k = a.len() - 1;
        let p = wire::parse(&mut a[..k]).unwrap().payload.to_vec();
        let after = if port == Port::Bt { self.cable.0.len() } else { self.bt.0.len() };
        assert_eq!(before, after, "the answer went to the asking port only");
        (p[0], p[1..].to_vec())
    }
}

/// TERM-25: the terminal opens on Bluetooth with Enter and draws there, not on the cable; with no PIN lock it
/// reads and writes at once, with no prompt on the radio (LINK-7, decision 104).
#[cfg(feature = "line-cmds")]
#[test]
fn bluetooth_terminal_without_pin() {
    let mut r = Rig::new();
    r.send(Port::Bt, b"\r");
    assert_eq!(r.p.owner(), Port::Bt);
    assert!(r.p.term.on());
    assert!(!r.bt.0.is_empty() && r.cable.0.is_empty(), "drawn on Bluetooth only");
    r.send(Port::Bt, b":home 3\r");
    assert_eq!(r.app.set.home_ch, Some(2), "written, no approval");
    assert!(!matches!(r.app.screen(), Screen::Link(_)), "no prompt on the radio");
    assert!(crate::term::cmd::writes(b"home 3") && !crate::term::cmd::writes(b"get 0 9 2 1") && !crate::term::cmd::writes(b"ch 12"));
    assert!(crate::term::cmd::writes(b"bk 0 30 0") && crate::term::cmd::writes(b"ch 12 \"X\" 146.52"));
}

/// LINK-30, LINK-31: with the PIN lock on, a Bluetooth terminal asks for the radio's PIN before anything else
/// (shown as *, nothing else read); wrong ones count toward the radio's own wait (PIN-3); the cable never asks.
#[cfg(feature = "line-cmds")]
#[test]
fn bluetooth_terminal_asks_for_the_pin() {
    let mut r = Rig::new();
    (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (2468, 4, 1);
    r.send(Port::Bt, b"\r");
    assert!(r.p.term.on());
    let shown = std::string::String::from_utf8_lossy(&r.bt.0).into_owned();
    assert!(shown.contains("PIN"), "the prompt: {shown}");
    let home = r.app.set.home_ch;
    r.send(Port::Bt, b":home 3\r");
    assert_eq!(r.app.set.home_ch, home, "nothing runs before the PIN");
    assert_eq!(r.app.set.pin_misses, 1, "only its digit was read, as a wrong PIN");
    r.send(Port::Bt, b"1111\r");
    assert_eq!(r.app.set.pin_misses, 2, "a wrong PIN counts on the radio");
    r.bt.0.clear();
    r.send(Port::Bt, b"2468\r");
    assert_eq!(r.app.set.pin_misses, 0);
    r.send(Port::Bt, b":home 3\r");
    assert_eq!(r.app.set.home_ch, Some(2), "runs after the PIN");
    // the cable takes over: never asked
    let mut c = Rig::new();
    (c.app.set.pin, c.app.set.pin_len, c.app.set.pin_mode) = (2468, 4, 1);
    c.send(Port::Cable, b"\r");
    c.send(Port::Cable, b":home 3\r");
    assert_eq!(c.app.set.home_ch, Some(2), "the cable is trusted");
}

/// The cable always takes the terminal (physical access, LINK-7); while it has it, Bluetooth's terminal bytes are
/// dropped, and Bluetooth gets it back once the cable's terminal has closed (LINK-28).
#[test]
fn the_cable_wins() {
    let mut r = Rig::new();
    r.send(Port::Bt, b"\r");
    assert_eq!(r.p.owner(), Port::Bt);
    r.send(Port::Cable, b"\r");
    assert_eq!(r.p.owner(), Port::Cable, "the cable took it");
    assert!(r.p.term.on() && !r.cable.0.is_empty());
    let to = r.send(Port::Bt, b"x");
    assert_eq!(to, [To::Drop]);
    assert_eq!(r.p.owner(), Port::Cable);
    r.send(Port::Cable, &[0x03]); // Ctrl-C closes the cable's terminal
    r.poll();
    assert!(!r.p.term.on());
    r.send(Port::Bt, b"\r");
    assert_eq!(r.p.owner(), Port::Bt, "free again: Bluetooth takes it");
}

/// KISS-6: with 0 5 8 on Bluetooth, Bluetooth's bytes are KISS while the cable keeps its terminal; on Cable,
/// the cable's are.
#[test]
fn kiss_beside_the_terminal() {
    let mut r = Rig::new();
    r.app.set.kiss_port = 2;
    r.send(Port::Cable, b"\r");
    assert!(r.p.term.on());
    assert_eq!(r.send(Port::Bt, &[0xC0, 0x00, 0x82]), [To::Kiss; 3]);
    assert!(r.p.term.on() && r.p.owner() == Port::Cable, "the cable's terminal stays");
    r.app.set.kiss_port = 1;
    assert_eq!(r.send(Port::Cable, &[0xC0]), [To::Kiss]);
}

/// KISS-5, KISS-6, KISS-7, KISS-11 (the 0.9.9 report "KISS TX over Bluetooth"): a client's frame over Bluetooth
/// arrives as the BLE bridges write it, 20 bytes at a time with gaps, an escape split across two writes, a
/// TXDELAY command ahead and a frame for port 1 after; with a PIN lock on, which KISS never asks for. Every byte
/// reaches the KISS TNC and the frame to key is the client's AX.25 bytes exactly, as over the cable.
#[test]
fn kiss_over_bluetooth_in_ble_writes() {
    use crate::aprs_live::{kiss_frame, uaprs::kiss};
    // APRS-ish UI frame: dest, source, one digi, control, PID, and information with both bytes KISS escapes
    let mut ax = Vec::new();
    for (call, ssid, last) in [(&b"APRS  "[..], 0u8, false), (b"VE7XYZ", 9, false), (b"WIDE1 ", 1, true)] {
        ax.extend(call.iter().map(|c| c << 1));
        ax.push(0x60 | ssid << 1 | last as u8);
    }
    ax.extend([0x03, 0xF0]);
    ax.extend(b">KISS over BLE ");
    ax.extend([0xC0, 0xDB, 0xC0]);
    ax.extend(b" end");
    let mut wire = Vec::new();
    kiss::encode(0, &[30], |b| wire.push(b)); // a frame for port 0 with command 0 is data: build TXDELAY by hand
    wire[1] = 0x01; // type byte: port 0, command 1 (TXDELAY 300 ms)
    kiss::encode(0, &ax, |b| wire.push(b));
    kiss::encode(1, &ax, |b| wire.push(b)); // port 1: not ours (KISS-11)
    let esc = wire.iter().position(|&b| b == kiss::FESC).unwrap();
    for cable in [false, true] {
        let mut r = Rig::new();
        (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (1234, 4, 1); // KISS-7: never asked
        r.app.set.bt = true;
        r.app.set.kiss_port = if cable { 1 } else { 2 };
        let port = if cable { Port::Cable } else { Port::Bt };
        let (mut dec, mut params) = (kiss::Decoder::<330>::new(), kiss::Params { tx_delay: 50, ..Default::default() });
        let mut frames = Vec::new();
        // BLE writes of 20 bytes, one ending on the FESC so its escaped byte comes in the next write
        let mut cuts: Vec<usize> = (20..wire.len()).step_by(20).collect();
        cuts.push(esc + 1);
        cuts.sort();
        let mut at = 0;
        for end in cuts.into_iter().chain([wire.len()]) {
            let chunk = &wire[at..end.max(at)];
            at = at.max(end);
            for (b, to) in chunk.iter().zip(r.send(port, chunk)) {
                assert_eq!(to, To::Kiss, "cable {cable}: every byte is KISS's");
                if let Some(d) = dec.push(*b).and_then(|f| kiss_frame(&f, &mut params).map(<[u8]>::to_vec)) {
                    frames.push(d);
                }
            }
            r.now += 30; // the module's flush gap
        }
        assert_eq!(frames, [ax.clone()], "cable {cable}: one frame to key, byte for byte");
        assert_eq!(params.tx_delay, 30, "the client's TXDELAY");
        let back = if cable { &r.cable.0 } else { &r.bt.0 };
        assert!(back.is_empty(), "cable {cable}: nothing written back into the client's KISS stream: {back:?}");
    }
}

/// LINK-29: a Bluetooth connection quiet for BT_IDLE_MS is over: its terminal closes, its PIN ends, the cable has
/// the terminal again, and turning Bluetooth off ends it at once; LINK-15.1: Bluetooth's `BAUD` takes only the
/// module's two rates, 9600 (LINK-25) and the unlocked 115200, and never moves the cable.
#[test]
fn bluetooth_goes_quiet() {
    let mut r = Rig::new();
    assert_eq!(crate::ports::BT_BAUD, 9_600, "the module's resting rate (LINK-25)");
    for rate in ferrite_core::link::RATES.into_iter().filter(|&x| x != 115_200) {
        assert_eq!(r.ask(Port::Bt, msg::BAUD, &rate.to_le_bytes()), Status::Refused as u8, "{rate}: not a module rate");
    }
    if ferrite_core::model::BT_ONE_RATE {
        // LINK-36.2: the RM-08's module has no unlock: refused, so a host never writes the BT513's to it
        for rate in ferrite_core::link::BT_RATES {
            assert_eq!(r.ask(Port::Bt, msg::BAUD, &rate.to_le_bytes()), Status::Refused as u8, "{rate}");
        }
        assert_eq!((r.p.take_bt_baud(), r.p.take_baud()), (None, None));
    } else {
        assert_eq!(r.ask(Port::Bt, msg::BAUD, &115_200u32.to_le_bytes()), 0, "the unlocked rate");
        assert_eq!((r.p.take_bt_baud(), r.p.take_baud()), (Some(115_200), None), "Bluetooth's alone");
        assert_eq!(r.ask(Port::Bt, msg::BAUD, &9_600u32.to_le_bytes()), 0, "back to the resting rate");
        assert_eq!(r.p.take_bt_baud(), Some(9_600));
    }
    let h = r.p.bt_hellos();
    assert_eq!(r.ask(Port::Bt, msg::HELLO, &[2, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
    assert_eq!(r.p.bt_hellos(), h.wrapping_add(1), "the proof a new rate holds");
    (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (2468, 4, 1);
    assert_eq!(r.ask(Port::Bt, msg::AUTH, b"2468"), 0);
    assert_eq!(r.ask(Port::Bt, msg::INFO, &[]), 0, "past the PIN");
    r.send(Port::Bt, b"\r");
    assert!(r.p.bt_connected(&r.app, r.now));
    r.now += BT_IDLE_MS;
    r.poll();
    assert_eq!(r.p.owner(), Port::Cable);
    assert!(!r.p.term.on() && !r.p.bt_connected(&r.app, r.now));
    assert_eq!(r.ask(Port::Bt, msg::INFO, &[]), Status::NotAuthorised as u8, "a new connection gives the PIN again");
    (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (0, 0, 0);
    // Bluetooth off ends it at once
    r.send(Port::Bt, b"\r");
    r.app.set.bt = false;
    r.poll();
    assert_eq!(r.p.owner(), Port::Cable);
}

/// LINK-14: Bluetooth is off by default.
#[test]
fn bluetooth_off_by_default() {
    let set = core::hint::black_box(crate::settings::Settings::DEFAULT);
    assert!(!set.bt, "Bluetooth off by default");
}

/// LINK-28 (decision 152): a link session on the cable and one on Bluetooth at the same time, each answered on its
/// own port; a Bluetooth link session neither takes nor is blocked by the cable's terminal, and the cable's link
/// frames leave a Bluetooth terminal open.
#[cfg(feature = "line-cmds")]
#[test]
fn a_session_on_each_port() {
    let mut r = Rig::new();
    let hello = [ferrite_core::link::PROTOCOL];
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &hello), 0);
    assert_eq!(r.ask(Port::Bt, msg::HELLO, &hello), 0);
    assert!(r.p.link_on(Port::Cable, r.now) && r.p.link_on(Port::Bt, r.now), "both running");
    assert_eq!(r.ask(Port::Cable, msg::INFO, &[]), 0);
    assert_eq!(r.ask(Port::Bt, msg::INFO, &[]), 0);
    // the cable's terminal open: Bluetooth's link goes on
    let mut c = Rig::new();
    c.app.set.cable_port = 2; // Terminal: the cable's bytes are the terminal's
    c.send(Port::Cable, b"\r");
    assert!(c.p.term.on() && c.p.owner() == Port::Cable);
    assert_eq!(c.ask(Port::Bt, msg::HELLO, &hello), 0, "Bluetooth's session beside the cable's terminal");
    assert!(c.p.term.on() && c.p.owner() == Port::Cable, "the terminal stays the cable's");
    // a Bluetooth terminal stays open through the cable's link frames
    let mut b = Rig::new();
    b.send(Port::Bt, b"\r");
    assert!(b.p.term.on() && b.p.owner() == Port::Bt);
    assert_eq!(b.ask(Port::Cable, msg::HELLO, &hello), 0);
    assert!(b.p.term.on() && b.p.owner() == Port::Bt, "the cable's session took nothing");
    // a CMD on each, at once: each gets its own output
    let (s, a) = b.ask_full(Port::Cable, msg::CMD, b"get 0 9 2 1");
    assert_eq!(s, 0);
    assert!(std::string::String::from_utf8_lossy(&a).contains("Bluetooth"), "{:?}", a);
}

/// LINK-28: writes go one port at a time. While the cable's write session runs (BEGIN .. END), or a record is half
/// written, Bluetooth's `BEGIN`, `WRITE` and `DELETE` answer `busy`, and the reverse; reads go on.
#[test]
fn writes_one_port_at_a_time() {
    let mut r = Rig::new();
    let hello = [ferrite_core::link::PROTOCOL];
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &hello), 0);
    assert_eq!(r.ask(Port::Bt, msg::HELLO, &hello), 0);
    assert_eq!(r.ask(Port::Cable, msg::BEGIN, &1u16.to_le_bytes()), 0);
    assert_eq!(r.ask(Port::Bt, msg::BEGIN, &1u16.to_le_bytes()), Status::Busy as u8);
    assert_eq!(r.ask(Port::Bt, msg::DELETE, &[ferrite_core::link::what::CHANNEL, 0, 0]), Status::Busy as u8);
    let read = [ferrite_core::link::what::SETTINGS, 0, 0, 0, 0, 100];
    assert_eq!(r.ask(Port::Bt, msg::READ, &read), 0, "reads go on");
    assert_eq!(r.ask(Port::Cable, msg::END, &[]), 0);
    assert_eq!(r.ask(Port::Bt, msg::BEGIN, &1u16.to_le_bytes()), 0, "free again");
    assert_eq!(r.ask(Port::Cable, msg::BEGIN, &1u16.to_le_bytes()), Status::Busy as u8, "and the other way");
    assert_eq!(r.ask(Port::Bt, msg::END, &[]), 0);
    // a record half written counts too
    let mut w = std::vec![ferrite_core::link::what::SETTINGS, 0, 0, 0, 0];
    w.extend_from_slice(&300u16.to_le_bytes());
    w.extend_from_slice(&[0u8; 100]);
    assert_eq!(r.ask(Port::Cable, msg::WRITE, &w), 0, "the first part of three");
    assert_eq!(r.ask(Port::Bt, msg::WRITE, &w), Status::Busy as u8);
}

/// LINK-20.5, LINK-20.6, LINK-28: one keyer at a time. The cable's session keys; Bluetooth's key-up and keepalives are
/// refused and don't hold it; Bluetooth's session starting over leaves the cable's transmission alone; `KEY` off from
/// either port unkeys.
#[test]
fn one_remote_keyer() {
    use ferrite_core::link::{key, Ptt};
    let mut r = Rig::new();
    r.app.radio.tx_built = true;
    r.app.set_region(Some(ferrite_core::txplan::Region::Us), false);
    while r.app.pop_cmd().is_some() {}
    let ptt = |p: Ptt| {
        let mut b = [0u8; 3];
        let n = p.encode(&mut b);
        b[..n].to_vec()
    };
    assert_eq!(r.ask(Port::Cable, msg::KEY, &ptt(Ptt::On(key::ACTIVE))), 0);
    assert!(r.app.remote_keyed());
    let (s, a) = r.ask_full(Port::Bt, msg::KEY, &ptt(Ptt::On(key::ACTIVE)));
    assert_eq!((s, a.as_slice()), (Status::Invalid as u8, crate::remote::OTHER_PORT.as_bytes()));
    let (s, a) = r.ask_full(Port::Bt, msg::KEY, &ptt(Ptt::Alive));
    assert_eq!((s, a.as_slice()), (Status::Invalid as u8, crate::remote::OTHER_PORT.as_bytes()));
    assert_eq!(r.ask(Port::Cable, msg::KEY, &ptt(Ptt::Alive)), 0, "the keyer's own keepalive");
    // Bluetooth's connection ends: the cable's transmission goes on
    r.app.set.bt = false;
    r.poll();
    r.app.set.bt = true;
    assert!(r.app.remote_keyed(), "not Bluetooth's to end");
    // keepalives are the keyer's: Bluetooth's alone don't hold it past 2 s
    for _ in 0..25 {
        r.now += 100;
        let _ = r.ask(Port::Bt, msg::KEY, &ptt(Ptt::Alive));
        r.app.tick(r.now, &LiveAll::default(), &r.st);
    }
    assert!(!r.app.remote_keyed(), "the cable's keepalives stopped: unkeyed");
    // KEY off from either port unkeys
    assert_eq!(r.ask(Port::Cable, msg::KEY, &ptt(Ptt::On(key::ACTIVE))), 0);
    assert_eq!(r.ask(Port::Bt, msg::KEY, &ptt(Ptt::Off)), 0);
    assert!(!r.app.remote_keyed(), "stopping is always allowed");
}

/// PWR-26.2: the link is live (the MCU at the build's speed) for 5 s after a terminal byte on the cable or from a
/// connected Bluetooth device, and for link::ACTIVE_MS after a link frame; never without either.
#[test]
fn live_for_the_clock() {
    let mut r = Rig::new();
    assert!(!r.p.live(&r.app, r.now), "nothing yet");
    r.send(Port::Cable, b"\x1b");
    assert!(r.p.live(&r.app, r.now), "a cable byte");
    r.now += 5_000;
    assert!(!r.p.live(&r.app, r.now), "5 s later");
    r.send(Port::Bt, b"\r");
    assert!(r.p.live(&r.app, r.now), "a Bluetooth byte");
    r.app.set.bt = false;
    assert!(!r.p.live(&r.app, r.now), "Bluetooth off");
    r.app.set.bt = true;
    r.now += 6_000;
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[]), Status::Ok as u8);
    r.now += 6_000;
    assert!(r.p.live(&r.app, r.now), "a link frame 6 s ago: the session still active");
    r.now += crate::link::ACTIVE_MS;
    assert!(!r.p.live(&r.app, r.now), "the session over");
}

/// A PC's side of LINK-51: its windows and counts, its requests coded, the radio's frames decoded.
struct Pc {
    up: ferrite_core::linkz::LzEnc<{ ferrite_core::linkz::UP }>,
    down: ferrite_core::linkz::LzDec<{ ferrite_core::linkz::DOWN }>,
    up_n: u8,
    down_n: u8,
}

impl Pc {
    fn new() -> Self {
        Pc { up: ferrite_core::linkz::LzEnc::new(), down: ferrite_core::linkz::LzDec::new(), up_n: 0, down_n: 0 }
    }

    /// A request's wire bytes (coded when shorter).
    fn request(&mut self, ty: u8, seq: u8, payload: &[u8]) -> Vec<u8> {
        let mut c = [0u8; 300];
        let k = self.up.encode(payload, &mut c[2..]);
        (c[0], c[1]) = (ty, self.up_n);
        self.up_n = self.up_n.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        let n = match k.filter(|&k| k + 2 < payload.len()) {
            Some(k) => wire::build(link::z::Z, seq, &c[..k + 2], &mut w).unwrap(),
            None => wire::build(ty, seq, payload, &mut w).unwrap(),
        };
        let mut f = std::vec![0u8];
        f.extend_from_slice(&w[..n]);
        f
    }

    /// The radio's frames in `bytes`: (type, payload) each, decoded; None for a count that doesn't match.
    fn frames(&mut self, bytes: &mut [u8]) -> Vec<Option<(u8, Vec<u8>, bool)>> {
        let mut out = Vec::new();
        for raw in bytes.split_mut(|&b| b == 0).filter(|f| !f.is_empty()) {
            let f = wire::parse(raw).unwrap();
            if f.ty & 0x7F == link::z::Z {
                let mut b = [0u8; 300];
                let ok = f.payload[1] == self.down_n;
                let k = self.down.decode(&f.payload[2..], &mut b).unwrap();
                self.down_n = self.down_n.wrapping_add(1);
                out.push(ok.then(|| (f.payload[0], b[..k].to_vec(), true)));
            } else {
                self.down.seen(f.payload);
                self.down_n = self.down_n.wrapping_add(1);
                out.push(Some((f.ty, f.payload.to_vec(), false)));
            }
        }
        out
    }
}

/// LINK-51: a `HELLO` asking for compression gets it while the one block is free (the caps byte says so), and from
/// its answer on that session's frames go coded both ways when shorter, each window and count in step (plain frames
/// too); the other port's `HELLO` doesn't get it while it is taken, and gets it once the first session ends; a
/// frame with the wrong count is dropped, and a new `HELLO` starts both ends over. LINK-41.2: a `WRITE_MANY` record
/// of length 0 deletes the channel.
#[test]
/// (The caps byte is the seventh from last: the two layout bytes, LINK-62, and the lists generation, LINK-71, end the
/// answer.)
fn compression_first_come_first_served() {
    use ferrite_core::link::caps;
    let mut r = Rig::new();
    let mut hello = std::vec![wire::PROTOCOL, 1, 0, 0, 0, 0, 0, 0, 0];
    hello.extend_from_slice(b"test");
    let (s, a) = r.ask_full(Port::Cable, msg::HELLO, &hello);
    assert_eq!(s, 0);
    assert!(a.iter().rev().nth(6 + crate::link::radio::TAIL).is_some_and(|c| c & caps::LZ != 0), "granted: {a:?}");
    let (_, b) = r.ask_full(Port::Bt, msg::HELLO, &hello);
    assert!(b.iter().rev().nth(6 + crate::link::radio::TAIL).is_some_and(|c| c & caps::LZ == 0), "taken: Bluetooth runs plain");
    // the cable's session, compressed
    let mut pc = Pc::new();
    let mut got = Vec::new();
    for k in 0..4u8 {
        let req = pc.request(msg::UI, 10 + k, &[0]);
        r.send(Port::Cable, &req);
        let mut out = core::mem::take(&mut r.cable.0);
        got.extend(pc.frames(&mut out));
    }
    assert!(got.iter().all(|g| g.is_some()), "every count in step");
    assert!(got.iter().flatten().any(|g| g.2), "some answers coded");
    let plain: Vec<_> = got.iter().flatten().map(|g| g.1.clone()).collect();
    assert!(plain.windows(2).all(|w| w[0] == w[1]), "the same readback each time, decoded");
    // a coded request: channels written and deleted in one WRITE_MANY each
    let base = r.st.free_num(700, 1).unwrap();
    let mut body = std::vec![what::CHANNEL];
    for k in 0..4u16 {
        let rec = crate::link::tests::chan_rec(base + k, 43_500_000, b"ZIP");
        body.extend_from_slice(&(base + k).to_le_bytes());
        body.push(rec.len() as u8);
        body.extend_from_slice(&rec);
    }
    let req = pc.request(msg::WRITE_MANY, 20, &body);
    assert_eq!(wire::parse(&mut req[1..req.len() - 1].to_vec()).unwrap().ty, link::z::Z, "the write went coded");
    r.send(Port::Cable, &req);
    let mut out = core::mem::take(&mut r.cable.0);
    let a = pc.frames(&mut out);
    assert_eq!(a[0].as_ref().map(|g| (g.0, g.1.clone())), Some((msg::WRITE_MANY | wire::ANSWER, std::vec![0, 4])));
    assert!(r.st.get(base + 3).is_some());
    let mut del = std::vec![what::CHANNEL];
    for k in 0..4u16 {
        del.extend_from_slice(&(base + k).to_le_bytes());
        del.push(0);
    }
    r.send(Port::Cable, &pc.request(msg::WRITE_MANY, 21, &del));
    let mut out = core::mem::take(&mut r.cable.0);
    assert!(pc.frames(&mut out)[0].as_ref().is_some_and(|g| g.1 == [0, 4]));
    assert!((0..4).all(|k| r.st.get(base + k).is_none()), "LINK-41.2: deleted in one request");
    // a frame lost on the way: the next coded one's count doesn't match and it is dropped (no answer); plain frames
    // carry no count, so the next coded frame is where it shows
    pc.up_n = pc.up_n.wrapping_add(1);
    let req = pc.request(msg::WRITE_MANY, 22, &body);
    assert_eq!(wire::parse(&mut req[1..req.len() - 1].to_vec()).unwrap().ty, link::z::Z);
    r.send(Port::Cable, &req);
    assert!(r.cable.0.is_empty(), "dropped");
    // a new HELLO starts both over
    let (s, a) = r.ask_full(Port::Cable, msg::HELLO, &hello);
    assert!(s == 0 && a.iter().rev().nth(6 + crate::link::radio::TAIL).is_some_and(|c| c & caps::LZ != 0));
    let mut pc = Pc::new();
    r.send(Port::Cable, &pc.request(msg::INFO, 23, &[]));
    let mut out = core::mem::take(&mut r.cable.0);
    assert!(pc.frames(&mut out)[0].is_some(), "in step again");
    // the cable's session ends (a HELLO not asking): Bluetooth may have it now
    hello[1] = 0;
    let (_, a) = r.ask_full(Port::Cable, msg::HELLO, &hello);
    assert!(a.iter().rev().nth(6 + crate::link::radio::TAIL).is_some_and(|c| c & caps::LZ == 0));
    r.poll();
    hello[1] = 1;
    let (_, b) = r.ask_full(Port::Bt, msg::HELLO, &hello);
    assert!(b.iter().rev().nth(6 + crate::link::radio::TAIL).is_some_and(|c| c & caps::LZ != 0), "Bluetooth gets it now");
}

/// LINK-13.4, LINK-13.5: receive audio to the PC: the cable only, never on by itself; while the cable's session
/// listens, a block goes out with the slot heard while a squelch is open, else a keep-alive each second; a new
/// `HELLO`, or the session going quiet, stops it.
#[test]
fn receive_audio_cable_only_and_opt_in() {
    use ferrite_core::rxaudio::{self, Block, NO_SLOT, SQ_OPEN};
    let mut r = Rig::new();
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0]), 0);
    assert_eq!(r.p.audio_wanted(r.now), 0, "off until asked");
    assert_eq!(r.ask(Port::Bt, msg::HELLO, &[wire::PROTOCOL, 0]), 0);
    assert_eq!(r.ask(Port::Bt, msg::AUDIO, &[1]), Status::Refused as u8, "Bluetooth can't carry it");
    let (s, rest) = r.ask_full(Port::Cable, msg::AUDIO, &[1]);
    assert_eq!((s, rest), (0, std::vec![0xE0, 0x2E, 192, 0]), "12000 Hz, 192 samples a block (decision 330)");
    assert_eq!(r.p.audio_wanted(r.now), 1);
    let blk: Block = core::array::from_fn(|i| i as u8);
    let frames = |o: &mut Out| -> Vec<Vec<u8>> {
        let mut v = Vec::new();
        for raw in core::mem::take(&mut o.0).split(|&b| b == 0).filter(|f| !f.is_empty()) {
            let mut raw = raw.to_vec();
            let f = wire::parse(&mut raw).unwrap();
            assert_eq!(f.ty, msg::AUDIO_DATA);
            v.push(f.payload.to_vec());
        }
        v
    };
    let mut live = LiveAll::default();
    r.p.audio(&blk, &live, r.now + 2000, &mut r.cable); // nothing heard: a keep-alive (the last went long ago)
    r.p.audio(&blk, &live, r.now + 2100, &mut r.cable); // and not again within the second
    let k = frames(&mut r.cable);
    assert_eq!(k.len(), 1);
    assert_eq!(rxaudio::get(&k[0]).map(|(_, slot, fl, codes)| (slot, fl, codes.len())), Some((NO_SLOT, 0, 0)));
    live.slots[1].squelch_open = true;
    r.p.audio(&blk, &live, r.now + 2132, &mut r.cable);
    let b = frames(&mut r.cable);
    let (seq, slot, fl, codes) = rxaudio::get(&b[0]).unwrap();
    assert_eq!((seq, slot, fl, codes), (1, 1, SQ_OPEN, &blk[..]), "the block, slot B heard");
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0]), 0);
    assert_eq!(r.p.audio_wanted(r.now), 0, "a HELLO ends it");
    assert_eq!(r.ask(Port::Cable, msg::AUDIO, &[1]), 0);
    assert_eq!(r.p.audio_wanted(r.now + link::ACTIVE_MS + 10), 0, "a quiet session ends it");
}

/// LINK-13.9: 12-bit linear PCM (`AUDIO` 2, 12 kHz) is available in all builds for high-dynamic-range USB remote
/// audio and panafall; `AUDIO` 3 (16 kHz bench sweeps) remains bench-only.
#[test]
fn raw_audio_bench_only() {
    use ferrite_core::rawaudio::{BLOCK, MODE_12K, MODE_16K};
    let mut r = Rig::new();
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0]), 0);
    // MODE_12K (12 kHz 12-bit linear PCM) is allowed in bench and Hiram builds
    let (s12, rest12) = r.ask_full(Port::Cable, msg::AUDIO, &[MODE_12K]);
    if cfg!(any(feature = "bench", feature = "flavour-hiram")) {
        let mut want12 = 12_000u16.to_le_bytes().to_vec();
        want12.extend_from_slice(&(BLOCK as u16).to_le_bytes());
        assert_eq!((s12, rest12), (0, want12));
        assert_eq!(r.p.audio_wanted(r.now), MODE_12K);
        r.p.audio(&[0; ferrite_core::rxaudio::BLOCK], &LiveAll::default(), r.now + 2000, &mut r.cable);
        assert!(r.cable.0.is_empty(), "no µ-law keep-alive in a raw mode");
        assert_eq!(r.ask(Port::Cable, msg::AUDIO, &[0]), 0);
    } else {
        assert_eq!(s12, Status::Refused as u8);
        assert_eq!(r.p.audio_wanted(r.now), 0);
    }

    // Check MODE_16K (bench-only)
    let (s16, rest16) = r.ask_full(Port::Cable, msg::AUDIO, &[MODE_16K]);
    if cfg!(feature = "bench") {
        let mut want16 = 16_000u16.to_le_bytes().to_vec();
        want16.extend_from_slice(&(BLOCK as u16).to_le_bytes());
        assert_eq!((s16, rest16), (0, want16));
        assert_eq!(r.p.audio_wanted(r.now), MODE_16K);
    } else {
        assert_eq!(s16, Status::Refused as u8);
        assert_eq!(r.p.audio_wanted(r.now), 0);
    }
    assert_eq!(r.ask(Port::Cable, msg::AUDIO, &[4]), Status::BadArg as u8);
}

impl Rig {
    /// One link request from `port`: the answer's status and the rest, from among whatever else the port sent
    /// meanwhile (events, a terminal's redraw).
    fn ask_any(&mut self, port: Port, ty: u8, payload: &[u8]) -> (u8, Vec<u8>) {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 9, payload, &mut w).unwrap();
        let mut f = std::vec![0u8];
        f.extend_from_slice(&w[..n]);
        self.send(port, &f);
        let out = if port == Port::Bt { &mut self.bt } else { &mut self.cable };
        let all = core::mem::take(&mut out.0);
        for raw in all.split(|&b| b == 0).filter(|f| !f.is_empty()) {
            let mut raw = raw.to_vec();
            if let Ok(f) = wire::parse(&mut raw) {
                if f.ty == ty | wire::ANSWER {
                    return (f.payload[0], f.payload[1..].to_vec());
                }
            }
        }
        panic!("no answer to {ty} on {port:?}: {:?}", &all[all.len().saturating_sub(60)..]);
    }
}

/// LINK-13.4: a block with no room in the cable's ring is dropped and counted; `listening` says the cable's
/// session asked.
#[test]
fn receive_audio_without_room_is_counted() {
    struct Full;
    impl Sink for Full {
        fn room(&self) -> usize {
            0
        }
        fn put(&mut self, _: &[u8]) {
            panic!("no room: nothing put");
        }
    }
    let mut r = Rig::new();
    assert!(!r.p.listening());
    assert_eq!(r.ask(Port::Cable, msg::AUDIO, &[1]), 0);
    assert!(r.p.listening());
    let mut live = LiveAll::default();
    live.slots[0].squelch_open = true;
    let blk = [0u8; ferrite_core::rxaudio::BLOCK];
    assert_eq!(r.p.audio_noroom(), 0);
    r.p.audio(&blk, &live, r.now, &mut Full);
    r.p.audio(&blk, &live, r.now + 32, &mut Full);
    assert_eq!(r.p.audio_noroom(), 2);
}

/// TERM-21, LINK-34: one debug request in flight at a time, from the terminal or either session's `CMD`; its
/// answer goes back to whoever asked.
#[cfg(feature = "line-cmds")]
#[test]
fn debug_requests_one_at_a_time() {
    use ferrite_core::msg::{DebugAns, DebugReq, GGA_MAX};
    let gga = || {
        let mut data = [0u8; GGA_MAX];
        let g = b"$GPGGA,1,4525.2950,N,07541.8600,W,1,09,0.9,71.2,M,-34.0,M,,*00";
        data[..g.len()].copy_from_slice(g);
        DebugAns::Gga { data, n: g.len() as u8, age_s: 4 }
    };
    let mut r = Rig::new();
    r.send(Port::Cable, b"\r\r:gps\r");
    assert_eq!(r.p.debug_req(), Some(DebugReq::Gga), "the terminal's");
    assert_eq!(r.p.debug_req(), None, "one in flight");
    r.cable.0.clear();
    r.p.debug_answer(gga());
    for _ in 0..4 {
        r.poll();
    }
    assert!(std::string::String::from_utf8_lossy(&r.cable.0).contains("GGA, 4 s ago"), "to the terminal");
    r.p.debug_answer(gga()); // nobody asking: dropped
    r.send(Port::Cable, b"\r\x03"); // the terminal closes
    assert_eq!(r.ask_any(Port::Bt, msg::CMD, b"gps").0, 0);
    assert_eq!(r.p.debug_req(), Some(DebugReq::Gga), "Bluetooth's session's");
    r.p.debug_answer(gga());
    let (_, a) = r.ask_any(Port::Bt, msg::MORE, &[]);
    assert!(std::string::String::from_utf8_lossy(&a).contains("GGA, 4 s ago"));
    r.now += 3000;
    r.cable.0.clear(); // the closed terminal's last words
    assert_eq!(r.ask_any(Port::Cable, msg::CMD, b"gps").0, 0);
    assert_eq!(r.p.debug_req(), Some(DebugReq::Gga), "the cable's session's");
}

/// LINK-24, BACKUP-7, LINK-9, LINK-15.1: what the ports hand the caller: a reboot asked on either port (once), the
/// cable's HELLOs, a write session's progress from either.
#[test]
fn reboot_hellos_and_progress() {
    let mut r = Rig::new();
    assert!(!r.p.take_reboot());
    assert_eq!(r.ask(Port::Bt, msg::REBOOT, &[]), 0);
    assert!(r.p.take_reboot());
    assert!(!r.p.take_reboot(), "once");
    assert_eq!(r.p.take_restore(), None);
    let h = r.p.hellos();
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0]), 0);
    assert_eq!(r.p.hellos(), h + 1);
    assert_eq!(r.p.progress(), None);
    assert_eq!(r.ask(Port::Bt, msg::BEGIN, &4u16.to_le_bytes()), 0);
    assert_eq!(r.p.progress(), Some(0));
}

/// LINK-11: the cable's `BAUD` stays within the rate its UART reaches.
#[test]
fn cable_baud_within_the_uart() {
    let mut r = Rig::new();
    r.p.set_cable_max_baud(230_400);
    r.p.set_bt_fast(true);
    assert_eq!(r.ask(Port::Cable, msg::BAUD, &460_800u32.to_le_bytes()), Status::Refused as u8);
    assert_eq!(r.ask(Port::Cable, msg::BAUD, &230_400u32.to_le_bytes()), 0);
    assert_eq!(r.p.take_baud(), Some(230_400));
}

/// TERM-4, TERM-13: a whole frame waiting for its answer holds its port (and only its port) until a poll answers.
#[test]
fn a_waiting_frame_holds_its_port() {
    let mut r = Rig::new();
    assert!(r.p.ready() && !r.p.busy());
    let mut w = [0u8; MAX_WIRE];
    let n = wire::build(msg::INFO, 1, &[], &mut w).unwrap();
    for &b in [&[0u8][..], &w[..n]].concat().iter() {
        let t = r.p.route(&r.app, Port::Bt, b, r.now);
        r.p.feed(&mut r.app, &r.st, &Default::default(), &Default::default(), t, b, r.now);
    }
    assert!(!r.p.ready_for(Port::Bt));
    assert!(r.p.ready_for(Port::Cable));
    assert!(!r.p.ready() && r.p.busy());
    r.poll();
    assert!(r.p.ready_for(Port::Bt) && r.p.ready());
}

/// TERM-2, KISS-6: KISS on the cable (0 5 8 on Cable; 0 9 2 3 has no KISS since decision 386): every cable byte is
/// KISS's, none the terminal's.
#[test]
fn cable_port_kiss_drops_to_kiss() {
    let mut r = Rig::new();
    r.app.set.kiss_port = 1;
    assert_eq!(r.send(Port::Cable, b"\r:"), [To::Kiss; 2]);
    assert!(!r.p.term.on());
}

/// LINK-47: one Live View at a time: the newest subscription's port has it and the other's ends.
#[test]
fn live_view_moves_to_the_newest_subscriber() {
    use ferrite_core::link::event as ev;
    let mut r = Rig::new();
    assert_eq!(r.ask_any(Port::Cable, msg::SUBSCRIBE, &[ev::SUB_UI, 5]).0, 0);
    for _ in 0..5 {
        r.poll();
    }
    assert!(r.p.links[0].ui_wanted());
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[ev::SUB_UI, 5]).0, 0);
    for _ in 0..5 {
        r.poll();
    }
    assert!(r.p.links[1].ui_wanted());
    assert!(!r.p.links[0].ui_wanted(), "the cable's ended");
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[0]).0, 0);
    for _ in 0..3 {
        r.poll();
    }
    assert!(!r.p.links[1].ui_wanted());
}

/// LINK-28, LINK-29, TERM-2, KISS-6 (ferrite#73: nothing on a port may leave it stuck): any bytes on both ports
/// (line noise, link frames whole, cut or damaged, terminal keys) with the clock jumping (late turns, hours, the
/// millisecond count's wrap). Afterwards, once Bluetooth has been quiet for BT_IDLE_MS: a HELLO is answered on
/// each port (its session starts over: no half frame, terminal, compression block or debug request in flight
/// keeps it out).
#[test]
fn fuzz_ports_recover() {
    use ferrite_fuzzkit::{Fuzz, Rng};
    let hello = |seq: u8| {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(msg::HELLO, seq, &[ferrite_core::link::PROTOCOL], &mut w).unwrap();
        let mut f = std::vec![0u8];
        f.extend_from_slice(&w[..n]);
        f.push(0);
        f
    };
    // A byte as the firmware's UI task hands it over: only while the port takes one (a whole frame or line waits for
    // its turn, TERM-4); the turns it waits are bounded, or the port is stuck.
    fn put(r: &mut Rig, port: Port, b: u8) {
        let mut turns = 0;
        while !r.p.ready_for(port) {
            r.poll();
            turns += 1;
            assert!(turns < 50, "{port:?} takes no byte after 50 turns: stuck");
        }
        let t = r.p.route(&r.app, port, b, r.now);
        r.p.feed(&mut r.app, &r.st, &Device::default(), &LiveAll::default(), t, b, r.now);
        while let Some(w) = r.app.pop_write() {
            r.st.apply(w);
        }
    }
    let answered = |out: &mut Vec<u8>, seq: u8| out.split_mut(|&b| b == 0).any(|f| wire::parse(f).is_ok_and(|a| a.seq == seq && a.payload.first() == Some(&0)));
    Fuzz::new("ports_recover", 0x9047, 1_500).slow_ms(5_000).run(
        |r: &mut Rng| {
            let mut v = Vec::new();
            for _ in 0..r.range(1, 30) {
                v.push(r.byte()); // what: the port, a clock step or a poll
                let chunk: Vec<u8> = match r.below(5) {
                    0 => {
                        let n = r.len(64);
                        r.bytes(n)
                    }
                    1 => {
                        let mut f = hello(r.byte());
                        if r.one_in(2) {
                            let cut = r.range(1, f.len());
                            f.truncate(cut);
                        }
                        f
                    }
                    2 => {
                        let mut w = [0u8; MAX_WIRE];
                        let n = r.len(40);
                        let p = r.bytes(n);
                        let n = wire::build(r.byte(), r.byte(), &p, &mut w).unwrap_or(0);
                        let mut f = std::vec![0u8];
                        f.extend_from_slice(&w[..n]);
                        if r.one_in(3) && n > 2 {
                            let i = r.range(1, n);
                            f[i] ^= r.byte() | 1;
                        }
                        f
                    }
                    3 => r.pick(&[&b"\r"[..], b"\x1b", b":", b"\x1b[A", b"+++", b"\xc0\x00\x01\xc0"]).to_vec(),
                    _ => r.bytes(4),
                };
                v.push(chunk.len() as u8);
                v.extend(chunk);
            }
            v
        },
        |d| {
            let mut r = Rig::new();
            r.now = d.first().map_or(1000, |&b| (b as u32).wrapping_mul(16_843_009)); // anywhere in the count
            let mut rest = d;
            while let [what, n, tail @ ..] = rest {
                let n = (*n as usize).min(tail.len());
                let (chunk, more) = tail.split_at(n);
                rest = more;
                match what & 3 {
                    0 | 1 => {
                        let port = if what & 1 == 0 { Port::Cable } else { Port::Bt };
                        for &b in chunk {
                            put(&mut r, port, b);
                        }
                    }
                    2 => {
                        let v = u32::from_le_bytes([chunk.first().copied().unwrap_or(0), chunk.get(1).copied().unwrap_or(0), 0, 0]);
                        r.now = r.now.wrapping_add(match what >> 6 {
                            0 => v % 1000,
                            1 => v * 1000,
                            2 => v.wrapping_mul(65_537),
                            _ => BT_IDLE_MS,
                        });
                    }
                    _ => {
                        if let Some(_q) = r.p.debug_req() {
                            // the firmware's answer may never come (the asker gives up): sometimes none
                        }
                        r.poll();
                    }
                }
                while r.app.pop_cmd().is_some() {}
            }
            // quiet: Bluetooth's connection ends, every session's frame, terminal or block times out
            r.now = r.now.wrapping_add(BT_IDLE_MS + 1000);
            r.poll();
            r.app.set.cable_port = 0;
            r.app.set.bt = true;
            for (port, seq) in [(Port::Cable, 0xA5u8), (Port::Bt, 0x5A)] {
                r.cable.0.clear();
                r.bt.0.clear();
                for &b in &hello(seq) {
                    put(&mut r, port, b);
                }
                for _ in 0..3 {
                    r.poll();
                }
                let out = if port == Port::Cable { &mut r.cable.0 } else { &mut r.bt.0 };
                let dbg = ferrite_fuzzkit::hex(out);
                assert!(answered(out, seq), "{port:?}: HELLO not answered after the noise: {dbg} term {} owner {:?}", r.p.term.on(), r.p.owner());
            }
        },
    );
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn polar_test_profiles_are_validated_before_reservation_and_status_reports_loss() {
    let mut r = Rig::new();
    assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
    let mut pkt = std::vec![9, 5, 0x80];
    pkt.extend_from_slice(&28_400_000u32.to_le_bytes());
    pkt.extend_from_slice(&[0, 0xa0, 0x0f]); // auto center, 4000 half-ms units
    for bad in [&[][..], &[6], &[0x40], &[3, 0]] {
        let mut invalid = pkt.clone();
        invalid.extend_from_slice(bad);
        assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &invalid), Status::BadArg as u8);
        assert_eq!(link::aux_dig_owner_load(), 0);
    }
    pkt.push(0x34); // LSB, CESSB+, 700 + 1900
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &pkt), 0);
    let req = r.p.take_aux_dig_tx().unwrap();
    assert_eq!((req.mode, req.param, req.text[0]), (5, 4000, 0x34));
    let (_, prev) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[23]);
    let serial = prev[0].wrapping_add(1);
    link::polar_test_start(0x34);
    assert_eq!(r.ask_full(Port::Cable, msg::PHASED_IQ, &[23]).1, [serial, 0x74, 0, 0]);
    link::polar_test_end(true, 3);
    assert_eq!(r.ask_full(Port::Cable, msg::PHASED_IQ, &[23]).1, [serial, 0xb4, 3, 0]);
    link::polar_test_start(1);
    link::polar_test_end(false, 70000);
    assert_eq!(r.ask_full(Port::Cable, msg::PHASED_IQ, &[23]).1, [serial.wrapping_add(1), 1, 255, 255]);
    link::aux_dig_release_owner(link::aux_dig_owner_load());
}

/// Helper: parse the 76-byte `PHASED_IQ [22, 0]` frozen diagnostic snapshot into 19 little-endian u32 words.
#[cfg(feature = "flavour-hiram")]
fn parse_vdiag(b: &[u8]) -> [u32; 19] {
    assert_eq!(b.len(), link::VOICE_DIAG_BYTES);
    let mut w = [0u32; 19];
    for i in 0..19 {
        w[i] = u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]);
    }
    w
}

#[cfg(feature = "flavour-hiram")]
fn ref_fnv1a(data: &[u8]) -> u32 {
    let mut h = 0x811C_9DC5u32;
    for &b in data {
        h = (h ^ b as u32).wrapping_mul(0x0100_0193);
    }
    h
}

/// B0_t instrumentation contract + protocol stress tests:
/// - Exact fixed-clip accounting (`N = offered = accepted = consumed`, FNV-1a match, separate tail empty pops)
/// - Ring-full rejection, truncation detection, and post-freeze `clear` moving `remaining -> discarded` without
///   erasing the frozen snapshot
/// - Two consecutive max-size (239 B) browser-framed packets (`0x00` leading + trailing delimiter) split across
///   63 B `TERM_IN` handoffs with withheld output (TX-43), queued abort `[9, 0]`, malformed CRC, and simultaneous BT
#[cfg(feature = "flavour-hiram")]
#[test]
fn voice_tx_diagnostics_and_transport_stress() {
    let mut r = Rig::new();
    // Plain HELLO (no LZSS, matching browser host)
    let hello_plain = [wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0];
    let (st, _) = r.ask_full(Port::Cable, msg::HELLO, &hello_plain);
    assert_eq!(st, 0);

    // --- 1. Complete fixed clip (478 B = 2 × 239 B max browser frames) with leading+trailing 0x00 delimiters ---
    let src: Vec<u8> = (0..478usize).map(|i| ((i * 29 + 7) & 0xFF) as u8).collect();
    let mut arm = std::vec![22u8, 1];
    arm.extend_from_slice(&0x1234_5678u32.to_le_bytes()); // run_id
    arm.extend_from_slice(&(src.len() as u32).to_le_bytes()); // expected_n
    arm.push(0); // fixed clip
    let (st, ans) = r.ask_full(Port::Cable, msg::PHASED_IQ, &arm);
    assert_eq!(st, 0);
    assert_eq!(ans, 0x1234_5678u32.to_le_bytes());

    // Build two consecutive max-size browser-framed packets (leading 0x00 + COBS + trailing 0x00)
    let mut wire_stream = Vec::new();
    for (k, chunk) in src.chunks(239).enumerate() {
        let mut pl = std::vec![13u8];
        pl.extend_from_slice(chunk);
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(msg::PHASED_IQ, (10 + k) as u8, &pl, &mut w).unwrap();
        wire_stream.push(0); // browser leading sync delimiter
        wire_stream.extend_from_slice(&w[..n]);
    }
    // Feed in 63 B TERM_IN slices, verifying `ready_for` pauses at delimiter and advances cleanly after `poll`!
    let dev = Device::default();
    let live = LiveAll::default();
    let mut off = 0usize;
    let mut held_out = VecSinkZero;
    let mut bt_sink = Out::default();
    while off < wire_stream.len() {
        let end = (off + 63).min(wire_stream.len());
        for &b in &wire_stream[off..end] {
            while !r.p.ready_for(Port::Cable) {
                r.p.poll(&mut r.app, &r.st, &dev, &live, r.now, &mut held_out, &mut bt_sink);
                assert!(r.p.ready_for(Port::Cable), "must advance cleanly after polling PHASED_IQ even under TX-43 0-room sink");
            }
            let to = r.p.route(&r.app, Port::Cable, b, r.now);
            r.p.feed(&mut r.app, &r.st, &dev, &live, to, b, r.now);
        }
        r.p.poll(&mut r.app, &r.st, &dev, &live, r.now, &mut held_out, &mut bt_sink);
        off = end;
        r.now += 5;
    }
    // Simultaneous BT HELLO during voice preload must not corrupt cable state
    let (bt_st, _) = r.ask_full(Port::Bt, msg::HELLO, &hello_plain);
    assert_eq!(bt_st, 0);

    // Start consumer, consume all 478 bytes + 3 intentional tail empty pops, then freeze!
    link::voice_tx_consumer_start();
    let mut out_bytes = Vec::new();
    for _ in 0..src.len() {
        out_bytes.push(link::voice_tx_pop().expect("in-clip sample present"));
    }
    assert_eq!(out_bytes, src);
    for _ in 0..3 {
        assert!(link::voice_tx_pop().is_none());
    }
    link::voice_tx_consumer_freeze(0, 1);

    let (st, diag_raw) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[22, 0]);
    assert_eq!(st, 0);
    let w = parse_vdiag(&diag_raw);
    assert_eq!(w[0] & 0xFF, link::VOICE_DIAG_VER as u32);
    assert_eq!((w[0] >> 8) & 1, 1, "frozen");
    assert_eq!((w[0] >> 8) & 2, 0, "not truncated");
    assert_eq!((w[0] >> 16) & 0xFF, 0, "clean completion abort_reason=0");
    assert_eq!(w[1], 0x1234_5678);
    assert_eq!(w[2], 478); // expected_n
    assert_eq!(w[3], 478); // offered
    assert_eq!(w[4], 478); // accepted
    assert_eq!(w[5], 0);   // rejected
    assert_eq!(w[6], 478); // consumed
    assert_eq!(w[7], 0);   // remaining
    assert_eq!(w[8], 0);   // discarded
    assert_eq!(w[9], 0);   // empty_in_clip
    assert_eq!(w[10], 3);  // empty_tail separated from in-clip!
    assert_eq!(w[11], 0);  // missed_ticks
    assert_eq!(w[12], ref_fnv1a(&src));

    // --- 2. Overflow rejection + early abort truncation + post-freeze clear accounting + abort behind voice ---
    let mut arm2 = std::vec![22u8, 1];
    arm2.extend_from_slice(&0xAABB_CCDDu32.to_le_bytes());
    arm2.extend_from_slice(&600u32.to_le_bytes());
    arm2.push(0);
    assert_eq!(r.ask_full(Port::Cable, msg::PHASED_IQ, &arm2).0, 0);
    // Offer 600 B into 511 B ring before consuming -> 511 accepted, 89 rejected!
    let big = std::vec![0x55u8; 600];
    let _ = link::voice_tx_push_meta(&big[..239], Some(100));
    let _ = link::voice_tx_push_meta(&big[239..478], Some(115));
    let _ = link::voice_tx_push_meta(&big[478..600], Some(130));
    link::voice_tx_consumer_start();
    // Consume only 100 bytes, then abort with 2 missed ticks -> 411 remaining, truncated=1!
    for _ in 0..100 {
        assert_eq!(link::voice_tx_pop(), Some(0x55));
    }
    // Queue abort `[9, 0]` behind a voice push under TX-43 zero-room sink
    let mut wbuf = [0u8; MAX_WIRE];
    let n_ab = wire::build(msg::PHASED_IQ, 4, &[9, 0], &mut wbuf).unwrap();
    for &b in &wbuf[..n_ab] {
        let to = r.p.route(&r.app, Port::Cable, b, r.now);
        r.p.feed(&mut r.app, &r.st, &dev, &live, to, b, r.now);
    }
    r.p.poll(&mut r.app, &r.st, &dev, &live, r.now, &mut held_out, &mut bt_sink);
    assert!(r.p.take_aux_dig_tx().is_some_and(|req| req.mode == 0), "abort [9, 0] delivered even under TX-43 0-room sink");

    // Shared production finalizer: freezes and clears residual bytes in one atomic seqlock publish!
    link::voice_tx_finish_and_clear(2, 1);
    // Repeated cleanup `PHASED_IQ [13]` is safe & idempotent after stop
    assert_eq!(r.ask_full(Port::Cable, msg::PHASED_IQ, &[13]).0, 0);
    let (st2, diag2) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[22, 0]);
    assert_eq!(st2, 0);
    let w2 = parse_vdiag(&diag2);
    assert_eq!(w2[1], 0xAABB_CCDD);
    assert_eq!((w2[0] >> 8) & 2, 2, "truncated flag set when consumed < expected");
    assert_eq!((w2[0] >> 16) & 0xFF, 1, "host_abort reason=1");
    assert_eq!(w2[3], 600); // offered
    assert_eq!(w2[4], 511); // accepted
    assert_eq!(w2[5], 89);  // rejected
    assert_eq!(w2[3], w2[4] + w2[5], "offered == accepted + rejected");
    assert_eq!(w2[6], 100); // consumed
    assert_eq!(w2[7], 0);   // remaining after clear
    assert_eq!(w2[8], 411); // discarded by clear
    assert_eq!(w2[4], w2[6] + w2[7] + w2[8], "accepted == consumed + remaining + discarded");
    assert_eq!(w2[11], 2);  // missed_ticks preserved!
    assert!(link::voice_tx_pop().is_none(), "no stale samples after clear");
}

/// Regression tests covering all 7 B0_t audit findings (receive fault stop reachability under TX-43 zero room
/// and busy store, single-layer CRC counting, blocked status ahead of stop, production & pre-freeze shutdown
/// accounting, timeout preservation, active `[13]` Busy guard, overlap-guarded arm & explicit cancel, unarmed
/// run isolation, link-level sequence tracking across wraps, active low watermark, and initial service gap).
#[cfg(feature = "flavour-hiram")]
#[test]
fn voice_tx_audit_regressions() {
    fn snap() -> [u32; 19] {
        let mut buf = [0u8; link::VOICE_DIAG_BYTES];
        link::voice_tx_diag_read(&mut buf);
        parse_vdiag(&buf)
    }
    fn cable_req(r: &mut Rig, seq: u8, ty: u8, p: &[u8]) -> u8 {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, seq, p, &mut w).unwrap();
        r.send(Port::Cable, &w[..n]);
        let mut reply = core::mem::take(&mut r.cable.0);
        let l = reply.len();
        wire::parse(&mut reply[..l - 1]).unwrap().payload[0]
    }
    fn drive_until_stop(r: &mut Rig, q: &[u8], live: &LiveAll, room: bool) -> usize {
        let dev = Device::default();
        let mut held = VecSinkZero;
        let mut reply = Out::default();
        let mut bt = Out::default();
        let mut i = 0usize;
        for poll_idx in 1..=8 {
            while i < q.len() && r.p.ready_for(Port::Cable) {
                let b = q[i];
                i += 1;
                let to = r.p.route(&r.app, Port::Cable, b, r.now);
                r.p.feed(&mut r.app, &r.st, &dev, live, to, b, r.now);
            }
            if room {
                r.p.poll(&mut r.app, &r.st, &dev, live, r.now, &mut reply, &mut bt);
            } else {
                r.p.poll(&mut r.app, &r.st, &dev, live, r.now, &mut held, &mut bt);
            }
            r.now += 5;
            if r.p.take_aux_dig_tx().is_some_and(|req| req.mode == 0) {
                return poll_idx;
            }
        }
        panic!("stop [9,0] not delivered within 8 polls (fed {i}/{})", q.len());
    }

    // 1. Damaged compressed frame + TX-43 zero room + busy store -> stop delivered within <= 2 polls, 1 CRC count
    {
        let mut r = Rig::new();
        let (st, a) = r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(st, 0);
        assert!(a[a.len() - 7] & wire::caps::LZ != 0);
        let mut live = LiveAll::default();
        live.tx.keyed = true;
        // Make store/write path busy (`write_pending() == true`) so `waits == true`: damaged frame must still retire!
        r.app.delete_channel(999, &r.st);
        assert!(r.app.write_pending());

        assert!(link::voice_tx_arm(101, 239, 0));
        let mut data = [0x55u8; 240];
        data[0] = 13;
        let mut q = Pc::new().request(msg::PHASED_IQ, 3, &data);
        let n = q.len();
        q[n - 2] ^= if q[n - 2] == 1 { 2 } else { 1 };
        assert!(wire::parse(&mut q[1..n - 1].to_vec()).is_err());
        let mut w = [0u8; MAX_WIRE];
        let k = wire::build(msg::PHASED_IQ, 4, &[9, 0], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..k]);

        let polls = drive_until_stop(&mut r, &q, &live, false);
        assert!(polls <= 3, "stop must deliver in bounded polls, got {polls}");
        assert!(link::voice_tx_pop().is_none(), "damaged payload never reached consumer");
        link::voice_tx_finish_and_clear(0, 1);
        let s = snap();
        assert_eq!(s[18] & 0xFFFF, 1, "one damaged wire frame counted once (not double-counted by Zip + Session)");
        assert_ne!((s[0] >> 8) & (1 << 3), 0, "lz_faulted flag set");

        // Fresh valid HELLO clears fault and restores compressed traffic!
        while r.app.pop_write().is_some() {}
        let (st2, _) = r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(st2, 0);
        let mut pc2 = Pc::new();
        let ok_q = pc2.request(msg::PHASED_IQ, 1, &[13, 0x33, 0x44]);
        r.send(Port::Cable, &ok_q);
        assert_eq!(link::voice_tx_pop(), Some(0x33));
        assert_eq!(link::voice_tx_pop(), Some(0x44));
    }

    // 2. Plain malformed COBS, overflow, and blocked status (UI [2]) ahead of stop under TX-43 zero room
    {
        let mut r = Rig::new();
        assert_eq!(r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]).0, 0);
        let mut live = LiveAll::default();
        live.tx.keyed = true;
        assert!(link::voice_tx_arm(102, 10, 0));

        // Malformed COBS (code=0xFF over 3 bytes) + overflow (> MAX_WIRE non-zero bytes) + valid UI[2] + stop [9,0]
        let mut q = std::vec![0, 0xFF, 0x11, 0x22, 0];
        q.extend(core::iter::repeat_n(0x41u8, MAX_WIRE + 8));
        q.push(0);
        let mut w = [0u8; MAX_WIRE];
        let ku = wire::build(msg::UI, 20, &[2], &mut w).unwrap();
        q.extend_from_slice(&w[..ku]);
        let ks = wire::build(msg::PHASED_IQ, 21, &[9, 0], &mut w).unwrap();
        q.extend_from_slice(&w[..ks]);

        let polls = drive_until_stop(&mut r, &q, &live, false);
        assert!(polls <= 4, "stop behind malformed COBS + overflow + UI[2] delivered in {polls} polls");
        link::voice_tx_finish_and_clear(0, 1);
        let s = snap();
        assert_eq!(s[18] & 0xFFFF, 2, "plain malformed COBS + plain overflow counted explicitly");
    }

    // 3. Shutdown accounting: both clear->freeze AND finish_and_clear preserve 411 discarded, 2 missed, reason=1;
    //    active [13] returns Busy; abort before first tick; timeout preserved even when consumed == expected_n!
    {
        let mut r = Rig::new();
        assert_eq!(r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]).0, 0);
        assert!(link::voice_tx_arm(103, 600, 0));
        for (i, b) in [85u8; 600].chunks(239).enumerate() {
            let mut pl = std::vec![13u8];
            pl.extend_from_slice(b);
            assert_eq!(cable_req(&mut r, 10 + i as u8, msg::PHASED_IQ, &pl), 0);
        }
        link::voice_tx_consumer_start_at(Some(1000));
        // While actively consuming, wire [13] clear MUST return Busy and leave samples intact!
        assert_eq!(cable_req(&mut r, 13, msg::PHASED_IQ, &[13]), wire::Status::Busy as u8);
        for _ in 0..100 {
            assert_eq!(link::voice_tx_pop(), Some(85));
        }
        // Final UART counter update right before freeze (e.g., error arriving after last UI refresh)
        link::voice_tx_update_hw_diag(1, 0, 0, 0, 0, 3);
        // Test pre-freeze clear order (matching old probe order):
        link::voice_tx_clear();
        link::voice_tx_consumer_freeze(2, 1);
        let s = snap();
        assert_eq!(&s[3..9], &[600, 511, 89, 100, 0, 411]);
        assert_eq!(s[11], 2);
        assert_eq!(s[15] & 0xFFFF, 1, "final UART FE captured at freeze");
        assert_eq!(s[17] >> 16, 3, "final CABLE_STALLS captured at freeze");

        // Abort before first tick (0 consumed, 200 accepted -> 200 discarded, truncated=1)
        assert!(link::voice_tx_arm(104, 200, 0));
        link::voice_tx_push(&[0x42; 200]);
        link::voice_tx_consumer_start_at(Some(2000));
        link::voice_tx_finish_and_clear(0, 1);
        let s4 = snap();
        assert_eq!(&s4[3..9], &[200, 200, 0, 0, 0, 200]);
        assert_eq!((s4[0] >> 8) & 2, 2, "truncated");

        // Timeout (reason=2) MUST be preserved even when consumed == expected_n!
        assert!(link::voice_tx_arm(105, 1, 0));
        link::voice_tx_push(&[7]);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(7));
        link::voice_tx_finish_and_clear(0, 2);
        assert_eq!((snap()[0] >> 16) & 0xFF, 2, "timeout reason=2 preserved");
    }

    // 4. Overlap-guarded arm + explicit [22, 2] cancel + unarmed run isolation
    {
        let mut r = Rig::new();
        assert_eq!(r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]).0, 0);
        assert!(link::voice_tx_arm(106, 2, 0));
        link::voice_tx_push(&[7, 8]);
        // Re-arm while already armed (state 1) -> Busy, preserves preloaded bytes!
        assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 1, 99, 0, 0, 0, 2, 0, 0, 0, 0]), wire::Status::Busy as u8);
        // Explicit cancel [22, 2] works in state 1 and freezes abort_reason=4
        assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 2]), wire::Status::Ok as u8);
        assert_eq!((snap()[0] >> 16) & 0xFF, 4, "arm_cancelled reason=4");
        assert!(link::voice_tx_pop().is_none());

        // Re-arm during consumption (state 2) -> Busy, preserves byte 7 & run_id 107!
        assert!(link::voice_tx_arm(107, 2, 0));
        link::voice_tx_push(&[7, 8]);
        link::voice_tx_consumer_start();
        assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 1, 99, 0, 0, 0, 2, 0, 0, 0, 0]), wire::Status::Busy as u8);
        assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 2]), wire::Status::Busy as u8);
        assert_eq!(link::voice_tx_pop(), Some(7));
        assert_eq!(link::voice_tx_pop(), Some(8));
        link::voice_tx_finish_and_clear(0, 1);
        let before = snap();
        assert_eq!(before[1], 107);
        assert_eq!(before[6], 2);

        // Unarmed run after completed run 107 MUST NOT reuse run_id 107 or alter its snapshot!
        link::voice_tx_clear();
        link::voice_tx_push(&[99]);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(99));
        link::voice_tx_finish_and_clear(0, 1);
        assert_eq!(snap(), before, "unarmed run left prior frozen record untouched");
    }

    // 5. Link-level sequence tracking (control interleaving, 255->0 & 255->1 wrap, true missing/dup gap),
    //    active low watermark excluding final drain, and initial service gap!
    {
        let mut r = Rig::new();
        assert_eq!(r.ask_full(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]).0, 0);
        assert!(link::voice_tx_arm(108, 4, 0));
        assert_eq!(cable_req(&mut r, 254, msg::PHASED_IQ, &[13, 1, 2]), 0);
        let mut key = std::vec![9, 6, 0];
        key.extend_from_slice(&28_400_000u32.to_le_bytes());
        key.extend_from_slice(&[0, 232, 3, 0, 10, 6, 0, 68]);
        assert_eq!(cable_req(&mut r, 255, msg::PHASED_IQ, &key), 0);
        let start_t = r.now;
        link::voice_tx_consumer_start_at(Some(start_t));
        assert_eq!(link::voice_tx_pop(), Some(1)); // rem=1 while accepted=2 < expected=4 -> min_wm=1
        // Interleaved UI[2] with wrap 255 -> 0, then push with seq 1 after an initial service interval
        assert_eq!(cable_req(&mut r, 0, msg::UI, &[2]), 0);
        assert_eq!(cable_req(&mut r, 1, msg::PHASED_IQ, &[13, 3, 4]), 0);
        let push_elapsed = r.now.wrapping_sub(start_t);
        // Drain final 3 bytes to 0 after accepted == expected (4) -> min_wm MUST stay 1, NOT drop to 0!
        assert_eq!(link::voice_tx_pop(), Some(2));
        assert_eq!(link::voice_tx_pop(), Some(3));
        assert_eq!(link::voice_tx_pop(), Some(4));
        link::voice_tx_finish_and_clear(0, 1);
        let s = snap();
        assert_eq!(s[14] >> 16, 0, "clean control + wrap 255->0 has 0 seq gaps");
        assert!(s[14] & 0xFFFF > 0 && (s[14] & 0xFFFF) <= push_elapsed, "initial service gap recorded ({}, elapsed {push_elapsed})", s[14] & 0xFFFF);
        assert_eq!(s[13] & 0xFFFF, 1, "active low watermark excludes final drain to 0");

        // Browser wrap 255 -> 1 (0 gaps), then true missing seq (1 -> 3 = 1 gap) and duplicate (3 -> 3 = 1 gap)
        assert!(link::voice_tx_arm(109, 3, 0));
        assert_eq!(cable_req(&mut r, 255, msg::PHASED_IQ, &[13, 10]), 0);
        assert_eq!(cable_req(&mut r, 1, msg::PHASED_IQ, &[13, 20]), 0); // 255->1 valid
        assert_eq!(cable_req(&mut r, 3, msg::PHASED_IQ, &[13, 30]), 0); // missing 2 -> gap 1
        assert_eq!(cable_req(&mut r, 3, msg::UI, &[2]), 0);              // duplicate 3 -> gap 2
        link::voice_tx_consumer_start();
        for _ in 0..3 {
            assert!(link::voice_tx_pop().is_some());
        }
        link::voice_tx_finish_and_clear(0, 1);
        assert_eq!(snap()[14] >> 16, 2, "detected 1 missing + 1 duplicate packet");
    }

    // 6. v2 audit regressions:
    //    - Narrow reply-space exception: AUDIO [1] under keyed + zero reply room MUST NOT enable audio silently
    //    - Combined busy store + zero reply room + UI [2] ahead of stop -> stop delivered in <= 2 polls
    //    - HELLO before Radio halt retains ownership, preserves real missed ticks, blocks premature rearm
    //    - Pending-start state [9,6] blocks rearm/cancel/clear/overlap until Radio finalizes
    //    - Producer commit CAS vs Radio shutdown (preemption before & after commit, incl. partial rejection)
    {
        // 6a. AUDIO [1] under keyed + zero room must not mutate audio_wanted silently; stop delivered on poll 2
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        assert_eq!(r.p.audio_wanted(r.now), 0);
        let mut live = LiveAll::default();
        live.tx.keyed = true;
        let mut q = Vec::new();
        let mut w = [0u8; MAX_WIRE];
        let ka = wire::build(msg::AUDIO, 2, &[1], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..ka]);
        let ks = wire::build(msg::PHASED_IQ, 3, &[9, 0], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..ks]);
        let polls = drive_until_stop(&mut r, &q, &live, false);
        assert_eq!(polls, 2, "AUDIO [1] rejected on poll 1, stop delivered on poll 2");
        assert_eq!(r.p.audio_wanted(r.now), 0, "unacknowledged AUDIO [1] must not change audio_wanted");

        // 6b. Combined busy store (write_pending) + zero room + UI [2] ahead of stop -> stop in 2 polls
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        r.app.delete_channel(999, &r.st);
        assert!(r.app.write_pending());
        let mut q = Vec::new();
        let ku = wire::build(msg::UI, 2, &[2], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..ku]);
        let ks = wire::build(msg::PHASED_IQ, 3, &[9, 0], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..ks]);
        let polls = drive_until_stop(&mut r, &q, &live, false);
        assert_eq!(polls, 2, "busy store + zero room + UI [2] delivers stop on poll 2");
        assert!(r.app.write_pending(), "pending store write preserved untouched");

        // 6c. HELLO before Radio halt retains run ownership, preserves missed ticks, blocks premature rearm
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        assert!(link::voice_tx_arm(880, 3, 0));
        link::voice_tx_push(&[1, 2, 3]);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(1));
        let mut q = Vec::new();
        let kh = wire::build(msg::HELLO, 5, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0], &mut w).unwrap();
        q.push(0);
        q.extend_from_slice(&w[..kh]);
        let polls = drive_until_stop(&mut r, &q, &live, false);
        assert_eq!(polls, 1);
        assert!(link::voice_tx_consuming(), "Radio still owns run until halt");
        assert_eq!((snap()[0] >> 8) & 1, 0, "record not prematurely frozen before Radio halt");
        assert!(!link::voice_tx_arm(882, 1, 0), "premature rearm refused while closing");
        assert_eq!(link::voice_tx_push(&[9, 9]), 0, "late push refused while closing");
        link::voice_tx_finish_and_clear(7, 3);
        let post = snap();
        assert_eq!((post[1], post[6], post[8], post[11], (post[0] >> 16) & 0xFF), (880, 1, 2, 7, 3));
        assert!(link::voice_tx_arm(882, 1, 0), "new run ID available cleanly after Radio halt");
        link::voice_tx_finish_and_clear(0, 4);

        // 6d. Pending start [9,6] (mode=6, usb_voice flag 0x40) refuses overlap/rearm/cancel/clear until halt
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        assert!(link::voice_tx_arm(885, 2, 0));
        link::voice_tx_push(&[11, 22]);
        let mut key_pkt = std::vec![9, 6, 0];
        key_pkt.extend_from_slice(&28_400_000u32.to_le_bytes());
        key_pkt.extend_from_slice(&[0, 232, 3, 0, 10, 6, 0, 0x44]); // usb_voice flag 0x40 set
        assert_eq!(cable_req(&mut r, 10, msg::PHASED_IQ, &key_pkt), wire::Status::Ok as u8);
        assert!(r.p.take_aux_dig_tx().is_some_and(|req| req.freq_hz == 28_400_000));
        assert_eq!(cable_req(&mut r, 11, msg::PHASED_IQ, &key_pkt), wire::Status::Busy as u8, "overlapping start refused");
        assert_eq!(cable_req(&mut r, 12, msg::PHASED_IQ, &[22, 1, 9, 0, 0, 0, 1, 0, 0, 0, 0]), wire::Status::Busy as u8);
        assert_eq!(cable_req(&mut r, 13, msg::PHASED_IQ, &[22, 2]), wire::Status::Busy as u8);
        assert_eq!(cable_req(&mut r, 14, msg::PHASED_IQ, &[13]), wire::Status::Busy as u8);
        // Queue-full / refusal finalizer cleanly terminates pending run with reason=5
        link::voice_tx_finish_and_clear(0, 5);
        let post5 = snap();
        assert_eq!((post5[1], post5[8], (post5[0] >> 16) & 0xFF), (885, 2, 5));
        assert!(link::voice_tx_pop().is_none());

        // 7. Deterministic producer/shutdown preemption before commit CAS AND between commit CAS and pending_rej fold
        fn hook_before_commit(stage: u8) {
            if stage == 1 {
                link::voice_tx_finish_and_clear(7, 2);
            }
        }
        fn hook_after_commit_before_rej(stage: u8) {
            if stage == 2 {
                link::voice_tx_finish_and_clear(5, 1);
            }
        }
        // 7a. Preemption right before commit CAS -> zero stale samples reappear, coherent frozen snapshot
        assert!(link::voice_tx_arm(890, 4, 0));
        link::voice_tx_push(&[1]);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(1));
        link::voice_tx_set_test_push_hook(Some(hook_before_commit));
        let occ = link::voice_tx_push(&[2, 3, 4]);
        link::voice_tx_set_test_push_hook(None);
        assert_eq!(occ, 0, "preempted commit must return 0");
        assert_eq!(link::voice_tx_pop(), None, "no stale audio may appear after finalization");
        let p7a = snap();
        assert_eq!((p7a[1], p7a[3], p7a[4], p7a[5], p7a[6], p7a[8], p7a[11], (p7a[0] >> 16) & 0xFF), (890, 1, 1, 0, 1, 0, 7, 2));

        // 7b. Preemption right after commit CAS on partially rejected push -> exact accepted/rejected/discarded, zero double-count
        assert!(link::voice_tx_arm(891, 600, 0));
        let fill = std::vec![0x33u8; 508];
        assert_eq!(link::voice_tx_push(&fill), 508);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(0x33)); // 507 used -> 4 slots free in 511-usable ring
        link::voice_tx_set_test_push_hook(Some(hook_after_commit_before_rej));
        let _ = link::voice_tx_push(&[0x55u8; 10]); // 4 accepted, 6 rejected
        link::voice_tx_set_test_push_hook(None);
        assert_eq!(link::voice_tx_pop(), None, "ring must be empty after Radio finish_and_clear");
        let p7b = snap();
        assert_eq!(p7b[1], 891);
        assert_eq!(p7b[4], 512, "accepted = 508 + 4");
        assert_eq!(p7b[5], 6, "rejected = 6 folded exactly once by Radio");
        assert_eq!(p7b[3], 518, "offered = accepted + rejected");
        assert_eq!(p7b[6], 1, "consumed = 1");
        assert_eq!(p7b[7], 0, "remaining = 0");
        assert_eq!(p7b[8], 511, "discarded = 512 - 1");
        assert_eq!(p7b[11], 5, "missed_ticks = 5");

        // 7c. Unarmed pending start via framed cable (3 -> 8): blocks overlap/arm/clear, HELLO hands off abort, preserves frozen 891
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        // Seed a frozen record (run 892) to prove unarmed pending + closing never alters it
        assert!(link::voice_tx_arm(892, 2, 0));
        link::voice_tx_push(&[10, 20]);
        link::voice_tx_consumer_start();
        assert_eq!(link::voice_tx_pop(), Some(10));
        assert_eq!(link::voice_tx_pop(), Some(20));
        link::voice_tx_finish_and_clear(0, 1);
        let frozen_892 = snap();
        assert_eq!((frozen_892[1], frozen_892[6], (frozen_892[0] >> 16) & 0xFF), (892, 2, 0));

        // Framed unarmed start [9, 6] -> claims state 8 (pending_start unarmed)
        assert_eq!(cable_req(&mut r, 20, msg::PHASED_IQ, &key_pkt), wire::Status::Ok as u8);
        assert!(r.p.take_aux_dig_tx().is_some_and(|req| req.freq_hz == 28_400_000));
        assert!(link::voice_tx_is_pending_start());
        assert_eq!(cable_req(&mut r, 21, msg::PHASED_IQ, &key_pkt), wire::Status::Busy as u8, "overlapping unarmed start refused");
        assert_eq!(cable_req(&mut r, 22, msg::PHASED_IQ, &[22, 1, 40, 0, 0, 0, 1, 0, 0, 0, 0]), wire::Status::Busy as u8, "arm refused during unarmed pending start");
        assert_eq!(cable_req(&mut r, 23, msg::PHASED_IQ, &[13]), wire::Status::Busy as u8, "clear refused during unarmed pending start");
        // HELLO hands off abort (freq_hz == 0) and transitions 8 -> 7 (closing unarmed)
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        assert!(r.p.take_aux_dig_tx().is_some_and(|req| req.freq_hz == 0), "HELLO must hand off abort for unarmed pending start");
        assert!(link::voice_tx_is_closing());
        // Radio completes halt -> state returns to 3 (frozen), preserving frozen run 892 verbatim
        link::voice_tx_finish_and_clear(9, 3);
        assert!(!link::voice_tx_consuming());
        assert_eq!(snap(), frozen_892, "unarmed pending/closing lifecycle must preserve prior frozen snapshot");

        // 7d. Mixed USB-voice -> physical-mic / opposite-sideband overlap rejected with Busy (F2 admission)
        let mut r = Rig::new();
        assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
        assert_eq!(cable_req(&mut r, 30, msg::PHASED_IQ, &key_pkt), wire::Status::Ok as u8);
        assert!(r.p.take_aux_dig_tx().is_some_and(|req| req.mode == 6));
        link::voice_tx_consumer_start();
        let mut phys_mic_lsb = key_pkt.clone();
        phys_mic_lsb[10] = 1; // LSB
        phys_mic_lsb[14] = 4; // physical mic (bit 6 clear)
        assert_eq!(cable_req(&mut r, 31, msg::PHASED_IQ, &phys_mic_lsb), wire::Status::Busy as u8, "mixed mic overlap refused");
        assert!(r.p.take_aux_dig_tx().is_none(), "refused overlap must not stage request");
        link::voice_tx_finish_and_clear(0, 1);

        // 7e. Pre-ACK AUX_DIG_OWNER_GEN reservation & queue-full admission (v6-2):
        //     local pending owner rejects armed/unarmed USB start with Busy and zero ghost pending state;
        //     queue-full rejects cleanly; reverse ordering blocks local reserve; retry succeeds after release.
        for armed in [false, true] {
            let mut r = Rig::new();
            assert_eq!(r.ask(Port::Cable, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
            let local_gen = link::aux_dig_try_reserve().expect("local producer reserves owner");
            if armed {
                assert!(link::voice_tx_arm(901, 80, 0));
                assert_eq!(link::voice_tx_push(&[55; 80]), 80);
            }
            assert_eq!(cable_req(&mut r, 40, msg::PHASED_IQ, &key_pkt), wire::Status::Busy as u8);
            assert!(r.p.take_aux_dig_tx().is_none());
            assert!(!link::voice_tx_is_pending_start());
            assert_eq!(link::aux_dig_owner_load(), local_gen);
            // Release local owner; queue-full still rejects with Busy and zero ghost pending state
            assert!(link::aux_dig_release_owner(local_gen));
            link::aux_dig_set_radio_full(true);
            assert_eq!(cable_req(&mut r, 41, msg::PHASED_IQ, &key_pkt), wire::Status::Busy as u8);
            assert!(!link::voice_tx_is_pending_start());
            assert_eq!(link::aux_dig_owner_load(), 0);
            link::aux_dig_set_radio_full(false);
            // Clean retry now succeeds and reserves owner before ACK; local producer is blocked!
            assert_eq!(cable_req(&mut r, 42, msg::PHASED_IQ, &key_pkt), wire::Status::Ok as u8);
            assert!(link::voice_tx_is_pending_start());
            assert!(link::aux_dig_try_reserve().is_none(), "reverse ordering: local producer blocked by link reservation");
            let (req, rgen) = r.p.take_aux_dig_tx_reserved().expect("staged link request");
            assert_eq!(req.mode, 6);
            assert_ne!(rgen, 0);
            assert_eq!(link::aux_dig_owner_load(), rgen);
            assert!(link::aux_dig_release_owner(rgen));
            link::voice_tx_finish_and_clear(0, 1);
        }
    }
}

#[cfg(feature = "flavour-hiram")]
struct VecSinkZero;
#[cfg(feature = "flavour-hiram")]
impl crate::term::Sink for VecSinkZero {
    fn room(&self) -> usize { 0 }
    fn put(&mut self, _: &[u8]) {}
}

/// KISS-6.2 (decision 517): a port KISS has is binary, as one a link session holds: the link task sends no
/// XON/XOFF into it. Only KISS's own port: the other one is a terminal's until a session takes it.
#[test]
fn kiss_port_is_binary() {
    let r = Rig::new();
    r.app.set.bt = true;
    assert!(!r.p.binary(&r.app, Port::Cable, r.now) && !r.p.binary(&r.app, Port::Bt, r.now), "terminals");
    r.app.set.kiss_port = 1;
    assert!(r.p.binary(&r.app, Port::Cable, r.now) && !r.p.binary(&r.app, Port::Bt, r.now), "KISS on the cable");
    r.app.set.kiss_port = 2;
    assert!(!r.p.binary(&r.app, Port::Cable, r.now) && r.p.binary(&r.app, Port::Bt, r.now), "KISS on Bluetooth");
}

/// LINK-83, LINK-46: Hybrid mode lasts while its session does: on once the cable subscribes to frames, off (the
/// radio's own engine back) after 10 s with no request, as every subscription ends; and KISS on either port is the
/// one engine meanwhile (KISS-10).
#[test]
fn hybrid_mode_ends_with_its_session() {
    use ferrite_core::link::event as ev;
    let mut r = Rig::new();
    assert_eq!(r.ask(Port::Cable, msg::SUBSCRIBE, &[ev::SUB_FRAMES]), Status::Ok as u8);
    r.poll();
    assert!(r.app.frames_on(), "the app is the engine");
    r.app.set.kiss_port = 2; // KISS on Bluetooth
    assert!(!r.app.frames_on(), "KISS is, while it is on");
    r.app.set.kiss_port = 0;
    assert!(r.app.frames_on());
    for _ in 0..1100 {
        r.poll(); // 11 s, nothing from the cable
    }
    assert!(!r.app.frames_on(), "the session went quiet: Hybrid mode ended");
}

/// LINK-80.1: the RM-08's screen over Bluetooth: once its session subscribes to the Live View, the mirror's bytes come
/// in order as `SCREEN` events, the first marked as the start; none before, none without room for an answer beside
/// them, none after the subscription ends. A new subscription starts over, a renewed one doesn't.
#[test]
fn the_screens_pixels_come_as_events() {
    use ferrite_core::link::event as ev;
    struct Full(Out, usize);
    impl Sink for Full {
        fn room(&self) -> usize {
            self.1
        }
        fn put(&mut self, b: &[u8]) {
            self.0.put(b);
        }
    }
    let mut r = Rig::new();
    let src: Vec<u8> = (0..900u32).map(|i| i as u8).collect();
    let mut at = 0;
    let mut get = || {
        at += 1;
        src.get(at - 1).copied()
    };
    let mut out = Full(Out::default(), 2 * MAX_WIRE);
    assert!(!r.p.screen(1000, true, &mut get, &mut out), "nobody asked");
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[ev::SUB_UI]).0, 0);
    assert_eq!(r.p.screen_wanted(), (true, false), "the rig's polls built the text one, which took the start");
    out.1 -= 1;
    assert!(!r.p.screen(1000, true, &mut get, &mut out), "no room for an answer beside it");
    out.1 += 1;
    let mut n = 0;
    while r.p.screen(1000, n == 0, &mut get, &mut out) {
        n += 1;
    }
    let mut got = Vec::new();
    let mut flags = Vec::new();
    for f in out.0 .0.split(|&b| b == 0).filter(|f| !f.is_empty()) {
        let mut b = f.to_vec();
        let f = wire::parse(&mut b).unwrap();
        assert_eq!((f.ty, f.payload[0]), (msg::EVENT, ev::SCREEN));
        flags.push(f.payload[1]);
        got.extend_from_slice(&f.payload[2..]);
    }
    // LINK-80.1: four on their way at most, until the viewer says what it has, or a second passes
    // (the rig's own text update is one of them)
    assert_eq!((n, flags), (3, std::vec![ev::SCREEN_START, 0, 0]));
    assert!(got == src[..got.len()], "every byte, in order");
    let mut more = |r: &mut Rig, now| (0..9).take_while(|_| r.p.screen(now, false, &mut || Some(1), &mut out)).count();
    assert_eq!(more(&mut r, 1999), 0);
    assert_eq!(more(&mut r, 2000), 4, "unheard for a second");
    let last = r.p.links[1].event_seq().wrapping_sub(1);
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[ev::SUB_UI, 0, ev::RENEW, last.wrapping_sub(2)]).0, 0);
    assert_eq!(more(&mut r, 2001), 2, "it has all but two");
    // LINK-80.2: as pixels, on asking: a start of its own, kept by the renewals that ask the same
    assert!(!r.p.screen_pixels());
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[ev::SUB_UI, 0, ev::RENEW | ev::PIXELS]).0, 0);
    assert!(r.p.screen_pixels());
    let seen = r.p.links[1].event_seq();
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[ev::SUB_UI, 0, ev::RENEW | ev::PIXELS, seen]).0, 0);
    assert!(r.p.screen_pixels() && !r.p.screen_wanted().1);
    assert_eq!(r.ask_any(Port::Bt, msg::SUBSCRIBE, &[0]).0, 0);
    at = 0;
    let mut get = || {
        at += 1;
        src.get(at - 1).copied()
    };
    assert!(!r.p.screen(1000, true, &mut get, &mut out) && !r.p.screen_wanted().0, "unsubscribed");
}

#[cfg(feature = "hiram-exp")]
#[test]
fn hiram_lab_usb_link_subcmd_24() {
    use ferrite_core::lab::{
        publish_summary, read_req, write_pcm, write_sweep_pt, LabKind, LabModSrc, LabStatus,
        LabSummary, POOL_FREE, POOL_LAB_HOLDING, POOL_LAB_RUNNING, POOL_VOICE,
    };
    let mut r = Rig::new();
    // Simulate a completed Lab run holding sweep + PCM results in SHARED_512
    assert!(link::lab_pool_try_start(true));
    assert_eq!(link::lab_pool_owner(), POOL_LAB_RUNNING);
    write_sweep_pt(0, 195, 199, 0x033A);
    write_sweep_pt(1, 135, 199, 0x033A);
    write_pcm(1, 0, -250);
    write_pcm(1, 1, 250);
    // While Lab is RUNNING, readback and Voice TX arm/push/clear are all Busy
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[24, 4, 0, 2]), wire::Status::Busy as u8);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[24, 5, 1, 0, 2]), wire::Status::Busy as u8);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 1, 1, 0, 0, 0, 8, 0, 0, 0, 0]), wire::Status::Busy as u8);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[13, 0xAA, 0xBB]), wire::Status::Busy as u8);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[13]), wire::Status::Busy as u8);

    link::lab_pool_finish_for_test(true);
    assert_eq!(link::lab_pool_owner(), POOL_LAB_HOLDING);
    publish_summary(&LabSummary {
        seq: 77,
        kind: LabKind::Sweep as u8,
        status: LabStatus::Done as u8,
        tx_chip: 1,
        rx_chip: 0,
        agc_idx: 3,
        reg7d_hi: 0xE9,
        n_pts: 2,
        min_idx: 1,
        max_idx: 0,
        mode: 1,
        min_rssi: 135,
        max_rssi: 195,
        start_freq: 42_500_000,
        step_10hz: 50_000,
        reg13_last: 0x033A,
        ..LabSummary::default()
    });

    // [24, 0] -> 46-byte summary (44 B + reg13_last u16)
    let (st, ans) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[24, 0]);
    assert_eq!(st, 0);
    assert_eq!(ans.len(), 46);
    assert_eq!(LabSummary::decode(&ans[..44]).unwrap().seq, 77);
    assert_eq!(u16::from_le_bytes([ans[44], ans[45]]), 0x033A);

    // [24, 4, 0, 2] -> 2 sweep points (12 B), protected from stray unarmed voice pushes
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[13, 0x11, 0x22]), wire::Status::Busy as u8);
    let (st, ans) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[24, 4, 0, 2]);
    assert_eq!(st, 0);
    assert_eq!(ans.len(), 12);
    assert_eq!(u16::from_le_bytes([ans[0], ans[1]]), 195);
    assert_eq!(u16::from_le_bytes([ans[6], ans[7]]), 135);

    // [24, 5, 1, 0, 2] -> 2 PCM samples (4 B)
    let (st, ans) = r.ask_full(Port::Cable, msg::PHASED_IQ, &[24, 5, 1, 0, 2]);
    assert_eq!(st, 0);
    assert_eq!(ans.len(), 4);
    assert_eq!(i16::from_le_bytes([ans[0], ans[1]]), -250);
    assert_eq!(i16::from_le_bytes([ans[2], ans[3]]), 250);

    // Explicit voice arm [22, 1] cleanly reclaims POOL_LAB_HOLDING -> POOL_VOICE and invalidates Lab reads
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 1, 9, 0, 0, 0, 8, 0, 0, 0, 0]), 0);
    assert_eq!(link::lab_pool_owner(), POOL_VOICE);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[24, 4, 0, 2]), wire::Status::Busy as u8);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[13, 0x55, 0x66]), 0); // voice preload succeeds

    // While voice is armed/preloading, Lab ModScope start is rejected with Busy (protects preloaded audio!)
    let mut body = [0u8; 17];
    body[0] = 24;
    body[1] = 3;
    body[2] = 0; // BK0 TX
    body[3] = LabModSrc::Reg40Sine as u8;
    body[4] = 3; // Fixed AGC 3
    body[5] = 0xFF;
    body[6] = 0; // exp=8
    body[7..11].copy_from_slice(&14_420_000u32.to_le_bytes());
    body[11..13].copy_from_slice(&500u16.to_le_bytes());
    body[13..15].copy_from_slice(&32u16.to_le_bytes());
    body[15..17].copy_from_slice(&0x0057u16.to_le_bytes());
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &body), wire::Status::Busy as u8);

    // Cancel armed voice [22, 2] -> releases POOL_VOICE -> POOL_FREE, now ModScope starts cleanly!
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[22, 2]), 0);
    assert_eq!(link::lab_pool_owner(), POOL_FREE);
    let (st, ans) = r.ask_full(Port::Cable, msg::PHASED_IQ, &body);
    assert_eq!(st, 0);
    assert_eq!(ans.len(), 1);
    assert_eq!(link::lab_pool_owner(), POOL_LAB_RUNNING);
    let (_, req) = read_req();
    assert_eq!(req.kind, LabKind::ModScope as u8);
    assert_eq!(req.mode, LabModSrc::Reg40Sine as u8);
    assert_eq!(req.freq, 14_420_000);

    // [24, 6] Stop while Lab is RUNNING must NOT prematurely release POOL_LAB_RUNNING before Radio finishes!
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[24, 6]), 0);
    assert_eq!(link::lab_pool_owner(), POOL_LAB_RUNNING);
    // Once Radio finishes (POOL_LAB_HOLDING), [24, 6] Stop releases cleanly back to POOL_FREE.
    link::lab_pool_finish_for_test(true);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[24, 6]), 0);
    assert_eq!(link::lab_pool_owner(), POOL_FREE);
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn subhz_ack_is_distinct_from_radio_completion() {
    use crate::link::subhz::{Activity, Operation, STATUS};

    let mut r = Rig::new();
    let port = Port::Cable;
    let ty = msg::PHASED_IQ;
    assert_eq!(r.ask(port, msg::HELLO, &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0]), 0);
    let mut pkt = std::vec![8];
    pkt.extend_from_slice(&435_850_000u32.to_le_bytes());
    pkt.extend_from_slice(&[0, 0, 0, 1, 1]);
    let (ok, receipt) = r.ask_full(port, ty, &pkt);
    assert_eq!(ok, 0);
    let start = r.p.take_subhz_tx().unwrap();
    assert_eq!(receipt, start.ticket.get().to_le_bytes());
    assert!(matches!(start.op, Operation::Start { freq: 43_585_000, .. }));
    assert_eq!(r.ask_full(port, ty, &[8, 1]).1, [receipt[0], receipt[1], 1, 0]);
    assert_eq!(r.ask(port, ty, &pkt), Status::Busy as u8);
    STATUS.set_activity(Activity::Keyed);
    STATUS.applied(start.ticket);
    assert_eq!(r.ask_full(port, ty, &[8, 1]).1, [receipt[0], receipt[1], 2, 1]);
    let (ok, receipt) = r.ask_full(port, ty, &[8, 0, 1]);
    assert_eq!(ok, 0);
    let stop = r.p.take_subhz_tx().unwrap();
    assert_eq!(stop.op, Operation::Stop);
    STATUS.refuse(stop.ticket);
    assert_eq!(r.ask_full(port, ty, &[8, 1]).1, [receipt[0], receipt[1], 3, 1]);
    assert_eq!(r.ask_full(port, ty, &[8, 0]), (0, Vec::new()));
    let stop = r.p.take_subhz_tx().unwrap();
    STATUS.set_activity(Activity::Idle);
    STATUS.applied(stop.ticket);
    assert_eq!(&r.ask_full(port, ty, &[8, 1]).1[2..], &[2, 0]);
}

#[cfg(feature = "flavour-hiram")]
#[test]
fn phased_session_reset_cancels_pending_work_and_keeps_stops() {
    use ferrite_core::phased::Stream;
    let mut r = Rig::new();
    let hello = &[wire::PROTOCOL, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut align = [10, 0, 0, 0, 0];
    align[1..].copy_from_slice(&28_400_000u32.to_le_bytes());
    assert_eq!(r.ask(Port::Cable, msg::HELLO, hello), 0);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[1, 0xb0, 4, 0xf4, 0x81]), 0);
    assert_eq!(r.app.phased.requested, Stream::start(1200, 500 | 0x8000, false));
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &align), 0);
    align[1..].copy_from_slice(&21_200_000u32.to_le_bytes());
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &align), Status::Busy as u8);
    assert_eq!(r.app.phased.prealign, Some(2_840_000));
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[12, 1]), 0);
    assert_eq!(r.ask(Port::Cable, msg::HELLO, hello), 0);
    assert_eq!(r.app.phased.requested, Stream::OFF);
    assert_eq!(r.app.phased.prealign, None);
    assert_eq!(r.app.phased.tone_cal, None);
    assert_eq!(r.ask(Port::Cable, msg::PHASED_IQ, &[12, 0]), 0);
    assert_eq!(r.ask(Port::Cable, msg::HELLO, hello), 0);
    assert_eq!(r.app.phased.tone_cal, Some(false));
}
