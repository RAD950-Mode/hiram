//! The link protocol's radio side (manual chapter 29, LINK-1 – LINK-11, Appendix "Link protocol v1"): one
//! session per port, next to the App like the terminal ([`crate::term`]), so it reads and writes through the
//! same paths (channel writes queued for the store writer, zones and presets through [`crate::data::Op`]).
//! The wire format is `ferrite_core::link`.
//!
//! The caller feeds the port's bytes while [`Session::ready`], and polls: a whole frame is handled when the
//! answer has room on the port and the store has taken the last write, so nothing is dropped and the PC waits
//! for each answer (every frame is acknowledged). The cable is always trusted (LINK-7); on Bluetooth, while the
//! radio's PIN lock is on, nothing but `HELLO` and `AUTH` is answered until `AUTH` gives the PIN (LINK-30).

use crate::chan::{Channel, ChannelStore, MAX_CHANNELS, NO_ZONE};
use crate::data::{Op, RangePreset, ZoneCfg};
use crate::persist::{Persist, Sink as PSink, Source};
use crate::screens::link::LinkAnswer;
use crate::screens::pin::RemotePin;
use crate::settings::Settings;
use crate::slot::{SlotCfg, STEPS};
use crate::term::Sink;
use crate::App;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU8, Ordering};
use ferrite_core::freq::mhz;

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
static VOICE_TX_DATA: [AtomicU8; VOICE_TX_CAP] = [const { AtomicU8::new(0xFF) }; VOICE_TX_CAP];
#[cfg(not(test))]
static VT: VoiceTxState = VoiceTxState::new();
/// Monotonic auxiliary TX start generation (`0` = none staged yet; wraps skipping `0`).
#[cfg(not(test))]
pub static AUX_DIG_GEN: AtomicU32 = AtomicU32::new(0);
/// Exclusive transaction owner of `AUX_DIG_BUF` (`0` = free, `gen != 0` = reserved/active/closing).
/// Reserved atomically BEFORE replying `Status::Ok` on link starts or mutating `AUX_DIG_BUF` on local starts.
#[cfg(not(test))]
pub static AUX_DIG_OWNER_GEN: AtomicU32 = AtomicU32::new(0);
#[cfg(not(test))]
static AUX_DIG_RADIO_FULL: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
macro_rules! with_vt {
    (|$vt:ident, $data:ident| $body:block) => {{
        let $vt: &VoiceTxState = &VT;
        let $data: &[AtomicU8; VOICE_TX_CAP] = &VOICE_TX_DATA;
        let _ = $data;
        $body
    }};
}

#[cfg(test)]
std::thread_local! {
    static TEST_VOICE_TX_DATA: [AtomicU8; VOICE_TX_CAP] = const { [const { AtomicU8::new(0xFF) }; VOICE_TX_CAP] };
    static TEST_VT: VoiceTxState = const { VoiceTxState::new() };
    static TEST_PUSH_HOOK: core::cell::Cell<Option<fn(u8)>> = const { core::cell::Cell::new(None) };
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

fn voice_tx_note_plain_crc_err() {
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
fn voice_tx_note_link_seq(seq: u8) {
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
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
        let r = vt.r.swap(w, Ordering::AcqRel) & W_MASK;
        let cleared = w.wrapping_sub(r) & W_MASK;
        if cleared == 0 {
            return;
        }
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
    });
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
    with_vt!(|vt, _d| {
        let st = vt.state.load(Ordering::Acquire);
        if st == 0 || st == 3 {
            if clear_ring {
                let w = vt.w_gen.load(Ordering::Acquire) & W_MASK;
                vt.r.swap(w, Ordering::AcqRel);
            }
            return;
        }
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
            return;
        }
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
    });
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
use ferrite_core::link::{self as wire, msg, what, Ptt, Status, MAX_BODY, MAX_PAYLOAD, MAX_WIRE, PROTOCOL};

/// Non-mutating zero-buffer wire validation in `ferrite-app` (placed in `.slow_text`, 0 B fast flash):
/// returns `Ok((ty, seq, first_payload_byte))` or `Err(FrameError)` if COBS decode, body length, or CRC-16 fails.
fn check_wire(wire: &[u8]) -> Result<(u8, u8, Option<u8>), wire::FrameError> {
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
use crate::remote::RemoteEnd;
use crate::term::cmd::{self, Done, DumpPos, Line, List};
use ferrite_core::msg::LiveAll;
use crate::term::debug::{Job, Step};
use ferrite_core::msg::{DebugAns, DebugReq, Device};
use ferrite_core::VERSION;
use ferrite_ui::text::Buf;

/// The longest record a `WRITE` assembles: the settings alone (the store's 1 KB record adds the slots; a test checks
/// their real length against it).
pub const RECORD_MAX: usize = 512;
/// A port stays in link mode this long after its last frame (TERM-2), then the first bytes decide again.
pub const ACTIVE_MS: u32 = 10_000;
/// A write session with no frame for this long ends by itself (its progress screen closes).
pub const SESSION_MS: u32 = 5_000;

/// The way back to stock runs on this radio's Ferrite (`STOCK_RESTORE`, BACKUP-7): [`ferrite_core::model::LINK_STOCK_RESTORE`],
/// the RT-950 Pro's; the RM-08's goes through its restorer image (BACKUP-16). The constant itself outside the tests (a
/// macro, not a function, so the RT-950 Pro's check is gone before inlining is weighed: its image stays as it was); the
/// tests' rigs run the restore's paths on every radio ([`radio`]).
#[cfg(not(test))]
macro_rules! stock_restore {
    () => {
        ferrite_core::model::LINK_STOCK_RESTORE
    };
}
#[cfg(test)]
macro_rules! stock_restore {
    () => {
        radio::RESTORE.with(|c| c.get()).unwrap_or(ferrite_core::model::LINK_STOCK_RESTORE)
    };
}

/// Receive audio is offered (LINK-13.4): [`ferrite_core::model::LINK_AUDIO`], as `stock_restore!` for the tests.
#[cfg(not(test))]
macro_rules! link_audio {
    () => {
        ferrite_core::model::LINK_AUDIO
    };
}
#[cfg(test)]
macro_rules! link_audio {
    () => {
        radio::AUDIO.with(|c| c.get()).unwrap_or(ferrite_core::model::LINK_AUDIO)
    };
}

/// The tests' stand-in for the radio's link facts, per thread: the rigs take the RT-950's (the way back to stock and
/// receive audio), so those paths run on every radio's tests; a test of the radio's own refusals sets them back.
#[cfg(test)]
pub(crate) mod radio {
    use core::cell::Cell;
    std::thread_local! {
        pub static RESTORE: Cell<Option<bool>> = const { Cell::new(None) };
        pub static AUDIO: Cell<Option<bool>> = const { Cell::new(None) };
    }
    /// The way back to stock and receive audio as on the RT-950 Pro, whatever this build's radio.
    pub fn as_rt950() {
        RESTORE.with(|c| c.set(Some(true)));
        AUDIO.with(|c| c.set(Some(true)));
    }
    /// The bytes `HELLO`'s answer has after the lists generation: the model's id, on every radio but the RT-950 Pro,
    /// and on a flavoured build the model's id and its flavour, length-prefixed (LINK-35.3).
    pub const TAIL: usize = {
        let f = ferrite_ui::fonts::FLAVOUR.len();
        if f > 0 { 2 + f } else { (ferrite_core::model::MODEL.id != 1) as usize }
    };
    /// Back to this build's radio.
    pub fn own() {
        RESTORE.with(|c| c.set(None));
        AUDIO.with(|c| c.set(None));
    }
}

/// One port's link session.
pub struct Session {
    /// The frame being received (COBS bytes, no delimiter).
    rx: [u8; MAX_WIRE],
    rn: u16,
    /// A frame longer than any valid one: dropped at its delimiter.
    overflow: bool,
    /// A whole frame waits to be handled.
    have: bool,
    /// The cable is trusted (LINK-7); a Bluetooth session gave the radio's PIN (LINK-30).
    trusted: bool,
    /// Bluetooth at its unlocked rate (LINK-25.1): the events' rate cap is [`ferrite_core::link::event::RATE_BT_FAST`].
    pub(crate) fast: bool,
    pin_ok: bool,
    /// When the last valid frame arrived, and whether one has.
    last: u32,
    seen: bool,
    /// The record a `WRITE` is assembling: what, index, total length, bytes so far.
    asm: [u8; RECORD_MAX],
    asm_key: (u8, u16, u16),
    asm_len: u16,
    /// A write session (`BEGIN` .. `END`, LINK-9): records announced and done, cancelled by BACK.
    session: bool,
    total: u16,
    done: u16,
    cancelled: bool,
    /// The fastest rate this port's UART reaches within 2 % (LINK-11), and a rate agreed, for the caller.
    max_baud: u32,
    baud: Option<u32>,
    /// `REBOOT` was accepted: the caller restarts once the answer has gone (LINK-24).
    reboot: bool,
    /// `STOCK_RESTORE`'s `START` was accepted (BACKUP-7, decision 261): its seq, for the caller, which answers it
    /// once the radio has stopped and then serves the restore itself.
    restore: Option<u8>,
    hellos: u16,
    /// Who this session is for remote PTT and keys: [`crate::remote::BY_CABLE`] (trusted) or [`crate::remote::BY_BT`].
    by: u8,
    /// The session started over (a new connection, LINK-29), as `by` was: a remote transmission it keyed and keys it
    /// held end at the next poll (LINK-20).
    closed: Option<u8>,
    /// The other port's session is mid-write (LINK-28): this one's writes answer `busy` until it is done.
    other_writing: bool,
    /// A terminal command's output still to send (LINK-34), and the time for its debug requests.
    run: Run,
    /// Sequence number of the request currently being dispatched (for voice-stream gap tracking).
    rx_seq: u8,
    now: u32,
    /// A `WRITE_MANY` being applied (LINK-41).
    many: Option<Many>,
    /// A `STREAM` under way (LINK-50).
    stream: Option<Stream>,
    /// LINK-51: the shared compression block is free for this session (set by the ports before each poll), and
    /// whether its last `HELLO` asked for it and got it.
    pub lz_free: bool,
    pub lz: bool,
    /// Events pushed to this session (LINK-46).
    sub: sub::Sub,
    /// LINK-13.4: the receive audio this session asked for (the cable only; never on by itself, LINK-13.5): 0 none,
    /// 1 the µ-law stream (decision 330), 2 or 3 the bench's raw stream (LINK-13.9); and the blocks' counter.
    audio: u8,
    audio_seq: u16,
    /// LINK-73: the SSB patch this session began writing (`SSB_WRITE` `BEGIN`): its length and hash, until `FINISH`.
    ssb: Option<ferrite_core::ssb::Patch>,
    /// Multi-radio phased-array narrowband I/Q stream request: `Some((on, center_hz, rate_hz))`.
    phased: Option<(bool, u16, u16)>,
    /// Dynamic Bluetooth 115200-baud TX pacer override for low-CI hosts (`PHASED_IQ` subcmd 5, RAM only).
    bt_pace: Option<ferrite_core::link::BtPace>,
    /// Dual-BK4829 internal-BFO request (`PHASED_IQ` subcmd 6): `(freq_hz, off_hz, reg36, on)`.
    bfo_req: Option<(u32, i16, u16, bool)>,
    /// Sub-Hz CDCSS+`REG_40` carrier / phase-shifter request (`PHASED_IQ` subcmd 8): `(freq_hz, packed)`.
    subhz_req: Option<(u32, u32)>,
    /// Unified auxiliary digital TX request (`PHASED_IQ` subcmd 9: BPSK31, FT4, FM-Hell, RTTY, QRSS, Polar SSB).
    aux_dig_req: Option<AuxDigReq>,
    /// Pre-reserved `AUX_DIG_OWNER_GEN` generation paired with a non-zero `aux_dig_req` (`0` for stops/none).
    aux_dig_reserved_gen: u32,
    /// PA-off HF leakage pre-align pulse request (`PHASED_IQ` subcmd 10, 18-30 MHz).
    hf_prealign_hz: Option<u32>,
    /// WSPR PA thermal drift pre-compensation slope override in mHz/min (`PHASED_IQ` subcmd 11 write).
    wspr_drift_req: Option<i16>,
    /// On-radio `DecoderKind::ToneCal` live Doppler toggle (`PHASED_IQ` subcmd 12).
    tone_cal_req: Option<bool>,
}

/// Staged request for `PHASED_IQ` subcmd 9 (`AUX_DIG_TX`).
#[derive(Clone, Copy, Debug)]
pub struct AuxDigReq {
    pub freq_hz: u32,
    pub mode: u8,
    pub power_flea: u8,
    pub m0: u8,
    pub param: u16,
    pub text_len: u8,
    pub text: [u8; 32],
}

/// A `WRITE_MANY` under way (LINK-41): its records wait in `asm` (what's after the `what` byte), applied one a
/// pass, as each may queue the one channel write the App holds; its answer goes when the last is applied or one
/// is refused. Its frame's seq, `what`, the records' length, the next one's offset, and how many are done.
/// A `STREAM` under way (LINK-50): the inner request's type and its payload for the next frame (where to go on
/// from), and the `STREAM` request's seq.
#[derive(Clone, Copy, Debug)]
struct Stream {
    ty: u8,
    /// The next frame's seq: the request's, then one more each frame, so a frame lost on the way shows as a gap.
    seq: u8,
    p: [u8; 5],
}

#[derive(Clone, Copy, Debug)]
struct Many {
    seq: u8,
    what: u8,
    len: u8,
    at: u8,
    done: u8,
}

/// What a terminal command run over the link still has to say (LINK-34): made a line at a time, as the terminal's
/// console makes them, so nothing is buffered whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Off,
    List(List, u16),
    Dump(DumpPos),
    Debug(Job),
}

impl Session {
    pub const fn new(trusted: bool) -> Self {
        Session {
            rx: [0; MAX_WIRE],
            rn: 0,
            overflow: false,
            have: false,
            trusted,
            fast: false,
            pin_ok: false,
            last: 0,
            seen: false,
            asm: [0; RECORD_MAX],
            asm_key: (0, 0, 0),
            asm_len: 0,
            session: false,
            total: 0,
            done: 0,
            cancelled: false,
            max_baud: 115_200,
            baud: None,
            reboot: false,
            restore: None,
            hellos: 0,
            by: if trusted { crate::remote::BY_CABLE } else { crate::remote::BY_BT },
            closed: None,
            other_writing: false,
            run: Run::Off,
            rx_seq: 0,
            now: 0,
            many: None,
            stream: None,
            lz_free: false,
            lz: false,
            sub: sub::Sub::new(),
            audio: 0,
            audio_seq: 0,
            ssb: None,
            phased: None,
            bt_pace: None,
            bfo_req: None,
            subhz_req: None,
            aux_dig_req: None,
            aux_dig_reserved_gen: 0,
            hf_prealign_hz: None,
            wspr_drift_req: None,
            tone_cal_req: None,
        }
    }

    /// The fastest cable rate the caller's UART can run (LINK-11): `BAUD` above it is refused (0: every rate, as on
    /// Bluetooth, LINK-15).
    pub const fn set_max_baud(&mut self, b: u32) {
        self.max_baud = b;
    }

    /// The session starts over for a new connection on `trusted`'s port (the cable, or Bluetooth: [`crate::ports`],
    /// LINK-29): a frame half received, a PIN given and a running command go; so does a remote transmission it keyed
    /// (LINK-20). `max_baud` is the port's (Bluetooth: 0, its `BAUD` takes the module's two rates: LINK-15.1).
    pub fn set_port(&mut self, trusted: bool, max_baud: u32) {
        (self.rn, self.overflow, self.have) = (0, false, false);
        (self.trusted, self.pin_ok) = (trusted, false);
        (self.seen, self.baud, self.max_baud) = (false, None, max_baud);
        self.closed = Some(self.by);
        self.by = if trusted { crate::remote::BY_CABLE } else { crate::remote::BY_BT };
        self.run = Run::Off;
        self.many = None;
        self.lz = false; // LINK-51: the shared block goes back
        self.audio = 0; // LINK-13.5: listening ends with the connection
        self.ssb = None; // LINK-73: a patch half sent is begun again
        self.unsubscribe(); // LINK-46: events end with the connection
    }

    /// A write is under way: a write session (`BEGIN` .. `END`) or a record half assembled (LINK-28).
    pub fn writing(&self) -> bool {
        self.session || self.asm_len > 0 || self.many.is_some()
    }

