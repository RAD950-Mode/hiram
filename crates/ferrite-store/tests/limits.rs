//! CHAN-29.2, LINK-58.2: every table at its limit together, written over the link as Console writes it: 512 zones and
//! 4,000 channels with 16-character names and positions, a zone of 256, 16 presets of 48 skips, 1,016 contacts, nine
//! 67-character quick messages, 2,032 waypoints, 16 DTMF memories, 16 pager names. One more of each is refused, all of
//! it reads back the same after a remount, no request reads the flash for long, and the zone list draws without
//! reading every zone (on black, Dec 22, 2026: 2.2 s a redraw, and the watchdog restarted the radio).


use ferrite_app::data::{Data, Fix, Pos};
use ferrite_app::link::Session;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::term::Sink;
use ferrite_app::App;
use ferrite_core::keys::Key;
use ferrite_core::link::{self as wire, msg, what, Status, ADD, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::msg::{Device, LiveAll};
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::fb::FrameBuffer;

/// The rest of the radio's data: a position, so the Nearby row and the distances are drawn, and a GPS that sends all
/// the while (its version new at each look).
struct Here(std::cell::Cell<u32>);

impl Data for Here {
    fn version(&self) -> u32 {
        self.0.set(self.0.get() + 1);
        self.0.get()
    }
    fn fix(&self) -> Option<Fix> {
        Some(Fix { pos: Pos { lat: 492_000_000, lon: -1_231_000_000 }, three_d: true, alt_m: 70, speed_kmh: 0, heading: 0, hdop_x10: 9, used: 8, age_s: 1, utc_s: 0, phone: false, phone_send: false })
    }
}

type Store = FlashStore<SimFlash, Here>;
type Recs = Vec<(u16, Vec<u8>)>;

fn app() -> App {
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    let alert: &'static mut AlertInfo = Box::leak(Box::new(AlertInfo::NONE));
    App::new(set, alert)
}

struct Out(Vec<u8>);

impl Sink for Out {
    fn room(&self) -> usize {
        1 << 16
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Pc {
    app: App,
    st: Store,
    link: Session,
    now: u32,
    seq: u8,
    /// The most flash reads one request took, of each kind asked.
    worst: u64,
}

impl Pc {
    fn new(st: Store) -> Self {
        Pc { app: app(), st, link: Session::new(true), now: 1000, seq: 0, worst: 0 }
    }

    fn ask(&mut self, ty: u8, payload: &[u8]) -> (u8, Vec<u8>) {
        self.seq = self.seq.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, self.seq, payload, &mut w).unwrap();
        for &b in &w[..n] {
            self.link.feed(b, self.now);
        }
        let mut out = Out(Vec::new());
        let r0 = self.st.nor().reads;
        for _ in 0..400 {
            self.now += 10;
            self.link.poll(&mut self.app, &self.st, &Device::default(), &LiveAll::default(), self.now, &mut out);
            while let Some(w) = self.app.pop_write() {
                assert!(self.st.apply(w));
            }
            if !out.0.is_empty() {
                break;
            }
            while let Some(j) = self.st.next_job() {
                assert!(block(self.st.run(j)));
            }
        }
        self.worst = self.worst.max(self.st.nor().reads - r0);
        let k = out.0.len() - 1;
        let f = wire::parse(&mut out.0[..k]).unwrap();
        assert_eq!((f.ty, f.seq), (ty | wire::ANSWER, self.seq));
        (f.payload[0], f.payload[1..].to_vec())
    }

    /// The records written, as many to a frame as fit; the first refusal's reason.
    fn write(&mut self, w: u8, recs: &Recs) -> Result<(), String> {
        let mut at = 0;
        while at < recs.len() {
            let mut p = vec![w];
            while let Some((i, r)) = recs.get(at).filter(|(_, r)| p.len() + 3 + r.len() <= MAX_PAYLOAD) {
                p.extend_from_slice(&i.to_le_bytes());
                p.push(r.len() as u8);
                p.extend_from_slice(r);
                at += 1;
            }
            let (s, a) = self.ask(msg::WRITE_MANY, &p);
            if s != Status::Ok as u8 {
                return Err(format!("{s} {}", String::from_utf8_lossy(a.get(1..).unwrap_or_default())));
            }
        }
        Ok(())
    }

    fn read(&mut self, w: u8) -> Recs {
        let (mut v, mut first) = (Vec::new(), 0u16);
        loop {
            let mut p = vec![w];
            p.extend_from_slice(&first.to_le_bytes());
            p.extend_from_slice(&4096u16.to_le_bytes());
            let (s, a) = self.ask(msg::READ_MANY, &p);
            assert_eq!(s, 0);
            let next = u16::from_le_bytes([a[0], a[1]]);
            let mut r = &a[2..];
            while !r.is_empty() {
                let k = 3 + r[2] as usize;
                v.push((u16::from_le_bytes([r[0], r[1]]), r[3..k].to_vec()));
                r = &r[k..];
            }
            if next <= first || a.len() == 2 {
                return v;
            }
            first = next;
        }
    }
}

fn name(tag: &str, i: usize, n: usize) -> Vec<u8> {
    format!("{tag}{i:04} WXYZWXYZWXYZ").into_bytes()[..n].to_vec()
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn pos(i: u32) -> Vec<u8> {
    cat(&[&(490_000_000 + (i % 60) as i32 * 100_000).to_le_bytes(), &(-1_230_000_000 - (i / 60) as i32 * 100_000).to_le_bytes()])
}

/// Every table's records at its limit: (what, records, one more).
fn full() -> Vec<(u8, Recs, (u16, Vec<u8>))> {
    let ch = |n: u16, zone: u16| {
        let mut r = cat(&[&n.to_le_bytes(), &zone.to_le_bytes(), &(43_000_000 + n as u32 * 250).to_le_bytes(), &name("CH", n as usize, 16)]);
        r.resize(41, 0);
        r
    };
    // zone 0 full (256), the other 511 with 7 or 8 each, spread over the whole table
    let chans: Recs = (0..4000u16).map(|n| (n, ch(n, if n < 256 { 0 } else { 1 + (n - 256) % 511 }))).collect();
    let zone = |i: usize| cat(&[&name("ZN", i, 16), &[0, 1, 0, 0, 255, 0], &[0xFF; 4]]);
    let preset = |i: usize| cat(&[&name("PR", i, 12), &14_400_000u32.to_le_bytes(), &14_800_000u32.to_le_bytes(), &[0, 0, 0, 0]]);
    let skips = |n: u32| (0..n).flat_map(|k| (14_400_000 + 2_500 * (k + 1)).to_le_bytes()).collect::<Vec<u8>>();
    let contact = |i: usize| {
        let mut call = format!("V{}7{}{}{}-15", (b'A' + (i / 676) as u8) as char, (b'A' + (i / 26 % 26) as u8) as char, (b'A' + (i % 26) as u8) as char, (b'A' + (i % 7) as u8) as char).into_bytes();
        call.resize(10, 0);
        cat(&[&call, &name("CT", i, 12), &[0]])
    };
    let quick = |i: usize| cat(&[&[1], &format!("Q{i} The quick brown fox jumps over the lazy dog, 0123456789, and back to it").as_bytes()[..67]]);
    let wp = |i: usize| cat(&[&name("WP", i, 16), &pos(i as u32), &[2]]);
    let dtmf = |i: usize| cat(&[&[16], format!("{i:02}ABCD0123456789").as_bytes(), &name("DT", i, 10)]);
    let pager = |i: usize| cat(&[&(2_097_151 - i as u32).to_le_bytes(), &name("PG", i, 12)]);
    let by = |n: usize, f: &dyn Fn(usize) -> Vec<u8>| (0..n).map(|i| (i as u16, f(i))).collect::<Recs>();
    let add = |n: usize, f: &dyn Fn(usize) -> Vec<u8>| (0..n).map(|i| (ADD, f(i))).collect::<Recs>();
    vec![
        (what::ZONE, by(512, &zone), (512, zone(512))),
        (what::CHANNEL, chans, (3999, ch(3999, 0))), // a 257th in zone 0
        (what::POSITION, (0..4000).map(|n| (n, pos(n as u32))).collect(), (4000, pos(0))),
        (what::PRESET, by(16, &preset), (16, preset(16))),
        (what::PRESET_SKIPS, by(16, &|_| skips(48)), (0, skips(49))),
        (what::CONTACT, add(1016, &contact), (ADD, contact(1016))),
        (what::QUICK, by(9, &quick), (9, quick(9))),
        (what::WAYPOINT, add(2032, &wp), (ADD, wp(2032))),
        (what::DTMF, by(16, &dtmf), (16, dtmf(16))),
        (what::PAGER_NAME, by(16, &pager), (16, pager(16))),
    ]
}

#[test]
fn every_table_at_its_limit() {
    let mut pc = Pc::new(FlashStore::mount(SimFlash::new(), Here(Default::default())));
    for i in (0..pc.st.presets()).rev() {
        assert_eq!(pc.ask(msg::DELETE, &[what::PRESET, i, 0]).0, 0);
    }
    let all = full();
    for (w, recs, more) in &all {
        pc.write(*w, recs).unwrap_or_else(|e| panic!("what {w}: {e}"));
        let e = pc.write(*w, &vec![more.clone()]).expect_err("one more is refused");
        println!("what {w}: {} written, one more: {e}", recs.len());
    }
    // quiet for a while: the zones' counts are written (CHAN-36); a power cycle, then all of it back
    for k in 1..=3 {
        pc.st.autosave(pc.now + k * 5_000, &pc.app);
        while let Some(j) = pc.st.next_job() {
            assert!(block(pc.st.run(j)));
        }
    }
    let img = pc.st.nor().image();
    let mut pc = Pc::new(FlashStore::mount(SimFlash::from_image(&img), Here(Default::default())));
    for (w, recs, _) in &all {
        pc.worst = 0;
        let mut got = pc.read(*w);
        println!("what {w}: {} read, at most {} flash reads a request", got.len(), pc.worst);
        assert!(pc.worst < 1_500, "what {w}: {} flash reads for one request (LINK-58.2)", pc.worst);
        if *w == what::WAYPOINT {
            got.reverse(); // newest first
        }
        let key = |r: &Vec<u8>| r[..r.len().min(if *w == what::ZONE { 16 } else { 40 })].to_vec();
        let (a, b): (Vec<_>, Vec<_>) = (got.iter().map(|g| key(&g.1)).collect(), recs.iter().map(|r| key(&r.1)).collect());
        assert!(a.len() == b.len() && a == b, "what {w}: as written ({} of {})", a.len(), b.len());
    }
    zones_draw_cheaply(&mut pc);
}

/// CHAN-29.2: the zone list opened and stepped through with 512 zones: each redraw reads the rows it shows, not
/// every zone.
fn zones_draw_cheaply(pc: &mut Pc) {
    let mut fb = FrameBuffer::new();
    let mut worst = 0;
    for k in [Key::Menu, Key::Digit(0), Key::Digit(2), Key::Digit(3), Key::Down, Key::Down, Key::Up, Key::Up, Key::Up] {
        let r0 = pc.st.nor().reads;
        pc.now += 50;
        pc.app.key_down(k, pc.now, &pc.st);
        pc.now += 50;
        pc.app.key_up(k, pc.now, &pc.st);
        pc.app.tick(pc.now, &LiveAll::default(), &pc.st);
        pc.app.render(&mut fb, &LiveAll::default(), &Device::default(), &pc.st);
        let n = pc.st.nor().reads - r0;
        let r1 = pc.st.nor().reads;
        for _ in 0..10 {
            pc.now += 100;
            pc.app.tick(pc.now, &LiveAll::default(), &pc.st);
            pc.app.render(&mut fb, &LiveAll::default(), &Device::default(), &pc.st);
        }
        let idle = pc.st.nor().reads - r1;
        println!("{k:?}: {n} reads, then {idle} in a second with no key");
        assert!(idle < 200, "{k:?}: {idle} flash reads in a second with no key: the GPS alone redraws the list (CHAN-29.2)");
        worst = worst.max(n);
    }
    assert!(matches!(pc.app.screen(), ferrite_app::Screen::Zones(_)), "on the zone list");
    assert!(worst < 9_000, "a step on the zone list took {worst} flash reads (CHAN-29.2)");
}
