//! Hiram Lab v1 (`flavour-hiram`): shared `no_std` protocol types, fixed-gain AGC tables,
//! and pure-Rust DSP analyzers for the dual-BK4829 internal RF laboratory.
//!
//! All Hiram Lab v1 instruments run strictly at flea power (`DAC2 = 0 V`, external PA off,
//! T/R relay unmoved) unless explicitly invoking the separate factory-bounded `PA Calibrate`.

use crate::freq::Freq10;
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, Ordering};

/// Maximum synchronized tracking-sweeper points stored in RAM.
pub const LAB_SWEEP_MAX: usize = 64;
/// Raw signed 12-bit waveform samples captured per pass (`128` samples @ `6 kHz` = `21.33 ms`).
pub const LAB_PCM_LEN: usize = 128;
/// Synchronous sample rate used by the `REG_40` / `Tone1` Modulation Analyzer & 3x Phase Microscope.
pub const LAB_PCM_FS_HZ: u32 = 6_000;
/// Exact sample index where `Reg40Step` transitions from `-dev` to `+dev` (`40` samples = `6.67 ms` pre-trigger).
pub const LAB_STEP_AT: usize = 40;
/// Wire length of [`LabSummary::encode`].
pub const LAB_SUMMARY_LEN: usize = 44;
/// Sentinel value in `thd_1f_x100` / `thd_3f_x100` when H2 (`2 * f_mod`) exceeds Nyquist and THD is unmeasurable.
pub const LAB_THD_NA: u16 = u16::MAX;

/// Exclusive ownership states for [`SHARED_512`] (overlaid between USB Polar Voice TX and Hiram Lab v1).
pub const POOL_FREE: u8 = 0;
pub const POOL_VOICE: u8 = 1;
pub const POOL_LAB_RUNNING: u8 = 2;
pub const POOL_LAB_HOLDING: u8 = 3;

/// Default BK4829 AGC table (`REG_10..=REG_14`, matching `drivers/bk4829/src/lib.rs`).
pub const BK_AGC_DEFAULT: [u16; 5] = [0x0318, 0x033A, 0x03DB, 0x03DF, 0x0210];

/// Fixed-gain AGC index (`0` = auto AGC default; `1..=5` = lock all 5 AGC slots to one word).
pub const fn fixed_agc_word(idx: u8) -> Option<u16> {
    match idx {
        1 => Some(0x0210), // lowest gain
        2 => Some(0x0318),
        3 => Some(0x033A),
        4 => Some(0x03DB),
        5 => Some(0x03DF), // highest gain
        _ => None,         // 0 = Auto AGC
    }
}

/// Active / last Lab instrument kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LabKind {
    #[default]
    Idle = 0,
    RfGen = 1,
    Sweep = 2,
    ModScope = 3,
    RxDiag = 4,
}

impl LabKind {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::RfGen,
            2 => Self::Sweep,
            3 => Self::ModScope,
            4 => Self::RxDiag,
            _ => Self::Idle,
        }
    }
}

/// Execution status of the Lab engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LabStatus {
    #[default]
    Idle = 0,
    Running = 1,
    Done = 2,
    Error = 3,
}

/// Modulation / stimulus source for `RfGen` and `ModScope`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LabModSrc {
    /// BK4829 internal Tone1 DDS (`REG_70`/`REG_71`).
    #[default]
    Tone1 = 0,
    /// Direct `REG_40` 6 kHz synchronous sine wave (bypasses audio HPF/LPF/pre-emphasis).
    Reg40Sine = 1,
    /// Direct `REG_40` 6 kHz synchronous step (`-dev` -> `+dev` at sample `LAB_STEP_AT`).
    Reg40Step = 2,
    /// Unmodulated carrier (CW).
    Cw = 3,
    /// Experimental dual-tone (both BK0 and BK1 flea-power drivers active simultaneously).
    DualTone = 4,
    /// Joint `REG_30[3]` RF buffer blanking + `REG_40` phase-reversal pulse characterization.
    Reg30Blank = 5,
}

impl LabModSrc {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Tone1,
            1 => Self::Reg40Sine,
            2 => Self::Reg40Step,
            3 => Self::Cw,
            4 => Self::DualTone,
            5 => Self::Reg30Blank,
            _ => Self::Tone1,
        }
    }
}

