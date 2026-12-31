//! The two remote ports, the programming cable and Bluetooth (manual chapters 26, 29 and 37, roadmap 3d), and
//! what runs on them: the terminal ([`Term`]), the link protocol ([`Session`]) and the KISS TNC. The firmware
//! and the simulators feed both ports' bytes through here, so both run the same rules.
//!
//! - **A link session on each port, at the same time** (LINK-28, decision 152): the cable's and Bluetooth's sessions
//!   are independent (their frames, `HELLO`, PIN, running `CMD`, write session). What they share is made safe here:
//!   writes are serialised (a `WRITE`, `DELETE` or `BEGIN` from one port while the other is mid-write answers
//!   `busy`), remote PTT has one keyer at a time (the other port's key-up and keepalives are refused; either may
//!   send `KEY` off), and the firmware's debug requests go one at a time.
//! - **One terminal**, held by one port at a time (RAM: a second terminal state isn't worth it; the link's `CMD`
//!   runs the same command lines on either port). The cable always wins: physical access (LINK-7), and the way
//!   back if a phone left it open. Bluetooth takes it when the cable's terminal is closed; while the cable has
//!   it, Bluetooth's terminal bytes are dropped. A link session never takes or blocks the terminal.
//! - **KISS** needs neither, so it runs on its port alongside the other one (KISS-6): the cable by 0 9 2 3 on
//!   KISS or 0 5 8 on Cable, Bluetooth by 0 5 8 on Bluetooth. Its bytes go back to the caller.
//! - **Trust:** the cable is trusted (TERM-3, LINK-7). On Bluetooth, while the radio's PIN lock is on, the
//!   terminal and the link each ask for the PIN first (LINK-30); `BAUD` takes only its two rates (LINK-15.1, LINK-25).
//! - **A Bluetooth connection** ends when it has been quiet for [`BT_IDLE_MS`]: the module tells the radio
//!   nothing about connects (it is a transparent bridge, LINK-25), so silence is the only sign the phone left.
//!   Its terminal closes, its link session starts over, and the PIN it gave ends with it.

#[cfg(feature = "flavour-hiram")]
use crate::cat_hiram::Cat;
use crate::chan::ChannelStore;
use crate::link::{self, Route, Session};
use crate::term::{Sink, Term};
use crate::App;
use ferrite_core::msg::{DebugAns, DebugReq, Device, LiveAll};

/// Bluetooth's only rate (LINK-25, decision 152): the module's resting 9600.
pub use ferrite_core::link::BT_BAUD;
/// A Bluetooth connection is taken as over after this long with no byte from it.
pub const BT_IDLE_MS: u32 = 120_000;
/// A debug request waits this long for the firmware's answer before another may go (the asking command gives up
/// after [`crate::term::debug::ANSWER_MS`]).
const DEBUG_WAIT_MS: u32 = 2_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Cable,
    Bt,
}

impl Port {
    /// The port's index in [`Ports::links`]: 0 the cable, 1 Bluetooth.
    pub const fn i(self) -> usize {
        match self {
            Port::Cable => 0,
            Port::Bt => 1,
        }
    }
}

/// Where a byte from a port goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Term,
    /// That port's link session.
    Link(Port),
    /// The KISS TNC has this port (KISS-6): the caller's KISS decoder.
    Kiss,
    /// Optional Kenwood TS-480 ASCII CAT on the USB cable (for N1MM+, Hamlib, etc.).
    #[cfg(feature = "flavour-hiram")]
    Cat,
    /// The cable holds the terminal: a Bluetooth terminal byte, dropped.
    Drop,
}

/// Who asked the debug request in flight (TERM-21, LINK-34).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asker {
    Term,
    Link(usize),
}

