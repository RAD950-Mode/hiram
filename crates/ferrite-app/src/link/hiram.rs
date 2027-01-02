//! Hiram flavour link-protocol extensions: lock-free 6 kHz Polar voice TX ring, Aux Digital TX
//! ownership & staging, zero-copy wire pre-check, and direct Web Remote HF/FT8/Scatter/Sat controls.

use super::Out;
use crate::App;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU8, Ordering};
use ferrite_core::link::{self as wire, Status, MAX_BODY};

/// Lock-free 6 kHz 8-bit µ-law voice ring buffer (`512 B` = `85 ms`) fed by `PHASED_IQ` subcmd 13
/// for Web Remote Browser Voice Keyer & Browser Mic PTT into `AUX_POLAR_MIC` (`flags_lvl & 0x40`).
/// Uses monotonic 32-bit cursors `VOICE_TX_W` / `VOICE_TX_R` so `accepted = W - W0`,
/// `remaining = W - R`, and `consumed + discarded = R - R0` hold as exact preemption-safe invariants.
const VOICE_TX_CAP: usize = 512;
const VOICE_TX_MASK: usize = VOICE_TX_CAP - 1;

// --- B0_t Voice TX End-to-End Instrumentation Contract (zero-alloc, seqlock-coherent, lock-free CAS commit) ---
const FNV1A_INIT: u32 = 0x811C_9DC5;
const FNV1A_PRIME: u32 = 0x0100_0193;
pub const VOICE_DIAG_VER: u8 = 1;
pub const VOICE_DIAG_BYTES: usize = 76;

/// Packed `w_gen` bit layout (`AtomicU32`):
/// - bits `0..20` (`W_MASK`): monotonic 20-bit write cursor (`0..=1,048,575` B = 174.7 s @ 6 kHz)
/// - bit `20` (`REJ_SLOT_SHIFT`): double-buffer index (`0` or `1`) selecting active `rej_total[slot]`
/// - bits `21..32` (`GEN_MASK`): 11-bit run/close generation bumped on arm and on Radio shutdown
/// Committing `(w, slot)` in a single `AcqRel` CAS updates both accepted samples and rejected count atomically.
const W_MASK: u32 = 0x000F_FFFF;
const REJ_SLOT_SHIFT: u32 = 20;
const GEN_SHIFT: u32 = 21;
const GEN_MASK: u32 = 0xFFE0_0000;

/// Single-base-register layout for ring cursors and diagnostic counters (eliminates per-static literal pools
/// in fast flash while keeping exact lock-free atomic semantics and zero heap/stack overhead).
#[repr(C)]
struct VoiceTxState {
    w_gen: AtomicU32,
    r: AtomicU32,
    rej_total: [AtomicU32; 2],
    run_id: AtomicU32,
    expected_n: AtomicU32,
    run_w0: AtomicU32,
    consumed: AtomicU32,
    discarded: AtomicU32,
    empty_clip: AtomicU32,
    empty_tail: AtomicU32,
    fnv32: AtomicU32,
    last_push_ms: AtomicU32,
    plain_crc: AtomicU32,
    zip_crc: AtomicU32,
    /// Even non-zero = coherent frozen snapshot; odd = update in progress (lock-free seqlock).
    frozen_seq: AtomicU32,
    min_wm: AtomicU16,
    max_wm: AtomicU16,
    max_gap_ms: AtomicU16,
    seq_gaps: AtomicU16,
    last_link_seq: AtomicU16,
    arm_flags: AtomicU8, // bit 0: open_ended
    /// 0=idle, 1=armed(preload), 2=consuming(instrumented), 3=frozen, 4=unarmed_consuming,
    /// 5=pending_start(armed), 6=closing(instrumented), 7=closing(unarmed), 8=pending_start(unarmed)
    state: AtomicU8,
    push_seen: AtomicBool,
    lz_faulted: AtomicBool,
    pending_abort_reason: AtomicU8,
    // [0]=uart_fe, [1]=uart_ov, [2]=uart_line, [3]=uart_rx_drops, [4]=uart_lost_marks, [5]=cable_stalls,
    // [6]=crc_errs (plain+zip), [7]=lz_faults
    cur_errs: [AtomicU32; 8],
    base_errs: [AtomicU32; 8],
    frozen_words: [AtomicU32; 19],
    #[cfg(test)]
    aux_dig_gen: AtomicU32,
    #[cfg(test)]
    aux_dig_owner_gen: AtomicU32,
    #[cfg(test)]
    aux_dig_radio_full: AtomicBool,
}

impl VoiceTxState {
    const fn new() -> Self {
        Self {
            w_gen: AtomicU32::new(0),
            r: AtomicU32::new(0),
            rej_total: [AtomicU32::new(0), AtomicU32::new(0)],
            run_id: AtomicU32::new(0),
            expected_n: AtomicU32::new(0),
            run_w0: AtomicU32::new(0),
            consumed: AtomicU32::new(0),
            discarded: AtomicU32::new(0),
            empty_clip: AtomicU32::new(0),
            empty_tail: AtomicU32::new(0),
            fnv32: AtomicU32::new(FNV1A_INIT),
            last_push_ms: AtomicU32::new(0),
            plain_crc: AtomicU32::new(0),
            zip_crc: AtomicU32::new(0),
            frozen_seq: AtomicU32::new(0),
            min_wm: AtomicU16::new(u16::MAX),
            max_wm: AtomicU16::new(0),
            max_gap_ms: AtomicU16::new(0),
            seq_gaps: AtomicU16::new(0),
            last_link_seq: AtomicU16::new(0xFFFF),
            arm_flags: AtomicU8::new(0),
            state: AtomicU8::new(0),
            push_seen: AtomicBool::new(false),
            lz_faulted: AtomicBool::new(false),
            pending_abort_reason: AtomicU8::new(0),
            cur_errs: [const { AtomicU32::new(0) }; 8],
            base_errs: [const { AtomicU32::new(0) }; 8],
            frozen_words: [const { AtomicU32::new(0) }; 19],
            #[cfg(test)]
            aux_dig_gen: AtomicU32::new(0),
            #[cfg(test)]
            aux_dig_owner_gen: AtomicU32::new(0),
            #[cfg(test)]
            aux_dig_radio_full: AtomicBool::new(false),
        }
    }
}

#[cfg(not(test))]
static VT: VoiceTxState = VoiceTxState::new();
/// Mode 5 status, single writer (Radio). Bytes: run serial, profile | active/complete,
/// saturated little-endian missed-edge count. No completion bit on early unkey.
pub(super) static POLAR_TEST_STATUS: AtomicU32 = AtomicU32::new(0);

pub fn polar_test_start(profile: u8) {
    let serial = (POLAR_TEST_STATUS.load(Ordering::Relaxed) as u8).wrapping_add(1);
    POLAR_TEST_STATUS.store(u32::from_le_bytes([serial, profile | 0x40, 0, 0]), Ordering::Relaxed);
}

pub fn polar_test_end(complete: bool, missed: u32) {
    let [serial, status, ..] = POLAR_TEST_STATUS.load(Ordering::Relaxed).to_le_bytes();
    let [lo, hi] = (missed.min(u32::from(u16::MAX)) as u16).to_le_bytes();
    let flags = (status & 0x3f) | if complete { 0x80 } else { 0 };
    POLAR_TEST_STATUS.store(u32::from_le_bytes([serial, flags, lo, hi]), Ordering::Relaxed);
}

/// Monotonic auxiliary TX start generation (`0` = none staged yet; wraps skipping `0`).
#[cfg(not(test))]
pub static AUX_DIG_GEN: AtomicU32 = AtomicU32::new(0);
/// Exclusive transaction owner of `AUX_DIG_BUF` (`0` = free, `gen != 0` = reserved/active/closing).
/// Reserved atomically BEFORE replying `Status::Ok` on link starts or mutating `AUX_DIG_BUF` on local starts.
#[cfg(not(test))]
pub static AUX_DIG_OWNER_GEN: AtomicU32 = AtomicU32::new(0);
#[cfg(not(test))]
static AUX_DIG_RADIO_FULL: AtomicBool = AtomicBool::new(false);

#[cfg(all(not(test), not(feature = "hiram-exp")))]
static VOICE_TX_BUF: [AtomicU8; VOICE_TX_CAP] = [const { AtomicU8::new(0) }; VOICE_TX_CAP];

#[cfg(not(test))]
macro_rules! with_vt {
    (|$vt:ident, $data:ident| $body:block) => {{
        let $vt: &VoiceTxState = &VT;
        #[cfg(feature = "hiram-exp")]
        let $data: &[AtomicU8; VOICE_TX_CAP] = &ferrite_core::lab::SHARED_512;
        #[cfg(not(feature = "hiram-exp"))]
        let $data: &[AtomicU8; VOICE_TX_CAP] = &VOICE_TX_BUF;
        let _ = $data;
        $body
    }};
}

#[cfg(all(not(test), feature = "hiram-exp"))]
macro_rules! with_pool_owner {
    (|$owner:ident| $body:block) => {{
        let $owner: &AtomicU8 = &ferrite_core::lab::SHARED_OWNER;
        $body
    }};
}

