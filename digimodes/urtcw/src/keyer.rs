//! Zero-allocation `no_std` CW iambic keyer with Mode A, Mode B, Ultimatic, Straight Key, Bug,
//! semi-break-in hang timer, practice mode, and interruptible text macro playback.

use crate::morse::{decode_pattern, encode_char, Pattern};

/// Keying mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KeyerMode {
    /// Iambic Mode B (Curtis B): releasing both paddles during a squeeze completes one extra opposite element.
    IambicB,
    /// Iambic Mode A (Curtis A): releasing both paddles stops after the current element.
    IambicA,
    /// Ultimatic: when both paddles are held, the most recently pressed paddle repeats.
    Ultimatic,
    /// Straight key: either paddle directly keys the transmitter (manual timing).
    Straight,
    /// Semi-automatic bug: dit paddle sends automatic dits; dah paddle is manual straight key.
    Bug,
}

/// Physical paddle input state (active-high booleans after debouncing / GPIO inversion).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PaddleInput {
    pub dit: bool,
    pub dah: bool,
}

/// Keyer configuration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct KeyerConfig {
    pub mode: KeyerMode,
    /// Speed in words per minute (`5..=45`, standard PARIS `1200 / wpm` ms per dit).
    pub wpm: u8,
    /// Keying weight in percent (`40..=60`, `50` = nominal 1:1 dit/space, 3:1 dah/dit).
    pub weight_pct: u8,
    /// Swap dit and dah paddles.
    pub reverse_paddles: bool,
    /// Semi-break-in TX holdover delay after key-up (`ms`, e.g. `400`).
    pub break_in_hang_ms: u16,
    /// Practice mode: generates sidetone and echoes characters, but never asserts `tx_hold`.
    pub practice: bool,
}

impl KeyerConfig {
    pub const fn default_const() -> Self {
        Self {
            mode: KeyerMode::IambicB,
            wpm: 18,
            weight_pct: 50,
            reverse_paddles: false,
            break_in_hang_ms: 850,
            practice: false,
        }
    }
}

impl Default for KeyerConfig {
    fn default() -> Self {
        Self::default_const()
    }
}