pub struct Ports {
    pub term: Term,
    /// One link session per port (LINK-28): the cable's (trusted) and Bluetooth's.
    pub links: [Session; 2],
    /// Which port holds the terminal now.
    owner: Port,
    /// When Bluetooth last sent a byte, and whether it has since the connection started.
    bt_last: u32,
    bt_seen: bool,
    /// PWR-26.2: when the cable last sent a byte (None: never).
    cable_last: Option<u32>,
    /// Bluetooth terminal bytes dropped while the cable held the terminal.
    pub dropped: u32,
    /// The debug request in flight: who asked, and when.
    dbg: Option<(Asker, u32)>,
    now: u32,
    /// Live View (LINK-47): what the PC has of the UI, for the one session that has it (the newest subscription;
    /// one at a time, 1.4 KB).
    ui: ferrite_core::liveview::Track,
    ui_owner: Option<usize>,
    /// LINK-51: the one compression block, for the first session that asks (2.6 KB of windows, 0.5 KB of frames).
    z: link::z::Zip,
    /// LINK-13.4: when the last receive-audio frame (a block or a keep-alive) went, and blocks not sent for want of
    /// room in the cable's send ring.
    audio_at: u32,
    audio_noroom: u32,
    /// Optional Kenwood TS-480 ASCII CAT parser on the USB cable.
    #[cfg(feature = "flavour-hiram")]
    cat: Cat,
}

/// LINK-13.4: a keep-alive this often while nothing is heard (the PC knows the stream is still there).
pub const AUDIO_KEEPALIVE_MS: u32 = 1_000;

impl Default for Ports {
    fn default() -> Self {
        Self::new()
    }
}

impl Ports {
    pub const fn new() -> Self {
        let mut bt = Session::new(false);
        bt.set_max_baud(0); // LINK-15.1: Bluetooth's `BAUD` takes only the module's two rates
        Ports {
            term: Term::new(),
            links: [Session::new(true), bt],
            owner: Port::Cable,
            bt_last: 0,
            bt_seen: false,
            cable_last: None,
            dropped: 0,
            dbg: None,
            now: 0,
            ui: ferrite_core::liveview::Track::new(),
            ui_owner: None,
            z: link::z::Zip::new(),
            audio_at: 0,
            audio_noroom: 0,
            #[cfg(feature = "flavour-hiram")]
            cat: Cat::new(),
        }
    }

