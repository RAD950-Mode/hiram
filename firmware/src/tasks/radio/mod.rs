//! Radio: the only task that touches the BK4829s and their bus, the SI4732, the RF path pins and the PA. Runs on
//! the highest-priority interrupt executor.
//!
//! Three slots on two chips (manual chapters 6, 13, 14): the host-tested engines decide, this task carries out.
//! - [`Watch`] names the slot each chip listens to (WATCH-2), whose audio is heard (WATCH-3) and when watch is
//!   paused or cancelled (WATCH-6, WATCH-11, WATCH-16). The active slot never changes here (WATCH-5).
//! - [`Hop`] moves the one receive path select between the two chips while both have a slot, as stock's dual
//!   watch hops: a chip without its band's front end is taken as hearing nothing (to confirm on the bench).
//! - [`Scan`] walks a slot's band (a range at its step, the fast pass of SCAN-21) while the slot has a chip,
//!   or its channels: a channel scan (zone, zone set) from the set the UI sends, asking the UI for the
//!   frequencies a few stops ahead ([`scan::ChanScans`], shared with the simulators' fake radio).
//! - One BK4829 awake at a time, as stock (WATCH-2, PWR-7, decision 111): the chip the hop selects; the other
//!   sleeps until the hop comes back to it, and a key-up sleeps the chip not transmitting. APRS mode's C keeps its
//!   chip awake beside it ([`RadioCmd::Awake`]), through Battery Save's sleep too (PWR-4).
//! - Battery Save (`ferrite_core::rxsleep`) sleeps both chips together (WATCH-8, as stock's dual watch), but for
//!   a kept one.
//!
//! Every path select, the PA drive and the band relay change through the path machine (`ferrite_core::path`,
//! SAFE-11): it plans, [`Radio::run`] carries the plan out to the end. Watch, scan and the path hop ask with
//! [`Cause::Auto`], which never moves the relay (SAFE-20, WATCH-10); only the active slot and HF mode do.
//!
//! The bring-up build logs every relay move and path select on the cable (plain byte lines: this task runs from
//! the fast flash and never calls the UI's text code).
//!
//! Transmit is only in the `tx` build (milestone 4): without it the bk4829 crate's transmit methods don't exist,
//! the transmit command does nothing and no transmit path pin or PA drive is ever raised (only a key-up plans
//! one, and only the `tx` build asks for a key-up). With it, every key-up goes through the sequencer
//! (`ferrite_core::txseq`, TX-17) with its own checks (region, calibration, battery, duty, PTT seen released
//! since boot), then the path machine's TX-23 order: PA 0, paths clear, the TX path, the chip to transmit with
//! its read-back (TX-7), the PA ramp to the calibrated level (`ferrite_core::txcal`, stock's lookup).
//!
//! The crossband repeater (manual chapter 19, decision 93) is the `tx` build's too: [`Repeater`] decides, the
//! receive path hops between the two sides while ready, and a pass keys the other chip with the receiving one
//! left in receive (`Path::key_up_xb`), the receiving chip's audio routed into the transmitting chip's mic input
//! with stock's timing (decision 95: PA15 low 10-20 ms after the PA is up, high again at the receive drop while
//! still keyed; PB8 cleared at TX setup unless PC15 says an accessory; `analysis/crossband_repeat.md`, to confirm
//! on the bench).

use crate::board::{ACC_ROUTE, AMP_EN, BK_CS, BK_SCK, BK_SDA, RELAY, REPEAT_AUDIO, RF_PINS, SI4732_ADDR, SI_IN, SI_RST, SI_SCL, SI_SDA};
use crate::bus::{BusyDelay, Io, Out, SiBus};
use crate::chan::{ALERTS, LIVE, RADIO};
#[cfg(feature = "bench")]
use crate::chan::{DEBUG_ANS, DEBUG_REQ, TERM_WAKE};
use crate::hal::gpio::Mode;
use crate::hal::i2c::I2c;
use crate::tasks::{check, CHECK_BK0, CHECK_BK1};
use bk4829::wire::ThreeWire;
use bk4829::{int, AfOut, Bk4829};
use embassy_futures::select::{select4, Either4};
use embassy_time::{Instant, Timer};
use ferrite_core::freq::{self, mhz, Freq10};
#[cfg(feature = "bench")]
use ferrite_core::msg::{bk_write_refused, DebugAns, DebugReq};
use ferrite_core::msg::{BroadcastCmd, LiveAll, ModeLive, Param, RadioCmd, SameDecoded, SiOpts, SLOTS};
use ferrite_core::chipown::{Act, Owners, Use};
#[cfg(not(feature = "flavour-hiram"))]
use ferrite_core::same_rx::{Assembler, Repeats, Step};
#[cfg(feature = "bench")]
use ferrite_core::path::Blocked;
use ferrite_core::path::{Cause, Hold, Path, Rx, Sel, Steps};
use ferrite_radio::chip::{self as radio_chip, RxSetup};
use ferrite_radio::Pin;
use ferrite_core::rxsleep::{Action, Level, RxSleep};
use ferrite_core::scan::{self, Check, Range, Scan};
use ferrite_core::settle::Settle;
use ferrite_core::sweephold::{self, SweepHold};
use ferrite_core::tonegen;
use ferrite_core::tonehint::{Act as HintAct, Hint};
use ferrite_core::wakehush::Hush;
use ferrite_core::watch::{self, Hop, Watch};
use si4732::{Mode as SiMode, Si4732, Sideband};
#[cfg(feature = "tx")]
use ferrite_core::{
    msg::TxLive,
    txcal::{Gauge, TxCal},
    txplan::{Refusal, Region},
    txseq::{self, Kind as TxKind, Req, TxSeq},
};
#[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
use ferrite_core::xb::{self, Cmd as XbCmd, Repeater};

mod cmd;
#[cfg(feature = "bench")]
mod debug;
#[cfg(feature = "bench-extra")]
mod fskbench;
#[cfg(feature = "bench")]
mod rxbench;
#[cfg(all(feature = "bench-extra", feature = "tx"))]
mod synthbench;
mod tune;
pub(crate) mod shadow;
mod tick;
#[cfg(not(feature = "flavour-hiram"))]
mod same;
#[cfg(not(feature = "flavour-hiram"))]
mod pager;
#[cfg(not(feature = "flavour-hiram"))]
pub use beep::DECODER_GAP_MS;
#[cfg(not(feature = "flavour-hiram"))]
mod dtmf;
mod cw;
mod bcast;
mod hf;
#[cfg(not(feature = "flavour-hiram"))]
mod acars;
#[cfg(not(feature = "flavour-hiram"))]
mod sat;
#[cfg(feature = "flavour-hiram")]
#[path = "sat_hiram.rs"]
mod sat;
#[cfg(feature = "flavour-hiram")]
mod rad950;
#[cfg(all(feature = "tx", feature = "hiram-exp"))]
mod lab_hiram;
#[cfg(all(feature = "tx", feature = "flavour-hiram", not(feature = "hiram-exp")))]
impl Radio {
    #[inline(always)]
    pub(super) fn lab_stop_sync(&mut self) {}
}
#[cfg(feature = "flavour-hiram")]
mod rtcw;
mod beep;
mod counter;
mod mate;
#[cfg(not(feature = "flavour-hiram"))]
mod scope;
mod hw;
#[cfg(feature = "tx")]
mod tx;
#[cfg(all(feature = "tx", feature = "bench", not(feature = "flavour-hiram")))]
pub mod afskbk;
#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
#[path = "afskbk_hiram.rs"]
pub mod afskbk;
#[cfg(all(feature = "tx", feature = "bench"))]
mod suite;
#[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
mod crossband;

type Wire = ThreeWire<Out, Io, BusyDelay>;

/// Start-up frequency until the UI's slots arrive: 2 m calling.
const DEFAULT: Freq10 = freq::mhz(146) + 52_000;
/// Battery Save until settings exist.
const DEFAULT_SAVE: Level = Level::L1;
/// Signal meter and squelch poll while one slot listens alone.
const POLL_MS: u64 = 50;
/// The engines' tick while watch hops or a scan runs: under the fast scan step (15 ms) and the watched dwell
/// (70 ms).
const TICK_MS: u64 = 10;
/// The fast pass (SCAN-21) counts a step as "over the floor" this far above the chip's noise floor (to confirm
/// on the bench).
const FAST_MARGIN_DB: i16 = 10;
/// The HF mode's internal slot index (the chips' `tuned` entry for it).
const HF_SLOT: u8 = 3;
/// TX-30: the Radio task's backstop runs this long after the UI's timeout.
#[cfg(feature = "tx")]
const TX_BACKSTOP_S: u16 = 5;
/// The crossband repeater's receive path turn per side while ready (XB-4: a pass needs 30 ms of open squelch; to
/// confirm on the bench with the unselected front end, which may hear enough to drop the hop).
#[cfg(feature = "tx")]
const XB_TURN_MS: u32 = 50;

/// The speaker as [`speaker`] last set it: a beep reads it to know whether audio is already playing (SND-13).
static SPEAKER_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Speaker amplifier and the shared audio stage (both roles likely, from stock).
#[inline(never)]
fn speaker(on: bool) {
    SPEAKER_ON.store(on, core::sync::atomic::Ordering::Relaxed);
    pb8(on);
    // The RM-08's PE4 is its local audio path, held high as stock holds it whenever it isn't transmitting (switching
    // it with the amp thumped, bench Dec 7, 2026); the RT-950's second amp enable follows the speaker.
    AMP_EN[1].write(on || ferrite_core::model::MODEL.id == 2);
    crate::board::speaker(on); // the RM-08's mute and audio gate (nothing on the RT-950)
}

