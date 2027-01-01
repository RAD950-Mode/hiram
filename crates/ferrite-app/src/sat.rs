//! Satellite mode on the App (manual chapter 28a): the clock and observer it predicts from (SAT-5), the source
//! of satellites and passes ([`SatData`]: on-device prediction or Console's tracks, given by the platform with
//! [`App::sat_attach`]), the pass alarm and its toast (SAT-12, SAT-20), and what the Radio task is told while the
//! satellite screen is open (SAT-1, SAT-8, SAT-10, SAT-11, SAT-14). The screens are [`crate::screens::sat`].

use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::RadioCmd;
use ferrite_core::sat::data::{Prefs, SatData, State};
use ferrite_core::sat::look::{Look, Observer};
use ferrite_core::sat::pass::Pass;
use ferrite_core::sat::{Decoder, Sat, Transponder};

/// The slot number satellite mode transmits as (the Radio task's key-up with the uplink chip, SAT-11).
pub const SAT_SLOT: u8 = 4;
/// SAT-12: the alarm's lead times in minutes, and Off; 5 minutes to start.
pub const LEADS: [u8; 5] = [1, 2, 5, 10, 0];
pub const LEAD_START: u8 = 2;
/// SAT-6: propagations a tick while predicting (the simulator's whole share; the radio adds time slices between
/// keys and redraws, [`App::sat_work`]).
pub const BUDGET: u32 = 150;
/// SAT-6: propagations between two looks at the clock in [`App::sat_work`] (well under a millisecond on the radio).
pub const CHUNK: u32 = 24;
/// SAT-10: the arming tone's length.
pub const ARM_MS: u32 = 2_000;
/// SAT-8: the uplink is retuned this often while keyed (seconds): every 5 s until the bench shows the BK4829
/// retunes cleanly while keyed, then every second.
pub const TX_RETUNE_S: u32 = 5;
/// SAT-8.2: the downlink is retuned only once Doppler has moved it this far from what the chip has (10 Hz units: 1
/// kHz). Each retune needs the BK4829's receive off and on (a frequency write alone doesn't move it: black, Nov 21,
/// 2026), a click with monitor on or a signal open (ferrite#79); at 10 Hz a step it retuned nearly every second.
/// 1 kHz off is nothing to FM's filter; at a pass's fastest Doppler (about 150 Hz a second on 70 cm) that is a
/// retune every 6 s or so, and before the rise much less.
pub const DOWN_STEP: Freq10 = 100;
/// The uplink's power names and meter bars on the keyed page, by TX-9 level (0 Low, the default, 1 Mid, 2 High:
/// the satellite's choice, SAT-22).
pub const POWER_NAMES: [&str; 3] = ["LOW", "MID", "HIGH"];
pub const POWER_BARS: [i32; 3] = [2, 3, 5];
/// SAT-12: the alarm's toast stays this long (OK on it opens the pass page).
pub const TOAST_MS: u32 = 8_000;

/// What the App keeps for satellite mode (about 60 bytes; the passes are the source's).
#[derive(Clone, Copy, Debug, Default)]
pub struct SatUi {
    /// UTC seconds and the App's clock (ms) when they were given; whether from GPS (else by hand or Console:
    /// SAT-5's "time ±1 min").
    pub utc: Option<(u32, u32)>,
    pub by_gps: bool,
    /// The observer: latitude and longitude in 1e-7 degree, height in metres (SAT-5).
    pub here: Option<(i32, i32, i32)>,
    /// SAT-12: the lead chosen last (an index into [`LEADS`]), and the alarm set: its lead in minutes, fired.
    pub lead: u8,
    pub alarm_lead: u8,
    pub fired: bool,
    /// When the alarm's toast went up (App clock, 0 none): OK on it opens the pass page.
    pub toast_at: u32,
    /// The pass the pass page shows.
    pub cur: Option<Pass>,
    /// The satellite the open pass page is on ([`App::sat_rebind`]).
    pub on: Option<On>,
    /// SAT-10: the rise time of the pass whose arming tone went out (0 none), and when the arming tone ends.
    pub armed: u32,
    pub arm_until: u32,
    /// What the Radio task has: downlink, uplink, tone, half duplex, power; and the UTC second of the last retune.
    pub sent: (Freq10, Freq10, u16, bool, u8),
    pub sent_s: u32,
    /// SAT-24: the display stays lit until this UTC second (a near pass's set + [`AWAKE_S`]; 0 none, and
    /// cleared when the satellite screen closes), so a pass that has left the list still holds it.
    ///
    /// [`AWAKE_S`]: crate::screens::sat::AWAKE_S
    pub awake_until: u32,
    /// SAT-14.1: the decoder the open pass page's transponder carries, running now (None: none, or no pass page).
    pub dec: Option<Decoder>,
    /// Flea-power FSK two-radio companion FDX state (Hiram flavour).
    #[cfg(feature = "flavour-hiram")]
    pub comp: SatCompUi,
    /// Linear satellite RX IF filter width (`0` = SSB `±2.5 kHz`, `1` = NAR `±2.0 kHz`, `2` = WID `±3.75 kHz`).
    #[cfg(feature = "flavour-hiram")]
    pub linear_bw: ferrite_core::msg::LinearBw,
    /// Linear satellite RX sideband (`false` = USB lower-skirt BFO, `true` = LSB upper-skirt BFO).
    #[cfg(feature = "flavour-hiram")]
    pub linear_lsb: bool,
}

/// Topside HF Iris (f0F2) 8-band sweep frequencies in kHz (80m through 10m).
#[cfg(feature = "hiram-sat-flight")]
pub use ferrite_core::hiram_sat::HF_IRIS_KHZ;

/// One radio packet slot, one completion. Cancellation keeps the slot reserved
/// until Radio reports the outcome or the outbox confirms the command was lost.
#[cfg(feature = "hiram-sat-flight")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FlightBurst {
    #[default]
    Idle,
    Pending { mailbox: Option<u8> },
    Cancelling,
}

#[cfg(feature = "flavour-hiram")]
#[derive(Clone, Copy, Debug)]
pub struct SatCompUi {
    pub role: ferrite_core::sat::companion::CompanionRole,
    pub my_id: u16,
    pub seq: u8,
    /// Debounced burst trigger timestamp (ms; 0 = none pending).
    pub tx_dirty_at: u32,
    /// Last burst timestamp (ms).
    pub last_tx_at: u32,
    /// Periodic discovery beacon end timestamp (ms; 0 = quiet after initial discovery).
    pub beacon_until: u32,
    /// Pending 16-word FSK payload waiting for `ui_hiram` to stage into `chan::SAT_COMP_TX_PKT`.
    pub tx_words: Option<[u16; ferrite_core::sat::companion::WORDS]>,
    /// Nearby Master radios discovered while in `FdxTx`.
    pub peers: ferrite_core::sat::companion::PeerTable,
    /// Optional local TX power override (`None` = follow Master's power).
    pub tx_power_ovr: Option<u8>,
    /// Independent TX-only XIT offset in 10 Hz units (e.g. +5 = +50 Hz, ±500 = ±5 kHz) on `FDX TX`.
    pub xit_10hz: i16,
    /// Last second we pushed extrapolated `SatUp` to Radio in `FdxTx`.
    pub last_extrap_s: u32,
    /// HIRAM-SAT direct UART peer link state (primary wired link with automatic FSK failover).
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_rx_at: u32,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_tx_at: u32,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_tx_seq: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_rx_cnt: u16,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_ack_cnt: u16,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_voice_cnt: u16,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_hf_cnt: u16,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_aprs_cnt: u16,
    #[cfg(feature = "hiram-sat-flight")]
    pub hf_sweep_idx: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub hf_sweep_at: u32,
    #[cfg(feature = "hiram-sat-flight")]
    pub fc: ferrite_core::hiram_sat::FlightComputer,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_peer_role: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_tx_q: [(u8, [u8; 8]); 8],
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_tx_head: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_tx_len: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub uart_hb_at: u32,
    #[cfg(feature = "hiram-sat-flight")]
    pub ble_tx_pend: Option<(u8, [u8; 8])>,
    #[cfg(feature = "hiram-sat-flight")]
    pub cam_tx_buf: [u8; 68],
    #[cfg(feature = "hiram-sat-flight")]
    pub cam_tx_len: u8,
    #[cfg(feature = "hiram-sat-flight")]
    pub cam_tx_seq: u8,
    #[cfg(feature = "hiram-sat-flight")]
    burst: FlightBurst,
    /// True until the payload screen has left the stack, even on forced Home.
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) payload_open: bool,
    /// Relative 15 s TDMA slot parity vs. companion radio (synced via `kind=1` heartbeat bit 6 so A & B
    /// stay 180° out-of-phase on 435.640 MHz even after independent brownouts).
    #[cfg(feature = "hiram-sat-flight")]
    pub peer_slot_flip: bool,
}

#[cfg(feature = "flavour-hiram")]
impl Default for SatCompUi {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "flavour-hiram")]
impl SatCompUi {
    pub const fn new() -> Self {
        Self {
            role: ferrite_core::sat::companion::CompanionRole::Off,
            my_id: 0x4849,
            seq: 0,
            tx_dirty_at: 0,
            last_tx_at: 0,
            beacon_until: 0,
            tx_words: None,
            peers: ferrite_core::sat::companion::PeerTable::new(),
            tx_power_ovr: None,
            xit_10hz: 0,
            last_extrap_s: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_rx_at: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_tx_at: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_tx_seq: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_rx_cnt: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_ack_cnt: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_voice_cnt: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_hf_cnt: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_aprs_cnt: 0,
            #[cfg(feature = "hiram-sat-flight")]
            hf_sweep_idx: 0xFF,
            #[cfg(feature = "hiram-sat-flight")]
            hf_sweep_at: 0,
            #[cfg(feature = "hiram-sat-flight")]
            fc: ferrite_core::hiram_sat::FlightComputer::new(),
            #[cfg(feature = "hiram-sat-flight")]
            uart_peer_role: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_tx_q: [(0, [0; 8]); 8],
            #[cfg(feature = "hiram-sat-flight")]
            uart_tx_head: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_tx_len: 0,
            #[cfg(feature = "hiram-sat-flight")]
            uart_hb_at: 0,
            #[cfg(feature = "hiram-sat-flight")]
            ble_tx_pend: None,
            #[cfg(feature = "hiram-sat-flight")]
            cam_tx_buf: [0; 68],
            #[cfg(feature = "hiram-sat-flight")]
            cam_tx_len: 0,
            #[cfg(feature = "hiram-sat-flight")]
            cam_tx_seq: 0,
            #[cfg(feature = "hiram-sat-flight")]
            burst: FlightBurst::Idle,
            #[cfg(feature = "hiram-sat-flight")]
            payload_open: false,
            #[cfg(feature = "hiram-sat-flight")]
            peer_slot_flip: false,
        }
    }
}

