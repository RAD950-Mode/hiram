//! The APRS task's bugs found reading at random (rod 6): messages left "sending", the digipeater named, restored
//! stations, a beacon owed from before, an IGate's stored row.

use crate::aprs::AprsCfg;
use crate::aprs_live::{AprsLive, Sending, FRAME_MAX};
use crate::data::{Fix, MsgState, Pos, Station, Sym, AGO_UNKNOWN};
use ferrite_ui::text::Buf;
use std::string::String;
use std::vec::Vec;
use uaprs::ax25::{Address, Frame};
use crate::aprs_live::uaprs;

const ME: &[u8] = b"VE3XYZ";

fn frame(src: &[u8], path: &[&[u8]], info: &[u8]) -> Vec<u8> {
    let p: Vec<Address> = path.iter().map(|p| Address::from_text(p).unwrap()).collect();
    let mut b = [0u8; FRAME_MAX];
    let n = Frame::new(Address::from_text(src).unwrap(), Address::from_text(b"APRS").unwrap(), &p, info).unwrap().write(&mut b).unwrap();
    b[..n].to_vec()
}

fn fix() -> Fix {
    Fix { pos: Pos { lat: 454_252_000, lon: -756_901_000 }, three_d: false, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 10, used: 8, age_s: 0, utc_s: 0, phone: false, phone_send: false }
}

/// APRS-13: four messages whose last wait ran out while transmissions were paused (HF mode, TX-51.2) all end as
/// failed when it ends. Only two were told to the store; the others stayed "sending" in the list until a power-off.
#[test]
fn every_message_out_of_tries_is_told() {
    let a = AprsLive::new();
    let cfg = AprsCfg { retries: 0, ..AprsCfg::DEFAULT };
    let mut out = [0u8; FRAME_MAX];
    for i in 0..4u8 {
        assert!(a.send(&[b'V', b'E', b'3', b'A' + i], b"Hello"));
    }
    for s in 100..104 {
        assert_eq!(a.tick(s, Sending::All, true, ME, None, &cfg, &mut out).what, "Message");
    }
    let mut failed = Vec::new();
    for s in 5000..5010 {
        for (to, _, st) in a.tick(s, Sending::All, true, ME, None, &cfg, &mut out).states.into_iter().flatten() {
            assert_eq!(st, MsgState::Failed);
            failed.push(String::from_utf8_lossy(to.as_bytes()).into_owned());
        }
    }
    failed.sort();
    assert_eq!(failed, ["VE3A", "VE3B", "VE3C", "VE3D"]);
}

/// The same for texts APRS can't carry, queued while APRS mode was off (APRS-13: failed at once).
#[test]
fn every_message_that_cannot_go_is_told() {
    let a = AprsLive::new();
    let mut out = [0u8; FRAME_MAX];
    for i in 0..4u8 {
        assert!(a.send(&[b'V', b'E', b'3', b'A' + i], b"a|b"));
    }
    let n: usize = (100..110).map(|s| a.tick(s, Sending::All, true, ME, None, &AprsCfg::DEFAULT, &mut out).states.iter().flatten().count()).sum();
    assert_eq!(n, 4);
}

/// APRS-3, APRS-36: a station heard through a digipeater that signs and uses up the alias (`VE3RSB-1*,WIDE1*`) came
/// via VE3RSB-1, as our own frames heard back say; the heard list named "WIDE1*". The alias when nothing else is named.
#[test]
fn heard_via_names_the_digipeater() {
    let a = AprsLive::new();
    let via = |path: &[&[u8]], t: u32| {
        a.receive(&frame(b"VA3RTX", path, b">Hi"), t, ME, &AprsCfg::DEFAULT);
        String::from_utf8_lossy(a.station(0).unwrap().via.as_bytes()).into_owned()
    };
    assert_eq!(via(&[b"VE3RSB-1*", b"WIDE1*", b"WIDE2-1"], 100), "VE3RSB-1*");
    assert_eq!(via(&[b"VE3RSB-1*", b"VE3OTW-10*", b"WIDE2*"], 200), "VE3OTW-10*");
    assert_eq!(via(&[b"WIDE1*", b"WIDE2-1"], 300), "WIDE1*");
    assert_eq!(via(&[b"WIDE1-1"], 400), "", "direct");
}

