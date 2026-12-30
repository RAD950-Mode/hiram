//! A radio with something in every place the store keeps, and all of it read back as JSON (tests/upgrade.rs;
//! `tools/upgrade_image.py`). Built twice: here, by the test, and inside each release's own tree by the tool, so
//! the images in `images/` were written by that release's code. Lines that need something a release may not have say
//! what, and the tool leaves them out (or puts the `//~ ` line in) for a release without it:
//! `code //@ REGEX` stays only where REGEX is in the release's crates, `//@!` only where it isn't, `//@{ REGEX` ..
//! `//@}` a block; an `s.FIELD = ` line goes by the settings' own fields without saying so.
//! Every callsign, name, number and position is invented.

use ferrite_app::chan::{ChanWrite, Channel, ChannelStore, Name, NO_ZONE};
use ferrite_app::data::{AprsCfg, Contact, Data, Dtmf, Event, MsgState, NoData, Op, Pos, RangePreset, Src, Station, Sym, Waypoint, WpSrc, ZoneCfg};
use ferrite_app::data::DataWrite; //@ fn picture_write
use ferrite_app::persist::SliceSource;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::slot::{SlotCfg, DCS_FLAG, DCS_INV, SQ_GLOBAL};
use ferrite_app::term::cmd;
use ferrite_app::App;
use ferrite_core::msg::{Device, LiveAll};
use ferrite_core::sat::{data::Prefs, wire::Info, Elements, Kind, Sat, Status, Transponder, TPS};
use ferrite_core::sstv; //@ pub mod sstv
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, Nor, SECTOR};
use ferrite_ui::text::Buf;
use std::fmt::{Debug, Write};

pub type Store = FlashStore<SimFlash, NoData>;

/// The clock of everything stamped, and an hour later, when it is read (seconds since 2000, UTC).
const THEN: u32 = 846_000_000;
const NOW: u32 = THEN + 3600;

pub fn app() -> App {
    with(Settings::DEFAULT)
}

fn with(set: Settings) -> App {
    App::new(Box::leak(Box::new(set)), Box::leak(Box::new(AlertInfo::NONE)))
}

