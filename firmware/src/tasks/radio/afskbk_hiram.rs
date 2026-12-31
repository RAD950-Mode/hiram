//! TERM-33 `afsk-bk` (decision 134) and `rad950` / `rad950-cal`: BK4829 internal tone-generator transmit signals
//! timed non-blockingly by TMR5 (`crate::hal::edge`).
//!
//! Timing and the bus are split so the bus stays the Radio task's alone: TMR5's interrupt ([`on_interrupt`],
//! priority 4, above the Radio task's executor) counts the step, arms the next compare from the schedule and wakes
//! the Radio task on [`EDGE`]; the Radio task writes `REG_71` (`afsk-bk`) or `REG_70` (`rad950` when the gain step
//! changed). All modified registers are restored at unkey.
use super::*;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use critical_section::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::signal::Signal;
#[cfg(feature = "bench")]
use ferrite_core::txtest::{bk_gain, bk_tone, Arm, BkFlags, Signal as TxSig, Rad950Bk};
use ferrite_core::polar_test::PolarTest;
use ferrite_radio::chip::{Ft8Saved, Rad950Saved};

/// Latched when `AUX_POLAR_MIC` hits its `max_ms` schedule ceiling so `afsk_bk_halt_mode` records abort_reason=2.
static VOICE_TX_TIMEOUT_HIT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Radio-task-owned 12 kHz Physics-DPD Polar EER SSB state (`~640 B` `.bss`, `0 B` stack frame in `init_radio`).
static mut POLAR_PHYS: ferrite_core::uft8::polar_phys::PolarPhysDpd =
    ferrite_core::uft8::polar_phys::PolarPhysDpd::new_zeroed();
/// Radio-task-owned 6 kHz Zero-RF Personal Voice Setup analyzer (`~340 B` `.bss`, `0 B` stack frame).
static mut VOICE_ANALYZER: ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer =
    ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer::new();
/// Active digital-TX tone buffer (RAD950 110 / FT8 79 / WSPR 162 symbols), accessed exclusively from the Radio task.
/// Kept out of `RunMode` so `BkRun` stays ~44 B instead of ~208 B (saves ~164 B stack & 400 B/tick copies in `afsk_bk_edge`).
static mut LIVE_TONES: [u8; ferrite_core::uwspr::N_SYMBOLS] = [0; ferrite_core::uwspr::N_SYMBOLS];

/// TMR5's priority: the time driver's (4), above every executor.
const PRIO: u8 = 4;
/// RAD950 substep rate: 64 substeps per 80 ms symbol = 800 Hz (1,500 TMR5 ticks at 1.2 MHz).
const RAD950_STEP_HZ: u32 = 800;
/// FT8 GFSK update rate: 80 updates per 160 ms symbol = 500 Hz (2,400 TMR5 ticks at 1.2 MHz = exact 2.000 ms).
const FT8_STEP_HZ: u32 = 500;
const FT8_TOTAL_STEPS: u32 = ferrite_core::uft8::N_SYMBOLS as u32 * 80; // 6,320 steps = 12.640 s
/// Auto-calibrated `REG_40` mantissa step per `6.25 Hz` FT8 tone (`62_500 * 256 / slope_1e4`; default `4430`).
#[inline]
pub(super) fn ft8_step_q8() -> u64 {
    let slope = crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000) as u64;
    (62_500u64 * 256 + slope / 2) / slope
}
/// WSPR-2 timing: exact `8192/12000 s` per symbol = `819,200` TMR5 ticks (`32` steps × `25,600` ticks = `110.592000 s`).
const WSPR_SUBSTEPS: u32 = 32;
const WSPR_STEP_TICKS: u32 = 25_600;
const WSPR_TOTAL_STEPS: u32 = ferrite_core::uwspr::N_SYMBOLS as u32 * WSPR_SUBSTEPS;
/// Auto-calibrated `REG_40` mantissa step per `1.46484375 Hz` WSPR tone (`14_648 * 256 / slope_1e4`; default `1038`).
#[inline]
pub(super) fn wspr_step_q8() -> u32 {
    let slope = crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000) as u64;
    ((14_648u64 * 256 + slope / 2) / slope) as u32
}
/// Auto-calibrated `REG_40` mantissa step per `20.8333 Hz` FT4 tone (`208_333 * 256 / slope_1e4`; default `14_766`).
#[inline]
pub(super) fn ft4_step_q8() -> u32 {
    let slope = crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000) as u64;
    ((208_333u64 * 256 + slope / 2) / slope) as u32
}
/// Auxiliary digital TX mode IDs (`RadioCmd::AuxDigTx` / `PHASED_IQ` subcmd 9).
pub(super) const AUX_BPSK31: u8 = 0;
pub(super) const AUX_FT4: u8 = 1;
pub(super) const AUX_FMHELL: u8 = 2;
pub(super) const AUX_RTTY: u8 = 3;
pub(super) const AUX_QRSS: u8 = 4;
pub(super) const AUX_POLAR_SSB: u8 = 5;
pub(super) const AUX_POLAR_MIC: u8 = 6;
pub(super) const AUX_MSK144: u8 = 7;
pub(super) const AUX_ISCAT: u8 = 8;
pub(super) const AUX_JT4: u8 = 9;
pub(super) const AUX_HSCW: u8 = 10;
/// Short 5 ms lead (4 * 1.25 ms) after PA ramp before symbol 0 of a live RAD950 burst.
const RAD950_LIVE_LEAD_STEPS: u32 = 4;

enum SchedKind {
    #[cfg(feature = "bench")]
    Afsk(BkFlags),
    Rad950 { step: u32, per_step: u32 },
}

impl SchedKind {
    fn next_ticks(&mut self) -> u32 {
        match self {
            #[cfg(feature = "bench")]
            SchedKind::Afsk(f) => f.next_change(),
            SchedKind::Rad950 { step, per_step } => {
                *step = step.wrapping_add(1);
                step.wrapping_mul(*per_step)
            }
        }
    }
}

