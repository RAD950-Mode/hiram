//! The channels between the tasks (types in ferrite_core::msg): a command channel per owner and the snapshots the
//! UI draws from. All static. Not every send is kept when a channel is full: most senders wait or send again on
//! their next pass, but a few use `try_send` and let the message go, where a late one would be no use (keys and knob
//! steps from the input sampler, decoded pager pages, SAME alerts).

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::channel::Channel;
use embassy_sync::once_lock::OnceLock;
use embassy_sync::signal::Signal;
use embassy_sync::watch::Watch;
use crate::ring::Ring;
use core::sync::atomic::{AtomicBool, AtomicI16, AtomicU16, AtomicU32, AtomicU8};
#[cfg(feature = "bench")]
use ferrite_core::msg::{DebugAns, DebugReq};
use ferrite_core::msg::{GGA_MAX, DspCmd, GpsFix, GpsSky, LiveAll, RadioCmd, SameDecoded};

pub static RADIO: Channel<M, RadioCmd, 8> = Channel::new();
/// One producer (UI), one consumer (Radio). An outstanding start is never overwritten.
/// Stops have no payload and can be queued while a start awaits dispatch.
#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
pub static SUBHZ_START: embassy_sync::blocking_mutex::Mutex<M, core::cell::Cell<Option<ferrite_app::link::subhz::Request>>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(None));
pub static DSP: Channel<M, DspCmd, 4> = Channel::new();
/// The terminal's BK4829 and SI4732 debug requests to the Radio task, and its answers (TERM-21): one at a time.
/// A bench build's (TERM-38): every Radio task request is a bench command.
#[cfg(feature = "bench")]
pub static DEBUG_REQ: Channel<M, DebugReq, 1> = Channel::new();
#[cfg(feature = "bench")]
pub static DEBUG_ANS: Channel<M, DebugAns, 1> = Channel::new();

/// Keys and the knob, from the input sampler to the UI.
#[derive(Clone, Copy)]
pub enum Input {
    Key(keypad::Event),
    /// Detents, + clockwise.
    Knob(i8),
}
pub static INPUT: Channel<M, Input, 16> = Channel::new();

/// Alerts the decoders heard (SAME headers), to the UI task: it raises the alert screen (`App::same_alert`).
/// Two deep: a second header (SAME repeats each three times) waits while the first is shown.
pub static ALERTS: Channel<M, SameDecoded, 2> = Channel::new();
/// DEC-25.3: a slot's CW text, finished 5 s after its last character (the Radio task to the UI task, which logs a
/// callsign).
pub static CW_DONE: Channel<M, ferrite_core::msg::CwDone, 2> = Channel::new();

#[cfg(feature = "flavour-hiram")]
pub mod hiram_chan {
    use super::*;

