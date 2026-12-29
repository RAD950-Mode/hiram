//! The soak's radio (`soak.rs`): the firmware's UI pass (`firmware/src/tasks/ui.rs`, with the APRS, decoder, ACARS
//! and GPS turns it runs) on the host, over the radio's own records ([`RadioData`]: the real heard list, messages
//! being tried, GPS and ACARS, where the simulator has its sample) and the real store with its writes queued.
//!
//! What the simulator's own loop can't reach, this can:
//! - **UI passes inside a store write** (SAFE-8.6): the chip here takes a while over each program and erase, and the
//!   store's wait runs UI passes from inside the write, as the main loop's does.
//! - **The power cut in the middle of a write**, then a mount and the heard list back from its rows.
//! - **The clock's wraps:** the milliseconds start anywhere (just under 2^32), GPS time comes, goes and goes back.
//! - **What a pass costs:** the flash reads, bytes and pixels of every pass, as time on the radio ([`READ_US`]...).
#![allow(dead_code)]

use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame, Tnc2};
use ferrite_app::aprs_live::{Clear, ClearWait, FRAME_MAX};
use ferrite_app::chan::ChannelStore;
use ferrite_app::data::{Data, Event, MsgState, Src};
use ferrite_app::ports::{Port, Ports, To};
use ferrite_app::radio_data::RadioData;
use ferrite_app::screens::{msgs, transmit};
use ferrite_app::settings::Settings;
use ferrite_app::term::Sink;
use ferrite_app::App;
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, GpsFix, GpsSky, LiveAll};
use ferrite_sim::fake::FakeRadio;
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, Nor};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// A flash read's fixed cost on the radio, µs, and each byte's: `limits.rs`'s model (measured on black, Dec 22, 2026).
pub const READ_US: f64 = 50.0;
pub const BYTE_US: f64 = 1.0;
/// A pixel to the panel, µs: two bytes at 0.24 µs (TERM-40).
pub const PIXEL_US: f64 = 0.48;

/// The simulated chip, slow: a program is busy for one wait, an erase for some, and each wait runs the UI
/// ([`Slow::pause`]).
pub struct Slow {
    pub f: SimFlash,
    busy: u32,
    erase_ms: u32,
}

thread_local! {
    /// A pass (or a store job's stretch without one) over this is a failure: the watchdog's 4.4 s at the least,
    /// less what the model leaves out.
    static MAX_MS: Cell<f64> = Cell::new(std::env::var("FERRITE_SOAK_MAX_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(3000.0));
    /// The rig whose UI the store's waits run (SAFE-8.6: the main loop's nested polls).
    static RIG: Cell<*const Rig> = const { Cell::new(std::ptr::null()) };
}

impl Nor for Slow {
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> ferrite_store::Result {
        self.f.read(addr, buf)
    }
    fn start_program(&mut self, addr: u32, data: &[u8]) -> ferrite_store::Result {
        self.busy = 1;
        self.f.start_program(addr, data)
    }
    fn start_erase(&mut self, addr: u32) -> ferrite_store::Result {
        self.busy = self.erase_ms;
        self.f.start_erase(addr)
    }
    fn busy(&mut self) -> ferrite_store::Result<bool> {
        self.busy = self.busy.saturating_sub(1);
        Ok(self.f.busy()? || self.busy > 0)
    }
    fn pause() {
        let r = RIG.get();
        if !r.is_null() {
            // SAFETY: the rig outlives its store's work (`Rig::storage` sets the pointer around it); the UI isn't
            // borrowed there.
            unsafe { &*r }.waited();
        }
    }
    async fn pause_async() {}
}

pub type Store = FlashStore<Slow, RadioData>;

/// The panel: the frame buffer, with the pixels counted.
struct Lcd {
    fb: FrameBuffer,
    px: u64,
}

impl Panel for Lcd {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.fb.window(x0, y0, x1, y1);
    }
    fn push(&mut self, color: u16, count: u32) {
        self.px += count as u64;
        self.fb.push(color, count);
    }
    fn push_buf(&mut self, px: &[u16]) {
        self.px += px.len() as u64;
        self.fb.push_buf(px);
    }
}

/// A port's output: taken by a PC that reads everything, or by one that stopped reading (no room).
struct Out<'a>(&'a mut Vec<u8>, bool);