/// The schedule and the count at the start (TMR5's 16 bits), while playing.
static SCHED: Mutex<RefCell<Option<(SchedKind, u16)>>> = Mutex::new(RefCell::new(None));
/// Tone/gain steps made by the timer so far.
static CHANGES: AtomicU32 = AtomicU32::new(0);
/// A step was made: the Radio task's wake.
pub(crate) static EDGE: Signal<M, ()> = Signal::new();
/// Active High/Mid DX Voice `REG_30[3]` null-blanking state (`0` = live, `1` = bit-3 blanked).
static POLAR_BLANK_STATE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Single fast-flash finalizer for USB Polar voice TX: captures live UART/stall hardware counters
/// right after TMR5 stops, then freezes & clears the diagnostic record in one shared call site.
#[inline(never)]
pub(super) fn finalize_voice_tx(missed_ticks: u32, abort_reason: u8) {
    let (fe, ov) = crate::hal::uart::errors(crate::report::UART_CPS);
    let ust = crate::hal::uart::stats(crate::report::UART_CPS);
    ferrite_app::link::voice_tx_update_hw_diag(
        fe,
        ov,
        ust.line_errors,
        ust.dropped,
        crate::hal::uart::lost_marks(crate::report::UART_CPS),
        crate::chan::CABLE_STALLS.load(Relaxed),
    );
    ferrite_app::link::voice_tx_finish_and_clear(missed_ticks, abort_reason);
}

/// TMR5's interrupt: the step counted, the next one armed, the Radio task woken.
pub fn on_interrupt() {
    crate::hal::edge::ack();
    let next = critical_section::with(|cs| {
        SCHED
            .borrow_ref_mut(cs)
            .as_mut()
            .map(|(s, t0)| t0.wrapping_add(s.next_ticks() as u16))
    });
    if let Some(at) = next {
        crate::hal::edge::arm(at);
        CHANGES.fetch_add(1, Relaxed);
        EDGE.signal(());
    }
}

#[derive(Clone, Copy)]
enum PolarInput {
    Mic,
    Usb,
    Test(PolarTest),
}

enum RunMode {
    #[cfg(feature = "bench")]
    Afsk,
    #[cfg(feature = "bench")]
    Rad950 {
        cal: bool,
        last_step: u32,
        saved: Rad950Saved,
    },
    Rad950Live {
        last_step: u32,
        saved: Rad950Saved,
    },
    Ft8Live {
        m0: u8,
        last_m: u8,
        saved: Ft8Saved,
    },
    WsprLive {
        m0: u8,
        last_m: u8,
        saved: Ft8Saved,
    },
    AuxDigLive {
        mode: u8,
        m0: u8,
        exp: u8,
        last_m: u8,
        base_pa: u8,
        last_pa: u8,
        flea: bool,
        reg30: u16,
        reg36: u16,
        pause_ticks: u8,
        /// BK4829 internal TX driver mute state for Polar EER SSB: 0=live, 1=REG_36 muted, 2=REG_30 pre-REG_40, 3=both muted.
        drv_state: u8,
        input: PolarInput,
        len: u16,
        param: u16,
        saved: Ft8Saved,
    },
    VoiceSetup {
        peak: u16,
    },
}

/// `afsk-bk` or `rad950*` playing: the keyed chip, the steps processed, and steps coalesced.
pub(super) struct BkRun {
    chip: u8,
    sent: u32,
    missed: u32,
    writes: u32,
    mode: RunMode,
}

impl Radio {
    #[inline(never)]
    fn bk_sched_start(&mut self, chip: u8, per_step: u32, mode: RunMode) {
        CHANGES.store(0, Relaxed);
        EDGE.reset();
        let t0 = crate::hal::edge::start(PRIO);
        let mut sk = SchedKind::Rad950 { step: 0, per_step };
        let first = t0.wrapping_add(sk.next_ticks() as u16);
        critical_section::with(|cs| *SCHED.borrow_ref_mut(cs) = Some((sk, t0)));
        crate::hal::edge::arm(first);
        self.tx.bk = Some(BkRun { chip, sent: 0, missed: 0, writes: 1, mode });
    }

    /// Copy staged digital-TX tones (`kind`: 1=RAD950, 2=FT8, 3=WSPR) directly into `LIVE_TONES` (zero stack copy).
    #[inline(never)]
    pub(super) fn dig_live_take_from_chan(&mut self, kind: u8) -> Option<u8> {
        // SAFETY: `LIVE_TONES` is accessed exclusively from the Radio task.
        let buf = unsafe { &mut *core::ptr::addr_of_mut!(LIVE_TONES) };
        if crate::chan::dig_tx_take_into(kind, buf) {
            Some(buf[0])
        } else {
            None
        }
    }

    /// Start a live 110-symbol RAD950 burst on chip `n` using tones already loaded into `LIVE_TONES`.
    #[inline(never)]
    pub(super) fn rad950_live_start_loaded(&mut self, n: u8) {
        let narrow = self.tx.narrow;
        let saved = radio_chip::rad950_bk_prime(&mut self.chip(n), 0, 0, narrow);
        self.bk_sched_start(n, crate::hal::edge::TICK_HZ / RAD950_STEP_HZ, RunMode::Rad950Live { last_step: 0, saved });
        log(b"rad950 tx start", 0);
    }

    /// Start a live 79-symbol FT8 8-GFSK burst on chip `n` using tones already loaded into `LIVE_TONES`.
    #[inline(never)]
    pub(super) fn ft8_live_start_loaded(&mut self, n: u8, m0: u8, saved: Ft8Saved) {
        self.bk_sched_start(n, crate::hal::edge::TICK_HZ / FT8_STEP_HZ, RunMode::Ft8Live { m0, last_m: m0, saved });
        log(b"ft8 tx start", 0);
    }

    /// Start live WSPR-2 4-FSK transmit on chip `n` using tones already loaded into `LIVE_TONES`.
    #[inline(never)]
    pub(super) fn wspr_live_start_loaded(&mut self, n: u8, m0: u8, saved: Ft8Saved) {
        self.bk_sched_start(n, WSPR_STEP_TICKS, RunMode::WsprLive { m0, last_m: m0, saved });
        log(b"wspr tx start", 0);
    }