    /// RAD950 decoded frames from the DSP task (`DspCmd::Rad950Finish`) to the UI task.
    #[cfg(feature = "hiram-exp")]
    pub static RAD950_RX: Channel<M, ferrite_core::rad950::urad950::Decoded, 8> = Channel::new();
/// Latest 24-bin packed 4-bit RAD950 waterfall slice (`200 ms` cadence) from DSP to UI.
pub static RAD950_WF: Signal<M, [u8; 12]> = Signal::new();
/// Latest WWV/CHU time-signal sync status (1 Hz + immediate `:00` minute lock) from DSP to UI.
pub static WWV_STATUS: Signal<M, ferrite_core::wwv::WwvStatus> = Signal::new();
/// Decoded CW characters from DSP (`DecoderKind::Cw`) to UI: `(bin, ch)` where `bin == 0xFF` is main centered decoder and `6..=57` is 52-channel 46.875 Hz FFT CW Skimmer.
pub static RTCW_RX_CHAR: Channel<M, (u8, u8), 24> = Channel::new();
/// Latest CW receive meter & zero-beat tuning indicator from DSP to UI.
pub static RTCW_METER: Signal<M, ferrite_core::urtcw::CwMeter> = Signal::new();
/// Live CW pitch in Hz (`400..=900`, default `700`) shared from UI to DSP (unified FFT decoder & CW APF).
pub static CW_PITCH_HZ: AtomicU16 = AtomicU16::new(700);
/// Exact sub-bin parabolic frequency offset of tuned CW signal from `CW_PITCH_HZ` (`±300 Hz`, DSP -> UI for `SPOT`).
pub static CW_TUNE_ERR_HZ: AtomicI16 = AtomicI16::new(0);
/// Requested SI4732 RF attenuation in RTCW/RTSSB (`0` = Auto Anti-Clip Hang-AGC, `1..=37` dB = manual override).
pub static SI_RF_ATTEN_REQ: AtomicU8 = AtomicU8::new(0);
/// Active live SI4732 RF attenuation (or BK4829 BFO backoff dB) applied by Radio task (`0..=37` dB, for HUD & readback).
pub static SI_RF_ATTEN_LIVE: AtomicU8 = AtomicU8::new(0);
/// Active RX audio DSP mode (`bit 0` = Adaptive Auto-Notch heterodyne killer, `bit 1` = Narrow CW APF).
pub static RX_DSP_MODE: AtomicU8 = AtomicU8::new(0);
/// Live frequency (Hz) tracked by the Adaptive Auto-Notch filter (`0` = idle/unlocked).
pub static RX_NOTCH_HZ: AtomicU16 = AtomicU16::new(0);
/// Lock-free RF CW key-down gate driven by the real-time 1 ms CW keyer in `input::task()` (`true` = ramp PA up).
pub static RTCW_KEY_DOWN: AtomicBool = AtomicBool::new(false);
/// True while CW Operate screen is open (`input::task()` runs the real-time 1 ms CW keyer + DAC1 sidetone).
pub static RTCW_KEYER_ACTIVE: AtomicBool = AtomicBool::new(false);
/// True while CW `Pogo Port` (`PaddleSource::AccPort`) is active without USB CAT: keeps internal speaker enabled
/// (`ACC_ROUTE` / `PE1` low even when a K1 pogo adapter pulls `PC15` low) and holds `PC10` solidly high as mic bias
/// so the K1 3.5 mm Ring (Dah) cleanly toggles `PC15` (`ACC_DET` high) while `PE6` (`KEY_SIDE2`) senses Dit.
#[cfg(feature = "flavour-hiram")]
pub static RTCW_POGO_PADDLE: AtomicBool = AtomicBool::new(false);
/// Packed real-time CW keyer configuration from UI -> `input::task()`:
/// - bits 0..8: `wpm` (`5..=45`)
/// - bits 8..12: `mode` (`0=Straight, 1=IambicA, 2=IambicB, 3=Ultimatic, 4=Bug`)
/// - bit 12: `practice`, bit 13: `reverse_paddles`
/// - bits 14..16: `paddle_src` (`0=Auto, 1=SideButtons, 2=AccPort, 3=Serial`)
/// - bit 16: `cat_usb`, bit 17: `tx_ok`
/// - bits 18..22: `sidetone_vol` (`0..=11`)
/// - bits 22..32: `pitch_hz` (`400..=900`)
pub static RTCW_KEYER_CFG: AtomicU32 = AtomicU32::new(0);
/// Packed wireless/serial paddle flags from UI -> `input::task()` (bit0=bt_dit, bit1=bt_dah, bit2=ser_dit, bit3=ser_dah).
pub static RTCW_BT_PADDLES: AtomicU8 = AtomicU8::new(0);
/// Macro playback command from UI -> `input::task()` (zero-copy static slot guarded by `critical_section`).
/// `len == 0` aborts playback; `len > 0` starts playback of `&buf[..len]`.
pub static RTCW_MACRO_SEQ: AtomicU16 = AtomicU16::new(0);
pub static mut RTCW_MACRO_BUF: [u8; 48] = [0; 48];
pub static RTCW_MACRO_LEN: AtomicU8 = AtomicU8::new(0);
/// Real-time semi-break-in TX hold request from `input::task()` -> UI (`RadioCmd::RtcwTx`) & DSP (bypass Skimmer FFT during TX).
pub static RTCW_TX_HOLD: AtomicBool = AtomicBool::new(false);
/// Set `true` by `Radio::rtcw_tx()` once TX relay, BK4829, and speaker amp are ready so the first dit is never clipped.
pub static RTCW_TX_READY: AtomicBool = AtomicBool::new(false);
/// A sequencer cut cancels playback and inhibits CW until both paddles are released.
pub static RTCW_TX_INHIBIT: AtomicBool = AtomicBool::new(false);
/// Live sidetone state from `input::task()` -> UI (for TX waterfall bar & status indicator).
pub static RTCW_SIDETONE_ON: AtomicBool = AtomicBool::new(false);
/// Live macro busy flag from `input::task()` -> UI (syncs hints & CAT `KY;` status).
pub static RTCW_MACRO_BUSY: AtomicBool = AtomicBool::new(false);
/// Single-byte lock-free echoed TX ASCII character from `input::task()` -> UI (`0` = none).
pub static RTCW_TX_ECHO: AtomicU8 = AtomicU8::new(0);
/// Latest failed-CRC 92-byte soft candidate exported at end of slot for Cooperative RX capture.
#[cfg(feature = "hiram-exp")]
pub static RAD950_SOFT: Signal<M, ferrite_core::rad950::urad950::SoftCandidate> = Signal::new();
/// Single static `CoopRxReport` slot shared between `dsp::task` (prio 6) and `ui::task` (thread mode),
/// avoiding duplicate 304 B static staging buffers.
#[cfg(feature = "hiram-exp")]
static mut RAD950_COOP_SLOT: ferrite_core::rad950::CoopRxReport = ferrite_core::rad950::CoopRxReport::EMPTY;
#[cfg(feature = "hiram-exp")]
static RAD950_COOP_READY: AtomicBool = AtomicBool::new(false);

/// Borrow the shared `CoopRxReport` buffer exclusively from `dsp::task` (cannot be preempted by `ui::task`).
///
/// # Safety
/// Must only be called from `dsp::task` (interrupt priority 6), and the returned reference must not be
/// held across any point where `dsp::task` yields to thread mode while `RAD950_COOP_READY` is true.
#[cfg(feature = "hiram-exp")]
pub unsafe fn rad950_coop_slot_dsp() -> &'static mut ferrite_core::rad950::CoopRxReport {
    RAD950_COOP_READY.store(false, core::sync::atomic::Ordering::Release);
    &mut *core::ptr::addr_of_mut!(RAD950_COOP_SLOT)
}

