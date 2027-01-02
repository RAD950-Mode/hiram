//! Hardware-independent CW paddle port ownership, edge/debounce tracking, and cold-start
//! TX-ready keying pipeline (`no_std`, zero heap allocation).
//!
//! Designed so the entire RT-950 Pro paddle-to-RF path (K1 `PC15` / direct `PC11` / `PE6`,
//! USB Link & CAT ownership arbitration, bounce-safe edge tracking, bounded element queueing,
//! and manual Straight/Bug startup timing) can be exercised exhaustively in host unit tests.

use crate::keyer::{Elem, ElemQueue, IambicKeyer, KeyerMode, KeyerOutput, PaddleInput};
use crate::protocol::PaddleSource;

/// Exclusive owner of the RT-950 Pro's side pogo-pin accessory port during CW operation.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum PaddlePortOwner {
    /// Side port is NOT claimed by the CW keyer (normal speaker-mic detect & PTT apply;
    /// CW uses built-in side buttons and/or Bluetooth only).
    #[default]
    Radio,
    /// Side port `UART4` is owned by USB CAT control.
    Cat,
    /// Side port `UART4` is owned by an active Ferrite Link session (`HELLO` / console / flash).
    Link,
    /// Side port `UART4` is owned by the 1-byte serial CW paddle/keyboard protocol.
    Serial,
    /// Side port is explicitly owned by a passive CW paddle (`PaddleSource::AccPort`:
    /// K1 adapter on `PE6`/`PC15` or direct pogo breakout on `PE6`/`PC11`).
    Pogo,
}

impl PaddlePortOwner {
    /// Single authoritative port-ownership decision shared by UI, input, and Link tasks.
    ///
    /// - USB CAT and active Ferrite Link sessions always pre-empt external CW paddles.
    /// - K1 / direct pogo paddle decoding is strictly opt-in (`PaddleSource::AccPort`), so
    ///   default `PaddleSource::Auto` never interprets speaker-mic removal (`PC15` rising)
    ///   or external PTT (`PE6`) as CW keying.
    #[inline]
    pub const fn resolve(src: PaddleSource, cat_usb: bool, link_busy: bool) -> Self {
        if cat_usb {
            Self::Cat
        } else if link_busy {
            Self::Link
        } else {
            match src {
                PaddleSource::AccPort => Self::Pogo,
                PaddleSource::Serial => Self::Serial,
                PaddleSource::Auto | PaddleSource::SideButtons => Self::Radio,
            }
        }
    }

    /// True when the CW keyer owns the side pogo-pin port (`RTCW_POGO_PADDLE`), suppressing
    /// speaker-mic audio routing, `PE6` FM PTT, and keeping `PC10` bias high.
    #[inline]
    pub const fn owns_pogo(self) -> bool {
        matches!(self, Self::Pogo)
    }
}

/// Requested GPIO input mode for `PC15` (`ACC_DET`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccDetPinMode {
    /// Internal pull-up (~40 kΩ): default idle / speaker-mic detect / K1 armed resting state.
    InPu,
    /// Floating input: enabled 3 ms after a K1 Dah drives `PC15` HIGH so the internal pull-up
    /// stops fighting the external release pull-down, trimming the release tail (~96 → ~87 ms).
    InFloat,
}

/// Raw 1 ms physical & wireless paddle inputs sampled by the firmware (or a test harness).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PogoSample {
    /// Built-in radio side buttons (`PF1` = Dit, `PF2` = Dah).
    pub btn: PaddleInput,
    /// Wireless BLE touch paddle.
    pub bt: PaddleInput,
    /// 1-byte serial CW protocol paddle state.
    pub ser: PaddleInput,
    /// `PE6` (`KEY_SIDE2`, K1 3.5 mm Sleeve / direct pogo Dit) asserted LOW.
    pub pe6_low: bool,
    /// `PC15` (`ACC_DET`, K1 3.5 mm Ring) asserted LOW (accessory seated & Dah idle).
    pub acc_det_low: bool,
    /// `PC11` (`UART4_RX`, direct pogo Dah) asserted LOW.
    pub pc11_low: bool,
}

/// Symmetric external-port paddle decoder with authoritative ownership transitions,
/// release-before-rearm guard, K1 `PC15` `InPu`/`InFloat` optimization, `PC11` UART-glitch
/// rejection (`>= 2 ms` low qualification), and 3 ms release debounce.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PogoPortDecoder {
    owner: PaddlePortOwner,
    /// Require external paddles to be cleanly observed released after any ownership change
    /// before re-arming external paddle output.
    wait_release: bool,
    /// `bit0 = K1_ARMED`, `bit1 = K1_DAH`, `bit2 = K1_IN_FLOAT`.
    k1_flags: u8,
    /// Consecutive 1 ms LOW samples on `PC11` (rejects `< 0.1 ms` 115200-baud UART `HELLO`
    /// start bits before `LINK_SESSION` establishes while adding only 1 ms to direct pogo Dah).
    pc11_low_ms: u8,
    /// Packed symmetric 3 ms release debounce (`bit0=dit, bits1..3=dit_off, bit4=dah, bits5..7=dah_off`).
    ext_deb: u8,
    k1_low_ms: u16,
    k1_high_ms: u16,
}