/// The satellite a pass page is on: its place in the list, whether the list has it, its catalogue number, and the
/// list's version it was found in, or the UTC second it was last looked for in vain.
#[derive(Clone, Copy, Debug)]
pub struct On {
    pub sat: u8,
    pub held: bool,
    pub id: u32,
    pub seen: u32,
}

impl SatUi {
    pub const fn new() -> SatUi {
        SatUi {
            utc: None,
            by_gps: false,
            here: None,
            lead: LEAD_START,
            alarm_lead: 0,
            fired: false,
            toast_at: 0,
            cur: None,
            on: None,
            armed: 0,
            arm_until: 0,
            sent: (0, 0, 0, false, 0),
            sent_s: 0,
            awake_until: 0,
            dec: None,
            #[cfg(feature = "flavour-hiram")]
            comp: SatCompUi::new(),
            #[cfg(feature = "flavour-hiram")]
            linear_bw: ferrite_core::msg::LinearBw::Ssb,
            #[cfg(feature = "flavour-hiram")]
            linear_lsb: false,
        }
    }
}

/// The corrected frequencies for a transponder at a look (SAT-8): the downlink as heard (with the trim), the
/// uplink to send; a side on 2 m stays where it is with Doppler on the 70 cm side only.
/// For inverting [`Kind::Linear`] transponders, downlink trim moves the uplink in the opposite direction.
pub fn corrected(t: &Transponder, l: &Look, p: &Prefs) -> (Freq10, Freq10) {
    let uhf = |f: Freq10| f >= 30_000_000;
    let down = if p.uhf_only && !uhf(t.down) { t.down } else { (t.down as i32 + l.down_shift(t.down)) as Freq10 };
    let up_base = if t.up == 0 || p.uhf_only && !uhf(t.up) { t.up } else { (t.up as i32 + l.up_shift(t.up)) as Freq10 };
    #[cfg(feature = "flavour-hiram")]
    let up = if t.up != 0 && t.kind == ferrite_core::sat::Kind::Linear {
        (up_base as i32 - p.trim as i32).max(1) as Freq10
    } else {
        up_base
    };
    #[cfg(not(feature = "flavour-hiram"))]
    let up = up_base;
    ((down as i32 + p.trim as i32) as Freq10, up)
}

/// The transponder the pass page works: the one picked, or the first when the satellite holds fewer now (as
/// [`App::sat_cur`] falls back).
pub fn tp_index(s: &Sat, pr: &Prefs) -> u8 {
    if s.tp(pr.tp).is_some() { pr.tp } else { 0 }
}

/// SAT-14.1: what the pass page calls its transponder ("SSTV" for one carrying SSTV, else its kind's name).
pub fn tp_label(s: &Sat, pr: &Prefs) -> &'static str {
    s.tp_name(tp_index(s, pr))
}

impl App {
    /// The platform's satellite data (the firmware's build choice, the simulator's sample).
    pub fn sat_attach(&mut self, d: &'static mut dyn SatData) {
        self.satd = Some(d);
    }

    /// The clock and the position, every tick (SAT-5): UTC seconds (None without a time source), whether that
    /// came from GPS, and the GPS fix or the fixed position (latitude, longitude in 1e-7°, height in m).
    pub fn sat_clock(&mut self, utc: Option<u32>, by_gps: bool, here: Option<(i32, i32, i32)>) {
        self.sat.utc = utc.map(|u| (u, self.now));
        self.sat.by_gps = by_gps;
        self.sat.here = here;
        #[cfg(feature = "hiram-exp")]
        if let (Some((lat, lon, _)), Some(h)) = (here, self.rad950d.as_deref_mut()) {
            h.chat.distress.update_gps_pos(lat, lon, by_gps);
        }
    }

    /// Fill satellite UTC from Hiram's GPS-sync/WWV/OTA/USB-NTP clock when `GpsUi` has no clock yet.
    #[cfg(feature = "flavour-hiram")]
    #[inline(always)]
    pub fn sat_clock_if_missing(&mut self, utc: u32, by_gps: bool) {
        if self.sat.utc.is_none() {
            self.sat.utc = Some((utc, self.now));
            self.sat.by_gps = by_gps;
        }
    }

    /// UTC seconds now.
    pub(crate) fn sat_now(&self) -> Option<u32> {
        self.sat.utc.map(|(u, at)| u.wrapping_add(self.now.wrapping_sub(at) / 1000))
    }

    /// Out of line: called from about 60 places, each inlined copy cost more than the call.
    #[inline(never)]
    pub(crate) fn sat_data(&self) -> &dyn SatData {
        match &self.satd {
            Some(d) => &**d,
            None => &ferrite_core::sat::data::NoData,
        }
    }

    pub(crate) fn sat_data_mut(&mut self) -> Option<&mut (dyn SatData + 'static)> {
        self.satd.as_deref_mut()
    }

    /// The satellite screen up, or under the screen up (its options).
    pub(crate) fn sat_open(&self) -> bool {
        use crate::Screen;
        matches!(self.screen, Screen::Sat(_)) || self.back.iter().flatten().any(|s| matches!(s, Screen::Sat(_)))
    }

    /// SAT-22: the pass list's minimum elevation, whole degrees.
    pub(crate) fn min_el(&self) -> u8 {
        crate::settings::SAT_MIN_EL[self.set.sat_min_el as usize % crate::settings::SAT_MIN_EL.len()]
    }

    /// SAT-6: more of the prediction under way, in chunks while `more()` says there is time (the radio's UI task
    /// gives it a few milliseconds a pass, at its top clock, between keys and redraws). True while still predicting.
    pub fn sat_work(&mut self, more: &mut dyn FnMut() -> bool) -> bool {
        while self.sat_busy() && more() {
            if let Some(d) = self.sat_data_mut() {
                d.work(CHUNK);
            }
        }
        self.sat_busy()
    }

    /// SAT-6: satellites held and the last prediction's propagations (the firmware's speed line).
    pub fn sat_stats(&self) -> (u8, u32) {
        (self.sat_data().sats(), self.sat_data().propagations())
    }

    /// PWR-26.1: predicting wants the build's speed (SAT-6).
    pub fn sat_busy(&self) -> bool {
        self.sat_data().state() == State::Busy
    }

    /// Every tick: predicting while the screen is open (SAT-6), the alarm (SAT-12), the radio's retunes (SAT-8).
    #[inline(never)]
    pub(crate) fn sat_tick(&mut self) {
        let now = self.sat_now();
        let obs = self.sat.here.map(|(a, o, h)| Observer::new(a, o, h));
        let open = self.sat_open();
        let min = self.min_el();
        if let Some(d) = self.sat_data_mut() {
            d.set_min_el(min);
            d.tick(now, obs, open, BUDGET);
        }
        self.sat_rebind(now.unwrap_or(0));
        self.sat.dec = self.sat_dec_now(open);
        #[cfg(feature = "flavour-hiram")]
        if (open && self.radio.mode == crate::screens::activity::Mode::Sat)
            || matches!(self.screen, crate::Screen::HiramSat(_))
        {
            self.sat_comp_tick(now);
        } else if self.sat.comp.role != ferrite_core::sat::companion::CompanionRole::Off {
            self.sat.comp.role = ferrite_core::sat::companion::CompanionRole::Off;
            self.sat.comp.tx_dirty_at = 0;
            self.sat.comp.beacon_until = 0;
        }
        let Some(now) = now else { return };
        self.alarm_tick(now);
        if open && self.radio.mode == crate::screens::activity::Mode::Sat {
            #[cfg(feature = "flavour-hiram")]
            let comp_tx = self.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxTx;
            #[cfg(not(feature = "flavour-hiram"))]
            let comp_tx = false;
            if comp_tx {
                // FDX TX companion is driven by `sat_comp_tick`, never local downlink tuning.
            } else if self.sat_on_pass() {
                self.sat_retune(now, false);
            } else {
                self.sat_idle(); // SAT-1: the list tunes no downlink (decision 503)
            }
        }
        if self.sat.toast_at != 0 && self.now.wrapping_sub(self.sat.toast_at) >= TOAST_MS {
            self.sat.toast_at = 0;
        }
    }

    /// SAT-3, SAT-21: the open pass page stays on its satellite when the list is written again (Console, `sat del`):
    /// passes and pages name a satellite by its place, which another one may have now; its uplink would be keyed.
    /// While the list doesn't have it (Console clears it first) there is no pass; it is looked for once a second.
    #[inline(never)]
    fn sat_rebind(&mut self, now: u32) {
        use crate::Screen;
        let page = |s: &Screen| if let Screen::Sat(x) = s { x.on_pass().then_some(x.sat) } else { None };
        let Some(k) = core::iter::once(&self.screen).chain(self.back.iter().flatten()).find_map(page) else {
            self.sat.on = None;
            return;
        };
        let ver = self.sat_data().version();
        let Some(o) = self.sat.on.filter(|o| o.sat == k) else {
            self.sat.on = self.sat_data().sat(k).map(|s| On { sat: k, held: true, id: s.id, seen: ver });
            return;
        };
        if o.seen == if o.held { ver } else { now } {
            return;
        }
        let d = self.sat_data();
        let is = |i: u8| d.sat(i).is_some_and(|s| s.id == o.id);
        let j = if is(k) { Some(k) } else { (0..d.sats()).find(|&i| is(i)) };
        self.sat.on = Some(On { sat: j.unwrap_or(k), held: j.is_some(), id: o.id, seen: if j.is_some() { ver } else { now } });
        match j {
            None => self.sat.cur = None,
            Some(j) if j != k => {
                for s in core::iter::once(&mut self.screen).chain(self.back.iter_mut().flatten()) {
                    if let Screen::Sat(x) = s {
                        if x.on_pass() && x.sat == k {
                            x.sat = j;
                        }
                    }
                }
                if let Some(p) = self.sat.cur.as_mut() {
                    p.sat = j;
                }
            }
            _ => {}
        }
    }