/// Staged request handed from UI or USB Link (`PHASED_IQ` subcmd 24) to `radio::task`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LabReq {
    /// Target instrument (`LabKind` as u8; `0` = stop & restore normal RX).
    pub kind: u8,
    /// Modulation source (`LabModSrc` as u8) or sweep harmonic (`1 | 2 | 3`).
    pub mode: u8,
    /// TX chip selector: `0` = BK0, `1` = BK1, `0xFF` = band auto (`Sel::tx(freq)`).
    pub tx_chip: u8,
    /// Fixed AGC lock index (`0` = auto, `1..=5` = fixed gain word via [`fixed_agc_word`]).
    pub agc_idx: u8,
    /// `REG_7D` high byte (`0xE9` = stock normal RX, `0x00` = ~22 dB internal RX atten, `0xFF` = keep stock `0xE9`).
    pub reg7d_hi: u8,
    /// Number of sweep points (`1..=64`) or `REG_40` exponent flag (`0` = exp=8, `1` = exp=7).
    pub count: u8,
    /// TX BK4829 `REG_36` internal driver gain (e.g. `0x0057` stock flea-power; `DAC2` is ALWAYS held at `0 V`).
    pub reg36: u16,
    /// Primary frequency in 10 Hz units (start freq for `Sweep`, carrier freq for `RfGen`/`ModScope`).
    pub freq: Freq10,
    /// Secondary frequency (for `DualTone`) or sweep step in 10 Hz units (for `Sweep`).
    pub param_u32: u32,
    /// Modulation frequency in Hz (e.g. `500`, `1000`, `1500`).
    pub mod_hz: u16,
    /// Modulation depth: Tone1 gain (`1..=127`) for `Tone1`, or `REG_40` mantissa peak (`1..=2000`) for `Reg40*`.
    pub dev_word: u16,
}

/// Compact 44-byte summary returned by `[24, 0]` and rendered on the on-radio `Hiram Lab` screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LabSummary {
    pub seq: u32,
    pub kind: u8,
    pub status: u8,
    pub tx_chip: u8,
    pub rx_chip: u8,
    pub agc_idx: u8,
    pub reg7d_hi: u8,
    pub n_pts: u8,
    pub min_idx: u8,
    pub max_idx: u8,
    pub mode: u8,
    pub min_rssi: u16,
    pub max_rssi: u16,
    pub start_freq: Freq10,
    pub step_10hz: u32,
    pub a1_1f_x10: u16,
    pub a1_3f_x10: u16,
    pub snr_1f_db10: i16,
    pub snr_3f_db10: i16,
    pub thd_1f_x100: u16,
    pub thd_3f_x100: u16,
    pub ratio_x100: u16,
    pub step_rise_us: u16,
    pub step_settle_us: u16,
    pub reg13_last: u16,
}

