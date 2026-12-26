//! The RM-08 Bluetooth state machine against a fake module that answers as stock's parser expects
//! (`analysis/bluetooth.md`).

use super::*;
use std::{string::String, vec, vec::Vec};

/// A fake module: what was sent, the pins as [`Out`] left them, and a clock.
struct Bench {
    bt: Bt,
    now: u32,
    sent: Vec<Vec<u8>>,
    powered: bool,
    route: bool,
    want: bool,
}

impl Bench {
    fn new() -> Self {
        let mut bt = Bt::new();
        bt.set_use(Use::Headset);
        Bench { bt, now: 1_000, sent: vec![], powered: false, route: false, want: true }
    }
    fn apply(&mut self, o: Out) {
        if let Some(p) = o.power {
            self.powered = p;
        }
        if let Some(r) = o.route {
            self.route = r;
        }
        if let Some(c) = o.send {
            let mut b = [0; CMD_MAX];
            let n = c.text(&mut b);
            self.sent.push(b[..n].to_vec());
        }
    }
    /// Turns of 10 ms for `ms`.
    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.now += 10;
            let o = self.bt.poll(self.now, self.want, None);
            self.apply(o);
        }
    }
    /// The module sends these bytes (split into lines as the firmware does).
    fn rx(&mut self, text: &[u8]) {
        let mut l = Lines::new();
        for &b in text {
            if l.push(b) {
                let o = self.bt.poll(self.now, self.want, Some(l.line()));
                self.apply(o);
            }
        }
    }
    fn last(&self) -> &[u8] {
        self.sent.last().map(|v| v.as_slice()).unwrap_or(b"")
    }
    fn take(&mut self) -> Vec<Vec<u8>> {
        core::mem::take(&mut self.sent)
    }
    /// Powered and started, the boot lines seen, the version answered.
    fn started() -> Self {
        let mut b = Bench::new();
        b.run(10);
        assert!(b.powered);
        b.rx(b"+IM_BT_EMITTER\r\n+IM_BLE_MASTER\r\n");
        b.run(10);
        assert_eq!(b.last(), b"AT+SLEEP=0\r\n", "as stock, and no role: they are right");
        b.rx(b"OK\r\n");
        b.run(20);
        assert_eq!(b.last(), b"AT+GMR\r\n");
        b.rx(b"+VERSION:KDH_BT_V1.2\r\nOK\r\n");
        b.run(20);
        b.take();
        b
    }
}

#[test]
fn commands_as_sent() {
    let t = |c: Cmd| {
        let mut b = [0; CMD_MAX];
        let n = c.text(&mut b);
        String::from_utf8(b[..n].to_vec()).unwrap()
    };
    assert_eq!(t(Cmd::Version), "AT+GMR\r\n");
    assert_eq!(t(Cmd::Role(Role::Emitter)), "AT+BT=EMITTER\r\n");
    assert_eq!(t(Cmd::Role(Role::Receiver)), "AT+BT=RECEIVER\r\n");
    assert_eq!(t(Cmd::Scan), "AT+SCAN\r\n");
    assert_eq!(t(Cmd::ScanStop), "AT+SCAN=0\r\n");
    assert_eq!(t(Cmd::ScanAutoConnOff), "AT+SCANATCN=0\r\n");
    assert_eq!(t(Cmd::Connect(*b"A1B2C3D4E5F6")), "AT+CONN=A1B2C3D4E5F6\r\n");
    assert_eq!(t(Cmd::Disconnect), "AT+DISCN\r\n");
    assert_eq!(t(Cmd::MicGain(9)), "AT+MICGAIN=9\r\n");
    assert_eq!(t(Cmd::DacGain(13)), "AT+DACGAIN=13\r\n");
    assert_eq!(t(Cmd::DacGain(255)), "AT+DACGAIN=255\r\n");
}

