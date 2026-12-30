//! The link at its limits on a radio with every store full: 512 zones, 4,000 channels, all the lists, the message
//! ring and the event log wrapped, a full heard list. Each request at its first, last and one-past-last record, with
//! counts and offsets at their ends, answers without reading the flash for long and leaves the session working, and so
//! does a bulk write under a scan or into a queue that has stopped.

use ferrite_app::chan::{channel, ChanWrite, ChannelStore, MAX_CHANNELS, NO_ZONE};
use ferrite_app::data::{Contact, Data, Event, Fix, Op, Pos, Src, Station, Sym, Waypoint, WpSrc, ZoneCfg};
use ferrite_app::ports::{Port, Ports};
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_app::term::Sink;
use ferrite_app::App;
use ferrite_core::link::{self as wire, msg, what, Status, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::msg::{Device, LiveAll};
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::text::Buf;
use std::sync::OnceLock;

/// The records the radio's other tasks keep: a callsign, a fix and a heard list of `STATIONS` with everything set.
struct Tasks;
const STATIONS: u16 = 64;

fn long<const N: usize>(tag: &str, n: u32) -> Buf<N> {
    let mut s = format!("{tag}{n:05} ");
    while s.len() < N {
        s.push((b'A' + (s.len() % 26) as u8) as char);
    }
    Buf::from(&s.as_bytes()[..N])
}

impl Data for Tasks {
    fn callsign(&self) -> Option<Buf<10>> {
        Some(Buf::from(b"VA7FER"))
    }
    fn fix(&self) -> Option<Fix> {
        Some(Fix { pos: Pos { lat: 454_000_000, lon: -757_000_000 }, three_d: true, alt_m: 70, speed_kmh: 0, heading: 0, hdop_x10: 9, used: 8, age_s: 1, utc_s: 0, phone: false, phone_send: false })
    }
    fn stations(&self) -> u16 {
        STATIONS
    }
    fn station(&self, i: u16) -> Option<Station> {
        (i < STATIONS).then(|| Station {
            call: long("V", i as u32),
            sym: Sym::Ht,
            pos: Some(Pos { lat: 454_252_000, lon: -756_901_000 }),
            ago_s: i as u32 * 60,
            via: long("VIA", i as u32),
            course: Some((359, 999)),
            alt_m: Some(-400),
            times: u16::MAX,
            comment: long("COMMENT", i as u32),
            msg: long("MSG", i as u32),
            msg_min: Some(1),
            msg_to: Default::default(),
            fx25: None,
            device: None,
            mic_e: 0,
        })
    }
}

type Store = FlashStore<SimFlash, Tasks>;

fn drain(s: &Store) {
    while let Some(j) = s.next_job() {
        assert!(block(s.run(j)));
    }
}

/// The flash sectors that hold something: number and bytes.
type Image = Vec<(u32, Vec<u8>)>;

/// What the full radio's flash holds. `zoned`: 512 zones with the channels spread over them, else none.
fn fill(zoned: bool) -> Image {
    let s: Store = FlashStore::mount(SimFlash::new(), Tasks);
    if zoned {
        for z in 0..512u32 {
            assert!(s.add_zone(long::<16>("ZN", z).as_bytes(), &ZoneCfg { shown: true, ..ZoneCfg::default() }));
        }
    }
    for n in 0..MAX_CHANNELS {
        assert!(s.apply(ChanWrite::Put { ch: channel(n, if zoned { n % 512 } else { NO_ZONE }, 43_000_000 + n as u32 * 250, "", DEFAULT_CFG), from: None }));
    }
    for n in 0..2032 {
        assert!(s.add_waypoint(&Waypoint { name: long("WP", n), pos: Pos { lat: n as i32, lon: 0 }, src: WpSrc::Link }));
    }
    s.set_deferred(true);
    for n in 0..1016u32 {
        let l = |k: u32| (b'A' + (k % 26) as u8) as char;
        let call = Buf::from(format!("VA7{}{}{}", l(n / 676), l(n / 26), l(n)).as_bytes());
        assert!(s.request(Op::SaveContact(Contact { call, name: long("CT", n) })));
        drain(&s);
    }
    s.set_deferred(false);
    let pos = Some(Pos { lat: 1, lon: 2 });
    for n in 0..6000 {
        assert!(s.log(&Event { part: 0, src: Src::Pocsag, ago_s: 0, freq: 14_439_000, slot: 1, unread: true, id: n, x: 1, y: 2, pos, name: long("NM", n), text: long("EV", n) }));
        assert!(s.message_in(n % 2 == 0, long::<10>("P", n).as_bytes(), long::<67>("MS", n).as_bytes(), 0));
    }
    let img = s.nor().image().to_vec();
    img.chunks(4096).enumerate().filter(|(_, c)| c.iter().any(|&b| b != 0xFF)).map(|(i, c)| (i as u32, c.to_vec())).collect()
}

struct Out {
    b: Vec<u8>,
    room: usize,
}

impl Sink for Out {
    fn room(&self) -> usize {
        self.room.saturating_sub(self.b.len())
    }
    fn put(&mut self, b: &[u8]) {
        assert!(b.len() <= self.room(), "{} bytes into {}", b.len(), self.room());
        self.b.extend_from_slice(b);
    }
}

struct Pc {
    app: App,
    st: Store,
    ports: Ports,
    out: [Out; 2],
    now: u32,
    seq: u8,
    dev: Device,
    live: LiveAll,
    /// The last answer's flash reads and bytes, and the most in one turn of the UI task.
    reads: u64,
    bytes: u64,
}

impl Pc {
    fn new(img: &[(u32, Vec<u8>)]) -> Self {
        let mut full = SimFlash::new().image().to_vec();
        for (i, c) in img {
            full[*i as usize * 4096..][..4096].copy_from_slice(c);
        }
        let st: Store = FlashStore::mount(SimFlash::from_image(&full), Tasks);
        let set: &'static mut Settings = Box::leak(Box::new(Settings { bt: true, ..Settings::DEFAULT }));
        let alert: &'static mut AlertInfo = Box::leak(Box::new(AlertInfo::NONE));
        let app = App::new(set, alert);
        st.mark_saved(&app);
        st.set_deferred(true);
        let out = || Out { b: Vec::new(), room: 1 << 16 };
        Pc { app, st, ports: Ports::new(), out: [out(), out()], now: 100_000, seq: 0, dev: Device { tx_built: true, ..Device::default() }, live: LiveAll::default(), reads: 0, bytes: 0 }
    }

    fn feed(&mut self, port: Port, b: &[u8]) {
        for &b in b {
            let to = self.ports.route(&self.app, port, b, self.now);
            self.ports.feed(&mut self.app, &self.st, &self.dev, &self.live, to, b, self.now);
        }
    }

    fn poll(&mut self) {
        let [c, b] = &mut self.out;
        self.ports.poll(&mut self.app, &self.st, &self.dev, &self.live, self.now, c, b);
        while let Some(w) = self.app.pop_write() {
            assert!(self.st.apply(w));
        }
    }

    fn send(&mut self, port: Port, ty: u8, p: &[u8]) {
        self.seq = self.seq.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, self.seq, p, &mut w).unwrap();
        self.feed(port, &[0]);
        self.feed(port, &w[..n]);
    }

    /// The frames out on `port` since the last look: type and payload.
    fn frames(&mut self, port: Port) -> Vec<(u8, u8, Vec<u8>)> {
        let b = std::mem::take(&mut self.out[port.i()].b);
        b.split(|&c| c == 0).filter(|f| !f.is_empty()).map(|f| {
            let mut f = f.to_vec();
            let f = wire::parse(&mut f).unwrap();
            (f.ty, f.seq, f.payload.to_vec())
        }).collect()
    }

    fn ask_on(&mut self, port: Port, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        self.send(port, ty, p);
        let seq = self.seq;
        (self.reads, self.bytes) = (0, 0);
        for _ in 0..2_000 {
            self.now += 10;
            let (r, b) = { let n = self.st.nor(); (n.reads, n.read_bytes) };
            self.poll();
            { let n = self.st.nor(); (self.reads, self.bytes) = (self.reads.max(n.reads - r), self.bytes.max(n.read_bytes - b)); }
            for (t, s, a) in self.frames(port) {
                if t == ty | wire::ANSWER && s == seq {
                    return (a[0], a[1..].to_vec());
                }
            }
            if let Some(j) = self.st.next_job() {
                assert!(block(self.st.run(j)));
            }
        }
        panic!("no answer to {ty:#04x} {p:?}");
    }

    fn ask(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        self.ask_on(Port::Cable, ty, p)
    }

    fn settle(&mut self) {
        while let Some(j) = self.st.next_job() {
            assert!(block(self.st.run(j)));
        }
    }
}