impl LabSummary {
    pub fn encode(&self) -> [u8; LAB_SUMMARY_LEN] {
        let mut b = [0u8; LAB_SUMMARY_LEN];
        b[0..4].copy_from_slice(&self.seq.to_le_bytes());
        b[4] = self.kind;
        b[5] = self.status;
        b[6] = self.tx_chip;
        b[7] = self.rx_chip;
        b[8] = self.agc_idx;
        b[9] = self.reg7d_hi;
        b[10] = self.n_pts;
        b[11] = self.min_idx;
        b[12] = self.max_idx;
        b[13] = self.mode;
        b[14..16].copy_from_slice(&self.min_rssi.to_le_bytes());
        b[16..18].copy_from_slice(&self.max_rssi.to_le_bytes());
        b[18..22].copy_from_slice(&self.start_freq.to_le_bytes());
        b[22..26].copy_from_slice(&self.step_10hz.to_le_bytes());
        b[26..28].copy_from_slice(&self.a1_1f_x10.to_le_bytes());
        b[28..30].copy_from_slice(&self.a1_3f_x10.to_le_bytes());
        b[30..32].copy_from_slice(&self.snr_1f_db10.to_le_bytes());
        b[32..34].copy_from_slice(&self.snr_3f_db10.to_le_bytes());
        b[34..36].copy_from_slice(&self.thd_1f_x100.to_le_bytes());
        b[36..38].copy_from_slice(&self.thd_3f_x100.to_le_bytes());
        b[38..40].copy_from_slice(&self.ratio_x100.to_le_bytes());
        b[40..42].copy_from_slice(&self.step_rise_us.to_le_bytes());
        b[42..44].copy_from_slice(&self.step_settle_us.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < LAB_SUMMARY_LEN {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let i16_at = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Some(Self {
            seq: u32_at(0),
            kind: b[4],
            status: b[5],
            tx_chip: b[6],
            rx_chip: b[7],
            agc_idx: b[8],
            reg7d_hi: b[9],
            n_pts: b[10],
            min_idx: b[11],
            max_idx: b[12],
            mode: b[13],
            min_rssi: u16_at(14),
            max_rssi: u16_at(16),
            start_freq: u32_at(18),
            step_10hz: u32_at(22),
            a1_1f_x10: u16_at(26),
            a1_3f_x10: u16_at(28),
            snr_1f_db10: i16_at(30),
            snr_3f_db10: i16_at(32),
            thd_1f_x100: u16_at(34),
            thd_3f_x100: u16_at(36),
            ratio_x100: u16_at(38),
            step_rise_us: u16_at(40),
            step_settle_us: u16_at(42),
            reg13_last: 0,
        })
    }
}

// ==================== SHARED LOCK-FREE LAB STORE ====================
// Shared between `ferrite-app` (UI / USB Link) and `firmware::tasks::radio::lab_hiram`
// with zero mutex crate dependencies and tear-free seqlock summary snapshots.

const SUMMARY_WORDS: usize = LAB_SUMMARY_LEN / 4; // 11 u32s = 44 B

/// Shared 512-byte RAM pool (`[AtomicU8; 512]` in `.bss`): overlaid between USB Polar Voice TX ring
/// (`AUX_POLAR_MIC`) and Hiram Lab v1 with explicit lock-free mutual-exclusion ownership ([`SHARED_OWNER`]).
/// Holds either 64 sweep triplets (`3 x 64 = 192 u16` = `384 B`) or 2 x 128 (`1f` + `3f`) PCM samples (`512 B`).
pub static SHARED_512: [AtomicU8; 512] = [const { AtomicU8::new(0) }; 512];
/// Explicit mutual-exclusion owner of [`SHARED_512`] (`POOL_FREE` / `POOL_VOICE` / `POOL_LAB_RUNNING` / `POOL_LAB_HOLDING`).
pub static SHARED_OWNER: AtomicU8 = AtomicU8::new(POOL_FREE);

/// Try to claim `owner` for a Lab run (`POOL_FREE | POOL_LAB_HOLDING -> POOL_LAB_RUNNING`).
/// Refuses if `POOL_VOICE` (preloading, active, or closing) or already `POOL_LAB_RUNNING`.
pub fn pool_try_acquire_lab_on(owner: &AtomicU8) -> bool {
    loop {
        let cur = owner.load(Ordering::Acquire);
        if cur != POOL_FREE && cur != POOL_LAB_HOLDING {
            return false;
        }
        if owner.compare_exchange(cur, POOL_LAB_RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return true;
        }
    }
}

/// Complete a Lab run on `owner`: transitions `POOL_LAB_RUNNING -> POOL_LAB_HOLDING` (if `hold_data`)
/// or `POOL_FREE` (if `!hold_data`). Never disturbs `POOL_VOICE`.
pub fn pool_finish_lab_on(owner: &AtomicU8, hold_data: bool) {
    let next = if hold_data { POOL_LAB_HOLDING } else { POOL_FREE };
    let _ = owner.compare_exchange(POOL_LAB_RUNNING, next, Ordering::AcqRel, Ordering::Acquire);
}

/// Release Lab ownership ONLY when already idle/holding (`POOL_LAB_HOLDING -> POOL_FREE`).
/// Never releases `POOL_LAB_RUNNING` while the Radio task is still actively writing `SHARED_512`.
pub fn pool_release_lab_holding_on(owner: &AtomicU8) {
    let _ = owner.compare_exchange(POOL_LAB_HOLDING, POOL_FREE, Ordering::AcqRel, Ordering::Acquire);
}

/// Release any Lab ownership (`POOL_LAB_RUNNING | POOL_LAB_HOLDING -> POOL_FREE`).
/// Called exclusively by the Radio task once no sweep/capture is writing `SHARED_512`.
pub fn pool_release_lab_on(owner: &AtomicU8) {
    loop {
        let cur = owner.load(Ordering::Acquire);
        if cur != POOL_LAB_RUNNING && cur != POOL_LAB_HOLDING {
            return;
        }
        if owner.compare_exchange(cur, POOL_FREE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return;
        }
    }
}

/// Try to claim `owner` for USB Voice TX (`POOL_VOICE`).
/// Returns `(acquired, reclaimed_lab_holding)`.
/// - Always refuses while `POOL_LAB_RUNNING`.
/// - When `allow_reclaim_holding` is `false` (stray unarmed voice push), also refuses `POOL_LAB_HOLDING`
///   so completed Lab sweep/PCM captures cannot be clobbered during retrieval.
/// - When `allow_reclaim_holding` is `true` (explicit `voice_tx_arm` or `pending_start`), reclaims
///   `POOL_LAB_HOLDING -> POOL_VOICE` and signals caller to invalidate the Lab summary.
pub fn pool_try_acquire_voice_on(owner: &AtomicU8, allow_reclaim_holding: bool) -> (bool, bool) {
    loop {
        let cur = owner.load(Ordering::Acquire);
        match cur {
            POOL_VOICE => return (true, false),
            POOL_FREE => {
                if owner.compare_exchange(POOL_FREE, POOL_VOICE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    return (true, false);
                }
            }
            POOL_LAB_HOLDING if allow_reclaim_holding => {
                if owner.compare_exchange(POOL_LAB_HOLDING, POOL_VOICE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    return (true, true);
                }
            }
            _ => return (false, false),
        }
    }
}

/// Release Voice ownership (`POOL_VOICE -> POOL_FREE`) once idle and empty. Never disturbs Lab.
pub fn pool_release_voice_on(owner: &AtomicU8) {
    let _ = owner.compare_exchange(POOL_VOICE, POOL_FREE, Ordering::AcqRel, Ordering::Acquire);
}

/// Current target-wide owner of [`SHARED_512`].
#[inline]
pub fn pool_owner() -> u8 {
    SHARED_OWNER.load(Ordering::Acquire)
}

#[inline]
pub fn pool_try_acquire_lab() -> bool {
    pool_try_acquire_lab_on(&SHARED_OWNER)
}

#[inline]
pub fn pool_finish_lab(hold_data: bool) {
    pool_finish_lab_on(&SHARED_OWNER, hold_data);
}

#[inline]
pub fn pool_release_lab() {
    pool_release_lab_on(&SHARED_OWNER);
}

/// Invalidate any cached Lab summary when Voice reclaims [`SHARED_512`] from `POOL_LAB_HOLDING`,
/// preventing UI or USB readers from interpreting voice bytes as sweep/PCM data.
pub fn invalidate_lab_summary() {
    let cur = read_summary();
    if cur.n_pts != 0 || cur.status == LabStatus::Done as u8 {
        publish_summary(&LabSummary {
            seq: cur.seq.wrapping_add(1),
            kind: LabKind::Idle as u8,
            status: LabStatus::Idle as u8,
            ..LabSummary::default()
        });
    }
}

#[inline]
fn pool_store_u16(slot: usize, v: u16) {
    let b = v.to_le_bytes();
    let i = slot * 2;
    if i + 1 < SHARED_512.len() {
        SHARED_512[i].store(b[0], Ordering::Relaxed);
        SHARED_512[i + 1].store(b[1], Ordering::Relaxed);
    }
}

#[inline]
fn pool_load_u16(slot: usize) -> u16 {
    let i = slot * 2;
    if i + 1 < SHARED_512.len() {
        u16::from_le_bytes([
            SHARED_512[i].load(Ordering::Relaxed),
            SHARED_512[i + 1].load(Ordering::Relaxed),
        ])
    } else {
        0
    }
}

struct LabStore {
    req_gen: AtomicU8,
    req_kind: AtomicU8,
    req_mode: AtomicU8,
    req_tx_chip: AtomicU8,
    req_agc_idx: AtomicU8,
    req_reg7d_hi: AtomicU8,
    req_count: AtomicU8,
    req_reg36: AtomicU16,
    req_freq: AtomicU32,
    req_param_u32: AtomicU32,
    req_mod_hz: AtomicU16,
    req_dev_word: AtomicU16,

    /// Even = stable snapshot, odd = write in progress.
    sum_seqlock: AtomicU32,
    sum_words: [AtomicU32; SUMMARY_WORDS],
    status: AtomicU8,
    reg13_last: AtomicU16,
}

impl LabStore {
    const fn new() -> Self {
        Self {
            req_gen: AtomicU8::new(0),
            req_kind: AtomicU8::new(0),
            req_mode: AtomicU8::new(0),
            req_tx_chip: AtomicU8::new(0),
            req_agc_idx: AtomicU8::new(0),
            req_reg7d_hi: AtomicU8::new(0),
            req_count: AtomicU8::new(0),
            req_reg36: AtomicU16::new(0),
            req_freq: AtomicU32::new(0),
            req_param_u32: AtomicU32::new(0),
            req_mod_hz: AtomicU16::new(0),
            req_dev_word: AtomicU16::new(0),
            sum_seqlock: AtomicU32::new(0),
            sum_words: [const { AtomicU32::new(0) }; SUMMARY_WORDS],
            status: AtomicU8::new(0),
            reg13_last: AtomicU16::new(0),
        }
    }
}

static LAB_STORE: LabStore = LabStore::new();

/// Stage a new Lab instrument request from UI or USB Link and return its non-zero generation token (`1..=255`).
pub fn stage_req(req: LabReq) -> u8 {
    LAB_STORE.req_kind.store(req.kind, Ordering::Relaxed);
    LAB_STORE.req_mode.store(req.mode, Ordering::Relaxed);
    LAB_STORE.req_tx_chip.store(req.tx_chip, Ordering::Relaxed);
    LAB_STORE.req_agc_idx.store(req.agc_idx, Ordering::Relaxed);
    LAB_STORE.req_reg7d_hi.store(req.reg7d_hi, Ordering::Relaxed);
    LAB_STORE.req_count.store(req.count, Ordering::Relaxed);
    LAB_STORE.req_reg36.store(req.reg36, Ordering::Relaxed);
    LAB_STORE.req_freq.store(req.freq, Ordering::Relaxed);
    LAB_STORE.req_param_u32.store(req.param_u32, Ordering::Relaxed);
    LAB_STORE.req_mod_hz.store(req.mod_hz, Ordering::Relaxed);
    LAB_STORE.req_dev_word.store(req.dev_word, Ordering::Relaxed);
    let mut g = LAB_STORE.req_gen.load(Ordering::Relaxed).wrapping_add(1);
    if g == 0 {
        g = 1;
    }
    LAB_STORE.req_gen.store(g, Ordering::Release);
    g
}

/// Read the latest staged request and its generation token (called by the Radio task).
pub fn read_req() -> (u8, LabReq) {
    let g = LAB_STORE.req_gen.load(Ordering::Acquire);
    let req = LabReq {
        kind: LAB_STORE.req_kind.load(Ordering::Relaxed),
        mode: LAB_STORE.req_mode.load(Ordering::Relaxed),
        tx_chip: LAB_STORE.req_tx_chip.load(Ordering::Relaxed),
        agc_idx: LAB_STORE.req_agc_idx.load(Ordering::Relaxed),
        reg7d_hi: LAB_STORE.req_reg7d_hi.load(Ordering::Relaxed),
        count: LAB_STORE.req_count.load(Ordering::Relaxed),
        reg36: LAB_STORE.req_reg36.load(Ordering::Relaxed),
        freq: LAB_STORE.req_freq.load(Ordering::Relaxed),
        param_u32: LAB_STORE.req_param_u32.load(Ordering::Relaxed),
        mod_hz: LAB_STORE.req_mod_hz.load(Ordering::Relaxed),
        dev_word: LAB_STORE.req_dev_word.load(Ordering::Relaxed),
    };
    (g, req)
}

/// Update only the live execution status byte (e.g., `Running` before a sweep/capture finishes).
pub fn set_status(st: LabStatus) {
    LAB_STORE.status.store(st as u8, Ordering::Release);
}

/// Read the latest execution status byte.
pub fn live_status() -> u8 {
    LAB_STORE.status.load(Ordering::Acquire)
}

/// Publish a coherent `LabSummary` snapshot via seqlock (single writer: Radio task).
pub fn publish_summary(s: &LabSummary) {
    let enc = s.encode();
    let v0 = LAB_STORE.sum_seqlock.load(Ordering::Relaxed);
    LAB_STORE.sum_seqlock.store(v0.wrapping_add(1), Ordering::Release);
    for i in 0..SUMMARY_WORDS {
        let w = u32::from_le_bytes([enc[i * 4], enc[i * 4 + 1], enc[i * 4 + 2], enc[i * 4 + 3]]);
        LAB_STORE.sum_words[i].store(w, Ordering::Relaxed);
    }
    LAB_STORE.reg13_last.store(s.reg13_last, Ordering::Relaxed);
    LAB_STORE.status.store(s.status, Ordering::Relaxed);
    LAB_STORE.sum_seqlock.store(v0.wrapping_add(2), Ordering::Release);
}

/// Read a coherent `LabSummary` snapshot (UI / USB Link).
pub fn read_summary() -> LabSummary {
    let mut raw = [0u8; LAB_SUMMARY_LEN];
    for _ in 0..8 {
        let v1 = LAB_STORE.sum_seqlock.load(Ordering::Acquire);
        if v1 & 1 != 0 {
            continue;
        }
        for i in 0..SUMMARY_WORDS {
            let w = LAB_STORE.sum_words[i].load(Ordering::Relaxed).to_le_bytes();
            raw[i * 4..i * 4 + 4].copy_from_slice(&w);
        }
        let reg13 = LAB_STORE.reg13_last.load(Ordering::Relaxed);
        let st = LAB_STORE.status.load(Ordering::Relaxed);
        let v2 = LAB_STORE.sum_seqlock.load(Ordering::Acquire);
        if v1 == v2 {
            let mut s = LabSummary::decode(&raw).unwrap_or_default();
            s.reg13_last = reg13;
            s.status = st;
            return s;
        }
    }
    LabSummary::default()
}

/// Write one synchronized sweep point `(f1_rssi_raw, h2_rssi_raw, reg13_readback)`.
#[inline]
pub fn write_sweep_pt(idx: usize, f1: u16, h2: u16, r13: u16) {
    if idx < LAB_SWEEP_MAX {
        pool_store_u16(idx, f1);
        pool_store_u16(LAB_SWEEP_MAX + idx, h2);
        pool_store_u16(LAB_SWEEP_MAX * 2 + idx, r13);
    }
}

/// Read one synchronized sweep point `(f1_rssi_raw, h2_rssi_raw, reg13_readback)`.
#[inline]
pub fn read_sweep_pt(idx: usize) -> (u16, u16, u16) {
    if idx < LAB_SWEEP_MAX {
        (
            pool_load_u16(idx),
            pool_load_u16(LAB_SWEEP_MAX + idx),
            pool_load_u16(LAB_SWEEP_MAX * 2 + idx),
        )
    } else {
        (0, 0, 0)
    }
}

/// Write one captured PCM sample (`pass = 0` -> `1f`, `pass = 1` -> `3f`/`2f`).
#[inline]
pub fn write_pcm(pass: u8, idx: usize, v: i16) {
    if idx < LAB_PCM_LEN {
        let base = if pass == 0 { 0 } else { LAB_PCM_LEN };
        pool_store_u16(base + idx, v as u16);
    }
}

/// Read one captured PCM sample (`pass = 0` -> `1f`, `pass = 1` -> `3f`/`2f`).
#[inline]
pub fn read_pcm(pass: u8, idx: usize) -> i16 {
    if idx < LAB_PCM_LEN {
        let base = if pass == 0 { 0 } else { LAB_PCM_LEN };
        pool_load_u16(base + idx) as i16
    } else {
        0
    }
}

/// Analyze a captured sine buffer directly from the shared `LabStore` PCM pool (zero stack/scratch RAM).
pub fn analyze_stored_sine(pass: u8, fs_hz: u32, f_hz: u16) -> SineMetrics {
    analyze_sine_fn(LAB_PCM_LEN, |i| read_pcm(pass, i), fs_hz, f_hz)
}

/// Analyze a captured step buffer directly from the shared `LabStore` PCM pool (zero stack/scratch RAM).
pub fn analyze_stored_step(pass: u8, fs_hz: u32, step_at: usize) -> StepMetrics {
    analyze_step_fn(LAB_PCM_LEN, |i| read_pcm(pass, i), fs_hz, step_at)
}

// ==================== PURE NO_STD TRIG & DSP ANALYZERS ====================

/// Fast, compact `no_std` cosine of `turns` (where `1.0` = `2*pi` radians), accurate to ~1e-4.
#[inline]
pub fn cos_turns(mut t: f32) -> f32 {
    t -= (t as i32) as f32;
    if t < 0.0 {
        t += 1.0;
    }
    let sign = if t > 0.25 && t < 0.75 { -1.0 } else { 1.0 };
    let x = if t <= 0.25 {
        t
    } else if t <= 0.5 {
        0.5 - t
    } else if t <= 0.75 {
        t - 0.5
    } else {
        1.0 - t
    };
    let r = x * core::f32::consts::TAU;
    let r2 = r * r;
    sign * (1.0 - r2 * (0.5 - r2 * (1.0 / 24.0 - r2 * (1.0 / 720.0))))
}

#[inline]
pub fn sin_turns(t: f32) -> f32 {
    cos_turns(t - 0.25)
}

#[inline]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    0.5 * (y + x / y)
}

/// Approximate `20 * log10(num / den)` in tenths of a dB (`db10`), accurate to ~0.1 dB.
fn ratio_db10(num: f32, den: f32) -> i16 {
    if num <= 1e-6 || den <= 1e-6 {
        return -990;
    }
    let r = num / den;
    let bits = r.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127;
    let m = f32::from_bits((bits & 0x007F_FFFF) | 0x3F80_0000); // [1.0, 2.0)
    // log2(m) minimax on [1, 2)
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    let log2_m = (2.0 / core::f32::consts::LN_2) * u * (1.0 + u2 * (1.0 / 3.0 + u2 * 0.2));
    let db = (exp as f32 + log2_m) * 6.020_599_9;
    let v = (db * 10.0) as i32;
    v.clamp(-990, 990) as i16
}

/// Hann-windowed single-frequency DFT peak amplitude (in ADC counts).
pub fn dft_mag_fn(n: usize, sample: impl Fn(usize) -> i16, fs_hz: u32, f_hz: f32) -> f32 {
    if n < 16 || fs_hz == 0 {
        return 0.0;
    }
    let mut sum = 0i32;
    for i in 0..n {
        sum += sample(i) as i32;
    }
    let mean = sum as f32 / n as f32;
    let mut re = 0.0f32;
    let mut im = 0.0f32;
    let mut wsum = 0.0f32;
    let df = f_hz / fs_hz as f32;
    let inv_n = 1.0 / (n - 1) as f32;
    for i in 0..n {
        let w = 0.5 * (1.0 - cos_turns(i as f32 * inv_n));
        let s = (sample(i) as f32 - mean) * w;
        let t = i as f32 * df;
        re += s * cos_turns(t);
        im -= s * sin_turns(t);
        wsum += w;
    }
    if wsum <= 0.0 {
        return 0.0;
    }
    2.0 * sqrt_f32(re * re + im * im) / wsum
}

pub fn dft_mag(pcm: &[i16], fs_hz: u32, f_hz: f32) -> f32 {
    dft_mag_fn(pcm.len(), |i| pcm[i], fs_hz, f_hz)
}

/// Result of analyzing a recovered FM/PM sine tone on `BK1` / `BK0`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SineMetrics {
    /// Fundamental peak amplitude in `0.1` ADC counts.
    pub a1_x10: u16,
    /// Narrowband SNR in `0.1 dB`.
    pub snr_db10: i16,
    /// Total harmonic distortion (`sqrt(H2^2 + H3^2) / H1`) in `0.01 %` units (`100` = `1.00 %`).
    pub thd_x100: u16,
}