struct Bytes(Vec<u8>);
impl ferrite_app::persist::Sink for Bytes {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn state(a: &App) -> Vec<u8> {
    let mut b = Bytes(Vec::new());
    a.save_state(&mut b);
    b.0
}

/// Every setting off its default ([`off_default`] checks), each a value the menu can give.
fn settings() -> Settings {
    let mut s = Settings::DEFAULT;
    s.set_region(Some(ferrite_core::txplan::Region::Canada));
    s.callsign.set(b"VA7TST-7");
    s.owner[0].set(b"Upgrade Tester Ferri");
    s.owner[1].set(b"+1 555 0100 ext 1234");
    s.owner[2].set(b"upgrade.tester@rust.");
    s.email_more.set(b"ferrite.example.org.");
    s.boot_card = 1; //@ pub boot_card: u8
    //~ s.boot_card = true; //@ pub boot_card: bool
    s.pon = 2;
    s.pon_text.set(b"Upgraded and OK!");
    s.extend_tx = true;
    s.extend_warned = true;
    s.tz = 7;
    s.clock = 1;
    s.clock_gps = false;
    s.units = 1;
    s.layout = 1;
    s.theme = 2;
    s.pin_mode = 2;
    s.pin = 246_810;
    s.pin_len = 6;
    s.pin_misses = 2;
    s.pin_wait = 30;
    s.bt = true;
    s.cable_port = 1;
    s.kiss_port = 2;
    s.same = false;
    s.pocsag_on = true;
    s.pocsag_freq = 15_217_500;
    s.pocsag_cap = 1_234_567;
    s.pocsag_fast = 1;
    s.popups = false;
    s.key_beep = false;
    s.beep_vol = 4;
    s.alert_tones = false;
    s.vox = true;
    s.vox_level = 7;
    s.vox_tail = 5;
    s.mic_gain = 6;
    s.tx_timeout = 9;
    s.fm_sleep = 3;
    s.brightness = 9;
    s.brightness_night = 5;
    s.tx_light = false;
    s.wake_on = 2;
    s.fm_freq = 9_870;
    s.fm_step = 2;
    s.fm_agc = 3;
    s.fm_monitor = false;
    s.setup_done = true;
    s.home_ch = Some(62);
    s.xb.side1 = 1;
    s.xb.side2 = 2;
    s.xb.power = 1;
    s.xb.timeout_10s = 30;
    s.xb.hang_ds = 25;
    s.xb.flags = 0;
    s.hf.freq = 1_407_400;
    s.hf.mode = 3;
    s.hf.step = 2;
    s.hf.bw = 2;
    s.hf.agc = 1;
    s.hf.lna = true;
    s.hf.bfo = -120;
    for (i, r) in s.hf.recent.iter_mut().enumerate() {
        *r = (710_000 + 1_000 * i as u32) | 4 << 28;
    }
    for (i, b) in s.hf.bands.iter_mut().enumerate() {
        *b = 200_000 + 10_000 * i as u32;
    }
    for (i, b) in s.hf.band_bfo.iter_mut().enumerate() {
        *b = 5 + i as i8;
    }
    s.coord_fmt = 3;
    s.fixed_on = true;
    s.fixed = Pos { lat: 491_234_567, lon: -1_231_234_567 };
    s.fixed_alt = 321;
    for (i, c) in s.same_codes.iter_mut().enumerate() {
        *c = 59_100 + i as u32;
    }
    s.scope_bars = 2;
    s.scope_step = 9;
    s.scope_dwell = 20;
    s.scope_trig = 1;
    s.scope_line = 6;
    s.scope_wf = !Settings::DEFAULT.scope_wf;
    s.aprs_mode = true;
    s.predictive = false;
    s.lpm = if Settings::DEFAULT.lpm == 1 { 2 } else { 1 };
    s.lpm_below = 40;
    s.backlight = 7;
    s.keypad_light = 2;
    s.leds = 1;
    s.auto_off = 3;
    s.auto_lock = 2;
    s.dtmf_sidetone = false;
    s.arrival_tone = false;
    s.show_hidden = true;
    s.chan_only = true;
    s.cable_log = true;
    s.aprs_fixed = true;
    s.scan_tx = true;
    s.tone_level = 2;
    s.scan_resume = 12;
    s.scan_prio = 4;
    s.tail_mode = 3;
    s.tail_phase = 2;
    s.end_tone = 3;
    s.dtmf_ms = 80;
    s.dtmf_delay = 50;
    s.cw_id = 2;
    s.gps = if Settings::DEFAULT.gps == 1 { 0 } else { 1 };
    s.gps_rxtx = 3;
    s.arrival = 4;
    s.menu_timeout = 5;
    s.pause_time = 2;
    s.busy_default = true;
    s.smeter_dbm = true;
    s.ch_display = 2;
    s.scan_down = true;
    s.scan_return_hit = !Settings::DEFAULT.scan_return_hit;
    s.msg_vol = 1;
    s.mcu_fixed = true;
    s.sq_soft = !Settings::DEFAULT.sq_soft;
    //~ s.sq_chip = !Settings::DEFAULT.sq_chip;
    //~ s.term_colour = !Settings::DEFAULT.term_colour;
    s.acars_freq = 3;
    s.acars_text = true;
    s.pocsag_named = true;
    s.aprs_mute = false;
    s.dtmf_rx = false;
    s.cw_rx = true;
    s.aprs_share = 1;
    s.local = 2;
    s.sat_min_el = 4;
    s.decode_log = true;
    s.tracker = 1; //@ pub tracker: u8
    //~ s.tracker = true; //@ pub tracker: bool
    s.kiss_via = 1;
    s.resume_tool = 2;
    s.theme_color = 3;
    s.air_freq = true;
    s.permit_on = true;
    s.permit_hz = [900, 1100, 1300, 1500, 1700, 1900];
    s.permit_ms = [30, 40, 50, 70, 90, 110];
    s.ptt_b = 1;
    s.dim = true;
    s.dim_off = 2;
    s.tx_hpf = false;
    s.preemph = false;
    s.rx_hpf = false;
    s.deemph = false;
    s.spk_gain = 4;
    s.permit_vol = 8;
    s.rx_gate = false;
    s.msg_card = false;
    s.picture_time = 1;
    s.dual_scan = true;
    s
}

/// What isn't a setting anyone made: bytes held for something gone, a mark of the record's own.
const NOT_SETTINGS: [&str; 7] = ["spare_temp", "spare_lock", "spare_colour", "spare_tokens", "scope_mode", "mic_v2", "sq_chip_old"];

/// The settings of `s` still at their defaults. None may be: a new setting must be added to [`settings`].
pub fn at_default(s: &Settings) -> Vec<String> {
    let (a, b) = (fields(&format!("{s:?}")), fields(&format!("{:?}", Settings::DEFAULT)));
    a.into_iter().zip(b).filter(|(a, b)| a == b && !NOT_SETTINGS.contains(&a.0.as_str())).map(|(a, _)| a.0).collect()
}

fn slots(s: &Store, a: &mut App) {
    a.set_channel(0, 1, 1, s);
    a.set_channel(2, 2, 0, s);
    a.set_watch(2);
    let cfg = SlotCfg { mode: 0, narrow: false, rx_tone: 1000, tx_tone: DCS_FLAG | 0o023, offset: -60_000, power: 2, step: 11, squelch: 7, busy: 1, reverse: true, split: false };
    a.set_vfo_cfg(1, cfg);
    // The rest by the record's own bytes: active (2), watch, Battery Save (4), then each slot: its VFO's flag and
    // frequency, 15 bytes of settings, its band memories.
    let mut b = state(a);
    let mem = a.slot(0).mem.len();
    (b[2], b[4]) = (1, 3);
    let mut at = 5;
    for k in 0..3u32 {
        b[at + 1..at + 5].copy_from_slice(&(14_600_000 + k * 1_250).to_le_bytes());
        for i in 0..mem {
            let f = a.slot(0).mem[i] + 2_500 * (k + 1);
            b[at + 20 + 4 * i..at + 24 + 4 * i].copy_from_slice(&f.to_le_bytes());
        }
        at += 5 + 15 + 4 * mem + 6;
    }
    //@{ pub modes: u32
    for (i, m) in b[at..].iter_mut().enumerate() {
        *m = if i % 2 == 0 { 0x10 } else { 0x02 }; // FM, NFM and AM by band
    }
    //@}
    a.restore_state(&mut SliceSource(&b), s);
}

fn channel(num: u16, zone: u16, rx: u32, name: &str, cfg: SlotCfg, flags: u8, tones: u8) -> Channel {
    let mut c = Channel { num, zone, rx, name: [0; 16], cfg, flags, tones };
    c.set_name(name.as_bytes());
    c
}

fn channels() -> Vec<(Channel, Option<Pos>)> {
    let base = SlotCfg { mode: 1, narrow: true, rx_tone: 0, tx_tone: 0, offset: 0, power: 0, step: 10, squelch: SQ_GLOBAL, busy: 0, reverse: false, split: false };
    let fm = SlotCfg { mode: 0, narrow: false, ..base };
    let am = SlotCfg { mode: 2, narrow: false, step: 8, ..base };
    let at = |k: i32| Some(Pos { lat: 490_000_000 + k * 1_234_567, lon: -1_230_000_000 + k * 7_654_321 });
    let mut v = vec![
        (channel(0, 0, 14_652_000, "Simplex", base, 0, 0), None),
        (channel(1, 0, 14_694_000, "Sixteen letters!", SlotCfg { rx_tone: 885, tx_tone: 1000, offset: -60_000, power: 2, ..fm }, 0, 0), at(1)),
        (channel(2, 0, 14_700_000, "Reverse", SlotCfg { tx_tone: 2541, offset: 60_000, power: 1, reverse: true, squelch: 0, ..fm }, 0x80, 0), at(2)),
        (channel(61, 1, 44_300_000, "DCS N", SlotCfg { rx_tone: DCS_FLAG | 0o023, tx_tone: DCS_FLAG | 0o754, offset: 500_000, squelch: 9, ..base }, 1, 0), None),
        (channel(62, 1, 44_312_500, "DCS inverted", SlotCfg { rx_tone: DCS_FLAG | DCS_INV | 0o411, tx_tone: DCS_FLAG | DCS_INV | 0o025, busy: 1, ..base }, 0, 0b01_010), None),
        // the first of the second channel sector
        (channel(63, 1, 14_550_000, "Split", SlotCfg { offset: 44_600_000, split: true, squelch: 4, ..base }, 0, 0b10_110), at(-3)),
        (channel(64, 1, 14_439_000, "APRS", SlotCfg { step: 6, ..base }, 2, 0), None),
        (channel(100, 2, 11_900_833, "Tower 8.33", am, 4, 0), None),
        (channel(101, 2, 12_150_000, "Guard", SlotCfg { step: 11, ..am }, 4 | 0x80, 0), None),
        (channel(500, 2, 22_350_000, "1.25 m", SlotCfg { tx_tone: 1230, offset: -160_000, ..base }, 0x40, 0), None),
        (channel(999, NO_ZONE, 129_450_000, "23 cm", fm, 4, 0), None),
        (channel(1000, NO_ZONE, 16_255_000, "Weather", base, 4, 0), None),
        (channel(3999, 3, 46_256_250, "The last one", SlotCfg { rx_tone: 1413, step: 7, squelch: 1, ..base }, 0x41, 0b01_001), at(9)),
    ];
    v.push((channel(102, 2, 12_350_000, "Narrow AM", SlotCfg { mode: 7, narrow: true, ..am }, 4, 0), None)); //@ "NAM"
    for i in 0..12u16 {
        let cfg = SlotCfg { rx_tone: 670 + 7 * i, step: (i % 14) as u8, power: (i % 3) as u8, squelch: (i % 11) as u8, ..base };
        v.push((channel(200 + i, i % 4, 14_790_000 + 2_500 * i as u32, &format!("Row {i}"), cfg, 0, 0), None));
    }
    v
}

fn events() -> Vec<Event> {
    let one = |i: usize, src: Src| Event {
        src,
        ago_s: 0,
        freq: 14_439_000 + i as u32,
        slot: (i % 3) as u8,
        unread: true,
        id: 1_000 + i as u32,
        x: 1200,
        y: 3,
        pos: (i % 2 == 0).then_some(Pos { lat: 491_000_000 + i as i32, lon: -1_229_000_000 }),
        part: 0, //@ pub part: u8
        name: Buf::from(b"VE7TST-9"),
        text: Buf::from(format!("Event {i} with text up to the sixty-four characters a row can keep").as_bytes()),
    };
    Src::ALL.iter().enumerate().map(|(i, &s)| one(i, s)).collect()
}

fn stations() -> Vec<Station> {
    let one = |call: &[u8], sym: Sym, k: i32| Station {
        call: Buf::from(call),
        sym,
        pos: Some(Pos { lat: 492_000_000 + k, lon: -1_228_000_000 - k }),
        ago_s: 0,
        via: Buf::from(b"VE7DIG-1*"),
        course: Some((270, 65)),
        alt_m: Some(1_234),
        times: 7,
        comment: Buf::from(b"A comment of forty characters, no less.."),
        msg: Buf::new(),
        msg_min: None,
        fx25: Some(3),
        device: Some(2),
        msg_to: Buf::new(), //@ pub msg_to
        mic_e: 3, //@ s\.mic_e
    };
    vec![
        one(b"VA7AAA-9", Sym::Car, 1),
        Station { pos: None, course: None, alt_m: None, fx25: None, device: None, via: Buf::new(), ..one(b"VE7BBB", Sym::Home, 2) },
        one(b"VE7DIG-1", Sym::Digi, 3),
    ]
}

fn sats() -> Vec<Sat> {
    (0..2u32)
        .map(|i| {
            let mut name = [0u8; 16];
            let t = format!("TESTSAT-{i}");
            name[..t.len()].copy_from_slice(t.as_bytes());
            let mut tps = [Transponder::default(); TPS];
            tps[0] = Transponder { up: 14_585_000, down: 43_679_500 + i, tone: 670, arm: 744, kind: Kind::Voice };
            tps[1] = Transponder { up: 0, down: 14_582_500, tone: 0, arm: 0, kind: Kind::Aprs };
            let el = Elements { epoch: 846_000_000, epoch_ms: 123, incl: 645_527_000, raan: 1_000 + i, argp: 2_000, ma: 3_000, ecc: 68_979, n: 1_483_296_838, ..Default::default() };
            Sat { id: 90_000 + i, name, status: Status::Active, el, tps, ntp: 2, flags: 0 }
        })
        .collect()
}

fn quick(i: usize) -> Buf<67> {
    Buf::from(format!("Quick message {i}, as long as an APRS message may be: 67 characters").as_bytes())
}

/// A picture row: one colour, so the image stays small.
#[allow(dead_code)]
const ROW: u8 = 0x5A;

/// Everything there is, in a blank radio's flash, by this tree's own code; the settings saved a few times over, so
/// the newest isn't the first record of its sector.
pub fn fill() -> SimFlash {
    let s: Store = FlashStore::mount(SimFlash::new(), NoData);
    s.set_time(THEN);
    let mut a = with(settings());
    assert!(at_default(a.settings()).is_empty(), "at their defaults (add them to settings()): {:?}", at_default(a.settings()));
    let zone = |n: &str| {
        let mut b = Name::new();
        b.push(n.as_bytes());
        b
    };
    for (i, (n, c)) in [
        ("Repeaters", ZoneCfg { scan_all: true, shown: true, by_distance: true, resume: 3, dwell: 40, pri: [Some(1), Some(2)] }),
        ("Seventy cm", ZoneCfg { scan_all: true, shown: false, by_distance: false, resume: 11, dwell: 255, pri: [Some(62), None] }),
        ("Aviation", ZoneCfg { scan_all: false, shown: true, by_distance: false, resume: 12, dwell: 10, pri: [None, None] }),
        ("Sixteen lettered", ZoneCfg { scan_all: true, shown: true, by_distance: false, resume: 0, dwell: 255, pri: [Some(3999), Some(200)] }),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(s.request(Op::PutZone(i as u16, zone(n), c)));
    }
    for (c, p) in channels() {
        assert!(s.put_with_position(c, p), "channel {}", c.num);
    }
    // written over and deleted once, as on a radio in use
    assert!(s.apply(ChanWrite::Put { ch: channel(700, 0, 14_600_000, "Gone", channels()[0].0.cfg, 0, 0), from: None }));
    assert!(s.request(Op::DeleteChannel(700)));
    for (i, (n, lo, hi, step, mode)) in [("2 m", 14_400_000, 14_800_000, 10, 1), ("Air twelve !", 11_800_000, 13_700_000, 8, 2), ("70 cm", 42_000_000, 45_000_000, 11, 0)].into_iter().enumerate() {
        let p = RangePreset { name: Buf::from(n.as_bytes()), start: lo, end: hi, step, mode, narrow: mode == 1, skips: 0, resume: 5 };
        assert!(s.request(Op::PutPreset(i as u8, p)));
    }
    let mut f = [0; ferrite_app::data::SKIP_CHUNK];
    for (i, f) in f.iter_mut().enumerate() {
        *f = 14_410_000 + 2_500 * i as u32;
    }
    assert!(s.request(Op::PresetSkips { preset: 0, at: 0, count: 5, f }));
    for i in 0..ferrite_app::data::DTMF_MEMS {
        assert!(s.request(Op::Dtmf(i, Dtmf::parse(format!("{i}123456789ABCD*#").as_bytes().get(..15).unwrap()))));
        assert!(s.request(Op::DtmfName(i, Buf::from(format!("Memory {i:02}").as_bytes()))));
    }
    //@{ PagerName\(u8
    for i in 0..ferrite_app::pager::NAMES {
        assert!(s.request(Op::PagerName(i, ferrite_app::pager::PagerName::check(2_000_000 + i as u32, format!("Pager nam {i:02}").as_bytes()).ok())));
    }
    //@}
    //@{ AcarsOwn\(
    let mut own = [0; ferrite_app::acars::OWN];
    for (i, f) in own.iter_mut().enumerate() {
        *f = 13_000_000 + 2_500 * i as u32;
    }
    assert!(s.request(Op::AcarsOwn(own)));
    //@}
    let mut c = AprsCfg::DEFAULT;
    c.f5k = 28_800;
    c.f5k = 87_000; //@ pub f5k: u32
    c.beacon = 3;
    c.power = 2;
    c.custom[..11].copy_from_slice(b"VE7DIG,WIDE");
    c.path = 3;
    c.digi = 0x33;
    c.after_voice = true;
    c.ssid = 11;
    c.fx25 = 32;
    c.sound = if AprsCfg::DEFAULT.sound == 1 { 2 } else { 1 };
    c.symbol = 4;
    c.txdelay = 45;
    c.tx_level = 2;
    c.comment = *b"Forty characters of comment, all of it..";
    c.ambiguity = 2;
    c.mic_e = 3;
    c.telemetry = true;
    c.text_every = 2; //@ pub text_every
    c.reply = 0x21; //@ pub reply: u8
    c.reply_to = *b"VE7*\0\0\0\0\0"; //@ pub reply_to:
    c.reply_text = *b"Back in an hour. Forty-five characters of it."; //@ pub reply_text
    c.retries = 2; //@ pub retries: u8
    c.sb_preset = 3; //@ pub sb_preset
    c.sb = [6, 20, 90, 6, 30, 25, 15]; //@ pub sb: \[
    assert!(s.set_aprs_cfg(&c)); //@ fn set_aprs_cfg
    //~ assert!(s.request(Op::AprsCfg(c))); //@! fn set_aprs_cfg
    for i in 0..ferrite_app::words::QUICK {
        assert!(s.request(Op::Quick(i as u8, Some(quick(i)))));
    }
    for (c, n) in [("VA7AAA-9", "Twelve lette"), ("VE7BBB", "Bee"), ("VE7ZZZ-15", "Zed")] {
        assert!(s.request(Op::SaveContact(Contact { call: Buf::from(c.as_bytes()), name: Buf::from(n.as_bytes()) })));
    }
    for (i, src) in [WpSrc::Marked, WpSrc::Aprs, WpSrc::Link, WpSrc::Grid].into_iter().enumerate() {
        let w = Waypoint { name: Buf::from(format!("Waypoint letter{i}").as_bytes()), pos: Pos { lat: 493_000_000 + i as i32, lon: -1_227_000_000 }, src };
        assert!(s.add_waypoint(&w));
    }
    for e in events() {
        assert!(s.log(&e));
    }
    assert!(s.request(Op::Read(2)));
    for x in stations() {
        assert!(s.heard_row(&x));
    }
    let long = b"A message of sixty-seven characters, which is the most APRS allows.";
    assert!(s.message_to_us(b"VE7BBB", long, b"12", b"VA7TST-7")); //@ fn message_to_us.*to: &\[u8\]
    assert!(s.message_to_us(b"VA7AAA-9", b"Read already", b"13", b"VA7TST-7")); //@ fn message_to_us.*to: &\[u8\]
    //~ assert!(s.message_to_us(b"VE7BBB", long, b"12")); //@! fn message_to_us.*to: &\[u8\]
    //~ assert!(s.message_to_us(b"VA7AAA-9", b"Read already", b"13")); //@! fn message_to_us.*to: &\[u8\]
    assert!(s.request(Op::MessageRead(0)));
    for (t, st) in [(&b"Acked"[..], MsgState::Acked), (b"Failed", MsgState::Failed)] {
        assert!(s.message_in(false, b"VE7BBB", t, 0));
        assert!(s.message_state(b"VE7BBB", t, st));
    }
    for (k, x) in sats().iter().enumerate() {
        assert!(s.sat_stage(x));
        assert!(s.request(Op::PutSat(k as u8)));
    }
    assert!(s.request(Op::SatInfo(Some(Info { decl: Some(-160), stamp: THEN, written: THEN + 60 }))));
    s.sat_prefs_set(90_001, Prefs { trim: 30, hd: true, uhf_only: true, tp: 1, power: 2 });
    //@{ fn picture_write
    // one picture to send and one received, eight rows each
    for (slot, kind) in [(0u8, sstv::KIND_SEND), (sstv::FIRST_RX, sstv::KIND_RX)] {
        let h = sstv::Header { kind, vis: 44, complete: true, lines: Some(8), utc: THEN, freq: 14_550_000, name: *b"Picture sixteen!", seq: 1 + slot as u32 };
        let put = |addr: u32, b: &[u8]| {
            let mut bytes = [0xFFu8; ferrite_core::link::data::PROGRAM_MAX];
            bytes[..b.len()].copy_from_slice(b);
            assert!(s.picture_write(DataWrite::Program { addr, len: b.len() as u8, bytes }));
        };
        put(sstv::slot_addr(slot), &h.encode());
        for y in 0..8u16 {
            for x in (0..sstv::ROW_LEN as u32).step_by(64) {
                put(sstv::row_addr(slot, y) + x, &[ROW; 64]);
            }
        }
    }
    //@}
    slots(&s, &mut a);
    for k in 0..8 {
        a.settings_mut().beep_vol = if k == 7 { 3 } else { 1 + k % 2 };
        assert!(s.save(&a));
    }
    s.autosave(1_000, &a); // the APRS settings, the satellites' choices and the zones' counts
    s.autosave(5_000, &a);
    s.autosave(9_000, &a);
    s.flush(&a);
    s.into_parts().0
}

/// `Name { a: 1, b: [2] }`'s fields: name and text.
fn fields(d: &str) -> Vec<(String, String)> {
    let inner = &d[d.find('{').unwrap() + 1..d.rfind('}').unwrap()];
    split(inner).into_iter().filter_map(|f| f.split_once(": ").map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))).collect()
}