fn image(zoned: bool) -> &'static [(u32, Vec<u8>)] {
    static A: [OnceLock<Image>; 2] = [OnceLock::new(), OnceLock::new()];
    A[zoned as usize].get_or_init(|| fill(zoned))
}

fn many(w: u8, first: u16, count: u16) -> Vec<u8> {
    [&[w][..], &first.to_le_bytes(), &count.to_le_bytes()].concat()
}

/// The most flash reads one turn of the UI task may take for an answer (0.2 ms each: about 0.1 s with the keys dead).
const TURN: u64 = 500;

/// LINK-40, LINK-53: Console and Pocket read every channel's position as they connect. On a full radio with no
/// positions one answer looked at all 4,000 channels, 12,000 flash reads: keys and screen dead for over 2 s. Now an
/// answer passes over a part and says where to go on from, asked one by one or streamed, and all of it still comes.
#[test]
fn positions_of_a_full_radio_in_short_turns() {
    for zoned in [true, false] {
        let mut pc = Pc::new(image(zoned));
        for n in [700, 3999] {
            assert!(pc.st.apply(ChanWrite::Pos { num: n, pos: Some(Pos { lat: 1, lon: n as i32 }) }));
            pc.settle();
        }
        let (mut at, mut got, mut most) = (0, Vec::new(), 0);
        while at < MAX_CHANNELS {
            let (s, a) = pc.ask(msg::READ_MANY, &many(what::POSITION, at, MAX_CHANNELS - at));
            most = most.max(pc.reads);
            let next = u16::from_le_bytes([a[0], a[1]]);
            assert!(s == 0 && next > at, "{at} to {next}");
            at = next;
            got.extend(a[2..].chunks(11).map(|r| u16::from_le_bytes([r[0], r[1]])));
        }
        assert_eq!(got, [700, 3999]);
        assert!(most <= TURN, "{most} flash reads for one answer");

        // the same streamed (LINK-50): as the apps ask
        pc.send(Port::Cable, msg::STREAM, &[&[msg::READ_MANY][..], &many(what::POSITION, 0, MAX_CHANNELS)].concat());
        let (mut got, mut most, mut over) = (Vec::new(), 0, false);
        for _ in 0..500 {
            pc.now += 10;
            let r = pc.st.nor().reads;
            pc.poll();
            most = most.max(pc.st.nor().reads - r);
            for (t, _, a) in pc.frames(Port::Cable) {
                over |= t == msg::STREAM | wire::ANSWER;
                got.extend(a[3..].chunks(11).map(|r| u16::from_le_bytes([r[0], r[1]])));
            }
        }
        assert!(over && got == [700, 3999], "{over} {got:?}");
        assert!(most <= TURN, "{most} flash reads in one turn of a stream");
    }
}