/// SND-12.7: this key-up uses the radio's own mic with a speaker mic connected (its PTT pressed), so PB8, which
/// silences the radio's mic, isn't held on for the speaker mic. Set by `mic_route` and cleared at the unkey.
static RADIO_MIC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The shared audio stage (PB8). Held on while a speaker mic is connected (SND-12): stock's arbiter and PTT
/// handler never clear it while its PC15 flag is set. Not during a key-up on the radio's mic (SND-12.7).
#[inline(never)]
fn pb8(on: bool) {
    use core::sync::atomic::Ordering::Relaxed;
    let held = crate::chan::ACCESSORY.load(Relaxed) & ferrite_core::acc::ON != 0 && !RADIO_MIC.load(Relaxed);
    AMP_EN[0].write(on || held);
}

/// What the Radio task keeps of a slot's settings for receiving (the transmit side is the `tx` build's).
#[derive(Clone, Copy)]
struct SlotRx {
    freq: Freq10,
    narrow: bool,
    /// The receive tone word (CHAN-3): CTCSS in 0.1 Hz, bit 15 DCS, bit 14 inverted; 0 none.
    rx_tone: u16,
    /// The clarifier, Hz (VFO-22): receive only.
    clar: i16,
    /// Squelch 0-9; 0 is open (SQL: always heard, like monitor).
    sq: u8,
    /// AM (Param::Mode 2): receive only (TX-20).
    am: bool,
    /// Tail elimination on receive (TONE-6, [`Param::Tail`] bit 0): with no receive tone, the 55 Hz tail mutes.
    rx_tail: bool,
    /// Busy lockout (TX-21) and a receive-only channel (CHAN-4): the Radio task refuses key-ups too (TX audit F11).
    busy: bool,
    rx_only: bool,
}

impl SlotRx {
    const DEFAULT: SlotRx = SlotRx { freq: DEFAULT, narrow: false, rx_tone: 0, clar: 0, sq: 3, am: false, rx_tail: false, busy: false, rx_only: false };

    /// The slot's audio opens (WATCH-3): squelch `open` and its tone heard; a tone channel goes quiet when its tone
    /// stops (the tail's phase shift or turn-off code ends it, TONE-6); with no tone and receive tail on, the 55 Hz
    /// tail mutes.
    fn toned(&self, open: bool, st: &bk4829::Status) -> bool {
        open && if self.rx_tone == 0 { !(self.rx_tail && st.tail) } else { radio_chip::tone_heard(self.rx_tone, st) }
    }

    /// Where the chip tunes: the frequency moved by the clarifier (10 Hz units).
    fn rx_freq(&self) -> Freq10 {
        (self.freq as i32 + self.clar as i32 / 10).max(0) as Freq10
    }
}

/// HF mode (manual chapter 20a): the frequency, its mode (as [`Param::Mode`]) and which receiver has it.
/// HF-19: the SI4732's SSB tune (kHz, USB) as last set, so a step within it only moves the BFO; None after a
/// power-up or in AM.
type SsbAt = Option<(u16, bool)>;

#[derive(Clone, Copy, PartialEq)]
struct HfOn {
    freq: Freq10,
    mode: u8,
    /// The SI4732 (below 18 MHz, and USB, LSB and CW up to 30 MHz: HF-10, HF-10.1); otherwise chip 1 through the
    /// energised relay.
    si: bool,
}