    /// LINK-83: this session subscribed to frames, so the app is the APRS engine.
    pub fn frames(&self) -> bool {
        self.sub.frames()
    }

    /// LINK-28: the other port's session is mid-write (set by [`crate::ports::Ports`] before each poll).
    pub fn set_other_writing(&mut self, w: bool) {
        self.other_writing = w;
    }

    /// This session may do anything a session may (LINK-7, LINK-30): the cable, Bluetooth with no PIN lock on, or
    /// Bluetooth after `AUTH` gave the PIN.
    pub fn authorised(&self, app: &App) -> bool {
        self.trusted || self.pin_ok || !app.pin_required()
    }

    /// Takes another byte now: false while a whole frame waits for its answer.
    pub fn ready(&self) -> bool {
        !self.have
    }

    /// A byte from the port. A 0x00 ends a frame (an empty one is only a sync), and claims the port for the link
    /// (TERM-2) as a whole frame does.
    pub fn feed(&mut self, b: u8, now: u32) {
        if b == 0 {
            (self.seen, self.last) = (true, now);
            if self.rn > 0 && !self.overflow {
                self.have = true;
            } else {
                if self.overflow && !self.lz && self.by == crate::remote::BY_CABLE {
                    voice_tx_note_plain_crc_err();
                }
                self.rn = 0;
            }
            self.overflow = false;
            return;
        }
        if (self.rn as usize) < self.rx.len() {
            self.rx[self.rn as usize] = b;
            self.rn += 1;
        } else {
            (self.overflow, self.rn) = (true, 0);
        }
    }

    /// A frame or a sync arrived lately: the port belongs to the link (TERM-2).
    pub fn active(&self, now: u32) -> bool {
        self.seen && now.wrapping_sub(self.last) < ACTIVE_MS
    }

    /// LINK-13.4: this session asked for receive audio.
    pub fn listening(&self) -> bool {
        self.audio != 0
    }

    /// LINK-13.4, LINK-13.5: what this session listens to (the `AUDIO` mode, 0 none): it asked, and it is still
    /// active (a quiet session stops it).
    pub fn audio_on(&mut self, now: u32) -> u8 {
        if self.audio != 0 && !self.active(now) {
            self.audio = 0;
        }
        self.audio
    }

    /// LINK-13.4: one block of receive audio (or a keep-alive, `None`) pushed to this session (the simulator's way;
    /// the radio's DSP task frames its own the same way, decision 290), plain: never
    /// through the compression block (LINK-51), so it goes straight to `out`. Dropped whole when there's no room
    /// (the cable's ring holds several; a lost block costs only itself).
    pub fn audio_out(&mut self, slot: u8, flags: u8, blk: Option<&ferrite_core::rxaudio::Block>, out: &mut dyn Sink) -> bool {
        let mut w = [0u8; MAX_WIRE];
        if let Some(k) = ferrite_core::rxaudio::frame(self.audio_seq, slot, flags, blk, &mut w) {
            if out.room() >= k {
                out.put(&w[..k]);
                self.audio_seq = self.audio_seq.wrapping_add(1);
                return true;
            }
        }
        false
    }

    /// The write session's progress, for the Device's `link.write_pct` (LINK-9).
    pub fn progress(&self) -> Option<u8> {
        (self.session && self.total > 0).then(|| (self.done.min(self.total) as u32 * 100 / self.total as u32) as u8)
    }

    /// A rate agreed by `BAUD`, once: switch after this answer has gone out, back to 115200 unless a `HELLO`
    /// arrives at the new rate within 1 s ([`Session::hellos`] counts them).
    pub fn take_baud(&mut self) -> Option<u32> {
        self.baud.take()
    }

    /// `REBOOT` was accepted, once: save, quiet the radio and reset after this answer has gone (LINK-24).
    pub fn take_reboot(&mut self) -> bool {
        core::mem::take(&mut self.reboot)
    }

    /// `PHASED_IQ` start/stop request, once.
    pub fn take_phased(&mut self) -> Option<(bool, u16, u16)> {
        self.phased.take()
    }

    /// `PHASED_IQ` subcmd 5 (`SET_BT_PACE`) override, once.
    pub fn take_bt_pace(&mut self) -> Option<ferrite_core::link::BtPace> {
        self.bt_pace.take()
    }

    /// `PHASED_IQ` subcmd 6 (`BFO_SET`) request, once.
    pub fn take_bfo(&mut self) -> Option<(u32, i16, u16, bool)> {
        self.bfo_req.take()
    }

    /// `PHASED_IQ` subcmd 8 (`SUBHZ_TX`) request, once.
    pub fn take_subhz_tx(&mut self) -> Option<(u32, u32)> {
        self.subhz_req.take()
    }

    /// `PHASED_IQ` subcmd 9 (`AUX_DIG_TX`) request and its pre-reserved owner generation, once.
    pub fn take_aux_dig_tx_reserved(&mut self) -> Option<(AuxDigReq, u32)> {
        self.aux_dig_req.take().map(|r| (r, core::mem::take(&mut self.aux_dig_reserved_gen)))
    }

    /// `PHASED_IQ` subcmd 9 (`AUX_DIG_TX`) request, once.
    pub fn take_aux_dig_tx(&mut self) -> Option<AuxDigReq> {
        self.take_aux_dig_tx_reserved().map(|(r, _)| r)
    }

    #[inline(never)]
    fn set_aux_dig_abort_reason(&mut self, reason: u8) {
        let prev_gen = core::mem::take(&mut self.aux_dig_reserved_gen);
        if prev_gen != 0 {
            aux_dig_release_owner(prev_gen);
        }
        self.aux_dig_req = Some(AuxDigReq {
            freq_hz: 0,
            mode: 0,
            power_flea: 0,
            m0: reason,
            param: 0,
            text_len: 0,
            text: [0; 32],
        });
    }

    #[inline(never)]
    fn set_aux_dig(&mut self, freq_hz: u32, mode: u8, power_flea: u8, m0: u8, param: u16, rest: &[u8], reserved_gen: u32) {
        let mut text = [0u8; 32];
        let n = rest.len().min(32);
        text[..n].copy_from_slice(&rest[..n]);
        self.aux_dig_reserved_gen = reserved_gen;
        self.aux_dig_req = Some(AuxDigReq {
            freq_hz,
            mode,
            power_flea,
            m0,
            param,
            text_len: n as u8,
            text,
        });
    }

    /// `PHASED_IQ` subcmd 10 (`HF_PREALIGN`) request, once.
    pub fn take_hf_prealign(&mut self) -> Option<u32> {
        self.hf_prealign_hz.take()
    }

    /// `PHASED_IQ` subcmd 11 (`WSPR_DRIFT_MHPM`) write request, once.
    pub fn take_wspr_drift(&mut self) -> Option<i16> {
        self.wspr_drift_req.take()
    }

    /// `PHASED_IQ` subcmd 12 (`TONE_CAL_LIVE`) toggle request, once.
    pub fn take_tone_cal(&mut self) -> Option<bool> {
        self.tone_cal_req.take()
    }

    /// `STOCK_RESTORE`'s `START` accepted, once, with its seq: the caller stops the radio, answers it and serves the
    /// restore from then on ([`ferrite_core::restore`]); this session sent no answer.
    pub fn take_restore(&mut self) -> Option<u8> {
        self.restore.take()
    }

    /// `HELLO`s handled so far.
    pub fn hellos(&self) -> u16 {
        self.hellos
    }