#[cfg(feature = "hiram-exp")]
pub fn rad950_coop_publish_dsp() {
    RAD950_COOP_READY.store(true, core::sync::atomic::Ordering::Release);
}

#[cfg(feature = "hiram-exp")]
pub fn rad950_coop_take() -> Option<ferrite_core::rad950::CoopRxReport> {
    if !RAD950_COOP_READY.load(core::sync::atomic::Ordering::Acquire) {
        return None;
    }
    critical_section::with(|_| {
        if RAD950_COOP_READY.swap(false, core::sync::atomic::Ordering::AcqRel) {
            // SAFETY: interrupts are disabled inside the critical section, so `dsp::task` cannot preempt.
            Some(unsafe { *core::ptr::addr_of!(RAD950_COOP_SLOT) })
        } else {
            None
        }
    })
}
/// RAD950 transmit completion from the Radio task to the UI task (`0` = burst sent, non-zero = error/refusal code).
#[cfg(feature = "tx")]
pub static RAD950_TX_DONE: Signal<M, u8> = Signal::new();
/// True while the DSP interrupt executor is running an end-of-slot batch decode (FT8/FT4/WSPR/RAD950/Scatter),
/// so `radio::task::lease_check()` renews the exclusive mode lease instead of falsely dropping `Held::Rad950`.
#[cfg(feature = "flavour-hiram")]
pub static DSP_BATCH_BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// FT8 decoded frames from the DSP task (`DspCmd::Ft8Finish`) to the UI task (to-me frames queued first).
pub static FT8_RX: Channel<M, ferrite_core::uft8::Decoded, 10> = Channel::new();
/// Shared staged digital-TX tone buffer (`kind`: `0`=empty, `1`=RAD950 110 syms, `2`=FT8 79 syms, `3`=WSPR 162 syms).
/// Replaces three separate `Signal<[u8; N]>` statics, saving ~190 B RAM and eliminating all stack tone copies.
#[cfg(feature = "tx")]
static DIG_TX_BUF: embassy_sync::blocking_mutex::Mutex<M, core::cell::RefCell<([u8; ferrite_core::uwspr::N_SYMBOLS], u8)>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(([0; ferrite_core::uwspr::N_SYMBOLS], 0)));

#[cfg(feature = "tx")]
pub fn dig_tx_stage(kind: u8, tones: &[u8]) {
    DIG_TX_BUF.lock(|b| {
        let mut g = b.borrow_mut();
        let n = tones.len().min(g.0.len());
        g.0[..n].copy_from_slice(&tones[..n]);
        g.1 = kind;
    });
}

#[cfg(feature = "tx")]
pub fn dig_tx_ready(kind: u8) -> bool {
    DIG_TX_BUF.lock(|b| b.borrow().1 == kind)
}