struct Radio {
    /// The MCU temperature (SBAR-20): when it was last read, and its smoothed tenths.
    temp: (Option<u32>, Option<i16>),
    /// MODE-3: the UI's lease on the exclusive mode running here.
    lease: ferrite_core::lease::Lease,
    /// SQL-1: the calibration's squelch tables (stock's defaults until the UI task has read the sector), and what
    /// each chip was last given (REG_78, REG_4F), so a retune writes them only when they change.
    sqcal: &'static ferrite_core::sqcal::SqCal,
    sq_regs: [Option<(u16, u16)>; 2],
    /// SQL-18.10: the receive set-up each chip has now (None once it slept, transmitted or was used by anything but
    /// a receive tune), and whether this tune may be the light one: `Some(same_slot)`.
    rx_set: [Option<radio_chip::RxSetup>; 2],
    light: [Option<bool>; 2],
    /// SQL-18.10 (decision 494): each chip (bit n) was still receiving its last set-up when its tune started.
    receiving: u8,
    /// BCR-23.1: the chips the watch let go of beside a broadcast, kept receiving (muted) instead of sleeping, so
    /// the hop back is a light retune with no power step.
    rx_kept: u8,
    /// SQL-18: each chip's software squelch, and the (slot, frequency) it is for (a retune starts it closed).
    soft_sq: [ferrite_core::softsq::SoftSq; 2],
    /// SQL-19: the APRS slot's squelch over the chip's, per chip.
    aprs_sq: [ferrite_core::aprssq::AprsSq; 2],
    /// PWR-26.9: the APRS slot's squelch as the DSP task last heard it ([`DspCmd::Squelch`]).
    aprs_open_sent: bool,
    /// APRS-21.2.1: the slots that deferred to the APRS slot in the last watch turn. A scan on one steps on:
    /// it has no chip of its own there, so it would wait for an answer forever (ferrite#487).
    deferred: u8,
    ssb_at: SsbAt,
    /// TERM-29.4 (a bench test): slots received on the other band's chip (`bk swap`); 0 outside the bench builds.
    swap: u8,
    sq_key: [Option<(u8, Freq10)>; 2],
    /// SQL-18.5: when each chip's squelch was last read (ms), so a reading counts for its own time.
    sq_at: [u32; 2],
    /// SCAN-29: when each chip was last tuned, or the receive path last moved (ms).
    tuned_at: [u32; 2],
    /// SQL-18.7: stock's debounce over each chip's own squelch bit (the default, 0 9 5 Chip).
    chip_sq: [ferrite_core::softsq::ChipSq; 2],
    /// SQL-22: each chip's quick mute when a strong carrier drops, and whether it mutes now.
    tail_mute: [(ferrite_core::softsq::TailMute, bool); 2],
    /// SQL-22: the chip the last tick gave the audio path.
    tail_chip: Option<u8>,
    /// SQL-22's bench trace: when the mute began.
    #[cfg(feature = "bench")]
    tail_from: u32,
    /// Bench: when each chip was last retuned, and whether its bit has read open since (the squelch timing log).
    #[cfg(feature = "bench")]
    sq_tuned: [(u32, bool); 2],
    /// Bench: when each chip's squelch bit first read closed while receive was still open (the close timing log).
    #[cfg(feature = "bench")]
    sq_bit_shut: [Option<u32>; 2],
    /// SQL-18.8: each chip's tone match, held through a short loss.
    tone_hold: [ferrite_core::softsq::ToneHold; 2],
    /// SQL-17: each chip's squelch open delay as last written (true: 0, for a scan step or the strip's look; false:
    /// stock's 7); None after a sleep or a scope start, so the next look or tick writes it.
    open_fast: [Option<bool>; 2],
    /// APRS-55 (decision 309), SND-16: each chip's REG_28 noise gate and REG_73 AFC as last set (`radio_chip::
    /// rx_data_bits`: true off); None after a sleep, so the next tune writes them.
    data_rx: [Option<(bool, bool)>; 2],
    /// When the battery was last read (PWR-20).
    bat_at: Option<u32>,
    si: Si4732<SiBus>,
    /// The two BK4829s, each on its bus ([`Radio::chip`]).
    bk: [Bk4829<shadow::ChipBus>; 2],
    chips: u8,
    live: LiveAll,
    save: RxSleep,
    path: Path,
    /// The path machine muted the receiver (around a relay move or while keyed): the squelch doesn't open the
    /// speaker meanwhile.
    muted: bool,
    /// The SI4732 has had the antenna since boot: leaving it sets stock's radio state, PA7 = 1, PC5 = 0 (BCR-20).
    si_used: bool,
    /// FM broadcast's receiver state for the live report (BCR-2, BCR-5).
    fm: Option<FmRx>,
    /// The SI4732's receive settings from the UI (BCR-32, HF-35), applied at its power-up and on a change.
    si_opts: SiOpts,
    /// BCR-6: the SI4732 is the source being heard (broadcast on, no slot heard); its hard mute follows this.
    si_heard: bool,
    /// BCR-24: the broadcast's turn on the speaker (back 2 s after a slot heard goes quiet).
    bturn: watch::BcastTurn,
    /// BCR-23: the slot playing broadcast FM (no chip listens to it while FM plays).
    bcast_slot: Option<u8>,
    slots: [SlotRx; SLOTS],
    active: u8,
    /// The watch set from the UI, a bit per slot.
    watch_set: u8,
    watcher: Watch,
    hop: Hop,
    scans: [Scan; SLOTS],
    ranges: [Range<'static>; SLOTS],
    /// SCAN-27: a slot whose next scan is the range set in `ranges` (a bit per slot), and the one preset's skips
    /// (SCAN-10: for `preset_slot`'s range scan only).
    preset_arm: u8,
    preset_slot: u8,
    preset_n: u8,
    preset_skips: [Freq10; ferrite_core::msg::RANGE_SKIPS],
    /// Channel scans: each slot's set of channel numbers and the frequencies asked for (SCAN-3, SCAN-12,
    /// SCAN-22; decision 86).
    chans: scan::ChanScans,
    /// SCAN-28: each slot's own mode, bandwidth and receive tone (narrow, AM, tone) while a channel scan tunes its
    /// stops with theirs; put back when the scan ends, unless it ended on a hit.
    scan_own: scan::ScanOwn,
    /// SCAN-30: dual scan's other chip, and how its stop receives (narrow, AM, tone).
    mate: mate::Mate,
    mate_look: scan::Rx,
    /// What each chip is tuned to now: the slot and its receive frequency; None asleep, or to tune again.
    tuned: [Option<(u8, Freq10)>; 2],
    /// Chips that may be awake, a bit per chip: set when one is tuned or keyed, cleared when it sleeps. A reset of
    /// `tuned` (after an unkey, a mode) leaves it, so a chip no longer wanted is put to sleep, not left on.
    maybe_awake: u8,
    /// PWR-21 (decision 119): the BK4829 settle waits, from the terminal (`bk settle`, TERM-31), RAM only.
    settle: Settle,
    /// WATCH-17.1 (decision 262): the turns each chip took, timed at the retune (`tune_start`; `bk turns`).
    #[cfg(feature = "bench")]
    turns: ferrite_core::watch::TurnClock,
    /// When each chip's REG_37 supplies came on (ms), None while they are off: what is left of the wake settle
    /// counts from here, so a chip woken a tick early by the hop is tuned at once.
    woke: [Option<u32>; 2],
    /// PWR-21.6: chips asleep beside a broadcast with their REG_37 supplies left on (bit per chip).
    ldo_kept: u8,
    /// Slots whose chip stays awake (APRS mode's C: [`RadioCmd::Awake`], decision 111).
    keep: u8,
    /// The APRS slot (C while APRS mode, KISS or beacons hold it: [`RadioCmd::AprsSlot`]): its chip listens with
    /// the squelch's open delay at 0 (SQL-17, decision 181).
    aprs_slots: u8,
    /// Each chip's noise floor (dBm), a slow average of its RSSI with the squelch closed (the fast pass's
    /// reference).
    floor: [i16; 2],
    /// Monitor latched, a bit per slot (SQL-2).
    monitor: u8,
    /// SQL-13.1: each slot's carrier as the squelch last decided it (not level 0's open, not monitor).
    carrier: u8,
    /// Quick mute from the UI, a bit per slot (HOME-15): still received, never on the speaker.
    user_mute: u8,
    /// Slots turned off from the UI, a bit per slot (HOME-15.1): no chip listens to them, never on the speaker.
    user_off: u8,
    /// Each slot's tone hint (TSRCH-12 to TSRCH-15): when to measure the tone on a carrier its tone squelch keeps
    /// shut, and what was heard.
    hints: [Hint; SLOTS],
    /// DISP-15.10 (ferrite#902): each slot's wrong-tone count, whether its carrier still wakes the screen; and a bit
    /// per slot, its receive tone heard at its chip's last reading.
    hush: [Hush; SLOTS],
    toned_slots: u8,
    /// Radio-wide settings the UI sends: scan inputs (SCAN-22, for channel lists) and the subtone level (TONE-16,
    /// the `tx` build's).
    scan_tx: bool,
    tone_level: u8,
    /// SND-15 ([`RadioCmd::AudioFilters`]): the voice filters turned off, as REG_2B bits, on transmit and receive.
    #[cfg(feature = "tx")]
    tx_af_off: u16,
    rx_af_off: u16,
    /// The beep volume's tone gain (SND-3, 0 7 5 2: `tonegen::beep_gain`).
    beep_gain: u8,
    /// The DAC beep's level (1-11, `hal::tone`), from the beep volume (SND-3: Low, Mid, High -> 5, 7, 9).
    beep_level: u8,
    /// TONE-21: 0 7 5 7's talk permit sequence ([`RadioCmd::PermitStep`]); all 0 ms: none.
    permit: [ferrite_core::permit::Step; ferrite_core::permit::SLOTS],
    /// TONE-21.5: 0 7 5 8's volume, DAC levels from [`Radio::beep_level`] ([`RadioCmd::PermitVol`]).
    permit_vol: i8,
    hf: Option<HfOn>,
    /// Phased-Node speaker mute (`RadioCmd::HfSpeaker(false)`): keeps SI4732 unmuted into ADC while silencing PA.
    hf_spk_muted: bool,
    /// HF-23.1 (ferrite#130): a key-up ended while HF mode runs: its receive route, tune and speaker go back on the
    /// next tick (the unkey leaves the BK path and the speaker off, and the UI doesn't send HF mode again).
    hf_resume: bool,
    /// Satellite mode (SAT-1), while the satellite screen is open.
    sat: Option<sat::SatRun>,
    /// ACARS-11: the frequency the VHF chip listens on for the decoder while the ACARS screen is open.
    #[cfg(not(feature = "flavour-hiram"))]
    acars: Option<Freq10>,
    /// RAD950 10 m weak-signal mode, while the RAD950 screen is open.
    #[cfg(feature = "flavour-hiram")]
    rad950: Option<rad950::Rad950Run>,
    /// RTCW ("Radtel CW") mode, while the RTCW screen is open.
    #[cfg(feature = "flavour-hiram")]
    rtcw: Option<rtcw::RtcwRun>,
    /// HF-31, BCR-18: an SI4732 seek running (HF mode's or FM broadcast's), polled by the tick (MODE-7: no command
    /// waits for it).
    seek: Option<SiSeek>,
    /// The frequency counter (TSRCH-10), while on.
    #[cfg(not(feature = "flavour-hiram"))]
    counter: Option<Counter>,
    /// Tone search (TSRCH-1 to TSRCH-3), while on: the slot searched and what was found.
    tsearch: Option<(u8, ferrite_core::tonesearch::Search)>,
    /// The band scope (SCOPE-4), while it runs; its points per sweep and dwell (0.1 ms) from the last ScopeCfg.
    #[cfg(not(feature = "flavour-hiram"))]
    scope: Option<ScopeRun>,
    /// SCOPE-14: the sweep waits after a key or knob step, so the UI handles it first.
    #[cfg(not(feature = "flavour-hiram"))]
    sweep_hold: SweepHold,
    #[cfg(not(feature = "flavour-hiram"))]
    scope_cfg: (u8, u8, bool),
    /// SAME weather alerts (WX-4, DEC-19): on from the UI, and the BK4829 receiver's state.
    #[cfg(not(feature = "flavour-hiram"))]
    same_on: bool,
    /// DEC-6: the DTMF detector wanted, and each slot's digits.
    #[cfg(not(feature = "flavour-hiram"))]
    dtmf_on: bool,
    /// DEC-7.2: when the chip decoders last had their turn (ms), while SAME or the pager has a chip.
    #[cfg(not(feature = "flavour-hiram"))]
    decoders_at: Option<u32>,
    #[cfg(not(feature = "flavour-hiram"))]
    dtmf: [ferrite_core::dtmfrx::Track; SLOTS],
    /// DEC-25: CW decode wanted (0 4 6), the slot the DSP task was last told ([`ferrite_core::msg::CW_NONE`]: none)
    /// and the last slot it decoded, and each slot's text.
    cw_on: bool,
    cw_sent: u8,
    cw_last: u8,
    cw: [ferrite_core::cwrx::Track; SLOTS],
    #[cfg(not(feature = "flavour-hiram"))]
    same: SameRx,
    /// DEC-23: POCSAG on slot C's chip.
    #[cfg(not(feature = "flavour-hiram"))]
    pager: pager::PagerState,
    /// TX-49.2 (decision 492): who has each chip's tone register, modem and mode now.
    own: Owners,
    /// TERM-42 (decision 305): `bk rxaf`'s REG_2B bits 10:8, written after every FM tune; None off. RAM only.
    #[cfg(feature = "bench")]
    rxaf: Option<u16>,
    /// TERM-42.2 (decision 315): `bk rxif`'s REG_43, written after every FM tune; None off. RAM only.
    #[cfg(feature = "bench")]
    rxif: Option<u16>,
    /// TERM-42.3 (decision 316): `bk hold`'s registers, written after every FM tune; register 0 an empty slot.
    #[cfg(feature = "bench")]
    holds: [(u8, u16); ferrite_core::msg::HOLDS],
    /// TERM-43 (decision 305): the FSK modem test while it runs.
    #[cfg(feature = "bench-extra")]
    fsk: Option<fskbench::FskRun>,
    /// Dual-BK4829 internal-BFO bench/VHF-UHF RX state.
    #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
    bfo: Option<BfoRun>,
    /// Sub-Hz CDCSS+`REG_40` continuous carrier / electronic phase shifter (`PHASED_IQ` subcmd 8).
    #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
    subhz: Option<SubHzRun>,
    /// Bitmask of BK4829 chips currently held active by Hiram Lab `RfGen` (`DAC2 = 0 V`).
    #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
    lab_gen_mask: u8,
    #[cfg(feature = "tx")]
    tx: Tx,
    /// The crossband repeater while it runs (168 + 8 bytes).
    #[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
    xb: Option<XbRun>,
}

/// Exclusive owner of an active Dual-BK4829 internal-BFO receiver session.
///
/// Prevents a mode-owned BFO session (`Sat`, `Hf`, `Rad950`, `Rtcw`) from being mistaken for
/// standalone bench/link BFO (`Standalone`) and short-circuiting its owner's tick loop.
#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BfoOwner {
    Standalone,
    Hf,
    Sat(ferrite_radio::linear_sat::LinearBw),
    Rad950,
    Rtcw,
}

#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
impl BfoOwner {
    fn filter(self) -> bk4829::RfFilter {
        match self {
            Self::Sat(bw) => ferrite_radio::linear_sat::linear_filter(bw),
            Self::Standalone | Self::Hf | Self::Rad950 | Self::Rtcw => bk4829::RfFilter::STOCK_NARROW_12K5,
        }
    }
}

/// Dual-BK4829 internal-BFO state: one chip receiving AM, the other supplying internal BFO leakage.
#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct BfoRun {
    owner: BfoOwner,
    rx_chip: u8,
    bfo_chip: u8,
    freq: Freq10,
    off_hz: i16,
    reg36: u16,
    rssi_base: i16,
}

/// Active sub-Hz CDCSS+`REG_40` carrier / electronic phase shifter (`PHASED_IQ` subcmd 8).
#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
#[derive(Clone, Copy)]
struct SubHzRun {
    chip: u8,
    freq: Freq10,
    flea: bool,
    m: u8,
    gain: u8,
    pa: u8,
    last_ms: u32,
}

/// The crossband repeater running: the engine, each side's slot, and the receive path's turn while ready.
#[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
struct XbRun {
    rep: Repeater,
    sides: [u8; 2],
    /// Transmitting side's TX frequency in one-way mode (from the UI's TxPlan, honoring offset/split).
    tx_freq: Freq10,
    hop: u8,
    /// The last tick heard open squelch with the configured tone on the one-way downlink.
    downlink_tone_open: bool,
    hop_t: u32,
}