/// `s` at its commas outside brackets.
fn split(s: &str) -> Vec<&str> {
    let (mut v, mut depth, mut from) = (Vec::new(), 0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth -= 1,
            ',' if depth == 0 => {
                v.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    v.push(s[from..].trim());
    v.retain(|x| !x.is_empty());
    v
}

fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => o.extend(['\\', c]),
            c if (c as u32) < 0x20 => write!(o, "\\u{:04x}", c as u32).unwrap(),
            c => o.push(c),
        }
    }
    o + "\""
}

/// A `Debug` text as JSON: structs objects, `Some(x)` x, `None` null, a text's bytes a string, names strings.
fn json(d: &str) -> String {
    let d = d.trim();
    if let Some(t) = d.strip_prefix("Text([").and_then(|t| t.strip_suffix("])")) {
        let b: Vec<u8> = split(t).iter().map(|n| n.parse().unwrap()).take_while(|&b| b != 0).collect();
        return quote(&String::from_utf8_lossy(&b));
    }
    if let Some(t) = d.strip_prefix("Some(").and_then(|t| t.strip_suffix(')')) {
        return json(t);
    }
    if let Some(t) = d.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return format!("[{}]", split(t).into_iter().map(json).collect::<Vec<_>>().join(","));
    }
    if d.ends_with('}') {
        return format!("{{{}}}", fields(d).iter().map(|(a, b)| format!("{}:{}", quote(a), json(b))).collect::<Vec<_>>().join(","));
    }
    match d {
        "None" => "null".into(),
        "true" | "false" => d.into(),
        _ if d.parse::<f64>().is_ok() => d.into(),
        _ => quote(d),
    }
}

