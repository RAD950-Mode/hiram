//! Everything received, logged or stored that isn't a channel, filled to its limit and past it on the radio's own
//! records (the flash store on a simulated chip, its `extra` the APRS task's [`RadioData`]), then used as an operator
//! would: each key, tick, draw and readback is counted in flash reads. A read is about 0.2 ms with the keys waiting, and
//! the watchdog restarts the radio after 4.4 s without the main loop (SAFE-8).

#[path = "../../../fuzz/src/aprs_screen.rs"]
#[allow(clippy::duplicate_mod)]
mod aprs_screen;

use aprs_screen::frame;
use ferrite_app::aprs_live::FRAME_MAX;
use ferrite_app::data::{Contact, Data, Event, Op, Pos, Src, Waypoint, WpSrc};
use ferrite_app::radio_data::RadioData;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::screens::nav::Dest;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, GpsFix, GpsState, LiveAll};
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::text::Buf;

type Store = FlashStore<SimFlash, RadioData>;

/// The longest text of an event, every character code in turn (`k` picks where it starts).
fn codes<const N: usize>(k: usize) -> Buf<N> {
    let mut b = Buf::new();
    for i in 0..N {
        b.push(&[(k * N + i) as u8]);
    }
    b
}

struct R {
    app: App,
    st: Store,
    fb: FrameBuffer,
    t: u32,
    live: LiveAll,
    dev: Device,
    /// The GPS running: a new fix each second, the position moving.
    gps: bool,
    lat: i32,
    /// The most reads of one key, tick, draw or readback since [`R::judge`], and what it was.
    worst: Vec<(u64, String)>,
}

fn mount(f: SimFlash) -> Store {
    let s = FlashStore::mount(f, RadioData::new());
    s.set_deferred(true);
    s
}

impl R {
    fn new() -> R {
        Self::on(SimFlash::new())
    }

    fn on(f: SimFlash) -> R {
        let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
        let alert: &'static mut AlertInfo = Box::leak(Box::new(AlertInfo::NONE));
        let mut app = App::new(set, alert);
        let st = mount(f);
        let s = app.settings_mut();
        s.set_callsign(b"VE7ABC");
        s.aprs_mode = true;
        s.backlight = 0;
        let call = app.aprs_call();
        st.extra.set_callsign(call.as_bytes());
        let mut r = R { app, st, fb: FrameBuffer::new(), t: 1000, live: Default::default(), dev: Default::default(), gps: false, lat: 492_000_000, worst: Vec::new() };
        r.st.heard_rows(ferrite_app::aprs::HEARD_MAX as usize, &mut |s, seq| r.st.extra.aprs.restore(&s, seq, 1));
        r.dev.clock_min = Some(14 * 60);
        // as the UI task counts them at power on (INBOX-3.1, DEC-22)
        let (mut new, mut log, mut pages) = (0, 0, 0);
        r.st.message_heads(&mut |_, m| {
            new += m.unread as u16;
            true
        });
        for e in (0..r.st.events()).filter_map(|i| r.st.event_head(i)).filter(|e| e.unread) {
            log += 1;
            pages += (e.src == Src::Pocsag) as u16;
        }
        r.app.set_inbox(new, log);
        r.app.set_pages_unread(pages);
        r.wait(300);
        r.worst.clear();
        r
    }

    fn cycle(self) -> R {
        let (f, _) = self.st.into_parts();
        let mut f = f;
        f.power_on();
        Self::on(f)
    }

    fn storage(&mut self) {
        for _ in 0..2 {
            while let Some(j) = self.st.next_job() {
                let _ = block(self.st.run(j));
            }
            self.st.autosave(self.t, &self.app);
        }
        while let Some(j) = self.st.next_job() {
            let _ = block(self.st.run(j));
        }
    }

    /// `f` counted, noted as `what` on the screen it leaves.
    fn count<T>(&mut self, what: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        let r0 = self.st.nor().reads;
        let x = f(self);
        let n = self.st.nor().reads - r0;
        if n > 0 {
            let s = ferrite_app::uistate::id(self.app.screen());
            self.worst.push((n, format!("{what} ({s})")));
        }
        x
    }

    fn gps_now(&mut self) {
        if self.gps {
            self.lat += 1_000;
            let g = GpsFix { on: true, fix: 3, used: 9, view: 12, lat: self.lat, lon: -1_231_000_000, alt_dm: 700, speed_kn10: 270, course10: 905, hdop10: 9, unix: 1_798_500_000 + self.t / 1000, at_ms: self.t };
            self.st.extra.set_gps(&g, self.t);
            self.dev.gps = GpsState::Fix;
        }
    }

