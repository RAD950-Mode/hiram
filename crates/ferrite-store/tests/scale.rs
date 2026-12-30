//! CHAN-36.1: the store at its limits stays quick. 500 zones made and 4,000 channels written into them (8 each),
//! counting the flash reads: a pass over the channel slots (4,000 reads) per new zone and per zone count made a
//! full bulk write take minutes on the radio (black, Nov 19, 2026: the link silent meanwhile, as the store worked).
use ferrite_app::chan::{channel, ChanWrite};
use ferrite_app::data::{NoData, ZoneCfg};
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_app::settings::Settings;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::App;
use ferrite_store::sim::SimFlash;
use ferrite_store::FlashStore;

type Store = FlashStore<SimFlash, NoData>;

fn rd(s: &Store) -> (u64, u64) {
    let n = s.nor();
    (n.reads, n.read_bytes)
}

fn drain(s: &Store) {
    while let Some(j) = s.next_job() {
        ferrite_store::block(s.run(j));
    }
}

/// CHAN-36.1: reads within budget: making 500 zones (no pass each: a new zone holds none), each channel write (a
/// handful, however full), and the zone counts after it all (one pass for up to 8 zones).
#[test]
fn the_store_at_its_limits_stays_quick() {
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    s.set_deferred(true);
    for z in 0..500u16 {
        let _ = z;
        assert!(s.add_zone(b"Z", &ZoneCfg { shown: true, ..ZoneCfg::default() }));
        drain(&s);
    }
    let (r0, b0) = rd(&s);
    println!("500 zones: {r0} reads, {b0} B");
    assert!(r0 < 50_000, "500 new zones: {r0} reads (a pass each would be 2 million)");
    let mut last = rd(&s);
    for n in 0..4000u16 {
        while !s.apply(ChanWrite::Put { ch: channel(n, n / 8, 43_000_000 + n as u32 * 250, "LIM", DEFAULT_CFG), from: None }) {
            drain(&s);
        }
        drain(&s);
        if n % 500 == 499 {
            let now = rd(&s);
            assert!(now.0 - last.0 <= 500 * 8, "channels to {}: {} reads for 500", n + 1, now.0 - last.0);
            last = now;
        }
    }
    let before = rd(&s);
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    let alert: &'static mut AlertInfo = Box::leak(Box::new(AlertInfo::NONE));
    let app = App::new(set, alert);
    for t in [1_000_000u32, 2_000_000, 3_000_000] {
        s.autosave(t, &app);
        drain(&s);
    }
    let after = rd(&s);
    println!("counts: {} reads, {} B", after.0 - before.0, after.1 - before.1);
    assert!(after.0 - before.0 < 400_000, "500 zone counts: {} reads (a pass each would be 2 million)", after.0 - before.0);
}

/// CHAN-37, LINK-19, SAFE-8: the radio full, with no zones: a scan's channels read ahead on both bands and the one on the
/// screen take a few reads each, not a walk from one to the other and back.
#[test]
fn three_places_in_a_long_list_are_read_side_by_side() {
    use ferrite_app::chan::{ChannelStore, NO_ZONE};
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    for n in 0..4000u16 {
        assert!(s.apply(ChanWrite::Put { ch: channel(n, NO_ZONE, 43_000_000 + n as u32 * 250, "LIM", DEFAULT_CFG), from: None }));
    }
    let r0 = rd(&s).0;
    for i in 0..500u16 {
        for from in [100, 1_500, 3_000] {
            assert_eq!(s.zone_at(NO_ZONE, from + i).map(|c| c.num), Some(from + i));
        }
    }
    let r = rd(&s).0 - r0;
    println!("{r} reads for 1500 channels");
    assert!(r < 20_000, "{r} reads for 1500 channels");
}

/// CHAN-35: channels written, moved and deleted at random while lists are read: a place in a list stays right, and a look
/// after a write is a few reads, not a walk from the list's end (4000 channels in no zone, or in the All view).
#[test]
fn a_write_keeps_the_places_in_the_lists() {
    use ferrite_app::chan::{ChannelStore, NO_ZONE};
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    for z in 0..5u16 {
        assert!(s.add_zone(&[b'A' + z as u8], &ZoneCfg { shown: true, ..ZoneCfg::default() }));
    }
    let mut zone = vec![None; 1_200];
    let put = |n: u16, z| s.apply(ChanWrite::Put { ch: channel(n, z, 43_000_000 + n as u32 * 250, "LIM", DEFAULT_CFG), from: None });
    let (mut x, mut looks, mut reads) = (7u32, 0, 0);
    let mut rnd = |n: u32| {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (x >> 8) % n
    };
    for n in 0..1_200u16 {
        assert!(put(n, NO_ZONE));
        zone[n as usize] = Some(NO_ZONE);
    }
    let mut at = [300u16, 700];
    for _ in 0..6_000 {
        let n = rnd(1_200) as u16;
        match rnd(4) {
            0 => {
                if zone[n as usize].take().is_some() {
                    assert!(s.apply(ChanWrite::Delete(n)));
                }
            }
            k => {
                let z = if k == 1 { rnd(5) as u16 } else { NO_ZONE };
                if put(n, z) {
                    zone[n as usize] = Some(z);
                }
            }
        }
        for (z, a) in [(NO_ZONE, 0), (NO_ZONE, 1), (rnd(5) as u16, 2)] {
            let all: Vec<u16> = (0..1_200).filter(|&n| zone[n as usize] == Some(z)).collect();
            assert_eq!(s.zone_len(z) as usize, all.len());
            if all.is_empty() {
                continue;
            }
            let i = if a < 2 { at[a] = (at[a] + 1) % all.len() as u16; at[a] } else { rnd(all.len() as u32) as u16 };
            let r0 = rd(&s).0;
            assert_eq!(s.zone_at(z, i).map(|c| c.num), Some(all[i as usize]), "zone {z}, {i}");
            if a < 2 {
                (looks, reads) = (looks + 1, reads + rd(&s).0 - r0);
            }
        }
    }
    println!("{reads} reads for {looks} looks");
    assert!(reads < looks * 25, "{reads} reads for {looks} looks");
}