/// One group of the JSON: its lines, `"key": value`, in order.
pub struct Out(Vec<(&'static str, Vec<(String, String)>)>);

impl Out {
    fn group(&mut self, g: &'static str) {
        self.0.push((g, Vec::new()));
    }
    fn row(&mut self, key: impl ToString, value: String) {
        self.0.last_mut().unwrap().1.push((key.to_string(), value));
    }
    fn dbg(&mut self, key: impl ToString, v: &dyn Debug) {
        self.row(key, json(&format!("{v:?}")));
    }

    pub fn json(&self) -> String {
        let groups: Vec<String> = self
            .0
            .iter()
            .map(|(g, rows)| format!("{}: {{\n{}\n}}", quote(g), rows.iter().map(|(k, v)| format!(" {}: {v}", quote(k))).collect::<Vec<_>>().join(",\n")))
            .collect();
        format!("{{\n{}\n}}\n", groups.join(",\n"))
    }
}

macro_rules! obj {
    ($($k:literal: $v:expr),* $(,)?) => {{
        let v: Vec<String> = vec![$(format!("{}:{}", quote($k), $v)),*];
        format!("{{{}}}", v.join(","))
    }};
}

fn t(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    quote(&String::from_utf8_lossy(&b[..n]))
}

fn d(v: &dyn Debug) -> String {
    json(&format!("{v:?}"))
}

fn aprs_rows(o: &mut Out, c: &AprsCfg) {
    o.row("f5k", c.f5k.to_string());
    o.row("beacon", c.beacon.to_string());
    o.row("power", c.power.to_string());
    o.row("path", c.path.to_string());
    o.row("digi", c.digi.to_string());
    o.row("after_voice", c.after_voice.to_string());
    o.row("custom", t(&c.custom));
    o.row("ssid", c.ssid.to_string());
    o.row("fx25", c.fx25.to_string());
    o.row("sound", c.sound.to_string());
    o.row("symbol", c.symbol.to_string());
    o.row("txdelay", c.txdelay.to_string());
    o.row("tx_level", c.tx_level.to_string());
    o.row("comment", t(&c.comment));
    o.row("ambiguity", c.ambiguity.to_string());
    o.row("mic_e", c.mic_e.to_string());
    o.row("telemetry", c.telemetry.to_string());
    o.row("text_every", c.text_every.to_string()); //@ pub text_every
    o.row("reply", c.reply.to_string()); //@ pub reply: u8
    o.row("reply_to", t(&c.reply_to)); //@ pub reply_to:
    o.row("reply_text", t(&c.reply_text)); //@ pub reply_text
    o.row("retries", c.retries.to_string()); //@ pub retries: u8
    o.row("sb_preset", c.sb_preset.to_string()); //@ pub sb_preset
    o.dbg("sb", &c.sb); //@ pub sb: \[
}

/// The APRS settings `s` holds that are still at their defaults, as [`at_default`]. None may be.
pub fn aprs_at_default(s: &Store) -> Vec<String> {
    let [a, b] = [s.aprs_cfg(), AprsCfg::DEFAULT].map(|c| {
        let mut o = Out(Vec::new());
        o.group("aprs");
        aprs_rows(&mut o, &c);
        o.0.remove(0).1
    });
    a.into_iter().zip(b).filter(|(a, b)| a == b).map(|(a, _)| a.0).collect()
}

/// Everything the store gives back at the next power on: what the screens, the link and Console read. The App with
/// its slots too (a caller may go on from there).
pub fn read(s: &Store) -> (Out, App) {
    s.set_time(NOW);
    let mut o = Out(Vec::new());
    let mut set = Settings::DEFAULT;
    o.group("radio");
    o.row("settings_found", s.load_settings(&mut set).to_string());
    let mut a = with(set);
    o.row("slots_found", s.restore(&mut a).to_string());
    o.dbg("mounted", &s.mounted());
    o.group("settings");
    for (k, v) in fields(&format!("{:?}", a.settings())).into_iter().filter(|f| !NOT_SETTINGS.contains(&f.0.as_str())) {
        o.row(k, json(&v));
    }
    let b = state(&a);
    o.group("slots");
    o.row("state", obj! { "active": b[2], "watch": b[3], "battery_save": b[4] });
    for i in 0..3u8 {
        let x = a.slot(i);
        o.row(i, obj! { "vfo_mode": x.vfo_mode, "vfo": x.vfo, "cfg": d(&x.cfg), "mem": d(&x.mem), "zone": x.zone, "pos": x.pos, "ch": d(&x.ch.map(|c| c.num)) });
        o.row(format!("{i} modes"), x.modes.to_string()); //@ pub modes: u32
    }
    o.group("zones");
    for z in 0..s.zones() {
        let c = s.zone_cfg(z);
        o.row(z, obj! { "name": t(s.zone_name(z).unwrap_or_default().as_bytes()), "scan_all": c.scan_all, "shown": c.shown, "by_distance": c.by_distance, "resume": c.resume, "dwell": c.dwell, "pri": d(&c.pri), "channels": s.zone_len(z) });
    }
    o.group("channels");
    for i in 0..s.count() {
        let c = s.by_number(i).unwrap();
        o.row(c.num, obj! { "zone": c.zone, "rx": c.rx, "name": t(&c.name), "cfg": d(&c.cfg), "flags": c.flags, "tones": c.tones, "pos": d(&s.located(c.num).map(|x| x.1)) });
    }
    o.group("presets");
    for i in 0..s.presets() {
        let Some(p) = s.preset(i) else { continue };
        let skips: Vec<u32> = (0..48).map_while(|j| s.preset_skip(i, j)).collect();
        o.row(i, obj! { "name": t(p.name.as_bytes()), "start": p.start, "end": p.end, "step": p.step, "mode": p.mode, "narrow": p.narrow, "resume": p.resume, "skips": d(&skips) });
    }
    o.group("dtmf");
    for i in 0..ferrite_app::data::DTMF_MEMS {
        let mut b = Buf::new();
        s.dtmf(i).unwrap_or_default().text(&mut b);
        o.row(i, obj! { "digits": t(b.as_bytes()), "name": t(s.dtmf_name(i).as_bytes()) });
    }
    //@{ PagerName\(u8
    o.group("pager_names");
    for i in 0..ferrite_app::pager::NAMES {
        let Some(n) = s.pager_name(i) else { continue };
        o.row(i, obj! { "capcode": n.capcode, "name": t(n.name.as_bytes()) });
    }
    //@}
    //@{ AcarsOwn\(
    o.group("acars");
    o.dbg("own", &s.acars_own());
    //@}
    o.group("aprs");
    aprs_rows(&mut o, &s.aprs_cfg());
    for i in 0..ferrite_app::words::QUICK {
        o.row(format!("quick {i}"), t(s.quick(i).unwrap_or_default().as_bytes()));
    }
    o.group("contacts");
    for i in 0..s.contacts() {
        let c = s.contact(i).unwrap();
        o.row(i, obj! { "call": t(c.call.as_bytes()), "name": t(c.name.as_bytes()) });
    }
    o.group("waypoints");
    for i in 0..s.waypoints() {
        let w = s.waypoint(i).unwrap();
        o.row(i, obj! { "name": t(w.name.as_bytes()), "pos": d(&w.pos), "src": d(&w.src) });
    }
    o.group("messages");
    for i in 0..s.messages() {
        let m = s.message(i).unwrap();
        o.row(i, obj! { "inbound": m.inbound, "peer": t(m.peer.as_bytes()), "text": t(m.text.as_bytes()), "ago_s": m.ago_s, "state": d(&m.state) });
        o.row(format!("{i} to"), t(m.to.as_bytes())); //@ fn message_to_us.*to: &\[u8\]
    }
    o.group("events");
    for i in 0..s.events() {
        let e = s.event(i).unwrap();
        o.row(i, obj! { "src": d(&e.src), "ago_s": e.ago_s, "freq": e.freq, "slot": e.slot, "unread": e.unread, "id": e.id, "x": e.x, "y": e.y, "pos": d(&e.pos), "name": t(e.name.as_bytes()), "text": t(e.text.as_bytes()) });
    }
    o.group("heard");
    s.heard_rows(500, &mut |x: Station, _| {
        o.row(t(x.call.as_bytes()).trim_matches('"'), obj! { "sym": quote(x.sym.name()), "pos": d(&x.pos), "ago_s": x.ago_s, "via": t(x.via.as_bytes()), "course": quote(&format!("{:?}", x.course)), "alt_m": d(&x.alt_m), "times": x.times, "comment": t(x.comment.as_bytes()), "fx25": d(&x.fx25), "device": d(&x.device) });
    });
    o.group("sats");
    for i in 0..32 {
        let Some(x) = s.sat_rec(i) else { continue };
        o.row(i, obj! { "id": x.id, "name": t(&x.name), "status": d(&x.status), "el": quote(&format!("{:?}", x.el)), "tps": d(&x.tps), "ntp": x.ntp, "flags": x.flags, "prefs": d(&s.sat_prefs(x.id)) });
    }
    o.row("info", quote(&format!("{:?}", s.sat_info())));
    //@{ fn picture_write
    o.group("pictures");
    for slot in 0..sstv::SLOTS {
        let (mut b, mut r) = ([0u8; sstv::HEADER_LEN], [0u8; sstv::ROW_LEN]);
        assert!(s.data_read(sstv::slot_addr(slot), &mut b) && s.data_read(sstv::row_addr(slot, 7), &mut r));
        let h = sstv::Header::decode(&b);
        let h = sstv::Header::decode_slot(slot, &b).filter(|_| h.is_some()); //@ fn decode_slot
        let Some(h) = h else { continue };
        o.row(slot, obj! { "kind": h.kind, "vis": h.vis, "complete": h.complete, "lines": d(&h.lines), "utc": h.utc, "freq": h.freq, "name": t(&h.name), "seq": h.seq, "last_row": r.iter().all(|&x| x == ROW) });
    }
    //@}
    (o, a)
}

/// The terminal's `dump` of it (TERM-13): each setting by its menu name and value's own words, and the text a
/// user keeps in a file and loads back.
pub fn dump(s: &Store, a: &mut App) -> Vec<String> {
    a.tick(1, &LiveAll::default(), s); // the App takes the APRS settings from the store
    let dev = Device::default();
    let (mut p, mut l, mut v) = (cmd::DumpPos::default(), cmd::Line::new(), Vec::new());
    while cmd::dump_line(a, s, &dev, &mut p, &mut l) {
        v.push(String::from_utf8_lossy(l.as_bytes()).trim_end().to_string());
    }
    v
}

/// The dump as a group of the JSON, an entry a line.
pub fn dump_group(o: &mut Out, lines: &[String]) {
    o.group("dump");
    for (i, l) in lines.iter().filter(|l| !l.starts_with("# ") || l.starts_with("# 0 ")).enumerate() {
        o.row(i, quote(&l.split_whitespace().collect::<Vec<_>>().join(" ")));
    }
}

fn hex(b: &[u8]) -> String {
    quote(&b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// The records this tree writes, hexadecimal: `link`, `a`'s settings as a backup over the link holds them (LINK-5);
/// `factory`, the whole settings payload of a radio nobody changed anything on, with those settings.
pub fn record_groups(o: &mut Out, a: &App) {
    let payload = |a: &App| {
        let mut b = Bytes(Vec::new());
        ferrite_store::store::payload(a, &mut b);
        b.0
    };
    let p = payload(a);
    o.group("link");
    o.row("record", hex(&p[2..2 + u16::from_le_bytes([p[0], p[1]]) as usize]));
    o.group("factory");
    o.row("record", hex(&payload(&app())));
    let f: Vec<String> = fields(&format!("{:?}", Settings::DEFAULT)).iter().filter(|f| !NOT_SETTINGS.contains(&f.0.as_str())).map(|(k, v)| format!("{}:{}", quote(k), json(v))).collect();
    o.row("settings", format!("{{{}}}", f.join(",")));
}

/// The chip's written sectors below the update area, without the scratch ring: address (u32) and 4,096 bytes each.
pub fn sectors(f: &mut SimFlash) -> Vec<u8> {
    use ferrite_core::layout::{CALIBRATION, SCRATCH_RING};
    let mut v = Vec::new();
    for a in (0..SCRATCH_RING.start).step_by(SECTOR as usize).filter(|a| !CALIBRATION.contains(a)) {
        let mut b = [0u8; SECTOR as usize];
        if f.read(a, &mut b).is_ok() && b.iter().any(|&x| x != 0xFF) {
            v.extend_from_slice(&a.to_le_bytes());
            v.extend_from_slice(&b);
        }
    }
    v
}