    fn step(&mut self) {
        self.t += 100;
        if self.t.is_multiple_of(1000) {
            self.gps_now();
            self.aprs_tick();
        }
        self.count("tick", |r| r.app.tick(r.t, &r.live, &r.st));
        while self.app.pop_cmd().is_some() {}
        self.count("draw", |r| r.app.render(&mut r.fb, &r.live, &r.dev, &r.st));
        self.storage();
    }

    fn wait(&mut self, ms: u32) {
        for _ in 0..ms / 100 {
            self.step();
        }
    }

    fn key(&mut self, k: Key) {
        self.count(&format!("{k:?}"), |r| {
            r.app.key_down(k, r.t, &r.st);
            r.app.key_up(k, r.t + 50, &r.st);
        });
        self.step();
    }

    fn hold(&mut self, k: Key) {
        self.count(&format!("{k:?} down"), |r| r.app.key_down(k, r.t, &r.st));
        self.wait(1000);
        self.count(&format!("{k:?} up"), |r| r.app.key_up(k, r.t, &r.st));
        self.step();
    }

    fn knob(&mut self, d: i8) {
        self.count(&format!("knob {d}"), |r| r.app.knob(d, r.t, &r.st));
        self.step();
    }

    fn open(&mut self, d: Dest) {
        self.count("open", |r| r.app.open(d));
        self.step();
    }

    /// The readback's lines, one description of the screen (LINK-47).
    fn read(&mut self) -> Vec<String> {
        self.count("readback", |r| {
            let mut l = ferrite_app::term::cmd::Line::new();
            let mut v = Vec::new();
            ferrite_app::uistate::each_line(&mut r.app, &r.st, &r.dev, &r.live, false, &mut l, &mut |x| v.push(String::from_utf8_lossy(x).into_owned()));
            v
        })
    }

    fn worst(&mut self) -> (u64, String) {
        let mut w = std::mem::take(&mut self.worst);
        w.sort_by_key(|x| std::cmp::Reverse(x.0));
        w.into_iter().next().unwrap_or_default()
    }

    /// A line heard by the APRS task (`firmware/src/tasks/aprs.rs`).
    fn heard(&mut self, tnc2: &[u8]) {
        let f = frame(tnc2).unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(tnc2)));
        self.heard_raw(&f);
    }

    fn heard_raw(&mut self, f: &[u8]) {
        let me = self.app.aprs_call();
        let rx = self.st.extra.aprs.receive(f, self.t / 1000, me.as_bytes(), &self.st.aprs_cfg());
        if let Some(s) = self.st.station(0).filter(|_| rx.row) {
            self.st.heard_row(&s);
        }
        if let Some((from, text)) = rx.inbound.filter(|(f, t)| !self.st.message_heard(f.as_bytes(), rx.inbound_id.as_bytes(), t.as_bytes())) {
            self.app.notify_message(from.as_bytes(), text.as_bytes());
            assert!(self.st.message_to_us(from.as_bytes(), text.as_bytes(), rx.inbound_id.as_bytes(), rx.inbound_to.as_bytes()));
            let name = Buf::from(from.as_bytes());
            assert!(self.st.log(&Event { name, text: Buf::from(text.as_bytes()), ..ev(Src::Aprs) }));
        }
        if let Some((peer, text, s)) = rx.state {
            self.st.message_state(peer.as_bytes(), text.as_bytes(), s);
        }
        self.st.extra.changed();
        self.storage();
    }

    fn aprs_tick(&mut self) {
        let me = self.app.aprs_call();
        let cfg = self.st.aprs_cfg();
        let mut out = [0u8; FRAME_MAX];
        let t = self.st.extra.aprs.tick(self.t / 1000, self.app.aprs_sending(), true, me.as_bytes(), self.st.fix(), &cfg, &mut out);
        for (peer, text, s) in t.states.into_iter().flatten() {
            self.st.message_state(peer.as_bytes(), text.as_bytes(), s);
        }
        if t.changed {
            self.st.extra.changed();
        }
        self.storage();
    }

    fn log(&mut self, e: &Event) {
        assert!(self.st.log(e));
        self.storage();
    }
}

fn ev(src: Src) -> Event {
    Event { part: 0, src, ago_s: 0, freq: 14_439_000, slot: 2, unread: true, id: 0, x: 0, y: 0, pos: None, name: Buf::new(), text: Buf::new() }
}