/// Outputs produced on each [`IambicKeyer::tick`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyerOutput {
    /// True while the transmitter should stay latched in TX (semi-break-in active). Always `false` in practice mode.
    pub tx_hold: bool,
    /// True while the RF carrier should be keyed on (feeds `DAC2` PA ramp). Always `false` in practice mode.
    pub rf_key_down: bool,
    /// True while the local sidetone oscillator (`DAC1`) should sound.
    pub sidetone_on: bool,
    /// Decoded/echoed ASCII character completed on this tick (for on-screen TX display).
    pub echoed_char: Option<u8>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Elem {
    Dit,
    Dah,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum State {
    Idle,
    KeyDown { elem: Elem, rem_ms: u16 },
    InterElem { last: Elem, rem_ms: u16 },
    MacroGap { rem_ms: u16 },
}

const MACRO_CAP: usize = 48;

/// Standalone iambic + macro CW keyer.
pub struct IambicKeyer {
    pub cfg: KeyerConfig,
    state: State,
    /// Latched opposite paddle memory (for Iambic A/B squeeze and early press).
    mem_dit: bool,
    mem_dah: bool,
    /// Track whether both paddles were squeezed during the current element (for Mode B).
    squeezed_in_elem: bool,
    /// Track previous raw paddle state to detect most-recent edge (for Ultimatic).
    prev_dit: bool,
    prev_dah: bool,
    last_pressed: Option<Elem>,
    /// Remaining semi-break-in hang time (`ms`).
    hang_rem_ms: u16,
    /// Accumulator for echoing manually keyed characters.
    echo_pat: Pattern,
    idle_ms: u16,
    /// Pending text macro queue.
    macro_buf: [u8; MACRO_CAP],
    macro_len: u8,
    macro_pos: u8,
    macro_pat: Pattern,
    macro_elem_idx: u8,
    /// Monotonic sequence counters incremented on `send_text` / `abort_macro` so a high-priority
    /// hardware keyer task can mirror UI-originated macro commands lock-free.
    pub send_seq: u16,
    pub abort_seq: u16,
}

impl IambicKeyer {
    pub const fn new(cfg: KeyerConfig) -> Self {
        Self {
            cfg,
            state: State::Idle,
            mem_dit: false,
            mem_dah: false,
            squeezed_in_elem: false,
            prev_dit: false,
            prev_dah: false,
            last_pressed: None,
            hang_rem_ms: 0,
            echo_pat: Pattern::EMPTY,
            idle_ms: 0,
            macro_buf: [0; MACRO_CAP],
            macro_len: 0,
            macro_pos: 0,
            macro_pat: Pattern::EMPTY,
            macro_elem_idx: 0,
            send_seq: 0,
            abort_seq: 0,
        }
    }

    /// Nominal dit duration in milliseconds (`1200 / wpm`).
    #[inline]
    pub fn dit_ms(&self) -> u16 {
        let wpm = self.cfg.wpm.clamp(5, 45) as u16;
        1200 / wpm
    }

    #[inline]
    fn key_down_ms(&self, elem: Elem) -> u16 {
        let dit = self.dit_ms() as u32;
        let w = self.cfg.weight_pct.clamp(40, 60) as u32;
        // Weight shifts energy between key-down and inter-element space while keeping element+space constant.
        let base = match elem {
            Elem::Dit => dit,
            Elem::Dah => dit * 3,
        };
        let delta = ((dit * w) / 50) as i32 - dit as i32;
        (base as i32 + delta).max(10) as u16
    }

    #[inline]
    fn inter_elem_ms(&self) -> u16 {
        let dit = self.dit_ms() as u32;
        let w = self.cfg.weight_pct.clamp(40, 60) as u32;
        let delta = ((dit * w) / 50) as i32 - dit as i32;
        (dit as i32 - delta).max(10) as u16
    }

    /// Queue an ASCII text message (e.g. `b"CQ CQ DE NQ6N K"`) for automatic CW playback.
    /// Touching either physical paddle immediately aborts playback.
    pub fn send_text(&mut self, text: &[u8]) {
        let n = text.len().min(MACRO_CAP);
        self.macro_buf[..n].copy_from_slice(&text[..n]);
        self.macro_len = n as u8;
        self.macro_pos = 0;
        self.macro_pat = Pattern::EMPTY;
        self.macro_elem_idx = 0;
        self.send_seq = self.send_seq.wrapping_add(1);
    }

    /// Abort any active macro playback immediately.
    pub fn abort_macro(&mut self) {
        self.macro_len = 0;
        self.macro_pos = 0;
        self.macro_pat = Pattern::EMPTY;
        self.macro_elem_idx = 0;
        if matches!(self.state, State::MacroGap { .. }) {
            self.state = State::Idle;
        }
        self.abort_seq = self.abort_seq.wrapping_add(1);
    }

    /// Queued macro ASCII bytes (valid immediately after `send_text`).
    #[inline]
    pub fn macro_bytes(&self) -> &[u8] {
        &self.macro_buf[..self.macro_len as usize]
    }

    /// Clear UI-mirrored macro state without bumping `abort_seq` when the real-time keyer finishes.
    #[inline]
    pub fn clear_macro_mirror(&mut self) {
        self.macro_len = 0;
        self.macro_pos = 0;
        self.macro_pat = Pattern::EMPTY;
        self.macro_elem_idx = 0;
    }

    /// Reset all active keying / hang state (e.g. when leaving CW screen).
    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.mem_dit = false;
        self.mem_dah = false;
        self.squeezed_in_elem = false;
        self.prev_dit = false;
        self.prev_dah = false;
        self.last_pressed = None;
        self.hang_rem_ms = 0;
        self.echo_pat = Pattern::EMPTY;
        self.idle_ms = 0;
        self.macro_len = 0;
        self.macro_pos = 0;
        self.macro_pat = Pattern::EMPTY;
        self.macro_elem_idx = 0;
    }

    /// True if a text macro is currently being sent.
    #[inline]
    pub fn macro_active(&self) -> bool {
        self.macro_pos < self.macro_len || !self.macro_pat.is_empty()
    }

    /// True if the keyer is actively keying, waiting in an element/macro gap, or has a queued macro.
    #[inline]
    pub fn is_sending_or_queued(&self) -> bool {
        !matches!(self.state, State::Idle) || self.macro_active()
    }

    /// Advance the keyer by `dt_ms` milliseconds with exact 1 ms internal stepping so large or
    /// variable caller tick intervals never lose remainder milliseconds across element boundaries.
    pub fn tick(&mut self, dt_ms: u16, raw: PaddleInput) -> KeyerOutput {
        let steps = dt_ms.max(1);
        let mut out = KeyerOutput {
            tx_hold: false,
            rf_key_down: false,
            sidetone_on: false,
            echoed_char: None,
        };
        let mut echoed = None;
        for _ in 0..steps {
            out = self.tick_1ms(raw);
            if out.echoed_char.is_some() {
                echoed = out.echoed_char;
            }
        }
        out.echoed_char = echoed;
        out
    }

    pub fn tick_1ms(&mut self, raw: PaddleInput) -> KeyerOutput {
        let dt_ms: u16 = 1;
        let (dit, dah) = if self.cfg.reverse_paddles {
            (raw.dah, raw.dit)
        } else {
            (raw.dit, raw.dah)
        };

        // Detect rising edges for Ultimatic priority
        if dit && !self.prev_dit {
            self.last_pressed = Some(Elem::Dit);
        }
        if dah && !self.prev_dah {
            self.last_pressed = Some(Elem::Dah);
        }
        self.prev_dit = dit;
        self.prev_dah = dah;

        // Manual paddle touch always aborts automatic macro playback immediately
        if (dit || dah) && self.macro_active() {
            self.abort_macro();
        }

        let mut echoed_char = None;
        let key_down = match self.cfg.mode {
            KeyerMode::Straight => {
                if self.macro_active() {
                    self.step_auto(dt_ms, false, false, &mut echoed_char)
                } else {
                    self.state = State::Idle;
                    dit || dah
                }
            }
            KeyerMode::Bug => {
                if self.macro_active() {
                    self.step_auto(dt_ms, false, false, &mut echoed_char)
                } else if dah && !matches!(self.state, State::KeyDown { elem: Elem::Dit, .. }) {
                    self.state = State::Idle;
                    true
                } else {
                    self.step_auto(dt_ms, dit, false, &mut echoed_char)
                }
            }
            KeyerMode::IambicA | KeyerMode::IambicB | KeyerMode::Ultimatic => {
                self.step_auto(dt_ms, dit, dah, &mut echoed_char)
            }
        };

        // Semi-break-in hang timer
        if key_down {
            self.hang_rem_ms = self.cfg.break_in_hang_ms.max(50);
        } else {
            self.hang_rem_ms = self.hang_rem_ms.saturating_sub(dt_ms);
        }

        let tx_hold = !self.cfg.practice && (key_down || self.hang_rem_ms > 0);
        KeyerOutput {
            tx_hold,
            rf_key_down: !self.cfg.practice && key_down,
            sidetone_on: key_down,
            echoed_char,
        }
    }

    fn step_auto(&mut self, dt_ms: u16, dit: bool, dah: bool, echoed_char: &mut Option<u8>) -> bool {
        // Latch opposite paddle memory during active element or inter-element space
        match self.state {
            State::KeyDown { elem, .. } => {
                if dit && dah {
                    self.squeezed_in_elem = true;
                }
                if elem == Elem::Dit && dah {
                    self.mem_dah = true;
                } else if elem == Elem::Dah && dit {
                    self.mem_dit = true;
                }
            }
            State::InterElem { last, .. } => {
                if last == Elem::Dit && dah {
                    self.mem_dah = true;
                } else if last == Elem::Dah && dit {
                    self.mem_dit = true;
                }
            }
            State::Idle | State::MacroGap { .. } => {}
        }

        // Advance active timer
        match self.state {
            State::KeyDown { elem, rem_ms } => {
                if rem_ms > dt_ms {
                    self.state = State::KeyDown { elem, rem_ms: rem_ms - dt_ms };
                    return true;
                }
                // Element finished -> enter inter-element space
                if self.cfg.mode == KeyerMode::IambicB && self.squeezed_in_elem && !dit && !dah {
                    // Mode B: squeeze released during element -> queue one opposite element
                    match elem {
                        Elem::Dit => self.mem_dah = true,
                        Elem::Dah => self.mem_dit = true,
                    }
                }
                self.squeezed_in_elem = false;
                self.state = State::InterElem { last: elem, rem_ms: self.inter_elem_ms() };
                return false;
            }
            State::InterElem { last, rem_ms } => {
                if rem_ms > dt_ms {
                    self.state = State::InterElem { last, rem_ms: rem_ms - dt_ms };
                    return false;
                }
                // Inter-element space finished -> pick next element from paddle/memory or macro
                if let Some(next) = self.pick_next_paddle_elem(last, dit, dah) {
                    self.start_elem(next, true);
                    return true;
                }
                if self.macro_active() {
                    return self.advance_macro(echoed_char);
                }
                self.state = State::Idle;
                self.idle_ms = self.inter_elem_ms();
                return false;
            }
            State::MacroGap { rem_ms } => {
                if rem_ms > dt_ms {
                    self.state = State::MacroGap { rem_ms: rem_ms - dt_ms };
                    return false;
                }
                if self.macro_active() {
                    return self.advance_macro(echoed_char);
                }
                self.state = State::Idle;
                return false;
            }
            State::Idle => {
                // Check for manual paddle start
                if let Some(first) = self.pick_initial_paddle_elem(dit, dah) {
                    self.idle_ms = 0;
                    self.start_elem(first, true);
                    return true;
                }
                // Check for queued text macro
                if self.macro_active() {
                    return self.advance_macro(echoed_char);
                }
                // Flush echoed manual character after ~2.5 dits of silence
                if !self.echo_pat.is_empty() {
                    self.idle_ms = self.idle_ms.saturating_add(dt_ms);
                    if self.idle_ms >= self.dit_ms().saturating_mul(2) + self.dit_ms() / 2 {
                        *echoed_char = decode_pattern(self.echo_pat);
                        self.echo_pat = Pattern::EMPTY;
                    }
                }
                return false;
            }
        }
    }

    fn pick_initial_paddle_elem(&self, dit: bool, dah: bool) -> Option<Elem> {
        match (dit, dah) {
            (true, false) => Some(Elem::Dit),
            (false, true) => Some(Elem::Dah),
            (true, true) => Some(self.last_pressed.unwrap_or(Elem::Dit)),
            (false, false) => None,
        }
    }

    fn pick_next_paddle_elem(&mut self, last: Elem, dit: bool, dah: bool) -> Option<Elem> {
        let next = match self.cfg.mode {
            KeyerMode::Ultimatic => match (dit, dah) {
                (true, true) => self.last_pressed.or(Some(last)),
                (true, false) => Some(Elem::Dit),
                (false, true) => Some(Elem::Dah),
                (false, false) => None,
            },
            _ => {
                // Iambic A / B: alternate when opposite paddle is held or memorized
                match last {
                    Elem::Dit => {
                        if dah || self.mem_dah {
                            Some(Elem::Dah)
                        } else if dit || self.mem_dit {
                            Some(Elem::Dit)
                        } else {
                            None
                        }
                    }
                    Elem::Dah => {
                        if dit || self.mem_dit {
                            Some(Elem::Dit)
                        } else if dah || self.mem_dah {
                            Some(Elem::Dah)
                        } else {
                            None
                        }
                    }
                }
            }
        };
        if let Some(e) = next {
            match e {
                Elem::Dit => self.mem_dit = false,
                Elem::Dah => self.mem_dah = false,
            }
        } else {
            self.mem_dit = false;
            self.mem_dah = false;
        }
        next
    }

    fn start_elem(&mut self, elem: Elem, record_echo: bool) {
        if record_echo {
            if let Some(p) = self.echo_pat.push(elem == Elem::Dah) {
                self.echo_pat = p;
            }
        }
        self.squeezed_in_elem = false;
        self.state = State::KeyDown {
            elem,
            rem_ms: self.key_down_ms(elem),
        };
    }

    fn advance_macro(&mut self, echoed_char: &mut Option<u8>) -> bool {
        // Still sending elements of current character?
        if !self.macro_pat.is_empty() && self.macro_elem_idx < self.macro_pat.len() {
            let dah = self.macro_pat.elem(self.macro_elem_idx);
            self.macro_elem_idx += 1;
            self.start_elem(if dah { Elem::Dah } else { Elem::Dit }, false);
            return true;
        }

        // Just finished a character -> insert extra 2 dits (total 3 dits inter-character gap)
        if !self.macro_pat.is_empty() {
            self.macro_pat = Pattern::EMPTY;
            self.macro_elem_idx = 0;
            if self.macro_pos < self.macro_len {
                self.state = State::MacroGap {
                    rem_ms: self.dit_ms().saturating_mul(2),
                };
            } else {
                self.state = State::Idle;
            }
            return false;
        }

        // Load next character from macro buffer
        while self.macro_pos < self.macro_len {
            let ch = self.macro_buf[self.macro_pos as usize];
            self.macro_pos += 1;
            if ch == b' ' {
                *echoed_char = Some(b' ');
                // Word gap: 7 dits total (we already had 3 dits after previous char -> add 4 dits)
                self.state = State::MacroGap {
                    rem_ms: self.dit_ms().saturating_mul(4),
                };
                return false;
            }
            if let Some(pat) = encode_char(ch) {
                *echoed_char = Some(ch.to_ascii_uppercase());
                self.macro_pat = pat;
                self.macro_elem_idx = 1;
                let dah = pat.elem(0);
                self.start_elem(if dah { Elem::Dah } else { Elem::Dit }, false);
                return true;
            }
        }

        self.state = State::Idle;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_key_runs(keyer: &mut IambicKeyer, steps: &[(u16, bool, bool)]) -> (u16, [u16; 16], usize) {
        let mut runs = [0u16; 16];
        let mut n = 0usize;
        let mut cur = 0u16;
        let mut total_tx = 0u16;
        for &(ms, dit, dah) in steps {
            for _ in 0..ms {
                let out = keyer.tick(1, PaddleInput { dit, dah });
                if out.rf_key_down {
                    cur += 1;
                    total_tx += 1;
                } else if cur > 0 {
                    if n < runs.len() {
                        runs[n] = cur;
                        n += 1;
                    }
                    cur = 0;
                }
            }
        }
        if cur > 0 && n < runs.len() {
            runs[n] = cur;
            n += 1;
        }
        (total_tx, runs, n)
    }

    #[test]
    fn iambic_b_squeeze_sends_extra_element_after_release() {
        // 20 WPM -> dit = 60 ms, dah = 180 ms
        let mut k = IambicKeyer::new(KeyerConfig {
            mode: KeyerMode::IambicB,
            wpm: 20,
            ..Default::default()
        });
        // Press dah first, then squeeze dit during dah, then release both before dah finishes
        let (_, runs, n) = collect_key_runs(
            &mut k,
            &[
                (30, false, true),  // start dah
                (30, true, true),   // squeeze dit+dah
                (400, false, false), // release both -> Mode B finishes dah (180) + sends dit (60)
            ],
        );
        assert_eq!(n, 2, "Mode B should emit dah + dit, got {:?}", &runs[..n]);
        assert_eq!(runs[0], 180);
        assert_eq!(runs[1], 60);
    }

    #[test]
    fn iambic_a_squeeze_stops_cleanly_on_release() {
        let mut k = IambicKeyer::new(KeyerConfig {
            mode: KeyerMode::IambicA,
            wpm: 20,
            ..Default::default()
        });
        // Hold both through dit (60 ms) + dah (180 ms), release during dah -> Mode A sends 3rd only if mem latched
        // Release both at t=10 ms after starting dit only -> sends 1 dit
        let (_, runs, n) = collect_key_runs(
            &mut k,
            &[
                (20, true, false),
                (200, false, false),
            ],
        );
        assert_eq!(n, 1);
        assert_eq!(runs[0], 60);
    }

    #[test]
    fn ultimatic_repeats_most_recent_paddle() {
        let mut k = IambicKeyer::new(KeyerConfig {
            mode: KeyerMode::Ultimatic,
            wpm: 20,
            ..Default::default()
        });
        // Press dah, then add dit while holding dah -> Ultimatic finishes dah then repeats dits
        let (_, runs, n) = collect_key_runs(
            &mut k,
            &[
                (20, false, true),
                (400, true, true),
                (300, false, false),
            ],
        );
        assert!(n >= 3, "expected dah + dits, got {:?}", &runs[..n]);
        assert_eq!(runs[0], 180);
        assert_eq!(runs[1], 60);
        assert_eq!(runs[2], 60);
    }

    #[test]
    fn macro_aborts_immediately_on_paddle_touch() {
        let mut k = IambicKeyer::new(KeyerConfig {
            wpm: 20,
            ..Default::default()
        });
        k.send_text(b"CQ CQ DE NQ6N K");
        assert!(k.macro_active());
        for _ in 0..50 {
            k.tick(1, PaddleInput::default());
        }
        assert!(k.macro_active());
        k.tick(1, PaddleInput { dit: true, dah: false });
        assert!(!k.macro_active(), "paddle touch must abort macro immediately");
    }

    #[test]
    fn practice_mode_never_keys_rf() {
        let mut k = IambicKeyer::new(KeyerConfig {
            practice: true,
            wpm: 20,
            ..Default::default()
        });
        let out = k.tick(1, PaddleInput { dit: true, dah: false });
        assert!(out.sidetone_on);
        assert!(!out.rf_key_down);
        assert!(!out.tx_hold);
    }

    #[test]
    fn variable_dt_preserves_exact_1ms_timing_without_stretch() {
        let mut k1 = IambicKeyer::new(KeyerConfig {
            wpm: 20,
            ..Default::default()
        });
        let mut kv = IambicKeyer::new(KeyerConfig {
            wpm: 20,
            ..Default::default()
        });
        k1.send_text(b"CQ DE NQ6N");
        kv.send_text(b"CQ DE NQ6N");
        let steps = [1u16, 17, 23, 7, 13, 19, 5, 29, 11];
        let mut elapsed = 0usize;
        let mut idx = 0usize;
        while elapsed < 6000 {
            let dt = steps[idx % steps.len()];
            idx += 1;
            let mut o1 = KeyerOutput::default();
            for _ in 0..dt {
                o1 = k1.tick(1, PaddleInput::default());
            }
            let ov = kv.tick(dt, PaddleInput::default());
            assert_eq!(ov.rf_key_down, o1.rf_key_down, "mismatch at t={elapsed}ms (dt={dt})");
            assert_eq!(ov.sidetone_on, o1.sidetone_on, "sidetone mismatch at t={elapsed}ms");
            assert_eq!(ov.tx_hold, o1.tx_hold, "tx_hold mismatch at t={elapsed}ms");
            elapsed += dt as usize;
        }
        assert!(!k1.macro_active() && !kv.macro_active());
    }
}