#[cfg(feature = "tx")]
pub fn dig_tx_take_into(kind: u8, dst: &mut [u8; ferrite_core::uwspr::N_SYMBOLS]) -> bool {
    DIG_TX_BUF.lock(|b| {
        let mut g = b.borrow_mut();
        if g.1 != kind {
            return false;
        }
        dst.copy_from_slice(&g.0);
        g.1 = 0;
        true
    })
}
/// WSPR-2 decoded spots from the DSP task (`DspCmd::WsprFinish`) to the UI task.
pub static WSPR_RX: Channel<M, ferrite_core::uwspr::Decoded, 8> = Channel::new();
/// Latest BK4829 -> Si4732 leakage self-calibration tone result (`DspCmd::ToneCalFinish`) from DSP to UI.
pub static TONE_CAL_DONE: Signal<M, Option<ferrite_core::uft8::CalResult>> = Signal::new();
/// Radio task signals `true`/`false` when the 900 ms low-drive `RadioCmd::HfSelfCal` leakage pulse completes.
pub static HF_CAL_DONE: Signal<M, bool> = Signal::new();
/// Radio task signals onboard 2-pass PA self-calibration result (`None` = refused / rejected).
pub static SSB_PA_CAL_DONE: Signal<M, Option<ferrite_core::uft8::polar_phys::SsbPaCalResult>> = Signal::new();
/// Radio task signals 5 s Zero-RF Personal Voice Setup result (`None` = cancelled / failed).
pub static SSB_VOICE_DONE: Signal<M, Option<ferrite_core::uft8::polar_phys::SsbVoiceResult>> = Signal::new();
/// Packed live Zero-RF Voice Setup progress: `(active << 24) | (phase << 16) | (pct << 8) | lvl`.
pub static SSB_VOICE_PROG: AtomicU32 = AtomicU32::new(0);
/// Immediate cancel flag for active Zero-RF Personal Voice Setup (UI -> Radio).
pub static SSB_VOICE_CANCEL: AtomicBool = AtomicBool::new(false);
/// Persisted per-band onboard PA MOSFET knee & linear ceiling (`DAC2` 8-bit; `0` = factory default)
/// plus packed `SsbVoiceCfg`, mirrored from `RAD950_CFG` V4 on boot and on save.
pub static SSB_CAL_KNEE: [AtomicU8; ferrite_core::uft8::polar_phys::SSB_PA_BANDS] =
    [const { AtomicU8::new(0) }; ferrite_core::uft8::polar_phys::SSB_PA_BANDS];
pub static SSB_CAL_CAP: [AtomicU8; ferrite_core::uft8::polar_phys::SSB_PA_BANDS] =
    [const { AtomicU8::new(0) }; ferrite_core::uft8::polar_phys::SSB_PA_BANDS];
pub static SSB_CAL_VOICE: AtomicU8 = AtomicU8::new(0);

/// Mirror persisted per-band SSB PA calibration and personal voice config into Radio-task atomics.
pub fn ssb_cal_publish(
    knee: &[u8; ferrite_core::uft8::polar_phys::SSB_PA_BANDS],
    cap: &[u8; ferrite_core::uft8::polar_phys::SSB_PA_BANDS],
    voice_cfg: u8,
) {
    for i in 0..ferrite_core::uft8::polar_phys::SSB_PA_BANDS {
        SSB_CAL_KNEE[i].store(knee[i], core::sync::atomic::Ordering::Relaxed);
        SSB_CAL_CAP[i].store(cap[i], core::sync::atomic::Ordering::Relaxed);
    }
    SSB_CAL_VOICE.store(voice_cfg, core::sync::atomic::Ordering::Relaxed);
}
/// Auto-calibrated BK4829 `REG_40` deviation slope in `1e-4 Hz/LSB` (`3612` = default `0.3612 Hz/LSB`).
/// Updated automatically whenever `hf_self_cal` measures `m=0` and `m=200` on this radio's silicon.
pub static REG40_SLOPE_1E4: AtomicU16 = AtomicU16::new(3612);
/// WSPR-2 PA thermal drift linear pre-compensation in millihertz per minute (signed; positive = radio drifts UP).
pub static WSPR_DRIFT_MHPM: AtomicI16 = AtomicI16::new(0);
/// Latest live `ToneCal` single-block tone frequency in tenths of Hz (powers WWV/CHU ionospheric Doppler readout).
pub static TONE_CAL_LIVE_DHZ: AtomicU16 = AtomicU16::new(0);
/// Unified staging buffer for auxiliary sub-Hz/polar digital TX (`PHASED_IQ` subcmd 9: BPSK31, FT4,
/// FM-Hell, RTTY, QRSS, Polar SSB). Holds the complete immutable transaction (RF plan + payload)
/// tagged with monotonic generation `gen` so plan, payload, and start are committed atomically.
#[cfg(feature = "tx")]
pub struct AuxDigBuf {
    pub gen: u32,
    pub freq: ferrite_core::freq::Freq10,
    pub power_flea: u8,
    pub mode: u8,
    pub m0: u8,
    pub region: u8,
    pub extend: bool,
    pub len: u16,
    pub param: u16,
    pub data: [u8; 192],
}
#[cfg(feature = "tx")]
pub static AUX_DIG_BUF: embassy_sync::blocking_mutex::Mutex<M, core::cell::RefCell<AuxDigBuf>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(AuxDigBuf {
        gen: 0,
        freq: 0,
        power_flea: 0,
        mode: 0,
        m0: 0,
        region: 0,
        extend: false,
        len: 0,
        param: 0,
        data: [0; 192],
    }));