#[cfg(test)]
std::thread_local! {
    static TEST_VOICE_TX_DATA: [AtomicU8; VOICE_TX_CAP] = const { [const { AtomicU8::new(0xFF) }; VOICE_TX_CAP] };
    static TEST_VT: VoiceTxState = const { VoiceTxState::new() };
    #[cfg(feature = "hiram-exp")]
    static TEST_POOL_OWNER: AtomicU8 = const { AtomicU8::new(ferrite_core::lab::POOL_FREE) };
    static TEST_PUSH_HOOK: core::cell::Cell<Option<fn(u8)>> = const { core::cell::Cell::new(None) };
}

#[cfg(all(test, feature = "hiram-exp"))]
macro_rules! with_pool_owner {
    (|$owner:ident| $body:block) => {
        TEST_POOL_OWNER.with(|$owner| $body)
    };
}

/// Current mutual-exclusion owner of `SHARED_512` (`POOL_FREE / POOL_VOICE / POOL_LAB_RUNNING / POOL_LAB_HOLDING`).
#[cfg(feature = "hiram-exp")]
#[inline]
pub fn lab_pool_owner() -> u8 {
    with_pool_owner!(|owner| { owner.load(Ordering::Acquire) })
}

/// Try to claim `SHARED_512` for a Hiram Lab command (`needs_pool = true` for Sweep/ModScope/RxDiag;
/// `false` for RfGen, which still refuses while Voice owns the pool or another Lab run is in flight).
#[cfg(feature = "hiram-exp")]
pub fn lab_pool_try_start(needs_pool: bool) -> bool {
    with_pool_owner!(|owner| {
        if needs_pool {
            ferrite_core::lab::pool_try_acquire_lab_on(owner)
        } else {
            let cur = owner.load(Ordering::Acquire);
            cur != ferrite_core::lab::POOL_VOICE && cur != ferrite_core::lab::POOL_LAB_RUNNING
        }
    })
}

/// Release Hiram Lab ownership ONLY when already holding completed data (`POOL_LAB_HOLDING -> POOL_FREE`).
/// Leaves `POOL_LAB_RUNNING` locked until the Radio task finishes writing and processes `Idle`.
#[cfg(feature = "hiram-exp")]
pub fn lab_pool_release_holding() {
    with_pool_owner!(|owner| {
        ferrite_core::lab::pool_release_lab_holding_on(owner);
    })
}

#[cfg(all(test, feature = "hiram-exp"))]
pub(crate) fn lab_pool_finish_for_test(hold_data: bool) {
    with_pool_owner!(|owner| {
        ferrite_core::lab::pool_finish_lab_on(owner, hold_data);
    })
}

#[cfg(test)]
pub(crate) fn voice_tx_set_test_push_hook(hook: Option<fn(u8)>) {
    TEST_PUSH_HOOK.with(|h| h.set(hook));
}

#[cfg(test)]
macro_rules! with_vt {
    (|$vt:ident, $data:ident| $body:block) => {
        TEST_VT.with(|$vt| TEST_VOICE_TX_DATA.with(|$data| {
            let _ = $data;
            $body
        }))
    };
}

/// Load the highest staged `AuxDigTx` generation.
#[inline]
pub fn aux_dig_gen_load() -> u32 {
    #[cfg(not(test))]
    {
        AUX_DIG_GEN.load(Ordering::Acquire)
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| { vt.aux_dig_gen.load(Ordering::Acquire) })
    }
}

/// Publish a newly staged `AuxDigTx` generation.
#[inline]
pub fn aux_dig_gen_store(gen: u32) {
    #[cfg(not(test))]
    {
        AUX_DIG_GEN.store(gen, Ordering::Release);
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| { vt.aux_dig_gen.store(gen, Ordering::Release) });
    }
}

/// Load the current exclusive owner generation of `AUX_DIG_BUF` (`0` = unowned).
#[inline]
pub fn aux_dig_owner_load() -> u32 {
    #[cfg(not(test))]
    {
        AUX_DIG_OWNER_GEN.load(Ordering::Acquire)
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| { vt.aux_dig_owner_gen.load(Ordering::Acquire) })
    }
}

/// Atomically reserve exclusive `AUX_DIG_BUF` ownership for the next monotonic non-zero generation.
/// Returns `Some(next)` if reserved, or `None` if another producer owns `AUX_DIG_BUF`.
#[inline(never)]
pub fn aux_dig_try_reserve() -> Option<u32> {
    let mut next = aux_dig_gen_load().wrapping_add(1);
    if next == 0 {
        next = 1;
    }
    #[cfg(not(test))]
    let ok = AUX_DIG_OWNER_GEN.compare_exchange(0, next, Ordering::AcqRel, Ordering::Acquire).is_ok();
    #[cfg(test)]
    let ok = with_vt!(|vt, _d| {
        vt.aux_dig_owner_gen.compare_exchange(0, next, Ordering::AcqRel, Ordering::Acquire).is_ok()
    });
    ok.then_some(next)
}

/// Release exclusive `AUX_DIG_BUF` ownership ONLY if `gen` is still the current owner.
#[inline(never)]
pub fn aux_dig_release_owner(gen: u32) -> bool {
    if gen == 0 {
        return false;
    }
    #[cfg(not(test))]
    {
        AUX_DIG_OWNER_GEN.compare_exchange(gen, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok()
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| {
            vt.aux_dig_owner_gen.compare_exchange(gen, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok()
        })
    }
}

/// Update the UI-observed snapshot of whether the `RADIO` command channel is full.
#[inline]
pub fn aux_dig_set_radio_full(full: bool) {
    #[cfg(not(test))]
    {
        AUX_DIG_RADIO_FULL.store(full, Ordering::Release);
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| { vt.aux_dig_radio_full.store(full, Ordering::Release) });
    }
}

/// Whether the `RADIO` command channel was observed full before polling the link.
#[inline]
pub fn aux_dig_radio_full() -> bool {
    #[cfg(not(test))]
    {
        AUX_DIG_RADIO_FULL.load(Ordering::Acquire)
    }
    #[cfg(test)]
    {
        with_vt!(|vt, _d| { vt.aux_dig_radio_full.load(Ordering::Acquire) })
    }
}

/// Update hardware UART & scheduler diagnostic counters (called from UI task and at RF halt before freeze).
pub fn voice_tx_update_hw_diag(
    uart_fe: u32,
    uart_ov: u32,
    uart_line: u32,
    uart_rx_drops: u32,
    uart_lost_marks: u32,
    cable_stalls: u32,
) {
    with_vt!(|vt, _d| {
        let v = &vt.cur_errs;
        v[0].store(uart_fe, Ordering::Relaxed);
        v[1].store(uart_ov, Ordering::Relaxed);
        v[2].store(uart_line, Ordering::Relaxed);
        v[3].store(uart_rx_drops, Ordering::Relaxed);
        v[4].store(uart_lost_marks, Ordering::Relaxed);
        v[5].store(cable_stalls, Ordering::Relaxed);
    });
}

/// Update link/Zip protocol diagnostic counters (called from `Ports::poll`).
pub fn voice_tx_update_proto_diag(zip_crc: u32, zip_lz_faults: u32, lz_faulted: bool) {
    with_vt!(|vt, _d| {
        vt.zip_crc.store(zip_crc, Ordering::Relaxed);
        vt.cur_errs[6].store(vt.plain_crc.load(Ordering::Relaxed).wrapping_add(zip_crc), Ordering::Relaxed);
        vt.cur_errs[7].store(zip_lz_faults, Ordering::Relaxed);
        vt.lz_faulted.store(lz_faulted, Ordering::Relaxed);
    });
}

pub(super) fn voice_tx_note_plain_crc_err() {
    with_vt!(|vt, _d| {
        let p = vt.plain_crc.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        vt.cur_errs[6].store(p.wrapping_add(vt.zip_crc.load(Ordering::Relaxed)), Ordering::Relaxed);
    });
}

#[cfg(test)]
pub(crate) fn voice_tx_test_reset() {
    with_vt!(|vt, _d| {
        vt.w_gen.store(0, Ordering::Release);
        vt.r.store(0, Ordering::Release);
        vt.rej_total[0].store(0, Ordering::Relaxed);
        vt.rej_total[1].store(0, Ordering::Relaxed);
        vt.run_id.store(0, Ordering::Relaxed);
        vt.expected_n.store(0, Ordering::Relaxed);
        vt.run_w0.store(0, Ordering::Relaxed);
        vt.consumed.store(0, Ordering::Relaxed);
        vt.discarded.store(0, Ordering::Relaxed);
        vt.empty_clip.store(0, Ordering::Relaxed);
        vt.empty_tail.store(0, Ordering::Relaxed);
        vt.fnv32.store(FNV1A_INIT, Ordering::Relaxed);
        vt.last_push_ms.store(0, Ordering::Relaxed);
        vt.plain_crc.store(0, Ordering::Relaxed);
        vt.zip_crc.store(0, Ordering::Relaxed);
        vt.frozen_seq.store(0, Ordering::Release);
        vt.min_wm.store(u16::MAX, Ordering::Relaxed);
        vt.max_wm.store(0, Ordering::Relaxed);
        vt.max_gap_ms.store(0, Ordering::Relaxed);
        vt.seq_gaps.store(0, Ordering::Relaxed);
        vt.last_link_seq.store(0xFFFF, Ordering::Relaxed);
        vt.arm_flags.store(0, Ordering::Relaxed);
        vt.state.store(0, Ordering::Release);
        vt.push_seen.store(false, Ordering::Relaxed);
        vt.lz_faulted.store(false, Ordering::Relaxed);
        vt.pending_abort_reason.store(0, Ordering::Relaxed);
        for i in 0..8 {
            vt.cur_errs[i].store(0, Ordering::Relaxed);
            vt.base_errs[i].store(0, Ordering::Relaxed);
        }
        for i in 0..19 {
            vt.frozen_words[i].store(0, Ordering::Relaxed);
        }
        vt.aux_dig_gen.store(0, Ordering::Release);
        vt.aux_dig_owner_gen.store(0, Ordering::Release);
        vt.aux_dig_radio_full.store(false, Ordering::Release);
    });
}