/// An SI4732 seek in progress: whose (HF mode's, else the broadcast's), when it started and when its tune status is
/// read next.
#[derive(Clone, Copy)]
struct SiSeek {
    hf: bool,
    t0: u32,
    poll_at: u32,
}

/// The seek's tune status is read this often (HF-31).
const SEEK_POLL_MS: u32 = 20;
/// A seek that has found nothing by now is cancelled where it is (HF-31, BCR-18).
const SEEK_MAX_MS: u32 = 15_000;
/// A plain SI4732 tune, its power-up's ready: given up after this long (stock's tunes complete in under 100 ms).
const SI_TUNE_MAX_MS: u64 = 500;
/// BCR-7 (decision 290): the SI4732's own volume, 56 of 63. Its audio reaches PA2, the receive audio the DSP task
/// captures, ahead of the analog knob; at stock's 63 it clipped there (bench, Oct 25, 2026: 61 still clipped, 59 at
/// the edge, 57 clean), so 56 leaves a step of margin. A deliberate deviation from stock: broadcast's loudest level
/// on the speaker is about 7 dB lower; the knob makes up for it.
const SI_VOLUME: u8 = 56;

/// Stock's squelch tables, until the UI task has read the radio's own (a named static: fast flash).
static SQ_DEFAULT: ferrite_core::sqcal::SqCal = ferrite_core::sqcal::SqCal::DEFAULT;

/// The band scope sweeping (SCOPE-4, SCOPE-5): one chip, its audio off, one point per wait. As stock (V0.27
/// 0x08023808 / 0x080235E8): the frequency (REG_38/39), REG_30 0x0200 then 0xBFF1 (the VCO recalibration), the
/// dwell, then REG_67. Stock dwells about 10 ms a point (its 10 ms tick); the dwell is 0 3 1 3's.
#[cfg(not(feature = "flavour-hiram"))]
struct ScopeRun {
    chip: u8,
    centre: Freq10,
    step: Freq10,
    n: u8,
    dwell_us: u32,
    /// The point measured at the next wait (tuned already), and the raw level of each point last sweep.
    i: u8,
    last: [u8; ferrite_core::msg::SCOPE_BARS],
    sweeps: u8,
    started: u32,
    /// Listening on a frequency (SCOPE-11) instead of sweeping; its demod (0 FM, 1 NFM, 2 AM).
    listen: Freq10,
    mode: u8,
    /// Home's strip (MODE-5, decision 115): the slot whose own frequency it looks at between points, and holds on
    /// while a carrier is there (`listen` set to it); the waits left on that frequency in a look, the points
    /// since the last look, and the closed polls in a row while held.
    home: Option<u8>,
    look: u8,
    since: u8,
    closed: u8,
}

/// MODE-5: the strip looks at its slot's own frequency every this many points (8 x 10 ms at the strip's dwell)...
const LOOK_EVERY: u8 = 8;
/// ...for seven dwells (70 ms, stock's watch dwell, `analysis/watch.md` §2), the chip's open delay at 0 (SQL-17).
/// Two (20 ms, stock's settle alone) never heard a carrier on the radio, open delay 0 or not (Oct 15, 2026):
/// the squelch needs some 40 ms after a retune (decision 166).
const LOOK_WAITS: u8 = 7;
/// The hold ends after this many closed polls in a row: stock's 100 ms receive-end debounce at the 10 ms tick.
const HOLD_CLOSED: u8 = 10;

/// The frequency counter. With both chips, both measure at once with both band receive selects on (TSRCH-10.3,
/// SAFE-24): `pair` keeps each chip's readings. Otherwise (one chip, or the selects refused) they take turns:
/// which chip measures now, when its scan started, and its last reading (stock keeps a reading only when the next
/// one agrees, `tonegen::counter_agree`).
#[cfg(not(feature = "flavour-hiram"))]
#[derive(Clone, Copy)]
struct Counter {
    /// Both chips at once (TSRCH-10.3).
    both: bool,
    chip: u8,
    since: u32,
    last: Option<Freq10>,
    pair: tonegen::CounterPair,
    /// The tone on the carrier counted (TSRCH-18).
    tone: ferrite_core::counttone::Follow,
}

/// The BK4829's SAME receiver (DEC-19): on the chip of a slot tuned to a weather channel, the burst being put
/// together, and the headers already raised. Whether the modem is set up is the owner table's (TX-49.2). 280 bytes.
#[cfg(not(feature = "flavour-hiram"))]
struct SameRx {
    chip: Option<u8>,
    /// The slot and frequency it listens on (an alert names them).
    at: Option<(u8, Freq10)>,
    asm: Assembler,
    repeats: Repeats,
}

use radio_chip::{COUNTER_TUNE, WX};

/// A chip gives up measuring after this long with no carrier, and the other chip takes a turn (stock's scan time
/// is 0.8 s per reading).
const COUNTER_TURN_MS: u32 = 2_000;

/// The `tx` build's transmit state.
#[cfg(feature = "tx")]
struct Tx {
    seq: TxSeq,
    /// From the UI task once it has read the calibration (`TX_CAL`); None until then, or when blank.
    cal: Option<&'static TxCal>,
    gauge: Gauge,
    /// Each slot's transmit tone word and power level (index 3: HF mode's).
    tone: [u16; 4],
    power: [u8; 4],
    /// The UI's [`RadioCmd::TxPlan`] for the next key-up: frequency, region, Extend TX, the emergency prompt's
    /// second PTT given.
    plan: Option<(Freq10, Region, bool, bool)>,
    /// The key-up now is a data one ([`RadioCmd::TransmitData`]: APRS) at this power level: no end tone or CW ID
    /// after it (TONE-11), the APRS power (0 5 6 3) instead of the slot's.
    data: Option<u8>,
    /// TX-42: every PTT input has read released since boot.
    ptt: ferrite_radio::ptt::PttGuard,
    /// The calibrated PA drive for the key-up being run (`Act::PaRamp`).
    pa: u8,
    /// The read-back failed during a key-up (TX-7): the plan stops and the safe state follows.
    fault: bool,
    /// Each chip's REG_3B as read after its start-up (TX-7: Ferrite never writes it, so a key-up expects it unchanged).
    reg3b: [u16; 2],
    adc: bool,
    /// Each slot's end tone (TONE-10: an index into `tonegen::END_TONES`, 0 off) and transmit tail elimination
    /// (TONE-5), the channel's over the radio's as the UI resolved them; the slot keyed now (index 3: HF mode).
    end: [u8; 4],
    /// TONE-8.1 (ferrite#296): the end tone just sent on air, to play on the radio's own speaker after the unkey.
    end_heard: tonegen::EndHeard,
    /// TONE-21.2: PTT let go during a talk permit unkeyed as a cut already; the UI's release that follows does nothing.
    permit_cut: bool,
    tail: [bool; 4],
    slot: u8,
    /// 0 8 8 3's phase (0 55 Hz, 1-3 the CTCSS phase shifts), 0 8 6 2's CW ID (0 off, 1 every 10 min, 2 on unkey)
    /// with the callsign (0 8 6 1; empty: no ID, VOX-10), 0 8 5 4's DTMF sidetone (DTMF-8).
    phase: u8,
    cw: u8,
    cw_call: [u8; 10],
    cw_len: u8,
    sidetone: bool,
    /// The chip keyed now: the tones at unkey play on it after the path machine has planned the unkey.
    chip: Option<u8>,
    /// VOX (VOX-2, VOX-5, VOX-14): level 1-9 or 0 off, tail in 100 ms, the detector, and when PA0 was last read.
    vox: (u8, u8),
    vox_det: ferrite_core::vox::Vox,
    vox_at: u32,
    /// VOX-3: the UI's screen lets VOX sample (home); false until the UI says so.
    vox_screen: bool,
    /// The region and Extend TX from the UI's last [`RadioCmd::TxPlan`]: the crossband repeater's key-ups use them.
    region: Option<(Region, bool)>,
    /// DTMF-3: each digit's on and off time (ms) and the first digit delay (10 ms); a dialled sequence, and whether
    /// this transmission is one (no end tone or CW ID after it: TONE-11).
    dtmf: (u8, u8),
    digits: [u8; 16],
    dialled: bool,
    /// DTMF-1: the sequence being dialled ([`Radio::dial_step`]).
    dial: Option<Dial>,
    /// Mic gain 1-12 (0 8 3 1, VOX-15, VOX-15.3): REG_7D, and REG_2C above 9, at each voice key-up.
    mic: u8,
    /// Speaker mic gain 1-12 (0 8 3 2, VOX-15.4): in place of `mic` for a voice key-up through the speaker mic.
    spk_mic: u8,
    /// VOX-15.3: the chip whose pre-emphasis gain this key-up raised, put back to stock's at the unkey.
    pre_raised: Option<u8>,
    /// TX-12.5: this key-up's REG_7D[5:0] and REG_2C[5:0], for the mic meter (REG_64 reads before them).
    meter_gain: (u8, u8),
    /// TX-30: 0 8 1's timeout (s); the sequencer's backstop is [`TX_BACKSTOP_S`] after it.
    timeout_s: u16,
    /// The keyed slot's bandwidth: stock keys through REG_30 0x0200 when wide (TX audit F3).
    narrow: bool,
    /// Set while `aux_dig_tx` has touched RF/audio/LDO hardware before `aux_dig_live_start` completes,
    /// so a mid-key-up cancellation unwinds through the single `aux_dig_tx_finish` release path.
    #[cfg(feature = "flavour-hiram")]
    aux_partial: bool,
    /// Modulation installed at satellite key-up, independent of the next requested mode.
    /// Tied to the active TX lifetime so mid-TX mode switches or cuts still restore `ft8_bk_end` once.
    #[cfg(feature = "flavour-hiram")]
    sat_tx: ferrite_radio::linear_sat::SatTx<ferrite_radio::chip::Ft8Saved>,
    /// TERM-33: the test signal armed for the next PTT key-up (a bench build's, TERM-38); while one plays, or an
    /// APRS burst (every build), the chip whose registers the `flat` or `data` set-up changed (and what they were),
    /// and whether the DSP task is playing a test.
    #[cfg(feature = "bench")]
    test: Option<ferrite_core::txtest::Arm>,
    test_regs: Option<(u8, radio_chip::TestRegs)>,
    /// TERM-33.15, TERM-33.16: what `bypass` and an equaliser changed on the keyed chip (and what was there).
    #[cfg(feature = "bench")]
    test_extra: Option<(u8, radio_chip::ExtraRegs)>,
    #[cfg(feature = "bench")]
    test_playing: bool,
    /// TMR5 BK4829 tone/PLL step run (`afsk-bk` in bench builds, RAD950 live TX in Hiram `tx` builds).
    #[cfg(any(feature = "bench", feature = "flavour-hiram"))]
    bk: Option<afskbk::BkRun>,
    /// Radio-owned, never copied into the per-edge run state.
    #[cfg(feature = "flavour-hiram")]
    live_tones: [u8; ferrite_core::uwspr::N_SYMBOLS],
    #[cfg(feature = "flavour-hiram")]
    polar_phys: ferrite_core::uft8::polar_phys::PolarPhysDpd,
    #[cfg(feature = "flavour-hiram")]
    voice_analyzer: &'static mut ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer,
    /// Live microphone DC-blocker + ADC gain front-end (`AUX_POLAR_MIC`, 24 B).
    #[cfg(feature = "flavour-hiram")]
    polar_mic: ferrite_core::uft8::PolarMicFrontEnd,
    /// Closed-loop wrapped `REG_40` phase-error accumulator (`1e-4 Hz`, `12 kHz exp = 8`).
    #[cfg(feature = "flavour-hiram")]
    polar_err_1e4: i32,
    /// TERM-34 `txtest suite` while it runs (`suite`).
    #[cfg(feature = "bench")]
    suite: Option<suite::SuiteRun>,
}