/// Monotonic auxiliary TX start generation (`0` = none staged yet) and exclusive transaction owner of
/// `AUX_DIG_BUF` (`0` = free, `gen != 0` = reserved/active/closing). Shared with `ferrite-app::link` so
/// link starts atomically reserve ownership BEFORE replying `Status::Ok`, while local starts reserve in UI.
#[cfg(feature = "tx")]
pub use ferrite_app::link::AUX_DIG_OWNER_GEN;
/// Generation currently active in `Radio` (`0` = none; captured at `aux_dig_tx`/`key_bk_data` and
/// swapped to `0` after RX restore so automatic sequencer exits release only the generation they owned).
#[cfg(feature = "tx")]
pub static AUX_DIG_ACTIVE_GEN: AtomicU32 = AtomicU32::new(0);
/// Highest auxiliary TX generation cancelled by a durable stop request (`<= AUX_DIG_GEN` mod 2^32).
#[cfg(feature = "tx")]
pub static AUX_DIG_CANCEL_GEN: AtomicU32 = AtomicU32::new(0);
/// Durable priority stop request/ack handshake for `AuxDigTx` / USB Polar voice TX:
/// never lost even when the 8-slot `RADIO` command channel is full and never leaves stale stop
/// commands in `RADIO`. UI updates `AUX_DIG_CANCEL_GEN`, increments `AUX_DIG_STOP_REQ`, and
/// signals `afskbk::EDGE`; Radio halts/unwinds and advances `AUX_DIG_STOP_ACK` after RF release.
#[cfg(feature = "tx")]
pub static AUX_DIG_STOP_REQ: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "tx")]
pub static AUX_DIG_STOP_ACK: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "tx")]
pub static AUX_DIG_STOP_REASON: AtomicU8 = AtomicU8::new(1);

/// Whether auxiliary TX transaction `gen` has been invalidated by a stop request.
#[cfg(feature = "tx")]
#[inline(always)]
pub fn aux_dig_cancelled(gen: u32) -> bool {
    gen == 0
        || AUX_DIG_CANCEL_GEN
            .load(core::sync::atomic::Ordering::Acquire)
            .wrapping_sub(gen)
            < 0x8000_0000
}
/// Dual-BK4829 internal-BFO packed params (`off_hz: i16` in low 16 bits, `reg36: u16` in high 16 bits).
pub static BFO_PARAMS: AtomicU32 = AtomicU32::new(0);
/// Active `PHASED_IQ` DDC center frequency in Hz (used by `Radio::hf` to place the VHF/UHF BFO at `f_dial`).
pub static BFO_CENTER_HZ: AtomicU16 = AtomicU16::new(1500);
/// Dual-BK4829 internal-BFO status word 0: `active | (rx_chip << 8) | (bfo_chip << 16)`.
pub static BFO_STAT0: AtomicU32 = AtomicU32::new(0);
/// Dual-BK4829 internal-BFO status word 1: `(rssi_base as u16) | ((rssi_on as u16) << 16)`.
pub static BFO_STAT1: AtomicU32 = AtomicU32::new(0);
/// Flea-power FSK satellite companion TX packet staged by UI (`16` big-endian FIFO words) + monotonic gen.
pub static SAT_COMP_TX_PKT: embassy_sync::blocking_mutex::Mutex<M, core::cell::RefCell<[u16; ferrite_core::sat::companion::WORDS]>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new([0; ferrite_core::sat::companion::WORDS]));
pub static SAT_COMP_TX_GEN: AtomicU32 = AtomicU32::new(0);
/// Flea-power FSK satellite companion RX packet decoded by Radio (`16` words + RSSI dBm) + monotonic gen.
pub static SAT_COMP_RX_PKT: embassy_sync::blocking_mutex::Mutex<M, core::cell::RefCell<([u16; ferrite_core::sat::companion::WORDS], i16)>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(([0; ferrite_core::sat::companion::WORDS], -127)));
pub static SAT_COMP_RX_GEN: AtomicU32 = AtomicU32::new(0);
/// Centralized radio-task flight RF authorization interlock (HIRAM-SAT). Boots `false` (fail-safe RF silent!).
#[cfg(feature = "hiram-sat-flight")]
pub static FLIGHT_RF_ALLOWED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Hardware completion feedback for flight FSK bursts/beacons (`status`: bit0=ok, bit1=was_beacon).
#[cfg(feature = "hiram-sat-flight")]
pub static SAT_COMP_TX_DONE_GEN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "hiram-sat-flight")]
pub static SAT_COMP_TX_DONE_STATUS: AtomicU8 = AtomicU8::new(0);
}
#[cfg(feature = "flavour-hiram")]
pub use hiram_chan::*;