    /// Handles the owner's answers, ends a quiet session, and answers a waiting frame when there is room.
    pub fn poll<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, live: &LiveAll, now: u32, out: &mut dyn Sink) {
        self.now = now;
        // BACK on the progress screen (LINK-9) is ours only while a write session runs.
        if self.session && app.take_link_answer() == Some(LinkAnswer::Cancelled) {
            self.cancelled = true;
        }
        if self.session && now.wrapping_sub(self.last) >= SESSION_MS {
            self.end(app);
        }
        // LINK-20: remote PTT ends with the session that keyed it, and every key it held (LINK-19).
        if let Some(by) = self.closed.take() {
            app.remote_session_closed(by, now, store);
        }
        // LINK-82: the cable's session gone quiet (no frame for ACTIVE_MS): the speaker back on
        #[cfg(feature = "usb-head")]
        if self.by == crate::remote::BY_CABLE && !self.active(now) {
            app.set_speaker_off(false);
        }
        // `KEY` never waits for the store, nor for room for the largest answer: its answers are a few bytes, and on
        // the cable they wait in the send ring while keyed (TX-43), so keepalives must still be handled then.
        if self.have {
            self.stream = None; // LINK-50: any new request ends a stream
        } else if self.stream.is_some() {
            // as many frames as the port has room for (the cable's ring holds four), so a pass isn't a frame
            while self.stream.is_some() && out.room() >= MAX_WIRE && !store.data().busy() {
                self.last = now;
                if self.stream.is_some_and(|s| s.ty != msg::UI) {
                    app.link_transfer(now); // DISP-30
                }
                self.stream_frame(app, store, dev, live, out);
            }
            return;
        }
        // `KEY` and `PHASED_IQ` (USB voice TX push/abort while keyed under TX-43) never wait for the store or
        // for `MAX_WIRE` room in `TERM_OUT`: while keyed, TX-43 holds UART TX, so held ACKs may fill `TERM_OUT`
        // and must be dropped cleanly by `frame_out` without stalling incoming voice frames or unkey `[9, 0]`.
        let key = self.many.is_none()
            && self.rn >= 2
            && self.rx[0] >= 2
            && (self.rx[1] == msg::KEY || self.rx[1] == msg::PHASED_IQ);
        // LINK-41.1: a `WRITE_MANY` waits only for room in the App's and the store's queues, so a frame's records
        // reach the store together (and same-sector ones merge, decision 227); everything else waits for the store
        // to be idle, so what it reads includes every write before it.
        let many = self.many.is_some() || self.rn >= 2 && self.rx[0] >= 2 && self.rx[1] == msg::WRITE_MANY;
        let waits = if many { !write_room(app, store, self.many.map_or(what::CHANNEL, |m| m.what)) } else { app.write_pending() || store.data().busy() };
        if !self.have {
            return;
        }
        // Always retire damaged wire frames immediately (even under TX-43 zero reply room or busy store) so a
        // corrupted frame can never block a following unkey/stop command. Emit bounded BadFrame reply only if
        // reply room allows; never double-count CRC errors already counted by `Zip` on compressed sessions.
        // Narrow reply-space exception: while keyed under TX-43 (`out.room() < MAX_WIRE`), only deliberate
        // keyed traffic/stop controls (`KEY`, `PHASED_IQ`, `HELLO`, read-only `UI [2]`) execute without reply
        // room or store wait. Any other request (e.g. `AUDIO [1]`, `WRITE`, `DELETE`) is explicitly rejected
        // with `Status::Busy` without mutating state so it neither mutates silently nor hides a stop behind it.
        if self.many.is_none() {
            let n = self.rn as usize;
            match check_wire(&self.rx[..n]) {
                Err(e) => {
                    if !self.lz && self.by == crate::remote::BY_CABLE {
                        voice_tx_note_plain_crc_err();
                    }
                    let ans = [Status::BadFrame as u8];
                    self.send(e.ty, e.seq, &ans, out);
                    return;
                }
                Ok((ty, seq, p0)) => {
                    let immediate = matches!(ty, msg::KEY | msg::PHASED_IQ)
                        || (live.tx.keyed && (ty == msg::HELLO || (ty == msg::UI && p0 == Some(2))));
                    if live.tx.keyed && out.room() < MAX_WIRE && !immediate {
                        let ans = [Status::Busy as u8];
                        self.send(ty, seq, &ans, out);
                        return;
                    }
                    if !immediate && (out.room() < MAX_WIRE || waits) {
                        return;
                    }
                }
            }
        } else if !key && (out.room() < MAX_WIRE || waits) {
            return;
        }
        if self.many.is_some() {
            self.many_poll(app, store, now, out); // LINK-41: the frame was taken already; `have` holds the port
            return;
        }
        let mut ans = [0u8; MAX_PAYLOAD];
        let n = self.rn as usize;
        let (ty, seq, len) = match wire::parse(&mut self.rx[..n]) {
            Err(e) => {
                if !self.lz && self.by == crate::remote::BY_CABLE {
                    voice_tx_note_plain_crc_err();
                }
                ans[0] = Status::BadFrame as u8;
                (e.ty, e.seq, 1)
            }
            Ok(f) => {
                let (ty, seq) = (f.ty, f.seq);
                self.rx_seq = seq;
                if self.by == crate::remote::BY_CABLE {
                    voice_tx_note_link_seq(seq);
                }
                let mut p = [0u8; MAX_PAYLOAD];
                let pl = f.payload.len();
                p[..pl].copy_from_slice(f.payload);
                (self.last, self.seen) = (now, true);
                if transfer(ty, &p[..pl]) && self.authorised(app) {
                    app.link_transfer(now); // DISP-30
                }
                if ty == msg::STREAM {
                    // LINK-50: its first frame now; the rest as the port has room (the top of `poll`)
                    let inner = p[..pl].first().copied().unwrap_or(0);
                    // LINK-30: on Bluetooth with the PIN lock on, no stream before AUTH either
                    let refused = if !self.authorised(app) {
                        Some(Status::NotAuthorised)
                    } else if !matches!(inner, msg::READ_MANY | msg::HEARD | msg::MSGS | msg::LOG_READ | msg::UI) || pl > 6 {
                        Some(Status::BadArg)
                    } else {
                        None
                    };
                    if let Some(r) = refused {
                        ans[0] = r as u8;
                        self.send(ty, seq, &ans[..1], out);
                        return;
                    }
                    let mut sp = [0u8; 5];
                    sp[..pl - 1].copy_from_slice(&p[1..pl]);
                    if inner == msg::LOG_READ && pl < 5 {
                        sp[..4].copy_from_slice(&u32::MAX.to_le_bytes()); // from the newest
                    }
                    (self.have, self.rn) = (false, 0);
                    self.stream = Some(Stream { ty: inner, seq, p: sp });
                    self.stream_frame(app, store, dev, live, out);
                    return;
                }
                // SAFE-8.3: handle `MORE` and `UI` before `Session::handle` so its 800+ B frame never sits under
                // `uistate::line_all` -> `App::render_texts` (the UI task's deepest link path).
                if matches!(ty, msg::MORE | msg::UI) {
                    let mut o = Out { a: &mut ans, n: 1 };
                    let s = if !self.authorised(app) {
                        Status::NotAuthorised
                    } else if ty == msg::MORE {
                        self.more(app, store, dev, live, &mut o);
                        Status::Ok
                    } else {
                        match p[..pl].first().copied().unwrap_or(0) {
                            #[cfg(feature = "pixel-mirror")]
                            0 | 3 => Status::Refused,
                            w @ (0..=4) => {
                                self.run = Run::List(UI_LISTS[w as usize], 0);
                                self.more(app, store, dev, live, &mut o);
                                Status::Ok
                            }
                            _ => Status::BadArg,
                        }
                    };
                    o.a[0] = s as u8;
                    let len = o.n;
                    (self.have, self.rn) = (false, 0);
                    self.send(ty, seq, &ans[..len], out);
                    return;
                }
                let len = self.handle(app, store, dev, live, now, ty, &p[..pl], &mut ans);
                // While keyed in real RF under TX-43 (UART4 TX held), USB Polar voice push chunks
                // (`PHASED_IQ` subcmd 13 with sample bytes) are fire-and-forget: skip writing a held
                // reply into `TERM_OUT` so `TERM_OUT` stays completely empty for instant `[9, 0]` unkey!
                if ty == msg::PHASED_IQ && pl > 1 && p[0] == 13 && live.tx.keyed {
                    (self.have, self.rn) = (false, 0);
                    return;
                }
                if ty == msg::STOCK_RESTORE && ans[0] == Status::Ok as u8 {
                    self.restore = Some(seq); // the caller answers (BACKUP-7)
                    (self.have, self.rn) = (false, 0);
                    return;
                }
                match &mut self.many {
                    Some(m) => {
                        m.seq = seq;
                        match self.many_step(app, store, &mut ans) {
                            Some(len) => (ty, seq, len),
                            None => {
                                self.many_poll(app, store, now, out); // more records: as many as have room (LINK-41.1)
                                return;
                            }
                        }
                    }
                    None => (ty, seq, len),
                }
            }
        };
        self.send(ty, seq, &ans[..len], out);
    }

    /// The answer out, and the port takes the next frame.
    fn send(&mut self, ty: u8, seq: u8, ans: &[u8], out: &mut dyn Sink) {
        Self::frame_out(ty, seq, ans, out);
        (self.have, self.rn) = (false, 0);
    }

    /// A frame out, leaving what the port is receiving alone (a stream's frames, LINK-50).
    fn frame_out(ty: u8, seq: u8, ans: &[u8], out: &mut dyn Sink) {
        let mut w = [0u8; MAX_WIRE];
        if let Some(k) = wire::build(ty | wire::ANSWER, seq, ans, &mut w) {
            // Only a `KEY` answer can find too little room (the send ring full of them while keyed, TX-43): it is
            // dropped whole, never cut, and the request has still been acted on.
            if out.room() >= k {
                out.put(&w[..k]);
            }
        }
    }

    /// LINK-50: the stream's next answer, framed `STREAM_MORE` while more follow, `STREAM` for the last.
    fn stream_frame<S: ChannelStore>(&mut self, app: &mut App, st: &S, dev: &Device, live: &LiveAll, out: &mut dyn Sink) {
        let Some(mut s) = self.stream.take() else { return };
        let mut ans = [0u8; MAX_PAYLOAD];
        let mut o = Out { a: &mut ans, n: 1 };
        let (status, more) = match s.ty {
            msg::READ_MANY => {
                let st_ = read_many(st, &s.p, &mut o);
                let (first, end) = (le16(&s.p[1..]) as u32, le16(&s.p[1..]) as u32 + le16(&s.p[3..]) as u32);
                let n = indexes(st, s.p[0]).unwrap_or(0) as u32;
                let next = if st_ == Status::Ok { le16(&o.a[1..]) as u32 } else { first };
                s.p[1..3].copy_from_slice(&(next as u16).to_le_bytes());
                s.p[3..5].copy_from_slice(&(end.saturating_sub(next).min(u16::MAX as u32) as u16).to_le_bytes());
                (st_, st_ == Status::Ok && next > first && next < end.min(n))
            }
            msg::HEARD => {
                let (st_, next) = sub::heard_at(st, &s.p[..4], &mut o); // the index, LINK-70's age, LINK-44.1's options
                if let Some(i) = next {
                    s.p[0] = i as u8;
                }
                (st_, next.is_some())
            }
            msg::MSGS => {
                let (st_, next) = sub::msgs_at(st, &s.p[..2], &mut o);
                if let Some(i) = next {
                    s.p[..2].copy_from_slice(&i.to_le_bytes());
                }
                (st_, next.is_some())
            }
            msg::LOG_READ => {
                let (st_, next) = log_read_at(st, &s.p, &mut o);
                if let Some(b) = next {
                    s.p[..4].copy_from_slice(&b.to_le_bytes());
                }
                (st_, next.is_some())
            }
            _ => {
                // UI: its first frame starts the readback, the rest go on from it (LINK-19's pages)
                if s.p[4] == 0 {
                    s.p[4] = 1;
                    self.run = Run::List(UI_LISTS[s.p[0].min(4) as usize], 0);
                }
                self.more(app, st, dev, live, &mut o);
                (Status::Ok, o.a[1] == 1)
            }
        };
        o.a[0] = status as u8;
        if status != Status::Ok {
            o.n = 1;
        }
        let n = o.n;
        let more = more && status == Status::Ok;
        Self::frame_out(if more { msg::STREAM_MORE } else { msg::STREAM }, s.seq, &ans[..n], out);
        s.seq = s.seq.wrapping_add(1);
        self.stream = more.then_some(s);
    }

    /// A `WRITE_MANY`'s next record (LINK-41), and its answer once the last is applied or one is refused.
    fn many_poll<S: ChannelStore>(&mut self, app: &mut App, store: &S, now: u32, out: &mut dyn Sink) {
        self.last = now;
        app.link_transfer(now); // DISP-30: a long `WRITE_MANY` stays a transfer
        let seq = self.many.map_or(0, |m| m.seq);
        let mut ans = [0u8; MAX_PAYLOAD];
        while write_room(app, store, self.many.map_or(0, |m| m.what)) {
            if let Some(len) = self.many_step(app, store, &mut ans) {
                self.send(msg::WRITE_MANY, seq, &ans[..len], out);
                return;
            }
        }
    }

    /// One request: its answer's payload into `a` (status first); the length.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn handle<S: ChannelStore>(&mut self, app: &mut App, st: &S, dev: &Device, live: &LiveAll, now: u32, ty: u8, p: &[u8], a: &mut [u8; MAX_PAYLOAD]) -> usize {
        let mut o = Out { a, n: 1 };
        let s = match ty {
            msg::HELLO => {
                // LINK-20.5: a HELLO is the session starting over: a remote transmission it keyed ends now, as a
                // cut (no keepalive wait, no 400 ms hold), and the keys it holds are let go.
                app.remote_session_closed(self.by, now, st);
                self.unsubscribe(); // LINK-46
                self.phased = Some((false, 0, 0));
                if self.by == crate::remote::BY_CABLE {
                    if voice_tx_request_close(3) {
                        // Active/pending/closing run: request durable Radio abort and retain ownership
                        // until Radio stops TMR5 and captures real missed ticks & hardware counters!
                        self.set_aux_dig_abort_reason(3);
                    } else if voice_tx_armed_idle() {
                        // Never-started preload (no [9,6] ever issued): safe to cancel locally.
                        voice_tx_finish_and_clear(0, 3);
                    }
                }
                self.hello(app, st, dev, p, &mut o)
            }
            msg::AUTH => self.auth(app, p),
            // LINK-30: on Bluetooth with the PIN lock on, nothing else until AUTH.
            _ if !self.authorised(app) => Status::NotAuthorised,
            msg::INFO => info(app, st, dev, &mut o),
            msg::READ => read(app, st.data().fix(), &|| st.data().acars_own(), p, &mut o),
            msg::USED => used(st, p, &mut o),
            msg::READ_MANY => read_many(st, p, &mut o),
            msg::LOG_READ => log_read(st, p, &mut o),
            msg::WRITE | msg::DELETE | msg::BEGIN | msg::WRITE_MANY => match self.may_write(app) {
                Status::Ok => match ty {
                    msg::WRITE => self.write(app, &|op| st.data().request(op), &|| st.data().acars_own(), p, &mut o),
                    msg::WRITE_MANY => self.write_many(p),
                    msg::DELETE => self.delete(app, st, p),
                    _ => self.begin(app, p),
                },
                s => s,
            },
            msg::END => {
                self.end(app);
                Status::Ok
            }
            msg::BAUD => match p.get(..4) {
                Some(b) => {
                    let r = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    // LINK-15.1: on Bluetooth, the module's two rates (the host unlocks the module after this answer)
                    let ok = if self.trusted { wire::RATES.contains(&r) && r <= self.max_baud } else { wire::BT_RATES.contains(&r) };
                    if ok {
                        self.baud = Some(r);
                        Status::Ok
                    } else {
                        Status::Refused
                    }
                }
                None => Status::BadArg,
            },
            msg::DATA_READ => {
                app.update_checking = p.first() == Some(&ferrite_core::link::data::CRC); // UPD-16.2
                data_read(st, p, &mut o)
            }
            msg::CLOCK => clock(app, p, &mut o), // LINK-65
            msg::COOP_RX => coop_rx(app, p, &mut o),
            msg::RAD950_TX if self.by != crate::remote::BY_CABLE => Status::Refused,
            msg::RAD950_TX => rad950_tx_link(app, p),
            msg::PHASED_IQ => self.handle_phased_iq(app, st, live.tx.keyed, p, &mut o),
            // LINK-60: raw writes from the cable only, not while the other port writes
            msg::DATA_WRITE if self.by != crate::remote::BY_CABLE => Status::Refused,
            msg::DATA_WRITE if self.other_writing => Status::Busy,
            msg::DATA_WRITE if p.first() == Some(&ferrite_core::link::data::PART) => match p {
                // UPD-16.2: which part the installer writes now, for the Updating page
                [_, i, n] if (1..=*n).contains(i) => {
                    app.update_part = (*i, *n);
                    Status::Ok
                }
                _ => Status::BadArg,
            },
            msg::DATA_WRITE => {
                app.update_checking = false; // UPD-16.2
                let (s, stamp) = data_write(st, p, &mut o);
                self.reboot |= stamp; // LINK-62: the radio restarts on the stamped layout
                s
            }
            // LINK-8, LINK-73: either port (past AUTH above), not while the other port writes
            msg::SSB_WRITE if self.other_writing && p.first() != Some(&ferrite_core::link::ssb::CHECK) => Status::Busy,
            msg::SSB_WRITE => self.ssb_write(st, p, &mut o),
            msg::REBOOT if app.radio.keyed.is_some() || live.tx.keyed => Status::Busy, // LINK-24.3: a data key-up too
            msg::REBOOT => {
                self.reboot = true;
                Status::Ok
            }
            // BACKUP-7, LINK-8: the cable only, never while transmitting or while the other port writes; only `START`
            // here (the rest go to the restore the caller runs once this is accepted). Not on a radio whose way back
            // is its restorer image (the RM-08, BACKUP-16).
            msg::STOCK_RESTORE if self.by != crate::remote::BY_CABLE || !stock_restore!() => Status::Refused,
            msg::STOCK_RESTORE if app.radio.keyed.is_some() || live.tx.keyed || self.other_writing => Status::Busy,
            msg::STOCK_RESTORE if p != [ferrite_core::restore::START] => Status::BadArg,
            msg::STOCK_RESTORE => Status::Ok,
            msg::KEY => key(app, st, self.by, now, p, &mut o),
            msg::SLOT => slot(app, st, p, &mut o),
            // LINK-67: the radio state record; LINK-68: a slot tuned by command
            msg::STATE if !p.is_empty() => Status::BadArg,
            msg::STATE => {
                o.put(&state::record(app, st, dev, live));
                Status::Ok
            }
            msg::TUNE => tune(app, st, p, &mut o),
            // LINK-69: a beacon now, as the radio's own; transmits, so a PIN lock's Bluetooth needs AUTH first
            // (LINK-30, as every request)
            msg::PHONE_POS => phone_pos(st, p, &mut o), // LINK-72
            msg::CW_SEND => {
                if p.is_empty() {
                    app.rtcw.keyer.abort_macro();
                    app.rtcw_set_tx_hold(false);
                    Status::Ok
                } else if p[0] == 0x01 {
                    // CW memory control sub-command:
                    // - `[0x01]` or `[0x01, 0x00]`: GET all 9 CW memories (`1=...\n...9=...\n`)
                    // - `[0x01, 1..=9, ...text]`: SET custom memory `slot` (empty text restores preset)
                    let slot = p.get(1).copied().unwrap_or(0);
                    if slot == 0 {
                        for d in 1..=9u8 {
                            o.put(&[b'0' + d, b'=']);
                            o.put(app.rtcw.memory_template(d));
                            o.put(b"\n");
                        }
                        Status::Ok
                    } else if (1..=9).contains(&slot) {
                        app.rtcw.set_custom_memory((slot - 1) as usize, &p[2..]);
                        o.put(&[b'0' + slot, b'=']);
                        o.put(app.rtcw.memory_template(slot));
                        Status::Ok
                    } else {
                        Status::BadArg
                    }
                } else {
                    app.rtcw.keyer.send_text(p);
                    Status::Ok
                }
            }
            // LINK-82: the RM-08's speaker off or on, the cable's session only
            #[cfg(feature = "usb-head")]
            msg::SPEAKER if self.by != crate::remote::BY_CABLE => Status::Refused,
            #[cfg(feature = "usb-head")]
            msg::SPEAKER => match *p {
                [] => {
                    o.put(&[app.speaker_off() as u8]);
                    Status::Ok
                }
                [v @ (0 | 1)] => {
                    app.set_speaker_off(v == 1);
                    o.put(&[v]);
                    Status::Ok
                }
                _ => Status::BadArg,
            },
            msg::FIXED_POS => fixed_pos(app, p, &mut o), // LINK-76
            msg::ACARS => acars(app, st, live, p, &mut o), // LINK-77
            msg::BEACON if !p.is_empty() => Status::BadArg,
            msg::BEACON => match crate::screens::opts::send_beacon(app, st) {
                Ok(()) => Status::Ok,
                Err((_, why)) => {
                    o.say(why.as_bytes())
                }
            },
            msg::CMD => self.command(app, st, dev, live, p, &mut o),
            msg::MORE | msg::UI => Status::BadArg, // handled in `poll` above `Session::handle`'s frame (SAFE-8.3)
            msg::SUBSCRIBE => self.subscribe(app, st, now, p, &mut o),
            msg::HEARD => sub::heard(st, p, &mut o),
            msg::MSGS => sub::msgs(st, p, &mut o),
            msg::MSG_SEND => sub::msg_send(app, st, dev, p, &mut o),
            msg::MSG_STOP => sub::msg_stop(st, p, &mut o),
            msg::MSG_DELETE => sub::msg_delete(st, p, &mut o),
            msg::FRAME => frame(app, self, dev, p, &mut o),
            msg::MSG_READ => sub::msg_read(app, st, p, &mut o), // LINK-52.1
            // LINK-13.4: receive audio, the cable only (Bluetooth can't carry 4-12 KB/s, research/ble-speed.md)
            msg::AUDIO if self.by != crate::remote::BY_CABLE || !link_audio!() => Status::Refused,
            msg::AUDIO => match p.first() {
                // decision 330: 1 the 12 kHz µ-law stream; 0 stops
                Some(&on @ (0 | 1)) => {
                    self.audio = on;
                    o.put(&(ferrite_core::rxaudio::RATE_HZ as u16).to_le_bytes());
                    o.put(&(ferrite_core::rxaudio::BLOCK as u16).to_le_bytes());
                    Status::Ok
                }
                // 12 kHz 12-bit linear PCM (72 dB dynamic range, 19.1 KB/s @ 230400 baud) — enabled in all builds
                // for high-dynamic-range USB remote audio, panafall, and client-side DSP across every mode.
                Some(&m @ ferrite_core::rawaudio::MODE_12K) => {
                    self.audio = m;
                    o.put(&(ferrite_core::rawaudio::rate(m).unwrap_or(0) as u16).to_le_bytes());
                    o.put(&(ferrite_core::rawaudio::BLOCK as u16).to_le_bytes());
                    Status::Ok
                }
                // LINK-13.9: 16 kHz bench sweep stream (25.5 KB/s), bench builds only (decision 151)
                #[cfg(feature = "bench")]
                Some(&m @ ferrite_core::rawaudio::MODE_16K) => {
                    self.audio = m;
                    o.put(&(ferrite_core::rawaudio::rate(m).unwrap_or(0) as u16).to_le_bytes());
                    o.put(&(ferrite_core::rawaudio::BLOCK as u16).to_le_bytes());
                    Status::Ok
                }
                #[cfg(not(feature = "bench"))]
                Some(&ferrite_core::rawaudio::MODE_16K) => Status::Refused,
                _ => Status::BadArg,
            },
            _ => Status::UnknownType,
        };
        o.a[0] = s as u8;
        if s != Status::Ok && s != Status::Invalid {
            o.n = 1; // a refusal carries no partial answer
        }
        o.n
    }

    /// A debug command's next request for the firmware (TERM-21, run over the link: LINK-34), once.
    pub fn debug_req(&mut self) -> Option<DebugReq> {
        match &mut self.run {
            Run::Debug(j) => j.request(self.now),
            _ => None,
        }
    }

    /// The firmware's answer to the last [`Session::debug_req`]; ignored once the command has ended.
    pub fn debug_answer(&mut self, a: DebugAns) {
        if let Run::Debug(j) = &mut self.run {
            j.answer(a);
        }
    }

    /// `CMD` (LINK-34): the line as the terminal's command line runs it (`cmd::run`: the same commands, checks and
    /// refusals), then its first output.
    #[inline(never)]
    fn command<S: ChannelStore>(&mut self, app: &mut App, st: &S, dev: &Device, live: &LiveAll, p: &[u8], o: &mut Out) -> Status {
        self.run = Run::Off;
        app.cmd_by = self.by; // XB-20.6: `xb start` over the link logs which port
        let ran = cmd::run(app, st, dev, p, false);
        app.cmd_by = crate::remote::BY_TERM;
        let r = match ran {
            Ok(Done::Nothing) => Run::Off,
            Ok(Done::Said(m)) => {
                o.put(&[0]);
                o.put(m.as_bytes());
                o.put(b"\n");
                return Status::Ok;
            }
            Ok(Done::List(l)) => Run::List(l, 0),
            Ok(Done::Dump) => Run::Dump(DumpPos::default()),
            Ok(Done::Debug(j)) => Run::Debug(j),
            Ok(Done::Load | Done::SatPaste) => {
                return o.say(b"load: not over the link; write the records, or load in the terminal");
            }
            Err(m) => {
                return o.say(m.as_bytes());
            }
        };
        self.run = r;
        self.more(app, st, dev, live, o);
        Status::Ok
    }

    /// The running command's next whole lines, as many as fit: the "more" byte, then the text.
    #[inline(never)]
    fn more<S: ChannelStore>(&mut self, app: &mut App, st: &S, dev: &Device, live: &LiveAll, o: &mut Out) {
        let flag = o.n;
        o.put(&[0]);
        let mut l = Line::new();
        loop {
            let was = self.run;
            let got = match &mut self.run {
                Run::Off => false,
                Run::List(List::UiTexts, i) => {
                    let g = crate::uistate::line_all(app, st, dev, live, true, *i, &mut l); // LINK-19.5
                    *i += 1;
                    g
                }
                Run::List(list, i) => {
                    let g = cmd::list_line(app, st, dev, live, *list, *i, &mut l);
                    *i += 1;
                    g
                }
                Run::Dump(pos) => cmd::dump_line(app, st, dev, pos, &mut l),
                Run::Debug(j) => match j.line(self.now, &mut l) {
                    Step::Line => true,
                    Step::Wait => {
                        o.a[flag] = 1; // the firmware hasn't answered yet: MORE again
                        return;
                    }
                    Step::Over => false,
                },
            };
            if !got {
                self.run = Run::Off;
                return;
            }
            let room = MAX_PAYLOAD - o.n;
            if l.len() + 1 > room && o.n > flag + 1 {
                self.run = was; // this line goes in the next answer
                o.a[flag] = 1;
                return;
            }
            o.put(&l.as_bytes()[..l.len().min(room - 1)]); // a line longer than any answer is cut
            o.put(b"\n");
        }
    }

    /// `HELLO`: the protocol, the largest payload, and whether this session may go on (0: `AUTH` first).
    /// `SSB_WRITE` (LINK-73, HF-18): the SSB patch in records, each step queued for the store's owner, which alone
    /// writes the region. Only the known stock patch is taken: the radio's on-screen question for another one (D15)
    /// isn't asked over the link, so an unknown hash is refused before anything is erased.
    #[inline(never)]
    fn ssb_write<S: ChannelStore>(&mut self, st: &S, p: &[u8], o: &mut Out) -> Status {
        use crate::data::SsbWrite;
        use ferrite_core::link::ssb::*;
        let d = st.data();
        let w = match p {
            [CHECK] => {
                if d.busy() {
                    return Status::Busy;
                }
                match d.ssb() {
                    Some(have) => {
                        o.put(&[1]);
                        o.put(&have.sha);
                    }
                    None => o.put(&[0]),
                }
                return Status::Ok;
            }
            [BEGIN, l0, l1, l2, l3, sha @ ..] if sha.len() == 32 => {
                let len = le32(&[*l0, *l1, *l2, *l3]);
                if !ferrite_core::ssb::len_valid(len) {
                    return Status::BadArg;
                }
                let want = ferrite_core::ssb::Patch { len, sha: sha.try_into().unwrap() };
                if want.sha != ferrite_core::ssb::KNOWN_SHA256 {
                    return o.say(b"ssb: not the stock patch Ferrite knows");
                }
                if d.layout_found() != 0 {
                    return o.say(b"ssb: finish the update in Ferrite Console first");
                }
                if d.ssb() == Some(want) {
                    self.ssb = None;
                    o.put(&[1]); // stored already: nothing written (flash wear)
                    return Status::Ok;
                }
                if !d.ssb_write(SsbWrite::Begin) {
                    return Status::Busy;
                }
                self.ssb = Some(want);
                o.put(&[0]);
                return Status::Ok;
            }
            [PROGRAM, o0, o1, bytes @ ..] => {
                let Some(want) = self.ssb else { return Status::BadArg };
                let off = u16::from_le_bytes([*o0, *o1]);
                if !piece_ok(off as u32, bytes, want.len) {
                    return Status::BadArg;
                }
                let mut b = [0xFFu8; PROGRAM_MAX];
                b[..bytes.len()].copy_from_slice(bytes);
                SsbWrite::Program { off, len: bytes.len() as u8, bytes: b }
            }
            [FINISH] => {
                let Some(want) = self.ssb else { return Status::BadArg };
                if !d.ssb_write(SsbWrite::Finish(want)) {
                    return Status::Busy;
                }
                self.ssb = None;
                return Status::Ok;
            }
            _ => return Status::BadArg,
        };
        if d.ssb_write(w) { Status::Ok } else { Status::Busy }
    }

    #[inline(never)]
    fn hello<S: ChannelStore>(&mut self, app: &App, st: &S, dev: &Device, p: &[u8], o: &mut Out) -> Status {
        self.hellos = self.hellos.wrapping_add(1);
        // LINK-51: the first reserved byte's bit 0 asks for compression; granted while the shared block is free
        self.lz = p.get(1).is_some_and(|b| b & 1 != 0) && self.lz_free;
        self.audio = 0; // LINK-13.5: listening ends with the session
        o.put(&[PROTOCOL, MAX_PAYLOAD as u8, self.authorised(app) as u8]);
        o.text(VERSION.as_bytes());
        o.put(&[build_byte(app, dev)]); // LINK-35, TX-48, SELF-5.1
        // LINK-35.2 (decision 385): only what differs by build or session; everything else every radio has
        use ferrite_core::link::caps;
        let lz = if self.lz { caps::LZ } else { 0 };
        let audio = if self.by == crate::remote::BY_CABLE && link_audio!() { caps::AUDIO } else { 0 };
        let cmds = if cfg!(feature = "line-cmds") { caps::LINE_CMDS } else { 0 };
        o.put(&[lz | audio | cmds]);
        layouts(st, o); // LINK-62
        o.put(&lists_gen(st).to_le_bytes()); // LINK-71
        // The radio's model after it (ferrite_core::model::MODEL.id), on every radio but the RT-950 Pro: its answer
        // stays as it was, so no byte there means id 1. LINK-35.3: a flavoured build (ferrite_ui::fonts::FLAVOUR,
        // Ferrite XL's "xl") names its flavour after the model byte, which it then always sends; a radio's standard
        // build sends neither, and older Consoles read nothing past the model byte.
        let flavour = ferrite_ui::fonts::FLAVOUR;
        if ferrite_core::model::MODEL.id != 1 || !flavour.is_empty() {
            o.put(&[ferrite_core::model::MODEL.id]);
        }
        if !flavour.is_empty() {
            o.text(flavour.as_bytes());
        }
        Status::Ok
    }

    /// `AUTH`: the radio's PIN over Bluetooth (LINK-31). The cable and a session with no PIN lock need none.
    fn auth(&mut self, app: &mut App, p: &[u8]) -> Status {
        if self.authorised(app) {
            return Status::Ok;
        }
        match app.remote_pin(p) {
            RemotePin::Ok => {
                self.pin_ok = true;
                Status::Ok
            }
            RemotePin::Wrong => Status::Refused,
            RemotePin::Wait(_) => Status::Busy,
        }
    }

    /// Whether this session's writes go ahead (LINK-9: refused after BACK until `END`; LINK-28: `busy` while the
    /// other port's session is mid-write).
    fn may_write(&mut self, _app: &mut App) -> Status {
        if self.cancelled {
            return Status::Cancelled;
        }
        if self.other_writing {
            return Status::Busy;
        }
        Status::Ok
    }

    fn begin(&mut self, app: &mut App, p: &[u8]) -> Status {
        let Some(b) = p.get(..2) else { return Status::BadArg };
        (self.session, self.total, self.done) = (true, u16::from_le_bytes([b[0], b[1]]), 0);
        app.link_write_progress();
        Status::Ok
    }

    fn end(&mut self, app: &mut App) {
        if self.session {
            app.link_write_done();
        }
        (self.session, self.cancelled, self.asm_len) = (false, false, 0);
    }

    #[inline(never)]
    fn handle_phased_iq<S: ChannelStore>(&mut self, app: &mut App, st: &S, keyed: bool, p: &[u8], o: &mut Out) -> Status {
        match p {
            [0] => {
                app.phased.streaming = false;
                self.phased = Some((false, 0, 0));
                app.redraw_all();
                Status::Ok
            }
            [1, c0, c1, r0, r1] => {
                let center = u16::from_le_bytes([*c0, *c1]).clamp(300, 2500);
                let rate_raw = u16::from_le_bytes([*r0, *r1]);
                let bfp4 = (rate_raw & ferrite_core::phased::RATE_FLAG_BFP4) != 0;
                let rate = rate_raw & !ferrite_core::phased::RATE_FLAG_BFP4;
                let r = if rate >= 1000 { 1000 } else if rate >= 500 { 500 } else { 250 };
                app.phased.streaming = true;
                app.phased.over_bt = self.by != crate::remote::BY_CABLE;
                app.phased.center_hz = center;
                app.phased.rate_hz = r;
                app.phased.pkts = 0;
                app.phased.drops = 0;
                self.phased = Some((true, center, r | if bfp4 { ferrite_core::phased::RATE_FLAG_BFP4 } else { 0 }));
                app.redraw_all();
                Status::Ok
            }
            [2, f0, f1, f2, f3, c0, c1, r0, r1, agc, flags] => {
                let freq_hz = u32::from_le_bytes([*f0, *f1, *f2, *f3]).clamp(150_000, 520_000_000);
                let center = u16::from_le_bytes([*c0, *c1]).clamp(300, 2500);
                let rate_raw = u16::from_le_bytes([*r0, *r1]);
                let bfp4 = (*flags & 2) != 0 || (rate_raw & ferrite_core::phased::RATE_FLAG_BFP4) != 0;
                let rate = rate_raw & !ferrite_core::phased::RATE_FLAG_BFP4;
                let r = if rate >= 1000 { 1000 } else if rate >= 500 { 500 } else { 250 };
                app.phased_atomic_tune(freq_hz, center, r, *agc, (*flags & 1) != 0, self.by != crate::remote::BY_CABLE);
                self.phased = Some((true, center, r | if bfp4 { ferrite_core::phased::RATE_FLAG_BFP4 } else { 0 }));
                Status::Ok
            }
            [3, flags, d0, d1, snr, ble_rssi] => {
                app.phased.ref_state = if (*flags & 1) != 0 { 2 } else if (*flags & 2) != 0 { 1 } else { 0 };
                app.phased.ref_df_01hz = i16::from_le_bytes([*d0, *d1]);
                app.phased.ref_snr_db = *snr;
                app.phased.ble_rssi_neg = *ble_rssi;
                app.redraw_all();
                Status::Ok
            }
            [4] => phased_pnt(app, st.data().fix(), st.data().fix_alt_dm(), o),
            [5, burst, g0, g1] => {
                let gap = u16::from_le_bytes([*g0, *g1]);
                if let Some(pace) = ferrite_core::link::BtPace::new(*burst as u32, gap as u32) {
                    self.bt_pace = Some(pace);
                    Status::Ok
                } else {
                    Status::BadArg
                }
            }
            [6, 0] => {
                self.bfo_req = Some((0, 0, 0, false));
                Status::Ok
            }
            [6, f0, f1, f2, f3, o0, o1, r0, r1] => {
                let freq_hz = u32::from_le_bytes([*f0, *f1, *f2, *f3]);
                let off_hz = i16::from_le_bytes([*o0, *o1]);
                let reg36 = u16::from_le_bytes([*r0, *r1]);
                self.bfo_req = Some((freq_hz, off_hz, reg36, true));
                Status::Ok
            }
            [7] => {
                o.put(&app.phased.bfo_stat);
                Status::Ok
            }
            [8, 0] => {
                self.subhz_req = Some((0, 0));
                Status::Ok
            }
            [8, f0, f1, f2, f3, m, gain, pa, flags] => {
                let freq_hz = u32::from_le_bytes([*f0, *f1, *f2, *f3]);
                let flea = (*flags & 2) != 0;
                if !flea && self.by != crate::remote::BY_CABLE && !self.trusted {
                    Status::Refused
                } else if !(18_000_000..=520_000_000).contains(&freq_hz) {
                    Status::BadArg
                } else {
                    let packed = (*m as u32)
                        | (((*gain & 0x7F) as u32) << 8)
                        | ((*pa as u32) << 16)
                        | (((*flags | 1) as u32) << 24);
                    self.subhz_req = Some((freq_hz, packed));
                    Status::Ok
                }
            }
            [9, 0] => {
                self.set_aux_dig_abort_reason(1);
                if self.by == crate::remote::BY_CABLE && !voice_tx_request_close(1) && voice_tx_armed_idle() {
                    voice_tx_finish_and_clear(0, 1);
                }
                Status::Ok
            }
            [9, mode, pf, f0, f1, f2, f3, m0, p0, p1, rest @ ..] => {
                let freq_hz = u32::from_le_bytes([*f0, *f1, *f2, *f3]);
                let flea = (*pf & 0x80) != 0;
                let is_usb_voice = *mode == 6 && rest.get(4).is_some_and(|&fl| (fl & 0x40) != 0);
                if !flea && self.by != crate::remote::BY_CABLE && !self.trusted {
                    Status::Refused
                } else if *mode > 10 || !(18_000_000..=520_000_000).contains(&freq_hz) {
                    Status::BadArg
                } else if keyed
                    || voice_tx_consuming()
                    || (!is_usb_voice && voice_tx_armed_idle())
                    || aux_dig_radio_full()
                    || self.aux_dig_req.as_ref().is_some_and(|r| r.freq_hz != 0)
                {
                    Status::Busy
                } else if let Some(gen) = aux_dig_try_reserve() {
                    if is_usb_voice && self.by == crate::remote::BY_CABLE && !voice_tx_mark_pending_start() {
                        aux_dig_release_owner(gen);
                        Status::Busy
                    } else {
                        self.set_aux_dig(freq_hz, *mode, *pf, *m0, u16::from_le_bytes([*p0, *p1]), rest, gen);
                        Status::Ok
                    }
                } else {
                    Status::Busy
                }
            }
            [10, f0, f1, f2, f3] => {
                let freq_hz = u32::from_le_bytes([*f0, *f1, *f2, *f3]);
                if !(18_000_000..=30_000_000).contains(&freq_hz) {
                    Status::BadArg
                } else {
                    self.hf_prealign_hz = Some(freq_hz);
                    Status::Ok
                }
            }
            [11] => {
                o.put(&app.phased.cal_stat);
                Status::Ok
            }
            [11, d0, d1] => {
                let d = i16::from_le_bytes([*d0, *d1]).clamp(-2_000, 2_000);
                self.wspr_drift_req = Some(d);
                Status::Ok
            }
            [12, on] => {
                self.tone_cal_req = Some(*on != 0);
                Status::Ok
            }
            [13] => {
                if voice_tx_consuming() {
                    Status::Busy
                } else {
                    voice_tx_clear();
                    o.put(&0u16.to_le_bytes());
                    Status::Ok
                }
            }
            [13, samples @ ..] => {
                if self.by != crate::remote::BY_CABLE && !self.trusted {
                    Status::Refused
                } else {
                    let used = voice_tx_push_meta(samples, Some(self.now));
                    o.put(&used.to_le_bytes());
                    Status::Ok
                }
            }
            [14, op, rest @ ..] => ft8_remote_ctl(app, *op, rest, o),
            [15, op, rest @ ..] => wspr_remote_ctl(app, *op, rest, o),
            [16, op, rest @ ..] => scatter_remote_ctl(app, *op, rest, o),
            [17, op, rest @ ..] => sat_remote_ctl(app, self.by == crate::remote::BY_CABLE || self.trusted, *op, rest, o),
            [18, idx] => band_jump_ctl(app, *idx, o),
            [19, op, rest @ ..] => sync_ctl(app, *op, rest, o),
            [20, pwr] => rad950_tx_pwr_ctl(app, *pwr, o),
            [21, bw] => rad950_rx_bw_ctl(app, *bw, o),
            [22] | [22, 0] => {
                let mut snap = [0u8; VOICE_DIAG_BYTES];
                voice_tx_diag_read(&mut snap);
                o.put(&snap);
                Status::Ok
            }
            [22, 1, r0, r1, r2, r3, n0, n1, n2, n3, flags] => {
                if self.by != crate::remote::BY_CABLE && !self.trusted {
                    Status::Refused
                } else {
                    let run_id = u32::from_le_bytes([*r0, *r1, *r2, *r3]);
                    let expected_n = u32::from_le_bytes([*n0, *n1, *n2, *n3]);
                    if voice_tx_arm(run_id, expected_n, *flags) {
                        o.put(&run_id.to_le_bytes());
                        Status::Ok
                    } else {
                        Status::Busy
                    }
                }
            }
            [22, 2] => {
                if self.by != crate::remote::BY_CABLE && !self.trusted {
                    Status::Refused
                } else if voice_tx_cancel_arm() {
                    Status::Ok
                } else {
                    Status::Busy
                }
            }
            _ => Status::BadArg,
        }
    }

    /// `req` queues a store op, `own` reads your own ACARS frequencies (LINK-74).
    #[inline(never)]
    fn write(&mut self, app: &mut App, req: &dyn Fn(Op) -> bool, own: &dyn Fn() -> [u32; crate::acars::OWN], p: &[u8], o: &mut Out) -> Status {
        if p.len() < 7 {
            return Status::BadArg;
        }
        let (w, idx, off, total) = (p[0], le16(&p[1..]), le16(&p[3..]), le16(&p[5..]));
        let data = &p[7..];
        if total as usize > RECORD_MAX || off as usize + data.len() > total as usize {
            return Status::BadArg;
        }
        if off == 0 {
            (self.asm_key, self.asm_len) = ((w, idx, total), 0);
        } else if self.asm_key != (w, idx, total) || off != self.asm_len {
            return Status::BadArg; // parts in order, of one record
        }
        self.asm[off as usize..off as usize + data.len()].copy_from_slice(data);
        self.asm_len = off + data.len() as u16;
        if self.asm_len < total {
            return Status::Ok;
        }
        self.asm_len = 0;
        let rec = &self.asm[..total as usize];
        // LINK-21, LINK-3: the records bigger than a frame; a channel, zone or preset goes by `WRITE_MANY`
        let s = match w {
            what::SETTINGS if idx == 0 => apply_settings(app, rec),
            what::APRS if idx == 0 => sub::aprs_apply(app, rec, o), // LINK-43
            what::RADIO if idx == 0 => radio_apply(app, rec), // LINK-66
            what::ACARS_OWN if idx == 0 => acars_own_apply(app, req, own, rec, o), // LINK-74
            _ => Status::Refused,
        };
        if s == Status::Ok && self.session {
            self.done = self.done.saturating_add(1);
        }
        s
    }

    /// `WRITE_MANY` (LINK-41): what, then records as `READ_MANY` gives them. The whole frame is checked first (a
    /// malformed one changes nothing); then the records wait in `asm` for [`Session::many_step`]. A `WRITE` half
    /// assembled is dropped.
    fn write_many(&mut self, p: &[u8]) -> Status {
        let Some((&w, recs)) = p.split_first() else { return Status::BadArg };
        if !matches!(w, what::CHANNEL | what::ZONE | what::PRESET | what::CONTACT | what::POSITION | what::QUICK | what::WAYPOINT | what::DTMF | what::PAGER_NAME | what::PRESET_SKIPS | what::SAT | what::SAT_INFO) {
            return Status::BadArg; // the settings are one record, larger than a frame: WRITE
        }
        let mut r = recs;
        while let Some(&l) = r.get(2) {
            let Some(rest) = r.get(3 + l as usize..) else { return Status::BadArg };
            r = rest;
        }
        if !r.is_empty() || recs.is_empty() {
            return Status::BadArg;
        }
        self.asm[..recs.len()].copy_from_slice(recs);
        self.asm_len = 0;
        self.many = Some(Many { seq: 0, what: w, len: recs.len() as u8, at: 0, done: 0 });
        Status::Ok
    }

    /// The next record of a `WRITE_MANY`, applied (LINK-22's checks, LINK-9's count):
    /// None while more follow; else the answer's length: the status, how many were applied, and a refusal's
    /// reason.
    fn many_step<S: ChannelStore>(&mut self, app: &mut App, st: &S, a: &mut [u8; MAX_PAYLOAD]) -> Option<usize> {
        let mut m = self.many?;
        let mut o = Out { a, n: 2 };
        let s = if self.cancelled {
            Status::Cancelled
        } else {
            let at = m.at as usize;
            let (idx, l) = (le16(&self.asm[at..]), self.asm[at + 2] as usize);
            let s = apply(app, st, m.what, idx, &self.asm[at + 3..at + 3 + l], &mut o);
            if s == Status::Ok {
                (m.done, m.at) = (m.done + 1, (at + 3 + l) as u8);
                if self.session {
                    self.done = self.done.saturating_add(1);
                }
            }
            s
        };
        if s == Status::Ok && m.at < m.len {
            self.many = Some(m);
            return None;
        }
        self.many = None;
        (o.a[0], o.a[1]) = (s as u8, m.done);
        Some(if s == Status::Invalid { o.n } else { 2 })
    }

    fn delete<S: ChannelStore>(&mut self, app: &mut App, st: &S, p: &[u8]) -> Status {
        if p.len() < 3 {
            return Status::BadArg;
        }
        let (w, idx) = (p[0], le16(&p[1..]));
        match w {
            what::CHANNEL if idx < MAX_CHANNELS => {
                if crate::term::radio_channel(app) == Some(idx) {
                    return Status::Busy; // open in the radio's editor (TERM-17's rule here too)
                }
                if st.get(idx).is_none() {
                    return Status::NotFound;
                }
                app.delete_channel(idx, st);
                Status::Ok
            }
            what::ZONE if idx < st.zones() => {
                let s = request(st, Op::DeleteZone(idx));
                if s == Status::Ok {
                    app.zone_deleted(idx); // CHAN-12.1, as the radio's own delete
                }
                s
            }
            what::PRESET if idx < st.data().presets() as u16 => request(st, Op::DeletePreset(idx as u8)),
            what::ZONE | what::PRESET => Status::NotFound,
            _ => Status::BadArg,
        }
    }
}