/// 50 stations heard with 9-character calls, long comments and positions, every one in the stored ring; then the ring
/// wrapped by hearing them again and again.
fn fill_heard(r: &mut R, laps: u32) {
    for k in 0..laps {
        for i in 0..50u32 {
            let lat = 4900 + i;
            r.heard(format!("VE7{}{}{}-15>APRS,VE7RAB-15*,WIDE2-1:!{lat}.21N/123{:02}.85W>359/999/A=999999{k:04} the longest comment that a tracker sends out", (b'A' + (i / 26) as u8) as char, (b'A' + (i % 26) as u8) as char, 'Z', i).as_bytes());
        }
        r.t += 31 * 60_000;
    }
}

fn fill_contacts(r: &mut R) {
    for i in 0..1016u32 {
        // (the first 50 aren't stations heard: they come after every one of these)
        let c = Contact { call: Buf::from(format!("VA{}{}{}{}-15", i / 676, (b'A' + (i / 26 % 26) as u8) as char, (b'A' + (i % 26) as u8) as char, 'X').as_bytes()), name: Buf::from(format!("Name {i:04}XY").as_bytes()) };
        assert!(r.st.request(Op::SaveContact(c)));
        r.storage();
    }
    assert_eq!(r.st.contacts(), 1016);
}

fn fill_waypoints(r: &mut R) {
    for i in 0..2032 {
        assert!(r.st.add_waypoint(&wp(i)));
        r.storage();
    }
    assert_eq!(r.st.waypoints(), 2032);
}

fn wp(i: i32) -> Waypoint {
    Waypoint { name: Buf::from(format!("Waypoint WWW{i:04}").as_bytes()), pos: Pos { lat: 490_000_000 + i * 10_000, lon: -1_230_000_000 }, src: WpSrc::Link }
}

/// Events of every source with the longest text; one DSC call among them, the oldest but forty.
fn fill_log(r: &mut R, n: u32) {
    for i in 0..n {
        let e = match i % 4 {
            _ if i == n - 950 => Event { id: 316_012_345, x: 3, name: codes(3), text: codes(1), ..ev(Src::Dsc) },
            0 => Event { id: i + 1, x: 1200, y: 3, text: codes(i as usize), ..ev(Src::Pocsag) },
            1 => Event { id: 999_999_999, x: 359, y: 1023, name: codes(i as usize), pos: Some(Pos { lat: 900_000_000, lon: 1_800_000_000 }), ..ev(Src::Ais) },
            2 => Event { text: Buf::from(&b"ZCZC-WXR-TOR-039173-039051-139069-139069-139069-139069-139069+99"[..]), ..ev(Src::Same) },
            _ => Event { name: codes(i as usize), text: codes(i as usize), ..ev(Src::Aprs) },
        };
        r.log(&e);
    }
}

/// 520 messages from as many stations as there is room for in the ring (496), all to us and unread, the longest texts.
fn fill_messages(r: &mut R, n: u32) {
    for i in 0..n {
        let call = format!("VE{}{}{}Z-15", i / 676 % 10, (b'A' + (i / 26 % 26) as u8) as char, (b'A' + (i % 26) as u8) as char);
        let text = format!("{i:04} the longest message APRS carries is sixty-seven characters long!");
        r.app.notify_message(call.as_bytes(), text.as_bytes());
        assert!(r.st.message_to_us(call.as_bytes(), &text.as_bytes()[..67], b"99999", b"VE7ABC-15"));
        r.storage();
    }
}


fn sat(k: u32) -> ferrite_core::sat::Sat {
    use ferrite_core::sat::{Elements, Kind, Sat, Status, Transponder, TPS};
    let up = Transponder { up: 14_585_000, down: 43_679_500, tone: 670, arm: 744, kind: Kind::Voice };
    let mut name = [b'W'; 16];
    name[14..].copy_from_slice(&[b'0' + (k / 10) as u8, b'0' + (k % 10) as u8]);
    let el = Elements { epoch: 1_798_400_000, incl: 645_527_000, ecc: 68_979, raan: k * 100_000_000, n: 1_483_296_838 + k * 1_000_000, ..Default::default() };
    Sat { id: 90_000 + k, name, status: Status::Active, el, tps: [up; TPS], ntp: TPS as u8, flags: 0 }
}

fn fill_sats(r: &mut R) {
    for k in 0..32 {
        assert!(r.st.sat_stage(&sat(k)));
        assert!(r.st.request(Op::PutSat(k as u8)));
        r.storage();
    }
    assert_eq!(r.st.sat_places(), u32::MAX);
}

/// Everything full, and a power cycle: 1,016 contacts, 2,032 waypoints, 50 stations, the event log, the messages and the
/// heard ring wrapped, 32 satellites.
fn full() -> R {
    let mut r = R::new();
    fill_contacts(&mut r);
    fill_waypoints(&mut r);
    fill_sats(&mut r);
    fill_heard(&mut r, 11);
    fill_log(&mut r, 1023);
    fill_messages(&mut r, 520);
    let mut r = r.cycle();
    r.gps = true;
    r.wait(1000);
    r
}