/// The Radio task's snapshot of all three slots (one copy, 308 B: the UI keeps its own).
pub static LIVE: Watch<M, LiveAll, 2> = Watch::new();

/// The `tx` build: the factory calibration's transmit side, read once at boot by the UI task (which mounts the
/// SPI flash) for the Radio task: the PA curves (None when blank or implausible: transmit locked, CAL-5, CAL-6)
/// and the battery gauge (PWR-20).
#[cfg(feature = "tx")]
pub static TX_CAL: Signal<M, (Option<&'static ferrite_core::txcal::TxCal>, ferrite_core::txcal::Gauge)> = Signal::new();
/// The transmit calibration itself, the one copy in RAM (`txcal::kept`): the UI task puts the first that passes every
/// check here, and nothing changes it after.
#[cfg(feature = "tx")]
pub static TX_CAL_KEPT: OnceLock<ferrite_core::txcal::TxCal> = OnceLock::new();
/// SQL-1: the calibration's squelch tables, read at boot in every build (the UI task), for the Radio task.
pub static SQ_CAL: Signal<M, &'static ferrite_core::sqcal::SqCal> = Signal::new();
/// The squelch tables themselves, the one copy in RAM: the first read's, for good (the sector is never written).
pub static SQ_CAL_KEPT: OnceLock<ferrite_core::sqcal::SqCal> = OnceLock::new();
/// GPS (manual chapter 28): the latest fix for the UI and the APRS task (and one spare reader), and the
/// satellites in view for the UI's sky plot. The GPS task sends both.
pub static POSITION: Watch<M, GpsFix, 3> = Watch::new();
pub static SKY: Watch<M, GpsSky, 1> = Watch::new();
/// What the GPS should do (0 6 1, 0 6 8), from the UI when the settings change.
pub static GPS_CFG: Signal<M, ferrite_app::gpsdata::GpsCfg> = Signal::new();
/// Who needs a position (GPS-26 to GPS-28), from the UI when it changes, for the GPS task's power manager; and
/// what the manager has the module doing ([`ferrite_core::gpspower::GpsPhase::pack`]) for the Status page.
pub static GPS_DEMAND: Signal<M, ferrite_core::gpspower::GpsDemand> = Signal::new();
pub static GPS_PHASE: AtomicU32 = AtomicU32::new(0);
/// What the radio is doing, for the GPS task (GPS-4, GPS-22): set by the Radio task with each snapshot.
pub static RF_STATE: AtomicU8 = AtomicU8::new(0);
pub const RF_BUSY_KEYED: u8 = 1;
/// Set while RAD950 is keyed on HF TX so the input task suppresses RF-induced phantom keypad/side/accessory reads.
#[cfg(feature = "flavour-hiram")]
pub static RAD950_KEYED: AtomicBool = AtomicBool::new(false);
/// Dry TX (TX-48): the PA drive held at 0 on every key-up of a `tx` build. Written only by the UI task, from the
/// App's switch, before it hands the Radio task any command ([`crate::tasks::ui`]'s `to_radio`); read by
/// [`crate::hal::pa::set`] and the cable's keyed send rule. False at every power-on: never stored.
/// A dry-only radio (the RM-08, `ferrite_core::model::DRY_ONLY`) starts on and never turns it off.
pub static DRY_TX: AtomicBool = AtomicBool::new(ferrite_core::model::DRY_ONLY);
/// GPS-22 (TX audit F15): the Radio task drove PB10 low itself just before a key-up; the GPS task takes the pin
/// back from there (`GpsPower::forced_low`).
pub static PB10_FORCED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The MCU's die temperature in tenths of a degree C (chapter 8, SBAR-20), smoothed; `i16::MIN` until read. The
/// Radio task reads it with its other ADC reads (the preempted group isn't shared between tasks); the UI shows it.
pub static MCU_TEMP: AtomicI16 = AtomicI16::new(i16::MIN);
/// The last MCU temperature reading's raw ADC counts, sensor << 16 | VREFINT, for the cable log (SBAR-20).
pub static MCU_TEMP_RAW: AtomicU32 = AtomicU32::new(0);
/// SND-12: the side connector's speaker mic, debounced by the input task ([`ferrite_core::acc::AccDet::pack`]: bit 0
/// connected, bit 1 a change being debounced). The Radio task holds PB8 on while connected and keeps VOX off while
/// it changes (VOX-3); the UI shows it on the Status page.
/// PWR-26.17: the panel asleep (the screen dark), for the input task's slower turn.
pub static SCREEN_DARK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub static ACCESSORY: AtomicU8 = AtomicU8::new(ferrite_core::acc::CHANGING); // changing until the boot check
/// TERM-30: the GPS module's last GGA sentence as received (from `$` to the checksum) and when (ms since boot): the
/// GPS task writes it, the terminal's `gps` reads it. 88 B.
pub static GGA: embassy_sync::blocking_mutex::Mutex<M, core::cell::RefCell<GgaCopy>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(GgaCopy { data: [0; GGA_MAX], n: 0, at_ms: 0 }));