/// Where a byte from the cable goes (TERM-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Term,
    Link,
}

/// TERM-2: the cable port setting (0 9 2 3: auto, link, terminal) decides; in auto a link frame (its
/// 0x00 delimiter: the web app sends one before its first frame) takes the port, and keeps it while frames
/// keep coming ([`ACTIVE_MS`]); anything else is the terminal's, which starts on a typed Enter.
pub fn route(cable_port: u8, link_active: bool, b: u8) -> Route {
    match cable_port {
        1 => Route::Link,
        2 => Route::Term,
        _ if link_active || b == 0 => Route::Link,
        _ => Route::Term,
    }
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

/// LINK-19: `UI`'s what (0-4) as the terminal's `ui` lists.
static UI_LISTS: [List; 5] = [List::Ui, List::UiKeys, List::UiStatus, List::UiTexts, List::UiRadio];

/// The earliest and latest clock `CLOCK` takes (2020 to 2099).
const CLOCK_RANGE: core::ops::Range<u32> = 1_577_836_800..4_102_444_800;

/// `CLOCK` (LINK-65, GPS-23, SAT-3): UTC seconds set the clock as 0 6 6 does by hand; the answer is the clock now
/// and its source.
fn clock(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    let (now, src) = match p {
        [] => match app.sat_now() {
            Some(t) => (t, if app.sat.by_gps { 1 } else { 2 }),
            None => (0, 0),
        },
        [a, b, c, d] => {
            let t = u32::from_le_bytes([*a, *b, *c, *d]);
            if !CLOCK_RANGE.contains(&t) {
                return Status::BadArg;
            }
            app.set_clock_by_link(t);
            (t, 2)
        }
        _ => return Status::BadArg,
    };
    o.put(&now.to_le_bytes());
    o.put(&[src]);
    Status::Ok
}

/// `COOP_RX` (`LINK-73`): a browser's local cooperative receiver host polls the result of the last completed
/// RAD950 receive slot. The payload has no caller-controlled sizes and remains below the Link frame limit even
/// with all eight decoded frames plus the 92-byte four-bit LLR candidate.
fn coop_rx(app: &App, p: &[u8], o: &mut Out) -> Status {
    if !p.is_empty() {
        return Status::BadArg;
    }

    const VERSION: u8 = 1;
    const UTC_READY: u8 = 1 << 0;
    const ARMED: u8 = 1 << 1;
    const REPORT: u8 = 1 << 2;
    const SOFT: u8 = 1 << 3;

    let Some(h) = app.rad950_host() else {
        o.put(&[VERSION, 0]);
        o.put(&0u32.to_le_bytes());
        o.put(&0u32.to_le_bytes());
        o.put(&0u32.to_le_bytes());
        o.put(&[0]);
        return Status::Ok;
    };

    let armed = app.rad950_open() && h.coop_bluetooth_armed();
    let current_slot = if h.utc_ready() { h.utc_sec - h.utc_sec % ferrite_core::rad950::SLOT_S } else { 0 };
    // A host polls every receive guard. Do not revive an old report after Capture is toggled off and on again.
    let report = armed
        .then_some(h.last_coop)
        .flatten()
        .filter(|r| current_slot <= r.utc_slot.saturating_add(ferrite_core::rad950::SLOT_S));
    let mut flags = if h.utc_ready() { UTC_READY } else { 0 };
    if armed {
        flags |= ARMED;
    }
    if report.is_some() {
        flags |= REPORT;
    }
    if report.is_some_and(|r| r.soft.is_some()) {
        flags |= SOFT;
    }

    o.put(&[VERSION, flags]);
    o.put(&current_slot.to_le_bytes());
    o.put(&report.map_or(0, |r| r.utc_slot).to_le_bytes());
    o.put(&report.map_or(0, |r| r.dial_hz).to_le_bytes());
    let n = report.map_or(0, |r| r.decoded_len.min(ferrite_core::rad950::urad950::MAX_DECODED as u8));
    o.put(&[n]);
    let Some(report) = report else { return Status::Ok };

    for d in &report.decoded[..n as usize] {
        o.put(&d.frame.pack_u64().to_le_bytes());
        o.put(&d.audio_hz.to_le_bytes());
        o.put(&d.time_offset_ms.to_le_bytes());
        o.put(&[d.snr_db as u8]);
    }
    if let Some(soft) = report.soft {
        o.put(&soft.audio_hz.to_le_bytes());
        o.put(&soft.time_offset_ms.to_le_bytes());
        o.put(&[soft.snr_db as u8]);
        o.put(&soft.sync_score.to_le_bytes());
        o.put(&soft.llrs_4bit);
    }
    Status::Ok
}

/// `RAD950_TX` (`0x65`, cable-only): stage an immediate 110-symbol RAD950 4-FSK burst from a USB-connected
/// `rad950-node --backend rt950` host. Payload: `rf_freq_10hz: u32 LE` + `power: u8` (`0..=2`, `0xFF` = radio
/// default) + 28 bytes of packed 2-bit tones (LSB-first, 110 symbols).
fn rad950_tx_link(app: &mut App, p: &[u8]) -> Status {
    const PACKED_TONES: usize = ferrite_core::rad950::urad950::N_SYMBOLS.div_ceil(4); // 28 bytes
    if p.len() != 5 + PACKED_TONES {
        return Status::BadArg;
    }
    let Some(h) = app.rad950_host_mut() else {
        return Status::Invalid;
    };
    if h.tx_in_flight || h.pending_link_tx.is_some() {
        return Status::Busy;
    }
    let rf_freq = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
    let power = if p[4] == 0xFF { h.profile.tx_power } else { p[4].min(2) };
    let mut tones = [0u8; ferrite_core::rad950::urad950::N_SYMBOLS];
    for (i, t) in tones.iter_mut().enumerate() {
        *t = (p[5 + (i >> 2)] >> ((i & 3) * 2)) & 0x03;
    }
    h.pending_link_tx = Some((rf_freq, power, tones));
    Status::Ok
}

fn request<S: ChannelStore>(st: &S, op: Op) -> Status {
    if st.data().request(op) {
        Status::Ok
    } else {
        Status::Busy
    }
}

/// An answer's payload being written: after the status byte.
struct Out<'a> {
    a: &'a mut [u8; MAX_PAYLOAD],
    n: usize,
}