#[test]
fn lines_and_messages() {
    let mut l = Lines::new();
    let mut got = vec![];
    for &b in b"\r\nOK\r\n+IM_BT_CONN\r\n\r\nERROR\n".iter() {
        if l.push(b) {
            got.push(l.line().to_vec());
        }
    }
    assert_eq!(got, vec![b"OK".to_vec(), b"+IM_BT_CONN".to_vec(), b"ERROR".to_vec()]);
    // Too long: dropped whole, the next line fine.
    let mut l = Lines::new();
    let long = [b'x'; LINE_MAX + 5];
    assert!(long.iter().all(|&b| !l.push(b)));
    assert!(!l.push(b'\n'));
    assert!(b"OK\n".iter().any(|&b| l.push(b)) && l.line() == b"OK");

    assert_eq!(parse(b"OK"), Msg::Ok);
    assert_eq!(parse(b"ERROR"), Msg::Error);
    assert_eq!(parse(b"+IM_BT_CONN"), Msg::Audio(true));
    assert_eq!(parse(b"+IM_BT_DISCN"), Msg::Audio(false));
    assert_eq!(parse(b"+IM_BLEPTT_CONN"), Msg::BlePtt(true));
    assert_eq!(parse(b"+IM_BLEPTT_DISCN"), Msg::BlePtt(false));
    assert_eq!(parse(b"+IM_DEVKEY_CH+"), Msg::ChKey(true));
    assert_eq!(parse(b"+IM_DEVKEY_CH-"), Msg::ChKey(false));
    assert_eq!(parse(b"+IM_BT_EMITTER"), Msg::Role(Role::Emitter));
    assert_eq!(parse(b"+IM_BT_RECEIVER"), Msg::Role(Role::Receiver));
    assert_eq!(parse(b"+IM_BLE_MASTER"), Msg::Ble(BleRole::Master));
    assert_eq!(parse(b"+IM_BLE_SLAVE"), Msg::Ble(BleRole::Slave));
    assert_eq!(parse(b"+IM_SCAN_START"), Msg::Search(true));
    assert_eq!(parse(b"+IM_SCAN_STOP"), Msg::Search(false));
    // Stock skips to the first '+'; the word must fill the rest.
    assert_eq!(parse(b"xx+IM_BT_CONN"), Msg::Audio(true));
    assert_eq!(parse(b"+IM_BT_CONNECTED"), Msg::Other);
    assert_eq!(parse(b"+STATE:2,1"), Msg::State { audio: true, ble_ptt: false });
    assert_eq!(parse(b"+STATE:0,3"), Msg::State { audio: false, ble_ptt: true });
    assert_eq!(parse(b"+VERSION:V1.0"), Msg::Version(b"V1.0"));
    assert_eq!(parse(b"+BTDEV:0A1B2C3D4E5F6,Headset X,-60"), Msg::Dev { addr: *b"A1B2C3D4E5F6", name: b"Headset X" });
    assert_eq!(parse(b"+BTDEV:0A1B2C3D4E5F6,A very long device name"), Msg::Dev { addr: *b"A1B2C3D4E5F6", name: b"A very long devi" });
    assert_eq!(parse(b"+BTDEV:0ZZZZZZZZZZZZ,x"), Msg::Other, "not hex: dropped, as stock");
    assert_eq!(parse(b"+BTDEV:0A1B"), Msg::Other);
}

#[test]
fn stays_off_until_asked() {
    let mut b = Bench::new();
    b.want = false;
    b.run(10_000);
    assert!(!b.powered && b.sent.is_empty());
    assert_eq!(b.bt.status().phase, Phase::Off);
}

#[test]
fn start_up_sends_only_the_version() {
    let mut b = Bench::new();
    b.bt.set_use(Use::Data);
    b.run(10);
    assert!(b.powered);
    assert_eq!(b.bt.status().phase, Phase::Starting);
    // Nothing is sent until the boot lines come (or BOOT_MS).
    b.run(1_000);
    assert!(b.sent.is_empty());
    b.rx(b"+IM_BT_RECEIVER\r\n+IM_BLE_SLAVE\r\n");
    b.run(10);
    // A receiver + slave module is left as it is: no AT+BT=, no AT+BLE=, and AT+SLEEP= is for headsets.
    assert_eq!(b.take(), vec![b"AT+GMR\r\n".to_vec()]);
    b.rx(b"+VERSION:KDH V1.2\r\nOK\r\n");
    b.run(2_000);
    assert!(b.sent.is_empty());
    let st = b.bt.status();
    assert_eq!((st.phase, st.role, st.ble), (Phase::Ready, Some(Role::Receiver), Some(BleRole::Slave)));
    assert_eq!(st.version(), b"KDH V1.2");
}