/// LINK-40: a radio with channel 4000 only: one answer looked at each empty number before it, 4,000 flash reads. It is
/// still one answer (each is a round trip over Bluetooth), for a quarter of the reads.
#[test]
fn a_nearly_empty_radio_in_one_answer() {
    let mut pc = Pc::new(&[]);
    assert!(pc.st.apply(ChanWrite::Put { ch: channel(MAX_CHANNELS - 1, NO_ZONE, 14_652_000, "", DEFAULT_CFG), from: None }));
    pc.settle();
    for first in [0u16, 5] {
        let (s, a) = pc.ask(msg::READ_MANY, &many(what::CHANNEL, first, 65535));
        assert_eq!((s, &a[..4]), (0, &[0xA0, 0x0F, 0x9F, 0x0F][..]));
        assert!(pc.reads <= 1_100, "{} flash reads", pc.reads);
    }
}

/// LINK-68: `TUNE` to channel 4000 with 4,000 channels counted every channel before it, two reads each: 8,000 reads,
/// over a second and a half with the radio frozen for one tap in Pocket. The channel is still the right one.
#[test]
fn tune_to_the_last_channel() {
    for zoned in [true, false] {
        for n in [0u16, 1999, 2000, 2001, 3998, 3999] {
            let mut pc = Pc::new(image(zoned));
            let mut p = vec![0, 1];
            p.extend(n.to_le_bytes());
            assert_eq!(pc.ask(msg::TUNE, &p).0, 0, "channel {}", n + 1);
            let r = pc.reads;
            let c = pc.st.get(n).unwrap();
            assert_eq!(pc.app.slot_state(0).freq, c.rx, "zoned {zoned}: channel {}", n + 1);
            assert!(r <= 2 * TURN, "zoned {zoned}: {r} flash reads for channel {}", n + 1);
        }
        let mut pc = Pc::new(image(zoned));
        for n in [4000u16, 65535] {
            let mut p = vec![0, 1];
            p.extend(n.to_le_bytes());
            assert_ne!(pc.ask(msg::TUNE, &p).0, 0);
        }
        assert_eq!(pc.ask(msg::INFO, &[]).0, 0);
    }
}