const SCREENS: [Dest; 20] = [
    Dest::EventLog, Dest::Pages, Dest::AprsHeard, Dest::AprsSent, Dest::AprsTraffic, Dest::Map, Dest::AprsMessages, Dest::Compose, Dest::Contacts, Dest::QuickMessages, Dest::Waypoints,
    Dest::WaypointGo, Dest::GpsPosition, Dest::Satellites, Dest::Sstv, Dest::Acars, Dest::HfMode, Dest::HfRecent, Dest::Status, Dest::SkipList,
];

/// SAFE-8, INBOX-6.2, APRS-61.1, GPS-10, APRS-37: every one of these screens with the store full, opened, stepped
/// through, scrolled past both ends, its first item opened, drawn and read back: no key, tick, draw or readback reads the
/// flash for long.
#[test]
fn every_screen_with_the_store_full() {
    let mut r = full();
    for d in SCREENS {
        for _ in 0..6 {
            r.key(Key::Exit);
        }
        r.worst.clear();
        r.open(d);
        let at = ferrite_app::uistate::id(r.app.screen());
        let toast = r.read().into_iter().find(|l| l.starts_with("toast")).unwrap_or_default();
        r.wait(2000);
        for k in [Key::Up, Key::Up, Key::Down, Key::Down, Key::Down, Key::Right, Key::Left, Key::Left, Key::Menu, Key::Down, Key::Up, Key::Exit] {
            r.key(k);
            r.read();
        }
        for d in [40, -40, 7, -100] {
            r.knob(d);
            r.read();
        }
        r.hold(Key::Menu);
        r.read();
        let (n, what) = r.worst();
        println!("{d:?} ({at} {toast}): {n} {what}");
        assert!(n < 2_600, "{n} reads: {what}");
    }
}

/// INBOX-9, INBOX-6.2, SAFE-8: the event log full, filtered to a source with one entry near its end, or with none: a
/// key or a draw goes over the log's heads once, and a screen where nothing changes reads next to nothing. (It went over
/// them six times a draw, and with no entry once at every turn of the main loop: about 60 ms each time.)
#[test]
fn a_filtered_log_is_gone_over_once() {
    let mut r = R::new();
    fill_log(&mut r, 1023);
    r.open(Dest::EventLog);
    let n = r.st.events() as u64;
    for (src, there) in [("DSC", true), ("DTMF", false)] {
        while !r.read().iter().any(|l| l.contains(src)) && r.t < 400_000 {
            r.key(Key::Right);
        }
        r.worst.clear();
        for k in [Key::Down, Key::Up] {
            r.key(k);
        }
        r.knob(20);
        let (key, what) = r.worst();
        r.wait(2000);
        let idle = r.worst();
        println!("{src}: {key} {what}, idle {idle:?}");
        assert!(key <= n + 60, "{src} (stored: {there}): {key} reads, {what}");
        assert!(idle.0 <= 4, "{src}: nothing changes and {idle:?}");
    }
}

/// APRS-40, APRS-38: the contacts and the address book with 1,016 saved and 50 stations heard: a row finds its station
/// in RAM, not in each station's stored row.
#[test]
fn contacts_find_their_stations_in_ram() {
    let mut r = full();
    r.open(Dest::Contacts);
    r.read();
    r.knob(-3);
    let w = r.worst();
    assert!(w.0 <= 60, "{w:?}");
    r.st.request(Op::Draft(Default::default()));
    r.open(Dest::Compose);
    r.knob(-3);
    let lines = r.read();
    assert!(lines.iter().any(|l| l.starts_with("book")), "{lines:?}");
    let w = r.worst();
    println!("{w:?}");
    assert!(w.0 <= 1_000, "{w:?}");
}

/// APRS-61.1, DEC-22: Messages opened with 496 stations' messages and pages older than all of them.
#[test]
fn messages_from_496_stations_open() {
    let mut r = full();
    r.open(Dest::AprsMessages);
    let l = r.read();
    let w = r.worst();
    println!("{w:?} {:?}", l.iter().find(|x| x.starts_with("chat")));
    assert!(l.iter().any(|x| x.contains("stations=")), "{l:?}");
    assert!(w.0 <= 2_600, "{w:?}");
}