    /// SAT-12: the alarm's toast at its lead time, with the alert tone when Alert tones (0 7 5 3) is on.
    fn alarm_tick(&mut self, now: u32) {
        // (its lead is kept: an alarm whose satellite is being written again comes back)
        let Some(p) = self.sat_data().alarm() else { return };
        if self.sat.fired || now + self.sat.alarm_lead as u32 * 60 < p.aos {
            return;
        }
        if now >= p.aos {
            // Risen already (the alarm set late, or the clock read ahead): no toast, and the alarm kept armed. A GPS
            // searching indoors can report a time ahead for a moment; marking it fired then spent the alarm, and the
            // real lead came with nothing (Discord, Nov 26-27; black, Nov 27). It goes at the pass's end (SAT-20).
            return;
        }
        self.sat.fired = true;
        let d = self.sat_data();
        let name = d.sat(p.sat).map(|s| s.name).unwrap_or_default();
        let mut head = ferrite_ui::text::Buf::<20>::new();
        head.set(&name[..name.iter().position(|&c| c == 0).unwrap_or(16)]);
        let mins = p.aos.saturating_sub(now).div_ceil(60);
        let _ = ufmt::uwrite!(head, " {} min", mins);
        let mut body = ferrite_ui::text::Buf::<28>::new();
        let _ = ufmt::uwrite!(body, "{}\u{b0}, rises {}", p.max_el, ferrite_core::sat::look::point8(p.aos_az as f32 * 2.0));
        self.show_toast(head.as_bytes(), body.as_bytes(), true);
        if let Some(t) = self.toast.as_mut() {
            t.until = self.now.wrapping_add(TOAST_MS);
        }
        self.sat.toast_at = self.now.max(1);
        self.wake(self.now); // SAT-12: an alarm you set lights the screen (it stayed dark: black, Nov 27)
        if self.set.alert_tones {
            self.out.push(RadioCmd::Beep { hz: crate::ALERT_HZ, ms: crate::ALERT_MS });
        }
    }

    /// OK while the alarm's toast is up: the pass page (SAT-12). True when it took the key. Not while transmitting:
    /// the keyed uplink would move to the alarm's satellite.
    pub(crate) fn sat_toast_ok(&mut self) -> bool {
        // (its own toast: another one up in its place isn't the alarm's to answer)
        if self.sat.toast_at == 0
            || self.radio.keyed.is_some()
            || self.toast.is_none_or(|t| t.until != self.sat.toast_at.wrapping_add(TOAST_MS))
        {
            return false;
        }
        self.sat.toast_at = 0;
        self.drawn.popup_gone |= self.toast.is_some_and(|t| t.center); // a centred one's box is drawn over again
        self.toast = None;
        if let Some(p) = self.sat_data().alarm() {
            self.sat.cur = Some(p);
            self.open(crate::screens::nav::Dest::Satellites);
            if let crate::Screen::Sat(s) = &mut self.screen {
                *s = crate::screens::sat::SatScr::pass_of(&p);
            }
        }
        true
    }

    /// SAT-20: the status bar's alarm mark ([`ferrite_ui::widgets::StatusBar::sat`]).
    pub(crate) fn sat_mark(&self) -> u16 {
        use ferrite_ui::widgets::{SAT_TEXT, SAT_UP};
        let (Some(p), Some(now)) = (self.sat_data().alarm(), self.sat_now()) else { return 0 };
        let m = if p.up(now) { SAT_UP } else { (p.aos.saturating_sub(now).div_ceil(60) as u16).clamp(1, SAT_UP - 1) };
        m | if (self.now / 2000) % 2 == 1 { SAT_TEXT } else { 0 }
    }

    /// SAT-12: set or clear the alarm on a pass with a lead (an index into [`LEADS`]); the lead becomes the next
    /// default.
    pub(crate) fn sat_set_alarm(&mut self, p: Pass, lead: u8) {
        let lead = lead.min(LEADS.len() as u8 - 1);
        self.sat.lead = lead;
        let mins = LEADS[lead as usize];
        let on = mins != 0;
        (self.sat.alarm_lead, self.sat.fired) = (mins, false);
        if let Some(d) = self.sat_data_mut() {
            d.set_alarm(on.then_some(p));
        }
    }

    /// The pass page's satellite, its transponder and its choices; None when it is no longer held.
    pub(crate) fn sat_cur(&self) -> Option<(Pass, Sat, Transponder, Prefs)> {
        let p = self.sat.cur?;
        let d = self.sat_data();
        // (never another satellite that has its place now, even before the next tick sees it: sat_rebind)
        let s = d.sat(p.sat).filter(|s| self.sat.on.is_none_or(|o| o.sat != p.sat || o.id == s.id))?;
        let pr = d.prefs(p.sat);
        let t = *s.tp(pr.tp).or(s.tp(0))?;
        Some((p, s, t, pr))
    }

    /// SAT-14.1: the decoder that runs now: the open pass page's transponder's (SSTV or APRS), with satellite mode
    /// running and the SSTV screen not open over it; None otherwise. Kept by [`App::sat_tick`].
    pub fn sat_decoder(&self) -> Option<Decoder> {
        self.sat.dec.filter(|_| !self.sstv.open)
    }

    /// SAT-14.1: the decoder for this tick (the satellite's record read once a tick, as the retune reads it). None
    /// in Low Power Mode (PWR-24.4: the decoders off; satellite mode is closed there too).
    fn sat_dec_now(&self, open: bool) -> Option<Decoder> {
        if !open || self.low_power() || self.radio.mode != crate::screens::activity::Mode::Sat || !self.sat_on_pass() {
            return None;
        }
        let (_, s, _, pr) = self.sat_cur()?;
        s.decoder(tp_index(&s, &pr))
    }

    /// SAT-8: the downlink retuned once a second; the uplink and tone sent with it (the Radio task uses them at
    /// the next key-up and, keyed, every [`TX_RETUNE_S`]). `force`: now, whatever changed (a key).
    #[inline(never)]
    pub(crate) fn sat_retune(&mut self, now: u32, force: bool) {
        let Some((p, _, t, pr)) = self.sat_cur() else { return };
        let keyed = self.radio.keyed == Some(SAT_SLOT);
        // SAT-10: the arming tone for its first seconds on the first key-up of a pass (its end retunes at once)
        let tone = if keyed && self.now.wrapping_sub(self.sat.arm_until) > u32::MAX / 2 { t.arm } else { t.tone };
        if !force && now == self.sat.sent_s && tone == self.sat.sent.2 {
            return;
        }
        let l = self.sat_data().look(p.sat, now).unwrap_or_default();
        let (down, up) = corrected(&t, &l, &pr);
        let was = self.sat.sent;
        self.sat.sent_s = now;
        #[cfg(feature = "flavour-hiram")]
        let linear = t.kind == ferrite_core::sat::Kind::Linear;
        #[cfg(not(feature = "flavour-hiram"))]
        let linear = false;
        #[cfg(feature = "flavour-hiram")]
        let power_wire = if linear {
            (pr.power & 0x03)
                | ferrite_core::msg::SAT_POWER_LINEAR
                | ((self.sat.linear_bw as u8) << ferrite_core::msg::SAT_LINEAR_BW_SHIFT)
                | if self.sat.linear_lsb { ferrite_core::msg::SAT_LINEAR_LSB } else { 0 }
        } else {
            pr.power
        };
        #[cfg(not(feature = "flavour-hiram"))]
        let power_wire = pr.power;
        let step = if linear { 1 } else { DOWN_STEP }; // 10 Hz continuous Doppler for Linear BFO; 1 kHz for FM
        // SAT-8.2: only past `step` of drift (a key, or the first tune from SAT_IDLE, always)
        let down = if force || was.0 == ferrite_core::msg::SAT_IDLE || down.abs_diff(was.0) >= step { down } else { was.0 };
        let tone_chg = tone != was.2 || pr.hd != was.3 || power_wire != was.4 || force;
        if linear && tone_chg {
            self.out.push(RadioCmd::SatTone { tone, hd: pr.hd, power: power_wire });
        }
        if down != was.0 || force {
            self.out.push(RadioCmd::SatRx(down));
        }
        let up_due = !keyed || force || linear || now.is_multiple_of(TX_RETUNE_S);
        let up = if up_due { up } else { was.1 };
        if up != was.1 || force {
            self.out.push(RadioCmd::SatUp(up));
        }
        if !linear && tone_chg {
            self.out.push(RadioCmd::SatTone { tone, hd: pr.hd, power: power_wire });
        }
        self.sat.sent = (down, up, tone, pr.hd, power_wire);
    }

    /// The mode's start and stop (MODE-2): both chips taken with the downlink tuned, or given back (SAT-1).
    /// Decision 503: the downlink only with a pass open that is still there; otherwise (the list, a satellite since
    /// deleted) both chips taken with nothing tuned. Sending nothing, as a pass left from an earlier visit whose
    /// satellite had gone did, left the Radio task on home with SAT-25's monitor latched on the active slot: its
    /// route and the amp open on the noise (black, Nov 29, 2026).
    pub(crate) fn sat_start(&mut self) {
        self.sat.sent = (ferrite_core::msg::SAT_IDLE, 0, 0, false, 0);
        if let Some(now) = self.sat_now().filter(|_| self.sat_on_pass()) {
            if let Some((_, _, _tp, _)) = self.sat_cur() {
                // Linear mode sends SatTone before SatRx; create idle SatRun first so command
                // recovery after SatRx(0) doesn't drop r.linear.
                #[cfg(feature = "flavour-hiram")]
                if _tp.kind == ferrite_core::sat::Kind::Linear {
                    self.out.push(RadioCmd::SatRx(ferrite_core::msg::SAT_IDLE));
                }
                self.sat_retune(now, true);
                return;
            }
        }
        self.out.push(RadioCmd::SatRx(ferrite_core::msg::SAT_IDLE));
    }