/// Record every valid cable Link request's `seq` while a run is armed or consuming so interleaved control
/// frames (`key-up`, `status`, `preload`, `push`) advance smoothly without false gaps, while genuinely
/// missing or duplicate frames increment `seq_gaps`. Supports both 0..=255 and 1..=255 wrap rules.
pub(super) fn voice_tx_note_link_seq(seq: u8) {
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        if !matches!(st, 1 | 2 | 5) {
            return;
        }
        let prev = vt.last_link_seq.swap(seq as u16, Ordering::Relaxed);
        if prev != 0xFFFF {
            let p = prev as u8;
            let exp0 = p.wrapping_add(1);
            let exp1 = if exp0 == 0 { 1 } else { exp0 }; // browser host skips 0 on wrap
            if seq != exp0 && seq != exp1 {
                vt.seq_gaps.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
}

/// Arm a new voice TX run BEFORE preload. Succeeds ONLY from idle/frozen state (`0` or `3`); rejects
/// overlapping arm while armed (`1`), consuming (`2`/`4`), pending start (`5`), or closing (`6`) without
/// disturbing samples, counters, or the active run ID. Preserves any prior frozen snapshot until freeze.
pub fn voice_tx_arm(run_id: u32, expected_n: u32, flags: u8) -> bool {
    let can_arm = with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        st == 0 || st == 3
    });
    if !can_arm {
        return false;
    }
    #[cfg(feature = "hiram-exp")]
    {
        let (ok, reclaimed) = with_pool_owner!(|owner| {
            ferrite_core::lab::pool_try_acquire_voice_on(owner, true)
        });
        if !ok {
            return false;
        }
        if reclaimed {
            ferrite_core::lab::invalidate_lab_summary();
        }
    }
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        if st != 0 && st != 3 {
            return false;
        }
        let next_gen = ((vt.w_gen.load(Ordering::Acquire) >> GEN_SHIFT).wrapping_add(1)) & 0x7FF;
        vt.rej_total[0].store(0, Ordering::Relaxed);
        vt.rej_total[1].store(0, Ordering::Relaxed);
        vt.w_gen.store(next_gen << GEN_SHIFT, Ordering::Release);
        vt.r.store(0, Ordering::Release);
        vt.run_id.store(run_id, Ordering::Relaxed);
        vt.expected_n.store(expected_n, Ordering::Relaxed);
        vt.arm_flags.store(flags & 1, Ordering::Relaxed);
        vt.run_w0.store(0, Ordering::Relaxed);
        vt.consumed.store(0, Ordering::Relaxed);
        vt.discarded.store(0, Ordering::Relaxed);
        vt.empty_clip.store(0, Ordering::Relaxed);
        vt.empty_tail.store(0, Ordering::Relaxed);
        vt.fnv32.store(FNV1A_INIT, Ordering::Relaxed);
        vt.min_wm.store(u16::MAX, Ordering::Relaxed);
        vt.max_wm.store(0, Ordering::Relaxed);
        vt.max_gap_ms.store(0, Ordering::Relaxed);
        vt.last_push_ms.store(0, Ordering::Relaxed);
        vt.push_seen.store(false, Ordering::Relaxed);
        vt.seq_gaps.store(0, Ordering::Relaxed);
        vt.last_link_seq.store(0xFFFF, Ordering::Relaxed);
        vt.pending_abort_reason.store(0, Ordering::Relaxed);
        for i in 0..8 {
            vt.base_errs[i].store(vt.cur_errs[i].load(Ordering::Relaxed), Ordering::Relaxed);
        }
        vt.state.store(1, Ordering::Release);
        true
    })
}

/// Explicitly cancel an armed run (`state == 1`, before any start was handed to Radio). Clears preloaded bytes,
/// freezes an aborted snapshot (`abort_reason = 4`), and returns to frozen idle. Rejects if active/pending/closing.
pub fn voice_tx_cancel_arm() -> bool {
    if !voice_tx_armed_idle() {
        return false;
    }
    voice_tx_finish_and_clear(0, 4);
    true
}

/// Mark a voice start as handed off to Radio (`1 -> 5` armed, `0 | 3 -> 8` unarmed) when `[9, 6, ...]`
/// USB voice start is accepted. Rejects overlapping starts while already consuming (`2`/`4`),
/// pending (`5`/`8`), or closing (`6`/`7`), while preserving any prior frozen snapshot on unarmed starts.
pub fn voice_tx_mark_pending_start() -> bool {
    #[cfg(feature = "hiram-exp")]
    {
        let (ok, reclaimed) = with_pool_owner!(|owner| {
            ferrite_core::lab::pool_try_acquire_voice_on(owner, true)
        });
        if !ok {
            return false;
        }
        if reclaimed {
            ferrite_core::lab::invalidate_lab_summary();
        }
    }
    with_vt!(|vt, _d| {
        match vt.state.load(Ordering::Acquire) {
            0 | 3 => {
                vt.state.store(8, Ordering::Release);
                true
            }
            1 => {
                vt.state.store(5, Ordering::Release);
                true
            }
            _ => false,
        }
    })
}

/// Request Radio-owned shutdown for an active (`2`/`4`), pending-start (`5`/`8`), or closing (`6`/`7`) run.
/// Returns `true` if Radio owns finalization (caller MUST NOT finalize locally); returns `false` if no
/// Radio-owned run is live (`0`/`1`/`3`).
pub fn voice_tx_request_close(reason: u8) -> bool {
    with_vt!(|vt, _d| {
        match vt.state.load(Ordering::Acquire) {
            2 | 5 => {
                vt.pending_abort_reason.store(reason, Ordering::Relaxed);
                vt.state.store(6, Ordering::Release);
                true
            }
            4 | 8 => {
                vt.state.store(7, Ordering::Release);
                true
            }
            6 => {
                if vt.pending_abort_reason.load(Ordering::Relaxed) == 0 {
                    vt.pending_abort_reason.store(reason, Ordering::Relaxed);
                }
                true
            }
            7 => true,
            _ => false,
        }
    })
}

/// Called by Radio task when `AUX_POLAR_MIC` USB voice consumer starts its 6 kHz schedule.
/// If no run was armed/pending (`state != 1 && state != 5`), enters uninstrumented mode (`4`) so any prior
/// frozen run snapshot and run ID remain completely untouched.
pub fn voice_tx_consumer_start() {
    voice_tx_consumer_start_at(None);
}

pub fn voice_tx_consumer_start_at(now_ms: Option<u32>) {
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        if st == 6 || st == 7 {
            return; // already closing: do not activate
        }
        if st != 1 && st != 5 {
            vt.state.store(4, Ordering::Release);
            return;
        }
        let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
        let r = vt.r.load(Ordering::Relaxed) & W_MASK;
        let used = (w.wrapping_sub(r) & W_MASK).min(VOICE_TX_MASK as u32) as u16;
        vt.min_wm.store(used, Ordering::Relaxed);
        if used > vt.max_wm.load(Ordering::Relaxed) {
            vt.max_wm.store(used, Ordering::Relaxed);
        }
        if let Some(t) = now_ms {
            vt.last_push_ms.store(t, Ordering::Relaxed);
            vt.push_seen.store(true, Ordering::Relaxed);
        }
        vt.state.store(2, Ordering::Release);
    });
}

/// Whether a run is armed in preload (`state == 1`) and no start has been handed to Radio yet.
pub fn voice_tx_armed_idle() -> bool {
    with_vt!(|vt, _d| { vt.state.load(Ordering::Acquire) == 1 })
}

/// Whether Radio owns a live, pending-start, or closing USB voice run (`2`, `4`, `5`, `6`, or `7`).
#[inline(always)]
pub fn voice_tx_consuming() -> bool {
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        st >= 2 && st != 3
    })
}

/// Whether a run is pending Radio start (`state == 5` armed or `state == 8` unarmed).
#[inline(always)]
pub fn voice_tx_is_pending_start() -> bool {
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        st == 5 || st == 8
    })
}

/// Whether a run is currently closing (`state == 6` or `state == 7`) awaiting Radio task acknowledgment.
#[inline(always)]
pub fn voice_tx_is_closing() -> bool {
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        st == 6 || st == 7
    })
}

