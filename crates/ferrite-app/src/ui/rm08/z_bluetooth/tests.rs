//! MENU 0 3 9 against `ferrite_core::rm08bt`'s state machine and a fake module answering as stock's parser expects:
//! search, connect, the saved list, disconnect, the levels, and no transmission from any of it.

use super::*;
use crate::chan::Table;
use crate::screens::link::LinkPage;
use crate::screens::nav::Dest;
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_core::rm08bt::{Bt, Lines, Phase, CMD_MAX};
use std::{vec, vec::Vec};

fn store() -> Table<'static> {
    Table { zones: &[], channels: &[] }
}

/// The App, the module's state machine and a fake module: what the App asked becomes the task's request, what
/// the task sends is kept, the module's lines are fed back, and the App sees the task's state each turn.
struct Rig {
    app: App,
    bt: Bt,
    t: u32,
    sent: Vec<Vec<u8>>,
    cmds: Vec<RadioCmd>,
}

impl Rig {
    fn new() -> Self {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        Rig { app, bt: Bt::new(), t: 1000, sent: Vec::new(), cmds: Vec::new() }
    }

    /// `ms` of turns (10 ms each), as the firmware's UI task and Bluetooth task run them.
    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.t += 10;
            self.app.tick(self.t, &LiveAll::default(), &store());
            if let Some(r) = self.app.bt.ask.take() {
                let _ = self.bt.ask(r, self.t);
            }
            let (mic, dac) = gains(self.app.settings());
            self.bt.set_gains(mic, dac);
            self.bt.set_use(uses(self.app.settings()));
            let o = self.bt.poll(self.t, self.app.settings().bt, None);
            if let Some(c) = o.send {
                let mut b = [0; CMD_MAX];
                let n = c.text(&mut b);
                self.sent.push(b[..n].to_vec());
            }
            self.turn();
        }
    }

    fn turn(&mut self) {
        let st = *self.bt.status();
        let devs: Vec<_> = self.bt.devices().to_vec();
        self.app.bt_update(st, &devs);
        while let Some(c) = self.app.pop_cmd() {
            self.cmds.push(c);
        }
    }

    fn rx(&mut self, text: &[u8]) {
        let mut l = Lines::new();
        for &c in text {
            if l.push(c) {
                let o = self.bt.poll(self.t, self.app.settings().bt, Some(l.line()));
                if let Some(c) = o.send {
                    let mut b = [0; CMD_MAX];
                    let n = c.text(&mut b);
                    self.sent.push(b[..n].to_vec());
                }
            }
        }
        self.turn();
    }

    fn key(&mut self, k: Key) {
        self.app.key_down(k, self.t, &store());
        self.t += 100;
        self.app.key_up(k, self.t, &store());
        self.run(50);
    }

    fn take(&mut self) -> Vec<Vec<u8>> {
        core::mem::take(&mut self.sent)
    }

    /// 0 3 9 1 on, the module started and its version answered.
    fn on() -> Self {
        let mut r = Rig::new();
        set_use(r.app.settings_mut(), 1);
        r.app.open(Dest::Sub(3, 9));
        r.app.knob(1, r.t, &store()); // the knob on 0 3 9 1: on
        assert!(r.app.settings().bt, "0 3 9 1 turns Bluetooth on");
        r.run(20);
        r.rx(b"+IM_BT_EMITTER\r\n+IM_BLE_MASTER\r\n");
        r.run(20);
        r.rx(b"OK\r\n");
        r.run(20);
        r.rx(b"+VERSION:V1\r\nOK\r\n");
        r.run(20);
        assert_eq!(r.app.bt.st.phase, Phase::Ready);
        r.take();
        r
    }
}