/// DTMF-1: the dialled digit (0-15) of `len`, whether its tone is on, and when the next step is due (ms).
#[cfg(feature = "tx")]
#[derive(Clone, Copy)]
struct Dial {
    k: u8,
    len: u8,
    on: bool,
    at: u32,
}

/// What woke the main loop for a timed BK4829 TX run (`afsk-bk`/RAD950 TMR5 edge, or bench `txtest suite`).
#[cfg_attr(not(all(feature = "tx", any(feature = "bench", feature = "flavour-hiram"))), allow(dead_code))]
enum TestEv {
    /// TMR5 made a tone/symbol step.
    Edge,
    /// The bench suite's next step is due.
    #[cfg(feature = "bench")]
    Step,
}

fn now_ms() -> u64 {
    Instant::now().as_millis()
}

/// Bring-up log: a tag and a number, as plain bytes (no formatter: this task stays in the fast flash). Only bench
/// builds have the cable log (`cable-log`); the others drop the call here, not after formatting the line.
#[inline(always)]
fn log(tag: &[u8], v: u32) {
    if cfg!(feature = "cable-log") {
        log_line(tag, v);
    }
}

#[inline(never)]
fn log_line(tag: &[u8], v: u32) {
    let mut b = [0u8; 48];
    let n = tag.len().min(36);
    b[..n].copy_from_slice(&tag[..n]);
    let mut d = [0u8; 10];
    let mut k = 0;
    let mut x = v;
    loop {
        d[k] = b'0' + (x % 10) as u8;
        k += 1;
        x /= 10;
        if x == 0 || k == 10 {
            break;
        }
    }
    let mut i = n;
    while k > 0 && i < b.len() {
        k -= 1;
        b[i] = d[k];
        i += 1;
    }
    crate::bringup::line(&b[..i]);
}

/// The scope's own index in [`Radio::tuned`] (after the counter's).
const SCOPE_SLOT: u8 = 5;

/// The counter's own index in [`Radio::tuned`] (after the three slots and HF mode's).
const COUNTER_SLOT: u8 = 4;

/// The SI4732's input path for its mode, as stock (BCR-20, `analysis/audio_path.md` §2): FM broadcast PA7 = PC5 = 0,
/// AM (and SW, SSB, CW) PA7 = PC5 = 1, the LNA path.
fn si_input(mode: SiMode) {
    let [a, b] = radio_chip::si_input(mode != SiMode::Fm);
    si_pins(a, b);
}

/// PA7 and PC5; the RM-08 has only PA7 (high but for FM broadcast, as its stock), so `b` reaches no pin there.
fn si_pins(a: bool, b: bool) {
    SI_IN[0].write(a);
    if ferrite_core::model::MODEL.id != 2 {
        SI_IN[1].write(b);
    }
}

/// The boot check of the SI4732: reset pulse, FM power-up, ready within 500 ms, its revision read, then powered
/// down and held in reset. True when it answered; its revision goes to `SI_REV` for About.
async fn si_probe(si: &mut Si4732<SiBus>) -> bool {
    let d = &mut BusyDelay;
    SI_RST.write(false);
    Timer::after_millis(10).await;
    SI_RST.write(true);
    Timer::after_millis(10).await;
    let mut ok = si.power_up_start(SiMode::Fm).is_ok();
    if ok {
        let t0 = now_ms();
        ok = loop {
            match si.ready() {
                Ok(true) => break true,
                Ok(false) if now_ms() - t0 < 500 => Timer::after_millis(5).await,
                _ => break false,
            }
        };
    }
    if ok {
        ok = match si.revision(d) {
            Ok(r) => {
                // SELF-5: About shows it
                for (a, v) in crate::tasks::SI_REV.iter().zip([r.fw[0], r.fw[1], r.cmp[0], r.cmp[1], r.chip]) {
                    a.store(v, core::sync::atomic::Ordering::Relaxed);
                }
                true
            }
            Err(_) => false,
        };
    }
    let _ = si.power_down(d); // also clears the driver's mode when the chip didn't answer
    SI_RST.write(false);
    ok
}

/// The broadcast receiver: powered up in the mode asked for (reset pulse, power-up, crystal settling), then
/// tuned by polling. FM in 10 kHz units, AM in kHz. PA7/PC5 take stock's state for the mode (BCR-20). SSB (patch from SPI flash) comes with the link's patch import.
/// FM broadcast while on: the tuned frequency (10 kHz), the RDS decoder, the next report time.
struct FmRx {
    freq: u16,
    rds: si4732::rds::Rds,
    poll_at: u32,
    /// RDS is read on every other report (5 times a second).
    rds_turn: bool,
}

impl Radio {
    /// Returns the frequency the receiver tuned to (FM 10 kHz units, AM kHz; 0 when switched off).
    async fn broadcast(&mut self, cmd: BroadcastCmd) -> Result<u16, si4732::Error> {
    let d = &mut BusyDelay;
    let (mode, freq) = match cmd {
        BroadcastCmd::Off => {
            if self.si.mode().is_some() {
                self.si.power_down(d)?;
                SI_RST.write(false); // PWR-23: held in reset while off, as after the boot probe
                // BCR-20: leaving broadcast puts stock's radio state, PA7 = 1, PC5 = 0 (it stayed 0/0 after FM)
                si_pins(true, false);
            }
            return Ok(0);
        }
        BroadcastCmd::Fm(f) => (SiMode::Fm, Some(f)),
        BroadcastCmd::Am(f) => (SiMode::Am, Some(f)),
        // MODE-7: only started here; the tick polls it (`Radio::seek_poll`).
        BroadcastCmd::Seek { up } => {
            self.si.seek_start(up, true, d)?; // BCR-18: the broadcast band wraps round
            return Ok(0);
        }
    };
    if self.si.mode() != Some(mode) {
        self.si_up_in(mode).await?;
        // DEC-7.2 (ferrite#583): the crystal's settling through the decoders' turns, as a sound's wait, so a page
        // or SAME header on slot C keeps its FIFO read while the broadcast comes on
        self.sound_wait(500_000).await;
        self.si.volume(SI_VOLUME, d)?; // BCR-7: the volume knob is analog, after the chip
        if mode == SiMode::Fm {
            let _ = self.si.rds_on(d); // BCR-2: station name and radio text
        }
        si_apply(&mut self.si, self.si_opts)?;
        // BCR-6 (ferrite#679): the chip powers up unmuted (RX_HARD_MUTE 0), so it starts hard-muted, as stock mutes
        // it whenever it isn't heard; `bcast_audio` unmutes it on its next tick if it plays. Without this a muted
        // broadcast slot left it playing, and each time another slot or the key-up's end opened the speaker the
        // broadcast came through with it.
        self.si.mute(true, d)?;
        self.si_heard = false;
        self.live.bcast_heard = false;
    }
    // HF-19: HF mode's AM starts here too (from power-up, or on a chip the broadcast already had in AM, muted or not),
    // and no tick unmutes it in HF mode, so it plays at once (it was silent in 0.9.17)
    if !radio_chip::si_starts_muted(self.hf.is_some()) {
        self.si.mute(false, d)?;
    }
    if let Some(f) = freq {
        self.si.tune_start(f, Sideband::Usb, d)?;
    }
    self.si_tuned().await
}

    /// The SI4732 powered up in `mode` from whatever it did: off, stock's input path for the mode, a reset pulse,
    /// POWER_UP, and it answers.
    async fn si_up_in(&mut self, mode: SiMode) -> Result<(), si4732::Error> {
        if self.si.mode().is_some() {
            self.si.power_down(&mut BusyDelay)?;
        }
        si_input(mode);
        SI_RST.write(false);
        Timer::after_millis(10).await;
        SI_RST.write(true);
        Timer::after_millis(10).await;
        self.si.power_up_start(mode)?;
        let t0 = now_ms();
        while !self.si.ready()? {
            if now_ms() - t0 > SI_TUNE_MAX_MS {
                return Err(si4732::Error::Timeout);
            }
            Timer::after_millis(5).await;
        }
        Ok(())
    }