    /// Start Zero-RF (`0 mW`) 6 kHz Personal Voice Setup capture on `mic_chip` using `TMR5`.
    #[inline(never)]
    pub(super) fn voice_setup_start(&mut self, mic_chip: u8) {
        // SAFETY: `VOICE_ANALYZER` is accessed exclusively from the Radio task.
        unsafe {
            (*core::ptr::addr_of_mut!(VOICE_ANALYZER)).reset();
        }
        self.tx.polar_mic = ferrite_core::uft8::PolarMicFrontEnd::new(10, 0);
        crate::chan::SSB_VOICE_PROG.store(1 << 24, Relaxed);
        // Exact 6,000 Hz (`1,200,000 / 200 = 6,000.000 Hz`, 166.67 us/tick).
        self.bk_sched_start(mic_chip, 200, RunMode::VoiceSetup { peak: 0 });
    }

    #[inline(never)]
    pub(super) fn voice_setup_stop(&mut self) {
        let _ = self.afsk_bk_halt_mode(1);
    }

    #[inline(never)]
    pub(super) fn voice_setup_finish_result(&self) -> ferrite_core::uft8::polar_phys::SsbVoiceResult {
        // SAFETY: `VOICE_ANALYZER` is accessed exclusively from the Radio task.
        unsafe { (*core::ptr::addr_of!(VOICE_ANALYZER)).finish() }
    }

    /// True while Zero-RF Personal Voice Setup is sampling via `TMR5`.
    pub(super) fn voice_setup_active(&self) -> bool {
        matches!(self.tx.bk, Some(BkRun { mode: RunMode::VoiceSetup { .. }, .. }))
    }