#[test]
fn levels_and_saved_devices_in_the_spare_bytes() {
    let s = crate::tests::set();
    assert_eq!((vol(s), mic(s)), (3, 3), "stock's defaults on a fresh (zeroed) record");
    assert_eq!(gains(s), (9, 13));
    set_vol(s, 0);
    set_mic(s, 5);
    assert_eq!(gains(s), (14, 4));
    set_vol(s, 9);
    assert_eq!(vol(s), 4, "held to the table");
    for a in [b"000000000001", b"000000000002", b"000000000003", b"000000000004", b"00000000000A"] {
        remember(s, *a);
    }
    let (l, n) = saved(s);
    assert_eq!(n, SAVED);
    assert_eq!(&l[..n], &[*b"00000000000A", *b"000000000004", *b"000000000003", *b"000000000002"]);
    remember(s, *b"000000000003");
    assert_eq!(saved(s).0[..2], [*b"000000000003", *b"00000000000A"], "again: first, once");
    forget(s, 0);
    assert_eq!(saved(s).1, 3);
    assert_eq!(saved(s).0[0], *b"00000000000A");
    assert_eq!(s.spare_tokens[27..], [0; 3]);
}

#[test]
fn the_group_is_0_3_9() {
    let r = Rig::new();
    let names: Vec<&str> = crate::screens::groups::items(3, 9).iter().map(|e| e.name()).collect();
    assert_eq!(names, ["Bluetooth", "Search devices", "Devices", "Disconnect", "BT volume", "BT mic gain", "Use for", "Headset PTT"]);
    assert_eq!(crate::screens::groups::items(3, 0).at(8).name(), "Bluetooth");
    assert!(!r.app.settings().bt, "off at first");
}

#[test]
fn search_refused_while_off() {
    let mut r = Rig::new();
    r.app.open(Dest::Sub(3, 9));
    r.key(Key::Digit(2));
    assert!(matches!(r.app.screen(), Screen::Link(l) if l.page == LinkPage::BtSearch));
    r.run(1000);
    assert!(r.sent.is_empty(), "nothing to a module that is off");
}

#[test]
fn search_connect_save_forget_disconnect() {
    let mut r = Rig::on();
    r.app.open(Dest::Sub(3, 9));
    r.key(Key::Digit(2)); // Search devices: the search starts
    r.run(300);
    assert_eq!(r.take(), vec![b"AT+SCANATCN=0\r\n".to_vec()]);
    r.rx(b"OK\r\n");
    r.run(300);
    assert_eq!(r.take(), vec![b"AT+SCAN\r\n".to_vec()]);
    r.rx(b"OK\r\n+BTDEV:0001122334455,Speaker\r\n+BTDEV:0AABBCCDDEEFF,Headset\r\n");
    assert_eq!(r.app.bt.found().len(), 2);
    // The second device: down, Push.
    r.key(Key::Down);
    r.key(Key::Menu);
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+SCAN=0\r\n".to_vec()], "the search stops first");
    r.rx(b"OK\r\n");
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+CONN=AABBCCDDEEFF\r\n".to_vec()]);
    r.rx(b"OK\r\n+IM_BT_CONN\r\n");
    r.run(20);
    assert_eq!(saved(r.app.settings()), ([*b"AABBCCDDEEFF", [0; 12], [0; 12], [0; 12]], 1), "kept");
    // Stock's gains at its default levels.
    assert_eq!(r.take(), vec![b"AT+MICGAIN=9\r\n".to_vec()]);
    r.rx(b"OK\r\n");
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+DACGAIN=13\r\n".to_vec()]);
    r.rx(b"OK\r\n");
    // BT volume (0 3 9 5) up one while connected: sent at once.
    r.app.back();
    r.run(20);
    r.app.open(Dest::Sub(3, 9));
    for _ in 0..4 {
        r.key(Key::Down);
    }
    r.app.knob(1, r.t, &store());
    r.run(20);
    assert_eq!(vol(r.app.settings()), 4);
    assert_eq!(r.take(), vec![b"AT+DACGAIN=16\r\n".to_vec()]);
    r.rx(b"OK\r\n");
    // Disconnect (0 3 9 4).
    r.app.open(Dest::Sub(3, 9));
    r.key(Key::Digit(4));
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+DISCN\r\n".to_vec()]);
    r.rx(b"OK\r\n+IM_BT_DISCN\r\n");
    assert!(!r.app.bt.st.audio);
    // Devices (0 3 9 3): Push connects the saved one again ...
    r.app.open(Dest::BtDevices);
    r.key(Key::Menu);
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+CONN=AABBCCDDEEFF\r\n".to_vec()]);
    r.rx(b"OK\r\n+IM_BT_CONN\r\n");
    r.run(20);
    // ... and the knob, then Push, forgets it.
    r.app.knob(1, r.t, &store());
    assert!(matches!(r.app.screen(), Screen::Link(l) if l.page == LinkPage::BtDevices(true)));
    r.key(Key::Menu);
    assert_eq!(saved(r.app.settings()).1, 0);
    // None of it asked the Radio task to transmit.
    assert!(
        !r.cmds.iter().any(|c| matches!(c, RadioCmd::Transmit { .. } | RadioCmd::TransmitData { .. })),
        "{:?}",
        r.cmds
    );
}