/// TERM-36: a CASIC sentence for the GPS task to send (`$PCAS<id>,<arg>` and the quiet flag, already passed by
/// `ferrite_core::gpspower::casic_refused`), from the UI task's terminal; and the GPS task's answer, which the UI task
/// hands to the terminal.
#[cfg(feature = "bench")]
pub static GPS_SEND: Signal<M, (u8, u16, bool)> = Signal::new();
#[cfg(feature = "bench")]
pub static GPS_ANS: Signal<M, ferrite_core::msg::DebugAns> = Signal::new();

/// [`GGA`]'s contents.
pub struct GgaCopy {
    pub data: [u8; GGA_MAX],
    pub n: u8,
    pub at_ms: u32,
}
/// PWR-20: the latest PA1 battery reading (12-bit, averaged), 0 until the first one; the Radio task reads it.
pub static BATTERY_RAW: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);
pub const RF_BUSY_RX: u8 = 2;

/// The terminal over the cable (manual chapter 37): the Link task moves the cable's bytes into `TERM_IN` and
/// signals `TERM_WAKE`; the UI task, which owns the App the terminal reads and edits, feeds them to it and puts
/// what it draws in `TERM_OUT`, which the Link task sends. 256 B in (255 usable: a max-size 246 B link frame
/// fits in one SPSC hop when empty), 1 KB out (a few rows).
static TERM_IN_BUF: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
static TERM_OUT_BUF: [AtomicU8; 1024] = [const { AtomicU8::new(0) }; 1024];
pub static TERM_IN: Ring<'static> = Ring::new(&TERM_IN_BUF);
pub static TERM_OUT: Ring<'static> = Ring::new(&TERM_OUT_BUF);
pub static TERM_WAKE: Signal<M, ()> = Signal::new();
/// Signaled by the UI task after draining `TERM_IN` when bytes remain queued in `UART_CPS` (`BUF_CPS`),
/// waking `link::task` immediately to refill `TERM_IN` without a 1 ms timer stall (strict SPSC preserved).
pub static CABLE_SPACE: Signal<M, ()> = Signal::new();
/// Decision 290: a thread-mode task is writing link frames into `TERM_OUT`; the DSP task, which preempts it, puts
/// its audio frames in only while this is clear, so a frame never lands inside another.
pub static TERM_OUT_LOCK: AtomicBool = AtomicBool::new(false);
/// LINK-13.4, decision 290: what the receive audio carries now (`ferrite_core::rxaudio::source`), set by the Radio
/// task, read by the DSP task as it frames each block.
pub static AUDIO_SRC: AtomicU16 = AtomicU16::new(0x00FF);

/// The Radio task: what is heard now, into [`AUDIO_SRC`] (`ferrite_core::rxaudio::source`).
pub fn heard_now(open: [bool; 3], bcast: Option<u8>, hf: bool) {
    AUDIO_SRC.store(ferrite_core::rxaudio::source(open, bcast, hf), core::sync::atomic::Ordering::Relaxed);
}

/// Runs `f`, which writes into `TERM_OUT`, with [`TERM_OUT_LOCK`] held (thread-mode writers only).
pub fn term_out_locked<R>(f: impl FnOnce() -> R) -> R {
    TERM_OUT_LOCK.store(true, core::sync::atomic::Ordering::SeqCst);
    let r = f();
    TERM_OUT_LOCK.store(false, core::sync::atomic::Ordering::SeqCst);
    r
}