    /// The tune just started, done: where the receiver is. MODE-7: a plain tune completes in tens of ms; never longer
    /// than SI_TUNE_MAX_MS here.
    async fn si_tuned(&mut self) -> Result<u16, si4732::Error> {
        let t0 = now_ms();
        loop {
            if let Some(t) = self.si.tune_poll(&mut BusyDelay)? {
                return Ok(t.freq);
            }
            if now_ms() - t0 > SI_TUNE_MAX_MS {
                return Err(si4732::Error::Timeout);
            }
            Timer::after_millis(10).await;
        }
    }
}

/// BCR-32, HF-35 (decision 292): the receive settings for the mode the SI4732 runs in. FM: de-emphasis by region
/// (50 us outside the US and Canada), the channel filter automatic (the Si4732's default forces it wide), the seek
/// band and spacing by region and step, the AGC or a fixed gain (0 2 6 2). AM: HF mode's bandwidth and AGC, and
/// stock's AVC max gain (0x7800) with soft mute off (chapter 20a).
fn si_apply(si: &mut Si4732<SiBus>, o: SiOpts) -> Result<(), si4732::Error> {
    use si4732::prop;
    let d = &mut BusyDelay;
    match si.mode() {
        Some(SiMode::Fm) => {
            si.set_property(prop::FM_DEEMPHASIS, if o.flags & SiOpts::DEEMPH_50 != 0 { 1 } else { 2 }, d)?;
            si.set_property(prop::FM_CHANNEL_FILTER, 0, d)?;
            let (lo, hi) = o.fm_band();
            si.set_property(prop::FM_SEEK_BAND_BOTTOM, lo, d)?;
            si.set_property(prop::FM_SEEK_BAND_TOP, hi, d)?;
            si.set_property(prop::FM_SEEK_FREQ_SPACING, o.fm_space(), d)?;
            si.agc(SiOpts::agc_index(o.fm_agc, 26), d)
        }
        // HF-19: SSB's bandwidth from the same filter setting; then the AM settings stock also gives SSB
        Some(SiMode::Ssb) => {
            let audio_bw = ferrite_core::ssb::audio_bw(o.am_filter);
            #[cfg(feature = "flavour-hiram")]
            let sideband_cutoff = ferrite_core::ssb::sideband_cutoff(audio_bw);
            #[cfg(not(feature = "flavour-hiram"))]
            let sideband_cutoff = 1;
            let cfg = si4732::SsbConfig { audio_bw, sideband_cutoff, avc_divider: 0, avc: true, soft_mute_snr: false, afc_off: true };
            si.set_property(prop::SSB_MODE, cfg.bits(), d)?;
            si.set_property(prop::AM_AVC_MAX_GAIN, 0x7800, d)?;
            si.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, 0, d)?;
            si.agc(SiOpts::agc_index(o.am_agc, 37), d)
        }
        Some(_) => {
            si.set_property(prop::AM_CHANNEL_FILTER, o.am_filter.min(3) as u16, d)?;
            si.set_property(prop::AM_AVC_MAX_GAIN, 0x7800, d)?;
            si.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, 0, d)?;
            si.agc(SiOpts::agc_index(o.am_agc, 37), d)
        }
        None => Ok(()),
    }
}

/// Each chip: find the read alignment from its ID, then stock's start-up. Once at power-on; not inlined, so
/// tools/slowcheck.py can tell its register tables (unnamed constants, in the slow flash) from the hot ones.
#[inline(never)]
fn start_chips(r: &mut Radio) {
    for n in 0..2u8 {
        let found = r.bk[n as usize].bus().detect();
        if found {
            r.chips |= 1 << n;
            r.chip(n).init();
            #[cfg(feature = "tx")]
            {
                r.tx.reg3b[n as usize] = r.chip(n).read(0x3B); // TX-7's reference
            }
            r.chip(n).sleep(); // until the engines give it a slot
        }
        check(if n == 0 { CHECK_BK0 } else { CHECK_BK1 }, found);
    }
    // PWR-26.12: found and set up at stock's speed; then Ferrite's, kept only if every chip reads its ID right at
    // it eight times running.
    use bk4829::wire::{HALF_US, ID, READ_NS, WRITE_NS};
    r.bus_speeds(READ_NS, WRITE_NS);
    let chips = r.chips;
    let ok = (0..2u8).filter(|n| chips & 1 << n != 0).all(|n| (0..8).all(|_| r.chip(n).read(0) == ID));
    if !ok {
        r.bus_speeds(HALF_US * 1000, HALF_US * 1000);
    }
}

impl Radio {
    /// The main loop's wait, before the lease check (ferrite#465: what never waits kept out of the task's state
    /// machine): Battery Save's next phase change, and (awake) the next tick, which it also returns.
    #[inline(never)]
    fn tick_at(&self, started: u64, ticked: u64) -> (u64, Option<u64>) {
        let bfo_or_subhz = {
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            {
                self.subhz.is_some() || self.bfo.is_some()
            }
            #[cfg(not(all(feature = "tx", feature = "flavour-hiram")))]
            {
                false
            }
        };
        #[cfg(feature = "flavour-hiram")]
        let hiram_mode = self.rad950.is_some() || self.rtcw.is_some();
        #[cfg(not(feature = "flavour-hiram"))]
        let hiram_mode = false;
        #[cfg(not(feature = "flavour-hiram"))]
        let acars_on = self.acars.is_some();
        #[cfg(feature = "flavour-hiram")]
        let acars_on = false;
        #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
        let polar_tx = self.polar_active()
            || (crate::chan::VOICE_TX_STREAMING.load(core::sync::atomic::Ordering::Relaxed)
                && self.path.keyed().is_some());
        #[cfg(not(all(feature = "tx", feature = "flavour-hiram")))]
        let polar_tx = false;
        #[cfg(feature = "flavour-hiram")]
        let rtcw_tx_fast = self.rtcw.is_some_and(|c| c.tx_active && c.pa_target > 0);
        #[cfg(not(feature = "flavour-hiram"))]
        let rtcw_tx_fast = false;
        // Broadcast FM's report (fm_poll) runs on the tick, also while Battery Save has the BK4829s asleep (BCR-19).
        // SCAN-21: a fast scan step's end ticks on time too (on the 10 ms tick alone a step waited for the next), but
        // only a due time still ahead of the last tick's start, and never within MIN_GAP_MS of its end
        // (`scan::tick_wake`, decision 165: a due time the tick didn't move woke it every 1 ms and hung the radio).
        let tick_at = (polar_tx
            || !self.save.asleep()
            || self.kept() != 0
            || self.hf.is_some()
            || self.sat.is_some()
            || acars_on
            || hiram_mode
            || self.fm.is_some()
            || self.seek.is_some()
            || bfo_or_subhz)
            .then(|| {
                let period = if rtcw_tx_fast {
                    1
                } else if self.busy() {
                    TICK_MS
                } else {
                    POLL_MS
                };
                crate::tasks::dsp::TICK_PERIOD_MS.store(period as u32, core::sync::atomic::Ordering::Relaxed); // APRS-56.4
                if rtcw_tx_fast {
                    ticked.saturating_add(1)
                } else {
                    // SCAN-29.1, WATCH-17.7: a scan's stop or a watch's slot just tuned is read the moment it has settled
                    let look = |s: u8| self.scans.get(s as usize).is_some_and(|sc| sc.listening()) || self.watch_set & !(1 << s) != 0 && self.aprs_slots & 1 << s == 0;
                    let both = self.kept_both(); // WATCH-2.2: either chip's
                    let period = (0..2u8).fold(period, |p, n| {
                        let stop = (both || self.hop.chip() == Some(n)) && self.tuned[n as usize].is_some_and(|(s, _)| (s as usize) < SLOTS && look(s));
                        p.min(scan::step_period(p, started as u32, ticked as u32, stop.then_some(self.tuned_at[n as usize])))
                    });
                    // SCAN-30: whichever of a dual scan's chips settles first
                    let period = self.mate_settles().map_or(period, |t| period.min(scan::step_period(period, started as u32, ticked as u32, Some(t))));
                    ferrite_core::scan::tick_wake(started, ticked, period, self.scan_due(now_ms()))
                }
            });
        // A deadline the last tick reached and left where it was (HF mode, keyed, the counter, the strip held on a
        // call) isn't waited on (`rxsleep::wake`, decision 163: it fired every 1 ms).
        let save_due = self.save.deadline().filter(|_| !polar_tx && !hiram_mode && !bfo_or_subhz);
        (ferrite_core::rxsleep::wake(started, save_due, tick_at), tick_at)
    }

    /// When the main loop wakes (after the lease check): `at`, or sooner for the lease's end, the dial's next step
    /// or the band scope's next point.
    #[inline(never)]
    fn wake_at(&self, mut at: u64) -> Instant {
        if let Some(d) = self.lease.deadline() {
            at = at.min(d as u64 + 1);
        }
        #[cfg(feature = "tx")]
        if let Some(d) = self.dial_due() {
            let left = d.wrapping_sub(now_ms() as u32);
            at = at.min(now_ms() + if left > u32::MAX / 2 { 0 } else { left as u64 });
        }
        at = at.max(now_ms() + 1);
        #[cfg(not(feature = "flavour-hiram"))]
        {
            match &self.scope {
                Some(sc) if sc.listen == 0 => match self.sweep_hold.deadline() {
                    Some(d) => {
                        let left = d.wrapping_sub(now_ms() as u32);
                        Instant::now() + embassy_time::Duration::from_millis(if left <= sweephold::HOLD_MS { left as u64 } else { 0 })
                    }
                    None => Instant::now() + embassy_time::Duration::from_micros(sc.dwell_us.max(2_000) as u64),
                },
                _ => Instant::from_millis(at),
            }
        }
        #[cfg(feature = "flavour-hiram")]
        Instant::from_millis(at)
    }