/// GPS-16, APRS-3: a station's altitude as high as a compressed report carries (1.002 to the 8,280th feet, about 4,670
/// km) and as Mic-E does (733 km), in feet: the feet, not an overflow (a restart in a checked build, a negative altitude
/// on the radio).
#[test]
fn the_highest_altitudes_in_feet() {
    let mut r = R::new();
    r.app.settings_mut().units = 1;
    // compressed, GGA source (the type byte's bits 3-4: 10), cs = "{{"
    r.heard(b"VE7HI-9>APRS:!/5L!!<*e7O{{1High");
    r.open(Dest::AprsHeard);
    r.key(Key::Menu);
    let m = r.st.station(0).unwrap();
    let l = r.read().join("\n");
    println!("{:?} {l}", m.alt_m);
    assert!(m.alt_m.unwrap() > 4_000_000);
    r.heard(b"VE7MI-9>T7SVWP:`2(\x1cl \x1c>/{{{}");
    r.knob(-1);
    r.key(Key::Exit);
    r.key(Key::Menu);
    println!("{:?}", r.st.station(0).unwrap().alt_m);
}

/// GPS-10, GPS-11: with 2,032 waypoints, # says the list is full, not that there is no GPS fix.
#[test]
fn a_full_waypoint_list_says_so() {
    let mut r = full();
    r.open(Dest::Waypoints);
    r.key(Key::Hash);
    let l = r.read();
    let t = l.iter().find(|x| x.starts_with("toast")).cloned().unwrap_or_default();
    assert!(!t.contains("No GPS fix") && t.contains("2032 waypoints"), "{t}");
    assert_eq!(r.st.waypoints(), 2032);
}

/// INBOX-3.1: a message or page never read that the full ring has dropped doesn't stay in the envelope's count for ever:
/// opening Messages puts the count right.
#[test]
fn dropped_unread_messages_leave_the_count() {
    let mut r = R::new();
    fill_messages(&mut r, 3);
    for i in 0..520 {
        assert!(r.st.message_in(false, b"VE7XYZ", format!("sent {i}").as_bytes(), 0));
        r.storage();
    }
    r.log(&Event { id: 7, text: Buf::from(b"Page"), ..ev(Src::Pocsag) });
    r.app.set_pages_unread(1);
    for _ in 0..1000 {
        r.log(&Event { unread: false, ..ev(Src::Aprs) });
    }
    assert_eq!(r.app.badge(), 4);
    r.open(Dest::AprsMessages);
    assert_eq!(r.app.badge(), 0, "nothing unread is stored");
}

/// Any keys, any of these screens, everything full, packets, pages and power cycles in between: nothing panics, and no
/// key, tick, draw or readback reads the flash for long.
#[test]
fn any_keys_with_the_store_full() {
    let mut x = 0x1234_5678_9ABC_DEF1u64;
    let mut below = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) % n
    };
    let keys = [Key::Up, Key::Down, Key::Left, Key::Right, Key::Menu, Key::Menu, Key::Exit, Key::Hash, Key::Star, Key::Digit(1), Key::Digit(5), Key::Digit(0)];
    let laps: u64 = std::env::var("LAPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for _ in 0..laps {
        let mut r = full();
        for i in 0..1500 {
            match below(12) {
                0 => r.open(SCREENS[below(20) as usize]),
                1..=6 => r.key(keys[below(12) as usize]),
                7 => r.hold(keys[below(12) as usize]),
                8 => r.knob([1, -1, 60, -60][below(4) as usize]),
                9 => {
                    let n = below(1000);
                    r.heard(format!("VE7{}{}Z-9>APRS::VE7ABC   :message {n}{{{n}", (b'A' + below(26) as u8) as char, (b'A' + below(4) as u8) as char).as_bytes());
                }
                10 => {
                    r.app.settings_mut().units = below(3) as u8;
                    let e = Event { id: below(2_000_000) as u32, text: codes(i), ..ev([Src::Pocsag, Src::Ais, Src::Dsc][below(3) as usize]) };
                    r.log(&e);
                }
                _ if below(20) == 0 => r = r.cycle(),
                _ => {
                    r.lat = [900_000_000, -900_000_000, 0, 492_000_000][below(4) as usize] - 1_000;
                    r.wait(1000);
                }
            }
            r.gps = true;
            r.read();
            let (n, what) = r.worst();
            // (a jump to another place goes over the 4,000 channels' positions once, stored or not: not this file's)
            assert!(n < if what.starts_with("tick") { 4_100 } else { 2_800 }, "{n} reads: {what}");
        }
    }
}