/// LINK-39: which channels are held, asked before each channel an app saves: 3,760 flash reads an answer. Its map stays
/// exact, with holes in it and from a first index that isn't a multiple of 8.
#[test]
fn used_of_a_full_radio() {
    let mut pc = Pc::new(image(true));
    let holes = [0u16, 7, 8, 1879, 1880, 3998];
    for n in holes {
        assert!(pc.st.apply(ChanWrite::Delete(n)));
        pc.settle();
    }
    for past in [4001u16, 65535] {
        assert_ne!(pc.ask(msg::USED, &[&[what::CHANNEL][..], &past.to_le_bytes()].concat()).0, 0);
    }
    for start in [0u16, 3, 1880, 3995, 3999, 4000] {
        let mut at = start;
        loop {
            let (s, a) = pc.ask(msg::USED, &[&[what::CHANNEL][..], &at.to_le_bytes()].concat());
            assert_eq!(s, 0);
            assert!(pc.reads <= TURN, "{} flash reads for one answer", pc.reads);
            assert_eq!(u16::from_le_bytes([a[0], a[1]]), MAX_CHANNELS);
            let first = u16::from_le_bytes([a[2], a[3]]);
            let bits = (a.len() - 4) as u16 * 8;
            for i in 0..bits {
                let n = first + i;
                let on = a[4 + i as usize / 8] >> (i % 8) & 1 != 0;
                assert_eq!(on, n < MAX_CHANNELS && !holes.contains(&n), "channel {} asked from {at}", n + 1);
            }
            at = first.saturating_add(bits);
            if bits == 0 || at >= MAX_CHANNELS {
                break;
            }
        }
    }
}