    /// The snapshot out after a command or a tick, and what other tasks read from it.
    #[inline(never)]
    fn publish(&self) {
        let snap = &self.live;
        let rx = snap.slots.iter().any(|s| s.squelch_open);
        let rf = if snap.tx.keyed { crate::chan::RF_BUSY_KEYED } else { 0 } | if rx { crate::chan::RF_BUSY_RX } else { 0 };
        crate::chan::RF_STATE.store(rf, core::sync::atomic::Ordering::Relaxed);
        let dry = crate::chan::DRY_TX.load(core::sync::atomic::Ordering::Relaxed);
        crate::hal::uart::tx_hold(crate::report::UART_CPS, crate::hal::uart::HOLD_KEYED, snap.tx.keyed && !dry);
        // LINK-13.4, decision 290: what the receive audio carries, for the DSP task: the first slot heard, else the
        // broadcast while it plays (its audio reaches PA2 too), else HF mode's.
        // (WATCH-2.2: with both chips heard, not the slot on the chip that isn't playing)
        let quiet = self.hop.chip().filter(|_| self.kept_both()).and_then(|n| self.tuned[n as usize ^ 1]).map_or(SLOTS, |t| t.0 as usize);
        let open = core::array::from_fn(|i| snap.slots[i].squelch_open && i != quiet);
        #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
        let bfo_on = self.bfo.is_some();
        #[cfg(not(all(feature = "tx", feature = "flavour-hiram")))]
        let bfo_on = false;
        #[cfg(feature = "flavour-hiram")]
        let hiram_hf = self.rad950.is_some() || self.rtcw.is_some();
        #[cfg(not(feature = "flavour-hiram"))]
        let hiram_hf = false;
        crate::chan::heard_now(
            open,
            self.bcast_slot.filter(|_| self.si_heard),
            self.hf.is_some() || hiram_hf || bfo_on,
        );
        LIVE.sender().send_if_modified(|v| {
            let changed = v.as_ref() != Some(snap);
            if changed {
                *v = Some(*snap);
            }
            changed
        });
    }
}