impl Out<'_> {
    /// `Invalid` and its reason, from the text pack (UPD-22, ferrite#470: as `ZONE_FULL`); without the pack, the
    /// terminal's line saying it is missing.
    #[inline(never)]
    fn invalid(&mut self, why: crate::text::Txt) -> Status {
        self.say(crate::text::load(why).or(crate::term::cmd::NO_PACK))
    }

    /// `Invalid` and its reason.
    #[inline(never)]
    fn say(&mut self, why: &[u8]) -> Status {
        self.put(why);
        Status::Invalid
    }

    #[inline(never)] // one copy, not one at each of its many callers (size review #9)
    fn put(&mut self, b: &[u8]) {
        let k = b.len().min(MAX_PAYLOAD - self.n);
        self.a[self.n..self.n + k].copy_from_slice(&b[..k]);
        self.n += k;
    }

    /// A length byte, then the text.
    fn text(&mut self, t: &[u8]) {
        self.put(&[t.len().min(255) as u8]);
        self.put(t);
    }
}

/// `KEY` takes this radio's own keys past the RT-950's codes (the RM-08's, `link::key::LAST_REMOTE`). A constant: the
/// RT-950 Pro's check folds away.
const OWN_KEYS: bool = ferrite_core::link::key::LAST_REMOTE > ferrite_core::link::key::LAST_CODE;

/// `KEY`: a keypad or side key, or the knob (LINK-19), or remote PTT (LINK-20).
#[inline(never)]
fn key<S: ChannelStore>(app: &mut App, st: &S, by: u8, now: u32, p: &[u8], o: &mut Out) -> Status {
    use crate::remote::{KeyRefusal, Press};
    use ferrite_core::link::key as k;
    let res = match (p.first().copied(), p.get(1).copied(), p.len()) {
        // the keypad's codes, and the RM-08's own past the PTTs' (never 22-26: remote PTT is LINK-20's)
        (Some(c), Some(a), 2) if c <= k::LAST_CODE || OWN_KEYS && c > ferrite_core::keys::CODE_PTT_VFO && c <= k::LAST_REMOTE => match Press::of(a) {
            Some(how) => keypad(app, st, |app| app.remote_press(c, how, by, now, st)),
            None => Err(KeyRefusal::Invalid("")),
        },
        (Some(k::KNOB), Some(n), 2) => keypad(app, st, |app| app.remote_knob(n as i8, now, st)),
        (Some(k::PTT), ..) => return remote_ptt(app, st, by, now, p, o),
        _ => return Status::BadArg,
    };
    match res {
        Ok(()) => Status::Ok,
        Err(KeyRefusal::Busy) => Status::Busy,
        Err(KeyRefusal::Invalid("")) => Status::BadArg,
        Err(KeyRefusal::Invalid(why)) => {
            o.say(why.as_bytes())
        }
    }
}

/// A remote key waits for the store as every other request does (a key may write a channel); `KEY` alone is
/// handled without waiting for it (LINK-20's keepalives), so the wait is a `busy` here.
fn keypad<S: ChannelStore>(app: &mut App, st: &S, f: impl FnOnce(&mut App) -> Result<(), crate::remote::KeyRefusal>) -> Result<(), crate::remote::KeyRefusal> {
    if app.write_pending() || st.data().busy() {
        return Err(crate::remote::KeyRefusal::Busy);
    }
    f(app)
}

/// `KEY` (LINK-20): remote PTT.
///
/// LINK-28: one keyer at a time. `on` and keepalives from the port that didn't key are refused; `off` from either
/// port unkeys (stopping a transmission is always allowed).
fn remote_ptt<S: ChannelStore>(app: &mut App, st: &S, by: u8, now: u32, p: &[u8], o: &mut Out) -> Status {
    let res = match Ptt::decode(p) {
        None => return Status::BadArg,
        Some(Ptt::Off) => {
            app.remote_unkey(RemoteEnd::Off, now, st);
            return Status::Ok;
        }
        Some(Ptt::On(slot)) => app.remote_key(slot, by, now, st).map(|s| o.put(&[s])),
        Some(Ptt::Alive) => app.remote_keepalive(by, now),
    };
    match res {
        Ok(()) => Status::Ok,
        Err(why) => {
            o.say(why.as_bytes())
        }
    }
}