#[test]
fn start_up_without_boot_lines() {
    let mut b = Bench::new();
    b.run(BOOT_MS + 20);
    assert_eq!(b.bt.status().phase, Phase::Ready);
    // its roles aren't known: they are set
    assert_eq!(b.take(), vec![b"AT+BT=EMITTER\r\n".to_vec()]);
}

#[test]
fn search_list_connect_disconnect() {
    let mut b = Bench::started();
    b.bt.ask(Req::Search, b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+SCANATCN=0\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    b.run(SCAN_GAP_MS + 30);
    assert_eq!(b.take(), vec![b"AT+SCAN\r\n".to_vec()]);
    b.rx(b"OK\r\n+IM_SCAN_START\r\n+BTDEV:0001122334455,Speaker\r\n+BTDEV:0AABBCCDDEEFF,PTT one,x\r\n+BTDEV:0001122334455,Speaker\r\n");
    assert!(b.bt.status().searching);
    assert_eq!(b.bt.status().found, 2);
    assert_eq!(b.bt.devices()[1].name(), b"PTT one");
    // 3 s after the last device the search stops.
    b.run(SEARCH_AFTER_MS + 20);
    assert_eq!(b.take(), vec![b"AT+SCAN=0\r\n".to_vec()]);
    b.rx(b"OK\r\n+IM_SCAN_STOP\r\n");
    assert!(!b.bt.status().searching);
    // Connect to the first.
    b.bt.ask(Req::Connect(0), b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+CONN=001122334455\r\n".to_vec()]);
    b.rx(b"OK\r\n+IM_BT_CONN\r\n");
    assert!(b.route && b.bt.status().audio);
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+MICGAIN=9\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+DACGAIN=13\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    let mut line = [0; 48];
    let n = status_line(b.bt.status(), b.bt.devices(), false, 2, &mut line).unwrap();
    assert_eq!(&line[..n], b"  audio: connected to Speaker");
    // Disconnect.
    b.bt.ask(Req::Disconnect, b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+DISCN\r\n".to_vec()]);
    b.rx(b"OK\r\n+IM_BT_DISCN\r\n");
    assert!(!b.route && !b.bt.status().audio);
}

#[test]
fn search_while_connected_disconnects_first_and_never_clears_pairings() {
    let mut b = Bench::started();
    b.rx(b"+IM_BT_CONN\r\n");
    b.run(10);
    b.rx(b"OK\r\n");
    b.run(10);
    b.rx(b"OK\r\n");
    b.take();
    b.bt.ask(Req::Search, b.now).unwrap();
    for _ in 0..6 {
        b.run(SCAN_GAP_MS + 10);
        b.rx(b"OK\r\n");
    }
    let sent = b.take();
    assert_eq!(sent, vec![b"AT+DISCN\r\n".to_vec(), b"AT+SCANATCN=0\r\n".to_vec(), b"AT+SCAN\r\n".to_vec()]);
    assert!(!b.route, "the route back to the radio after the disconnect");
}

#[test]
fn role_by_hand() {
    let mut b = Bench::started();
    b.bt.ask(Req::Role(Role::Receiver), b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+BT=RECEIVER\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    assert_eq!(b.bt.status().role, Some(Role::Receiver));
}

#[test]
fn requests_refused_when_not_ready() {
    let mut b = Bench::new();
    b.want = false;
    assert!(b.bt.ask(Req::Search, 0).is_err());
    let mut b = Bench::started();
    assert!(b.bt.ask(Req::Connect(0), b.now).is_err(), "nothing found yet");
    assert!(b.bt.ask(Req::Disconnect, b.now).is_err());
    assert!(b.bt.ask(Req::StopSearch, b.now).is_err());
}

#[test]
fn error_retries_then_drops() {
    let mut b = Bench::started();
    b.bt.ask(Req::Version, b.now).unwrap();
    b.run(10);
    b.rx(b"ERROR\r\n");
    b.rx(b"ERROR\r\n");
    b.rx(b"ERROR\r\n");
    assert_eq!(b.take().len(), TRIES as usize);
    b.run(2_000);
    assert!(b.sent.is_empty());
    assert_eq!(b.bt.status().refused, 1);
    assert!(b.powered, "a module that answers stays on");
}

#[test]
fn silence_restarts_then_gives_up() {
    let mut b = Bench::new();
    b.run(BOOT_MS + 20);
    for i in 1..=RESTARTS {
        // AT+GMR thrice, no answer: off ...
        b.run(REPLY_MS * TRIES as u32 + 20);
        assert!(!b.powered, "restart {}", i);
        assert_eq!(b.bt.status().phase, Phase::Restarting);
        // ... and on again.
        b.run(RESTART_OFF_MS + 10);
        assert!(b.powered);
        b.run(BOOT_MS + 20);
    }
    b.run(REPLY_MS * TRIES as u32 + 20);
    assert_eq!(b.bt.status().phase, Phase::Failed);
    b.run(60_000);
    assert!(!b.powered);
    // 0 9 2 1 off and on: a fresh start.
    b.want = false;
    b.run(10);
    b.want = true;
    b.run(10);
    assert!(b.powered);
    assert_eq!(b.bt.status().phase, Phase::Starting);
}

#[test]
fn turned_off_powers_down_and_drops_the_route() {
    let mut b = Bench::started();
    b.rx(b"+IM_BT_CONN\r\n");
    assert!(b.route);
    b.want = false;
    b.run(10);
    assert!(!b.powered && !b.route);
    assert_eq!(b.bt.status().phase, Phase::Off);
}

/// The hard rule: nothing the module or its accessories do can key the radio. The only outputs are power, a
/// command from the read-only / audio set, and the audio route; Bluetooth PTT, BLE PTT buttons and accessory keys
/// are counted and nothing else.
#[test]
fn bluetooth_ptt_sends_nothing_to_the_module() {
    let mut b = Bench::started();
    let mut outs = vec![];
    let feed = |b: &mut Bench, outs: &mut Vec<Out>, text: &[u8]| {
        let mut l = Lines::new();
        for &c in text {
            if l.push(c) {
                let o = b.bt.poll(b.now, true, Some(l.line()));
                outs.push(o);
            }
        }
    };
    feed(&mut b, &mut outs, b"+IM_BLEPTT_CONN\r\n+IM_DEVKEY_CH+\r\n+IM_DEVKEY_CH-\r\n+IM_DEVKEY_CH+\r\n");
    for _ in 0..50 {
        b.bt.ptt_lines(true, false);
        b.now += 10;
        outs.push(b.bt.poll(b.now, true, None));
        b.bt.ptt_lines(false, false);
        b.bt.ptt_lines(false, true);
        b.now += 10;
        outs.push(b.bt.poll(b.now, true, None));
        b.bt.ptt_lines(false, false);
    }
    feed(&mut b, &mut outs, b"+IM_BLEPTT_DISCN\r\n");
    for o in &outs {
        assert_eq!(o.power, None);
        assert_eq!(o.route, None);
        assert_eq!(o.send, None, "nothing sent because of a PTT or a key");
    }
    let st = b.bt.status();
    assert_eq!((st.ptt_presses, st.ch_keys, st.ble_ptt), (100, 3, false));
    // The only commands that exist: none sets a rate, updates firmware, resets, clears pairings or touches PTT.
    for c in [
        Cmd::Version,
        Cmd::Role(Role::Emitter),
        Cmd::Role(Role::Receiver),
        Cmd::ScanAutoConnOff,
        Cmd::Scan,
        Cmd::ScanStop,
        Cmd::Connect([b'0'; ADDR_LEN]),
        Cmd::Disconnect,
        Cmd::MicGain(9),
        Cmd::DacGain(13),
    ] {
        let mut t = [0; CMD_MAX];
        let n = c.text(&mut t);
        let s = core::str::from_utf8(&t[..n]).unwrap();
        for bad in ["BAUD", "OTAEN", "RST", "PAIRCLR", "TXPTT", "RXTRG", "PTTSCAN", "SLEEP", "BLE=", "+++", "ATO"] {
            assert!(!s.contains(bad), "{} in {}", bad, s);
        }
    }
}

#[test]
fn status_lines() {
    let b = Bench::started();
    let mut out = [0; 48];
    let mut lines = vec![];
    let mut i = 0;
    while let Some(n) = status_line(b.bt.status(), b.bt.devices(), false, i, &mut out) {
        lines.push(String::from_utf8(out[..n].to_vec()).unwrap());
        i += 1;
    }
    assert_eq!(lines[0], "  module: On, emitter, BLE master");
    assert_eq!(lines[1], "  version: KDH_BT_V1.2");
    assert_eq!(lines.len(), 6);
    assert!(status_line(b.bt.status(), b.bt.devices(), true, 0, &mut out).is_none());
}

#[test]
fn saved_device_connect_counts_and_gains() {
    let mut b = Bench::started();
    b.bt.set_gains(MIC_GAINS[1], DAC_GAINS[4]);
    assert!(b.bt.status().conns == 0);
    b.bt.ask(Req::ConnectAddr(*b"AABBCCDDEEFF"), b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+CONN=AABBCCDDEEFF\r\n".to_vec()]);
    b.rx(b"OK\r\n+IM_BT_CONN\r\n");
    let st = *b.bt.status();
    assert_eq!((st.peer, st.conns), (Some(*b"AABBCCDDEEFF"), 1));
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+MICGAIN=3\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+DACGAIN=16\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    // A change while connected goes at once; the same values again send nothing.
    b.bt.set_gains(MIC_GAINS[1], DAC_GAINS[0]);
    b.bt.set_gains(MIC_GAINS[1], DAC_GAINS[0]);
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+DACGAIN=4\r\n".to_vec()]);
    b.rx(b"OK\r\n");
    // A connection the module makes by itself has no known peer and isn't counted.
    b.rx(b"+IM_BT_DISCN\r\n+IM_BT_CONN\r\n");
    let st = *b.bt.status();
    assert_eq!((st.peer, st.conns, st.audio), (None, 1, true));
    // Connecting to another while connected disconnects first.
    b.run(30);
    b.rx(b"OK\r\n");
    b.run(10);
    b.rx(b"OK\r\n");
    b.take();
    b.bt.ask(Req::ConnectAddr(*b"001122334455"), b.now).unwrap();
    b.run(10);
    b.rx(b"OK\r\n+IM_BT_DISCN\r\n");
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+DISCN\r\n".to_vec(), b"AT+CONN=001122334455\r\n".to_vec()]);
}

/// The module as a data pipe (stock's data mode): only as classic receiver and BLE slave, with nothing asked of it;
/// no request while a link uses it.
#[test]
fn data_pipe_only_as_receiver_and_slave() {
    assert!(!Bench::started().bt.data(500), "emitter and master: headsets");
    let mut bt = Bt::new();
    bt.poll(0, true, None);
    assert!(!bt.data(0), "starting");
    bt.poll(10, true, Some(b"+IM_BT_RECEIVER"));
    let o = bt.poll(20, true, Some(b"+IM_BLE_SLAVE"));
    assert_eq!(o.send, Some(Cmd::Version));
    assert!(!bt.data(20), "the version query is out");
    bt.poll(30, true, Some(b"+VERSION:X"));
    assert!(!bt.data(30), "its OK is still to come");
    bt.poll(32, true, Some(b"OK"));
    assert!(!bt.data(40) && bt.data(20 + PIPE_AFTER_MS));
    bt.set_link(true);
    assert!(refused(bt.status(), Req::Version).is_some() && refused(bt.status(), Req::Search).is_some());
    bt.set_link(false);
    bt.ask(Req::Version, 40).unwrap();
    assert!(!bt.data(200), "a command waits");
}

/// A phone that connects at once has the pipe before the version query: no answer, and the module isn't restarted.
#[test]
fn unanswered_version_leaves_the_pipe_on() {
    let mut bt = Bt::new();
    bt.poll(0, true, None);
    bt.poll(10, true, Some(b"+IM_BT_RECEIVER"));
    bt.poll(20, true, Some(b"+IM_BLE_SLAVE"));
    let mut sent = 1;
    for t in (30..4000).step_by(10) {
        let o = bt.poll(t, true, None);
        assert_eq!(o.power, None);
        sent += o.send.is_some() as u32;
    }
    assert_eq!((sent, bt.status().restarts, bt.data(4000)), (TRIES as u32, 0, true));
}

/// The pipe takes out the module's own lines and nothing else.
#[test]
fn pipe_drops_only_the_modules_lines() {
    let run = |parts: &[(u32, &[u8])]| {
        let (mut p, mut got) = (Pipe::new(), Vec::new());
        let mut end = 0;
        for &(t, bytes) in parts {
            for &b in bytes {
                p.push(b, t, &mut |b| got.push(b));
            }
            end = t;
        }
        p.idle(end + PIPE_HOLD_MS, &mut |b| got.push(b));
        got
    };
    assert_eq!(run(&[(0, b"+IM_BLE_CONN\r\nhello")]), b"hello");
    assert_eq!(run(&[(0, b"abc+IM_x\r\n")]), b"abc+IM_x\r\n", "in the middle of data: not the module's");
    assert_eq!(run(&[(0, b"+5\r+I")]), b"+5\r+I");
    assert_eq!(run(&[(0, b"+IM"), (50, b"_x")]), b"+IM_x", "typed slowly");
    assert_eq!(run(&[(0, b"+IM_BLE"), (200, b"data")]), b"data", "a cut line doesn't swallow what follows");
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(run(&[(0, &all)]), all);
}

/// LINK-36.3: MENU 0 3 9 7. A module left as a phone's data pipe becomes a headset's transmitter, and back: started again
/// (never a command into a phone's connection), its roles set only where they differ, as stock.
#[test]
fn another_use_restarts_and_sets_the_roles() {
    let mut b = Bench::new();
    b.bt.set_use(Use::Data);
    b.run(10);
    b.rx(b"+IM_BT_RECEIVER\r\n+IM_BLE_SLAVE\r\n");
    b.run(20);
    assert_eq!(b.take(), vec![b"AT+GMR\r\n".to_vec()], "right already: no role goes");
    b.rx(b"+VERSION:V1\r\nOK\r\n");
    b.run(200);
    assert!(b.bt.data(b.now));
    assert_eq!(b.bt.ask(Req::Search, b.now), Err("set 0 3 9 7 to Headset"));
    b.bt.set_link(true);

    b.bt.set_use(Use::Headset);
    b.run(10);
    assert!(!b.powered && !b.bt.data(b.now), "off first: the phone is let go");
    b.run(600);
    assert!(b.powered);
    assert!(b.take().is_empty(), "nothing went to the phone");
    b.bt.set_link(false);
    b.rx(b"+IM_BT_RECEIVER\r\n+IM_BLE_SLAVE\r\n");
    for want in [&b"AT+BT=EMITTER\r\n"[..], b"AT+BLE=MASTER\r\n", b"AT+SLEEP=0\r\n", b"AT+GMR\r\n"] {
        b.run(20);
        assert_eq!(b.take(), vec![want.to_vec()]);
        b.rx(b"OK\r\n");
    }
    b.run(20);
    assert_eq!((b.bt.status().role, b.bt.status().ble), (Some(Role::Emitter), Some(BleRole::Master)));
    assert!(b.bt.ask(Req::Search, b.now).is_ok());
    assert_eq!(b.bt.status().restarts, 0, "not counted as a module that stopped answering");
    b.run(1000);
    assert!(!b.bt.data(b.now), "no pipe while it is for headsets");

    b.bt.set_use(Use::Data);
    b.run(700);
    b.take();
    b.rx(b"+IM_BT_EMITTER\r\n+IM_BLE_MASTER\r\n");
    for want in [&b"AT+BT=RECEIVER\r\n"[..], b"AT+BLE=SLAVE\r\n", b"AT+GMR\r\n"] {
        b.run(20);
        assert_eq!(b.take(), vec![want.to_vec()]);
        b.rx(b"OK\r\n");
    }
    b.run(200);
    assert!(b.bt.data(b.now), "a pipe again");
}

/// Picked while the module is off: nothing starts, and the next start has the roles.
#[test]
fn another_use_while_off_starts_nothing() {
    let mut b = Bench::new();
    b.want = false;
    b.bt.set_use(Use::Data);
    b.run(2000);
    assert!(!b.powered && b.sent.is_empty());
}

/// `bt name`: whatever the module says to `AT+NAME?` is shown as it came.
#[test]
fn the_name_question() {
    let mut b = Bench::started();
    b.bt.ask(Req::Name, b.now).unwrap();
    b.run(10);
    assert_eq!(b.take(), vec![b"AT+NAME?\r\n".to_vec()]);
    b.rx(b"+NAME:walkie-talkie\r\nOK\r\n");
    assert_eq!(b.bt.status().version(), b"+NAME:walkie-talkie");
    b.run(3000);
    assert!(b.take().is_empty());
}

/// LINK-36.4: a headset's PTT keys the radio only with 0 3 9 8 on, a headset there, and a press that began after it
/// connected; a headset that goes away, or the module off or for a phone, lets go at once.
#[test]
fn a_headsets_ptt_keys_only_when_allowed() {
    use crate::stuck::{PTT_A, PTT_B};
    let mut b = Bench::started();
    b.bt.ptt_lines(true, true);
    assert_eq!(b.bt.ptt_keys(true), 0, "nothing connected: the lines mean nothing");
    b.rx(b"+IM_BT_CONN\r\n");
    b.bt.ptt_lines(true, true);
    assert_eq!(b.bt.ptt_keys(true), 0, "low since before it connected: not a press");
    b.bt.ptt_lines(false, false);
    assert_eq!(b.bt.ptt_keys(true), 0);
    b.bt.ptt_lines(true, false);
    assert_eq!((b.bt.ptt_keys(true), b.bt.ptt_keys(false)), (PTT_A, 0));
    b.bt.ptt_lines(false, true);
    assert_eq!((b.bt.ptt_keys(true), b.bt.ptt_keys(false)), (PTT_B, 0));
    b.rx(b"+IM_BT_DISCN\r\n");
    assert_eq!(b.bt.ptt_keys(true), 0, "out of range while held: let go");
    b.rx(b"+IM_BT_CONN\r\n");
    b.bt.ptt_lines(false, true);
    assert_eq!(b.bt.ptt_keys(true), 0, "back, still held: a new press is needed");

    // A PTT button without audio (BLE) counts as stock has it.
    let mut b = Bench::started();
    b.rx(b"+IM_BLEPTT_CONN\r\n");
    b.bt.ptt_lines(false, false);
    b.bt.ptt_lines(true, false);
    assert_eq!(b.bt.ptt_keys(true), PTT_A);
    // Switched to a phone while held.
    b.bt.set_use(Use::Data);
    assert_eq!(b.bt.ptt_keys(true), 0);

    let mut b = Bench::started();
    b.rx(b"+IM_BT_CONN\r\n");
    b.bt.ptt_lines(false, false);
    b.bt.ptt_lines(true, false);
    assert_eq!(b.bt.ptt_keys(true), PTT_A);
    b.want = false;
    b.run(20);
    b.bt.ptt_lines(true, false);
    assert_eq!(b.bt.ptt_keys(true), 0, "Bluetooth off");
}

/// LINK-36.4: PC8 is the headset's PTT line and, for a key-up with the hand mic, the radio's own output: never driven
/// for a transmission the headset started, or its release would never be seen.
#[test]
fn the_ptt_line_is_never_held_over_the_headsets_own_press() {
    let mut h = PttHold::default();
    // the hand mic, headset connected: held for the whole key-up
    assert!(!h.turn(false, true, 0));
    assert!(h.turn(true, true, 0));
    assert!(!h.turn(false, true, 0));
    // no headset audio: never
    assert!(!h.turn(true, false, 0));
    assert!(!h.turn(false, false, 0));
    // the headset's press: not held, nor in the moment between its release and the unkey
    assert!(!h.turn(false, true, 1));
    assert!(!h.turn(true, true, 1));
    assert!(!h.turn(true, true, 0));
    assert!(!h.turn(false, true, 0));
    assert!(h.turn(true, true, 0), "the next one is the hand mic's");
}