/// SAFE-8.3: the task's state made where it lives, field by field (`init_fields!`), in a frame of its own: built by
/// value it was put together in 3 KB of stack at the Radio task's level.
#[inline(never)]
fn make(slot: &'static mut core::mem::MaybeUninit<Radio>, bus: I2c) -> &'static mut Radio {
    use ferrite_core::init_fields;
    // SAFETY: `slot` is valid, aligned and ours alone; `init_fields!` writes every field.
    unsafe {
        init_fields!(slot.as_mut_ptr(), Radio {
            si: Si4732::new(SiBus(bus), SI4732_ADDR),
            bk: shadow::ChipBus::both(ThreeWire::new(Out(BK_SCK), Io(BK_SDA), BusyDelay)),
            chips: 0,
            live: LiveAll::default(),
            save: RxSleep::new(DEFAULT_SAVE, now_ms()),
            temp: (None, None),
            lease: ferrite_core::lease::Lease::new(),
            bat_at: None,
            sqcal: &SQ_DEFAULT,
            sq_regs: [None; 2],
            rx_set: [None; 2],
            light: [None; 2],
            receiving: 0,
            rx_kept: 0,
            soft_sq: [ferrite_core::softsq::SoftSq::DEFAULT; 2],
            aprs_sq: [ferrite_core::aprssq::AprsSq::NEW; 2],
            aprs_open_sent: false,
            deferred: 0,
            ssb_at: None,
            swap: 0,
            sq_key: [None; 2],
            sq_at: [0; 2],
            tuned_at: [0; 2],
            chip_sq: [ferrite_core::softsq::ChipSq::DEFAULT; 2],
            tail_mute: [(ferrite_core::softsq::TailMute::DEFAULT, false); 2],
            tail_chip: None,
            #[cfg(feature = "bench")]
            tail_from: 0,
            #[cfg(feature = "bench")]
            sq_tuned: [(0, false); 2],
            #[cfg(feature = "bench")]
            sq_bit_shut: [None; 2],
            tone_hold: [ferrite_core::softsq::ToneHold::DEFAULT; 2],
            open_fast: [None; 2],
            data_rx: [None; 2],
            path: Path::new(),
            muted: false,
            si_used: false,
            si_heard: false,
            bturn: watch::BcastTurn::new(),
            bcast_slot: None,
            fm: None,
            si_opts: SiOpts::default(),
            slots: [SlotRx::DEFAULT; SLOTS],
            active: 0,
            watch_set: 0,
            watcher: Watch::new(),
            hop: Hop::new(),
            scans: [Scan::new(); SLOTS],
            ranges: [scan::band_range(DEFAULT); SLOTS],
            preset_arm: 0,
            preset_slot: u8::MAX,
            preset_n: 0,
            preset_skips: [0; ferrite_core::msg::RANGE_SKIPS],
            chans: scan::ChanScans::new(),
            scan_own: scan::ScanOwn::new(),
            mate: mate::Mate::new(),
            mate_look: (false, false, 0),
            tuned: [None; 2],
            maybe_awake: 0,
            settle: Settle::DEFAULT,
            #[cfg(feature = "bench")]
            turns: ferrite_core::watch::TurnClock::new(),
            woke: [None; 2],
            ldo_kept: 0,
            keep: 0,
            aprs_slots: 0,
            floor: [-125; 2],
            monitor: 0,
            carrier: 0,
            user_mute: 0,
            user_off: 0,
            hints: [Hint::new(); SLOTS],
            hush: [Hush::new(); SLOTS],
            toned_slots: 0,
            scan_tx: false,
            tone_level: 1,
            #[cfg(feature = "tx")]
            tx_af_off: 0,
            rx_af_off: 0,
            beep_gain: tonegen::beep_gain(3), // Mid
            beep_level: 7,
            permit: [(0, 0); ferrite_core::permit::SLOTS],
            permit_vol: 0,
            hf: None,
            hf_spk_muted: false,
            hf_resume: false,
            sat: None,
            #[cfg(not(feature = "flavour-hiram"))]
            acars: None,
            #[cfg(feature = "flavour-hiram")]
            rad950: None,
            #[cfg(feature = "flavour-hiram")]
            rtcw: None,
            seek: None,
            #[cfg(not(feature = "flavour-hiram"))]
            counter: None,
            tsearch: None,
            #[cfg(not(feature = "flavour-hiram"))]
            scope: None,
            #[cfg(not(feature = "flavour-hiram"))]
            sweep_hold: SweepHold::new(),
            #[cfg(not(feature = "flavour-hiram"))]
            scope_cfg: (60, 100, false),
            #[cfg(not(feature = "flavour-hiram"))]
            same_on: false,
            #[cfg(not(feature = "flavour-hiram"))]
            dtmf_on: false,
            #[cfg(not(feature = "flavour-hiram"))]
            decoders_at: None,
            #[cfg(not(feature = "flavour-hiram"))]
            dtmf: [ferrite_core::dtmfrx::Track::NEW; SLOTS],
            cw_on: false,
            cw_sent: ferrite_core::msg::CW_NONE,
            cw_last: 0,
            cw: [ferrite_core::cwrx::Track::NEW; SLOTS],
            #[cfg(not(feature = "flavour-hiram"))]
            same: SameRx { chip: None, at: None, asm: Assembler::new(), repeats: Repeats::new() },
            #[cfg(not(feature = "flavour-hiram"))]
            pager: pager::PagerState::new(),
            own: Owners::new(),
            #[cfg(feature = "bench")]
            rxaf: None,
            #[cfg(feature = "bench")]
            rxif: None,
            #[cfg(feature = "bench")]
            holds: [(0, 0); ferrite_core::msg::HOLDS],
            #[cfg(feature = "bench-extra")]
            fsk: None,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            bfo: None,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            subhz: None,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            lab_gen_mask: 0,
            #[cfg(feature = "tx")]
            tx => |q: *mut Tx| init_fields!(q, Tx {
                seq: TxSeq::new(),
                cal: None,
                gauge: Gauge::default(),
                tone: [0; 4],
                power: [0; 4],
                plan: None,
                data: None,
                ptt: ferrite_radio::ptt::PttGuard::default(),
                pa: 0,
                fault: false,
                reg3b: [0; 2],
                adc: false,
                end: [0; 4],
                end_heard: tonegen::EndHeard::new(),
                permit_cut: false,
                tail: [false; 4],
                slot: 0,
                phase: 0,
                cw: 0,
                cw_call: [0; 10],
                cw_len: 0,
                sidetone: true,
                dtmf: (100, 30),
                digits: [0; 16],
                dialled: false,
                dial: None,
                chip: None,
                vox: (0, 20),
                vox_det: ferrite_core::vox::Vox::new(),
                vox_at: 0,
                vox_screen: false,
                region: None,
                mic: 5,
                spk_mic: ferrite_core::vox::SPK_DEFAULT,
                pre_raised: None,
                meter_gain: (0x3F, ferrite_core::vox::PRE_STOCK),
                timeout_s: 120,
                narrow: false,
                #[cfg(feature = "flavour-hiram")]
                aux_partial: false,
                #[cfg(feature = "flavour-hiram")]
                sat_tx: ferrite_radio::linear_sat::SatTx::Idle,
                #[cfg(feature = "bench")]
                test: None,
                test_regs: None,
                #[cfg(feature = "bench")]
                test_extra: None,
                #[cfg(feature = "bench")]
                test_playing: false,
                #[cfg(any(feature = "bench", feature = "flavour-hiram"))]
                bk: None,
                #[cfg(feature = "flavour-hiram")]
                live_tones: [0; ferrite_core::uwspr::N_SYMBOLS],
                #[cfg(feature = "flavour-hiram")]
                polar_phys: ferrite_core::uft8::polar_phys::PolarPhysDpd::new_zeroed(),
                #[cfg(feature = "flavour-hiram")]
                voice_analyzer: cortex_m::singleton!(: ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer = ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer::new()).unwrap(),
                #[cfg(feature = "flavour-hiram")]
                polar_mic: ferrite_core::uft8::PolarMicFrontEnd::new(10, 10),
                #[cfg(feature = "flavour-hiram")]
                polar_err_1e4: 0,
                #[cfg(feature = "bench")]
                suite: None,
            }),
            #[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
            xb: None,
        });
        slot.assume_init_mut()
    }
}

#[embassy_executor::task]
pub async fn task() {
    for p in AMP_EN {
        p.output(false, Mode::OutPp);
    }
    let bus = I2c { scl: SI_SCL, sda: SI_SDA, half_us: 5 }; // about 50 kHz
    bus.init();
    // SAFE-8.3: made in a frame of its own and kept in a static, not built in this task's frame and moved into the
    // task (as the UI task's App; Hiram's finding, Dec 2026).
    let slot = cortex_m::singleton!(: core::mem::MaybeUninit<Radio> = core::mem::MaybeUninit::uninit()).unwrap();
    let r = make(slot, bus);
    // Start from the safe state: every path low, the relay released (board start-up set them low already).
    let mut s = Steps::default();
    r.path.safe(now_ms() as u32, &mut s);
    r.run(&s).await;
    start_chips(r);
    r.live.chips = r.chips;
    for (i, sl) in r.live.slots.iter_mut().enumerate() {
        (sl.freq, sl.rssi) = (r.slots[i].freq, -121);
    }
    // SELF-*: the SI4732 at boot: out of reset (PA6), FM power-up, answering within 500 ms, then powered down and
    // held in reset again until FM broadcast or HF mode needs it. Silent (no audio path changes).
    let si_ok = si_probe(&mut r.si).await;
    check(crate::tasks::CHECK_SI, si_ok);
    r.select_rx(DEFAULT, Cause::ActiveSlot).await;
    r.tick().await;
    r.send_live_copy();
    // MODE-7: when the tick last ran; its next time counts from here, not from the last command, so a stream of
    // commands never holds it off (the crossband repeater, watch and scans run on it).
    let mut ticked = now_ms();
    // When the last tick began: a scan step's due time at or before it was one that tick didn't move (decision 165).
    let mut started = ticked;

    loop {
        // Wake for the next command, the next Battery Save phase change, or (awake) the next tick.
        let (at, tick_at) = r.tick_at(started, ticked);
        // MODE-3: a held exclusive mode is checked by its lease's end at the latest.
        r.lease_check().await;
        let wake = r.wake_at(at);
        // SQL-22: a call on: the drop is looked for between ticks
        let peek = r.tail_armed().then(|| Instant::now() + embassy_time::Duration::from_millis(ferrite_core::softsq::PEEK_MS)).filter(|&p| p < wake);
        let wake = peek.unwrap_or(wake);
        // TERM-33 `afsk-bk`: TMR5's tone changes, waited on only while one plays (`afskbk`); TERM-34: the suite's
        // next step at its time (`suite`). Each handled at once, with nothing else after it (no snapshot: nothing
        // the UI sees changes).
        #[cfg(all(feature = "tx", feature = "bench", not(feature = "flavour-hiram")))]
        let (bk_on, suite_at) = (r.afsk_bk_on(), r.suite_due());
        #[cfg(all(feature = "tx", feature = "bench", not(feature = "flavour-hiram")))]
        let test = async {
            let edge = async {
                if bk_on {
                    afskbk::EDGE.wait().await
                } else {
                    core::future::pending().await
                }
            };
            match suite_at {
                Some(at) => match embassy_futures::select::select(edge, Timer::at(Instant::from_millis(at))).await {
                    embassy_futures::select::Either::First(()) => TestEv::Edge,
                    embassy_futures::select::Either::Second(()) => TestEv::Step,
                },
                None => {
                    edge.await;
                    TestEv::Edge
                }
            }
        };
        #[cfg(all(feature = "tx", feature = "bench", feature = "flavour-hiram"))]
        let suite_at = r.suite_due();
        #[cfg(all(feature = "tx", feature = "bench", feature = "flavour-hiram"))]
        let test = async {
            let edge = async {
                if crate::chan::AUX_DIG_STOP_REQ.load(core::sync::atomic::Ordering::Acquire)
                    != crate::chan::AUX_DIG_STOP_ACK.load(core::sync::atomic::Ordering::Relaxed)
                {
                    return;
                }
                afskbk::EDGE.wait().await
            };
            match suite_at {
                Some(at) => match embassy_futures::select::select(edge, Timer::at(Instant::from_millis(at))).await {
                    embassy_futures::select::Either::First(()) => TestEv::Edge,
                    embassy_futures::select::Either::Second(()) => TestEv::Step,
                },
                None => {
                    edge.await;
                    TestEv::Edge
                }
            }
        };
        #[cfg(all(feature = "tx", not(feature = "bench"), feature = "flavour-hiram"))]
        let test = async {
            if crate::chan::AUX_DIG_STOP_REQ.load(core::sync::atomic::Ordering::Acquire)
                == crate::chan::AUX_DIG_STOP_ACK.load(core::sync::atomic::Ordering::Relaxed)
            {
                afskbk::EDGE.wait().await;
            }
            TestEv::Edge
        };
        #[cfg(not(all(feature = "tx", any(feature = "bench", feature = "flavour-hiram"))))]
        let test = core::future::pending::<TestEv>();
        // The terminal's requests to this task are all bench commands (TERM-38): a user build never waits on them.
        #[cfg(feature = "bench")]
        let debug = DEBUG_REQ.receive();
        #[cfg(not(feature = "bench"))]
        let debug = core::future::pending::<core::convert::Infallible>();
        // Priority order: `test` (TMR5 edge + durable `AUX_DIG_STOP_REQ` wake) strictly preempts `RADIO.receive()`
        // so an 8/8 full `RADIO` channel can never starve an active-TX halt or pending-start cancellation!
        let mut run_tick = false;
        crate::restart::mark_radio(ferrite_core::hangmark::radio::WAIT); // SAFE-8.4
        match select4(test, RADIO.receive(), Timer::at(wake), debug).await {
            Either4::First(_ev) => {
                #[cfg(all(feature = "tx", feature = "bench", not(feature = "flavour-hiram")))]
                match _ev {
                    TestEv::Edge => {
                        r.afsk_bk_edge();
                        continue;
                    }
                    TestEv::Step => {
                        r.suite_next();
                        continue;
                    }
                }
                #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
                match _ev {
                    TestEv::Edge => {
                        let stop_pend = crate::chan::AUX_DIG_STOP_REQ.load(core::sync::atomic::Ordering::Acquire)
                            != crate::chan::AUX_DIG_STOP_ACK.load(core::sync::atomic::Ordering::Relaxed);
                        if !stop_pend && !r.afsk_bk_edge() {
                            // Bound periodic protective tick progress even when 6 kHz edges align with
                            // the 1 ms timer quantum, while still letting a newly arrived priority stop win.
                            if tick_at.is_some_and(|t| now_ms() >= t)
                                && crate::chan::AUX_DIG_STOP_REQ.load(core::sync::atomic::Ordering::Acquire)
                                    == crate::chan::AUX_DIG_STOP_ACK.load(core::sync::atomic::Ordering::Relaxed)
                            {
                                run_tick = true;
                            } else {
                                continue;
                            }
                        } else if !stop_pend && r.voice_setup_active() {
                            r.ssb_voice_setup_finish(
                                crate::chan::SSB_VOICE_CANCEL.load(core::sync::atomic::Ordering::Acquire),
                            )
                            .await;
                        } else if !stop_pend && r.sat.is_some() && r.tx.slot == sat::SAT_SLOT {
                            r.sat_unkey().await;
                        } else if stop_pend || r.aux_dig_active_flea().is_some() {
                            r.aux_dig_tx_finish(if stop_pend {
                                rad950::AUX_END_STOP
                            } else {
                                rad950::AUX_END_DONE
                            })
                            .await;
                        } else {
                            r.rad950_tx_finish(true).await;
                        }
                    }
                    #[cfg(feature = "bench")]
                    TestEv::Step => {
                        r.suite_next();
                        continue;
                    }
                }
            }
            Either4::Second(c) => {
                crate::restart::mark_radio(ferrite_core::hangmark::radio::CMD);
                r.cmd(c).await;
                // MODE-7: commands are taken first, but the tick still runs on time between them.
                if tick_at.is_some_and(|t| now_ms() >= t) {
                    run_tick = true;
                }
            }
            Either4::Third(()) if peek.is_some() => {
                r.tail_peek();
                continue;
            }
            Either4::Third(()) => {
                run_tick = true;
            }
            #[cfg(not(feature = "bench"))]
            Either4::Fourth(never) => match never {},
            #[cfg(feature = "bench")]
            Either4::Fourth(d) => {
                let a = match d {
                    DebugReq::RxBoth(on) => r.rx_both(on).await,
                    #[cfg(feature = "flavour-hiram")]
                    DebugReq::Bfo(req) => r.bfo_bench(req).await,
                    // SAFE-8.1: the bench's restart test; neither returns
                    DebugReq::Crash(true) => cortex_m::asm::udf(),
                    DebugReq::Crash(false) => loop {
                        core::hint::spin_loop();
                    },
                    // TERM-41 (the power bench): Battery Save's cycle overridden or back to the level; activity.
                    DebugReq::Save(set) => {
                        if let Some(c) = set {
                            let a = r.save.set_cycle(c, now_ms());
                            r.apply(a).await;
                        }
                        DebugAns::Save { cycle: r.save.cycle(), level: ferrite_core::rxsleep::timing(r.save.level()), asleep: r.save.asleep() }
                    }
                    d => r.debug(d),
                };
                DEBUG_ANS.send(a).await;
                TERM_WAKE.signal(()); // the UI task runs the terminal
                continue;
            }
        }
        if run_tick {
            started = now_ms();
            r.tick().await;
            ticked = now_ms();
        }
        r.publish();
        // TONE-8.1: a PTT over's end tone on the speaker once a tick has the receivers back and the UI the unkey
        #[cfg(feature = "tx")]
        if run_tick {
            r.end_tone_heard().await;
        }
    }
}