/// `FRAME` (LINK-83, Hybrid mode): one AX.25 frame for the radio to send, in parts as `WRITE` sends a record
/// (total, offset, bytes), queued when the last arrives. Only from the session that subscribed to frames: the radio's
/// own engine is quiet only once the app says it is the one sending (KISS-10's reason: never two engines). The
/// session's access (the PIN on Bluetooth, LINK-30) is checked before any request reaches here.
#[inline(never)]
fn frame(app: &mut App, s: &Session, dev: &Device, p: &[u8], o: &mut Out) -> Status {
    if !dev.tx_built {
        return o.invalid(txt!("receive-only build: no transmit"));
    }
    // KISS-10: one engine. KISS already carries the app's frames, so this path waits for it to go off.
    if app.set.kiss_on() {
        return o.invalid(txt!("KISS on: one engine at a time"));
    }
    if !s.sub.frames() || !app.link_frames.owns(s.by) {
        return o.invalid(txt!("Hybrid mode off: subscribe to frames first"));
    }
    // PWR-24: nothing goes out in Low Power Mode, so a frame is refused rather than held until the mode's end (the
    // APRS task drops one that was already queued, as it drops KISS's).
    if app.low_power() {
        return o.invalid(txt!("Low Power Mode: nothing is sent"));
    }
    if p.len() < 5 {
        return Status::BadArg;
    }
    match app.link_frames.part(le16(p), le16(&p[2..]), &p[4..]) {
        crate::frames::Part::Have(n) => {
            o.put(&n.to_le_bytes());
            Status::Ok
        }
        crate::frames::Part::Busy => Status::Busy, // one already waits: the same part again once it has gone
        crate::frames::Part::Bad => Status::BadArg,
    }
}

/// `SLOT` (LINK-33): the slot, then optionally a mask and its fields; the slot after, or `invalid` and the reason
/// (nothing changed).
#[inline(never)]
fn slot<S: ChannelStore>(app: &mut App, st: &S, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::slot as m;
    let Some(&s) = p.first().filter(|&&s| (s as usize) < ferrite_core::msg::SLOTS) else { return Status::BadArg };
    let mask = p.get(1).copied().unwrap_or(0);
    let mut c = crate::slotctl::SlotChange { vfo: mask & m::VFO != 0, active: mask & m::ACTIVE != 0, ..Default::default() };
    // the fields the mask names, in this order, little-endian: (its bit, its bytes); the offset is two
    const FIELDS: [(u8, usize); 7] = [(m::FREQ, 4), (m::MODE, 1), (m::POWER, 1), (m::RX_TONE, 2), (m::TX_TONE, 2), (m::OFFSET, 4), (m::OFFSET, 1)];
    let mut v = [None; 7];
    let mut f = p.get(2..).unwrap_or(&[]);
    for (k, &(bit, n)) in FIELDS.iter().enumerate() {
        if mask & bit != 0 {
            let Some(b) = f.get(..n) else { return Status::BadArg };
            v[k] = Some(b.iter().rev().fold(0u32, |v, &x| v << 8 | x as u32));
            f = &f[n..];
        }
    }
    if !f.is_empty() || v[6].is_some_and(|split| split > 1) {
        return Status::BadArg;
    }
    (c.freq, c.mode, c.power) = (v[0], v[1].map(|x| x as u8), v[2].map(|x| x as u8));
    (c.rx_tone, c.tx_tone) = (v[3].map(|x| x as u16), v[4].map(|x| x as u16));
    c.offset = v[5].zip(v[6]).map(|(o, split)| (o as i32, split == 1));
    if !c.is_empty() {
        if let Err(why) = app.slot_apply(s, &c, st) {
            return o.say(why.as_bytes());
        }
    }
    let g = app.slot_state(s);
    o.put(&[s, g.active as u8]);
    o.put(&g.channel.unwrap_or(0xFFFF).to_le_bytes());
    o.put(&g.freq.to_le_bytes());
    o.put(&[g.mode, g.power]);
    o.put(&g.rx_tone.to_le_bytes());
    o.put(&g.tx_tone.to_le_bytes());
    o.put(&g.offset.to_le_bytes());
    let flags = if g.split { m::SPLIT } else { 0 } | if g.aprs { m::APRS } else { 0 } | if g.scanning { m::SCANNING } else { 0 };
    o.put(&[flags]);
    Status::Ok
}

/// `TUNE` (LINK-68): the slot, the op and its argument; the slot after as `SLOT` reads it, or `invalid` and the
/// reason (nothing changed).
#[inline(never)]
fn tune<S: ChannelStore>(app: &mut App, st: &S, p: &[u8], o: &mut Out) -> Status {
    use crate::slotctl::Tune;
    use ferrite_core::link::tune as t;
    let (s, op, arg) = match p {
        [s, op, arg @ ..] if (*s as usize) < ferrite_core::msg::SLOTS => (*s, *op, arg),
        _ => return Status::BadArg,
    };
    let u16_arg = || <[u8; 2]>::try_from(arg).ok().map(u16::from_le_bytes);
    let i8_arg = |max: i8| match arg {
        &[v] if v as i8 != 0 && (v as i8).unsigned_abs() <= max as u8 => Some(v as i8),
        _ => None,
    };
    let what = match op {
        t::CHANNEL => u16_arg().map(Tune::Channel),
        t::STEP => i8_arg(100).map(Tune::Step),
        t::GROUP => i8_arg(20).map(Tune::Group),
        t::ZONE => u16_arg().map(Tune::Zone),
        t::SCAN => match arg {
            &[on @ (0 | 1)] => Some(Tune::Scan(on == 1)),
            _ => None,
        },
        t::QUIET => match arg {
            &[q @ 0..=2] => Some(Tune::Quiet(q)),
            _ => None,
        },
        _ => None,
    };
    let Some(what) = what else { return Status::BadArg };
    if let Err(why) = app.slot_tune(s, what, st) {
        return o.say(why.as_bytes());
    }
    slot(app, st, &[s], o)
}

#[inline(never)]
fn info<S: ChannelStore>(app: &App, st: &S, dev: &Device, o: &mut Out) -> Status {
    o.text(VERSION.as_bytes());
    o.put(&st.count().to_le_bytes());
    o.put(&st.zones().to_le_bytes());
    o.put(&[st.data().presets()]);
    o.put(&(settings_record(app, &mut Window { b: &mut [], from: 0, n: 0 }) as u16).to_le_bytes());
    o.put(&[app.set.region]);
    o.text(app.set.callsign.as_bytes());
    o.put(&[build_byte(app, dev)]); // LINK-35, TX-48, SELF-5.1
    o.put(&ferrite_core::uid::bytes(dev.selftest.uid)); // LINK-35.1: the unique ID, zeros until read
    layouts(st, o); // LINK-62
    Status::Ok
}

/// LINK-72 (decision 388): the phone's position, kept for GPS-3.1 (used locally while fresh); LINK-72.1 (decision
/// 549): beaconed too when its flags byte says `SEND`.
fn phone_pos<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> Status {
    let (p, flags) = match p.len() {
        14 => (p, 0),
        15 => (&p[..14], p[14]),
        _ => return Status::BadArg,
    };
    let [_, _, _, _, _, _, _, _, i, j, k, l, m, n] = *p else { return Status::BadArg };
    let alt = i16::from_le_bytes([i, j]);
    let (acc_m, age_s) = (u16::from_le_bytes([k, l]), u16::from_le_bytes([m, n]));
    let Some(pos) = pos_of(p) else { return o.say(b"position out of range") };
    let send = flags & ferrite_core::link::phone_pos::SEND != 0;
    st.data().phone_position(crate::data::PhonePos { pos, alt_m: (alt != 0x7FFF).then_some(alt), acc_m, age_s, send });
    Status::Ok
}

/// LINK-76 (decision 549): the fixed position (0 6 9, GPS-3) set or cleared, as the menu's editor and `set 0 6 9`
/// do: in the settings, saved with them; the altitude kept when 0x7FFF.
fn fixed_pos(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    match *p {
        [0] => app.set.fixed_on = false,
        [1, _, _, _, _, _, _, _, _, i, j] => {
            let Some(pos) = pos_of(&p[1..]) else { return o.say(b"position out of range") };
            let alt = i16::from_le_bytes([i, j]);
            (app.set.fixed, app.set.fixed_on) = (pos, true);
            if alt != 0x7FFF {
                app.set.fixed_alt = alt;
            }
        }
        _ => return Status::BadArg,
    }
    Status::Ok
}

/// LINK-77: ACARS's header now ([`ferrite_core::link::acars::head`]): listening, the frequency, the count, the
/// list's version. A build without ACARS's list says none held.
#[inline(never)]
pub(super) fn acars_head<S: ChannelStore>(app: &App, st: &S, live: &LiveAll, out: &mut [u8]) -> usize {
    let a = st.data().acars();
    let (count, version) = a.map_or((0, 0), |a| (a.len().min(255) as u8, a.version()));
    ferrite_core::link::acars::head(app.acars_decoding(live), app.acars_freq(), count, version, out)
}

/// LINK-77 (decision 588): `ACARS`: the header, and with an index and an offset that message and its text from
/// there, read where the list keeps it (up to 1760 characters: never copied onto the stack).
#[inline(never)]
fn acars<S: ChannelStore>(app: &App, st: &S, live: &LiveAll, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::acars as la;
    let want = match *p {
        [] => None,
        [i, x, y] => Some((i as u16, u16::from_le_bytes([x, y]) as usize)),
        _ => return Status::BadArg,
    };
    let mut b = [0u8; MAX_PAYLOAD];
    let n = acars_head(app, st, live, &mut b);
    let Some((i, at)) = want else {
        o.put(&b[..n]);
        return Status::Ok;
    };
    let Some(a) = st.data().acars() else { return Status::NotFound };
    let log = a.log();
    let Some((m, text)) = log.get(i) else { return Status::NotFound };
    if at > text.len() {
        return Status::BadArg;
    }
    let ago = (app.now / 1000).wrapping_sub(m.at_s);
    let k = la::msg(&m, ago, text, at, &mut b[n..]);
    o.put(&b[..n + k]);
    Status::Ok
}

/// A position from its first 8 bytes (latitude, longitude: i32, 1e-7 degree), None past 90 or 180 degrees (CHAN-2).
#[inline(never)]
pub(super) fn pos_of(b: &[u8]) -> Option<crate::data::Pos> {
    let (lat, lon) = (i32::from_le_bytes([b[0], b[1], b[2], b[3]]), i32::from_le_bytes([b[4], b[5], b[6], b[7]]));
    (lat.unsigned_abs() <= 900_000_000 && lon.unsigned_abs() <= 1_800_000_000).then_some(crate::data::Pos { lat, lon })
}

/// LINK-71: the lists hash: changes when a channel, zone or range preset stored changes; the same across restarts
/// when nothing was written.
pub(crate) fn lists_gen<S: ChannelStore>(st: &S) -> u32 {
    st.lists_versions().iter().fold(0x811C_9DC5u32, |a, &v| v.to_le_bytes().iter().fold(a, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193)))
}

/// LINK-62, UPD-16 (decision 333): the layout this firmware stores, then the one the chip's data is in (the same
/// when all is well; another: Console finishes the update), a byte each.
/// LINK-35's build byte as `HELLO` and `INFO` send it: the kind, Dry TX, the bench bit and (SELF-5.1) the unofficial bit.
fn build_byte(app: &App, dev: &Device) -> u8 {
    use ferrite_core::link::build;
    build::sent(build::of(dev.tx_built, app.dry_tx(), dev.bench), ferrite_core::OFFICIAL)
}

fn layouts<S: ChannelStore>(st: &S, o: &mut Out) {
    let own = ferrite_core::layout::LAYOUT_VERSION;
    let found = match st.data().layout_found() {
        0 => own,
        v => v,
    };
    o.put(&[own as u8, found.min(255) as u8]);
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// `DATA_READ` (LINK-59): bytes or a CRC of the data range, never calibration or the update area; `busy` while the
/// store still has writes to make (a read-back then shows them all).
#[inline(never)]
fn data_read<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::data::*;
    let d = st.data();
    match *p {
        [READ, a0, a1, a2, a3, n] => {
            let (addr, n) = (le32(&[a0, a1, a2, a3]), n as usize);
            if n == 0 || n > READ_MAX {
                return Status::BadArg;
            }
            if !allowed(addr, n as u32) {
                return Status::Refused;
            }
            if d.busy() {
                return Status::Busy;
            }
            let mut b = [0u8; READ_MAX];
            if !d.data_read(addr, &mut b[..n]) {
                return Status::NotFound;
            }
            o.put(&b[..n]);
            Status::Ok
        }
        [CRC, a0, a1, a2, a3, l0, l1, l2, l3] => {
            let (addr, len) = (le32(&[a0, a1, a2, a3]), le32(&[l0, l1, l2, l3]));
            if !allowed(addr, len) {
                return Status::Refused;
            }
            if d.busy() {
                return Status::Busy;
            }
            match d.data_crc(addr, len) {
                Some(c) => {
                    o.put(&c.to_le_bytes());
                    Status::Ok
                }
                None => Status::NotFound,
            }
        }
        _ => Status::BadArg,
    }
}

/// LINK-60 (decision 339): the layout header and the migration mark are the store's own (the begin and the stamp
/// write them), never a raw write's.
fn stores_own(addr: u32, len: u32) -> bool {
    use ferrite_core::layout::{LAYOUT_HEADER, MIGRATE_MARK};
    let end = addr as u64 + len as u64;
    [LAYOUT_HEADER, MIGRATE_MARK].iter().any(|r| (addr as u64) < r.end as u64 && end > r.start as u64)
}

/// `DATA_WRITE` (LINK-60): a sector erased, bytes programmed or the header stamped, queued for the store's owner
/// (`busy`: its queue is full, or for the stamp anything is still queued or being written: send it again). Never
/// calibration or the update area, the header or the migration mark; a program inside one page. True as the second
/// value for a stamp: the radio restarts once the store has done it (the restart waits for the store, LINK-62).
#[inline(never)]
fn data_write<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> (Status, bool) {
    use crate::data::DataWrite;
    use ferrite_core::link::data::*;
    let w = match p {
        [ERASE, a0, a1, a2, a3] => {
            let addr = le32(&[*a0, *a1, *a2, *a3]);
            if !addr.is_multiple_of(SECTOR) {
                return (Status::BadArg, false);
            }
            if !allowed(addr, SECTOR) || !ferrite_core::layout::writable(addr, SECTOR) || stores_own(addr, SECTOR) {
                return (Status::Refused, false);
            }
            DataWrite::Erase(addr)
        }
        [PROGRAM, a0, a1, a2, a3, bytes @ ..] => {
            let addr = le32(&[*a0, *a1, *a2, *a3]);
            let n = bytes.len();
            // the last byte's address checked: near the top of the address space it overflowed (found by fuzzing)
            if n == 0 || n > PROGRAM_MAX || addr.checked_add(n as u32 - 1).is_none_or(|end| addr / PAGE != end / PAGE) {
                return (Status::BadArg, false);
            }
            if !allowed(addr, n as u32) || !ferrite_core::layout::writable(addr, n as u32) || stores_own(addr, n as u32) {
                return (Status::Refused, false);
            }
            let mut b = [0xFFu8; PROGRAM_MAX];
            b[..n].copy_from_slice(bytes);
            DataWrite::Program { addr, len: n as u8, bytes: b }
        }
        [STAMP, v0, v1] => {
            if u16::from_le_bytes([*v0, *v1]) != ferrite_core::layout::LAYOUT_VERSION {
                return (o.say(b"layout: this firmware stores layout 3"), false);
            }
            DataWrite::Stamp
        }
        _ => return (Status::BadArg, false),
    };
    // SSTV-4.5: a write inside the picture slots is a picture's: the store's own job, the store left running
    let pic = match w {
        DataWrite::Erase(a) => ferrite_core::layout::in_pictures(a, SECTOR),
        DataWrite::Program { addr, len, .. } => ferrite_core::layout::in_pictures(addr, len as u32),
        DataWrite::Stamp => false,
    };
    // A write the chip failed is said so, not `busy`. On the radio a write fails after its answer, so the next one
    // tells it (and isn't queued); Console sends that one again for a while, as for `busy` (it once helped).
    if st.data().write_failed() {
        return (o.say(b"flash: a write failed"), false);
    }
    if !if pic { st.data().picture_write(w) } else { st.data().data_write(w) } {
        if st.data().write_failed() {
            return (o.say(b"flash: a write failed"), false);
        }
        return (Status::Busy, false);
    }
    (Status::Ok, w == DataWrite::Stamp)
}