const K1_ARMED: u8 = 1 << 0;
const K1_DAH: u8 = 1 << 1;
const K1_IN_FLOAT: u8 = 1 << 2;

impl PogoPortDecoder {
    /// Minimum consecutive 1 ms LOW samples on `PC11` (`UART4_RX`) to qualify as a direct pogo Dah.
    /// Rejects 115200-baud UART frames (max low run `< 0.1 ms`) and 9600-baud (`< 1 ms`).
    pub const PC11_QUAL_MS: u8 = 2;

    pub const fn new() -> Self {
        Self {
            owner: PaddlePortOwner::Radio,
            wait_release: true,
            k1_flags: 0,
            pc11_low_ms: 0,
            ext_deb: 0,
            k1_low_ms: 0,
            k1_high_ms: 0,
        }
    }

    #[inline]
    pub const fn owner(&self) -> PaddlePortOwner {
        self.owner
    }

    /// Reset decoder state (e.g. leaving/entering CW screen). Returns `Some(AccDetPinMode::InPu)`
    /// if `PC15` was in `InFloat` and must be restored to `InPu`.
    pub fn reset(&mut self) -> Option<AccDetPinMode> {
        let restore = if (self.k1_flags & K1_IN_FLOAT) != 0 {
            Some(AccDetPinMode::InPu)
        } else {
            None
        };
        *self = Self::new();
        restore
    }

    fn ext_deb_step(state: &mut u8, shift: u8, raw: bool) -> bool {
        let on = ((*state >> shift) & 1) != 0;
        let off = (*state >> (shift + 1)) & 7;
        let (new_on, new_off) = if raw {
            (true, 0u8)
        } else if on {
            let n = off.saturating_add(1);
            if n >= 3 { (false, 0) } else { (true, n) }
        } else {
            (false, 0)
        };
        *state = (*state & !(0x0F << shift))
            | ((new_on as u8) << shift)
            | ((new_off & 7) << (shift + 1));
        new_on
    }

    /// Advance external paddle decoding by 1 ms.
    /// Returns `(combined_paddle_input, optional_acc_det_pin_mode_change)`.
    #[inline(never)]
    pub fn poll_1ms(
        &mut self,
        src: PaddleSource,
        cat_usb: bool,
        link_busy: bool,
        s: PogoSample,
    ) -> (PaddleInput, Option<AccDetPinMode>) {
        let new_owner = PaddlePortOwner::resolve(src, cat_usb, link_busy);
        let mut pin_mode = None;
        if new_owner != self.owner {
            if (self.k1_flags & K1_IN_FLOAT) != 0 {
                pin_mode = Some(AccDetPinMode::InPu);
            }
            self.k1_flags = 0;
            self.k1_low_ms = 0;
            self.k1_high_ms = 0;
            self.pc11_low_ms = 0;
            self.ext_deb = 0;
            self.wait_release = true;
            self.owner = new_owner;
        }

        let (ext_dit, ext_dah) = match self.owner {
            PaddlePortOwner::Pogo => {
                if s.acc_det_low {
                    if (self.k1_flags & K1_IN_FLOAT) != 0 {
                        pin_mode = Some(AccDetPinMode::InPu);
                        self.k1_flags &= !K1_IN_FLOAT;
                    }
                    self.k1_high_ms = 0;
                    self.k1_low_ms = self.k1_low_ms.saturating_add(1);
                    if self.k1_low_ms >= 20 {
                        self.k1_flags |= K1_ARMED;
                    }
                    self.k1_flags &= !K1_DAH;
                } else {
                    self.k1_low_ms = 0;
                    if (self.k1_flags & K1_ARMED) != 0 {
                        self.k1_high_ms = self.k1_high_ms.saturating_add(1);
                        if self.k1_high_ms >= 3000 {
                            if (self.k1_flags & K1_IN_FLOAT) != 0 {
                                pin_mode = Some(AccDetPinMode::InPu);
                            }
                            self.k1_flags = 0;
                        } else {
                            self.k1_flags |= K1_DAH;
                            if self.k1_high_ms == 3 && (self.k1_flags & K1_IN_FLOAT) == 0 {
                                pin_mode = Some(AccDetPinMode::InFloat);
                                self.k1_flags |= K1_IN_FLOAT;
                            }
                        }
                    } else {
                        self.k1_flags &= !K1_DAH;
                    }
                }

                let raw_dit = s.pe6_low;
                let raw_dah = if (self.k1_flags & K1_ARMED) != 0 {
                    self.pc11_low_ms = 0;
                    (self.k1_flags & K1_DAH) != 0
                } else {
                    // Direct pogo breakout (`PE6` + `PC11` + `GND`): isolated from K1 adapters so
                    // open `PC11` never picks up 10m RF glitches, and >= 2 ms low qualification
                    // rejects 115200-baud USB `HELLO` frames before `LINK_SESSION` activates.
                    if s.pc11_low {
                        self.pc11_low_ms = self.pc11_low_ms.saturating_add(1);
                    } else {
                        self.pc11_low_ms = 0;
                    }
                    self.pc11_low_ms >= Self::PC11_QUAL_MS
                };

                if self.wait_release {
                    if !raw_dit && !raw_dah {
                        self.wait_release = false;
                    }
                    (false, false)
                } else {
                    let d = Self::ext_deb_step(&mut self.ext_deb, 0, raw_dit);
                    let h = Self::ext_deb_step(&mut self.ext_deb, 4, raw_dah);
                    (d, h)
                }
            }
            PaddlePortOwner::Serial => {
                if self.wait_release {
                    if !s.ser.dit && !s.ser.dah {
                        self.wait_release = false;
                    }
                    (false, false)
                } else {
                    (s.ser.dit, s.ser.dah)
                }
            }
            PaddlePortOwner::Radio | PaddlePortOwner::Cat | PaddlePortOwner::Link => (false, false),
        };

        let out = match src {
            PaddleSource::Auto => PaddleInput {
                dit: s.btn.dit || s.bt.dit,
                dah: s.btn.dah || s.bt.dah,
            },
            PaddleSource::SideButtons => s.btn,
            PaddleSource::AccPort => PaddleInput { dit: ext_dit, dah: ext_dah },
            PaddleSource::Serial => PaddleInput {
                dit: ext_dit || s.bt.dit,
                dah: ext_dah || s.bt.dah,
            },
        };
        (out, pin_mode)
    }
}