/// APRS-6.6, INBOX-7.1: the same text twice from one station, both unread: the card's OK reads the newest, found
/// first, not the oldest after a read of all 496 messages.
#[test]
fn the_card_reads_the_newest_of_two() {
    let mut r = R::new();
    fill_messages(&mut r, 520);
    r.app.settings_mut().msg_card = true;
    for _ in 0..2 {
        r.app.notify_message(b"VE7TWO-9", b"Where are you?");
        assert!(r.st.message_to_us(b"VE7TWO-9", b"Where are you?", b"", b"VE7ABC"));
        r.storage();
    }
    r.wait(300);
    r.worst.clear();
    r.key(Key::Menu);
    let unread = |r: &R, i| r.st.message(i).unwrap().state == ferrite_app::data::MsgState::Unread;
    assert!(!unread(&r, 0) && unread(&r, 1), "the newest is read");
    let w = r.worst();
    assert!(w.0 <= 300, "{w:?}");
}

/// APRS-3, GPS-16, APRS-59: stations and waypoints at the poles, on the date line, at 0/0 and opposite us, at 36 knots'
/// most and 360 degrees, in every unit, from every such place: the lists, pages, map, Go to and position draw and read
/// back.
#[test]
fn the_ends_of_the_earth() {
    let spots = ["9000.00N/00000.00E", "9000.00S/18000.00W", "0000.00N/18000.00E", "0000.00N/18000.00W", "0000.00N/00000.00E", "4912.00S/05654.00E", "8959.99N/17959.99E"];
    let mut r = R::new();
    for (i, s) in spots.iter().enumerate() {
        let (lat, lon) = s.split_once('/').unwrap();
        r.heard(format!("VE7A{i}Z-9>APRS:!{lat}/{lon}>360/999/A=999999far").as_bytes());
    }
    for (i, (lat, lon)) in [(900_000_000, 0), (-900_000_000, 1_800_000_000), (0, -1_800_000_000), (0, 0), (-492_000_000, 569_000_000)].into_iter().enumerate() {
        assert!(r.st.add_waypoint(&Waypoint { pos: Pos { lat, lon }, ..wp(i as i32) }));
        r.storage();
    }
    r.gps = true;
    for units in 0..3 {
        r.app.settings_mut().units = units;
        for lat in [899_990_000, -900_000_000, -2_000, 492_000_000] {
            r.lat = lat;
            r.wait(1000);
            for d in [Dest::AprsHeard, Dest::Map, Dest::Waypoints, Dest::GpsPosition] {
                r.open(d);
                for _ in 0..8 {
                    r.key(Key::Menu);
                    r.read();
                    r.key(Key::Exit);
                    r.knob(1);
                    r.read();
                }
                for _ in 0..4 {
                    r.key(Key::Exit);
                }
            }
        }
    }
}

/// APRS-13.3, APRS-13.6: four messages being tried, the fifth refused; one from every station we write to and one more
/// arrive meanwhile, all are kept, and the tries end in "failed" with room again.
#[test]
fn a_full_send_queue_and_messages_coming_in() {
    let mut r = R::new();
    let text = [b'W'; 67];
    let send = |r: &mut R, i: usize| {
        let to = Buf::from(format!("VE7TO{}-15", (b'A' + i as u8) as char).as_bytes());
        r.st.request(Op::Draft(ferrite_app::data::Draft { to, text: Buf::from(&text[..]) }));
        r.storage();
        let ok = r.st.request(Op::Send);
        r.storage();
        ok
    };
    for i in 0..4 {
        assert!(send(&mut r, i), "{i}");
    }
    assert!(!r.st.send_room());
    send(&mut r, 4);
    assert_eq!(r.st.messages(), 4, "the fifth isn't kept as one being sent");
    for i in 0..200 {
        r.heard(format!("VE7TOB-15>APRS::VE7ABC   :{:<63}{i:04}{{{i}", "W".repeat(63)).as_bytes());
        r.wait(1000);
    }
    assert_eq!(r.st.messages(), 204);
    for _ in 0..40 {
        r.t += 30_000;
        r.wait(1000);
    }
    assert!(r.st.send_room(), "every try is over");
    let mut r = r.cycle();
    assert_eq!((r.st.messages(), r.app.badge()), (204, 200));
    r.open(Dest::AprsMessages);
    r.key(Key::Menu);
    r.read();
    assert_eq!(r.app.badge(), 0, "the conversation's are read");
}