/// With 0 3 9 8 off, as it is at first (LINK-36.4): a BLE PTT button, the module's PTT lines and an accessory's keys, with every
/// Bluetooth screen open, never lead to a transmission (nor to anything sent to the module).
#[test]
fn bluetooth_ptt_never_keys_from_the_menu() {
    let mut r = Rig::on();
    assert!(!ptt(r.app.settings()), "off until picked");
    for d in [Dest::Sub(3, 9), Dest::BtSearch, Dest::BtDevices] {
        r.app.open(d);
        r.run(20);
        r.take();
        r.rx(b"+IM_BLEPTT_CONN\r\n+IM_DEVKEY_CH+\r\n+IM_DEVKEY_CH-\r\n");
        for _ in 0..20 {
            r.bt.ptt_lines(true, true);
            assert_eq!(r.bt.ptt_keys(ptt(r.app.settings())), 0);
            r.run(10);
            r.bt.ptt_lines(false, false);
            r.run(10);
        }
        r.rx(b"+IM_BLEPTT_DISCN\r\n");
        r.run(100);
    }
    assert!(r.cmds.iter().all(|c| !matches!(c, RadioCmd::Transmit { .. } | RadioCmd::TransmitData { .. })));
    assert!(r.sent.iter().all(|s| s.starts_with(b"AT+SCAN") || s.starts_with(b"AT+SCANATCN")), "{:?}", r.sent);
    assert_eq!(r.app.bt.st.ptt_presses, 60);
}

/// LINK-36.3: 0 3 9 7 is Phone / PC at first; the menu's Headset reaches the module, and a search before that says where
/// to look.
#[test]
fn use_for_is_picked_in_the_menu() {
    let mut r = Rig::new();
    assert_eq!(uses(r.app.settings()), Use::Data);
    r.app.open(Dest::Sub(3, 9));
    r.app.knob(1, r.t, &store());
    r.run(20);
    r.rx(b"+IM_BT_RECEIVER\r\n+IM_BLE_SLAVE\r\n");
    r.run(20);
    r.rx(b"+VERSION:V1\r\nOK\r\n");
    r.run(20);
    r.take();
    r.key(Key::Digit(2));
    assert!(r.take().is_empty(), "no search for headsets while it is for a phone");
    r.app.open(Dest::Sub(3, 9));
    for _ in 0..6 {
        r.key(Key::Down);
    }
    r.app.knob(1, r.t, &store());
    assert_eq!(uses(r.app.settings()), Use::Headset);
    r.run(700);
    r.rx(b"+IM_BT_RECEIVER\r\n+IM_BLE_SLAVE\r\n");
    r.run(20);
    assert_eq!(r.take(), vec![b"AT+BT=EMITTER\r\n".to_vec()]);
}

/// LINK-36.4: 0 3 9 8 is On and Off in the menu; a damaged byte is Off.
#[test]
fn headset_ptt_is_picked_in_the_menu() {
    let mut r = Rig::on();
    for _ in 0..7 {
        r.key(Key::Down);
    }
    r.app.knob(1, r.t, &store());
    assert!(ptt(r.app.settings()));
    r.app.knob(1, r.t, &store());
    assert!(!ptt(r.app.settings()));
    for b in [2, 0x80, 0xFF] {
        set_ptt(r.app.settings_mut(), b);
        assert!(!ptt(r.app.settings()));
    }
}