impl Default for PogoPortDecoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Shared 1 ms paddle rising-edge and consecutive-release duration tracker.
/// Used identically across cold-start TX wait, `KeyDown`, and `InterElem`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PaddleEdgeTracker {
    prev_dit: bool,
    prev_dah: bool,
    dit_off_ms: u8,
    dah_off_ms: u8,
}

/// Edge and pre-tick consecutive release duration computed by [`PaddleEdgeTracker::step`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PaddleEdges {
    pub dit_rise: bool,
    pub dah_rise: bool,
    pub dit_was_off: u8,
    pub dah_was_off: u8,
}

impl PaddleEdgeTracker {
    /// Minimum consecutive release duration (ms) before a rising edge on the same paddle
    /// counts as a deliberate new tap rather than a mechanical release contact bounce.
    pub const SAME_REARM_MS: u8 = 8;

    pub const fn new() -> Self {
        Self {
            prev_dit: false,
            prev_dah: false,
            dit_off_ms: 255,
            dah_off_ms: 255,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    #[inline]
    pub fn step(&mut self, dit: bool, dah: bool) -> PaddleEdges {
        let dit_rise = dit && !self.prev_dit;
        let dah_rise = dah && !self.prev_dah;
        let dit_was_off = self.dit_off_ms;
        let dah_was_off = self.dah_off_ms;
        self.dit_off_ms = if dit { 0 } else { self.dit_off_ms.saturating_add(1) };
        self.dah_off_ms = if dah { 0 } else { self.dah_off_ms.saturating_add(1) };
        self.prev_dit = dit;
        self.prev_dah = dah;
        PaddleEdges {
            dit_rise,
            dah_rise,
            dit_was_off,
            dah_was_off,
        }
    }
}

impl Default for PaddleEdgeTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of advancing [`PendingKeying::tick_1ms`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingTick {
    pub out: KeyerOutput,
    /// True on the first ms of a cold-start TX wait so the caller can wake the UI/Radio task.
    pub wake_tx: bool,
}

const Q_CAP: usize = 8;
const EV_MANUAL_BIT: u16 = 0x8000;
const EV_DOWN_BIT: u16 = 0x4000;
const EV_MS_MASK: u16 = 0x3FFF;

#[inline]
const fn ev_auto(e: Elem) -> u16 {
    match e {
        Elem::Dit => 0,
        Elem::Dah => 1,
    }
}

#[inline]
const fn ev_manual(down: bool, ms: u16) -> u16 {
    EV_MANUAL_BIT | if down { EV_DOWN_BIT } else { 0 } | (ms & EV_MS_MASK)
}

#[inline]
const fn ev_is_manual(v: u16) -> bool {
    (v & EV_MANUAL_BIT) != 0
}

#[inline]
const fn ev_manual_down(v: u16) -> bool {
    (v & EV_DOWN_BIT) != 0
}

#[inline]
const fn ev_manual_ms(v: u16) -> u16 {
    v & EV_MS_MASK
}

#[inline]
const fn ev_to_elem(v: u16) -> Elem {
    if (v & 1) != 0 { Elem::Dah } else { Elem::Dit }
}

/// Bounded cold-start TX-wait buffer and replay coordinator for [`IambicKeyer`].
///
/// - In automatic modes (`IambicA`, `IambicB`, `Ultimatic`), buffers up to 8 ordered elements
///   using [`PaddleEdgeTracker`] and hands both the element queue and edge state seamlessly into
///   [`IambicKeyer`] when `tx_ready` asserts.
/// - In manual modes (`Straight`, and manual Dah in `Bug`), buffers timestamped key-down / key-up
///   durations and replays them verbatim once `tx_ready` asserts, snapping back to 0-latency live
///   keying as soon as no key-down spans remain queued.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PendingKeying {
    q: [u16; Q_CAP],
    head: u8,
    len: u8,
    waiting_tx_ms: u16,
    edges: PaddleEdgeTracker,
    squeezed: bool,
    last_mode: KeyerMode,
}

impl PendingKeying {
    /// Max wait for `Radio::rtcw_tx()` to latch relay + BK4829 (`RTCW_TX_READY`) before failing safe.
    /// Must exceed a full bit-banged ST7789 screen + toast redraw (~200 ms) plus T/R relay settle (~50 ms).
    pub const TX_WAIT_TIMEOUT_MS: u16 = 600;

    pub const fn new() -> Self {
        Self {
            q: [0; Q_CAP],
            head: 0,
            len: 0,
            waiting_tx_ms: 0,
            edges: PaddleEdgeTracker::new(),
            squeezed: false,
            last_mode: KeyerMode::IambicB,
        }
    }

    pub fn reset(&mut self) {
        self.head = 0;
        self.len = 0;
        self.waiting_tx_ms = 0;
        self.edges.reset();
        self.squeezed = false;
    }

    #[inline]
    pub fn clear_queue(&mut self) {
        self.head = 0;
        self.len = 0;
        self.squeezed = false;
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    fn idx(&self, offset: u8) -> usize {
        ((self.head as usize) + (offset as usize)) & (Q_CAP - 1)
    }

    #[inline(always)]
    fn peek_head(&self) -> u16 {
        self.q[(self.head as usize) & (Q_CAP - 1)]
    }

    fn push_raw(&mut self, v: u16) {
        if (self.len as usize) < Q_CAP {
            let i = self.idx(self.len);
            self.q[i] = v;
            self.len += 1;
        }
    }

    fn pop_raw(&mut self) -> Option<u16> {
        if self.len == 0 {
            return None;
        }
        let v = self.peek_head();
        self.head = (self.head.wrapping_add(1)) & ((Q_CAP - 1) as u8);
        self.len -= 1;
        Some(v)
    }

    fn push_manual_ms(&mut self, down: bool) {
        if self.len > 0 {
            let tail_i = self.idx(self.len - 1);
            let tail = self.q[tail_i];
            if ev_is_manual(tail) && ev_manual_down(tail) == down {
                let ms = ev_manual_ms(tail);
                if ms < EV_MS_MASK {
                    self.q[tail_i] = ev_manual(down, ms + 1);
                    return;
                }
            }
        }
        self.push_raw(ev_manual(down, 1));
    }

    fn has_active_event(&self) -> bool {
        let mut i = 0u8;
        while i < self.len {
            let v = self.q[self.idx(i)];
            if !ev_is_manual(v) || ev_manual_down(v) {
                return true;
            }
            i += 1;
        }
        false
    }

    fn tail_is_manual(&self) -> bool {
        self.len > 0 && ev_is_manual(self.q[self.idx(self.len - 1)])
    }

    fn record_manual_or_bug(&mut self, is_bug: bool, dit: bool, dah: bool, edges: PaddleEdges) {
        if !is_bug {
            let down = dit || dah;
            if down || !self.is_empty() {
                self.push_manual_ms(down);
            }
        } else if dah {
            self.push_manual_ms(true);
        } else if self.is_empty() {
            if dit {
                self.push_raw(ev_auto(Elem::Dit));
            }
        } else if edges.dit_rise && edges.dit_was_off >= PaddleEdgeTracker::SAME_REARM_MS {
            self.push_raw(ev_auto(Elem::Dit));
        } else if self.tail_is_manual() {
            self.push_manual_ms(false);
        }
    }

    fn drain_leading_auto(&mut self, keyer: &mut IambicKeyer, prime: bool, squeezed: bool) {
        let mut eq = ElemQueue::new();
        while self.len > 0 && !ev_is_manual(self.peek_head()) {
            if let Some(v) = self.pop_raw() {
                if prime {
                    eq.push(ev_to_elem(v));
                } else {
                    keyer.push_tap(ev_to_elem(v));
                }
            }
        }
        if prime {
            keyer.prime_from_pending(eq, self.edges, squeezed);
        }
    }

    /// Advance the cold-start gate and underlying [`IambicKeyer`] by 1 ms.
    #[inline(never)]
    pub fn tick_1ms(
        &mut self,
        keyer: &mut IambicKeyer,
        raw_paddle: PaddleInput,
        live_tx: bool,
        tx_ready: bool,
    ) -> PendingTick {
        let mode = keyer.cfg.mode;
        if mode != self.last_mode {
            self.last_mode = mode;
            self.clear_queue();
            self.waiting_tx_ms = 0;
        }

        let (dit, dah) = if keyer.cfg.reverse_paddles {
            (raw_paddle.dah, raw_paddle.dit)
        } else {
            (raw_paddle.dit, raw_paddle.dah)
        };

        if live_tx && !tx_ready {
            if (dit || dah) && keyer.macro_active() {
                keyer.abort_macro();
            }
            if !(dit || dah || !self.is_empty() || keyer.is_sending_or_queued()) {
                self.waiting_tx_ms = 0;
                self.clear_queue();
                let _ = self.edges.step(false, false);
                return PendingTick::default();
            }

            let wake_tx = self.waiting_tx_ms == 0;
            let edges = self.edges.step(dit, dah);
            match mode {
                KeyerMode::Straight | KeyerMode::Bug => {
                    self.record_manual_or_bug(mode == KeyerMode::Bug, dit, dah, edges);
                }
                KeyerMode::IambicA | KeyerMode::IambicB | KeyerMode::Ultimatic => {
                    if self.is_empty() {
                        if dit {
                            self.push_raw(ev_auto(Elem::Dit));
                            self.squeezed = dah;
                        } else if dah {
                            self.push_raw(ev_auto(Elem::Dah));
                        }
                    } else if dit && dah {
                        self.squeezed = true;
                    } else {
                        if edges.dit_rise && edges.dit_was_off >= PaddleEdgeTracker::SAME_REARM_MS {
                            self.push_raw(ev_auto(Elem::Dit));
                        }
                        if edges.dah_rise && edges.dah_was_off >= PaddleEdgeTracker::SAME_REARM_MS {
                            self.push_raw(ev_auto(Elem::Dah));
                        }
                    }
                }
            }

            self.waiting_tx_ms = self.waiting_tx_ms.saturating_add(1);
            if self.waiting_tx_ms >= Self::TX_WAIT_TIMEOUT_MS {
                keyer.abort_macro();
                self.reset();
                return PendingTick::default();
            }

            return PendingTick {
                out: KeyerOutput {
                    tx_hold: true,
                    rf_key_down: false,
                    sidetone_on: false,
                    echoed_char: None,
                },
                wake_tx,
            };
        }

        // TX is ready (or practice mode): compute single `feed` for one `keyer.tick_1ms(feed)` call.
        let just_ready = self.waiting_tx_ms > 0;
        self.waiting_tx_ms = 0;

        let feed = match mode {
            KeyerMode::IambicA | KeyerMode::IambicB | KeyerMode::Ultimatic => {
                if just_ready {
                    let squeezed = self.squeezed;
                    self.squeezed = false;
                    self.drain_leading_auto(keyer, true, squeezed);
                }
                self.clear_queue();
                raw_paddle
            }
            KeyerMode::Straight | KeyerMode::Bug => {
                let edges = self.edges.step(dit, dah);
                if self.is_empty() {
                    raw_paddle
                } else {
                    let is_bug = mode == KeyerMode::Bug;
                    self.record_manual_or_bug(is_bug, dit, dah, edges);

                    if is_bug && keyer.is_auto_busy() {
                        self.drain_leading_auto(keyer, false, false);
                        PaddleInput::default()
                    } else if !self.has_active_event() {
                        self.clear_queue();
                        PaddleInput::default()
                    } else if is_bug && !ev_is_manual(self.peek_head()) {
                        self.drain_leading_auto(keyer, true, false);
                        PaddleInput::default()
                    } else {
                        let down = self.consume_manual_1ms();
                        if !self.has_active_event() {
                            self.clear_queue();
                        }
                        if !down {
                            PaddleInput::default()
                        } else if !is_bug || keyer.cfg.reverse_paddles {
                            PaddleInput { dit: true, dah: false }
                        } else {
                            PaddleInput { dit: false, dah: true }
                        }
                    }
                }
            }
        };

        let out = keyer.tick_1ms(feed);
        PendingTick { out, wake_tx: false }
    }

    fn consume_manual_1ms(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let hi = (self.head as usize) & (Q_CAP - 1);
        let v = self.q[hi];
        if !ev_is_manual(v) {
            return false;
        }
        let down = ev_manual_down(v);
        let rem = ev_manual_ms(v);
        if rem <= 1 {
            let _ = self.pop_raw();
        } else {
            self.q[hi] = ev_manual(down, rem - 1);
        }
        down
    }
}

impl Default for PendingKeying {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyer::KeyerConfig;

    /// Run a simulated paddle sequence with a configurable TX startup readiness delay (`startup_ms`).
    /// Returns `(runs, count, gaps, gap_count)` of RF key-down durations and inter-run gaps.
    fn sim_pipeline(
        cfg: KeyerConfig,
        startup_ms: u16,
        steps: &[(u16, bool, bool)],
    ) -> ([u16; 16], usize, [u16; 16], usize) {
        let mut keyer = IambicKeyer::new(cfg);
        let mut pending = PendingKeying::new();
        let mut tx_hold_ms = 0u16;
        let mut runs = [0u16; 16];
        let mut n_runs = 0usize;
        let mut gaps = [0u16; 16];
        let mut n_gaps = 0usize;
        let mut cur_on = 0u16;
        let mut cur_off = 0u16;
        let mut seen_on = false;

        for &(ms, dit, dah) in steps {
            for _ in 0..ms {
                let tx_ready = tx_hold_ms >= startup_ms;
                let tick = pending.tick_1ms(&mut keyer, PaddleInput { dit, dah }, !cfg.practice, tx_ready);
                if tick.out.tx_hold {
                    tx_hold_ms = tx_hold_ms.saturating_add(1);
                } else {
                    tx_hold_ms = 0;
                }
                if tick.out.rf_key_down {
                    if seen_on && cur_off > 0 && n_gaps < gaps.len() {
                        gaps[n_gaps] = cur_off;
                        n_gaps += 1;
                    }
                    cur_off = 0;
                    cur_on += 1;
                    seen_on = true;
                } else {
                    if cur_on > 0 {
                        if n_runs < runs.len() {
                            runs[n_runs] = cur_on;
                            n_runs += 1;
                        }
                        cur_on = 0;
                    }
                    if seen_on {
                        cur_off += 1;
                    }
                }
            }
        }
        if cur_on > 0 && n_runs < runs.len() {
            runs[n_runs] = cur_on;
            n_runs += 1;
        }
        (runs, n_runs, gaps, n_gaps)
    }

    #[test]
    fn finding1_auto_disconnecting_accessory_never_triggers_tx() {
        let mut port = PogoPortDecoder::new();
        let mut keyer = IambicKeyer::new(KeyerConfig { wpm: 18, ..Default::default() });
        let mut pending = PendingKeying::new();
        let mut tx_ms = 0u16;
        let mut key_down_ms = 0u32;

        // Seat speaker-mic / K1 adapter for 50 ms in default AUTO
        for _ in 0..50 {
            let (p, pin) = port.poll_1ms(
                PaddleSource::Auto,
                false,
                false,
                PogoSample { acc_det_low: true, ..Default::default() },
            );
            assert_eq!(pin, None);
            let tick = pending.tick_1ms(&mut keyer, p, true, tx_ms >= 25);
            tx_ms = if tick.out.tx_hold { tx_ms + 1 } else { 0 };
            if tick.out.rf_key_down {
                key_down_ms += 1;
            }
        }
        // Disconnect accessory (PC15 goes HIGH and stays HIGH for 3.5 s)
        for _ in 0..3500 {
            let (p, pin) = port.poll_1ms(
                PaddleSource::Auto,
                false,
                false,
                PogoSample { acc_det_low: false, ..Default::default() },
            );
            assert_eq!(pin, None);
            let tick = pending.tick_1ms(&mut keyer, p, true, tx_ms >= 25);
            tx_ms = if tick.out.tx_hold { tx_ms + 1 } else { 0 };
            if tick.out.rf_key_down {
                key_down_ms += 1;
            }
        }
        assert_eq!(key_down_ms, 0, "disconnecting accessory in AUTO must never key RF");
    }

    #[test]
    fn finding1_explicit_acc_port_k1_works_and_restores_inpu() {
        let mut port = PogoPortDecoder::new();
        // Arm K1 adapter in explicit AccPort (25 ms low)
        for _ in 0..25 {
            let (p, _) = port.poll_1ms(
                PaddleSource::AccPort,
                false,
                false,
                PogoSample { acc_det_low: true, ..Default::default() },
            );
            assert!(!p.dit && !p.dah);
        }
        // Press K1 Dah (PC15 HIGH for 20 ms): switches to InFloat at 3 ms, outputs Dah
        let mut saw_infloat = false;
        let mut saw_dah = false;
        for _ in 0..20 {
            let (p, pin) = port.poll_1ms(
                PaddleSource::AccPort,
                false,
                false,
                PogoSample { acc_det_low: false, ..Default::default() },
            );
            if pin == Some(AccDetPinMode::InFloat) {
                saw_infloat = true;
            }
            if p.dah {
                saw_dah = true;
            }
        }
        assert!(saw_infloat && saw_dah);
        // Release K1 Dah (PC15 LOW): immediately restores InPu
        let (_, pin) = port.poll_1ms(
            PaddleSource::AccPort,
            false,
            false,
            PogoSample { acc_det_low: true, ..Default::default() },
        );
        assert_eq!(pin, Some(AccDetPinMode::InPu));
    }

    #[test]
    fn finding2_usb_cat_and_link_symmetrically_gate_pe6_and_pc11_and_require_release() {
        let mut port = PogoPortDecoder::new();

        // AUTO with active USB Link: PE6 asserted for 10 ms -> 0 Dit
        for _ in 0..10 {
            let (p, _) = port.poll_1ms(
                PaddleSource::Auto,
                false,
                true,
                PogoSample { pe6_low: true, ..Default::default() },
            );
            assert!(!p.dit && !p.dah, "AUTO + Link must not read PE6");
        }
        // AUTO with USB CAT enabled: PE6 asserted for 10 ms -> 0 Dit
        for _ in 0..10 {
            let (p, _) = port.poll_1ms(
                PaddleSource::Auto,
                true,
                false,
                PogoSample { pe6_low: true, ..Default::default() },
            );
            assert!(!p.dit && !p.dah, "AUTO + CAT must not read PE6");
        }
        // AccPort with Link or CAT active: both PE6 and PC11 gated off
        for &(cat, link) in &[(true, false), (false, true)] {
            for _ in 0..10 {
                let (p, _) = port.poll_1ms(
                    PaddleSource::AccPort,
                    cat,
                    link,
                    PogoSample { pe6_low: true, pc11_low: true, ..Default::default() },
                );
                assert!(!p.dit && !p.dah, "CAT/Link must gate both PE6 and PC11 in AccPort");
            }
        }
        // Transition Link -> Pogo while PE6 is STILL held: must NOT key until cleanly released!
        for _ in 0..10 {
            let (p, _) = port.poll_1ms(
                PaddleSource::AccPort,
                false,
                false,
                PogoSample { pe6_low: true, ..Default::default() },
            );
            assert!(!p.dit, "ownership transition into Pogo must require release before rearming");
        }
        // Release both paddles for 1 ms -> now rearmed
        let (p, _) = port.poll_1ms(PaddleSource::AccPort, false, false, PogoSample::default());
        assert!(!p.dit && !p.dah);
        // Single-sample UART HELLO start-bit low glitch on PC11 before LINK_SESSION: must NOT latch Dah!
        for _ in 0..5 {
            let (p1, _) = port.poll_1ms(
                PaddleSource::AccPort,
                false,
                false,
                PogoSample { pc11_low: true, ..Default::default() },
            );
            let (p2, _) = port.poll_1ms(
                PaddleSource::AccPort,
                false,
                false,
                PogoSample { pc11_low: false, ..Default::default() },
            );
            assert!(!p1.dah && !p2.dah, "1 ms UART glitch on PC11 must not latch Dah");
        }
        // Deliberate direct-pogo Dah press (>= 2 ms on PC11): latches Dah cleanly
        let (p1, _) = port.poll_1ms(
            PaddleSource::AccPort,
            false,
            false,
            PogoSample { pc11_low: true, ..Default::default() },
        );
        let (p2, _) = port.poll_1ms(
            PaddleSource::AccPort,
            false,
            false,
            PogoSample { pc11_low: true, ..Default::default() },
        );
        assert!(!p1.dah && p2.dah, "2 ms direct-pogo PC11 press must latch Dah");
    }

    #[test]
    fn finding3_fast_45_wpm_s_h_5_across_startup_delays() {
        let cfg = KeyerConfig { mode: KeyerMode::IambicB, wpm: 45, ..Default::default() };

        // Both aggressive 37 ms tap cadence (15 on / 22 off) AND nominal 54 ms cadence (20 on / 34 off)
        for &(on_ms, off_ms) in &[(15u16, 22u16), (20u16, 34u16)] {
            for &startup_ms in &[0u16, 25, 45, 60] {
                for &count in &[3usize, 4, 5] {
                    let mut steps = [(0u16, false, false); 12];
                    let mut idx = 0;
                    for i in 0..count {
                        steps[idx] = (on_ms, true, false);
                        idx += 1;
                        if i + 1 < count {
                            steps[idx] = (off_ms, false, false);
                            idx += 1;
                        }
                    }
                    steps[idx] = (400, false, false);
                    idx += 1;
                    let (runs, n, _, _) = sim_pipeline(cfg, startup_ms, &steps[..idx]);
                    assert_eq!(
                        n, count,
                        "45 WPM {count}-dit char ({on_ms}/{off_ms} ms) at startup={startup_ms} ms dropped elements: {:?}",
                        &runs[..n]
                    );
                }
            }
        }

        // Cold-start Mode A vs Mode B squeeze release before TX ready
        let (runs_a, na, _, _) = sim_pipeline(
            KeyerConfig { mode: KeyerMode::IambicA, wpm: 45, ..Default::default() },
            25,
            &[(20, true, true), (250, false, false)],
        );
        assert_eq!(na, 1, "Mode A cold-start squeeze release must stop after 1 element, got {:?}", &runs_a[..na]);
        let (runs_b, nb, _, _) = sim_pipeline(
            KeyerConfig { mode: KeyerMode::IambicB, wpm: 45, ..Default::default() },
            25,
            &[(20, true, true), (250, false, false)],
        );
        assert_eq!(nb, 2, "Mode B cold-start squeeze release must emit 2 elements, got {:?}", &runs_b[..nb]);
    }

    #[test]
    fn finding4_cold_start_and_inter_elem_reject_cumulative_release_bounces() {
        let cfg = KeyerConfig { mode: KeyerMode::IambicB, wpm: 40, ..Default::default() };

        // Cold-start Dah with two 4 ms release bounces (cumulative off = 8 ms, consecutive max = 4 ms) -> 1 Dah (T), not M
        let (runs, n, _, _) = sim_pipeline(
            cfg,
            25,
            &[
                (10, false, true),
                (4, false, false),
                (2, false, true),
                (4, false, false),
                (2, false, true),
                (250, false, false),
            ],
        );
        assert_eq!(n, 1, "cumulative 4+4 ms cold-start bounces must not double Dah into M, got {:?}", &runs[..n]);
        assert_eq!(runs[0], 90);

        // InterElem bounce right after a 90 ms Dah ends: release at t=88, bounce at t=92 (was_off = 4 < 8) -> 1 Dah (T), not M
        let (runs2, n2, _, _) = sim_pipeline(
            cfg,
            0,
            &[
                (88, false, true),
                (4, false, false), // enters InterElem at t=90, total consecutive off = 4 ms
                (2, false, true),  // contact bounce inside InterElem!
                (200, false, false),
            ],
        );
        assert_eq!(n2, 1, "InterElem bounce (4 ms off) must not turn T into M, got {:?}", &runs2[..n2]);
        assert_eq!(runs2[0], 90);
    }

    #[test]
    fn finding5_straight_key_and_bug_preserve_manual_timing_across_startup() {
        // Straight key: 65 ms at 0 ms startup -> 65 ms
        let sk = KeyerConfig { mode: KeyerMode::Straight, wpm: 20, ..Default::default() };
        let (r, n, _, _) = sim_pipeline(sk, 0, &[(65, true, false), (100, false, false)]);
        assert_eq!((n, r[0]), (1, 65));

        // Straight key: 65 ms at 25 ms startup -> exact 65 ms
        let (r, n, _, _) = sim_pipeline(sk, 25, &[(65, true, false), (150, false, false)]);
        assert_eq!((n, r[0]), (1, 65), "straight key 65 ms with 25 ms startup got {:?}", &r[..n]);

        // Straight key: 20 ms at 25 ms startup -> exact 20 ms
        let (r, n, _, _) = sim_pipeline(sk, 25, &[(20, true, false), (150, false, false)]);
        assert_eq!((n, r[0]), (1, 20), "straight key 20 ms with 25 ms startup got {:?}", &r[..n]);

        // Straight key: two presses (20 on / 20 off / 30 on) at 25 ms startup -> exact [20, 30] with 20 ms gap
        let (r, n, g, ng) = sim_pipeline(
            sk,
            25,
            &[(20, true, false), (20, false, false), (30, true, false), (150, false, false)],
        );
        assert_eq!((n, r[0], r[1], ng, g[0]), (2, 20, 30, 1, 20));

        // Bug manual Dah: 20 ms at 25 ms startup -> exact 20 ms (not 1 ms!)
        let bug = KeyerConfig { mode: KeyerMode::Bug, wpm: 45, ..Default::default() };
        let (r, n, _, _) = sim_pipeline(bug, 25, &[(20, false, true), (150, false, false)]);
        assert_eq!((n, r[0]), (1, 20), "bug manual 20 ms dah with 25 ms startup got {:?}", &r[..n]);

        // Bug manual Dah: 65 ms at 25 ms startup -> exact 65 ms
        let (r, n, _, _) = sim_pipeline(bug, 25, &[(65, false, true), (150, false, false)]);
        assert_eq!((n, r[0]), (1, 65), "bug manual 65 ms dah with 25 ms startup got {:?}", &r[..n]);

        // Bug Dit tap + 20 ms manual Dah during 45 ms startup -> 1 auto Dit (27 ms) + 1 manual Dah (20 ms), NOT auto 80 ms Dah!
        let (r, n, _, _) = sim_pipeline(
            bug,
            45,
            &[(15, true, false), (5, false, false), (20, false, true), (250, false, false)],
        );
        assert_eq!(n, 2, "bug auto dit + manual dah expected 2 runs, got {:?}", &r[..n]);
        assert_eq!(r[0], 27, "auto dit at 45 WPM should be 27 ms, got {}", r[0]);
        assert_eq!(r[1], 20, "manual bug dah must stay 20 ms (not automatic 80 ms), got {}", r[1]);
    }
}