    /// A pass open on the satellite screen (up or under the screen up): its page, pointing page, keyed or options.
    pub(crate) fn sat_on_pass(&self) -> bool {
        use crate::Screen;
        core::iter::once(&self.screen).chain(self.back.iter().flatten()).any(|s| matches!(s, Screen::Sat(x) if x.on_pass()))
    }

    /// The most recently sent pass plan calls for polar SSB (linear, voice rather than CW).
    #[cfg(feature = "flavour-hiram")]
    pub fn sat_polar_voice(&self) -> bool {
        if self.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxTx {
            return self.sat.comp.peers.locked_peer().is_some_and(|p| p.pkt.linear() && !p.pkt.cw());
        }
        let (_, _, _, cw, power) = self.sat.sent;
        power & ferrite_core::msg::SAT_POWER_LINEAR != 0 && !cw && self.sat_on_pass()
    }

    /// Derive this radio's compact 16-bit companion sender ID from its MCU unique ID.
    #[cfg(feature = "flavour-hiram")]
    pub fn sat_comp_set_uid(&mut self, uid: &[u8]) {
        self.sat.comp.my_id = ferrite_core::sat::companion::sender_id_from_bytes(uid);
    }

    /// Take the staged 16-word FSK companion TX burst (called by `ui_hiram::to_radio` right before sending `RadioCmd`).
    #[cfg(feature = "flavour-hiram")]
    pub fn sat_comp_take_tx(&mut self) -> Option<[u16; ferrite_core::sat::companion::WORDS]> {
        #[cfg(feature = "hiram-sat-flight")]
        if core::mem::take(&mut self.out.burst_lost) {
            // The command never reached Radio, so no completion will arrive.
            self.hiram_sat_on_tx_done(false, false);
            return None;
        }
        self.sat.comp.tx_words.take()
    }

    /// Deliver a decoded 16-word FSK companion packet from the Radio task into the peer table.
    #[cfg(feature = "flavour-hiram")]
    pub fn sat_comp_on_rx(&mut self, words: [u16; ferrite_core::sat::companion::WORDS], rssi: i16) {
        use ferrite_core::sat::companion::{CompanionRole, SyncPacket};
        if self.sat.comp.role != CompanionRole::FdxTx {
            return;
        }
        let Some(pkt) = SyncPacket::decode_words(&words) else { return };
        if pkt.sender_id == self.sat.comp.my_id {
            return;
        }
        #[cfg(feature = "hiram-sat-flight")]
        if pkt.norad == 73 && matches!(self.screen, crate::Screen::HiramSat(_)) {
            // Real RF FSK uplink mailbox ingest -> enqueue & forward over UART if linked!
            self.sat.comp.fc.mailbox.push(&pkt.call, b"CQ", b"RF FSK UPLINK", pkt.seq, true);
            if self.hiram_sat_uart_ok() {
                let role_b = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
                self.hiram_sat_uart_send(2, role_b, 1, pkt.seq);
            }
        }
        let updated_locked = self.sat.comp.peers.observe(pkt, rssi, self.now);
        if updated_locked {
            self.sat_comp_push_locked(true);
        }
    }

    /// Switch companion role (`Off`, `FdxRx`, `FdxTx`) and inform the Radio task.
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_set_role(&mut self, role: ferrite_core::sat::companion::CompanionRole) {
        use ferrite_core::sat::companion::{self as sc, CompanionRole};
        self.sat.comp.role = role;
        self.sat.comp.tx_dirty_at = 0;
        self.sat.comp.beacon_until = 0;
        match role {
            CompanionRole::Off => {
                self.out.push(RadioCmd::SatComp(sc::CMD_OFF));
            }
            CompanionRole::FdxRx => {
                self.out.push(RadioCmd::SatComp(sc::CMD_FDX_RX));
                // Gentle 4 s discovery beacons for 24 s so the TX radio finds us automatically on startup.
                self.sat.comp.beacon_until = self.now.wrapping_add(24_000).max(1);
                self.sat_comp_queue_burst();
            }
            CompanionRole::FdxTx => {
                self.sat.comp.peers.clear();
                self.sat.comp.tx_power_ovr = None;
                self.sat.comp.last_extrap_s = 0;
                self.sat.sent = (ferrite_core::msg::SAT_IDLE, 0, 0, false, 0);
                self.out.push(RadioCmd::SatComp(sc::CMD_FDX_TX));
            }
        }
    }

    /// Schedule a debounced (300 ms) flea-power FSK sync burst after a trim/mode/power change in `FDX RX`.
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_mark_dirty(&mut self) {
        if self.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxRx {
            self.sat.comp.tx_dirty_at = self.now.wrapping_add(300).max(1);
        }
    }

    /// Immediately build and queue one 32-byte flea-power FSK sync packet from the open pass (`FDX RX`).
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_queue_burst(&mut self) {
        use ferrite_core::sat::companion::{self as sc, CompanionRole, SyncPacket};
        if self.sat.comp.role != CompanionRole::FdxRx {
            return;
        }
        #[cfg(feature = "hiram-sat-flight")]
        if !self.sat_open() || !self.hiram_sat_can_stage() {
            return;
        }
        let Some((p, s, t, pr)) = self.sat_cur() else { return };
        let now = self.sat_now().unwrap_or(p.aos);
        let l0 = self.sat_data().look(p.sat, now).unwrap_or_default();
        let l2 = self.sat_data().look(p.sat, now.wrapping_add(2)).unwrap_or(l0);
        let (down_freq, up_freq) = corrected(&t, &l0, &pr);
        let (_, up2) = corrected(&t, &l2, &pr);
        // `Freq10` = 10 Hz; over 2 s -> `(df * 10 / 2) * 10 = df * 50` in 0.1 Hz/s.
        let up_rate = ((up2 as i64 - up_freq as i64) * 50).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
        let linear = t.kind == ferrite_core::sat::Kind::Linear;
        self.sat.comp.seq = self.sat.comp.seq.wrapping_add(1);
        let pkt = SyncPacket {
            sender_id: self.sat.comp.my_id,
            call: SyncPacket::pack_call(self.set.callsign.as_bytes()),
            norad: s.id,
            up_freq,
            down_freq,
            trim: pr.trim,
            tone: t.tone,
            flags: SyncPacket::pack_flags(linear, pr.hd, pr.power, pr.tp, pr.uhf_only),
            seq: self.sat.comp.seq,
            up_rate,
        };
        self.sat.comp.tx_words = Some(pkt.encode_words());
        self.sat.comp.tx_dirty_at = 0;
        self.sat.comp.last_tx_at = self.now.max(1);
        #[cfg(feature = "hiram-sat-flight")]
        {
            self.sat.comp.burst = FlightBurst::Pending { mailbox: None };
        }
        self.out.push(RadioCmd::SatComp(sc::CMD_BURST_NOW));
    }

    /// Standalone HIRAM-SAT payload FSK burst (no terrestrial pass required).
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn hiram_sat_burst(&mut self, mode: u8) {
        use ferrite_core::sat::companion::{self as sc, CompanionRole, SyncPacket};
        #[cfg(feature = "hiram-sat-flight")]
        if !self.hiram_sat_can_stage() {
            return;
        }
        if self.sat.comp.role != CompanionRole::FdxRx {
            return;
        }
        self.sat.comp.seq = self.sat.comp.seq.wrapping_add(1);
        let call = if self.set.callsign.is_empty() { b"HIRAM" as &[u8] } else { self.set.callsign.as_bytes() };
        let pkt = SyncPacket {
            sender_id: self.sat.comp.my_id,
            call: SyncPacket::pack_call(call),
            norad: 73,
            up_freq: 14_596_500,
            down_freq: 43_564_000,
            trim: 0,
            tone: 0,
            flags: SyncPacket::pack_flags(true, mode & 1 != 0, 0, mode & 3, false),
            seq: self.sat.comp.seq,
            up_rate: 0,
        };
        self.sat.comp.tx_words = Some(pkt.encode_words());
        self.sat.comp.tx_dirty_at = 0;
        self.sat.comp.last_tx_at = self.now.max(1);
        #[cfg(feature = "hiram-sat-flight")]
        {
            self.sat.comp.burst = FlightBurst::Pending { mailbox: None };
        }
        self.out.push(RadioCmd::SatComp(sc::CMD_BURST_NOW));
    }

    /// The packet slot and its untagged completion belong to one burst at a time.
    #[cfg(feature = "hiram-sat-flight")]
    fn hiram_sat_can_stage(&self) -> bool {
        self.sat.comp.burst == FlightBurst::Idle && self.sat.comp.fc.can_tx(self.batt, self.now)
    }

    /// True if HIRAM-SAT flight RF transmission is currently authorized (mirrored to radio-task `FLIGHT_RF_ALLOWED`).
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_rf_allowed(&self) -> bool {
        self.sat.comp.burst != FlightBurst::Cancelling
            && self.sat.comp.fc.can_tx_interlock(self.batt, self.now, self.sat.comp.burst != FlightBurst::Idle)
    }

