//! What a running scan takes from the radio's own store (manual chapter 14), the operator changing it meanwhile.

use ferrite_app::chan::{channel, ChanWrite, ChannelStore};
use ferrite_app::data::{NoData, Op, ZoneCfg};
use ferrite_core::keys::Key;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_app::App;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_store::sim::SimFlash;
use ferrite_store::FlashStore;

type Store = FlashStore<SimFlash, NoData>;

/// The App scanning the first zone of a stored radio (channels 0-3), and what it sent since.
fn scanning() -> (App, Store, LiveAll, u32) {
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    assert!(s.add_zone(b"Club", &ZoneCfg { shown: true, ..ZoneCfg::default() }));
    for n in 0..4u16 {
        assert!(s.apply(ChanWrite::Put { ch: channel(n, 0, 14_600_000 + n as u32 * 2_000, "C", DEFAULT_CFG), from: None }));
    }
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    let mut a = App::new(set, Box::leak(Box::new(AlertInfo::NONE)));
    let mut live = LiveAll::default();
    a.tick(1_000, &live, &s);
    a.set_channel(0, 0, 0, &s);
    sent(&mut a);
    a.key_down(Key::Side(2), 1_100, &s);
    a.key_up(Key::Side(2), 1_150, &s);
    sent(&mut a); // the slot's settings, before the list has room
    a.tick(1_200, &live, &s);
    let c = sent(&mut a);
    assert!(c.iter().any(|c| matches!(c, RadioCmd::ScanChans { slot: 0, .. })), "{c:?}");
    live.slots[0].scanning = true;
    a.tick(1_250, &live, &s);
    a.tick(1_300, &live, &s);
    sent(&mut a);
    (a, s, live, 1_300)
}

fn sent(a: &mut App) -> Vec<RadioCmd> {
    std::iter::from_fn(|| a.pop_cmd()).collect()
}

/// SCAN-12, SCAN-5: while the zone is scanned, its priority channel (Zones, ABC, Priority 1) and its own resume rule are
/// set: the scan running takes them, as it takes 0 1 2's rule and a channel's Priority flag.
#[test]
fn a_zones_priority_and_resume_reach_the_running_scan() {
    for what in ["priority", "resume"] {
        let (mut a, s, live, t) = scanning();
        let mut cfg = s.data().zone_cfg(0);
        if what == "priority" { cfg.pri[0] = Some(2) } else { cfg.resume = 12 }
        assert!(s.data().request(Op::Zone(0, cfg)));
        for k in 1..50 {
            a.tick(t + k * 100, &live, &s);
        }
        let c = sent(&mut a);
        let want = if what == "priority" { RadioCmd::ScanPrio { slot: 0, k: 0, pos: 2 } } else { RadioCmd::ScanResume { slot: 0, code: 12 } };
        assert!(c.contains(&want), "{what}: {c:?}");
    }
}

/// CHAN-24: a channel's Priority flag set under the scan does reach it, and a channel deleted.
#[test]
fn a_channels_changes_reach_the_running_scan() {
    let (mut a, s, live, t) = scanning();
    let mut c = s.get(3).unwrap();
    c.flags |= ferrite_app::chan::FLAG_PRIORITY;
    assert!(s.apply(ChanWrite::Put { ch: c, from: None }));
    a.tick(t + 1_100, &live, &s);
    assert!(sent(&mut a).contains(&RadioCmd::ScanPrio { slot: 0, k: 0, pos: 3 }));
    assert!(s.data().request(Op::DeleteChannel(1)));
    a.tick(t + 2_200, &live, &s);
    let c = sent(&mut a);
    assert!(c.contains(&RadioCmd::ScanSet { slot: 0, len: 3 }) && c.contains(&RadioCmd::ScanPrio { slot: 0, k: 0, pos: 2 }), "{c:?}");
}

/// SCAN-25, LINK-39, SAFE-8: Console deleting channels under a scan of the whole radio in no zone: no tick, draw or readback
/// reads the list again and again, or the keys wait and the link says busy.
#[test]
fn channels_deleted_under_a_scan_of_4000() {
    use ferrite_app::chan::NO_ZONE;
    use ferrite_core::scan::ChanScans;
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    for n in 0..4000u16 {
        assert!(s.apply(ChanWrite::Put { ch: channel(n, NO_ZONE, 14_600_000 + n as u32 * 1_250, "C", DEFAULT_CFG), from: None }));
    }
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    let mut a = App::new(set, Box::leak(Box::new(AlertInfo::NONE)));
    let mut live = LiveAll::default();
    let mut scans = [ferrite_core::scan::Scan::new(); 3];
    let mut cs = ChanScans::new();
    let mut t = 1_000;
    a.tick(t, &live, &s);
    a.set_channel(0, NO_ZONE, 1_500, &s);
    sent(&mut a);
    a.key_down(Key::Side(2), t + 10, &s);
    a.key_up(Key::Side(2), t + 60, &s);
    t += 100;
    let mut reads = s.nor().reads;
    let mut took = |s: &Store| {
        let r = s.nor().reads;
        r - std::mem::replace(&mut reads, r)
    };
    let mut worst = std::collections::BTreeMap::new();
    let mut total = 0;
    let mut gone = 3_999;
    for k in 0..3_000u32 {
        t += 10;
        if k > 500 && k % 5 == 0 {
            took(&s);
            assert!(s.apply(ChanWrite::Delete(gone)));
            gone -= 1;
            let e = worst.entry("delete").or_insert(0);
            *e = took(&s).max(*e);
        }
        a.tick(t, &live, &s);
        let n = took(&s);
        if k > 500 {
            let e = worst.entry("tick").or_insert(0);
            *e = n.max(*e);
            total += n;
        }
        for c in sent(&mut a) {
            if let Some((i, f)) = cs.cmd(&c, &mut scans, t) {
                live.slots[i].freq = f;
            }
            if matches!(c, RadioCmd::ScanChans { .. }) {
                live.slots[0].scanning = true;
            }
        }
        if let Some(f) = cs.tick(0, &mut scans[0], t, false, Default::default()).tune {
            live.slots[0].freq = f;
        }
        live.set_wants(cs.wants(&scans));
        live.slots[0].chan = cs.shown(0, &scans[0]) + 1;
    }
    println!("{worst:?}, {} a tick", total / 2_500);
    assert!(worst["tick"] < 800 && worst["delete"] < 400, "{worst:?}");
    assert!(total / 2_500 < 30, "{} reads a tick", total / 2_500); // about 0.2 ms each: half of a tick
}