impl Sink for Out<'_> {
    fn room(&self) -> usize {
        if self.1 { 0 } else { 4096usize.saturating_sub(self.0.len()) }
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// The parts of a pass, as the readback's hang names them (SAFE-8.4).
pub const PARTS: [&str; 8] = ["ports", "link", "aprs", "store", "gps", "draw", "input", "tick"];

/// One pass over [`Rig::note_ms`]: its cost by part (ms on the radio).
#[derive(Clone, Debug)]
pub struct Slowp {
    pub screen: &'static str,
    pub step: String,
    pub ms: f64,
    pub parts: [f64; 8],
    pub reads: u64,
    /// The host's own time over it, µs (work that reads nothing).
    pub cpu_us: u64,
}

enum Tx {
    Idle,
    Clearing(&'static str),
    Keying { at: u32, what: &'static str, refusals: u8 },
    Playing(u32),
}

pub struct Ui {
    pub app: Box<App>,
    pub radio: FakeRadio,
    pub dev: Device,
    pub ports: Box<Ports>,
    lcd: Lcd,
    /// The milliseconds since power-on, all 64 bits (the UI's are the low 32).
    pub t: u64,
    t0: u64,
    drawn_at: u32,
    house_at: u32,
    urgent: bool,
    live: LiveAll,
    /// What each port sends the radio, and what came out.
    pub cable: VecDeque<u8>,
    pub bt: VecDeque<u8>,
    pub cable_out: Vec<u8>,
    pub bt_out: Vec<u8>,
    /// The PC stopped reading.
    pub deaf: bool,
    /// Frames, pages, ACARS blocks and fixes waiting for their turn.
    pub frames: VecDeque<Vec<u8>>,
    pub pages: VecDeque<ferrite_core::decoders::Page>,
    pub acars: VecDeque<Vec<u8>>,
    pub fix: Option<GpsFix>,
    pub sky: Option<GpsSky>,
    clock: Option<(u32, u32)>,
    store_time: u32,
    arrival: ferrite_app::gpsdata::Arrival,
    tx: Tx,
    clear: ClearWait,
    last_s: u32,
    seed: u32,
    /// The passes over `note_ms`, and the current step's name.
    pub slow: Vec<Slowp>,
    pub note_ms: f64,
    pub step: String,
    mark: (u64, u64, u64),
    parts: [f64; 8],
    pub passes: u64,
    pub off: bool,
}

pub struct Rig {
    pub store: &'static Store,
    pub ui: RefCell<Ui>,
    /// The power goes after this many more flash operations.
    pub cut_in: Cell<Option<u64>>,
    /// The erase's length in waits; a UI pass every so many waits.
    pub erase_ms: Cell<u32>,
    waits: Cell<u32>,
    pub ms: Cell<u32>,
    /// The store's longest time in one job without letting the UI run (ms on the radio), and its job.
    pub job_worst: RefCell<(f64, String)>,
    job_mark: Cell<(u64, u64)>,
    job_name: RefCell<String>,
}

fn thread_us() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a plain call filling `t`.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

fn mount(f: SimFlash) -> &'static Store {
    // Mounted with nothing to wait on (no rig yet), then slow.
    let s: &'static Store = Box::leak(Box::new(FlashStore::mount(Slow { f, busy: 0, erase_ms: 1 }, RadioData::new())));
    s.set_deferred(true);
    s
}

fn event(src: Src, freq: ferrite_core::freq::Freq10, name: &[u8], text: &[u8]) -> Event {
    Event { part: 0, src, ago_s: 0, freq, slot: 2, unread: true, id: 0, x: 0, y: 0, pos: None, name: Buf::from(name), text: Buf::from(text) }
}

/// The UI task's start (`ui::task`, from the mount to the loop).
fn power_on(store: &'static Store, t: u64) -> Ui {
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    store.heard_rows(ferrite_app::aprs::HEARD_MAX as usize, &mut |s, seq| store.extra.aprs.restore(&s, seq, (t / 1000) as u32));
    if let Some(n) = store.last_sent_id() {
        store.extra.aprs.after_id(n);
    }
    store.load_settings(set);
    let mut app = Box::new(App::new(set, Box::leak(Box::new(ferrite_app::screens::alert::AlertInfo::NONE))));
    let sats = ferrite_core::sat::data::Live::new(ferrite_store::sats::StoreSats(store));
    app.sat_attach(Box::leak(Box::new(sats)));
    store.restore(&mut app);
    if store.first_boot() {
        app.first_boot();
    } else {
        app.power_on(true);
    }
    app.redraw_all();
    Ui {
        app,
        radio: FakeRadio::new(),
        dev: Device { tx_built: true, battery_pct: 100, battery_settling: true, ..Default::default() },
        ports: Box::new(Ports::new()),
        lcd: Lcd { fb: FrameBuffer::new(), px: 0 },
        t,
        t0: t,
        drawn_at: t as u32,
        house_at: t as u32,
        urgent: true,
        live: LiveAll::default(),
        cable: VecDeque::new(),
        bt: VecDeque::new(),
        cable_out: Vec::new(),
        bt_out: Vec::new(),
        deaf: false,
        frames: VecDeque::new(),
        pages: VecDeque::new(),
        acars: VecDeque::new(),
        fix: None,
        sky: None,
        clock: None,
        store_time: 0,
        arrival: Default::default(),
        tx: Tx::Idle,
        clear: ClearWait::default(),
        last_s: u32::MAX,
        seed: 0x2545_F491,
        slow: Vec::new(),
        note_ms: 100.0,
        step: String::new(),
        mark: (0, 0, 0),
        parts: [0.0; 8],
        passes: 0,
        off: false,
    }
}

impl Ui {
    pub fn now(&self) -> u32 {
        self.t as u32
    }

    /// The part `i` ends: its reads and pixels since the last end.
    fn sec(&mut self, store: &Store, i: usize) {
        let n = store.nor();
        let (r, b, p) = (n.f.reads, n.f.read_bytes, self.lcd.px);
        self.parts[i] += ((r - self.mark.0) as f64 * READ_US + (b - self.mark.1) as f64 * BYTE_US + (p - self.mark.2) as f64 * PIXEL_US) / 1000.0;
        self.mark = (r, b, p);
    }

    fn apply(&mut self, store: &Store) {
        while let Some(w) = self.app.pop_write() {
            if !store.apply(w) && store.queue_full() {
                self.app.keep_write(w); // CHAN-38
                break;
            }
        }
    }

    fn random(&mut self) -> u8 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as u8
    }

    /// One turn of the UI task's loop; what wakes it (`wake`) is handled where the firmware handles it, after the
    /// draw. The clock then moves on by what the pass would have taken on the radio.
    pub fn pass(&mut self, store: &'static Store, wake: Option<Wake>) {
        let (cpu, before) = (thread_us(), store.nor().f.reads);
        {
            let n = store.nor();
            self.mark = (n.f.reads, n.f.read_bytes, self.lcd.px);
        }
        self.parts = [0.0; 8];
        self.passes += 1;
        ferrite_core::watch::set_aprs_first(self.app.settings().aprs_share == 0);
        let now = self.now();
        let house = now.wrapping_sub(self.house_at) >= 1000;
        if house {
            self.house_at = now;
        }
        let mut fed = false;
        for port in [Port::Cable, Port::Bt] {
            let mut n = 0;
            // the rings hold what came since the last pass (1 KB at most)
            while n < 1024 && self.ports.ready_for(port) {
                let q = if port == Port::Cable { &mut self.cable } else { &mut self.bt };
                let Some(b) = q.pop_front() else { break };
                (n, fed) = (n + 1, true);
                match self.ports.route(&self.app, port, b, now) {
                    To::Kiss => {}
                    to => self.ports.feed(&mut self.app, store, &self.dev, &self.live, to, b, now),
                }
                self.apply(store);
            }
        }
        if house {
            self.app.battery_shown(self.dev.battery_pct, self.dev.battery_settling);
        }
        self.sec(store, 0);
        self.dev.spkmic = false;
        self.dev.selftest.ssb_patch = Data::ssb(store).is_some();
        if fed || house || self.ports.busy() || self.ports.live(&self.app, now) {
            self.ports.poll(&mut self.app, store, &self.dev, &self.live, now, &mut Out(&mut self.cable_out, self.deaf), &mut Out(&mut self.bt_out, false));
        }
        let _ = (self.ports.take_baud(), self.ports.take_bt_baud(), self.ports.take_restore());
        if let Some(r) = self.ports.debug_req() {
            let a = self.radio.debug(r);
            self.ports.debug_answer(a);
        }
        if self.ports.take_reboot() {
            self.off = true;
        }
        self.dev.bt = self.ports.bt_connected(&self.app, now);
        self.dev.link = ferrite_core::msg::LinkLive { cable: self.ports.link_on(Port::Cable, now), baud_100: 4608, write_pct: self.ports.progress() };
        self.app.cable_link = self.dev.link.cable;
        self.sec(store, 1);
        if house || !matches!(self.tx, Tx::Idle) || !self.frames.is_empty() {
            self.aprs(store, now);
        }
        if house || !self.pages.is_empty() {
            while let Some(p) = self.pages.pop_front() {
                if let Some(e) = self.app.pager_hit(&p, &self.live, store) {
                    if store.log(&e) {
                        ferrite_app::pager::log_parts(&e, &p, &mut |c| store.log(c));
                    }
                }
            }
        }
        while let Some(f) = self.acars.pop_front() {
            self.app.acars_heard(store, &f);
        }
        self.app.acars_tick(store);
        self.sec(store, 2);
        while let Some(c) = self.app.pop_cmd() {
            self.radio.cmd(c);
        }
        self.apply(store);
        if house {
            store.autosave(now, &self.app);
        }
        if self.app.take_power_off() {
            self.off = true;
        }
        self.sec(store, 3);
        if house {
            self.gps(store, now);
        }
        self.sec(store, 4);
        let frame_min = if self.app.low_power() { 1000 } else { 50 };
        if self.app.backlight_duty() != 0 && (self.urgent || now.wrapping_sub(self.drawn_at) >= frame_min) {
            self.app.render(&mut self.lcd, &self.live, &self.dev, store);
            (self.drawn_at, self.urgent) = (now, false);
        }
        self.app.leds(&self.live, &self.dev);
        self.sec(store, 5);
        // the wake: input, a snapshot, an alert
        let radio_s = ((self.t - self.t0) as f64 / 1000.0) as f32; // the fake counts from its own power-on
        self.radio.step(radio_s, self.app.active());
        self.live = self.radio.live;
        if let Some(a) = self.radio.take_same() {
            self.alert(store, &a);
        }
        self.urgent |= wake.is_some();
        match wake {
            Some(Wake::Down(k)) => self.app.key_down(k, now, store),
            Some(Wake::Up(k)) => self.app.key_up(k, now, store),
            Some(Wake::Knob(d)) => self.app.knob(d, now, store),
            Some(Wake::Alert(a)) => self.alert(store, &a),
            None => {}
        }
        self.sec(store, 6);
        self.app.tick(now, &self.live, store);
        if self.app.sat_busy() {
            let mut n = 0;
            self.app.sat_work(&mut || {
                n += 1;
                n < 20
            });
        }
        self.sec(store, 7);
        let ms: f64 = self.parts.iter().sum();
        let cpu_us = thread_us() - cpu;
        if ms >= self.note_ms || cpu_us > 20_000 {
            let reads = store.nor().f.reads - before;
            self.slow.push(Slowp { screen: self.app.screen().name(), step: self.step.clone(), ms, parts: self.parts, reads, cpu_us });
        }
        self.t += ms as u64;
        if ms > MAX_MS.get() {
            let part = (0..8).max_by(|&a, &b| self.parts[a].total_cmp(&self.parts[b])).unwrap();
            panic!("a pass of {ms:.0} ms, {} reads at {}/{}", store.nor().f.reads - before, self.app.screen().name(), PARTS[part]);
        }
    }

    fn alert(&mut self, store: &Store, a: &ferrite_core::msg::SameDecoded) {
        self.app.same_alert(&a.header, a.slot, a.freq);
        if self.app.settings().same_on() {
            let name = ferrite_core::same::event_name(&a.header.event).unwrap_or("Alert");
            store.log(&event(Src::Same, a.freq, name.as_bytes(), &a.header.event));
        }
    }

    /// `Aprs::poll` (firmware/src/tasks/aprs.rs), without KISS.
    fn aprs(&mut self, store: &Store, now: u32) {
        let extra = &store.extra;
        let app = &mut *self.app;
        extra.aprs.readings(self.dev.battery_mv, self.dev.mcu_temp, app.aprs_freq());
        let me = app.aprs_call();
        extra.set_callsign(me.as_bytes());
        let send = app.aprs_sending();
        let paused = app.auto_tx_paused();
        if app.frames_on() {
            if app.frame_to_send().is_some() {
                app.frame_sent();
            }
        } else {
            app.drop_frame();
        }
        let now_s = (self.t / 1000) as u32;
        while let Some(f) = self.frames.pop_front() {
            if !app.aprs_decoding() {
                continue;
            }
            let f = &f[..f.len().min(FRAME_MAX)];
            if app.frames_on() {
                app.frame_heard(f);
            }
            let rx = extra.aprs.receive(f, now_s, app.aprs_rx_call().as_bytes(), &store.aprs_cfg());
            if let Some(s) = Data::station(store, 0).filter(|_| rx.row) {
                store.heard_row(&s);
            }
            if let Some((from, text)) = rx.inbound.filter(|(f, t)| !store.message_heard(f.as_bytes(), rx.inbound_id.as_bytes(), t.as_bytes())) {
                app.notify_message(from.as_bytes(), text.as_bytes());
                store.message_to_us(from.as_bytes(), text.as_bytes(), rx.inbound_id.as_bytes(), rx.inbound_to.as_bytes());
                store.log(&event(Src::Aprs, app.aprs_freq(), from.as_bytes(), text.as_bytes()));
            }
            if let Some((from, to, text)) = rx.notice {
                app.notify_notice(from.as_bytes(), to.as_bytes(), text.as_bytes());
                store.log(&event(Src::Aprs, app.aprs_freq(), from.as_bytes(), text.as_bytes()));
            }
            if let Some((peer, text, st)) = rx.state {
                store.message_state(peer.as_bytes(), text.as_bytes(), st);
                if st == MsgState::Rejected {
                    msgs::rejected(app, peer.as_bytes());
                }
            }
            if let Some(by) = rx.echo {
                msgs::digipeated(app, by.as_bytes());
                store.log(&event(Src::Aprs, app.aprs_freq(), by.as_bytes(), b"digipeated our frame"));
            }
            if rx.changed || rx.state.is_some() {
                extra.changed();
            }
        }
        if let Some(to) = extra.aprs.reply_now(now_s) {
            let cfg = store.aprs_cfg();
            if !me.is_empty() && extra.aprs.room() && store.message_in(false, to.as_bytes(), cfg.reply_text(), 0) {
                extra.aprs.send(to.as_bytes(), cfg.reply_text());
            }
        }
        match self.tx {
            Tx::Clearing(what) if !send.may_send(what) => self.tx = Tx::Idle,
            Tx::Clearing(_) if app.tx_busy() || paused => {}
            Tx::Clearing(what) => {
                let busy = self.live.slots[2].carrier;
                let power = store.aprs_cfg().power;
                let r = self.random();
                match self.clear.poll(now, busy, r) {
                    Clear::Wait => {}
                    Clear::Send => {
                        self.tx = if transmit::data_key(&mut self.app, 2, power, what.as_bytes()) { Tx::Keying { at: now, what, refusals: self.live.tx.refusals } } else { Tx::Idle };
                    }
                    Clear::GiveUp => {
                        transmit::not_sent(&mut self.app, what.as_bytes(), b"channel busy");
                        self.tx = Tx::Idle;
                    }
                }
            }
            Tx::Keying { at, what, refusals } => {
                if self.live.tx.keyed && self.live.tx.slot == 2 {
                    if what == "Beacon" {
                        extra.aprs.beacon_sent(now_s);
                        extra.changed();
                    }
                    self.tx = Tx::Playing(now);
                } else if let Some(why) = transmit::data_refused(&self.live.tx, refusals) {
                    transmit::data_unkey(app, 2);
                    transmit::not_sent(app, what.as_bytes(), transmit::short(why).as_bytes());
                    self.tx = Tx::Idle;
                } else if now.wrapping_sub(at) > 1500 {
                    transmit::data_unkey(app, 2);
                    self.tx = Tx::Idle;
                }
            }
            Tx::Playing(at) if now.wrapping_sub(at) > 700 => {
                transmit::data_unkey(app, 2);
                self.tx = Tx::Idle;
            }
            Tx::Playing(_) => {}
            Tx::Idle if now_s != self.last_s => {
                self.last_s = now_s;
                if paused {
                    return extra.aprs.paused();
                }
                let relay_ok = ferrite_core::txplan::relay_ok(app.aprs_freq(), app.aprs_freq());
                let cfg = store.aprs_cfg();
                let mut out = [0u8; FRAME_MAX];
                let t = extra.aprs.tick(now_s, send, relay_ok, me.as_bytes(), app.beacon_fix(extra.fix()), &cfg, &mut out);
                for (peer, text, st) in t.states.into_iter().flatten() {
                    store.message_state(peer.as_bytes(), text.as_bytes(), st);
                }
                if t.changed {
                    extra.changed();
                }
                if t.len > 0 {
                    self.clear.start(now);
                    self.tx = Tx::Clearing(t.what);
                }
            }
            Tx::Idle => {}
        }
    }

    /// `GpsUi::step` (firmware/src/tasks/gps.rs).
    fn gps(&mut self, store: &Store, now: u32) {
        let g = &store.extra.gps;
        if let Some(f) = self.fix.take() {
            g.set_fix(f);
        }
        if let Some(s) = self.sky.take() {
            g.set_sky(s);
        }
        g.tick(now);
        let app = &mut *self.app;
        let set = app.settings();
        g.set_fixed(set.fixed_on.then_some(set.fixed));
        g.set_enabled(set.gps != ferrite_app::settings::GPS_OFF && !app.low_power());
        let alarm = self.arrival.armed(ferrite_app::gpsdata::arrival_radius_m(app.settings()));
        ferrite_app::gpsdata::auto_step(app, store.data(), alarm, now);
        (self.dev.gps, self.dev.sats) = g.state();
        ferrite_app::gpsdata::demand(app, store.data(), alarm, now);
        if let Some(u) = app.take_clock_set() {
            (self.clock, self.store_time) = (Some((u, now)), 0);
        }
        let set = app.settings();
        if set.clock_gps {
            if let Some(u) = g.utc_now() {
                self.clock = Some((u, now));
            }
        }
        let utc = self.clock.map(|(u, at)| u.wrapping_add(now.wrapping_sub(at) / 1000));
        let by_gps = set.clock_gps && g.utc_now().is_some();
        app.sat_clock(utc, by_gps, g.fix().map(|f| (f.pos.lat, f.pos.lon, f.alt_m)));
        let set = app.settings();
        match utc {
            Some(u) => {
                let (min, is_utc) = ferrite_app::gpsdata::local_clock(u, set.tz);
                (self.dev.clock_min, self.dev.utc) = (Some(min), is_utc);
                if self.store_time == 0 || u.wrapping_sub(self.store_time) >= 600 {
                    store.set_time(u);
                    if self.store_time == 0 {
                        store.heard_rows(ferrite_app::aprs::HEARD_MAX as usize, &mut |s, seq| store.extra.aprs.restore(&s, seq, now / 1000));
                    }
                    self.store_time = u;
                }
            }
            None => (self.dev.clock_min, self.dev.utc) = (None, false),
        }
        if let ferrite_app::Screen::Gps(s) = app.screen() {
            if s.page == ferrite_app::screens::gps::Page::Go {
                self.arrival.target(store.data().waypoint(s.cur.sel).map(|w| (s.cur.sel, w.pos)));
            }
        }
        let radius = ferrite_app::gpsdata::arrival_radius_m(set);
        if let Some(here) = g.fix().filter(|f| f.age_s != ferrite_app::gpsdata::FIXED_AGE && (f.age_s as u32) * 1000 < ferrite_app::gpsdata::STALE_MS).map(|f| f.pos) {
            if let Some((i, m)) = self.arrival.check(here, radius) {
                if let Some(w) = store.data().waypoint(i) {
                    app.notify(w.name.as_bytes(), format!("Arrived, {m} m").as_bytes(), false);
                    store.log(&event(Src::Gps, 0, w.name.as_bytes(), b"Arrived"));
                }
            }
        }
    }
}

/// What woke the UI task.
#[derive(Clone, Copy)]
pub enum Wake {
    Down(Key),
    Up(Key),
    Knob(i8),
    Alert(ferrite_core::msg::SameDecoded),
}

impl Rig {
    /// A radio switched on with `flash`, its milliseconds starting at `t0`.
    pub fn new(flash: SimFlash, t0: u64) -> Box<Rig> {
        let store = mount(flash);
        Box::new(Rig { store, ui: RefCell::new(power_on(store, t0)), cut_in: Cell::new(None), erase_ms: Cell::new(12), waits: Cell::new(0), ms: Cell::new(20), job_worst: RefCell::new((0.0, String::new())), job_mark: Cell::new((0, 0)), job_name: RefCell::new(String::new()) })
    }

    pub fn name_step(&self, s: String) {
        self.ui.borrow_mut().step = s;
    }

    /// A pass, then the main loop's store work: one job.
    pub fn turn(&self, wake: Option<Wake>) {
        self.ui.borrow_mut().pass(self.store, wake);
        self.storage(1);
        self.ui.borrow_mut().t += self.ms.get() as u64;
    }

    pub fn wait(&self, ms: u32) {
        let end = self.ui.borrow().t + ms as u64;
        while self.ui.borrow().t < end {
            self.turn(None);
        }
    }

    fn job_stretch(&self) {
        let n = self.store.nor();
        let (r, b) = self.job_mark.get();
        let ms = ((n.f.reads - r) as f64 * READ_US + (n.f.read_bytes - b) as f64 * BYTE_US) / 1000.0;
        let mut w = self.job_worst.borrow_mut();
        if ms > w.0 {
            *w = (ms, self.job_name.borrow().clone());
        }
        // the main loop runs nothing else meanwhile, the watchdog's feeding included
        if ms > MAX_MS.get() {
            panic!("a pass of {ms:.0} ms, {} reads at store/{}", n.f.reads - r, self.job_name.borrow());
        }
    }

    fn job_marked(&self) {
        let n = self.store.nor();
        self.job_mark.set((n.f.reads, n.f.read_bytes));
    }

    /// Up to `n` queued writes, the UI running in their waits; a cut that comes in one ends in a power cycle.
    pub fn storage(&self, n: usize) {
        for _ in 0..n {
            let Some(j) = self.store.next_job() else { return };
            {
                let mut c = self.store.nor();
                c.erase_ms = self.erase_ms.get();
                if let Some(k) = self.cut_in.take() {
                    c.f.cut_at = Some(c.f.ops + k.max(1));
                }
            }
            *self.job_name.borrow_mut() = job_name(&j);
            self.job_marked();
            RIG.set(self);
            let _ = self.store.run(j);
            RIG.set(std::ptr::null());
            self.job_stretch();
        }
    }

    /// The store's 1 ms wait: time passes, and a UI pass runs in it now and then.
    fn waited(&self) {
        self.job_stretch();
        self.waits.set(self.waits.get() + 1);
        let every = self.waits.get().is_multiple_of(5);
        {
            let mut u = self.ui.borrow_mut();
            u.t += 1;
            if every {
                u.pass(self.store, None);
            }
        }
        self.job_marked();
    }

    /// The power gone (a cut, the switch, a restart) and back: the store mounted again from its chip. Returns the new
    /// radio; the clock goes on from `t0`.
    pub fn power_cycle(self: Box<Self>, t0: u64) -> Box<Rig> {
        let mut f = std::mem::take(&mut self.store.nor().f);
        f.power_on();
        let slow = std::mem::take(&mut self.ui.borrow_mut().slow);
        let r = Rig::new(f, t0);
        r.ui.borrow_mut().slow = slow;
        *r.job_worst.borrow_mut() = self.job_worst.borrow().clone();
        r
    }

    pub fn dead(&self) -> bool {
        self.store.nor().f.dead
    }
}

fn job_name(j: &ferrite_store::store::Job) -> String {
    use ferrite_store::store::Job::*;
    match j {
        Write(_) => "channel write".into(),
        Op(ferrite_app::data::Op::DeleteZone(_)) => "delete a zone".into(),
        Op(ferrite_app::data::Op::DeleteChannel(_)) => "delete a channel".into(),
        Op(ferrite_app::data::Op::Wipe) => "wipe".into(),
        Op(o) => format!("op {:?}", std::mem::discriminant(o)),
        Counts => "zone counts".into(),
        Save { .. } => "settings".into(),
        Log(_) => "log".into(),
        Msg { .. } | MsgState { .. } | MsgDelete { .. } => "message".into(),
        Heard(_) => "heard".into(),
        Waypoint(_) | DeleteWaypoint(_) | SetWaypoint(..) => "waypoint".into(),
        Contact(_) | DeleteContact(_) => "contact".into(),
        _ => "other".into(),
    }
}

/// A TNC2 line as an AX.25 frame (no FCS).
pub fn frame(line: &[u8]) -> Option<Vec<u8>> {
    let t = Tnc2::split(line)?;
    let path: Vec<Address> = t.path.split(|&c| c == b',').filter(|p| !p.is_empty()).map(Address::from_text).collect::<Option<_>>()?;
    let f = Frame::new(Address::from_text(t.src)?, Address::from_text(t.dest)?, &path, t.info)?;
    let mut out = vec![0u8; f.len()];
    f.write(&mut out)?;
    Some(out)
}