/// Analyze a captured sine-modulated FM discriminator buffer at nominal frequency `f_hz`.
pub fn analyze_sine_fn(n: usize, sample: impl Fn(usize) -> i16, fs_hz: u32, f_hz: u16) -> SineMetrics {
    if n < 32 || f_hz == 0 {
        return SineMetrics::default();
    }
    let f = f_hz as f32;
    let nyq = fs_hz as f32 * 0.48;
    let mut best_f = f;
    let mut a1 = 0.0f32;
    for k in -6i32..=6 {
        let ft = f + (k * 4) as f32;
        if ft > 40.0 && ft < nyq {
            let a = dft_mag_fn(n, &sample, fs_hz, ft);
            if a > a1 {
                a1 = a;
                best_f = ft;
            }
        }
    }
    let h2_in_band = 2.0 * best_f < nyq;
    let a2 = if h2_in_band { dft_mag_fn(n, &sample, fs_hz, 2.0 * best_f) } else { 0.0 };
    let a3 = if 3.0 * best_f < nyq { dft_mag_fn(n, &sample, fs_hz, 3.0 * best_f) } else { 0.0 };

    let probes = [270.0f32, 630.0, 1170.0, 1630.0, 2170.0, 2630.0];
    let mut nf_sum = 0.0f32;
    let mut nf_n = 0u32;
    for &pf in &probes {
        if pf < nyq
            && (pf - best_f).abs() > 140.0
            && (pf - 2.0 * best_f).abs() > 140.0
            && (pf - 3.0 * best_f).abs() > 140.0
        {
            nf_sum += dft_mag_fn(n, &sample, fs_hz, pf);
            nf_n += 1;
        }
    }
    let nf = if nf_n > 0 { nf_sum / nf_n as f32 } else { 0.1 };
    let snr_db10 = ratio_db10(a1, nf);
    let thd_x100 = if !h2_in_band {
        LAB_THD_NA
    } else if a1 > 1e-3 {
        let pct = 100.0 * sqrt_f32(a2 * a2 + a3 * a3) / a1;
        (pct * 100.0).min((LAB_THD_NA - 1) as f32) as u16
    } else {
        LAB_THD_NA
    };
    SineMetrics {
        a1_x10: (a1 * 10.0).min(65535.0) as u16,
        snr_db10,
        thd_x100,
    }
}