    /// Start live auxiliary sub-Hz / polar digital TX (`0=Polar BPSK31`, `1=FT4`, `2=FM-Hell 105`,
    /// `3=RTTY 45.45`, `4=QRSS/DFCW`, `5=Polar EER SSB test`); reads payload bytes directly from `chan::AUX_DIG_BUF`.
    /// Returns the snapshot without arming `TMR5` if `gen` was cancelled or a USB voice run is already closing.
    pub(super) fn aux_dig_live_start(
        &mut self,
        gen: u32,
        n: u8,
        mode: u8,
        m0: u8,
        base_pa: u8,
        high_pa: u8,
        flea: bool,
        len: u16,
        param: u16,
        polar_config: [u8; 10],
        saved: Ft8Saved,
    ) -> Result<(), Ft8Saved> {
        if gen != 0 && crate::chan::aux_dig_cancelled(gen) {
            return Err(saved);
        }
        let (per_step, exp): (u32, u8) = match mode {
            AUX_BPSK31 => (2_400, 3),      // 500 Hz (2.000 ms/substep, ±62.5 Hz x 8 ms = 180° on exp=3)
            AUX_FT4 => (14_400, 2),        // 12.000 ms/substep (4 substeps/sym = 48.000 ms/sym)
            AUX_FMHELL => (9_796, 3),      // 8.163 ms/px (122.5 px/s, 105 Hz shift on exp=3)
            AUX_RTTY => (13_200, 3),       // 11.000 ms/half-bit (45.45 baud 1.5-stop, 170 Hz shift on exp=3)
            AUX_QRSS => (30_000, 2),       // 25.000 ms/tick (param * 40 ticks/unit, 4 Hz shift on exp=2)
            AUX_POLAR_SSB | AUX_POLAR_MIC => (100, 8), // exact 12,000 Hz (83.33 us/tick), exp=8 (~22.57 Hz/LSB)
            AUX_MSK144 => (600, 6),        // exact 2,000.000 bps (500 us/bit, ±500 Hz = 1000 Hz shift on exp=6)
            AUX_ISCAT => (27_864, if (param & 0x8000) != 0 { 7 } else { 6 }), // 23.220 ms/tick (ISCAT-B 1x, ISCAT-A 2x)
            AUX_JT4 => (27_429, match param { 0 => 2, 1 => 5, _ => 6 }), // 22.8575 ms/tick (10x = 228.575 ms = 4.375 baud)
            AUX_HSCW => (if (param & 0x8000) != 0 { 3_600 } else { 7_200 }, 2), // 3 ms (2000 lpm) or 6 ms (1000 lpm) dits
            _ => (2_400, 2),
        };
        let polar = matches!(mode, AUX_POLAR_SSB | AUX_POLAR_MIC);
        let mut input = PolarInput::Mic;
        let mut eff_base_pa = base_pa;
        if polar {
            use ferrite_core::uft8::polar_phys::{PolarMode, PolarProfile, SsbVoiceCfg, PHYS_RUN};
            let [side, gain, gate, profile, flags, cap_sub, prof_ovr, voice_byte, pa_knee, _pa_cap] = polar_config;
            let lsb = side != 0;
            let usb_voice = mode == AUX_POLAR_MIC && flags & 0x40 != 0;
            if mode == AUX_POLAR_SSB {
                let Some(test) = PolarTest::decode(profile) else { return Err(saved) };
                input = PolarInput::Test(test);
            } else if usb_voice {
                if ferrite_app::link::voice_tx_is_closing() {
                    return Err(saved);
                }
                input = PolarInput::Usb;
            }
            // Recheck after asynchronous key-up. Never silently run 12 kHz Polar DPD below 200 MHz.
            if crate::hal::clock::mhz() < 200 {
                return Err(saved);
            }
            let p_mode = if flags & 0x80 == 0 { PolarMode::DxVoice } else { PolarMode::Linear };
            let p_prof = PolarProfile::from_override(prof_ovr);
            POLAR_BLANK_STATE.store(0, Relaxed);
            let cap_pa = if flea { 0 } else { base_pa.saturating_sub(cap_sub) };
            eff_base_pa = cap_pa;
            // Verified 128/128 PASS down to 400 ns on both W1LAB & rt950-5; always restored to WRITE_NS on halt.
            for b in &mut self.bk {
                b.bus().wire.set_fast_write_ns(600);
            }
            // SAFETY: `POLAR_PHYS` is accessed exclusively from the Radio task (`aux_dig_live_start` / `afsk_bk_edge`).
            unsafe {
                let phys = &mut *core::ptr::addr_of_mut!(POLAR_PHYS);
                phys.reset(p_mode, p_prof, !lsb, gate, cap_pa, high_pa);
                phys.set_cal(pa_knee, SsbVoiceCfg::unpack(voice_byte));
            }
            PHYS_RUN.store(
                (p_mode as u32)
                    | ((p_prof as u32) << 4)
                    | (u32::from(cap_pa) << 8)
                    | (u32::from(high_pa) << 16)
                    | (u32::from(pa_knee) << 24),
                Relaxed,
            );
            self.tx.polar_mic = ferrite_core::uft8::PolarMicFrontEnd::new(gain, gate);
            self.tx.polar_err_1e4 = 0;
            if mode == AUX_POLAR_SSB {
                ferrite_app::link::polar_test_start(profile);
            }
            VOICE_TX_TIMEOUT_HIT.store(false, Relaxed);
            crate::chan::VOICE_TX_STREAMING.store(usb_voice, Relaxed);
            if usb_voice {
                ferrite_app::link::voice_tx_consumer_start_at(Some(now_ms() as u32));
            }
        }
        let reg30 = self.chip(n).read(bk4829::reg::POWER);
        let reg36 = self.chip(n).read(bk4829::reg::PA);
        let mut drv_state = 0u8;
        if polar && !flea {
            // Keep VCO/PLL locked and preserve exact `reg30` (`Source::Tones`, mic ADC off) while clearing
            // only PA_ENABLE (bit 14) + RF_TX_BUF (bit 3) during leading silence until active speech starts.
            // `drv_state`: 0=live, 1=REG_36 muted (REG_30+REG_40 ready), 2=REG_30 just restored (pre-REG_40), 3=both muted.
            let mut bk = self.chip(n);
            bk.write(bk4829::reg::PA, 0x0000);
            bk.write(bk4829::reg::POWER, reg30 & !0x4008);
            drv_state = 3;
        }
        radio_chip::ft8_bk_set_m_exp(&mut self.chip(n), exp, m0);
        self.bk_sched_start(
            n,
            per_step,
            RunMode::AuxDigLive {
                mode,
                m0,
                exp,
                last_m: m0,
                base_pa: eff_base_pa,
                last_pa: if flea || polar { 0 } else { eff_base_pa },
                flea,
                reg30,
                reg36,
                pause_ticks: 0,
                drv_state,
                input,
                len,
                param,
                saved,
            },
        );
        log(b"aux dig tx mode ", mode as u32);
        log(b"aux dig m0 ", m0 as u32);
        log(b"aux dig slope ", crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000) as u32);
        Ok(())
    }

    /// After the key-up's plan: start `afsk-bk`, `rad950`, or `rad950-cal` on chip `n`.
    #[cfg(feature = "bench")]
    pub(super) fn bk_test_start(&mut self, n: u8, arm: &Arm) {
        if arm.signal.is_rad950() {
            let cal = arm.signal == TxSig::Rad950Cal;
            let narrow = self.tx.narrow;
            let saved = radio_chip::rad950_bk_prime(&mut self.chip(n), arm.baud, 0, narrow);
            CHANGES.store(0, Relaxed);
            EDGE.reset();
            let t0 = crate::hal::edge::start(PRIO);
            let per_step = crate::hal::edge::TICK_HZ / Rad950Bk::STEP_HZ; // exact 1,500 ticks (1.25 ms)
            let mut sk = SchedKind::Rad950 { step: 0, per_step };
            let first = t0.wrapping_add(sk.next_ticks() as u16);
            critical_section::with(|cs| *SCHED.borrow_ref_mut(cs) = Some((sk, t0)));
            crate::hal::edge::arm(first);
            self.tx.bk = Some(BkRun {
                chip: n,
                sent: 0,
                missed: 0,
                writes: 1,
                mode: RunMode::Rad950 { cal, last_step: 0, saved },
            });
            log(b"txtest rad950 dev ", arm.baud as u32);
        } else {
            let narrow = self.tx.narrow;
            radio_chip::afsk_bk_begin(&mut self.chip(n), bk_tone(0), bk_gain(arm.level), narrow);
            self.afsk_bk_timer(n);
            log(b"txtest afsk-bk gain ", bk_gain(arm.level) as u32);
        }
    }

    /// The timer from now, the chip already sending the space tone (TERM-34's flag steps set it with the rest of
    /// the step): the first change 7 bits on.
    #[cfg(feature = "bench")]
    pub(super) fn afsk_bk_timer(&mut self, n: u8) {
        CHANGES.store(0, Relaxed);
        EDGE.reset();
        let t0 = crate::hal::edge::start(PRIO);
        let mut sk = SchedKind::Afsk(BkFlags::new(crate::hal::edge::TICK_HZ));
        let first = t0.wrapping_add(sk.next_ticks() as u16);
        critical_section::with(|cs| *SCHED.borrow_ref_mut(cs) = Some((sk, t0)));
        crate::hal::edge::arm(first);
        self.tx.bk = Some(BkRun { chip: n, sent: 0, missed: 0, writes: 0, mode: RunMode::Afsk });
    }

    /// The Radio task woken by [`EDGE`]: step `REG_71` (`afsk-bk`) or `REG_38/39` (`rad950*`).
    /// Returns `true` when a live RAD950 burst has completed all 110 symbols and is ready to unkey.
    #[inline(never)]
    pub(super) fn afsk_bk_edge(&mut self) -> bool {
        let Some(mut run) = self.tx.bk.take() else { return false };
        let n = CHANGES.load(Relaxed);
        if n == run.sent {
            self.tx.bk = Some(run);
            return false;
        }
        run.missed += n - run.sent - 1;
        run.sent = n;
        let chip = run.chip;
        let mut finished = false;
        if self.has(chip) {
            match &mut run.mode {
                #[cfg(feature = "bench")]
                RunMode::Afsk => {
                    radio_chip::afsk_bk_tone(&mut self.chip(chip), bk_tone(n));
                    run.writes += 1;
                }
                #[cfg(feature = "bench")]
                RunMode::Rad950 { cal, last_step, saved } => {
                    if *cal {
                        // 500 ms per step: steps 0..4 test bit-15-only VCO toggle (0x43FA->0xC3FA), 4..9 full tx_on
                        let idx = (n / Rad950Bk::CAL_HOLD_STEPS).min(8);
                        if idx != *last_step {
                            *last_step = idx;
                            let (off_hz, bit15_only) = if idx < 4 { (idx * 500, true) } else { ((idx - 4) * 500, false) };
                            let hz = saved.base_hz.saturating_add(off_hz);
                            let narrow = saved.narrow;
                            radio_chip::rad950_bk_freq(&mut self.chip(chip), hz, bit15_only, narrow);
                            run.writes += 1;
                        }
                    } else if n >= Rad950Bk::LEAD_STEPS {
                        // 80 ms per symbol (64 * 1.25 ms), 10 Hz resolution (50 Hz/tone -> 0, 50, 100, 150 Hz)
                        let sym = ((n - Rad950Bk::LEAD_STEPS) / 64) as usize;
                        if sym < ferrite_core::txtest::RAD950_REF_TONES.len() {
                            let tone = ferrite_core::txtest::RAD950_REF_TONES[sym] as u32;
                            let idx = tone + 1;
                            if idx != *last_step {
                                *last_step = idx;
                                let hz = saved.base_hz.saturating_add(tone * 50);
                                let narrow = saved.narrow;
                                radio_chip::rad950_bk_freq(&mut self.chip(chip), hz, false, narrow);
                                run.writes += 1;
                            }
                        }
                    }
                }
                RunMode::Rad950Live { last_step, saved } => {
                    if n >= RAD950_LIVE_LEAD_STEPS {
                        let sym = ((n - RAD950_LIVE_LEAD_STEPS) / 64) as usize;
                        if sym < 110 {
                            // SAFETY: `LIVE_TONES` is written only by `*_live_start` and read only here on the Radio task.
                            let tone = unsafe { (*core::ptr::addr_of!(LIVE_TONES))[sym] } as u32;
                            let idx = tone + 1;
                            if idx != *last_step {
                                *last_step = idx;
                                let hz = saved.base_hz.saturating_add(tone * 50);
                                let narrow = saved.narrow;
                                radio_chip::rad950_bk_freq(&mut self.chip(chip), hz, false, narrow);
                                run.writes += 1;
                            }
                        } else {
                            finished = true;
                        }
                    }
                }
                RunMode::Ft8Live { m0, last_m, .. } => {
                    let step = n.saturating_sub(1);
                    if step < FT8_TOTAL_STEPS {
                        // SAFETY: `LIVE_TONES[..N_SYMBOLS]` is initialized by `ft8_live_start` on the Radio task.
                        let tones: &[u8; ferrite_core::uft8::N_SYMBOLS] = unsafe {
                            &*((*core::ptr::addr_of!(LIVE_TONES)).as_ptr() as *const [u8; ferrite_core::uft8::N_SYMBOLS])
                        };
                        let tone_q16 = ferrite_core::uft8::gfsk_tone_q16(tones, step as usize) as u64;
                        let dm = ((tone_q16 * ft8_step_q8() + (1 << 23)) >> 24) as u32;
                        let m = (*m0 as u32 + dm).min(255) as u8;
                        if m != *last_m {
                            *last_m = m;
                            radio_chip::ft8_bk_set_m(&mut self.chip(chip), m);
                            run.writes += 1;
                        }
                    } else {
                        finished = true;
                    }
                }
                RunMode::WsprLive { m0, last_m, .. } => {
                    let step = n.saturating_sub(1);
                    if step < WSPR_TOTAL_STEPS {
                        let sym = (step / WSPR_SUBSTEPS) as usize;
                        // SAFETY: `LIVE_TONES` is initialized by `wspr_live_start` on the Radio task.
                        let sym_tone = unsafe { (*core::ptr::addr_of!(LIVE_TONES))[sym] } as u32;
                        let dm = (sym_tone * wspr_step_q8() + 128) >> 8;
                        // Linear PA crystal thermal drift pre-compensation over the 110.592 s (1.8432 min) burst.
                        let drift_mhpm = crate::chan::WSPR_DRIFT_MHPM.load(Relaxed) as i64;
                        let drift_m = if drift_mhpm != 0 {
                            let slope = crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000) as i64;
                            let drift_1e4 = (drift_mhpm * 10 * step as i64 * 18_432) / (WSPR_TOTAL_STEPS as i64 * 10_000);
                            ((drift_1e4 + if drift_1e4 >= 0 { slope / 2 } else { -slope / 2 }) / slope) as i32
                        } else {
                            0
                        };
                        let m = ((*m0 as i32) + (dm as i32) - drift_m).clamp(0, 255) as u8;
                        if m != *last_m {
                            *last_m = m;
                            radio_chip::ft8_bk_set_m(&mut self.chip(chip), m);
                            run.writes += 1;
                        }
                    } else {
                        finished = true;
                    }
                }
                RunMode::AuxDigLive {
                    mode,
                    m0,
                    exp,
                    last_m,
                    base_pa,
                    last_pa,
                    flea,
                    reg30,
                    reg36,
                    pause_ticks,
                    drv_state,
                    input,
                    len,
                    param,
                    ..
                } => {
                    let step = n.saturating_sub(1);
                    let slope = crate::chan::REG40_SLOPE_1E4.load(Relaxed).clamp(2_500, 5_000);
                    let read_byte = |i: usize| -> u8 {
                        crate::chan::AUX_DIG_BUF.lock(|b| b.borrow().data.get(i).copied().unwrap_or(0))
                    };
                    match *mode {
                        AUX_BPSK31 => {
                            let total = (*len as u32) * 16;
                            if step < total {
                                let bidx = (step / 16) as usize;
                                let bit = ((read_byte(bidx >> 3) >> (bidx & 7)) & 1) != 0;
                                let (env, dm) = ferrite_core::uft8::bpsk31_polar_step(bit, (step & 15) as u8, slope);
                                // Alternate +180° / -180° flips around centered mantissa (128 ± 58 = 70..186) for linear exp=3 & zero DC shift!
                                let base_m = (*m0).max(128) as i16;
                                let m = if (bidx & 1) == 0 {
                                    (base_m + dm as i16).clamp(0, 255) as u8
                                } else {
                                    (base_m - dm as i16).clamp(0, 255) as u8
                                };
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                                if !*flea {
                                    let pa = if env <= 8 || *base_pa == 0 {
                                        0
                                    } else {
                                        let floor = ((*base_pa as u16) * 35 / 100) as u8;
                                        let span = (*base_pa).saturating_sub(floor) as u16;
                                        (floor as u16 + (span * env as u16 + 127) / 255).min(*base_pa as u16) as u8
                                    };
                                    if pa != *last_pa {
                                        *last_pa = pa;
                                        if pa == 0 {
                                            crate::hal::pa::zero();
                                        } else {
                                            crate::hal::pa::set(pa);
                                        }
                                    }
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_FT4 => {
                            let sym = (step / 4) as usize;
                            if sym < (*len as usize).min(192) {
                                let dm = ((read_byte(sym) as u32) * ft4_step_q8() + 128) >> 8;
                                let m = (*m0 as u32 + dm).min(255) as u8;
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_FMHELL | AUX_RTTY => {
                            if step < *len as u32 {
                                let bit = ((read_byte((step >> 3) as usize) >> (step & 7)) & 1) != 0;
                                // exp=3 silicon-measured gain is 1.88x exp=2 (~0.679 Hz/LSB): 105 Hz = ~155 LSB, 170 Hz = ~250 LSB
                                let shift_1e4: u32 = if *mode == AUX_FMHELL { 1_050_000 } else { 1_700_000 };
                                let step_1e4 = ((slope as u32) * 188 + 50) / 100;
                                let shift_m = ((shift_1e4 + step_1e4 / 2) / step_1e4).min(245) as u8;
                                let m = if bit { (*m0 as u16 + shift_m as u16).min(255) as u8 } else { *m0 };
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_QRSS => {
                            let sub = ((*param).max(1) as u32) * 40; // param seconds per unit (40 * 25 ms)
                            let sym = (step / sub) as usize;
                            if sym < (*len as usize).min(192) {
                                let tone = read_byte(sym) as u32; // 0=base, 1=dit(+4Hz), 2=dah(+8Hz)
                                let shift_m = (40_000u32 + slope as u32 / 2) / (slope as u32);
                                let m = (*m0 as u32 + tone * shift_m).min(255) as u8;
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_POLAR_SSB | AUX_POLAR_MIC => {
                            // Test duration uses half-ms units (6 kHz steps * 2 = 12 kHz steps).
                            // Live voice uses ms with a 60 s backstop (`12` ticks/ms @ 12 kHz).
                            let max_steps = match *input {
                                PolarInput::Test(_) => PolarTest::steps(*param) * 2,
                                _ if *param == 0 => 720_000,
                                _ => u32::from(*param) * 12,
                            };
                            if step < max_steps {
                                let odd_tick = (step & 1) != 0;
                                let pcm = if odd_tick {
                                    0
                                } else {
                                    match *input {
                                        PolarInput::Test(test) => test.pcm(step >> 1),
                                        PolarInput::Usb => ferrite_app::link::voice_tx_pop()
                                            .map(ferrite_core::rxaudio::ulaw_decode)
                                            .unwrap_or(0),
                                        PolarInput::Mic => {
                                            let raw = crate::hal::adc::read(crate::hal::adc::CH_PA2);
                                            self.tx.polar_mic.sample_pcm(raw)
                                        }
                                    }
                                };
                                // SAFETY: single-threaded Radio task access only.
                                let (pa12, df_comp, muted) =
                                    unsafe { (*core::ptr::addr_of_mut!(POLAR_PHYS)).step_pcm(pcm, odd_tick) };
                                // Guarantee AT MOST ONE BK4829 SPI write per 83.3 us 12 kHz edge (0 missed ticks):
                                //   Mute:   tick 48 (4.0 ms) -> REG_36=0 (state 1), tick 49 -> REG_30 mute (state 3).
                                //   Unmute: tick 0 -> REG_30 restore (state 2), tick 1 -> REG_40 park (state 1),
                                //           tick 2 -> REG_36 restore + continuous 12-bit DAC2 (state 0, zero onset thump).
                                let mut spi_used = false;
                                let mut force_m: Option<u8> = None;
                                if !*flea {
                                    if !muted {
                                        *pause_ticks = 0;
                                        match *drv_state {
                                            3 => {
                                                *drv_state = 2;
                                                self.chip(chip).write(bk4829::reg::POWER, *reg30);
                                                spi_used = true;
                                            }
                                            2 => {
                                                *drv_state = 1;
                                            }
                                            1 => {
                                                *drv_state = 0;
                                                self.chip(chip).write(bk4829::reg::PA, *reg36);
                                                crate::hal::pa::set12(pa12, false);
                                                spi_used = true;
                                            }
                                            _ => {
                                                // Continuous 12-bit DAC2 (`EN2=1, D2OBDIS=0`; never toggles PA5 to OutPp)
                                                crate::hal::pa::set12(pa12, false);
                                                let cur_b = POLAR_BLANK_STATE.load(Relaxed) != 0;
                                                let (want_b, fm) = unsafe {
                                                    (*core::ptr::addr_of_mut!(POLAR_PHYS)).step_blank_plan(
                                                        df_comp,
                                                        cur_b,
                                                        *last_m,
                                                        *m0,
                                                        slope,
                                                        self.tx.polar_err_1e4,
                                                    )
                                                };
                                                let want = if want_b { 1u8 } else { 0u8 };
                                                if want != POLAR_BLANK_STATE.load(Relaxed) {
                                                    let w30 = if want == 1 { *reg30 & !0x0008 } else { *reg30 };
                                                    self.chip(chip).write(bk4829::reg::POWER, w30);
                                                    POLAR_BLANK_STATE.store(want, Relaxed);
                                                    spi_used = true;
                                                    run.writes += 1;
                                                } else {
                                                    force_m = fm;
                                                }
                                            }
                                        }
                                    } else {
                                        crate::hal::pa::set12(0, false);
                                        POLAR_BLANK_STATE.store(0, Relaxed);
                                        unsafe {
                                            (*core::ptr::addr_of_mut!(POLAR_PHYS)).reset_blank_plan();
                                        }
                                        if *drv_state < 3 {
                                            *pause_ticks = pause_ticks.saturating_add(1);
                                            if *drv_state == 0 && *pause_ticks >= 48 {
                                                *drv_state = 1;
                                                self.chip(chip).write(bk4829::reg::PA, 0x0000);
                                                spi_used = true;
                                            } else if (*drv_state == 1 || *drv_state == 2) && *pause_ticks >= 49 {
                                                *drv_state = 3;
                                                self.chip(chip).write(bk4829::reg::POWER, *reg30 & !0x4008);
                                                spi_used = true;
                                            }
                                        }
                                    }
                                }
                                let hold_arg = if spi_used { Some(*last_m) } else { force_m };
                                let m = ferrite_core::uft8::polar_phys::polar_reg40_step_12k_exp8(
                                    df_comp,
                                    *m0,
                                    slope,
                                    &mut self.tx.polar_err_1e4,
                                    hold_arg,
                                );
                                if !spi_used && m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                                if (step & 255) == 0 {
                                    self.live.tx.mic =
                                        unsafe { (*core::ptr::addr_of!(POLAR_PHYS)).level() } >> 1;
                                }
                                if (step & 511) == 511 {
                                    let sw = self.tx.polar_mic.take_swing();
                                    crate::chan::TONE_CAL_LIVE_DHZ.store(sw, Relaxed);
                                }
                            } else {
                                if matches!(input, PolarInput::Usb) {
                                    VOICE_TX_TIMEOUT_HIT.store(true, Relaxed);
                                }
                                finished = true;
                            }
                        }
                        AUX_MSK144 => {
                            // 2,000 bps continuous-phase MSK144 (144-bit frames repeating for `param` seconds).
                            let dur_s = (*param).clamp(1, 30) as u32;
                            let total = dur_s * 2_000;
                            if step < total {
                                let bidx = (step % 144) as usize;
                                let tone = (read_byte(bidx >> 3) >> (7 - (bidx & 7))) & 1;
                                // exp=6 silicon-measured gain is 15.61x exp=2 (~5.638 Hz/LSB): 1,000 Hz shift = ~177 LSBs!
                                let step_1e4 = ((slope as u32) * 1561 + 50) / 100;
                                let shift_m = ((10_000_000u32 + step_1e4 / 2) / step_1e4).min(220) as u8;
                                let m = if tone != 0 { (*m0 as u16 + shift_m as u16).min(255) as u8 } else { *m0 };
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_ISCAT => {
                            // 42-FSK ISCAT-A (`21.533 Hz`, 2 ticks/sym) or ISCAT-B (`43.066 Hz`, 1 tick/sym).
                            let mode_b = (*param & 0x8000) != 0;
                            let total_syms = (*param & 0x7FFF).clamp(24, 1300) as u32;
                            let sym = if mode_b { step } else { step >> 1 };
                            if sym < total_syms {
                                let mlen = (*len as usize).clamp(1, 29);
                                let mut mt = [36u8; 29];
                                crate::chan::AUX_DIG_BUF.lock(|b| {
                                    let g = b.borrow();
                                    mt[..mlen].copy_from_slice(&g.data[..mlen]);
                                });
                                let tone = ferrite_core::uft8::iscat_symbol_at(&mt, mlen, sym as usize) as u32;
                                // ISCAT-A (exp=6, 21.5332 Hz/tone) and ISCAT-B (exp=7, 43.0664 Hz/tone) both share
                                // silicon-measured `15.61x` exp=2 scaling (~5.638 Hz/LSB at exp=6 -> ~3.82 LSB/tone)!
                                let step_1e4 = ((slope as u32) * 1561 + 50) / 100;
                                let dm = (tone * 215_332 + step_1e4 / 2) / step_1e4;
                                let m = (*m0 as u32 + dm).min(255) as u8;
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_JT4 => {
                            // 207-symbol 4-FSK JT4A (4.375 Hz, exp=2), JT4F (157.5 Hz, exp=5), JT4G (315 Hz, exp=6).
                            let sym = (step / 10) as usize;
                            if sym < ferrite_core::uft8::JT4_SYMBOLS {
                                let b = read_byte(sym >> 2);
                                let tone = ((b >> (6 - 2 * (sym & 3))) & 3) as u32;
                                let (df_1e4, mult): (u32, u32) = match *param {
                                    0 => (43_750, 1),    // JT4A: 4.375 Hz on exp=2
                                    1 => (1_575_000, 8), // JT4F: 157.5 Hz on exp=5
                                    _ => (3_150_000, 16), // JT4G: 315.0 Hz on exp=6
                                };
                                let step_1e4 = if mult == 16 {
                                    ((slope as u32) * 1561 + 50) / 100
                                } else {
                                    (slope as u32) * mult
                                };
                                let dm = (tone * df_1e4 + step_1e4 / 2) / step_1e4;
                                let m = (*m0 as u32 + dm).min(255) as u8;
                                if m != *last_m {
                                    *last_m = m;
                                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(chip), *exp, m);
                                    run.writes += 1;
                                }
                            } else {
                                finished = true;
                            }
                        }
                        AUX_HSCW => {
                            // High-speed CW meteor scatter (1000 / 2000 lpm = 200 / 400 WPM) via DAC2 keying!
                            let fast = (*param & 0x8000) != 0;
                            let dur_s = (*param & 0x7FFF).clamp(1, 30) as u32;
                            let total = dur_s * if fast { 333 } else { 166 };
                            let n_dits = (*len as u32).max(1);
                            if step < total {
                                let didx = (step % n_dits) as usize;
                                let on = ((read_byte(didx >> 3) >> (didx & 7)) & 1) != 0;
                                if !*flea {
                                    let pa = if on { *base_pa } else { 0 };
                                    if pa != *last_pa {
                                        *last_pa = pa;
                                        if pa == 0 {
                                            crate::hal::pa::zero();
                                        } else {
                                            crate::hal::pa::set(pa);
                                        }
                                    }
                                }
                            } else {
                                finished = true;
                            }
                        }
                        _ => finished = true,
                    }
                }
                RunMode::VoiceSetup { peak } => {
                    let step = n.saturating_sub(1);
                    if crate::chan::SSB_VOICE_CANCEL.load(core::sync::atomic::Ordering::Acquire) {
                        finished = true;
                    } else if step < ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer::TOTAL_SAMPLES {
                        let raw = crate::hal::adc::read(crate::hal::adc::CH_PA2);
                        let pcm = self.tx.polar_mic.sample_pcm(raw);
                        let ap = pcm.unsigned_abs();
                        if ap > *peak {
                            *peak = ap;
                        }
                        // SAFETY: single-threaded Radio task access only.
                        unsafe {
                            let va = &mut *core::ptr::addr_of_mut!(VOICE_ANALYZER);
                            va.push(pcm);
                            if (step & 255) == 255 || step + 1 >= ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer::TOTAL_SAMPLES {
                                let (ph, pct) = va.progress();
                                let lvl = ((*peak >> 8) as u32).min(127);
                                *peak = 0;
                                crate::chan::SSB_VOICE_PROG.store(
                                    (1u32 << 24) | ((ph as u32) << 16) | ((pct as u32) << 8) | lvl,
                                    Relaxed,
                                );
                            }
                        }
                        if step + 1 >= ferrite_core::uft8::polar_phys::VoiceSetupAnalyzer::TOTAL_SAMPLES {
                            finished = true;
                        }
                    } else {
                        finished = true;
                    }
                }
            }
        }
        self.tx.bk = Some(run);
        finished
    }

    /// At the release (or any unkey): the timer stopped, then the tones/registers restored on the chip.
    pub(super) fn afsk_bk_stop(&mut self) {
        self.afsk_bk_stop_reason(1);
    }

    #[inline(never)]
    pub(super) fn afsk_bk_stop_reason(&mut self, abort_reason: u8) {
        let Some((chip, mode)) = self.afsk_bk_halt_mode(abort_reason) else { return };
        if self.has(chip) {
            match mode {
                #[cfg(feature = "bench")]
                RunMode::Afsk => radio_chip::afsk_bk_end(&mut self.chip(chip)),
                #[cfg(feature = "bench")]
                RunMode::Rad950 { saved, .. } => radio_chip::rad950_bk_end(&mut self.chip(chip), &saved),
                RunMode::Rad950Live { saved, .. } => radio_chip::rad950_bk_end(&mut self.chip(chip), &saved),
                RunMode::Ft8Live { saved, .. }
                | RunMode::WsprLive { saved, .. } => {
                    radio_chip::ft8_bk_end(&mut self.chip(chip), saved)
                }
                RunMode::AuxDigLive { saved, .. } => {
                    // Disable BK4829 TX (REG_36 = 0 then tx_off -> REG_30 = 0, matching Path::safe) before
                    // restoring REG_51/07/40/70 and before TX-26's mandatory 100 ms wait so f_pll is not driven.
                    self.bk_mute_tx(chip);
                    radio_chip::ft8_bk_end(&mut self.chip(chip), saved)
                }
                RunMode::VoiceSetup { .. } => {}
            }
        }
    }

    /// The timer stopped and the run's counts logged; the chip untouched (TERM-34's next step turns the tones off).
    #[cfg(feature = "bench")]
    pub(super) fn afsk_bk_halt(&mut self) -> Option<u8> {
        self.afsk_bk_halt_mode(1).map(|(c, _)| c)
    }

    fn afsk_bk_halt_mode(&mut self, abort_reason: u8) -> Option<(u8, RunMode)> {
        let was_voice = crate::chan::VOICE_TX_STREAMING.swap(false, Relaxed);
        let run = self.tx.bk.take()?;
        crate::hal::edge::stop();
        critical_section::with(|cs| *SCHED.borrow_ref_mut(cs) = None);
        EDGE.reset();
        for b in &mut self.bk {
            b.bus().wire.set_speeds(bk4829::wire::READ_NS, bk4829::wire::WRITE_NS);
        }
        if let RunMode::AuxDigLive { input: PolarInput::Test(_), param, .. } = run.mode {
            ferrite_app::link::polar_test_end(run.sent > PolarTest::steps(param) * 2, run.missed);
        }
        if was_voice {
            let reason = if VOICE_TX_TIMEOUT_HIT.swap(false, Relaxed) { 2 } else { abort_reason };
            finalize_voice_tx(run.missed, reason);
        }
        log(b"txtest bk steps ", run.sent);
        log(b"txtest bk writes ", run.writes);
        if run.missed != 0 {
            log(b"txtest bk missed ", run.missed);
        }
        Some((run.chip, run.mode))
    }

    /// Whether `afsk-bk` or `rad950*` plays (the main wait listens to [`EDGE`] only then).
    pub(super) fn afsk_bk_on(&self) -> bool {
        self.tx.bk.is_some()
    }

    /// Every 6 kHz source has the same 167 us servicing deadline, including PA-off tests.
    pub(super) fn polar_active(&self) -> bool {
        matches!(self.tx.bk, Some(BkRun {
            mode: RunMode::AuxDigLive { mode: AUX_POLAR_SSB | AUX_POLAR_MIC, .. },
            ..
        }))
    }

    /// Whether the active `TMR5` BK4829 run is an auxiliary digital burst (`AuxDigTx`), and whether it is flea-only.
    pub(super) fn aux_dig_active_flea(&self) -> Option<bool> {
        match self.tx.bk {
            Some(BkRun { mode: RunMode::AuxDigLive { flea, .. }, .. }) => Some(flea),
            _ => None,
        }
    }
}