/// LINK-3, LINK-39 to LINK-41: every request type with the shortest and the longest payload (240 bytes), of zeros, of
/// 0xFF, and with each record kind at its first, last and one-past-last number, counts 0 and 65535: an answer each time
/// (a refusal is right), no panic, the flash never read for long, and the next request works.
#[test]
fn every_request_at_its_limits_on_a_full_radio() {
    let mut pc = Pc::new(image(true));
    let mut worst = (0, String::new());
    // not here: the resets and rate changes, which hand over to the firmware (no answer from the session)
    let skip = [msg::REBOOT, msg::BAUD, msg::STREAM, msg::STOCK_RESTORE];
    for ty in (0..0x80u8).filter(|t| !skip.contains(t)) {
        let mut ps: Vec<Vec<u8>> = vec![vec![], vec![0], vec![0xFF], vec![0; MAX_PAYLOAD], vec![0xFF; MAX_PAYLOAD], vec![0; MAX_PAYLOAD - 1]];
        if matches!(ty, msg::READ | msg::READ_MANY | msg::USED | msg::WRITE | msg::WRITE_MANY | msg::DELETE) {
            for w in 0..=20u8 {
                for i in [0u16, 1, 15, 16, 511, 512, 1015, 1016, 2031, 2032, 3999, 4000, 65535] {
                    for t in [[0u8; 4], [0xFF; 4], [0, 0, 0xFF, 0xFF], [0xFF, 0xFF, 0, 0]] {
                        // `DELETE` of what is there is tried elsewhere
                        if ty != msg::DELETE {
                            ps.push([&[w][..], &i.to_le_bytes(), &t].concat());
                        }
                    }
                }
            }
        }
        for p in ps {
            let (_, a) = pc.ask(ty, &p);
            assert!(a.len() < MAX_PAYLOAD);
            if pc.reads > worst.0 {
                worst = (pc.reads, format!("{ty:#04x} {:?}", &p[..p.len().min(8)]));
            }
        }
        assert_eq!(pc.ask(msg::HELLO, &[wire::PROTOCOL]).0, 0, "after {ty:#04x}");
    }
    assert!(worst.0 <= TURN, "{worst:?}");
    // (a `WRITE_MANY` of zeros or of a record of no bytes deletes channels: LINK-41)
    assert!(pc.st.count() > MAX_CHANNELS - 60, "{}", pc.st.count());
}

/// Where a channel's record on the link has its receive frequency.
const RX: usize = 4;