/// Clear any buffered USB Polar voice samples.
/// - Uses atomic `vt.r.swap(w)` so concurrent preemption by the higher-priority Radio consumer
///   can never double-count or lose a sample between `consumed` and `discarded`.
/// - During armed/consuming/pending/closing (`1`/`2`/`5`/`6`): records cleared bytes in `vt.discarded`.
/// - After freeze (`3`): atomically moves `cleared` from `remaining` into `discarded` under the seqlock.
/// - During unarmed state (`4`): clears the ring without touching any prior frozen snapshot.
#[inline(always)]
pub fn voice_tx_clear() {
    let idle = with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
        let r = vt.r.swap(w, Ordering::AcqRel) & W_MASK;
        let cleared = w.wrapping_sub(r) & W_MASK;
        if cleared != 0 {
            if matches!(st, 1 | 2 | 5 | 6) {
                vt.discarded.fetch_add(cleared, Ordering::Relaxed);
            } else if st == 3 {
                let s = vt.frozen_seq.load(Ordering::Relaxed);
                if s != 0 && (s & 1) == 0 {
                    vt.frozen_seq.store(s.wrapping_add(1), Ordering::Release);
                    let rem = vt.frozen_words[7].load(Ordering::Relaxed);
                    let moved = cleared.min(rem);
                    vt.frozen_words[7].store(rem - moved, Ordering::Relaxed);
                    vt.frozen_words[8].fetch_add(moved, Ordering::Relaxed);
                    vt.frozen_seq.store(s.wrapping_add(2), Ordering::Release);
                }
            }
        }
        st == 0 || st == 3
    });
    if idle {
        #[cfg(feature = "hiram-exp")]
        with_pool_owner!(|owner| {
            ferrite_core::lab::pool_release_voice_on(owner);
        });
    }
}

/// Clear voice buffer from USB link `[13]`: refuses if voice is active or Hiram Lab is running;
/// if Hiram Lab is holding completed capture data, releases and invalidates Lab so a new voice session can proceed.
pub(super) fn voice_tx_clear_for_link() -> bool {
    if voice_tx_consuming() {
        return false;
    }
    #[cfg(feature = "hiram-exp")]
    {
        let (ok, was_lab_holding) = with_pool_owner!(|owner| {
            let cur = owner.load(Ordering::Acquire);
            if cur == ferrite_core::lab::POOL_LAB_RUNNING {
                (false, false)
            } else if cur == ferrite_core::lab::POOL_LAB_HOLDING {
                ferrite_core::lab::pool_release_lab_on(owner);
                (true, true)
            } else {
                (true, false)
            }
        });
        if !ok {
            return false;
        }
        if was_lab_holding {
            ferrite_core::lab::invalidate_lab_summary();
        }
    }
    voice_tx_clear();
    true
}

/// Push 6 kHz µ-law voice bytes from USB link `[13, samples..]`: returns `None` (`Status::Busy`) if
/// Hiram Lab owns `SHARED_512` (either running or holding completed capture data for retrieval).
#[inline(never)]
pub(super) fn voice_tx_push_checked(src: &[u8], now_ms: Option<u32>) -> Option<u16> {
    #[cfg(feature = "hiram-exp")]
    if !src.is_empty() {
        let ok = with_pool_owner!(|owner| {
            ferrite_core::lab::pool_try_acquire_voice_on(owner, false).0
        });
        if !ok {
            return None;
        }
    }
    Some(voice_tx_push_meta(src, now_ms))
}

/// Push 6 kHz µ-law voice bytes from USB link into the TX ring buffer; returns queued byte count.
/// Copies sample bytes outside any critical section, then commits `(w, pending_rej)` atomically via
/// a generation-checked CAS on `w_gen` so a concurrent Radio shutdown can never leave stale bytes
/// behind or split `accepted`/`rejected` accounting.
#[inline(never)]
pub fn voice_tx_push(src: &[u8]) -> u16 {
    voice_tx_push_meta(src, None)
}

#[inline(never)]
pub fn voice_tx_push_meta(src: &[u8], now_ms: Option<u32>) -> u16 {
    with_vt!(|vt, data| {
        let wg0 = vt.w_gen.load(Ordering::Acquire);
        let st = vt.state.load(Ordering::Acquire);
        if st == 6 || st == 7 {
            return 0; // run is closing: refuse late samples explicitly
        }
        let w0 = wg0 & W_MASK;
        let r = vt.r.load(Ordering::Acquire) & W_MASK;
        let mut used = (w0.wrapping_sub(r) & W_MASK) as usize;
        let mut w = w0;
        let mut acc = 0u32;
        for &b in src {
            if used + 1 >= VOICE_TX_CAP {
                break;
            }
            data[(w as usize) & VOICE_TX_MASK].store(b, Ordering::Relaxed);
            w = w.wrapping_add(1) & W_MASK;
            used += 1;
            acc += 1;
        }
        let rej = (src.len() as u32) - acc;
        let cur_slot = ((wg0 >> REJ_SLOT_SHIFT) & 1) as usize;
        let next_slot = if rej > 0 && matches!(st, 1 | 2 | 5) {
            let ns = cur_slot ^ 1;
            let total = vt.rej_total[cur_slot].load(Ordering::Relaxed).wrapping_add(rej);
            vt.rej_total[ns].store(total, Ordering::Relaxed);
            ns
        } else {
            cur_slot
        };
        // Single atomic generation-checked commit boundary for BOTH write cursor W and cumulative `rej_total`.
        // If Radio finalized the run while we copied, `w_gen`'s generation changed so this CAS fails cleanly
        // with zero stale samples and zero split `accepted`/`rejected` accounting at any preemption point.
        #[cfg(test)]
        TEST_PUSH_HOOK.with(|h| if let Some(f) = h.get() { f(1); });
        let wg_new = (wg0 & GEN_MASK) | ((next_slot as u32) << REJ_SLOT_SHIFT) | w;
        if vt.w_gen.compare_exchange(wg0, wg_new, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return 0;
        }
        #[cfg(test)]
        TEST_PUSH_HOOK.with(|h| if let Some(f) = h.get() { f(2); });
        if matches!(st, 1 | 2 | 5) {
            let u16_used = used as u16;
            if u16_used > vt.max_wm.load(Ordering::Relaxed) {
                vt.max_wm.store(u16_used, Ordering::Relaxed);
            }
            if let Some(t) = now_ms {
                if st == 2 {
                    if vt.push_seen.swap(true, Ordering::Relaxed) {
                        let gap = t.wrapping_sub(vt.last_push_ms.load(Ordering::Relaxed)).min(u16::MAX as u32) as u16;
                        if gap > vt.max_gap_ms.load(Ordering::Relaxed) {
                            vt.max_gap_ms.store(gap, Ordering::Relaxed);
                        }
                    }
                    vt.last_push_ms.store(t, Ordering::Relaxed);
                } else {
                    vt.last_push_ms.store(t, Ordering::Relaxed);
                    vt.push_seen.store(true, Ordering::Relaxed);
                }
            }
        }
        used as u16
    })
}

/// Pop one 6 kHz µ-law voice byte inside the Radio task's Polar EER loop (`None` when buffer empty).
#[inline]
pub fn voice_tx_pop() -> Option<u8> {
    with_vt!(|vt, data| {
        let r = vt.r.load(Ordering::Relaxed) & W_MASK;
        let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
        let st = vt.state.load(Ordering::Relaxed);
        let active = st == 2 || st == 6;
        if r == w {
            if active {
                let open = (vt.arm_flags.load(Ordering::Relaxed) & 1) != 0;
                let exp = vt.expected_n.load(Ordering::Relaxed);
                let cons = vt.consumed.load(Ordering::Relaxed);
                if open || exp == 0 || cons < exp {
                    vt.min_wm.store(0, Ordering::Relaxed);
                    vt.empty_clip.fetch_add(1, Ordering::Relaxed);
                } else {
                    vt.empty_tail.fetch_add(1, Ordering::Relaxed);
                }
            }
            return None;
        }
        let b = data[(r as usize) & VOICE_TX_MASK].load(Ordering::Relaxed);
        let next_r = r.wrapping_add(1) & W_MASK;
        vt.r.store(next_r, Ordering::Release);
        if active {
            let open = (vt.arm_flags.load(Ordering::Relaxed) & 1) != 0;
            let exp = vt.expected_n.load(Ordering::Relaxed);
            let accepted = w.wrapping_sub(vt.run_w0.load(Ordering::Relaxed)) & W_MASK;
            if open || exp == 0 || accepted < exp {
                let rem = (w.wrapping_sub(next_r) & W_MASK).min(VOICE_TX_MASK as u32) as u16;
                if rem < vt.min_wm.load(Ordering::Relaxed) {
                    vt.min_wm.store(rem, Ordering::Relaxed);
                }
            }
            vt.consumed.fetch_add(1, Ordering::Relaxed);
            let h = (vt.fnv32.load(Ordering::Relaxed) ^ b as u32).wrapping_mul(FNV1A_PRIME);
            vt.fnv32.store(h, Ordering::Relaxed);
        }
        Some(b)
    })
}

/// Freeze the completed/aborted run snapshot immediately after `TMR5` stops (before `BkRun` is discarded).
/// `abort_reason`: 1=host_abort, 2=timeout (max_ms or sequencer TX timeout), 3=other_halt, 4=arm_cancelled,
/// 5=queue_full, 6=sequencer_duty_hot, 7=sequencer_low_battery.
/// Preserves genuine timeout/duty/battery/halt/cancel/queue-full independently of completion.
pub fn voice_tx_consumer_freeze(missed_ticks: u32, abort_reason: u8) {
    voice_tx_consumer_freeze_inner(missed_ticks, abort_reason, false);
}

/// Single-owner shutdown finalizer used by both Radio `afsk_bk_halt_mode` and host tests:
/// atomically bumps `w_gen` generation (closing the commit boundary against any late UI push),
/// folds any uncommitted `pending_rej`, clears residual ring bytes into `discarded`, and publishes
/// one coherent seqlock snapshot.
#[inline(always)]
pub fn voice_tx_finish_and_clear(missed_ticks: u32, abort_reason: u8) {
    voice_tx_consumer_freeze_inner(missed_ticks, abort_reason, true);
}