pub fn analyze_sine_pcm(pcm: &[i16], fs_hz: u32, f_hz: u16) -> SineMetrics {
    analyze_sine_fn(pcm.len(), |i| pcm[i], fs_hz, f_hz)
}

/// Result of analyzing a synchronous `REG_40` step response (`-dev` -> `+dev` at `step_at`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepMetrics {
    /// Step swing `|post_steady - pre_steady|` in `0.1` ADC counts.
    pub amp_x10: u16,
    /// 10% -> 90% rise time in microseconds.
    pub rise_us: u16,
    /// Time from `step_at` until waveform remains within ±10% of `post_steady`, in microseconds.
    pub settle_us: u16,
}

/// Analyze a synchronous step response (`step_at` = index of transition from low to high).
pub fn analyze_step_fn(n: usize, sample: impl Fn(usize) -> i16, fs_hz: u32, step_at: usize) -> StepMetrics {
    if n < step_at + 32 || step_at < 16 || fs_hz == 0 {
        return StepMetrics::default();
    }
    let pre_lo = step_at.saturating_sub(24);
    let mut pre_sum = 0i32;
    for i in pre_lo..step_at {
        pre_sum += sample(i) as i32;
    }
    let pre = pre_sum as f32 / (step_at - pre_lo) as f32;

    let post_lo = n.saturating_sub(32).max(step_at + 16);
    let mut post_sum = 0i32;
    for i in post_lo..n {
        post_sum += sample(i) as i32;
    }
    let post = post_sum as f32 / (n - post_lo) as f32;
    let delta = post - pre;
    let abs_d = delta.abs();

    // Find peak transient excursion after `step_at` (for AC-coupled FM paths where DC decays back to 0).
    let mut peak_abs = 0.0f32;
    let mut peak_i = 0usize;
    for i in 0..(n - step_at) {
        let a = (sample(step_at + i) as f32 - pre).abs();
        if a > peak_abs {
            peak_abs = a;
            peak_i = i;
        }
    }
    let us_per_samp = 1_000_000.0 / fs_hz as f32;

    if abs_d >= 4.0 && abs_d >= peak_abs * 0.35 {
        // DC-preserving step response: classic 10% -> 90% rise and ±10% settle.
        let sign = if delta >= 0.0 { 1.0 } else { -1.0 };
        let mut t10: Option<usize> = None;
        let mut t90: Option<usize> = None;
        let mut last_out = step_at;
        for i in 0..(n - step_at) {
            let norm = (sample(step_at + i) as f32 - pre) * sign / abs_d;
            if t10.is_none() && norm >= 0.10 {
                t10 = Some(i);
            }
            if t90.is_none() && norm >= 0.90 {
                t90 = Some(i);
            }
            if (norm - 1.0).abs() > 0.10 {
                last_out = step_at + i;
            }
        }
        let rise_samps = t90.unwrap_or(0).saturating_sub(t10.unwrap_or(0));
        let settle_samps = last_out.saturating_sub(step_at) + 1;
        return StepMetrics {
            amp_x10: (abs_d * 10.0).min(65535.0) as u16,
            rise_us: ((rise_samps as f32 * us_per_samp) as u32).min(65535) as u16,
            settle_us: ((settle_samps as f32 * us_per_samp) as u32).min(65535) as u16,
        };
    }

    if peak_abs < 8.0 {
        return StepMetrics::default();
    }
    // AC-coupled impulse response: `rise_us` = latency to peak, `settle_us` = last sample > 15% of peak.
    let mut last_sig = peak_i;
    for i in peak_i..(n - step_at) {
        if (sample(step_at + i) as f32 - pre).abs() > peak_abs * 0.15 {
            last_sig = i;
        }
    }
    StepMetrics {
        amp_x10: (peak_abs * 10.0).min(65535.0) as u16,
        rise_us: ((peak_i as f32 * us_per_samp) as u32).min(65535) as u16,
        settle_us: (((last_sig + 1) as f32 * us_per_samp) as u32).min(65535) as u16,
    }
}