// ---- Records (Appendix "Link protocol v1": the same byte layouts as the radio's own storage) ----

/// A record's bytes `from..from + b.len()` into `b` as it is written out, counting all of it: a read takes a
/// window of a record without a copy of the whole.
struct Window<'a> {
    b: &'a mut [u8],
    from: usize,
    n: usize,
}

impl PSink for Window<'_> {
    fn put(&mut self, bytes: &[u8]) {
        for (k, &c) in bytes.iter().enumerate() {
            if let Some(i) = (self.n + k).checked_sub(self.from) {
                if let Some(d) = self.b.get_mut(i) {
                    *d = c;
                }
            }
        }
        self.n += bytes.len();
    }
}

/// Bytes out of a record.
struct Rd<'a> {
    b: &'a [u8],
    n: usize,
}

impl Source for Rd<'_> {
    fn take(&mut self, out: &mut [u8]) -> bool {
        match self.b.get(self.n..self.n + out.len()) {
            Some(s) => {
                out.copy_from_slice(s);
                self.n += out.len();
                true
            }
            None => false,
        }
    }
}

/// The settings record as the link reads it, into `w`: the PIN reads as zeros (LINK-7). Its whole length.
fn settings_record(app: &App, w: &mut Window) -> usize {
    let m = Settings { pin: 0, pin_misses: 0, pin_wait: 0, ..*app.set };
    m.save(w);
    w.n
}

/// `PHASED_IQ` (`0x67`) subcommand `[14]` (`FT8_CTL`): direct low-latency FT8 control for Web Remote
/// (`0=set_tx_hz`, `1=qrm_dodge`, `2=set_parity`, `3=start_free_text`, `4=answer_row`).
#[inline(never)]
fn ft8_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
    let Some(h) = app.rad950_host_mut() else {
        return Status::BadArg;
    };
    if !h.ft8_mode {
        return Status::BadArg;
    }
    match op {
        0 if rest.len() >= 2 => {
            let hz = u16::from_le_bytes([rest[0], rest[1]]).clamp(400, 1_900);
            h.ft8.tx_audio_hz = hz;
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
        _ => Status::BadArg,
    }
}