/// The link protocol on the cable (manual chapter 29), between the UI task (which runs the session next to the
/// App, as it runs the terminal) and the Link task (which owns UART4): a rate agreed by `BAUD`, to switch to once
/// the answer has gone; the `HELLO`s seen, the proof the new rate works (LINK-11); the rate now; and whether the
/// link or KISS holds the port (no XON/XOFF in their binary frames then, KISS-6.2).
pub static LINK_BAUD: Signal<M, u32> = Signal::new();
pub static LINK_HELLOS: AtomicU16 = AtomicU16::new(0);
pub static CABLE_BAUD: AtomicU32 = AtomicU32::new(115_200);
pub static LINK_ON: AtomicBool = AtomicBool::new(false);
/// True only while USB Polar voice streaming (`AUX_POLAR_MIC` with `flags_lvl & 0x40`) is keyed.
/// Keeps `link::task` on its bounded 1 ms service cadence without affecting unrelated TX modes or idle.
pub static VOICE_TX_STREAMING: AtomicBool = AtomicBool::new(false);
/// Count of bounded backpressure waits in `ui_loop` when bytes sit in `TERM_IN` while `!ports.ready_for(Cable)`.
#[cfg(feature = "flavour-hiram")]
pub static CABLE_STALLS: AtomicU32 = AtomicU32::new(0);
/// SND-14 (decision 578): a link session on the cable (a valid frame within its time): with a speaker mic in, the
/// Link task puts PC10 on the UART only while this holds.
pub static LINK_SESSION: AtomicBool = AtomicBool::new(false);

/// Bluetooth (manual chapter 29, roadmap 3d): the Link task moves USART1's bytes into `BT_IN` and sends `BT_OUT`,
/// as it does the cable's; the UI task runs the terminal, the link or KISS on them ([`ferrite_app::ports`]).
/// 64 B in (the UART's own 256 B ring is behind it), 512 B out (a terminal page in a few turns, a link answer,
/// a KISS frame). `BT_ON` is 0 9 2 1 (the module's power, PB9), `BT_LINK_ON` the link or KISS holding Bluetooth (no
/// XON/XOFF then).
static BT_IN_BUF: [AtomicU8; 64] = [const { AtomicU8::new(0) }; 64];
const BT_OUT_LEN: usize = 512;
static BT_OUT_BUF: [AtomicU8; BT_OUT_LEN] = [const { AtomicU8::new(0) }; BT_OUT_LEN];
pub static BT_IN: Ring<'static> = Ring::new(&BT_IN_BUF);
pub static BT_OUT: Ring<'static> = Ring::new(&BT_OUT_BUF);
pub static BT_ON: AtomicBool = AtomicBool::new(false);
pub static BT_LINK_ON: AtomicBool = AtomicBool::new(false);
/// USART1's rate (LINK-25): the module's resting 9600 ([`ferrite_core::link::BT_BAUD`]), back to it whenever the
/// module is powered; 115200 once Bluetooth's `BAUD` has agreed it and a `HELLO` arrived at it (LINK-15.1: the host
/// unlocks the module, the MCU never writes to it); the other rate after a framing error (LINK-25.2). A bench
/// build's `bt baud N` sets it too. The Link task restarts USART1 when it differs from the running one.
#[allow(dead_code)] // the RM-08's module has one rate and its own pace (`board/rm08_bt.rs`)
pub static BT_RATE: AtomicU32 = AtomicU32::new(ferrite_core::link::BT_BAUD);
/// LINK-15.1: a rate agreed by Bluetooth's `BAUD`, to switch to once the answer has gone; Bluetooth's `HELLO`s.
pub static BT_LINK_BAUD: Signal<M, u32> = Signal::new();
pub static BT_HELLOS: AtomicU16 = AtomicU16::new(0);
/// LINK-36.1: the bursts and gaps at 115200 ([`ferrite_core::link::BtPace::FAST`] packed); `bt pace B G` sets
/// them while USART1 runs fast.
#[allow(dead_code)] // the RM-08's module has one rate and its own pace (`board/rm08_bt.rs`)
pub static BT_PACE_FAST: AtomicU32 = AtomicU32::new(ferrite_core::link::BtPace::FAST.pack());
/// LINK-36's Bluetooth pacing ([`ferrite_core::link::BtPace`] packed): bursts and gaps for the BT513. A bench
/// build's `bt pace B G` changes it in RAM; the Link task reads it every turn.
#[allow(dead_code)] // the RM-08's module has one rate and its own pace (`board/rm08_bt.rs`)
pub static BT_PACE: AtomicU32 = AtomicU32::new(ferrite_core::link::BtPace::DEFAULT.pack());
/// Set while Live Microphone Polar EER SSB (`AUX_POLAR_MIC`) is actively sampling `PA2` at 6 kHz on the Radio
/// task, so the higher-priority DSP task yields DMA halves immediately without preempting the real-time loop.
#[cfg(feature = "flavour-hiram")]
pub static POLAR_MIC_ACTIVE: AtomicBool = AtomicBool::new(false);