    /// Called when the radio task confirms hardware completion (or abort) of a staged flight FSK burst/beacon.
    /// Only actual hardware completion increments `beacons_tx`, charges duty seconds, and marks mailbox delivered.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_on_tx_done(&mut self, ok: bool, was_beacon: bool) {
        let mb = match core::mem::take(&mut self.sat.comp.burst) {
            FlightBurst::Idle => return,
            FlightBurst::Pending { mailbox } => mailbox,
            FlightBurst::Cancelling => None,
        };
        self.sat.comp.tx_words = None;
        if ok {
            self.sat.comp.fc.record_tx_s(self.now, 1);
            if was_beacon {
                self.sat.comp.fc.beacons_tx = self.sat.comp.fc.beacons_tx.wrapping_add(1);
                if let Some(slot) = mb {
                    self.sat.comp.fc.mailbox.confirm_delivered(slot as usize);
                }
            }
        }
    }

    /// True while a peer HIRAM-SAT radio has sent a direct UART frame within the last 2.5 s.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_uart_ok(&self) -> bool {
        let rx = self.sat.comp.uart_rx_at;
        rx != 0 && self.now.wrapping_sub(rx) < 2_500
    }

    /// Enqueue one `0x3E` frame into the 8-slot FIFO (drops oldest only if completely full).
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_uart_push(&mut self, seq: u8, payload: [u8; 8]) {
        if self.sat.comp.uart_tx_len >= 8 {
            self.sat.comp.uart_tx_head = (self.sat.comp.uart_tx_head + 1) & 7;
            self.sat.comp.uart_tx_len = 7;
        }
        let idx = ((self.sat.comp.uart_tx_head + self.sat.comp.uart_tx_len) & 7) as usize;
        self.sat.comp.uart_tx_q[idx] = (seq, payload);
        self.sat.comp.uart_tx_len += 1;
        self.sat.comp.uart_tx_at = self.now.max(1);
    }

    /// Clear all pending outbound `0x3E` frames (e.g. on manual role flip).
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_uart_clear(&mut self) {
        self.sat.comp.uart_tx_head = 0;
        self.sat.comp.uart_tx_len = 0;
        self.sat.comp.uart_tx_at = 0;
        self.sat.comp.uart_hb_at = 0;
    }

    /// Stage a direct peer-to-peer UART frame (`kind`: 1=heartbeat, 2=mailbox, 3=ack, 4=voice_parrot, 5=hf_iris, 6=aprs_digi, 7=ulaw_voice, 8=orbital_lab, 9=signed_cmd, 10=ble_sensor).
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_uart_send(&mut self, kind: u8, role_b: bool, mode: u8, ack_seq: u8) {
        let seq = self.sat.comp.uart_tx_seq.wrapping_add(1);
        self.sat.comp.uart_tx_seq = seq;
        let slot_odd = ((self.now / 15_000) & 1) == 1;
        let st_byte = (self.sat.comp.fc.state as u8)
            | if kind == 1 && slot_odd { 0x40 } else { 0 }
            | if self.sat.comp.fc.limits.rf_inhibit { 0x80 } else { 0 };
        let payload = if kind == 1 {
            self.sat.comp.uart_hb_at = self.now.max(1);
            [1, role_b as u8, mode, seq, self.sat.comp.fc.hf.f0f2_tenths_mhz, self.batt, st_byte, 73]
        } else {
            [kind, role_b as u8, mode, seq, ack_seq, self.batt, st_byte, 73]
        };
        self.hiram_sat_uart_push(seq, payload);
    }

    /// Stage a custom 8-byte `0x3E` UART peer payload directly.
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_uart_send_raw(&mut self, mut payload: [u8; 8]) {
        let seq = self.sat.comp.uart_tx_seq.wrapping_add(1);
        self.sat.comp.uart_tx_seq = seq;
        payload[3] = seq;
        self.hiram_sat_uart_push(seq, payload);
    }

    /// Start a real 8-band SI4732/BK4829 Topside HF Iris (3.55-28.07 MHz) sweep.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_start_hf_sweep(&mut self) {
        if !matches!(self.screen, crate::Screen::HiramSat(_)) || self.low_power() {
            return;
        }
        self.sat.comp.fc.hf.valid_mask = 0;
        self.sat.comp.fc.hf.f0f2_tenths_mhz = 0;
        self.sat.comp.hf_sweep_idx = 0;
        if self.radio.mode == crate::screens::activity::Mode::HfIris {
            self.hiram_sat_tune_band(); // restart while already owning the receiver
        } else {
            self.reconcile_mode();
        }
    }

    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_sweeping(&self) -> bool {
        (self.sat.comp.hf_sweep_idx as usize) < HF_IRIS_KHZ.len()
    }

    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_tune_band(&mut self) {
        let freq = u32::from(HF_IRIS_KHZ[self.sat.comp.hf_sweep_idx as usize]) * 100;
        self.sat.comp.hf_sweep_at = self.now;
        self.out.push(RadioCmd::Hf { freq, mode: 0, on: true });
    }

    /// Release the payload on every exit path, including a long BACK or timeout.
    #[cfg(feature = "hiram-sat-flight")]
    pub(crate) fn hiram_sat_leave(&mut self) {
        self.sat.comp.payload_open = false;
        self.sat_comp_set_role(ferrite_core::sat::companion::CompanionRole::Off);
        self.out.push(RadioCmd::HfSpeaker(true));
        self.hiram_sat_cancel_burst();
        if self.aprs_on() {
            self.set_aprs_mode(false);
        }
    }

    #[cfg(feature = "hiram-sat-flight")]
    fn hiram_sat_cancel_burst(&mut self) {
        if self.sat.comp.burst != FlightBurst::Idle {
            self.sat.comp.burst = FlightBurst::Cancelling;
        }
        self.sat.comp.tx_words = None;
    }

    /// Immediately silence every active RF transmitter, experiment VM, and receiver sweep on entering Inhibited/Safe.
    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    pub(crate) fn hiram_sat_kill_all_rf(&mut self) {
        use ferrite_core::hiram_sat::ParrotState;
        use ferrite_core::sat::companion::CMD_OFF;
        self.sat.comp.hf_sweep_idx = 0xFF;
        self.sat.comp.fc.vm.active_id = 0;
        self.sat.comp.fc.vm.op_len = 0;
        self.sat.comp.fc.vm.pc = 0;
        self.sat.comp.fc.voice.flea_bridge_on = false;
        self.sat.comp.fc.voice.parrot = ParrotState::Idle;
        self.hiram_sat_cancel_burst();
        self.out.push(RadioCmd::SubHzTx { freq: 0, m: 0, gain_flea: 0, pa: 0 });
        self.out.push(RadioCmd::SatComp(CMD_OFF));
        self.out.push(RadioCmd::Hf { freq: 0, mode: 0, on: false });
        if self.aprs_on() {
            self.set_aprs_mode(false);
        }
    }

    /// Log a decoded Topside HF FT8/WSPR Maidenhead breakthrough grid into the flight computer.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_on_hf_spot(&mut self, grid: [u8; 4], band_mhz: u8, snr_db: i8, mode: u8) {
        self.sat.comp.fc.hf.log_grid(grid, band_mhz, snr_db, mode);
    }

    /// Stage one real RF Health Beacon / Mailbox downlink burst on 435.640 MHz when TX limits allow.
    /// Packs the actual 16-byte `HealthBeacon` + sequence + optional peeked mailbox summary into the 32-byte FSK
    /// payload. Does NOT mark mailbox delivered or charge duty_s until hardware TX completion (`hiram_sat_on_tx_done`).
    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    pub(crate) fn hiram_sat_beacon_now(&mut self) {
        use ferrite_core::sat::companion as sc;
        if !self.hiram_sat_can_stage() {
            return;
        }
        let role_b = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
        let beacon = self.sat.comp.fc.build_beacon(self.batt, self.hiram_sat_uart_ok(), role_b, self.now);
        let mut raw = [0u8; 32];
        raw[..16].copy_from_slice(&beacon);
        raw[16] = self.sat.comp.fc.beacons_tx as u8; // downlink sequence number
        let mailbox = self.sat.comp.fc.mailbox.peek_undelivered().map(|(slot, mb)| {
            raw[17..23].copy_from_slice(&mb.from);
            let n = (mb.text_len as usize).min(9);
            raw[23..23 + n].copy_from_slice(&mb.text[..n]);
            slot as u8
        });
        let mut words = [0u16; sc::WORDS];
        for i in 0..sc::WORDS {
            words[i] = u16::from_be_bytes([raw[i * 2], raw[i * 2 + 1]]);
        }
        self.sat.comp.tx_words = Some(words);
        self.sat.comp.burst = FlightBurst::Pending { mailbox };
        self.sat.comp.fc.beacon_at_ms = self.now.max(1);
        self.out.push(RadioCmd::SatComp(sc::CMD_BURST_NOW));
    }

    /// Advance the real Topside HF Iris sweep, Voice Parrot state machine, scheduled RF Beacon, RAM cross-cal expiry, and ExpVM.
    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    pub(crate) fn hiram_sat_hf_sweep_tick(&mut self, live: &ferrite_core::msg::LiveAll) {
        use ferrite_core::hiram_sat::{ulaw_encode, ExpOp, FlightState, ParrotState};
        // 0. Roll 10-minute duty-cycle window and enforce continuous thermal/inhibit cutoffs on active SubHzTx/APRS
        self.sat.comp.fc.tick_duty(self.now);
        if self.sat.comp.fc.voice.flea_bridge_on && !self.sat.comp.fc.can_tx(self.batt, self.now) {
            self.sat.comp.fc.voice.flea_bridge_on = false;
            self.out.push(RadioCmd::SubHzTx { freq: 0, m: 0, gain_flea: 0, pa: 0 });
        }
        if self.aprs_on() && (self.sat.comp.fc.limits.rf_inhibit || !self.sat.comp.fc.state.tx_allowed()) {
            self.set_aprs_mode(false);
        }
        // 1. Auto-revert RAM cross-radio calibration on timeout
        self.sat.comp.fc.lab.tick(self.now);

        // 2. Voice Parrot simplex store-and-forward state machine (Recording 3s -> Replaying 2s -> Idle)
        match self.sat.comp.fc.voice.parrot {
            ParrotState::Recording => {
                // Capture live audio envelope into u-law Parrot buffer
                let s = (live.tx.mic as i16).wrapping_mul(128);
                let u = ulaw_encode(s);
                self.sat.comp.fc.voice.push_ulaw(&[u]);
                if self.now.wrapping_sub(self.sat.comp.fc.voice.parrot_at_ms) >= 3_000 {
                    self.sat.comp.fc.voice.parrot = ParrotState::Replaying;
                    self.sat.comp.fc.voice.parrot_at_ms = self.now.max(1);
                    self.sat.comp.fc.voice.frames_tx = self.sat.comp.fc.voice.frames_tx.wrapping_add(1);
                    if self.sat.comp.fc.can_tx(self.batt, self.now) {
                        self.hiram_sat_burst(2);
                        self.out.push(RadioCmd::Beep { hz: 880, ms: 90 });
                    }
                }
            }
            ParrotState::Replaying => {
                if self.now.wrapping_sub(self.sat.comp.fc.voice.parrot_at_ms) >= 2_000 {
                    self.sat.comp.fc.voice.parrot = ParrotState::Idle;
                }
            }
            ParrotState::Idle => {}
        }

        // 3. Coordinated public RF Health Beacon on 435.640 MHz (zero A+B RF collision!):
        //    - Radio B (`role_b == true`): primary UHF telemetry downlink every 30 s on even 15 s slots.
        //    - Radio A (`role_b == false`): backup-only when companion UART is dead (`!uart_ok`), staggered on odd 15 s slots!
        if self.sat.comp.fc.state == FlightState::Nominal {
            let role_b = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
            let slot_odd = ((self.now / 15_000) & 1) == 1;
            let my_turn = if role_b {
                !slot_odd
            } else {
                let b_odd = slot_odd ^ self.sat.comp.peer_slot_flip;
                !self.hiram_sat_uart_ok() && b_odd
            };
            if self.sat.comp.fc.beacon_at_ms == 0 {
                if my_turn {
                    self.hiram_sat_beacon_now();
                } else {
                    self.sat.comp.fc.beacon_at_ms = self.now.max(1);
                }
            } else if my_turn && self.now.wrapping_sub(self.sat.comp.fc.beacon_at_ms) >= 28_000 {
                self.hiram_sat_beacon_now();
            }
        }

        // 4. Step bounded Level 2 Experiment VM (auto-reverts state to Nominal on finish/expiry)
        if let Some(op) = self.sat.comp.fc.vm.tick(self.now) {
            let role_b = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
            match op {
                ExpOp::HfIrisSweep => self.hiram_sat_start_hf_sweep(),
                ExpOp::LabCouplingSweep => {
                    self.out.push(RadioCmd::HiramLab(2));
                    // Report PENDING (p[4]=2) — never fabricate constant measurements!
                    self.hiram_sat_uart_send_raw([8, role_b as u8, 2, 0, 2, 0, 0, 73]);
                }
                ExpOp::LabModScope => {
                    self.out.push(RadioCmd::HiramLab(3));
                    self.hiram_sat_uart_send_raw([8, role_b as u8, 3, 0, 2, 0, 0, 73]);
                }
                ExpOp::CrossRadioCal => {
                    self.sat.comp.fc.lab.apply_ram_cal(258, -45, self.now, 60_000);
                }
                ExpOp::BeaconHealth => {
                    self.hiram_sat_beacon_now();
                }
                ExpOp::VoiceParrot => {
                    self.sat.comp.fc.voice.parrot = ParrotState::Recording;
                    self.sat.comp.fc.voice.parrot_at_ms = self.now.max(1);
                    self.hiram_sat_uart_send(4, role_b, 2, 0);
                }
                ExpOp::Nop => {}
            }
        } else if self.sat.comp.fc.state == FlightState::Experiment && self.sat.comp.fc.vm.active_id == 0 {
            self.sat.comp.fc.state = FlightState::Nominal;
        }

        // 5. Advance real 8-band SI4732/BK4829 Topside HF Iris sweep
        let idx = self.sat.comp.hf_sweep_idx;
        if !self.hiram_sat_sweeping() || self.radio.mode != crate::screens::activity::Mode::HfIris {
            return;
        }
        let elapsed = self.now.wrapping_sub(self.sat.comp.hf_sweep_at);
        if elapsed < 400 {
            return;
        }
        let role_b = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
        let want_freq = (HF_IRIS_KHZ[idx as usize] as u32) * 100;
        // `ModeLive::Hf` reports `loading == 255` once the SI4732/BK4829 is settled and reporting live RSQ.
        // Wait up to 1.8 s per band (e.g. cold SI4732 power-up on band 0) before timing out and stepping on.
        let mut settled = false;
        if let ferrite_core::msg::ModeLive::Hf { freq, rssi, snr, loading, .. } = live.mode {
            if freq == want_freq && loading == 255 {
                settled = true;
                let rssi_i8 = rssi.clamp(-127, 0) as i8;
                self.sat.comp.fc.hf.update_band(idx as usize, rssi_i8, snr);
                let seq = self.sat.comp.uart_tx_seq.wrapping_add(1);
                self.sat.comp.uart_tx_seq = seq;
                let mhz = (HF_IRIS_KHZ[idx as usize] / 1000) as u8;
                let rssi_u8 = (rssi_i8 as i16 + 128).clamp(0, 255) as u8;
                self.hiram_sat_uart_push(seq, [5, role_b as u8, idx, seq, rssi_u8, snr, mhz, 73]);
            }
        }
        if !settled && elapsed < 1_800 {
            return;
        }
        let next = idx + 1;
        if (next as usize) < HF_IRIS_KHZ.len() {
            self.sat.comp.hf_sweep_idx = next;
            self.hiram_sat_tune_band();
        } else {
            self.sat.comp.hf_sweep_idx = u8::MAX;
            self.reconcile_mode();
        }
    }

    /// Take the oldest pending direct UART peer frame for emission on the cable UART only.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_take_uart_tx(&mut self) -> Option<(u8, [u8; 8])> {
        if self.sat.comp.uart_tx_len == 0 {
            return None;
        }
        let item = self.sat.comp.uart_tx_q[self.sat.comp.uart_tx_head as usize];
        self.sat.comp.uart_tx_head = (self.sat.comp.uart_tx_head + 1) & 7;
        self.sat.comp.uart_tx_len -= 1;
        Some(item)
    }

    /// Take any pending BLE-only sensor/camera trigger frame (never echoed back onto cable UART!).
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_take_ble_tx(&mut self) -> Option<(u8, [u8; 8])> {
        self.sat.comp.ble_tx_pend.take()
    }

    /// Handle an incoming `0x3F` (`HIRAM_SAT_CAM`) raw JPEG chunk from the BLE XIAO ESP32-S3 Sense:
    /// updates `CamState` metadata and stages the chunk for zero-copy BLE->USB pass-through to Mission Control.
    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    pub fn hiram_sat_cam_chunk_rx(&mut self, seq: u8, p: &[u8]) {
        if p.len() < 4 {
            return;
        }
        self.sat.comp.fc.cam.on_frame(p[0], p[1], p[2], p[3]);
        let n = p.len().min(68);
        self.sat.comp.cam_tx_buf[..n].copy_from_slice(&p[..n]);
        self.sat.comp.cam_tx_len = n as u8;
        self.sat.comp.cam_tx_seq = seq;
    }

    /// Take a staged `0x3F` JPEG chunk for immediate emission on the USB cable UART.
    #[cfg(feature = "hiram-sat-flight")]
    pub fn hiram_sat_take_cam_tx(&mut self) -> Option<(u8, usize, [u8; 68])> {
        let len = self.sat.comp.cam_tx_len as usize;
        if len == 0 {
            return None;
        }
        self.sat.comp.cam_tx_len = 0;
        Some((self.sat.comp.cam_tx_seq, len, self.sat.comp.cam_tx_buf))
    }

    /// Handle an incoming direct UART peer frame (`msg::HIRAM_SAT_PEER`) from the mated radio or Mission Control.
    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    pub fn hiram_sat_uart_rx(&mut self, p: &[u8]) {
        use ferrite_core::hiram_sat::{ExpOp, FlightState};
        if p.len() < 8 {
            return;
        }
        let (kind, peer_role, peer_mode, seq) = (p[0], p[1], p[2], p[3]);
        let my_role = matches!(self.screen, crate::Screen::HiramSat(s) if s.role_b);
        // Only companion heartbeats (kind=1) from the opposite mated radio refresh UART link freshness;
        // BLE sensor traffic (kind=10/11) must NEVER mask a disconnected companion UART!
        if kind == 1 && peer_role != my_role as u8 {
            self.sat.comp.uart_rx_at = self.now.max(1);
            self.sat.comp.uart_peer_role = peer_role;
            let peer_odd = (p[6] & 0x40) != 0;
            let my_odd = ((self.now / 15_000) & 1) == 1;
            self.sat.comp.peer_slot_flip = peer_odd != my_odd;
        }
        match kind {
            2 => {
                // Store-and-forward Mailbox packet -> enqueue & immediately ACK!
                self.sat.comp.uart_rx_cnt = self.sat.comp.uart_rx_cnt.wrapping_add(1);
                self.sat.comp.fc.mailbox.push(b"PEER", b"CQ", b"0x3E MAILBOX", seq, false);
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            3 => {
                // Peer acknowledged our UART packet!
                self.sat.comp.uart_ack_cnt = self.sat.comp.uart_ack_cnt.wrapping_add(1);
            }
            4 => {
                // Voice Relay / Voice Parrot trigger -> start real Recording->Replaying state machine & ACK!
                self.sat.comp.uart_voice_cnt = self.sat.comp.uart_voice_cnt.wrapping_add(1);
                self.sat.comp.fc.voice.parrot = ferrite_core::hiram_sat::ParrotState::Recording;
                self.sat.comp.fc.voice.parrot_at_ms = self.now.max(1);
                self.out.push(RadioCmd::Beep { hz: 880, ms: 80 });
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            5 => {
                // Topside HF Iris f0F2: p[6]==0 triggers real SI4732 sweep; p[6]>0 carries measured band!
                if p[6] == 0 {
                    self.hiram_sat_start_hf_sweep();
                } else {
                    let b = (peer_mode as usize).min(HF_IRIS_KHZ.len() - 1);
                    let rssi = (p[4] as i16 - 128).clamp(-127, 0) as i8;
                    self.sat.comp.fc.hf.update_band(b, rssi, p[5]);
                    self.sat.comp.uart_hf_cnt = self.sat.comp.uart_hf_cnt.wrapping_add(1);
                }
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            6 => {
                // 145.825 MHz AX.25 APRS Digipeater relay frame -> count & ACK!
                self.sat.comp.uart_aprs_cnt = self.sat.comp.uart_aprs_cnt.wrapping_add(1);
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            7 => {
                // Real-time wired UART u-law voice PCM frame (4 samples in p[4..8]) -> buffer & ACK!
                self.sat.comp.fc.voice.push_ulaw(&p[4..8]);
                self.sat.comp.uart_voice_cnt = self.sat.comp.uart_voice_cnt.wrapping_add(1);
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            8 => {
                // Orbital Hiram RF Lab: p[4]==0 is a request (op=2 coupling sweep, op=3 3x ModScope, op=4 RAM cal);
                // p[4]!=0 is a result reply (record only, never ping-pong back!).
                if p[4] != 0 {
                    self.sat.comp.uart_ack_cnt = self.sat.comp.uart_ack_cnt.wrapping_add(1);
                    return;
                }
                match peer_mode {
                    2 | 3 => {
                        // Invoke real RadioCmd::HiramLab(op) & report PENDING (p[4]=2) — never fabricate measurements!
                        self.out.push(RadioCmd::HiramLab(peer_mode));
                        self.hiram_sat_uart_send_raw([8, my_role as u8, peer_mode, 0, 2, 0, 0, 73]);
                    }
                    4 => {
                        // RAM Cross-Radio Cal requires valid HMAC-SHA256 + monotonic seq in p[5..7]
                        let mac = u16::from_le_bytes([p[5], p[6]]);
                        if !self.sat.comp.fc.vm.verify_and_accept(seq as u16, &p[..5], mac) {
                            self.hiram_sat_uart_send_raw([
                                9,
                                my_role as u8,
                                0,
                                0,
                                0xC0 | (self.sat.comp.fc.state as u8),
                                self.sat.comp.fc.limits.rf_inhibit as u8,
                                self.sat.comp.fc.vm.rejected as u8,
                                73,
                            ]);
                            return;
                        }
                        self.sat.comp.fc.lab.apply_ram_cal(258, -45, self.now, 60_000);
                        self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
                    }
                    _ => {
                        self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
                    }
                }
            }
            9 => {
                // Level 1/2 Command: bit 7 of p[4] marks a status reply (never re-trigger on peer!).
                if p[4] & 0x80 != 0 {
                    self.sat.comp.uart_ack_cnt = self.sat.comp.uart_ack_cnt.wrapping_add(1);
                    return;
                }
                // Enforce RFC 2104 HMAC-SHA256 + monotonic replay counter on every privileged kind=9 command!
                let mac = u16::from_le_bytes([p[5], p[6]]);
                if !self.sat.comp.fc.vm.verify_and_accept(seq as u16, &p[..5], mac) {
                    self.hiram_sat_uart_send_raw([
                        9,
                        my_role as u8,
                        0,
                        0,
                        0xC0 | (self.sat.comp.fc.state as u8),
                        self.sat.comp.fc.limits.rf_inhibit as u8,
                        self.sat.comp.fc.vm.rejected as u8,
                        73,
                    ]);
                    return;
                }
                match p[4] {
                    0 => {
                        // Never allow Experiment arming to escape Safe or Inhibited!
                        if self.sat.comp.fc.limits.rf_inhibit || self.sat.comp.fc.state != FlightState::Nominal {
                            self.sat.comp.fc.vm.rejected = self.sat.comp.fc.vm.rejected.wrapping_add(1);
                            self.hiram_sat_uart_send_raw([
                                9,
                                my_role as u8,
                                0,
                                0,
                                0xC0 | (self.sat.comp.fc.state as u8),
                                self.sat.comp.fc.limits.rf_inhibit as u8,
                                self.sat.comp.fc.vm.rejected as u8,
                                73,
                            ]);
                            return;
                        }
                        let exp_id = if peer_mode == 0 { 17 } else { peer_mode };
                        self.sat.comp.fc.state = FlightState::Experiment;
                        self.sat.comp.fc.vm.schedule(
                            exp_id,
                            &[ExpOp::LabModScope, ExpOp::CrossRadioCal, ExpOp::BeaconHealth],
                            self.now,
                            120_000,
                        );
                    }
                    1 => {
                        // Explicit RF INHIBIT ON (never a toggle!) -> immediately silence all RF!
                        self.sat.comp.fc.limits.rf_inhibit = true;
                        self.sat.comp.fc.state = FlightState::Inhibited;
                        self.hiram_sat_kill_all_rf();
                    }
                    2 => {
                        // Explicit SAFE MODE -> latch rf_inhibit=true & immediately silence all RF + ExpVM!
                        self.sat.comp.fc.limits.rf_inhibit = true;
                        self.sat.comp.fc.state = FlightState::Safe;
                        self.hiram_sat_kill_all_rf();
                    }
                    3 => {
                        // Explicit ENABLE NOMINAL -> restore companion radio role after CMD_OFF
                        use ferrite_core::sat::companion::CompanionRole;
                        self.sat.comp.fc.limits.rf_inhibit = false;
                        self.sat.comp.fc.state = FlightState::Nominal;
                        self.sat_comp_set_role(if my_role {
                            CompanionRole::FdxTx
                        } else {
                            CompanionRole::FdxRx
                        });
                    }
                    _ => {
                        // Reject any unknown subcommand — NEVER clear rf_inhibit on unknown input!
                        self.sat.comp.fc.vm.rejected = self.sat.comp.fc.vm.rejected.wrapping_add(1);
                        self.hiram_sat_uart_send_raw([
                            9,
                            my_role as u8,
                            0,
                            0,
                            0xC0 | (self.sat.comp.fc.state as u8),
                            self.sat.comp.fc.limits.rf_inhibit as u8,
                            self.sat.comp.fc.vm.rejected as u8,
                            73,
                        ]);
                        return;
                    }
                }
                self.hiram_sat_uart_send_raw([
                    9,
                    my_role as u8,
                    self.sat.comp.fc.vm.active_id,
                    0,
                    0x80 | (self.sat.comp.fc.state as u8),
                    self.sat.comp.fc.limits.rf_inhibit as u8,
                    self.sat.comp.fc.vm.completed as u8,
                    73,
                ]);
            }
            10 => {
                // Restricted BLE sensor node record (node=p[2], quantity=p[4] 1..7, value=p[5], p[6] bit 7 = FAULT)
                let valid = (p[6] & 0x80) == 0;
                let val = if p[4] <= 2 { (p[5] as i8) as i16 } else { p[5] as i16 };
                self.sat.comp.fc.sensors.record(peer_mode, seq, p[4], val, valid, self.now);
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            11 => {
                // Earth-Cam: p[4]==0xFF is a capture trigger from cable/USB -> stage strictly for BLE UART (NEVER echo back onto cable!).
                if p[4] == 0xFF {
                    let bseq = self.sat.comp.uart_tx_seq.wrapping_add(1);
                    self.sat.comp.uart_tx_seq = bseq;
                    self.sat.comp.ble_tx_pend = Some((bseq, [11, my_role as u8, peer_mode, bseq, 0xFF, 0, 0, 73]));
                } else {
                    self.sat.comp.fc.cam.on_frame(peer_mode, p[4], p[5], p[6]);
                    self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
                }
            }
            12 => {
                // Zero-wire Flea-Power FM Audio Bridge toggle (BK1 0V PA internal cradle link via SubHzTx flea_only)
                let on = !self.sat.comp.fc.voice.flea_bridge_on && self.sat.comp.fc.can_tx(self.batt, self.now);
                self.sat.comp.fc.voice.flea_bridge_on = on;
                if on {
                    self.sat.comp.fc.record_tx_s(self.now, 1);
                }
                self.out.push(RadioCmd::SubHzTx {
                    freq: if on { 43_564_000 } else { 0 },
                    m: if on { 128 } else { 0 },
                    gain_flea: if on { 0x80 | 40 } else { 0 },
                    pa: 0,
                });
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            13 => {
                // Topside HF FT8/WSPR Maidenhead breakthrough grid spot: grid in p[4..8] (4 ASCII chars), band=p[2]
                self.hiram_sat_on_hf_spot([p[4], p[5], p[6], p[7]], peer_mode, -10, 0);
                self.hiram_sat_uart_send(3, my_role, peer_mode, seq);
            }
            _ => {}
        }
    }

    /// Locked Master's Doppler-extrapolated uplink plus independent local `FDX TX` XIT offset.
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_up(&self, peer: &ferrite_core::sat::companion::Peer) -> Freq10 {
        let elapsed = self.now.wrapping_sub(peer.last_ms);
        let base = peer.pkt.extrapolated_up(elapsed);
        if base == 0 {
            0
        } else {
            (base as i64 + self.sat.comp.xit_10hz as i64).max(1) as Freq10
        }
    }

    /// Push the locked Master's Doppler-extrapolated uplink + mode/power to the Radio task (`FDX TX`).
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_push_locked(&mut self, force: bool) {
        let Some(peer) = self.sat.comp.peers.locked_peer().copied() else { return };
        let up = self.sat_comp_up(&peer);
        let pwr = self.sat.comp.tx_power_ovr.unwrap_or(peer.pkt.power()).min(2);
        let linear = peer.pkt.linear();
        let power_wire = pwr | if linear { ferrite_core::msg::SAT_POWER_LINEAR } else { 0 };
        let was = self.sat.sent;
        if force || peer.pkt.tone != was.2 || peer.pkt.cw() != was.3 || power_wire != was.4 {
            self.out.push(RadioCmd::SatTone { tone: peer.pkt.tone, hd: peer.pkt.cw(), power: power_wire });
        }
        if force || up != was.1 {
            self.out.push(RadioCmd::SatUp(up));
        }
        self.sat.sent = (peer.pkt.down_freq, up, peer.pkt.tone, peer.pkt.cw(), power_wire);
    }

    /// Periodic companion tick (runs inside `sat_tick` even without GPS clock).
    #[cfg(feature = "flavour-hiram")]
    fn sat_comp_tick(&mut self, _now_utc: Option<u32>) {
        use ferrite_core::sat::companion::CompanionRole;
        #[cfg(feature = "hiram-sat-flight")]
        if let crate::Screen::HiramSat(s) = self.screen {
            if self.sat.comp.uart_tx_len < 6
                && (self.sat.comp.uart_hb_at == 0 || self.now.wrapping_sub(self.sat.comp.uart_hb_at) >= 1_000)
            {
                self.hiram_sat_uart_send(1, s.role_b, s.mode, 0);
            }
        }
        match self.sat.comp.role {
            CompanionRole::Off => {}
            CompanionRole::FdxRx => {
                if self.sat.comp.tx_dirty_at != 0 && self.now.wrapping_sub(self.sat.comp.tx_dirty_at) < 0x8000_0000 {
                    self.sat_comp_queue_burst();
                } else if self.sat.comp.beacon_until != 0 {
                    if self.now.wrapping_sub(self.sat.comp.beacon_until) < 0x8000_0000 {
                        self.sat.comp.beacon_until = 0;
                    } else if self.now.wrapping_sub(self.sat.comp.last_tx_at) >= 4_000 {
                        self.sat_comp_queue_burst();
                    }
                }
            }
            CompanionRole::FdxTx => {
                self.sat.comp.peers.prune(self.now);
                let sec = self.now / 1000;
                if sec != self.sat.comp.last_extrap_s {
                    self.sat.comp.last_extrap_s = sec;
                    self.sat_comp_push_locked(false);
                }
            }
        }
    }

    /// PTT on the `FDX TX` companion screen: keys the locked Master's Doppler-extrapolated uplink!
    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn sat_comp_ptt(&mut self) {
        use crate::screens::transmit;
        use ferrite_core::txplan::{self, Refusal};
        let Some(peer) = self.sat.comp.peers.locked_peer().copied() else {
            self.show_toast(b"FDX TX", b"Pair with RX radio first", false);
            return;
        };
        if peer.pkt.up_freq == 0 {
            return transmit::refuse(self, SAT_SLOT, Refusal::ReceiveOnlyHere);
        }
        if self.qmenu.is_some() || self.remote_tx_refused() {
            return;
        }
        let up = self.sat_comp_up(&peer);
        let refusal = if self.radio.keyed.is_some() {
            Some(Refusal::InProgress)
        } else if !self.radio.tx_built {
            Some(Refusal::RxOnlyBuild)
        } else if self.radio.batt_cut {
            Some(Refusal::Battery)
        } else {
            txplan::check(up, self.set.tx_region(), self.set.extend_tx).err()
        };
        if let Some(r) = refusal {
            return transmit::refuse(self, SAT_SLOT, r);
        }
        self.sat_comp_push_locked(true);
        self.radio.keyed = Some(SAT_SLOT);
        self.radio.refusals_at_key = self.radio.refusals_seen;
        self.radio.t0 = self.now;
        let region = txplan::Region::ALL.iter().position(|&r| r == self.set.tx_region()).unwrap_or(0) as u8;
        self.out.push(RadioCmd::TxPlan { tx: up, region, extend: self.set.extend_tx, confirmed: false });
        self.out.push(RadioCmd::Transmit { slot: SAT_SLOT, on: true });
    }

    /// SAT-1 (decision 503): the pass list: both chips kept with nothing tuned, once, unkeyed; the next pass page
    /// tunes its downlink at once.
    fn sat_idle(&mut self) {
        if self.sat.sent.0 != ferrite_core::msg::SAT_IDLE && self.radio.keyed.is_none() {
            self.out.push(RadioCmd::SatRx(ferrite_core::msg::SAT_IDLE));
            (self.sat.sent, self.sat.sent_s) = ((ferrite_core::msg::SAT_IDLE, 0, 0, false, 0), 0);
        }
    }

    /// PTT on the pass page (SAT-10, SAT-13): the uplink keyed with the access tone (the arming tone first on a
    /// pass's first key-up), or refused as any key-up.
    pub(crate) fn sat_ptt(&mut self) {
        use crate::screens::transmit;
        use ferrite_core::txplan::{self, Refusal};
        let Some((p, _, t, _)) = self.sat_cur() else { return };
        if !t.tx() {
            return transmit::refuse(self, SAT_SLOT, Refusal::ReceiveOnlyHere);
        }
        if self.qmenu.is_some() || self.remote_tx_refused() {
            return;
        }
        let up = self.sat.sent.1.max(t.up);
        let refusal = if let Some(r) = transmit::person_refusal(self) {
            Some(r) // TX-24.2, TX-52
        } else if self.radio.keyed.is_some() {
            Some(Refusal::InProgress)
        } else if !self.radio.tx_built {
            Some(Refusal::RxOnlyBuild)
        } else if self.radio.batt_cut {
            Some(Refusal::Battery)
        } else {
            txplan::check(up, self.set.tx_region(), self.set.extend_tx).err()
        };
        if let Some(r) = refusal {
            return transmit::refuse(self, SAT_SLOT, r);
        }
        if t.arm != 0 && self.sat.armed != p.aos {
            self.sat.armed = p.aos;
            self.sat.arm_until = self.now.wrapping_add(ARM_MS);
        } else {
            self.sat.arm_until = self.now;
        }
        self.radio.keyed = Some(SAT_SLOT);
        self.radio.refusals_at_key = self.radio.refusals_seen; // TX-50
        self.radio.t0 = self.now;
        if let Some(now) = self.sat_now() {
            self.sat_retune(now, true);
        }
        let region = txplan::Region::ALL.iter().position(|&r| r == self.set.tx_region()).unwrap_or(0) as u8;
        self.out.push(RadioCmd::TxPlan { tx: self.sat.sent.1, region, extend: self.set.extend_tx, confirmed: false });
        self.out.push(RadioCmd::Transmit { slot: SAT_SLOT, on: true });
    }
}

/// The simulator's and bench builds' satellites: data.ferritefw.dev's fixture (CelesTrak elements of Oct 31,
/// 2026, SatNOGS transponders; CC BY-SA 4.0), as Console would send them; SO-50's arming tone added (SAT-10), the
/// ISS's SSTV downlink on 145.800 MHz (SAT-14.1).
#[inline(never)]
pub fn sample() -> [Sat; 4] {
    use ferrite_core::sat::{tle, Kind, Transponder as T};
    let el = |a: &[u8], b: &[u8]| tle::parse(a, b).unwrap_or_default();
    let name = |n: &[u8]| {
        let mut b = [0u8; 16];
        b[..n.len()].copy_from_slice(n);
        b
    };
    let tp = |up: Freq10, down: Freq10, tone: u16, kind: Kind| T { up, down, tone, arm: 0, kind };
    let none = T::default();
    [
        Sat {
            id: 25_544,
            name: name(b"ISS"),
            el: el(
                b"1 25544U 98067A   26304.75703384  .00006360  00000+0  12291-3 0  9994",
                b"2 25544  51.6332 344.2755 0007028 332.5119  27.5497 15.49131714592920",
            ),
            tps: [
                tp(14_599_000, 43_780_000, 670, Kind::Voice),
                tp(14_449_000, 14_580_000, 0, Kind::Voice),
                tp(14_520_000, 14_580_000, 0, Kind::Voice),
                tp(14_582_500, 14_582_500, 0, Kind::Aprs),
                // SAT-14.1: the ARISS SSTV downlink (receive only, the SSTV flag), in place of the rarely-on 70 cm
                // APRS test, as data.ferritefw.dev's file gave its place to the 437.550 MHz SSTV one (ferrite#266)
                tp(0, 14_580_000, 0, Kind::Beacon),
            ],
            ntp: 5,
            flags: Sat::SSTV0 << 4,
            ..Default::default()
        },
        Sat {
            id: 27_607,
            name: name(b"SO-50"),
            el: el(
                b"1 27607U 02058C   26304.82911449  .00000904  00000+0  12403-3 0  9995",
                b"2 27607  64.5527  66.1378 0068979 237.1936 122.2515 14.83296838284727",
            ),
            tps: [T { arm: 744, ..tp(14_585_000, 43_679_500, 670, Kind::Voice) }, none, none, none, none],
            ntp: 1,
            ..Default::default()
        },
        Sat {
            id: 40_908,
            name: name(b"LILACSAT-2"),
            el: el(
                b"1 40908U 15049K   26304.94554550  .00018681  00000+0  27069-3 0  9992",
                b"2 40908  97.4479 347.2901 0007925 107.5381 252.6740 15.55884743616983",
            ),
            tps: [tp(14_439_000, 14_439_000, 0, Kind::Aprs), none, none, none, none],
            ntp: 1,
            ..Default::default()
        },
        Sat {
            id: 63_213,
            name: name(b"TEVEL2-4"),
            el: el(
                b"1 63213U 25052D   26304.45667330  .00018502  00000+0  47709-3 0  9993",
                b"2 63213  97.3717 201.3703 0003020  36.1670 323.9779 15.39230540 91041",
            ),
            tps: [tp(14_597_000, 43_640_000, 0, Kind::Voice), none, none, none, none],
            ntp: 1,
            ..Default::default()
        },
    ]
}

/// The simulator's satellite time when its clock isn't set (headless runs): 2026-11-01 14:00 UTC, a day after
/// the sample's elements.
pub const SIM_T0: u32 = 1_793_541_600;

/// The declination at the sample's fix (Ottawa, about 13° W), 0.1° east positive (SAT-18).
pub const SIM_DECL: i16 = -130;

/// The sample in RAM, its choices with it (the App's tests; the simulator's `--sats` fixture), predicted on the
/// host as on the radio (SAT-6). The simulator itself keeps its satellites in its store, as the radio does.
pub struct SimSats(pub [Sat; 4], core::cell::Cell<[Option<Prefs>; 4]>);

impl SimSats {
    pub fn new(list: [Sat; 4]) -> SimSats {
        SimSats(list, core::cell::Cell::new([None; 4]))
    }
}

impl ferrite_core::sat::SatSource for SimSats {
    fn count(&self) -> u8 {
        4
    }
    fn get(&self, i: u8) -> Option<Sat> {
        self.0.get(i as usize).copied()
    }
    fn declination(&self) -> Option<i16> {
        Some(SIM_DECL)
    }
    fn prefs(&self, i: u8) -> Option<Prefs> {
        self.1.get().get(i as usize).copied().flatten()
    }
    fn set_prefs(&self, i: u8, p: Prefs) {
        let mut a = self.1.get();
        if let Some(x) = a.get_mut(i as usize) {
            *x = Some(p);
        }
        self.1.set(a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SAT-8: both sides corrected, or the 70 cm side only; the trim on the downlink.
    #[test]
    fn doppler_rules() {
        let so50 = Transponder { up: 14_585_000, down: 43_679_500, tone: 670, arm: 744, kind: ferrite_core::sat::Kind::Voice };
        let l = Look { rate: -6.85, ..Default::default() }; // coming closer
        let both = Prefs::default();
        assert_eq!(corrected(&so50, &l, &both), (43_680_498, 14_584_667));
        // SAT-8: the 70 cm side only leaves the 2 m uplink alone; the trim moves the downlink
        let uhf = Prefs { uhf_only: true, trim: 20, ..Default::default() };
        assert_eq!(corrected(&so50, &l, &uhf), (43_680_518, 14_585_000));
        // V/U: the 2 m downlink stays, the 70 cm uplink moves
        let ao91 = Transponder { up: 43_525_000, down: 14_596_000, ..so50 };
        let (d, u) = corrected(&ao91, &l, &uhf);
        assert_eq!(d, 14_596_020);
        assert!(u < 43_525_000);
    }
}