/// `PHASED_IQ` (`0x67`) subcommand `[15]` (`WSPR_CTL`): direct low-latency WSPR-2 control for Web Remote
/// (`0=set_tx_hz`, `1=dodge_qrm`, `2=set_duty`, `3=set_dbm`, `4=set_beacon`).
#[inline(never)]
fn wspr_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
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
fn scatter_remote_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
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
fn sat_remote_ctl(app: &mut App, may_tx: bool, op: u8, rest: &[u8], o: &mut Out) -> Status {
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
            let lim = if t.kind == ferrite_core::sat::Kind::Linear { 3000i16 } else { 500i16 };
            pr.trim = i16::from_le_bytes([rest[0], rest[1]]).clamp(-lim, lim);
            crate::screens::sat::set_prefs(app, p.sat, pr);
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
fn band_jump_ctl(app: &mut App, idx: u8, o: &mut Out) -> Status {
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
fn sync_ctl(app: &mut App, op: u8, rest: &[u8], o: &mut Out) -> Status {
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
fn rad950_tx_pwr_ctl(app: &mut App, pwr: u8, o: &mut Out) -> Status {
    let clamped = pwr.min(2);
    let Some(h) = app.rad950_host_mut() else {
        return Status::Invalid;
    };
    h.profile.tx_power = clamped;
    h.chat.station_card.pwr_dbm = match clamped {
        0 => 30, // 1 W
        1 => 34, // 2.5 W
        _ => 37, // 5 W
    };
    app.redraw_all();
    o.put(&[clamped]);
    Status::Ok
}

/// `PHASED_IQ` (`0x67`) subcommand `[21, bw]` (`RAD950_RX_BW`): instant 1-packet SI4732 hardware
/// roofing filter switch (`0 = 2.2 kHz`, `1 = 3.0 kHz`, `2 = 4.0 kHz`) for FT8, JS8Call, WSPR,
/// and Scatter without patch reload or menu flicker.
#[inline(never)]
fn rad950_rx_bw_ctl(app: &mut App, bw: u8, o: &mut Out) -> Status {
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
fn phased_pnt(app: &App, fix: Option<crate::data::Fix>, alt_dm: Option<i32>, o: &mut Out) -> Status {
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

/// The radio record (LINK-66): Watch, Battery Save, then the position the radio would use (GPS-3) and its fix.
fn radio_record(app: &App, fix: Option<crate::data::Fix>, w: &mut Window) {
    let (kind, pos, age) = match fix {
        Some(f) if f.phone => (4, Some(f.pos), f.age_s), // GPS-3.1: the phone's (LINK-72)
        Some(f) if f.age_s != crate::gpsdata::FIXED_AGE => (if f.three_d { 3 } else { 2 }, Some(f.pos), f.age_s),
        _ => (0, (app.set.fixed_on).then_some(app.set.fixed), 0xFFFF),
    };
    let pos = pos.unwrap_or(crate::data::Pos { lat: 0, lon: 0 });
    w.put(&[app.watch, app.bsave, kind, app.aprs_cfg().sound]);
    w.put(&pos.lat.to_le_bytes());
    w.put(&pos.lon.to_le_bytes());
    w.put(&age.to_le_bytes());
}

/// A radio record written (LINK-66): Watch and Battery Save, each changed as the menu changes it, and the message
/// sound when the record reaches it.
fn radio_apply(app: &mut App, rec: &[u8]) -> Status {
    let [watch, bsave, ..] = *rec else { return Status::BadArg };
    let sound = rec.get(3).copied();
    if watch > 2 || bsave > 3 || sound.is_some_and(|s| s as usize >= ferrite_core::tonegen::CHIMES.len()) {
        return Status::Invalid;
    }
    app.change(crate::Item::Watch, watch as i32 - app.watch as i32);
    if !crate::NO_BSAVE {
        app.change(crate::Item::BatterySave, bsave as i32 - app.bsave as i32); // the RM-08 has none: it stays off
    }
    if let Some(sound) = sound.filter(|&s| s != app.aprs_cfg().sound) {
        app.edit_aprs(sound as i32, |c, v| c.sound = v as u8);
    }
    Status::Ok
}

/// Settings the link never changes (LINK-5): the region, Extend TX, the PIN, setup, the cable port (the link
/// would lose its own port), the KISS port and the spare bytes. Dry TX (TX-48) isn't in the record at all. A written
/// record keeps the radio's. The callsign is written, in capitals as on the radio (LINK-26, decision 77: as nicFW's
/// RMS writes it). Low Power Mode and its Auto level are written (PWR-24.1, decision 328).
fn keep_protected(new: &mut Settings, old: &Settings) {
    let call = new.callsign;
    new.set_callsign(call.as_bytes());
    new.region = old.region;
    (new.extend_tx, new.extend_warned) = (old.extend_tx, old.extend_warned);
    (new.pin_mode, new.pin, new.pin_len, new.pin_misses, new.pin_wait) = (old.pin_mode, old.pin, old.pin_len, old.pin_misses, old.pin_wait);
    new.setup_done = old.setup_done;
    new.cable_port = old.cable_port;
    new.kiss_port = old.kiss_port; // KISS-7: turning KISS on is the owner's consent, made on the radio
    #[cfg(not(feature = "bt-audio"))]
    {
        new.spare_tokens = [0; 30];
    }
    // The RM-08 keeps its Bluetooth levels and saved devices there (`z_bluetooth`): the radio's own.
    #[cfg(feature = "bt-audio")]
    {
        new.spare_tokens = old.spare_tokens;
    }
    new.spare_temp = 0;
    new.spare_lock = 0;
}

fn channel_save(c: &Channel, s: &mut dyn PSink) {
    c.num.save(s);
    c.zone.save(s);
    c.rx.save(s);
    s.put(&c.name);
    c.cfg.save(s);
    c.flags.save(s);
    c.tones.save(s); // decision 86: end tone and tail; a writer from before it leaves it off (Global)
}

fn zone_save(name: &[u8], c: &ZoneCfg, s: &mut dyn PSink) {
    let mut n = [0u8; 16];
    n[..name.len().min(16)].copy_from_slice(&name[..name.len().min(16)]);
    s.put(&n);
    for v in [c.scan_all, c.shown, c.by_distance] {
        v.save(s);
    }
    c.resume.save(s);
    c.dwell.save(s);
    0u8.save(s); // reserved: it was smart scan (SCAN-23)
    c.pri.save(s);
}

fn preset_save(p: &RangePreset, s: &mut dyn PSink) {
    let mut n = [0u8; 12];
    let b = p.name.as_bytes();
    n[..b.len().min(12)].copy_from_slice(&b[..b.len().min(12)]);
    s.put(&n);
    p.start.save(s);
    p.end.save(s);
    p.step.save(s);
    p.mode.save(s);
    p.narrow.save(s);
    p.resume.save(s); // SCAN-24; a record without it reads as Global
}

/// A name from a fixed field: up to the first 0, printable ASCII only.
fn name_of<const N: usize>(b: &[u8]) -> Option<Buf<N>> {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len()).min(N);
    if !b[..n].iter().all(|c| (0x20..0x7F).contains(c)) {
        return None;
    }
    Some(Buf::from(&b[..n]))
}

/// DISP-30: the requests of a big transfer, records read or written (channels, zones, presets, settings, the lists,
/// APRS heard and messages, the event log, a stock restore), for the busy note (the LED stays dark, decision 537); not
/// the screen readback, keys,
/// commands, events or audio.
fn transfer(ty: u8, p: &[u8]) -> bool {
    match ty {
        msg::READ | msg::WRITE | msg::DELETE | msg::BEGIN | msg::USED | msg::READ_MANY | msg::WRITE_MANY | msg::LOG_READ | msg::HEARD | msg::MSGS | msg::STOCK_RESTORE | msg::DATA_READ | msg::DATA_WRITE | msg::SSB_WRITE => true,
        msg::STREAM => p.first().is_some_and(|&t| t != msg::UI),
        _ => false,
    }
}

/// Channel, zone or preset `idx`, as `READ_MANY` gives it, into `win`: `not found` when there is none.
fn record<S: ChannelStore>(st: &S, w: u8, idx: u16, win: &mut Window) -> Status {
    match w {
        what::CHANNEL => match st.get(idx) {
            Some(c) => channel_save(&c, win),
            None => return Status::NotFound,
        },
        what::ZONE => match st.zone_name(idx).filter(|_| idx < st.zones()) {
            Some(n) => zone_save(n.as_bytes(), &st.data().zone_cfg(idx), win),
            None => return Status::NotFound,
        },
        what::PRESET => match st.data().preset(idx as u8).filter(|_| idx < 256) {
            Some(pr) => preset_save(&pr, win),
            None => return Status::NotFound,
        },
        // LINK-53: latitude and longitude, 1e-7 degree; a channel without one isn't listed
        what::POSITION => match st.position(idx).filter(|_| idx < MAX_CHANNELS) {
            Some(p) => {
                win.put(&p.lat.to_le_bytes());
                win.put(&p.lon.to_le_bytes());
            }
            None => return Status::NotFound,
        },
        // APRS-42: callsign (10) and name (12), 0-padded, then the flags (0)
        what::CONTACT => match st.data().contact(idx) {
            Some(c) => {
                let mut b = [0u8; 23];
                b[..c.call.len()].copy_from_slice(c.call.as_bytes());
                b[10..10 + c.name.len()].copy_from_slice(c.name.as_bytes());
                win.put(&b);
            }
            None => return Status::NotFound,
        },
        what::QUICK | what::WAYPOINT | what::DTMF | what::PAGER_NAME | what::PRESET_SKIPS | what::SAT | what::SAT_INFO => return lists::record(st, w, idx, win), // LINK-54 – LINK-56, LINK-58, LINK-63, LINK-64, LINK-75
        // LINK-71: a list sector's hash
        what::LIST_HASH => match st.sector_hash(idx).filter(|_| idx < what::LIST_SECTORS) {
            Some(h) => win.put(&h.to_le_bytes()),
            None => return Status::NotFound,
        },
        _ => return Status::BadArg,
    }
    Status::Ok
}

#[inline(never)]
fn read(app: &App, fix: Option<crate::data::Fix>, own: &dyn Fn() -> [u32; crate::acars::OWN], p: &[u8], o: &mut Out) -> Status {
    if p.len() < 6 {
        return Status::BadArg;
    }
    let (w, idx, off, len) = (p[0], le16(&p[1..]), le16(&p[3..]) as usize, (p[5] as usize).min(MAX_PAYLOAD - 3));
    let mut buf = [0u8; MAX_PAYLOAD];
    let mut win = Window { b: &mut buf[..len], from: off, n: 0 };
    match w {
        // LINK-21: the records bigger than a frame; a channel, zone or preset goes by `READ_MANY`
        what::SETTINGS if idx == 0 => _ = settings_record(app, &mut win),
        what::APRS if idx == 0 => sub::aprs_record(app, &mut win), // LINK-43
        what::RADIO if idx == 0 => radio_record(app, fix, &mut win), // LINK-66
        // LINK-74: your own ACARS frequencies, from flash
        what::ACARS_OWN if idx == 0 => own().iter().for_each(|f| win.put(&f.to_le_bytes())),
        _ => return Status::BadArg,
    }
    let total = win.n;
    if off > total {
        return Status::BadArg;
    }
    let got = len.min(total - off);
    o.put(&(total as u16).to_le_bytes());
    o.put(&buf[..got]);
    Status::Ok
}

/// How many indexes `w` has: channels 0-999, the zones and presets there are. None for the settings.
fn indexes<S: ChannelStore>(st: &S, w: u8) -> Option<u16> {
    match w {
        what::CHANNEL | what::POSITION => Some(MAX_CHANNELS),
        what::ZONE => Some(st.zones()),
        what::PRESET => Some(st.data().presets() as u16),
        what::CONTACT => Some(st.data().contacts()),
        what::LIST_HASH => Some(what::LIST_SECTORS), // LINK-71
        _ => lists::indexes(st, w),
    }
}

/// Whether index `i` of `w` holds a record; a channel from the store's zone map (RAM on the radio), without
/// reading it.
fn held<S: ChannelStore>(st: &S, w: u8, i: u16) -> bool {
    match w {
        // LINK-53: a stored channel; whether it has a position is its record's (read by `READ_MANY` only)
        what::CHANNEL | what::POSITION => st.zone_of(i).is_some(),
        what::ZONE => st.zone_name(i).is_some(),
        what::CONTACT => i < st.data().contacts(),
        what::LIST_HASH => true,
        what::QUICK | what::WAYPOINT | what::DTMF | what::PAGER_NAME | what::PRESET_SKIPS | what::SAT | what::SAT_INFO => lists::held(st, w, i),
        _ => st.data().preset(i as u8).is_some(),
    }
}

/// `USED` (LINK-39): the index count, the first index answered (the request's, 0 without one), then the bitmap of
/// the ones holding a record from there, as many as fit (1,880: 4,000 channels take three asks).
fn used<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> Status {
    let Some(w) = p.first().copied().filter(|&w| w < what::POSITION) else { return Status::BadArg }; // LINK-53 – LINK-56: READ_MANY
    let Some(n) = indexes(st, w) else { return Status::BadArg };
    let first = if p.len() >= 3 { le16(&p[1..]) } else { 0 };
    if first > n {
        return Status::BadArg;
    }
    let end = (first as u32 + USED_MAX as u32).min(n as u32) as u16;
    o.put(&n.to_le_bytes());
    o.put(&first.to_le_bytes());
    let mut byte = 0u8;
    for i in first..end {
        let k = i - first;
        if held(st, w, i) {
            byte |= 1 << (k % 8);
        }
        if k % 8 == 7 || i + 1 == end {
            o.put(&[byte]);
            byte = 0;
        }
    }
    Status::Ok
}

/// LINK-39: the most indexes one `USED` answer maps (its bytes after the status and the two counts).
pub const USED_MAX: u16 = ((MAX_PAYLOAD - 5) * 8) as u16;

/// `READ_MANY` (LINK-40): from `first`, `count` indexes on, each record held as a whole, as many as fit; the
/// index to go on from first.
#[inline(never)]
fn read_many<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> Status {
    if p.len() < 5 {
        return Status::BadArg;
    }
    let (w, first, count) = (p[0], le16(&p[1..]), le16(&p[3..]));
    let Some(n) = indexes(st, w) else { return Status::BadArg };
    let end = (first as u32 + count as u32).min(n as u32) as u16;
    let next = o.n;
    o.put(&[0, 0]);
    let mut i = first;
    let mut buf = [0u8; MAX_PAYLOAD];
    while i < end {
        if held(st, w, i) {
            let mut win = Window { b: &mut buf, from: 0, n: 0 };
            if record(st, w, i, &mut win) == Status::Ok {
                let k = win.n;
                if o.n + 3 + k > MAX_PAYLOAD {
                    break;
                }
                o.put(&i.to_le_bytes());
                o.put(&[k as u8]);
                o.put(&buf[..k]);
            }
        }
        i += 1;
    }
    o.a[next..next + 2].copy_from_slice(&i.max(first).to_le_bytes());
    Status::Ok
}

/// `LOG_READ` (LINK-42): the event log (INBOX-6) newest first, from below the sequence number `before`.
#[inline(never)]
fn log_read<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> Status {
    log_read_at(st, p, o).0
}

/// [`log_read`], and for a stream (LINK-50) the `before` to go on from when older records are left.
fn log_read_at<S: ChannelStore>(st: &S, p: &[u8], o: &mut Out) -> (Status, Option<u32>) {
    let Some(b) = p.get(..4) else { return (Status::BadArg, None) };
    let before = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let most = p.get(4).copied().filter(|&m| m > 0).unwrap_or(u8::MAX);
    let d = st.data();
    let kept = d.events();
    let top = d.event_seq(0).map_or(0, |s| s.wrapping_add(1));
    o.put(&top.to_le_bytes());
    o.put(&kept.to_le_bytes());
    let count = o.n;
    o.put(&[0]);
    let (mut i, mut n) = (top.saturating_sub(before).min(kept as u32) as u16, 0u8);
    let mut last = None;
    while i < kept && n < most {
        if let (Some(e), Some(seq)) = (d.event(i), d.event_seq(i)) {
            if !log_record(o, seq, &e) {
                break;
            }
            n += 1;
            last = Some(seq);
        }
        i += 1;
    }
    o.a[count] = n;
    (Status::Ok, last.filter(|_| i < kept))
}

/// One event log record (LINK-42) as `LOG_READ` and the event log's `EVENT` (LINK-57) give it; false (nothing put)
/// when it doesn't fit.
fn log_record(o: &mut Out, seq: u32, e: &crate::data::Event) -> bool {
    use ferrite_core::link::{LOG_FIXED, LOG_LONG, LOG_PART, LOG_PART_SHIFT, LOG_POS, LOG_UNREAD};
    let (nm, tx) = (e.name.as_bytes(), e.text.as_bytes());
    let k = LOG_FIXED + if e.pos.is_some() { 8 } else { 0 } + 2 + nm.len() + tx.len();
    if o.n + k > MAX_PAYLOAD {
        return false;
    }
    o.put(&seq.to_le_bytes());
    o.put(&e.ago_s.to_le_bytes());
    let mut flags = if e.unread { LOG_UNREAD } else { 0 } | if e.pos.is_some() { LOG_POS } else { 0 };
    // DEC-4.5: a long page's first record, or one of its later parts and its number
    if e.part & crate::data::PART_LONG != 0 {
        flags |= LOG_LONG;
    }
    if e.is_part() {
        flags |= LOG_PART | (e.part & 3) << LOG_PART_SHIFT;
    }
    o.put(&[e.src as u8, e.slot, flags]);
    o.put(&e.freq.to_le_bytes());
    o.put(&e.id.to_le_bytes());
    o.put(&e.x.to_le_bytes());
    o.put(&e.y.to_le_bytes());
    if let Some(ps) = e.pos {
        o.put(&ps.lat.to_le_bytes());
        o.put(&ps.lon.to_le_bytes());
    }
    o.text(nm);
    o.text(tx);
    true
}

/// LINK-41.4 (ferrite#147): what the radio's channel editor can't produce: power past High, busy lockout past On,
/// squelch past 9 (10 is the slot's own level), a tone word that is neither CTCSS 60.0-260.0 Hz nor DCS D000-D777,
/// a name ending in a space. Console showed these as other values or refused the row.
fn out_of_range(c: &Channel, name: &[u8; 16]) -> Option<&'static str> {
    let g = &c.cfg;
    if g.power > 2 {
        return Some("power: 0 to 2");
    }
    if g.busy > 1 {
        return Some("busy: 0 or 1");
    }
    if g.squelch > crate::slot::SQ_GLOBAL {
        return Some("squelch: 0 to 9, or 10 for the slot's own");
    }
    if !tone_word_ok(g.rx_tone) || !tone_word_ok(g.tx_tone) {
        return Some("tone: CTCSS 60.0-260.0 Hz or DCS D000-D777");
    }
    if name.iter().rev().find(|&&b| b != 0) == Some(&b' ') {
        return Some("name: no trailing space");
    }
    None
}

/// A tone word as the editors write it (CHAN-3): 0 none, CTCSS in 0.1 Hz (TONE-15's range), or DCS with its code.
fn tone_word_ok(t: u16) -> bool {
    use crate::screens::tones::{CTCSS_MAX, CTCSS_MIN};
    use crate::slot::{DCS_FLAG, DCS_INV};
    match t {
        0 => true,
        _ if t & DCS_FLAG == 0 => (CTCSS_MIN..=CTCSS_MAX).contains(&t),
        _ => t & !(DCS_FLAG | DCS_INV) <= 0o777,
    }
}

/// LINK-41.1: room for one more record of a `WRITE_MANY` of `what`: the App holds no write, and for a channel the
/// store's queue has room (behind channel writes only), for anything else the store is idle (a zone may need the
/// one before it stored).
fn write_room<S: ChannelStore>(app: &App, st: &S, what: u8) -> bool {
    !app.write_pending() && if matches!(what, what::CHANNEL | what::POSITION) { st.data().write_room() > 0 } else { !st.data().busy() }
}

/// The settings record written (`WRITE`): the protected ones keep the radio's (LINK-5).
fn apply_settings(app: &mut App, rec: &[u8]) -> Status {
    let old = *app.set;
    let mut new = old;
    new.load(&mut Rd { b: rec, n: 0 });
    new.sanitize();
    keep_protected(&mut new, &old);
    *app.set = new;
    app.send_radio_settings();
    if new.lpm != old.lpm {
        app.set_lpm_mode(new.lpm); // PWR-24.1: as the menu turns it (On goes in, Off comes out)
    }
    Status::Ok
}

/// LINK-74, ACARS-3.2: your own ACARS frequencies written: each in the airband or 0, else the whole record refused
/// with the reason; queued for the store only when it changes, and the ACARS screen's pick follows at once.
fn acars_own_apply(app: &mut App, req: &dyn Fn(Op) -> bool, cur: &dyn Fn() -> [u32; crate::acars::OWN], rec: &[u8], o: &mut Out) -> Status {
    use crate::acars::{OWN, OWN_RANGE};
    if rec.len() != ferrite_core::link::ACARS_OWN_LEN {
        return Status::BadArg;
    }
    let own: [u32; OWN] = core::array::from_fn(|i| le32(&rec[4 * i..]));
    if own.iter().any(|f| *f != 0 && !OWN_RANGE.contains(f)) {
        return o.say(b"ACARS: 118.000 to 137.000 MHz");
    }
    // the same list again costs no erase (a change rewrites the sector: one erase)
    if cur() != own && !req(Op::AcarsOwn(own)) {
        return Status::Busy;
    }
    app.acars_own_load(&own);
    Status::Ok
}

/// A channel, zone or preset written (`WRITE_MANY`): checked like the radio's own editors (LINK-5), then saved the
/// same way.
#[inline(never)] // one copy, not one in `many_step` (flash)
fn apply<S: ChannelStore>(app: &mut App, st: &S, w: u8, idx: u16, rec: &[u8], o: &mut Out) -> Status {
    match w {
        what::CHANNEL if idx < MAX_CHANNELS && rec.is_empty() => {
            // LINK-41.2: a record of length 0 deletes the channel (none there: nothing to do)
            if crate::term::radio_channel(app) == Some(idx) {
                return Status::Busy; // open in the radio's editor (TERM-17)
            }
            if st.get(idx).is_some() {
                app.delete_channel_queued(idx, st);
            }
            Status::Ok
        }
        what::CHANNEL if idx < MAX_CHANNELS => {
            let mut c = Channel { num: idx, zone: NO_ZONE, rx: 0, name: [0; 16], cfg: SlotCfg::default(), flags: 0, tones: 0 };
            let mut r = Rd { b: rec, n: 0 };
            let mut num = 0u16;
            num.load(&mut r);
            c.zone.load(&mut r);
            c.rx.load(&mut r);
            let mut name = [0u8; 16];
            if !r.take(&mut name) {
                return Status::BadArg;
            }
            c.cfg.load(&mut r);
            c.flags.load(&mut r);
            if r.n < rec.len() {
                c.tones.load(&mut r); // decision 86; absent from an older writer: Global
                c.tones = c.end_tone() | c.tail() << 3;
            }
            if r.n != rec.len() {
                return Status::BadArg;
            }
            let Some(nm) = name_of::<16>(&name) else { return o.invalid(txt!("name: printable ASCII only")) };
            c.set_name(nm.as_bytes());
            if c.zone != NO_ZONE && c.zone >= st.zones() {
                return o.invalid(txt!("zone: no such zone"));
            }
            if !st.zone_room(c.zone, idx) {
                return o.say(crate::text::load(crate::term::cmd::ZONE_FULL).or(b"zone: full")); // CHAN-35
            }
            // LINK-41: the radio's editors' checks: an HF channel (below 64 MHz) takes the modes HF mode has there,
            // USB, LSB and CW included (CHAN-26; Console#50: a CHIRP CSV's SSB channels, even Console's own export,
            // were refused)
            let mode_ok = crate::slot::slot_mode_ok(c.cfg.mode) || c.is_hf() && crate::screens::hf::channel_mode_ok(c.rx, c.cfg.mode);
            if !mode_ok || c.cfg.step as usize >= STEPS.len() {
                return o.invalid(txt!("mode or step out of range"));
            }
            if let Some(m) = out_of_range(&c, &name) {
                return o.say(m.as_bytes());
            }
            if let Err(m) = crate::term::cmd::check(&c) {
                return o.say(m.as_bytes());
            }
            if crate::term::radio_channel(app) == Some(idx) {
                return Status::Busy; // open in the radio's editor: the radio wins (TERM-17)
            }
            if st.get(idx) != Some(c) {
                app.put_channel_queued(c, st);
            }
            Status::Ok
        }
        // LINK-53: a position (8 bytes) or none (0), checked as the terminal's `pos=` is (CHAN-2: within 90 and 180
        // degrees); it goes to the store's queue behind the channel writes before it, so it lands on the channel as
        // they leave it and shares their sector's rewrite (decision 227). No channel at that number: nothing changes.
        what::POSITION if idx < MAX_CHANNELS => {
            let pos = match *rec {
                [] => None,
                [_, _, _, _, _, _, _, _] => match pos_of(rec) {
                    None => return o.invalid(txt!("position: latitude -90 to 90, longitude -180 to 180")),
                    p => p,
                },
                _ => return Status::BadArg,
            };
            if st.position(idx) != pos || st.data().busy() {
                app.put_pos_queued(idx, pos, st);
            }
            Status::Ok
        }
        what::ZONE if idx <= st.zones() && idx < crate::chan::MAX_ZONES => {
            let mut r = Rd { b: rec, n: 0 };
            let mut name = [0u8; 16];
            if !r.take(&mut name) {
                return Status::BadArg;
            }
            let mut c = ZoneCfg::default();
            for v in [&mut c.scan_all, &mut c.shown, &mut c.by_distance] {
                v.load(&mut r);
            }
            c.resume.load(&mut r);
            c.dwell.load(&mut r);
            0u8.load(&mut r); // reserved
            c.pri.load(&mut r);
            let Some(nm) = name_of::<16>(&name).filter(|n| !n.as_bytes().is_empty()) else { return o.invalid(txt!("name: 1 to 16 printable characters")) };
            if c.resume > 12 {
                return o.invalid(txt!("resume out of range"));
            }
            // LINK-41.3 (ferrite#148): a priority channel is a channel number (0-3999), as the zone editor picks it
            if c.pri.iter().flatten().any(|&n| n >= crate::chan::MAX_CHANNELS) {
                return o.invalid(txt!("priority channel out of range"));
            }
            request(st, Op::PutZone(idx, nm, c))
        }
        what::PRESET if idx <= st.data().presets() as u16 && idx < 16 => {
            let mut r = Rd { b: rec, n: 0 };
            let mut name = [0u8; 12];
            if !r.take(&mut name) {
                return Status::BadArg;
            }
            let Some(nm) = name_of::<12>(&name) else { return o.invalid(txt!("name: printable ASCII only")) };
            let mut p = RangePreset { name: nm, start: 0, end: 0, step: 0, mode: 0, narrow: true, skips: 0, resume: 0 };
            p.start.load(&mut r);
            p.end.load(&mut r);
            p.step.load(&mut r);
            p.mode.load(&mut r);
            p.narrow.load(&mut r);
            p.resume.load(&mut r);
            if p.resume > 12 {
                return o.invalid(txt!("resume out of range"));
            }
            if !(mhz(18)..=mhz(1300)).contains(&p.start) || p.end <= p.start || p.end > mhz(1300) {
                return o.invalid(txt!("start and end: 18 to 1300 MHz, end above start"));
            }
            if p.step as usize >= STEPS.len() || !crate::slot::slot_mode_ok(p.mode) {
                return o.invalid(txt!("step or mode out of range"));
            }
            if let Some(old) = st.data().preset(idx as u8) {
                p.skips = old.skips;
                if old == p {
                    return Status::Ok;
                }
            }
            request(st, Op::PutPreset(idx as u8, p))
        }
        what::ZONE | what::PRESET => Status::NotFound,
        // APRS-42: added or renamed by callsign (the index is ignored), deleted with flag bit 0
        what::CONTACT => {
            if rec.len() != 23 {
                return Status::BadArg;
            }
            let call = &rec[..rec[..10].iter().position(|&c| c == 0).unwrap_or(10)];
            if call.len() < 3 || call.len() > 9 || !call.iter().all(|&c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-') {
                return o.invalid(txt!("callsign: capitals, digits and -, 3 to 9"));
            }
            let call = Buf::<10>::from(call);
            if rec[22] & 1 != 0 {
                return if st.data().contact_of(call.as_bytes()).is_some() { request(st, Op::DeleteContact(call)) } else { Status::NotFound };
            }
            let mut name = Buf::<12>::new();
            for &c in rec[10..22].iter().take_while(|&&c| c != 0) {
                name.push(&[ferrite_core::name::map_name(c)]); // CHAN-31's set (decision 221)
            }
            let c = crate::data::Contact { call, name };
            if st.data().contact_of(call.as_bytes()) == Some(c) {
                return Status::Ok;
            }
            if st.data().contacts() >= crate::screens::contacts::CONTACT_MAX && st.data().contact_of(call.as_bytes()).is_none() {
                return o.invalid(txt!("1016 contacts"));
            }
            request(st, Op::SaveContact(c))
        }
        what::QUICK | what::WAYPOINT | what::DTMF | what::PAGER_NAME | what::PRESET_SKIPS | what::SAT | what::SAT_INFO => lists::apply(st, w, idx, rec, o), // LINK-54 – LINK-56, LINK-58, LINK-63, LINK-64, LINK-75
        _ => Status::Refused, // nothing else is written over the link (LINK-3)
    }
}

pub mod lists;
pub mod state;
mod sub;
pub mod z;
/// LINK-43: the APRS record's length, for Ferrite Console (which reads its layout from this crate).
pub use sub::{APRS_F_HI_AT, APRS_REC, APRS_REPLY_AT, APRS_RETRIES_AT, APRS_TEXT_AT};

#[cfg(test)]
pub(crate) mod tests;