#[inline(always)]
fn voice_tx_consumer_freeze_inner(missed_ticks: u32, abort_reason: u8, clear_ring: bool) {
    let release_pool = with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        if st == 0 || st == 3 {
            if clear_ring {
                let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
                vt.r.swap(w, Ordering::AcqRel);
            }
            clear_ring
        } else {
            // Close the run generation atomically against any concurrent producer commit.
            // Adding `1 << GEN_SHIFT` wraps cleanly inside bits 21..32 without touching bits 0..20.
            let wg = vt.w_gen.fetch_add(1 << GEN_SHIFT, Ordering::AcqRel);
            let w = wg & W_MASK;
            let r = if clear_ring {
                vt.r.swap(w, Ordering::AcqRel);
                w
            } else {
                vt.r.load(Ordering::Acquire) & W_MASK
            };
            if st == 4 || st == 7 || st == 8 {
                vt.state.store(if vt.frozen_seq.load(Ordering::Acquire) >= 2 { 3 } else { 0 }, Ordering::Release);
                clear_ring || w == r
            } else {
                let slot = ((wg >> REJ_SLOT_SHIFT) & 1) as usize;
                let accepted = w.wrapping_sub(vt.run_w0.load(Ordering::Relaxed)) & W_MASK;
                let rejected = vt.rej_total[slot].load(Ordering::Acquire);
                let rem = w.wrapping_sub(r) & W_MASK;
                let consumed = vt.consumed.load(Ordering::Relaxed);
                let discarded = accepted.saturating_sub(consumed).saturating_sub(rem);
                let expected = vt.expected_n.load(Ordering::Relaxed);
                let open = (vt.arm_flags.load(Ordering::Relaxed) & 1) != 0;
                let truncated = !open && expected > 0 && consumed < expected;
                let clean_done = !open && expected > 0 && consumed == expected && rem == 0 && discarded == 0;
                let eff_abort = if abort_reason == 1 {
                    let pend = vt.pending_abort_reason.load(Ordering::Relaxed);
                    if pend != 0 { pend } else { 1 }
                } else {
                    abort_reason
                };
                let reason = if eff_abort == 1 && clean_done { 0 } else { eff_abort };

                let s = vt.frozen_seq.load(Ordering::Relaxed);
                let odd = (s.wrapping_add(1)) | 1;
                vt.frozen_seq.store(odd, Ordering::Release);

                let mut i = 0usize;
                while i < 4 {
                    let d0 = vt.cur_errs[i * 2].load(Ordering::Relaxed).wrapping_sub(vt.base_errs[i * 2].load(Ordering::Relaxed)).min(0xFFFF);
                    let d1 = vt.cur_errs[i * 2 + 1].load(Ordering::Relaxed).wrapping_sub(vt.base_errs[i * 2 + 1].load(Ordering::Relaxed)).min(0xFFFF);
                    vt.frozen_words[15 + i].store(d0 | (d1 << 16), Ordering::Relaxed);
                    i += 1;
                }
                let drop_or_mark = (vt.frozen_words[16].load(Ordering::Relaxed) >> 16) != 0
                    || (vt.frozen_words[17].load(Ordering::Relaxed) & 0xFFFF) != 0;
                let mut flags: u8 = 1;
                if truncated { flags |= 1 << 1; }
                if open { flags |= 1 << 2; }
                if vt.lz_faulted.load(Ordering::Relaxed) { flags |= 1 << 3; }
                if drop_or_mark { flags |= 1 << 4; }
                let min_wm = vt.min_wm.load(Ordering::Relaxed);
                let min_wm = if min_wm == u16::MAX { 0 } else { min_wm as u32 };

                vt.frozen_words[0].store((VOICE_DIAG_VER as u32) | ((flags as u32) << 8) | ((reason as u32) << 16), Ordering::Relaxed);
                vt.frozen_words[1].store(vt.run_id.load(Ordering::Relaxed), Ordering::Relaxed);
                vt.frozen_words[2].store(expected, Ordering::Relaxed);
                vt.frozen_words[3].store(accepted.wrapping_add(rejected), Ordering::Relaxed);
                vt.frozen_words[4].store(accepted, Ordering::Relaxed);
                vt.frozen_words[5].store(rejected, Ordering::Relaxed);
                vt.frozen_words[6].store(consumed, Ordering::Relaxed);
                vt.frozen_words[7].store(rem, Ordering::Relaxed);
                vt.frozen_words[8].store(discarded, Ordering::Relaxed);
                vt.frozen_words[9].store(vt.empty_clip.load(Ordering::Relaxed), Ordering::Relaxed);
                vt.frozen_words[10].store(vt.empty_tail.load(Ordering::Relaxed), Ordering::Relaxed);
                vt.frozen_words[11].store(missed_ticks, Ordering::Relaxed);
                vt.frozen_words[12].store(vt.fnv32.load(Ordering::Relaxed), Ordering::Relaxed);
                vt.frozen_words[13].store(min_wm | ((vt.max_wm.load(Ordering::Relaxed) as u32) << 16), Ordering::Relaxed);
                vt.frozen_words[14].store((vt.max_gap_ms.load(Ordering::Relaxed) as u32) | ((vt.seq_gaps.load(Ordering::Relaxed) as u32) << 16), Ordering::Relaxed);

                vt.frozen_seq.store(odd.wrapping_add(1), Ordering::Release);
                vt.pending_abort_reason.store(0, Ordering::Relaxed);
                vt.state.store(3, Ordering::Release);
                clear_ring || rem == 0
            }
        }
    });
    if release_pool {
        #[cfg(feature = "hiram-exp")]
        with_pool_owner!(|owner| {
            ferrite_core::lab::pool_release_voice_on(owner);
        });
    }
}