/// LINK-9, LINK-41, LINK-46: all 4,000 channels written again in bulk while a slot scans them, the Live View is on and
/// its port holds one frame at a time: every record arrives, once, and the radio is on a channel that exists after.
#[test]
fn bulk_write_under_a_scan_with_the_live_view_on() {
    let mut pc = Pc::new(image(false));
    pc.out[0].room = MAX_WIRE;
    pc.out[1].room = MAX_WIRE;
    let tune = |op: u8, v: &[u8]| [&[0, op][..], v].concat();
    assert_eq!(pc.ask(msg::TUNE, &tune(1, &100u16.to_le_bytes())).0, 0);
    assert_eq!(pc.ask(msg::TUNE, &tune(5, &[1])).0, 0);
    assert_eq!(pc.ask_on(Port::Bt, msg::HELLO, &[wire::PROTOCOL]).0, 0);
    assert_eq!(pc.ask_on(Port::Bt, msg::SUBSCRIBE, &[0xFF, 0]).0, 0);
    let (_, a) = pc.ask(msg::READ_MANY, &many(what::CHANNEL, 0, 1));
    let rec = a[5..5 + a[4] as usize].to_vec();
    assert_eq!(pc.ask(msg::BEGIN, &MAX_CHANNELS.to_le_bytes()).0, 0);
    let per = (MAX_PAYLOAD - 1) / (3 + rec.len());
    let (mut n, mut tries) = (0u16, 0);
    while n < MAX_CHANNELS {
        let mut p = vec![what::CHANNEL];
        for k in n..(n + per as u16).min(MAX_CHANNELS) {
            let mut r = rec.clone();
            r[RX..RX + 4].copy_from_slice(&(14_400_000u32 + k as u32 * 100).to_le_bytes());
            r[..2].copy_from_slice(&k.to_le_bytes());
            p.extend(k.to_le_bytes());
            p.push(r.len() as u8);
            p.extend(r);
        }
        let (s, a) = pc.ask(msg::WRITE_MANY, &p);
        assert!(s == 0 || s == Status::Busy as u8, "{s} at {n}: {}", String::from_utf8_lossy(&a));
        n += a[0] as u16;
        tries += 1;
        assert!(tries < 20_000);
        // the Live View's client reads one time in eight
        if tries % 8 == 0 {
            pc.out[1].b.clear();
        }
        pc.app.tick(pc.now, &pc.live, &pc.st);
    }
    assert_eq!(pc.ask(msg::END, &[]).0, 0);
    pc.settle();
    assert_eq!(pc.st.count(), MAX_CHANNELS);
    for k in 0..MAX_CHANNELS {
        assert_eq!(pc.st.get(k).unwrap().rx, 14_400_000 + k as u32 * 100, "channel {}", k + 1);
    }
    pc.app.tick(pc.now + 5_000, &pc.live, &pc.st);
    pc.poll();
}

/// LINK-28, LINK-38.1: a store that never gets to its queue (its task stuck behind a long erase): the writes are told
/// `busy`, reads too, nothing hangs, and once the queue moves the same records go in.
#[test]
fn a_write_queue_that_never_drains() {
    let mut pc = Pc::new(image(false));
    let (_, a) = pc.ask(msg::READ_MANY, &many(what::CHANNEL, 0, 1));
    let rec = a[5..5 + a[4] as usize].to_vec();
    let mut busy = 0;
    for n in 0..40u16 {
        let mut r = rec.clone();
        r[RX..RX + 4].copy_from_slice(&(14_500_000u32 + n as u32 * 100).to_le_bytes());
        r[..2].copy_from_slice(&(n * 90).to_le_bytes());
        let p = [&[what::CHANNEL][..], &(n * 90).to_le_bytes(), &[r.len() as u8], &r].concat();
        pc.send(Port::Cable, msg::WRITE_MANY, &p);
        let mut got = None;
        for _ in 0..300 {
            pc.now += 10;
            pc.poll();
            if let Some(f) = pc.frames(Port::Cable).pop() {
                got = Some(f.2[0]);
                break;
            }
        }
        match got {
            Some(0) => {}
            Some(s) if s == Status::Busy as u8 => busy += 1,
            // the frame was taken and its record waits for room: the port is held, not lost
            None => break,
            s => panic!("{s:?}"),
        }
    }
    pc.settle();
    for _ in 0..50 {
        pc.now += 10;
        pc.poll();
        pc.settle();
    }
    pc.frames(Port::Cable);
    assert!(busy > 0);
    assert_eq!(pc.ask(msg::INFO, &[]).0, 0, "the port answers again");
    assert_eq!(pc.st.get(0).unwrap().rx, 14_500_000);
}

/// LINK-46: the Live View's first full state on a full radio, in short turns.
#[test]
fn live_views_first_state() {
    let mut pc = Pc::new(image(true));
    assert_eq!(pc.ask(msg::SUBSCRIBE, &[0xFF, 0]).0, 0);
    let (mut most, mut events) = (0, 0);
    for _ in 0..200 {
        pc.now += 10;
        let r = pc.st.nor().reads;
        pc.poll();
        most = most.max(pc.st.nor().reads - r);
        events += pc.frames(Port::Cable).len();
    }
    assert!(events > 0);
    assert!(most <= TURN, "{most}");
}