pub fn analyze_step_pcm(pcm: &[i16], fs_hz: u32, step_at: usize) -> StepMetrics {
    analyze_step_fn(pcm.len(), |i| pcm[i], fs_hz, step_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_round_trips() {
        let s = LabSummary {
            seq: 7,
            kind: LabKind::ModScope as u8,
            status: LabStatus::Done as u8,
            tx_chip: 0,
            rx_chip: 1,
            agc_idx: 3,
            reg7d_hi: 0xE9,
            n_pts: 50,
            min_idx: 38,
            max_idx: 0,
            mode: LabModSrc::Reg40Sine as u8,
            min_rssi: 135,
            max_rssi: 195,
            start_freq: 42_500_000,
            step_10hz: 50_000,
            a1_1f_x10: 574,
            a1_3f_x10: 1773,
            snr_1f_db10: 532,
            snr_3f_db10: 502,
            thd_1f_x100: 21,
            thd_3f_x100: 25,
            ratio_x100: 309,
            step_rise_us: 333,
            step_settle_us: 833,
            reg13_last: 0,
        };
        let enc = s.encode();
        assert_eq!(enc.len(), LAB_SUMMARY_LEN);
        assert_eq!(LabSummary::decode(&enc), Some(s));
    }

    #[test]
    fn sine_analyzer_recovers_clean_amplitude_snr_and_thd() {
        let mut pcm = [0i16; LAB_PCM_LEN];
        for (i, s) in pcm.iter_mut().enumerate() {
            let t = i as f32 * 500.0 / LAB_PCM_FS_HZ as f32;
            let v = 400.0 * sin_turns(t) + 4.0 * sin_turns(2.0 * t); // 1.0% H2
            *s = v as i16;
        }
        let m = analyze_sine_pcm(&pcm, LAB_PCM_FS_HZ, 500);
        assert!((m.a1_x10 as i32 - 4000).abs() < 60, "a1_x10={}", m.a1_x10);
        assert!(m.snr_db10 > 400, "snr_db10={}", m.snr_db10);
        assert!((m.thd_x100 as i32 - 100).abs() < 25, "thd_x100={}", m.thd_x100);
    }

    #[test]
    fn step_analyzer_measures_rise_and_settle() {
        let mut pcm = [0i16; LAB_PCM_LEN];
        for (i, s) in pcm.iter_mut().enumerate() {
            *s = if i < LAB_STEP_AT {
                -200
            } else if i < LAB_STEP_AT + 4 {
                -200 + ((i - LAB_STEP_AT + 1) as i16) * 100
            } else {
                200
            };
        }
        let m = analyze_step_pcm(&pcm, LAB_PCM_FS_HZ, LAB_STEP_AT);
        assert_eq!(m.amp_x10, 4000);
        assert!(m.rise_us >= 300 && m.rise_us <= 700, "rise_us={}", m.rise_us);
        assert!(m.settle_us >= 500 && m.settle_us <= 900, "settle_us={}", m.settle_us);
    }

    #[test]
    fn sine_analyzer_marks_out_of_band_thd_unavailable() {
        let mut pcm = [0i16; LAB_PCM_LEN];
        for (i, s) in pcm.iter_mut().enumerate() {
            let t = i as f32 * 1500.0 / LAB_PCM_FS_HZ as f32;
            *s = (300.0 * sin_turns(t)) as i16;
        }
        let m = analyze_sine_pcm(&pcm, LAB_PCM_FS_HZ, 1500);
        assert!(m.a1_x10 > 2800, "a1_x10={}", m.a1_x10);
        assert_eq!(m.thd_x100, LAB_THD_NA, "H2=3000 Hz >= Nyquist must report LAB_THD_NA, not 0.00%");
    }

    #[test]
    fn shared_pool_ownership_is_mutually_exclusive() {
        let owner = AtomicU8::new(POOL_FREE);
        // Voice preload blocks Lab
        assert_eq!(pool_try_acquire_voice_on(&owner, false), (true, false));
        assert!(!pool_try_acquire_lab_on(&owner));
        // Voice release allows Lab
        pool_release_voice_on(&owner);
        assert!(pool_try_acquire_lab_on(&owner));
        // Lab running blocks BOTH stray voice push AND explicit voice arm
        assert_eq!(pool_try_acquire_voice_on(&owner, false), (false, false));
        assert_eq!(pool_try_acquire_voice_on(&owner, true), (false, false));
        // Lab done -> holding: stray voice push is still blocked, explicit arm reclaims & flags invalidation
        pool_finish_lab_on(&owner, true);
        assert_eq!(owner.load(Ordering::Acquire), POOL_LAB_HOLDING);
        assert_eq!(pool_try_acquire_voice_on(&owner, false), (false, false));
        assert_eq!(pool_try_acquire_voice_on(&owner, true), (true, true));
        assert_eq!(owner.load(Ordering::Acquire), POOL_VOICE);
        // Lab release never steals from Voice
        pool_release_lab_on(&owner);
        assert_eq!(owner.load(Ordering::Acquire), POOL_VOICE);
        pool_release_voice_on(&owner);
        assert_eq!(owner.load(Ordering::Acquire), POOL_FREE);
        // Holding-only release must NOT clear POOL_LAB_RUNNING prematurely before Radio finishes
        assert!(pool_try_acquire_lab_on(&owner));
        pool_release_lab_holding_on(&owner);
        assert_eq!(owner.load(Ordering::Acquire), POOL_LAB_RUNNING);
        pool_finish_lab_on(&owner, true);
        pool_release_lab_holding_on(&owner);
        assert_eq!(owner.load(Ordering::Acquire), POOL_FREE);
    }
}