    /// Initialize `Ports` directly in static `.bss` storage (avoids ~8.4 KB of `.data` in flash).
    ///
    /// # Safety
    /// `dst` must point to valid, aligned, writable `'static` storage for `Self`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) -> &'static mut Self {
        use core::ptr::addr_of_mut;
        unsafe {
            core::ptr::write_bytes(dst, 0, 1);
            addr_of_mut!((*dst).term).write(Term::new());
            let mut bt = Session::new(false);
            bt.set_max_baud(0);
            addr_of_mut!((*dst).links).write([Session::new(true), bt]);
            addr_of_mut!((*dst).owner).write(Port::Cable);
            addr_of_mut!((*dst).cable_last).write(None);
            addr_of_mut!((*dst).dbg).write(None);
            addr_of_mut!((*dst).ui).write(ferrite_core::liveview::Track::new());
            addr_of_mut!((*dst).ui_owner).write(None);
            addr_of_mut!((*dst).z).write(link::z::Zip::new());
            #[cfg(feature = "flavour-hiram")]
            addr_of_mut!((*dst).cat).write(Cat::new());
            &mut *dst
        }
    }

    /// LINK-13.4: blocks not sent for want of room in the cable's send ring (the bench's readback).
    pub fn audio_noroom(&self) -> u32 {
        self.audio_noroom
    }

    /// LINK-13.4: the cable's session asked for receive audio (the caller's tick is short enough to take its blocks).
    pub fn listening(&self) -> bool {
        self.links[0].listening()
    }

    /// LINK-13.4, LINK-13.5: what the cable's session listens to (the `AUDIO` mode: 0 nothing; asked for, and still
    /// active): the caller runs the capture and hands its µ-law blocks to [`Ports::audio`] only
    /// while this is 1.
    pub fn audio_wanted(&mut self, now: u32) -> u8 {
        self.links[0].audio_on(now)
    }

    /// LINK-13.4: one block of receive audio for the cable's session: sent while a slot's squelch is open
    /// (with the slot heard), else only a keep-alive each [`AUDIO_KEEPALIVE_MS`]; nothing unless it listens.
    pub fn audio(&mut self, blk: &ferrite_core::rxaudio::Block, live: &LiveAll, now: u32, cable: &mut impl Sink) {
        use ferrite_core::rxaudio::{NO_SLOT, SQ_OPEN};
        if self.links[0].audio_on(now) != 1 {
            return; // LINK-13.9: the raw stream is the DSP task's alone
        }
        match live.slots.iter().position(|s| s.squelch_open) {
            Some(slot) => {
                if !self.links[0].audio_out(slot as u8, SQ_OPEN, Some(blk), cable) {
                    self.audio_noroom += 1;
                }
                self.audio_at = now;
            }
            None if now.wrapping_sub(self.audio_at) >= AUDIO_KEEPALIVE_MS => {
                self.links[0].audio_out(NO_SLOT, 0, None, cable);
                self.audio_at = now;
            }
            None => {}
        }
    }

    /// Bluetooth runs at its unlocked rate now (LINK-25.1): the Live View's rate cap follows (LINK-19.5).
    pub fn set_bt_fast(&mut self, fast: bool) {
        self.links[1].fast = fast;
    }

    /// True while a Ferrite Link session is active on the Bluetooth port.
    pub fn bt_link_active(&self, now: u32) -> bool {
        self.links[Port::Bt.i()].active(now)
    }

    /// The fastest cable rate the caller's UART runs within 2 % (LINK-11).
    pub fn set_cable_max_baud(&mut self, b: u32) {
        self.links[0].set_max_baud(b);
    }

    /// Which port holds the terminal now.
    pub fn owner(&self) -> Port {
        self.owner
    }

    /// `port` takes another byte now (TERM-4, TERM-13: a whole line or frame waits for the store).
    pub fn ready_for(&self, port: Port) -> bool {
        self.links[port.i()].ready() && (self.owner != port || self.term.ready())
    }

    /// Both ports take another byte now.
    pub fn ready(&self) -> bool {
        self.term.ready() && self.links.iter().all(|l| l.ready())
    }

    /// The terminal or a session has work waiting: poll again soon.
    pub fn busy(&self) -> bool {
        self.term.busy() || !self.ready() || self.links.iter().any(|l| l.events_waiting())
    }

    /// The terminal moves to `port`: a fresh one (the other port's closes).
    fn switch(&mut self, port: Port) {
        self.owner = port;
        self.term = Term::new();
        self.term.set_bluetooth(port == Port::Bt);
    }

    /// Where byte `b` from `port` goes (TERM-2 on the cable; auto on Bluetooth). A terminal byte may move the
    /// terminal to `port`: always for the cable, for Bluetooth when the cable's terminal is closed. Link frames go
    /// to the port's own session (LINK-28).
    pub fn route(&mut self, app: &App, port: Port, b: u8, now: u32) -> To {
        if port == Port::Bt {
            (self.bt_last, self.bt_seen) = (now, true);
        } else {
            self.cable_last = Some(now);
        }
        let kiss = match port {
            Port::Cable => app.set.kiss_on_cable(),
            Port::Bt => app.set.kiss_on_bt(),
        };
        if kiss {
            return To::Kiss;
        }
        let mode = if port == Port::Cable { app.set.cable_port } else { 0 };
        #[cfg(feature = "hiram-sat-flight")]
        if port == Port::Cable && matches!(app.screen, crate::Screen::HiramSat(_)) {
            return To::Link(Port::Cable);
        }
        match link::route(mode, self.links[port.i()].active(now), b) {
            Route::Link => To::Link(port),
            Route::Term => {
                #[cfg(feature = "flavour-hiram")]
                {
                    let cat_match = match app.rtcw.cat_port {
                        crate::rtcw::CatPort::Off => false,
                        crate::rtcw::CatPort::Usb => port == Port::Cable,
                        crate::rtcw::CatPort::Bt => port == Port::Bt,
                    };
                    if cat_match {
                        return To::Cat;
                    }
                }
                if port != self.owner {
                    if port == Port::Bt && self.term.on() {
                        self.dropped = self.dropped.wrapping_add(1);
                        return To::Drop;
                    }
                    self.switch(port);
                }
                To::Term
            }
        }
    }

    /// A routed byte to the terminal or a link session (call the App's `pop_write` after each: a channel edit
    /// writes one channel per key).
    #[inline(never)]
    pub fn feed<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, live: &LiveAll, to: To, b: u8, now: u32) {
        match to {
            To::Term => self.term.feed(app, b, now, store, dev, live),
            To::Link(p) if self.z.owner == Some(p.i()) => {
                let s = &mut self.links[p.i()];
                self.z.take(b, &mut |c| s.feed(c, now)); // LINK-51: decoded, then the session's as ever
            }
            To::Link(p) => self.links[p.i()].feed(b, now),
            #[cfg(feature = "flavour-hiram")]
            To::Cat => self.cat.feed(app, live, b),
            To::Kiss | To::Drop => {}
        }
    }

    /// The terminal redrawn into its port's output and each session's waiting frame answered into its own. Ends a
    /// Bluetooth connection gone quiet; a Bluetooth terminal asks for the PIN while the PIN lock is on (LINK-30).
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub fn poll<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, live: &LiveAll, now: u32, cable: &mut impl Sink, bt: &mut impl Sink) {
        self.now = now;
        // LINK-83: a session that subscribed to frames means the app is the APRS engine, so the radio's own engine
        // is suspended while it holds (KISS-10's rule); the subscription ends with the session, as every one does.
        let frames = self.links.iter().any(|l| l.frames() && l.active(now));
        app.link_frames.set_on(frames);
        if self.bt_seen && (now.wrapping_sub(self.bt_last) >= BT_IDLE_MS || !app.set.bt) {
            self.bt_seen = false;
            if self.owner == Port::Bt {
                self.switch(Port::Cable);
            }
            self.links[1].set_port(false, 0); // LINK-29: the next connection starts over (its PIN too)
        }
        self.term.set_pin_needed(self.owner == Port::Bt && app.pin_required());
        match self.owner {
            Port::Cable => self.term.poll(app, store, dev, live, now, cable),
            Port::Bt => self.term.poll(app, store, dev, live, now, bt),
        }
        #[cfg(feature = "flavour-hiram")]
        match app.rtcw.cat_port {
            crate::rtcw::CatPort::Bt => self.cat.drain(bt),
            _ => self.cat.drain(cable),
        }
        // LINK-28: writes one port at a time; each session hears whether the other is mid-write.
        let writing = [self.links[0].writing(), self.links[1].writing()];
        self.links[0].set_other_writing(writing[1]);
        self.links[1].set_other_writing(writing[0]);
        // LINK-51: the block's owner gives it back when its session ends or goes quiet; it is free for whoever asks.
        if let Some(o) = self.z.owner.filter(|&o| !self.links[o].lz || !self.links[o].active(now)) {
            self.links[o].lz = false;
            self.z.owner = None;
            self.z.reset();
        }
        for i in 0..2 {
            self.links[i].lz_free = self.z.owner.is_none_or(|o| o == i);
        }
        #[cfg(feature = "flavour-hiram")]
        {
            let (zcrc, zlz) = self.z.diag_counts();
            link::voice_tx_update_proto_diag(zcrc, zlz, self.z.faulted());
        }
        #[cfg(feature = "hiram-sat-flight")]
        while cable.room() >= 16 {
            let Some((seq, payload)) = app.hiram_sat_take_uart_tx() else { break };
            let mut body = [0u8; 12];
            body[0] = ferrite_core::link::msg::HIRAM_SAT_PEER;
            body[1] = seq;
            body[2..10].copy_from_slice(&payload);
            let crc = ferrite_core::link::crc16(&body[..10]).to_le_bytes();
            body[10] = crc[0];
            body[11] = crc[1];
            let mut wire = [0u8; 16];
            if let Some(n) = ferrite_core::link::cobs_encode(&body, &mut wire) {
                wire[n] = 0;
                cable.put(&wire[..n + 1]);
            }
        }
        #[cfg(feature = "hiram-sat-flight")]
        if let Some((seq, payload)) = app.hiram_sat_take_ble_tx() {
            let mut body = [0u8; 12];
            body[0] = ferrite_core::link::msg::HIRAM_SAT_PEER;
            body[1] = seq;
            body[2..10].copy_from_slice(&payload);
            let crc = ferrite_core::link::crc16(&body[..10]).to_le_bytes();
            body[10] = crc[0];
            body[11] = crc[1];
            let mut wire = [0u8; 16];
            if let Some(n) = ferrite_core::link::cobs_encode(&body, &mut wire) {
                wire[n] = 0;
                if bt.room() >= n + 1 {
                    bt.put(&wire[..n + 1]);
                }
            }
        }
        #[cfg(feature = "hiram-sat-flight")]
        if let Some((seq, len, data)) = app.hiram_sat_take_cam_tx() {
            let mut body = [0u8; 72];
            body[0] = ferrite_core::link::msg::HIRAM_SAT_CAM;
            body[1] = seq;
            body[2..2 + len].copy_from_slice(&data[..len]);
            let crc = ferrite_core::link::crc16(&body[..2 + len]).to_le_bytes();
            body[2 + len] = crc[0];
            body[3 + len] = crc[1];
            let mut wire = [0u8; 76];
            if let Some(n) = ferrite_core::link::cobs_encode(&body[..4 + len], &mut wire) {
                wire[n] = 0;
                if cable.room() >= n + 1 {
                    cable.put(&wire[..n + 1]);
                }
            }
        }
        let z = &mut self.z;
        if z.owner == Some(0) {
            self.links[0].poll(app, store, dev, live, now, &mut link::z::ZOut { z, inner: cable });
        } else {
            self.links[0].poll(app, store, dev, live, now, cable);
        }
        let z = &mut self.z;
        if z.owner == Some(1) {
            self.links[1].poll(app, store, dev, live, now, &mut link::z::ZOut { z, inner: bt });
        } else {
            self.links[1].poll(app, store, dev, live, now, bt);
        }
        for i in 0..2 {
            if self.links[i].lz && self.z.owner.is_none() {
                self.z.owner = Some(i); // its HELLO answer has gone, plain: both ends start from here
                self.z.reset();
            }
        }
        // LINK-46, LINK-47: events for subscribed sessions; the Live View to the newest subscription's port.
        for i in 0..2 {
            if self.links[i].ui_starting() && self.ui_owner != Some(i) {
                if let Some(o) = self.ui_owner {
                    self.links[o].ui_drop();
                }
                self.ui_owner = Some(i);
            }
        }
        if self.ui_owner.is_some_and(|o| !self.links[o].ui_wanted()) {
            self.ui_owner = None;
        }
        let ui = &mut self.ui;
        let owner = self.ui_owner;
        let [c, b] = &mut self.links;
        let z = &mut self.z;
        let zo = z.owner;
        if zo == Some(0) {
            c.events(app, store, dev, live, now, if owner == Some(0) { Some(&mut *ui) } else { None }, &mut link::z::ZOut { z, inner: cable });
        } else {
            c.events(app, store, dev, live, now, if owner == Some(0) { Some(&mut *ui) } else { None }, cable);
        }
        let z = &mut self.z;
        if zo == Some(1) {
            b.events(app, store, dev, live, now, if owner == Some(1) { Some(ui) } else { None }, &mut link::z::ZOut { z, inner: bt });
        } else {
            b.events(app, store, dev, live, now, if owner == Some(1) { Some(ui) } else { None }, bt);
        }
    }

    /// LINK-80.1: Bluetooth's session wants the screen's pixels; the second, from their start (once).
    #[cfg(any(feature = "pixel-mirror", test))]
    pub fn screen_wanted(&mut self) -> (bool, bool) {
        (self.links[1].ui_wanted(), self.links[1].screen_start())
    }

    /// LINK-80.2: Bluetooth's session wants it as pixels, not commands.
    #[cfg(any(feature = "pixel-mirror", test))]
    pub fn screen_pixels(&self) -> bool {
        self.links[1].screen_pixels()
    }

    /// LINK-80.1: the mirror stream's next bytes to Bluetooth's session (`Session::screen_event`), through its
    /// compression when it has it (LINK-51). True once an event went.
    #[cfg(any(feature = "pixel-mirror", test))]
    pub fn screen(&mut self, now: u32, start: bool, get: &mut dyn FnMut() -> Option<u8>, bt: &mut impl Sink) -> bool {
        let z = &mut self.z;
        if z.owner == Some(1) {
            self.links[1].screen_event(now, start, get, &mut link::z::ZOut { z, inner: bt })
        } else {
            self.links[1].screen_event(now, start, get, bt)
        }
    }

    /// A debug command's next request for the firmware (TERM-21), from the terminal or from a command run over
    /// either link session (LINK-34): one in flight at a time. Answer with [`Ports::debug_answer`].
    pub fn debug_req(&mut self) -> Option<DebugReq> {
        if self.dbg.is_some_and(|(_, at)| self.now.wrapping_sub(at) < DEBUG_WAIT_MS) {
            return None;
        }
        self.dbg = None;
        let (who, r) = if let Some(r) = self.term.debug_req() {
            (Asker::Term, r)
        } else if let Some(r) = self.links[0].debug_req() {
            (Asker::Link(0), r)
        } else {
            (Asker::Link(1), self.links[1].debug_req()?)
        };
        self.dbg = Some((who, self.now));
        Some(r)
    }

    /// The firmware's answer to the last [`Ports::debug_req`], to whichever asked.
    pub fn debug_answer(&mut self, a: DebugAns) {
        match self.dbg.take() {
            Some((Asker::Term, _)) => self.term.debug_answer(a),
            Some((Asker::Link(i), _)) => self.links[i].debug_answer(a),
            None => {}
        }
    }

    /// A rate agreed by the cable's `BAUD` for its UART, once (LINK-11).
    pub fn take_baud(&mut self) -> Option<u32> {
        self.links[0].take_baud()
    }

    /// A rate agreed by Bluetooth's `BAUD` (LINK-15.1: 9600 or 115200), once: USART1 switches after the answer has
    /// gone, and goes back to 9600 unless a `HELLO` arrives at the new rate within 3 s.
    pub fn take_bt_baud(&mut self) -> Option<u32> {
        self.links[1].take_baud()
    }

    /// Bluetooth's session's `HELLO`s (LINK-15.1's proof).
    pub fn bt_hellos(&self) -> u16 {
        self.links[1].hellos()
    }

    /// `REBOOT` accepted on either port, once (LINK-24).
    pub fn take_reboot(&mut self) -> bool {
        let c = self.links[0].take_reboot();
        self.links[1].take_reboot() || c
    }

    /// `STOCK_RESTORE` accepted on the cable, once, with its seq (BACKUP-7, LINK-8; Bluetooth's session refuses it).
    pub fn take_restore(&mut self) -> Option<u8> {
        self.links[0].take_restore()
    }

    /// Pending phased-array I/Q stream request from either port (cable or Bluetooth).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_phased(&mut self) -> Option<(Port, bool, u16, u16)> {
        if let Some((on, c, r)) = self.links[0].take_phased() {
            return Some((Port::Cable, on, c, r));
        }
        self.links[1].take_phased().map(|(on, c, r)| (Port::Bt, on, c, r))
    }

    /// Pending dynamic Bluetooth 115200-baud TX pacer override (`PHASED_IQ` subcmd 5, RAM only).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_bt_pace(&mut self) -> Option<ferrite_core::link::BtPace> {
        self.links[1].take_bt_pace().or_else(|| self.links[0].take_bt_pace())
    }

    /// Pending Dual-BK4829 internal-BFO request (`PHASED_IQ` subcmd 6).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_bfo(&mut self) -> Option<(u32, i16, u16, bool)> {
        self.links[1].take_bfo().or_else(|| self.links[0].take_bfo())
    }

    /// Pending Sub-Hz CDCSS+`REG_40` carrier / phase-shifter request (`PHASED_IQ` subcmd 8).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_subhz_tx(&mut self) -> Option<crate::link::subhz::Request> {
        self.links[1].take_subhz_tx().or_else(|| self.links[0].take_subhz_tx())
    }

    /// Pending unified auxiliary digital TX request (`PHASED_IQ` subcmd 9) and pre-reserved owner generation.
    #[cfg(feature = "flavour-hiram")]
    pub fn take_aux_dig_tx_reserved(&mut self) -> Option<(link::AuxDigReq, u32)> {
        self.links[1].take_aux_dig_tx_reserved().or_else(|| self.links[0].take_aux_dig_tx_reserved())
    }

    /// Pending unified auxiliary digital TX request (`PHASED_IQ` subcmd 9).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_aux_dig_tx(&mut self) -> Option<link::AuxDigReq> {
        self.take_aux_dig_tx_reserved().map(|(r, _)| r)
    }

    /// Pending PA-off HF leakage pre-align pulse request (`PHASED_IQ` subcmd 10).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_hf_prealign(&mut self) -> Option<u32> {
        self.links[1].take_hf_prealign().or_else(|| self.links[0].take_hf_prealign())
    }

    /// Pending WSPR PA thermal drift pre-compensation slope write (`PHASED_IQ` subcmd 11).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_wspr_drift(&mut self) -> Option<i16> {
        self.links[1].take_wspr_drift().or_else(|| self.links[0].take_wspr_drift())
    }

    /// Pending on-radio `ToneCal` live Doppler toggle (`PHASED_IQ` subcmd 12).
    #[cfg(feature = "flavour-hiram")]
    pub fn take_tone_cal(&mut self) -> Option<bool> {
        self.links[1].take_tone_cal().or_else(|| self.links[0].take_tone_cal())
    }

    /// Push one 74-byte phased-array `IqPacket` as a Ferrite Link `EVENT` frame (`[0x67, ...74 B]`)
    /// on `port` (honoring LZ compression if active on that port).
    #[cfg(feature = "flavour-hiram")]
    #[inline(never)]
    pub fn push_phased(&mut self, port: Port, pkt: &[u8; ferrite_core::phased::PACKET_BYTES], cable: &mut impl Sink, bt: &mut impl Sink) {
        use ferrite_core::link::{build, msg, MAX_WIRE};
        let mut payload = [0u8; 1 + ferrite_core::phased::PACKET_BYTES];
        payload[0] = msg::PHASED_IQ;
        payload[1..].copy_from_slice(pkt);
        let mut w = [0u8; MAX_WIRE];
        let Some(k) = build(msg::EVENT, 0, &payload, &mut w) else { return };
        let z = &mut self.z;
        match port {
            Port::Cable => {
                if z.owner == Some(0) {
                    let mut zo = link::z::ZOut { z, inner: cable };
                    if zo.room() >= k {
                        zo.put(&w[..k]);
                    }
                } else if cable.room() >= k {
                    cable.put(&w[..k]);
                }
            }
            Port::Bt => {
                if z.owner == Some(1) {
                    let mut zo = link::z::ZOut { z, inner: bt };
                    if zo.room() >= k {
                        zo.put(&w[..k]);
                    }
                } else if bt.room() >= k {
                    bt.put(&w[..k]);
                }
            }
        }
    }

    /// The cable session's `HELLO`s (LINK-11: a new rate stays once one arrives at it).
    pub fn hellos(&self) -> u16 {
        self.links[0].hellos()
    }

    /// A write session's progress on either port (only one writes at a time), for the Link page (LINK-9).
    pub fn progress(&self) -> Option<u8> {
        self.links.iter().find_map(|l| l.progress())
    }

    /// The link protocol is running on `port` now (TERM-2: for its flow control and the Link status page).
    pub fn link_on(&self, port: Port, now: u32) -> bool {
        self.links[port.i()].active(now)
    }

    /// The port carries binary bytes now, a link session's frames or KISS (KISS-6.2, decision 517): no XON/XOFF
    /// goes into it (TERM-13.1, LINK-23), and a 0x11 or 0x13 from it is data.
    pub fn binary(&self, app: &App, port: Port, now: u32) -> bool {
        let kiss = match port {
            Port::Cable => app.set.kiss_on_cable(),
            Port::Bt => app.set.kiss_on_bt(),
        };
        kiss || self.link_on(port, now)
    }

    /// A Bluetooth device is connected, as far as the radio can tell: Bluetooth is on and the device has sent
    /// something within [`BT_IDLE_MS`] (the status bar's icon, SBAR).
    pub fn bt_connected(&self, app: &App, now: u32) -> bool {
        app.set.bt && self.bt_seen && now.wrapping_sub(self.bt_last) < BT_IDLE_MS
    }

    /// PWR-26.2: a live session, for the MCU clock: a link session active on either port (a frame within
    /// `link::ACTIVE_MS`), or a byte (terminal, link or KISS) from the cable, or from a connected Bluetooth device,
    /// within `clocktree::LINK_MS`.
    pub fn live(&self, app: &App, now: u32) -> bool {
        use ferrite_core::clocktree::LINK_MS;
        self.links.iter().any(|l| l.active(now))
            || self.cable_last.is_some_and(|t| now.wrapping_sub(t) < LINK_MS)
            || self.bt_connected(app, now) && now.wrapping_sub(self.bt_last) < LINK_MS
    }
}