/// APRS-33: a station heard direct before a restart is still in `?APRSD`'s answer once GPS time dates its row.
#[test]
fn a_restored_station_stays_direct() {
    let old = |ago_s| Station {
        call: Buf::from(b"VE3JLH"),
        sym: Sym::Home,
        pos: None,
        ago_s,
        via: Buf::new(),
        course: None,
        alt_m: None,
        times: 7,
        comment: Buf::new(),
        msg: Buf::new(),
        msg_min: None,
        msg_to: Default::default(),
        fx25: None,
        device: None,
        mic_e: 0,
    };
    let answer = |dated: bool| {
        let a = AprsLive::new();
        a.restore(&old(AGO_UNKNOWN), 17, 50);
        if dated {
            a.restore(&old(4000), 17, 60);
        }
        let cfg = AprsCfg { beacon: 2, ..AprsCfg::DEFAULT };
        let mut out = [0u8; FRAME_MAX];
        a.tick(61, Sending::All, true, ME, None, &cfg, &mut out);
        a.receive(&frame(b"VA3RTX", &[b"VE3RSB-1*"], b":VE3XYZ   :?APRSD"), 62, ME, &cfg);
        for s in 63..70 {
            let t = a.tick(s, Sending::All, true, ME, None, &cfg, &mut out);
            if t.what == "Query reply" {
                return String::from_utf8_lossy(Frame::parse(&out[..t.len]).unwrap().info).into_owned();
            }
        }
        String::new()
    };
    assert!(answer(false).contains("VE3JLH"), "{}", answer(false));
    assert!(answer(true).contains("VE3JLH"), "dated: {}", answer(true));
}

/// APRS-27, APRS-10.1: the beacon a voice transmission asked for with Beacon Off isn't kept: turning Beacon to
/// Manual hours later transmitted at once, without Beacon now.
#[test]
fn a_beacon_after_voice_with_beacon_off_is_dropped() {
    let a = AprsLive::new();
    let mut out = [0u8; FRAME_MAX];
    let off = AprsCfg { beacon: 0, after_voice: true, ..AprsCfg::DEFAULT };
    let manual = AprsCfg { beacon: 1, ..off };
    a.after_voice();
    assert_eq!(a.tick(100, Sending::All, true, ME, Some(fix()), &off, &mut out).len, 0);
    assert_eq!(a.tick(4000, Sending::All, true, ME, Some(fix()), &manual, &mut out).len, 0, "nothing asked for since");
    a.after_voice();
    assert_eq!(a.tick(4100, Sending::All, true, ME, Some(fix()), &manual, &mut out).what, "Beacon");
}

/// APRS-4.1, APRS-58.1: an IGate first heard passing on another station's position is still due its own row at its next
/// packet: the row stored then is the inner station's, and the IGate was missing after a restart.
#[test]
fn an_igate_still_gets_its_row() {
    let a = AprsLive::new();
    let rx = a.receive(&frame(b"IR3UGD-15", &[], b"}VA3RTX>APRS,TCPIP,IR3UGD-15*:!4525.51N/07554.20W>Mobile"), 100, ME, &AprsCfg::DEFAULT);
    assert!(rx.row);
    assert_eq!(a.station(0).unwrap().call.as_bytes(), b"VA3RTX", "the row stored is the inner station's");
    let igate = |t| a.receive(&frame(b"IR3UGD-15", &[], b">IGate"), t, ME, &AprsCfg::DEFAULT).row;
    assert!(igate(130), "the IGate's first row");
    assert!(!igate(160), "once");
}