/// INBOX-6, INBOX-6.1, APRS-46: the event log and the messages with their rings exactly full, one short, one past, and
/// about a sector's edge, on the first lap and later: after a power cycle the newest is first, none is missing or read
/// twice, and the next one is stored.
#[test]
fn rings_at_their_edges_survive_a_power_cycle() {
    for n in [30u32, 31, 32, 960, 961, 962, 991, 992, 993, 1022, 1023, 1024, 1983, 1984, 1985] {
        let mut r = R::new();
        for i in 0..n {
            r.log(&Event { id: i, ..ev(Src::Pocsag) });
        }
        let m = n / 2;
        for i in 0..m {
            assert!(r.st.message_to_us(b"VE7XYZ", format!("m{i}").as_bytes(), b"", b"VE7ABC"));
            r.storage();
        }
        let mut r = r.cycle();
        let check = |r: &R, n: u32, m: u32| {
            let (e, k) = (r.st.events() as u32, r.st.messages() as u32);
            assert!(e == n.min(e) && e >= n.min(961), "{n}: {e} events");
            assert!(k >= m.min(465) && k <= m, "{m}: {k} messages");
            for i in 0..e {
                assert_eq!(r.st.event(i as u16).unwrap().id, n - 1 - i, "of {n}, {i}");
            }
            for i in 0..k {
                assert_eq!(r.st.message(i as u16).unwrap().text.as_bytes(), format!("m{}", m - 1 - i).as_bytes(), "of {m}, {i}");
            }
            assert!(r.st.event(e as u16).is_none() && r.st.message(k as u16).is_none());
        };
        check(&r, n, m);
        r.log(&Event { id: n, ..ev(Src::Pocsag) });
        assert!(r.st.message_to_us(b"VE7XYZ", format!("m{m}").as_bytes(), b"", b"VE7ABC"));
        r.storage();
        check(&r.cycle(), n + 1, m + 1);
    }
}

/// INBOX-6 (flash wear): 1,000 events, 1,000 messages and 1,000 heard rows on full rings erase one sector for each 31,
/// and nothing else.
#[test]
fn a_thousand_records_erase_a_sector_each_31() {
    let mut r = R::new();
    fill_log(&mut r, 1023);
    let count = |r: &mut R, what: &str, f: &mut dyn FnMut(&mut R, u32)| {
        let sum = |r: &R| r.st.nor().erases.iter().map(|&x| x as u64).sum::<u64>();
        let before = sum(r);
        for i in 0..1000 {
            f(r, i);
        }
        let n = sum(r) - before;
        println!("{what}: {n} erases");
        assert!(n <= 1000 / 31 + 2, "{what}: {n}");
    };
    count(&mut r, "events", &mut |r, i| r.log(&Event { id: i, ..ev(Src::Pocsag) }));
    count(&mut r, "messages", &mut |r, i| {
        assert!(r.st.message_to_us(b"VE7XYZ", format!("m{i}").as_bytes(), b"", b"VE7ABC"));
        r.storage();
    });
    count(&mut r, "heard", &mut |r, i| {
        r.t += 31 * 60_000;
        r.heard(format!("VE7A{}Z-9>APRS:!4900.00N/12300.00W>{i}", (b'A' + (i % 26) as u8) as char).as_bytes());
    });
}

/// INBOX-8, DEC-22: the oldest page open while 40 more come in and push it out, and the log cleared with one open:
/// nothing stops, and the page stays one that is there or says it's gone.
#[test]
fn an_open_page_pushed_out() {
    let mut r = R::new();
    fill_log(&mut r, 1023);
    r.open(Dest::EventLog);
    r.knob(-1);
    r.key(Key::Menu);
    assert!(r.read().iter().any(|l| l.contains("Log")));
    for i in 0..40 {
        r.log(&Event { id: i, ..ev(Src::Pocsag) });
        r.step();
        r.read();
    }
    let w = r.worst();
    assert!(w.0 <= 1_200, "{w:?}");
    assert!(r.st.request(Op::ClearLog));
    r.wait(500);
    assert!(r.read().len() > 1);
    r.key(Key::Down);
    r.key(Key::Exit);
    assert_eq!(r.st.events(), 0);
}

/// GPS-10, GPS-10.2, APRS-37, SAT-2: one over the most is refused and changes nothing; the first and the last deleted
/// from a full list, and one more added, all there after a power cycle.
#[test]
fn one_over_the_most_is_refused() {
    let mut r = full();
    assert!(!r.st.add_waypoint(&wp(9999)));
    r.st.request(Op::SaveContact(Contact { call: Buf::from(&b"VA9ZZZ-1"[..]), name: Buf::new() }));
    r.storage();
    assert_eq!((r.st.waypoints(), r.st.contacts()), (2032, 1016));
    assert!(r.st.contact_of(b"VA9ZZZ-1").is_none());
    assert!(!(r.st.sat_stage(&sat(32)) && r.st.request(Op::PutSat(32))));
    r.storage();
    assert_eq!(r.st.sat_places(), u32::MAX);
    let (first, last) = (r.st.waypoint(1).unwrap(), r.st.waypoint(2030).unwrap());
    for i in [2031, 0] {
        assert!(r.st.request(Op::DeleteWaypoint(i)));
        r.storage();
    }
    assert_eq!(r.st.waypoints(), 2030);
    let same = |a: Waypoint, b: Waypoint| (a.pos.lat, a.name.as_bytes().to_vec()) == (b.pos.lat, b.name.as_bytes().to_vec());
    let r = r.cycle();
    assert!(same(r.st.waypoint(0).unwrap(), first) && same(r.st.waypoint(2029).unwrap(), last));
    assert!(r.st.waypoint(2030).is_none());
}