/// Read the latest frozen post-unkey diagnostic snapshot (76 bytes LE) coherently via seqlock.
pub fn voice_tx_diag_read(dst: &mut [u8; VOICE_DIAG_BYTES]) {
    with_vt!(|vt, _d| {
        for _ in 0..8 {
            let s1 = vt.frozen_seq.load(Ordering::Acquire);
            if s1 == 0 {
                dst.fill(0);
                dst[0] = VOICE_DIAG_VER;
                return;
            }
            if (s1 & 1) != 0 {
                continue;
            }
            let mut tmp = [0u32; 19];
            for i in 0..19 {
                tmp[i] = vt.frozen_words[i].load(Ordering::Relaxed);
            }
            let s2 = vt.frozen_seq.load(Ordering::Acquire);
            if s1 == s2 {
                if vt.lz_faulted.load(Ordering::Relaxed) {
                    tmp[0] |= 1 << 11; // flags bit 3
                }
                for (i, &w) in tmp.iter().enumerate() {
                    dst[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
                }
                return;
            }
        }
        dst.fill(0);
        dst[0] = VOICE_DIAG_VER;
    });
}

/// Non-mutating zero-buffer wire validation in `ferrite-app` (placed in `.slow_text`, 0 B fast flash):
/// returns `Ok((ty, seq, first_payload_byte))` or `Err(FrameError)` if COBS decode, body length, or CRC-16 fails.
pub(super) fn check_wire(wire: &[u8]) -> Result<(u8, u8, Option<u8>), wire::FrameError> {
    let mut i = 0usize;
    let mut out_n = 0usize;
    let mut ty = 0u8;
    let mut seq = 0u8;
    let mut p0 = 0u8;
    let mut crc = 0xFFFFu16;
    let mut tail = [0u8; 2];
    let mut push_byte = |b: u8| {
        if out_n == 0 {
            ty = b;
        } else if out_n == 1 {
            seq = b;
        } else if out_n == 2 {
            p0 = b;
        }
        if out_n >= 2 {
            let d = tail[0];
            crc ^= (d as u16) << 8;
            for _ in 0..8 {
                crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
            }
            tail[0] = tail[1];
            tail[1] = b;
        } else {
            tail[out_n] = b;
        }
        out_n += 1;
    };
    while i < wire.len() {
        let code = wire[i] as usize;
        if code == 0 || i + code > wire.len() {
            return Err(wire::FrameError { ty, seq });
        }
        for &b in &wire[i + 1..i + code] {
            if b == 0 {
                return Err(wire::FrameError { ty, seq });
            }
            push_byte(b);
        }
        i += code;
        if code < 0xFF && i < wire.len() {
            push_byte(0);
        }
    }
    let echo = wire::FrameError { ty, seq };
    if !(4..=MAX_BODY).contains(&out_n) {
        return Err(echo);
    }
    let want = u16::from_le_bytes(tail);
    if crc != want {
        return Err(echo);
    }
    Ok((ty, seq, (out_n > 4).then_some(p0)))
}

/// `PHASED_IQ` (`0x67`) subcommand `[14]` (`FT8_CTL`): direct low-latency FT8 control for Web Remote
/// (`0=set_tx_hz`, `1=qrm_dodge`, `2=set_parity`, `3=start_free_text`, `4=answer_row`, `5=inject`,
///  `6=set_activity`, `7=seed_hash`).
#[inline(never)]
pub(super) fn ft8_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
    let Some(h) = app.rad950_host_mut() else {
        return Status::BadArg;
    };
    if !h.ft8_mode {
        return Status::BadArg;
    }
    match op {
        0 if rest.len() >= 2 => {
            let hz = u16::from_le_bytes([rest[0], rest[1]])
                .clamp(crate::ft8::FT8_MIN_HZ, crate::ft8::FT8_MAX_HZ);
            h.ft8.tx_audio_hz = hz;
            if h.ft8.activity == crate::ft8::Ft8Activity::Hound
                && !h.ft8.hound_qsy_active
                && hz >= crate::ft8::HOUND_MIN_CALL_HZ
            {
                h.ft8.hound_call_hz = hz;
            }
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        1 => {
            let hz = h.ft8.pick_clear_tx_hz();
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        2 if !rest.is_empty() => {
            h.ft8.tx_parity = rest[0] & 1;
            o.put(&[h.ft8.tx_parity]);
            app.redraw_all();
            Status::Ok
        }
        3 if !rest.is_empty() => {
            if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                return Status::Refused;
            }
            let cur = h.utc_sec / 15;
            if !h.ft8.start_free_text(rest, cur) {
                return Status::BadArg;
            }
            app.redraw_all();
            Status::Ok
        }
        4 if !rest.is_empty() => {
            if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                return Status::Refused;
            }
            let idx = rest[0] as usize;
            if idx >= h.ft8.row_count as usize || !h.ft8.answer_row(idx) {
                return Status::BadArg;
            }
            h.saved_ack = false;
            app.redraw_all();
            Status::Ok
        }
        // op=5: Browser FT8+ assist / universal Reply: [flags, snr_i8, hz_lo, hz_hi, payload[10]]
        // flags bit 0 = slot_parity (0=even, 1=odd), bit 1 = answer_now, bit 2 = only_if_idle
        5 if rest.len() >= 14 => {
            let flags = rest[0];
            let par = flags & 1;
            let only_if_idle = (flags & 4) != 0;
            let answer_now = (flags & 2) != 0
                && (!only_if_idle || (h.ft8.stage == crate::ft8::Ft8Stage::Idle && !h.tx_in_flight));
            if answer_now && !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                return Status::Refused;
            }
            let snr_db = rest[1] as i8;
            let audio_hz = u16::from_le_bytes([rest[2], rest[3]]);
            let mut payload = [0u8; 10];
            payload.copy_from_slice(&rest[4..14]);
            let base_slot = if h.utc_sec >= 15 { h.utc_sec / 15 } else if h.ft8.last_slot != u32::MAX { h.ft8.last_slot } else { 0 };
            let rx_slot = if (base_slot & 1) as u8 == par { base_slot } else { base_slot.wrapping_sub(1) };
            let d = ferrite_core::uft8::Decoded { payload, audio_hz, dt_ds: 0, snr_db };
            if !h.on_ft8_rx_ext(d, rx_slot, answer_now) {
                return Status::BadArg;
            }
            o.put(&[h.ft8.stage as u8, h.ft8.tx_parity]);
            app.redraw_all();
            Status::Ok
        }
        // op=6: set operating activity [act_u8, p0?, p1?, p2?, ru_off_khz?]
        6 if !rest.is_empty() => {
            let prev_dial = h.active_dial();
            let act = crate::ft8::Ft8Activity::from_u8(rest[0]);
            h.ft8.set_activity(act);
            if act == crate::ft8::Ft8Activity::FieldDay && rest.len() >= 4 {
                h.ft8.set_field_day(rest[1], rest[2], rest[3]);
            } else if act == crate::ft8::Ft8Activity::RttyRu && rest.len() >= 4 {
                let ser = u16::from_le_bytes([rest[2], rest[3]]);
                h.ft8.set_rtty_ru(rest[1], ser);
                if rest.len() >= 5 {
                    h.ft8.ru_dial_off_khz = rest[4].min(20);
                }
            }
            let new_dial = h.active_dial();
            let hz_b = h.ft8.tx_audio_hz.to_le_bytes();
            o.put(&[h.ft8.activity as u8, hz_b[0], hz_b[1]]);
            if new_dial != prev_dial {
                app.rad950_retune();
            }
            app.redraw_all();
            Status::Ok
        }
        // op=7: seed callsign into MCU FT8 hash cache (UTF-8 callsign up to 11 B)
        7 if !rest.is_empty() => {
            let take = rest.len().min(11);
            h.ft8.seed_hash(&rest[..take]);
            Status::Ok
        }
        // op=8: set Semi-Auto needed-station hunter [mode_u8 (0..=3), dur_min_lo?, dur_min_hi?]
        8 if !rest.is_empty() => {
            let mode = crate::rad950::AutoAnswer::from_u8(rest[0]);
            let dur_min = if rest.len() >= 3 {
                u16::from_le_bytes([rest[1], rest[2]])
            } else {
                60
            };
            h.set_auto_answer(mode, dur_min);
            let rem_b = h.auto_rem_s.to_le_bytes();
            o.put(&[h.auto_answer as u8, rem_b[0], rem_b[1]]);
            app.redraw_all();
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[15]` (`WSPR_CTL`): direct low-latency WSPR-2 control for Web Remote
/// (`0=set_tx_hz`, `1=dodge_qrm`, `2=set_duty`, `3=set_dbm`, `4=set_beacon`).
#[inline(never)]
pub(super) fn wspr_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
    let Some(h) = app.rad950_host_mut() else {
        return Status::BadArg;
    };
    if !h.wspr_mode {
        return Status::BadArg;
    }
    match op {
        0 if rest.len() >= 2 => {
            let hz = u16::from_le_bytes([rest[0], rest[1]]).clamp(1_420, 1_580);
            h.wspr.tx_audio_hz = hz;
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        1 => {
            let hz = h.wspr.pick_clear_tx_hz();
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        2 if !rest.is_empty() => {
            use crate::wspr::WsprDuty;
            h.wspr.duty = match rest[0] % 4 {
                0 => WsprDuty::Pct20,
                1 => WsprDuty::Pct33,
                2 => WsprDuty::Pct50,
                _ => WsprDuty::Pct100,
            };
            o.put(&[rest[0] % 4]);
            app.redraw_all();
            Status::Ok
        }
        3 if !rest.is_empty() => {
            let idx = (rest[0] as usize).min(crate::wspr::WSPR_DBM_STEPS.len() - 1);
            let dbm = crate::wspr::WSPR_DBM_STEPS[idx];
            h.wspr.tx_dbm = dbm;
            o.put(&[dbm]);
            app.redraw_all();
            Status::Ok
        }
        4 if !rest.is_empty() => {
            if rest[0] != 0 {
                if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                    return Status::Refused;
                }
                h.wspr.start_beacon();
            } else {
                h.wspr.stop();
                app.out.push(ferrite_core::msg::RadioCmd::Rad950Abort);
            }
            o.put(&[app.rad950_host().is_some_and(|x| x.wspr.beacon_on) as u8]);
            app.redraw_all();
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[16]` (`SCAT_CTL`): direct low-latency Scatter MS control for Web Remote
/// (`0=set_sub`, `1=set_band`, `2=set_parity`, `3=set_armed`).
#[inline(never)]
pub(super) fn scatter_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
    let Some(h) = app.rad950_host_mut() else {
        return Status::BadArg;
    };
    if !h.scatter_mode {
        return Status::BadArg;
    }
    match op {
        0 if !rest.is_empty() => {
            let sub = rest[0] % 7;
            h.stop_scatter_tx();
            h.scatter_sub = sub;
            h.ft8.row_count = 0;
            h.scatter_last_slot = u32::MAX;
            h.scatter_reset_due = true;
            o.put(&[sub]);
            app.redraw_all();
            Status::Ok
        }
        1 if !rest.is_empty() => {
            let idx = rest[0] % (crate::rad950::SCATTER_DIALS.len() as u8);
            h.stop_scatter_tx();
            h.scatter_dial_idx = idx;
            h.ft8.row_count = 0;
            h.scatter_reset_due = true;
            app.rad950_retune();
            o.put(&[idx]);
            app.redraw_all();
            Status::Ok
        }
        2 if !rest.is_empty() => {
            h.scatter_tx_odd = rest[0] != 0;
            o.put(&[h.scatter_tx_odd as u8]);
            app.redraw_all();
            Status::Ok
        }
        3 if !rest.is_empty() => {
            if rest[0] != 0 {
                if h.utc_ready() {
                    h.scatter_tx_armed = true;
                } else if !h.tx_in_flight {
                    h.start_scatter_tx();
                }
            } else {
                h.stop_scatter_tx();
                app.out.push(ferrite_core::msg::RadioCmd::Rad950Abort);
            }
            o.put(&[app.rad950_host().is_some_and(|x| x.scatter_tx_armed) as u8]);
            app.redraw_all();
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[17]` (`SAT_CTL`): direct low-latency Satellites control for Web Remote
/// (`0=open_pass`, `1=set_tp`, `2=set_trim`, `3=set_prefs`, `4=set_alarm`, `5=set_min_el`, `6=set_ptt`).
#[inline(never)]
pub(super) fn sat_remote_ctl(app: &mut App, may_tx: bool, op: u8, rest: &[u8], o: &mut Out) -> Status {
    let crate::Screen::Sat(cur_scr) = app.screen else {
        return Status::BadArg;
    };
    match op {
        0 if !rest.is_empty() => {
            let Some(p) = crate::screens::sat::shown_all_nth(app, rest[0] as usize) else {
                return Status::NotFound;
            };
            app.sat.cur = Some(p);
            app.screen = crate::Screen::Sat(crate::screens::sat::SatScr::pass_of(&p));
            if let Some(now) = app.sat_now() {
                app.sat_retune(now, true);
            }
            o.put(&[p.sat]);
            app.redraw_all();
            Status::Ok
        }
        1 if !rest.is_empty() => {
            let Some((p, sat, _, mut pr)) = app.sat_cur() else {
                return Status::BadArg;
            };
            let idx = rest[0];
            if idx >= sat.ntp {
                return Status::BadArg;
            }
            pr.tp = idx;
            crate::screens::sat::set_prefs(app, p.sat, pr);
            o.put(&[pr.tp]);
            app.redraw_all();
            Status::Ok
        }
        2 if rest.len() >= 2 => {
            let Some((p, _, t, mut pr)) = app.sat_cur() else {
                return Status::BadArg;
            };
            let lim = if t.kind == ferrite_core::sat::Kind::Linear { 5000i16 } else { 500i16 };
            pr.trim = i16::from_le_bytes([rest[0], rest[1]]).clamp(-lim, lim);
            crate::screens::sat::set_prefs(app, p.sat, pr);
            app.sat_comp_mark_dirty();
            o.put(&pr.trim.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        3 if rest.len() >= 2 => {
            let Some((p, _, _, mut pr)) = app.sat_cur() else {
                return Status::BadArg;
            };
            let flags = rest[0];
            let pwr = rest[1];
            if flags & 0x01 != 0 {
                pr.hd = (flags & 0x10) != 0;
            }
            if flags & 0x02 != 0 {
                pr.uhf_only = (flags & 0x20) != 0;
            }
            if pwr <= 2 {
                pr.power = pwr;
            }
            crate::screens::sat::set_prefs(app, p.sat, pr);
            o.put(&[pr.hd as u8, pr.uhf_only as u8, pr.power]);
            app.redraw_all();
            Status::Ok
        }
        4 if !rest.is_empty() => {
            let Some((p, _, _, _)) = app.sat_cur() else {
                return Status::BadArg;
            };
            let idx = rest[0].min((crate::sat::LEADS.len() - 1) as u8);
            app.sat_set_alarm(p, idx);
            o.put(&[crate::sat::LEADS[idx as usize]]);
            app.redraw_all();
            Status::Ok
        }
        5 if !rest.is_empty() => {
            let idx = rest[0].min((crate::settings::SAT_MIN_EL.len() - 1) as u8);
            app.set.sat_min_el = idx;
            o.put(&[app.min_el()]);
            app.redraw_all();
            Status::Ok
        }
        6 if !rest.is_empty() => {
            if !may_tx {
                return Status::Refused;
            }
            let on = rest[0] != 0;
            if on {
                if app.sat_cur().is_none() {
                    return Status::BadArg;
                }
                app.sat_ptt();
                if app.radio.keyed == Some(crate::sat::SAT_SLOT) {
                    app.screen = crate::Screen::Sat(crate::screens::sat::SatScr { page: cur_scr.page | 0x80, ..cur_scr });
                }
            } else {
                app.ptt_released();
                app.screen = crate::Screen::Sat(crate::screens::sat::SatScr { page: cur_scr.page & !0x80, ..cur_scr });
            }
            o.put(&[(app.radio.keyed == Some(crate::sat::SAT_SLOT)) as u8]);
            app.redraw_all();
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[18, idx]` (`BAND_JUMP`): instant 1-packet band jump across
/// SSB (`rtssb`), CW (`rtcw`), WSPR, FT8, JS8Call, and Scatter — avoids multi-key stepping latency
/// and intermediate-band flicker during Web Remote QSY. Returns new frequency in Hz (`u32 LE`).
#[inline(never)]
pub(super) fn band_jump_ctl(app: &mut App, idx: u8, o: &mut Out) -> Status {
    match app.screen {
        crate::Screen::Rtssb(_) => {
            let n = crate::rtssb::SSB_BANDS.len() as u8;
            if idx >= n {
                return Status::BadArg;
            }
            if idx != app.rtssb.band_idx {
                app.rtssb.set_band(idx);
                app.rtcw.clear_wf();
                app.rtssb_retune();
            }
            let hz = app.rtssb.freq10.saturating_mul(10);
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        crate::Screen::Rtcw(_) => {
            let n = ferrite_core::urtcw::CW_BANDS.len() as u8;
            if idx >= n {
                return Status::BadArg;
            }
            if idx != app.rtcw.vfo.band_idx {
                app.rtcw.vfo.set_band(idx);
                app.rtcw.clear_skim();
                app.rtcw_retune();
            }
            let hz = app.rtcw.vfo.tx_freq10.saturating_mul(10);
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        crate::Screen::Rad950(_) => {
            let Some(h) = app.rad950_host_mut() else {
                return Status::BadArg;
            };
            if h.wspr_mode {
                let n = crate::wspr::WSPR_DIALS.len() as u8;
                if idx >= n {
                    return Status::BadArg;
                }
                h.wspr.stop();
                h.wspr.dial_idx = idx;
                h.wspr.row_count = 0;
                h.wspr.last_slot = u32::MAX;
                h.wspr.finish_sent_slot = u32::MAX;
            } else if h.scatter_mode {
                let n = crate::rad950::SCATTER_DIALS.len() as u8;
                if idx >= n {
                    return Status::BadArg;
                }
                h.stop_scatter_tx();
                h.scatter_dial_idx = idx;
                h.ft8.row_count = 0;
                h.scatter_reset_due = true;
            } else if h.ft8_mode {
                let n = crate::ft8::FT8_DIALS.len() as u8;
                if idx >= n {
                    return Status::BadArg;
                }
                h.ft8.stop();
                h.ft8.dial_idx = idx;
                h.ft8.row_count = 0;
                h.ft8.last_slot = u32::MAX;
                h.ft8.finish_sent_slot = u32::MAX;
            } else {
                return Status::BadArg;
            }
            let hz = h.active_dial().saturating_mul(10);
            app.rad950_retune();
            o.put(&hz.to_le_bytes());
            app.redraw_all();
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[19, op, ...]` (`SYNC_CTL`): direct clock & slot-sync control
/// (`0` = stop WWV, `1, preset` = start/tune WWV/CHU shortwave minute-marker sync,
/// `2` = apply WWV carrier freq cal, `3` = switch to off-grid OTA channel-listening slot sync).
#[inline(never)]
pub(super) fn sync_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
    match op {
        0 => {
            if let Some(h) = app.rad950_host_mut() {
                if h.wwv_active {
                    h.wwv_active = false;
                    h.wwv_gen = h.wwv_gen.wrapping_add(1);
                    h.wwv_status = None;
                    app.rad950_retune();
                }
            }
            if matches!(app.screen, crate::Screen::Rad950(s) if s.page == crate::screens::rad950::PAGE_WWV_SYNC) {
                app.screen = crate::Screen::Rad950(crate::screens::rad950::Rad950Scr::OPERATE);
            }
            app.redraw_all();
            o.put(&[0]);
            Status::Ok
        }
        1 => {
            let preset = rest.first().copied().unwrap_or(0);
            let n_presets = ferrite_core::wwv::WWV_PRESETS.len() as u8;
            let idx = preset % n_presets;
            let Some(h) = app.rad950_host_mut() else {
                return Status::Invalid;
            };
            h.wwv_preset = idx;
            h.wwv_active = true;
            h.wwv_anchor_tick = 0;
            h.wwv_gen = h.wwv_gen.wrapping_add(1);
            h.wwv_status = None;
            app.rad950_retune();
            if matches!(app.screen, crate::Screen::Rad950(_)) {
                app.screen = crate::Screen::Rad950(crate::screens::rad950::Rad950Scr {
                    page: crate::screens::rad950::PAGE_WWV_SYNC,
                    ..crate::screens::rad950::Rad950Scr::OPERATE
                });
            }
            app.redraw_all();
            o.put(&[idx]);
            Status::Ok
        }
        2 => {
            let Some(h) = app.rad950_host_mut() else {
                return Status::Invalid;
            };
            if let Some(ppm) = h.apply_wwv_freq_cal() {
                h.wwv_status = None;
                app.rad950_retune();
                app.redraw_all();
                o.put(&[1, ppm as u8]);
            } else {
                o.put(&[0, 0]);
            }
            Status::Ok
        }
        3 => {
            app.clear_clock_link();
            if let Some(h) = app.rad950_host_mut() {
                let was_wwv = h.wwv_active;
                h.wwv_active = false;
                h.wwv_anchor_tick = 0;
                h.wwv_status = None;
                h.ota_sync.reset_search();
                h.set_notice(b"OTA sync listening...");
                if was_wwv {
                    app.rad950_retune();
                }
            }
            if matches!(app.screen, crate::Screen::Rad950(s) if s.page == crate::screens::rad950::PAGE_WWV_SYNC) {
                app.screen = crate::Screen::Rad950(crate::screens::rad950::Rad950Scr::OPERATE);
            }
            app.redraw_all();
            o.put(&[1]);
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[20, pwr]` (`RAD950_TX_PWR`): instant 1-packet TX power
/// control (`0` = Low / 1 W, `1` = Mid / 2.5 W, `2` = High / 5 W) for FT8, JS8Call, WSPR,
/// and Scatter UTC-Sync Sequencer without menu flicker.
#[inline(never)]
pub(super) fn rad950_tx_pwr_ctl(app: &mut App, pwr: u8, o: &mut Out) -> Status {
    let val = if pwr == 0x80 { 0x80 } else { pwr.min(2) };
    {
        let Some(h) = app.rad950_host_mut() else {
            return Status::Invalid;
        };
        h.profile.tx_power = val;
        #[cfg(feature = "hiram-exp")]
        {
            h.chat.station_card.pwr_dbm = match val {
                0x80 => 0,
                0 => 30, // 1 W
                1 => 34, // 2.5 W
                _ => 37, // 5 W
            };
        }
    }
    if val == 0x80 {
        app.rtcw.tx_power = 0x80;
    } else if app.rtcw.tx_power == 0x80 {
        app.rtcw.tx_power = val;
    }
    app.redraw_all();
    o.put(&[val]);
    Status::Ok
}

/// `PHASED_IQ` (`0x67`) subcommand `[21, bw]` (`RAD950_RX_BW`): instant 1-packet SI4732 hardware
/// roofing filter switch (`0 = 2.2 kHz`, `1 = 3.0 kHz`, `2 = 4.0 kHz`) for FT8, JS8Call, WSPR,
/// and Scatter without patch reload or menu flicker.
#[inline(never)]
pub(super) fn rad950_rx_bw_ctl(app: &mut App, bw: u8, o: &mut Out) -> Status {
    let clamped = bw.min(2);
    let Some(h) = app.rad950_host_mut() else {
        return Status::Invalid;
    };
    h.aux_pwr = (h.aux_pwr & !0x0C) | ((clamped & 0x03) << 2);
    app.out.push(ferrite_core::msg::RadioCmd::Rad950Bw(clamped));
    app.redraw_all();
    o.put(&[clamped]);
    Status::Ok
}

/// `PHASED_IQ` (`0x67`) subcommand `[4]` (`GET_PNT`): 18-byte 3D PNT fix with decimeter altitude and HDOP.
pub(super) fn phased_pnt(app: &App, fix: Option<crate::data::Fix>, alt_dm: Option<i32>, o: &mut Out) -> Status {
    let (kind, sats_used, hdop_x10, pos, alt, age) = match fix {
        Some(f) if f.phone => (4u8, f.used, f.hdop_x10, f.pos, alt_dm.unwrap_or(i32::MIN), f.age_s),
        Some(f) if f.age_s != crate::gpsdata::FIXED_AGE => (
            if f.three_d { 3u8 } else { 2u8 },
            f.used,
            f.hdop_x10,
            f.pos,
            if f.three_d { alt_dm.unwrap_or(f.alt_m.saturating_mul(10)) } else { i32::MIN },
            f.age_s,
        ),
        _ => (
            0u8,
            0u8,
            0u16,
            if app.set.fixed_on { app.set.fixed } else { crate::data::Pos { lat: 0, lon: 0 } },
            i32::MIN,
            0xFFFFu16,
        ),
    };
    o.put(&[kind, sats_used]);
    o.put(&hdop_x10.to_le_bytes());
    o.put(&pos.lat.to_le_bytes());
    o.put(&pos.lon.to_le_bytes());
    o.put(&alt.to_le_bytes());
    o.put(&age.to_le_bytes());
    Status::Ok
}

/// `PHASED_IQ` (`0x67`) subcommand `[24, op, ...]` (`HIRAM_LAB`): USB Instrument API for Hiram Lab v1.
/// All operations enforce `DAC2 = 0 V` flea-power hardware safety inside `radio::lab_hiram`.
/// - `op = 0`: read 46-byte summary (`LabSummary::encode()` + `reg13_last: u16 LE`)
/// - `op = 1`: start `RfGen` (`[tx_chip, mode, freq(u32), param_u32(u32), mod_hz(u16), dev_word(u16), reg36(u16)]`)
/// - `op = 2`: start `Sweep` (`[tx_chip, harm, agc_idx, reg7d_hi, count, start_freq(u32), step_10hz(u32), reg36(u16)]`)
/// - `op = 3`: start `ModScope` (`[tx_chip, src, agc_idx, reg7d_hi, exp_flag, freq(u32), mod_hz(u16), dev_word(u16), reg36(u16)]`)
/// - `op = 4`: read sweep points `[start_idx, n]` -> up to 32 points x 6 B (`f1, h2, r13` u16 LE)
/// - `op = 5`: read ModScope PCM `[pass, start_idx, n]` -> up to 96 samples x 2 B (`i16` LE)
/// - `op = 6`: stop active Lab generator
/// - `op = 7`: start `RxDiag` (`[tx_chip, freq(u32), reg36(u16)]`)
#[cfg(feature = "hiram-exp")]
#[inline(never)]
pub(super) fn hiram_lab_ctl(app: &mut App, allowed: bool, op: u8, rest: &[u8], o: &mut Out) -> Status {
    use ferrite_core::lab::{
        read_pcm, read_summary, read_sweep_pt, LabKind, LabReq, LAB_PCM_LEN, LAB_SWEEP_MAX,
    };
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);

    match op {
        0 => {
            let s = read_summary();
            o.put(&s.encode());
            o.put(&s.reg13_last.to_le_bytes());
            Status::Ok
        }
        4 => {
            if rest.len() < 2 {
                return Status::BadArg;
            }
            if lab_pool_owner() != ferrite_core::lab::POOL_LAB_HOLDING {
                return Status::Busy;
            }
            let start = rest[0] as usize;
            let n = (rest[1] as usize).min(32);
            let end = (start + n).min(LAB_SWEEP_MAX);
            for i in start..end {
                let (f1, h2, r13) = read_sweep_pt(i);
                o.put(&f1.to_le_bytes());
                o.put(&h2.to_le_bytes());
                o.put(&r13.to_le_bytes());
            }
            Status::Ok
        }
        5 => {
            if rest.len() < 3 {
                return Status::BadArg;
            }
            if lab_pool_owner() != ferrite_core::lab::POOL_LAB_HOLDING {
                return Status::Busy;
            }
            let pass = rest[0];
            let start = rest[1] as usize;
            let n = (rest[2] as usize).min(96);
            let end = (start + n).min(LAB_PCM_LEN);
            for i in start..end {
                o.put(&read_pcm(pass, i).to_le_bytes());
            }
            Status::Ok
        }
        1 => {
            if !allowed {
                return Status::Refused;
            }
            if rest.len() < 16 {
                return Status::BadArg;
            }
            let gen = app.lab_run(LabReq {
                kind: LabKind::RfGen as u8,
                tx_chip: rest[0],
                mode: rest[1],
                freq: u32_at(rest, 2),
                param_u32: u32_at(rest, 6),
                mod_hz: u16_at(rest, 10),
                dev_word: u16_at(rest, 12),
                reg36: u16_at(rest, 14),
                agc_idx: 0,
                reg7d_hi: 0xFF,
                count: 0,
            });
            if gen == 0 {
                return Status::Busy;
            }
            o.put(&[gen]);
            Status::Ok
        }
        2 => {
            if !allowed {
                return Status::Refused;
            }
            if rest.len() < 15 {
                return Status::BadArg;
            }
            let gen = app.lab_run(LabReq {
                kind: LabKind::Sweep as u8,
                tx_chip: rest[0],
                mode: rest[1],
                agc_idx: rest[2],
                reg7d_hi: rest[3],
                count: rest[4],
                freq: u32_at(rest, 5),
                param_u32: u32_at(rest, 9),
                reg36: u16_at(rest, 13),
                mod_hz: 0,
                dev_word: 0,
            });
            if gen == 0 {
                return Status::Busy;
            }
            o.put(&[gen]);
            Status::Ok
        }
        3 => {
            if !allowed {
                return Status::Refused;
            }
            if rest.len() < 15 {
                return Status::BadArg;
            }
            let gen = app.lab_run(LabReq {
                kind: LabKind::ModScope as u8,
                tx_chip: rest[0],
                mode: rest[1],
                agc_idx: rest[2],
                reg7d_hi: rest[3],
                count: rest[4],
                freq: u32_at(rest, 5),
                mod_hz: u16_at(rest, 9),
                dev_word: u16_at(rest, 11),
                reg36: u16_at(rest, 13),
                param_u32: 0,
            });
            if gen == 0 {
                return Status::Busy;
            }
            o.put(&[gen]);
            Status::Ok
        }
        6 => {
            if !allowed {
                return Status::Refused;
            }
            app.lab_stop();
            o.put(&[1]);
            Status::Ok
        }
        7 => {
            if !allowed {
                return Status::Refused;
            }
            if rest.len() < 7 {
                return Status::BadArg;
            }
            let gen = app.lab_run(LabReq {
                kind: LabKind::RxDiag as u8,
                tx_chip: rest[0],
                freq: u32_at(rest, 1),
                reg36: u16_at(rest, 5),
                mode: 0,
                agc_idx: 0,
                reg7d_hi: 0xFF,
                count: 10,
                param_u32: 0,
                mod_hz: 0,
                dev_word: 0,
            });
            if gen == 0 {
                return Status::Busy;
            }
            o.put(&[gen]);
            Status::Ok
        }
        _ => Status::BadArg,
    }
}

#[inline(never)]
pub(super) fn aux_tune_ctl(app: &mut App, mode_ui: u8, hz: u32, o: &mut Out) -> Status {
    if !(1_800_000..=520_000_000).contains(&hz) {
        return Status::BadArg;
    }
    let Some(h) = app.rad950_host_mut() else {
        return Status::BadArg;
    };
    if mode_ui < 6 {
        h.aux_mode = mode_ui;
    }
    h.aux_custom_hz = hz;
    h.aux_rx_mode = true;
    h.clear_aux_rx();
    app.rad950_retune();
    app.redraw_all();
    o.put(&hz.to_le_bytes());
    Status::Ok
}