/// GPS-10, APRS-37: waypoints and contacts saved faster than the storage writes them: with one place left, the second is refused, not said to
/// be saved and lost.
#[test]
fn queued_saves_count_against_the_most() {
    let mut r = full();
    assert!(r.st.request(Op::DeleteWaypoint(0)));
    r.storage();
    let ok = (0..3).filter(|_| r.st.request(Op::AddWaypoint(wp(1).pos, Buf::from(&b"New"[..])))).count();
    r.storage();
    assert_eq!((r.st.waypoints(), ok), (2032, 1));
    assert!(r.st.request(Op::DeleteContact(r.st.contact(0).unwrap().call)));
    r.storage();
    let new = |i: u8| Contact { call: Buf::from(&[b'V', b'B', b'9', b'A' + i]), name: Buf::new() };
    let ok = (0..3).filter(|&i| r.st.request(Op::SaveContact(new(i)))).count();
    r.storage();
    assert_eq!((r.st.contacts(), ok), (1016, 1));
}

/// APRS-46, INBOX-3.2: everything unread on full rings, "Mark all read" and "Delete all messages": the counts empty, and
/// stay empty after a power cycle.
#[test]
fn mark_all_read_and_delete_all_on_full_rings() {
    let mut r = full();
    assert!(r.app.badge() > 0);
    let reads = r.st.nor().reads;
    assert!(r.st.request(Op::MessagesReadAll));
    r.storage();
    println!("read all: {} reads", r.st.nor().reads - reads);
    let mut r = r.cycle();
    assert_eq!(r.app.badge(), 0);
    assert!(r.st.request(Op::ClearMessages));
    r.storage();
    let r = r.cycle();
    assert_eq!(r.st.messages(), 0);
}

struct Many;
impl ferrite_core::sat::SatSource for Many {
    fn count(&self) -> u8 {
        32
    }
    fn get(&self, i: u8) -> Option<ferrite_core::sat::Sat> {
        (i < 32).then(|| sat(i as u32))
    }
}

/// SAT-2, SAT-6: 32 satellites and their passes: the list, each pass and its options drawn and read back.
#[test]
fn thirty_two_satellites() {
    let mut r = R::new();
    r.app.sat_attach(Box::leak(Box::new(ferrite_core::sat::data::Live::new(Many))));
    r.gps = true;
    r.app.sat_clock(Some(ferrite_app::sat::SatUtc::Gps(1_798_500_000)), Some((492_000_000, -1_231_000_000, 70)));
    r.open(Dest::Satellites);
    r.wait(20_000);
    while r.app.sat_busy() {
        r.app.sat_work(&mut || true);
        r.step();
    }
    let l = r.read();
    println!("{:?} {l:?}", r.app.sat_stats());
    assert_eq!(r.app.sat_stats().0, 32);
    for d in [1, 1, -3, 100, -100] {
        r.knob(d);
        r.key(Key::Menu);
        r.read();
        r.wait(1000);
        r.hold(Key::Menu);
        r.read();
        r.key(Key::Exit);
        r.key(Key::Exit);
        r.open(Dest::Satellites);
    }
}

/// ACARS-2.3, ACARS-8: messages of the longest text with every character code, more than the log keeps: the oldest go,
/// the list and each message draw and read back.
#[test]
fn acars_full_of_every_code() {
    let mut r = R::new();
    r.open(Dest::Acars);
    let mut n = 0;
    for i in 0..300u32 {
        let text = codes::<220>(i as usize);
        let mut b = format!("2.C-F{:03}\x15QB2\x02M{:02}AWS1702", i / 2 % 1000, i / 2 % 100).into_bytes();
        b.extend_from_slice(text.as_bytes());
        b.extend_from_slice(&[if i % 2 == 0 { 3 } else { 0x17 }, 0, 0, 0x7F]);
        n += r.st.extra.acars.frame(&b, 13_155_000, r.t / 1000).is_ok() as u32;
        r.step();
        r.read();
    }
    println!("{n} parsed, {} kept", r.st.extra.acars.len());
    assert!(n > 0 && r.st.extra.acars.len() as usize <= ferrite_app::acars::KEEP);
    for d in [1, 1, -1, 40, -40] {
        r.knob(d);
        r.key(Key::Menu);
        r.read();
        r.knob(9);
        r.read();
        r.key(Key::Exit);
    }
}
