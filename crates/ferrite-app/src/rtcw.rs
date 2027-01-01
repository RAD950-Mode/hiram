//! RTCW ("Radtel CW") runtime state inside [`App`]: wraps `urtcw`'s `CwVfo`, `IambicKeyer`,
//! `CwMeter`, 24-bin `0–3.0 kHz` vertical panafall buffer, decoded RX text with caller auto-capture,
//! echoed TX text line, knob mode selector, `FAST/MED/SLOW` CW AGC, sidetone pitch/volume,
//! and customizable 1–9 CW memories.

use ferrite_core::freq::Freq10;
use ferrite_core::msg::RadioCmd;
use ferrite_core::urtcw::{
    CwMeter, CwVfo, IambicKeyer, KeyerConfig, KeyerMode, KeyerOutput, PaddleInput, PaddleSource,
};

use crate::App;

pub const RX_BUF_LEN: usize = 48;
pub const TX_BUF_LEN: usize = 24;
pub const RTCW_WF_BINS: usize = 24;
pub const RTCW_WF_ROWS: usize = 36;
pub const SKIM_SLOTS: usize = 3;
pub const SKIM_TEXT_LEN: usize = 28;

/// Convert a 128-pt @ 6 kHz CW Skimmer FFT bin (`k = 6..=57`, `46.875 Hz/bin`) to rounded Hz.
#[inline]
pub const fn skim_bin_hz(bin: u8) -> u16 {
    ((bin as u32 * 375 + 4) / 8) as u16
}

/// One live decoded CW Skimmer station slot (horizontal scrolling text + audio frequency).
#[derive(Copy, Clone)]
pub struct SkimSlot {
    pub bin: u8,
    pub freq_hz: u16,
    pub seq: u32,
    pub len: u8,
    pub buf: [u8; SKIM_TEXT_LEN],
}

impl SkimSlot {
    pub const fn empty() -> Self {
        Self { bin: 0, freq_hz: 0, seq: 0, len: 0, buf: [0; SKIM_TEXT_LEN] }
    }

    pub fn text(&self) -> &[u8] {
        &self.buf[..(self.len as usize).min(SKIM_TEXT_LEN)]
    }
}

/// SI4732 SSB hardware filter widths selectable in RTCW (`bw_idx = 0..=5`).
pub const CW_BW_HZ: [u16; 6] = [500, 1000, 1200, 2200, 3000, 4000];

/// CW AGC speed (`FAST`, `MED`, `SLOW` only).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CwAgc {
    Fast = 0,
    Med = 1,
    Slow = 2,
}

impl CwAgc {
    pub const fn next(self) -> Self {
        match self {
            Self::Fast => Self::Med,
            Self::Med => Self::Slow,
            Self::Slow => Self::Fast,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Fast => Self::Slow,
            Self::Med => Self::Fast,
            Self::Slow => Self::Med,
        }
    }

    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::Fast => b"FAST",
            Self::Med => b"MED",
            Self::Slow => b"SLOW",
        }
    }
}

/// SI4732 hardware SNR-based Noise Reduction level (`OFF`, `LOW`, `MED`, `HIGH`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CwNr {
    Off = 0,
    Low = 1,
    Med = 2,
    High = 3,
}

impl CwNr {
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Low,
            Self::Low => Self::Med,
            Self::Med => Self::High,
            Self::High => Self::Off,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Off => Self::High,
            Self::Low => Self::Off,
            Self::Med => Self::Low,
            Self::High => Self::Med,
        }
    }

    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::Off => b"OFF",
            Self::Low => b"LOW",
            Self::Med => b"MED",
            Self::High => b"HIGH",
        }
    }
}

/// Short display tags for each selectable CW memory preset (`1..=9`, `3` presets per key).
pub const MEM_TAGS: [[&[u8]; 3]; 9] = [
    [b"CQ",   b"POTA",  b"TEST"],
    [b"5NN",  b"5NN+G", b"R5NN"],
    [b"TU73", b"TU+C",  b"RR73"],
    [b"MY",   b"DE",    b"MY/P"],
    [b"$C",   b"C+DE",  b"C5NN"],
    [b"AGN?", b"CALL?", b"NR?"],
    [b"?",    b"QRL?",  b"PSE"],
    [b"QTH",  b"RIG",   b"WX"],
    [b"73",   b"73GL",  b"B4"],
];

/// Selectable CW memory templates for keys `1..=9` (`3` presets per key).
/// Tokens: `$M` = `<MYCALL>`, `$C` = `<CALLER>`, `$G` = `<GRID>`.
pub const MEM_PRESETS: [[&[u8]; 3]; 9] = [
    [b"CQ CQ DE $M $M K",     b"CQ POTA DE $M $M K",   b"CQ TEST DE $M $M"],
    [b"UR 5NN 5NN BK",        b"5NN $G BK",             b"R 5NN TU"],
    [b"TU 73 DE $M *",        b"TU $C 73 *",            b"RR TU 73"],
    [b"$M",                   b"DE $M $M",              b"$M/P"],
    [b"$C",                   b"$C DE $M",              b"$C 5NN"],
    [b"AGN?",                 b"CALL?",                 b"NR?"],
    [b"?",                    b"QRL?",                  b"PSE K"],
    [b"QTH $G",               b"RIG RT950 2W",          b"WX FINE"],
    [b"$C 73 DE $M",          b"73 GL DE $M *",         b"B4 TU 73"],
];

/// Kenwood TS-480 (`ID020;`) ASCII CAT port selection in RTCW.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatPort {
    Off,
    /// USB serial over the RT-950 pogo-pin programming cable (shares the side port with passive paddles).
    Usb,
    /// Bluetooth serial (BT513), leaving the side pogo-pin accessory port free for simultaneous iambic paddles.
    Bt,
}

/// Framed wireless BLE CW keyer parser (`0xAA 0x55 0xC7 <cmd> ... <xor_chk>`).
/// Requiring a 3-byte magic header plus XOR checksum prevents stray Bluetooth / COBS / AT traffic
/// from ever keying CW accidentally.
#[derive(Clone, Copy)]
pub struct BtKeyerParser {
    state: u8,
    cmd: u8,
    expect_len: u8,
    len: u8,
    xor: u8,
    buf: [u8; 48],
}

impl BtKeyerParser {
    pub const MAGIC: [u8; 3] = [0xAA, 0x55, 0xC7];

    pub const fn new() -> Self {
        Self {
            state: 0,
            cmd: 0,
            expect_len: 0,
            len: 0,
            xor: 0,
            buf: [0; 48],
        }
    }

    pub fn reset(&mut self) {
        self.state = 0;
        self.cmd = 0;
        self.expect_len = 0;
        self.len = 0;
        self.xor = 0;
    }
}

pub struct RtcwHost {
    pub vfo: CwVfo,
    pub keyer: IambicKeyer,
    pub paddle_src: PaddleSource,
    /// CW RX/sidetone pitch in Hz (`400..=900`, default `700`).
    pub pitch_hz: u16,
    /// DAC1 sidetone volume (`0..=11`, default `9`; `0` = muted).
    pub sidetone_vol: u8,
    /// Signed BFO calibration offset in Hz (inherits RAD950 `rx_corr_hz` on entry).
    pub rx_corr_hz: i16,
    /// SI4732 SSB hardware filter index (`0..=5`: 500 Hz, 1.0k, 1.2k, 2.2k, 3.0k, 4.0k).
    pub bw_idx: u8,
    /// Passband shift in Hz (`-600..=+600`, step 50 Hz; shifts RX passband without moving TX).
    pub shift_hz: i16,
    /// CW AGC speed (`FAST`, `MED`, `SLOW`).
    pub agc: CwAgc,
    /// SI4732 hardware SNR-based Noise Reduction (`OFF`, `LOW`, `MED`, `HIGH`).
    pub nr: CwNr,
    /// Keypad layer toggled by `V/M`: `false` = FUNC (1:Band 2:AGC 3:WPM 4:NR 5:Pitch 6:Pwr), `true` = CW Memories (`1..=9`).
    pub mem_keypad: bool,
    /// Optional Kenwood TS-480 (`ID020;`) ASCII CAT interface (`Off`, `Usb`, or `Bt` for simultaneous pogo-port paddles).
    pub cat_port: CatPort,
    /// When true, show the 3-row horizontal CW Skimmer below the panafall (`7` in FUNC mode toggles).
    pub skim_on: bool,
    /// Up to 3 active decoded CW Skimmer stations (merged across ±2 fine 46.875 Hz FFT bins).
    pub skim: [SkimSlot; SKIM_SLOTS],
    pub skim_seq: u32,
    /// TX power index: `0` = Low (1 W), `1` = Mid (2.5 W), `2` = High (5 W).
    pub tx_power: u8,
    /// Selected preset index (`0..=2`) for each of the 9 memory keys (`1..=9`).
    pub mem_preset: [u8; 9],
    /// Optional custom user-edited CW memory templates (`1..=9`, up to 32 bytes each; `len == 0` uses preset).
    pub mem_custom: [[u8; 32]; 9],
    pub mem_custom_len: [u8; 9],
    /// Monotonic revision counter bumped whenever any CW memory preset/custom text changes (dirty-hash key).
    pub mem_rev: u16,
    /// Live CW decoder meter & zero-beat tuning indicator.
    pub meter: CwMeter,
    /// Exact sub-bin parabolic frequency offset of tuned CW signal from `pitch_hz` (`±300 Hz`, for `SPOT`).
    pub tune_err_hz: i16,
    /// SI4732 RF attenuation setting (`0` = Auto Anti-Clip Hang-AGC, `1..=6` -> `6..36 dB` manual).
    pub rf_atten: u8,
    /// Live active SI4732 RF attenuation (or BK4829 BFO backoff) in dB (`0..=37`).
    pub rf_atten_live: u8,
    /// RX audio DSP mode (`0` = Off, `1` = Auto-Notch, `2` = CW APF, `3` = Notch + APF).
    pub rx_dsp: u8,
    /// Live tracked Auto-Notch frequency in Hz (`0` = idle).
    pub notch_hz: u16,
    /// Round-robin cursor for Skimmer-to-VFO QSY (`9: QSY`).
    pub skim_qsy_idx: u8,
    /// Rolling decoded RX CW text (ASCII).
    pub rx_buf: [u8; RX_BUF_LEN],
    pub rx_len: u8,
    /// Most recent caller callsign auto-captured from decoded RX text (for Macro `5`).
    pub caller: [u8; 10],
    pub caller_len: u8,
    /// Rolling echoed TX CW text (ASCII).
    pub tx_buf: [u8; TX_BUF_LEN],
    pub tx_len: u8,
    /// Vertical panafall ring buffer (24 bins packed 4-bit = 12 bytes per row, 0..3,000 Hz, 125 Hz/bin).
    wf: [[u8; 12]; RTCW_WF_ROWS],
    wf_tx: [bool; RTCW_WF_ROWS],
    wf_head: u8,
    pub wf_seq: u32,
    /// Live paddle state from radio's built-in `PF1` (`Side1`) / `PF2` (`Side2`) keys.
    pub btn_dit: bool,
    pub btn_dah: bool,
    /// Live paddle state from side pogo-pin accessory port (`PE6` / `PC11`) or serial paddle.
    pub ext_dit: bool,
    pub ext_dah: bool,
    /// Live paddle state from framed wireless Bluetooth touch paddle (`0xAA 0x55 0xC7 ...`), with 1.5 s deadman timeout.
    pub bt_dit: bool,
    pub bt_dah: bool,
    pub bt_at_ms: u32,
    pub bt_parser: BtKeyerParser,
    /// Current semi-break-in TX hold state sent to the Radio task.
    pub tx_hold: bool,
    /// Current RF carrier key-down state (for UI indicator).
    pub rf_key_down: bool,
    /// Current sidetone state (for UI indicator).
    pub sidetone_on: bool,
}

impl RtcwHost {
    pub const fn new() -> Self {
        Self {
            vfo: CwVfo::new(6), // 17m (18.086 MHz QRP CW, TX-capable)
            keyer: IambicKeyer::new(KeyerConfig {
                mode: KeyerMode::IambicB,
                wpm: 18,
                weight_pct: 50,
                reverse_paddles: false,
                // Comfortable semi-break-in hang (1200 ms) holds the HF band relay smoothly across
                // inter-word spaces and thinking pauses at 12–45 WPM without chattering the relay.
                break_in_hang_ms: 1200,
                practice: false,
            }),
            paddle_src: PaddleSource::Auto,
            pitch_hz: 700,
            sidetone_vol: 11,
            rx_corr_hz: 0,
            bw_idx: 0, // 500 Hz default CW passband
            shift_hz: 0,
            agc: CwAgc::Fast,
            nr: CwNr::Off,
            mem_keypad: false,
            cat_port: CatPort::Off,
            skim_on: true,
            skim: [SkimSlot::empty(); SKIM_SLOTS],
            skim_seq: 0,
            tx_power: 1,
            mem_preset: [0; 9],
            mem_custom: [[0; 32]; 9],
            mem_custom_len: [0; 9],
            mem_rev: 0,
            meter: CwMeter {
                tone_on: false,
                wpm_est: 18,
                snr_est: 0,
                tune_err: 0,
            },
            tune_err_hz: 0,
            rf_atten: 0,
            rf_atten_live: 0,
            rx_dsp: 0,
            notch_hz: 0,
            skim_qsy_idx: 0,
            rx_buf: [b' '; RX_BUF_LEN],
            rx_len: 0,
            caller: [0; 10],
            caller_len: 0,
            tx_buf: [b' '; TX_BUF_LEN],
            tx_len: 0,
            wf: [[0; 12]; RTCW_WF_ROWS],
            wf_tx: [false; RTCW_WF_ROWS],
            wf_head: 0,
            wf_seq: 0,
            btn_dit: false,
            btn_dah: false,
            ext_dit: false,
            ext_dah: false,
            bt_dit: false,
            bt_dah: false,
            bt_at_ms: 0,
            bt_parser: BtKeyerParser::new(),
            tx_hold: false,
            rf_key_down: false,
            sidetone_on: false,
        }
    }

    pub fn bw_hz(&self) -> u16 {
        CW_BW_HZ[(self.bw_idx as usize).min(CW_BW_HZ.len() - 1)]
    }

    pub fn bw_label(&self) -> &'static [u8] {
        match self.bw_idx {
            0 => b"500Hz",
            1 => b"1.0k",
            2 => b"1.2k",
            3 => b"2.2k",
            4 => b"3.0k",
            _ => b"4.0k",
        }
    }

    pub fn caller_bytes(&self) -> &[u8] {
        &self.caller[..self.caller_len as usize]
    }

    /// Return the active template string for memory key `digit` (`1..=9`).
    pub fn memory_template(&self, digit: u8) -> &[u8] {
        let slot = (digit.saturating_sub(1) as usize).min(8);
        let clen = self.mem_custom_len[slot] as usize;
        if clen > 0 {
            &self.mem_custom[slot][..clen.min(32)]
        } else {
            let p = (self.mem_preset[slot] as usize).min(2);
            MEM_PRESETS[slot][p]
        }
    }

    /// True if memory key `digit` (`1..=9`) currently holds custom edited text instead of a built-in preset.
    pub fn memory_is_custom(&self, digit: u8) -> bool {
        let slot = (digit.saturating_sub(1) as usize).min(8);
        self.mem_custom_len[slot] > 0
    }

    /// Set custom CW memory text for slot `0..9` (up to 32 uppercase ASCII chars; empty restores preset).
    pub fn set_custom_memory(&mut self, slot: usize, text: &[u8]) {
        if slot >= 9 {
            return;
        }
        let mut start = 0usize;
        let mut end = text.len();
        while start < end && text[start] == b' ' {
            start += 1;
        }
        while end > start && text[end - 1] == b' ' {
            end -= 1;
        }
        let trimmed = &text[start..end];
        self.mem_custom[slot] = [0; 32];
        let mut n = 0usize;
        for &b in trimmed {
            if n >= 32 {
                break;
            }
            if (0x20..=0x7E).contains(&b) {
                self.mem_custom[slot][n] = b.to_ascii_uppercase();
                n += 1;
            }
        }
        self.mem_custom_len[slot] = n as u8;
        self.mem_rev = self.mem_rev.wrapping_add(1);
    }

    /// Clear custom override for slot `0..9` so the selected built-in preset is active again.
    pub fn clear_custom_memory(&mut self, slot: usize) {
        if slot < 9 {
            self.mem_custom[slot] = [0; 32];
            self.mem_custom_len[slot] = 0;
            self.mem_rev = self.mem_rev.wrapping_add(1);
        }
    }

    /// Return the short legend tag for memory key `digit` (`1..=9`) into `buf` (returns slice).
    pub fn memory_tag_into<'a>(&self, digit: u8, buf: &'a mut [u8; 4]) -> &'a [u8] {
        let slot = (digit.saturating_sub(1) as usize).min(8);
        let clen = self.mem_custom_len[slot] as usize;
        if clen > 0 {
            let mut n = 0usize;
            for &b in &self.mem_custom[slot][..clen.min(32)] {
                if b == b' ' {
                    continue;
                }
                buf[n] = b;
                n += 1;
                if n == 4 {
                    break;
                }
            }
            if n > 0 {
                return &buf[..n];
            }
        }
        let p = (self.mem_preset[slot] as usize).min(2);
        let tag = MEM_TAGS[slot][p];
        let n = tag.len().min(4);
        buf[..n].copy_from_slice(&tag[..n]);
        &buf[..n]
    }

    /// Return the built-in short legend tag for memory key `digit` (`1..=9`).
    pub fn memory_tag(&self, digit: u8) -> &'static [u8] {
        let slot = (digit.saturating_sub(1) as usize).min(8);
        let p = (self.mem_preset[slot] as usize).min(2);
        MEM_TAGS[slot][p]
    }

    /// Cycle VFO tuning step (`10 -> 50 -> 100 -> 500 -> 1000 Hz -> 10 Hz`).
    pub fn cycle_vfo_step(&mut self) {
        let n = ferrite_core::urtcw::TUNE_STEPS_HZ.len();
        self.vfo.step_idx = ((self.vfo.step_idx as usize + 1) % n) as u8;
    }

    /// Pack `(bw_idx, agc, nr, on)` into `RadioCmd::RtcwRx.bw_on` (`1..=72`).
    pub fn pack_bw_on(&self) -> u8 {
        1 + self.bw_idx.min(5) + (self.agc as u8).min(2) * 6 + (self.nr as u8).min(3) * 18
    }

    pub fn clear_wf(&mut self) {
        self.wf = [[0; 12]; RTCW_WF_ROWS];
        self.wf_tx = [false; RTCW_WF_ROWS];
        self.wf_head = 0;
        self.wf_seq = self.wf_seq.wrapping_add(1);
    }

    /// Push one 24-bin packed 4-bit spectrum slice onto the top of the vertical panafall.
    pub fn push_wf(&mut self, col: [u8; 12], is_tx: bool) {
        self.wf_head = (self.wf_head + 1) % RTCW_WF_ROWS as u8;
        let idx = self.wf_head as usize;
        self.wf[idx] = col;
        self.wf_tx[idx] = is_tx;
        self.wf_seq = self.wf_seq.wrapping_add(1);
    }

    /// Read waterfall 4-bit level (`0..=15`) for row `age` (`0` = newest) and `bin` (`0..24`).
    pub fn wf_level(&self, age: usize, bin: usize) -> u8 {
        if age >= RTCW_WF_ROWS || bin >= RTCW_WF_BINS {
            return 0;
        }
        let idx = (self.wf_head as usize + RTCW_WF_ROWS - age) % RTCW_WF_ROWS;
        let b = self.wf[idx][bin >> 1];
        if bin & 1 == 0 { b >> 4 } else { b & 0x0F }
    }

    pub fn wf_is_tx(&self, age: usize) -> bool {
        if age >= RTCW_WF_ROWS {
            return false;
        }
        let idx = (self.wf_head as usize + RTCW_WF_ROWS - age) % RTCW_WF_ROWS;
        self.wf_tx[idx]
    }

    /// True if panafall bin `b` (`0..24`, center `(b + 0.5) * 125 Hz`) falls inside the active shifted passband.
    pub fn bin_in_passband(&self, b: usize) -> bool {
        let f = (b as i32) * 125 + 62;
        let bw = self.bw_hz() as i32;
        let shift = self.shift_hz as i32;
        if bw <= 1200 {
            let center = (self.pitch_hz as i32 + shift).clamp(150, 2850);
            let lo = (center - bw / 2).max(0);
            let hi = (lo + bw).min(3000);
            f >= lo && f <= hi
        } else {
            let lo = (100 + shift).clamp(0, 2500);
            let hi = (lo + bw).min(3000);
            f >= lo && f <= hi
        }
    }

    /// Push a decoded CW Skimmer character for 128-pt FFT `bin` (`4..=61`, `46.875 Hz/bin`).
    /// Merges adjacent fine bins (`±2`, `±94 Hz`) into the same station slot and keeps up to 3 active stations.
    pub fn push_skim_char(&mut self, bin: u8, ch: u8) {
        if !(4..=61).contains(&bin) || ch < 0x20 || ch > 0x7E {
            return;
        }
        let hz = skim_bin_hz(bin);

        // 1. Match an existing active slot within ±2 fine bins (±94 Hz), picking closest
        let mut idx: Option<usize> = None;
        let mut best_d: u8 = 3;
        for (i, s) in self.skim.iter().enumerate() {
            if s.len > 0 {
                let d = s.bin.abs_diff(bin);
                if d < best_d {
                    best_d = d;
                    idx = Some(i);
                }
            }
        }

        let slot_i = match idx {
            Some(i) => i,
            None => {
                if ch == b' ' {
                    return; // never allocate a fresh slot for a bare space
                }
                // Pick an empty slot first, otherwise evict the stalest non-tuned slot
                if let Some(empty) = self.skim.iter().position(|s| s.len == 0) {
                    empty
                } else {
                    let pitch = self.pitch_hz as i32;
                    let mut victim = 0usize;
                    let mut best_key = (true, u32::MAX);
                    for (i, s) in self.skim.iter().enumerate() {
                        let is_tuned = (s.freq_hz as i32 - pitch).abs() <= 75;
                        let key = (is_tuned, s.seq);
                        if key < best_key {
                            best_key = key;
                            victim = i;
                        }
                    }
                    self.skim[victim] = SkimSlot::empty();
                    victim
                }
            }
        };

        let s = &mut self.skim[slot_i];
        // Collapse repeated / leading spaces
        if ch == b' ' && (s.len == 0 || s.buf[(s.len - 1) as usize] == b' ') {
            return;
        }
        if (s.len as usize) < SKIM_TEXT_LEN {
            s.buf[s.len as usize] = ch;
            s.len += 1;
        } else {
            s.buf.copy_within(1..SKIM_TEXT_LEN, 0);
            s.buf[SKIM_TEXT_LEN - 1] = ch;
        }
        s.bin = bin;
        s.freq_hz = hz;
        self.skim_seq = self.skim_seq.wrapping_add(1);
        s.seq = self.skim_seq;

        // Auto-capture caller callsign on word boundary when this skimmer slot sits on our tuned pitch
        if ch == b' ' && (hz as i32 - self.pitch_hz as i32).abs() <= 75 {
            let copy = s.buf;
            let len = s.len as usize;
            self.capture_token_from(&copy[..len.saturating_sub(1)]);
        }
    }

    /// Shift tracked skimmer station frequencies when the VFO is tuned (`+vfo_delta_hz` moves USB audio down).
    pub fn shift_skim(&mut self, vfo_delta_hz: i32) {
        if vfo_delta_hz == 0 {
            return;
        }
        let mut changed = false;
        for s in &mut self.skim {
            if s.len == 0 {
                continue;
            }
            changed = true;
            let next_hz = s.freq_hz as i32 - vfo_delta_hz;
            if (200..=2850).contains(&next_hz) {
                s.freq_hz = next_hz as u16;
                s.bin = ((next_hz as u32 * 8 + 187) / 375).clamp(4, 61) as u8;
            } else {
                *s = SkimSlot::empty();
            }
        }
        if changed {
            self.skim_seq = self.skim_seq.wrapping_add(1);
        }
    }

    pub fn clear_skim(&mut self) {
        self.skim = [SkimSlot::empty(); SKIM_SLOTS];
        self.skim_seq = self.skim_seq.wrapping_add(1);
    }

    /// Manual SI4732 RF attenuation in dB (`0` = Auto Anti-Clip Hang-AGC, `6..=36` dB fixed).
    pub const fn rf_atten_db(&self) -> u8 {
        let a = if self.rf_atten > 6 { 6 } else { self.rf_atten };
        a * 6
    }

    /// Short label for `rx_dsp` (`0=OFF`, `1=NOTCH`, `2=APF`, `3=BOTH`).
    pub const fn rx_dsp_label(&self) -> &'static [u8] {
        match self.rx_dsp & 3 {
            0 => b"OFF",
            1 => b"NOTCH",
            2 => b"APF",
            _ => b"BOTH",
        }
    }

    /// One-key Auto-Zero-Beat (`SPOT`): snaps the VFO by `tune_err_hz` (from the 3-bin parabolic FFT
    /// estimator) so the nearest CW tone lands dead-on `pitch_hz`. Returns the applied shift in Hz.
    pub fn spot(&mut self) -> Option<i16> {
        let err = self.tune_err_hz;
        if err.abs() < 8 || err.abs() > 300 {
            return None;
        }
        let delta10 = if err >= 0 { (err + 5) / 10 } else { (err - 5) / 10 } as i64;
        if delta10 == 0 {
            return None;
        }
        let b = self.vfo.band();
        let old = self.vfo.tx_freq10;
        let next = (old as i64 + delta10).clamp(b.min_freq10 as i64, b.max_freq10 as i64) as Freq10;
        let applied_hz = (next as i32 - old as i32) * 10;
        if applied_hz == 0 {
            return None;
        }
        self.vfo.tx_freq10 = next;
        self.shift_skim(applied_hz);
        self.tune_err_hz = 0;
        self.meter.tune_err = 0;
        Some(applied_hz as i16)
    }

    /// Skimmer-to-VFO QSY (`9: QSY`): jumps the VFO onto the next active off-pitch Skimmer station so it
    /// lands dead-on `pitch_hz`, shifts all skimmer tracks, and copies its decoded text into `RX:` / `caller`.
    pub fn qsy_next_skim(&mut self) -> Option<(u16, i32)> {
        let pitch = self.pitch_hz as i32;
        let start = (self.skim_qsy_idx as usize) % SKIM_SLOTS;
        let mut chosen: Option<usize> = None;
        for step in 0..SKIM_SLOTS {
            let idx = (start + step) % SKIM_SLOTS;
            let s = &self.skim[idx];
            if s.len > 0 && (s.freq_hz as i32 - pitch).abs() > 60 {
                chosen = Some(idx);
                break;
            }
        }
        let idx = chosen?;
        self.skim_qsy_idx = ((idx + 1) % SKIM_SLOTS) as u8;
        let old_hz = self.skim[idx].freq_hz;
        let delta_hz = old_hz as i32 - pitch;
        let delta10 = if delta_hz >= 0 { (delta_hz + 5) / 10 } else { (delta_hz - 5) / 10 } as i64;
        let b = self.vfo.band();
        let old = self.vfo.tx_freq10;
        let next = (old as i64 + delta10).clamp(b.min_freq10 as i64, b.max_freq10 as i64) as Freq10;
        let applied_hz = (next as i32 - old as i32) * 10;
        if applied_hz == 0 {
            return None;
        }
        // Copy station text & auto-capture any callsign into RX line before shifting markers
        let copy = self.skim[idx].buf;
        let len = (self.skim[idx].len as usize).min(SKIM_TEXT_LEN);
        self.rx_buf = [b' '; RX_BUF_LEN];
        self.rx_len = 0;
        for &c in &copy[..len] {
            self.push_rx_char(c);
        }
        self.capture_token_from(&copy[..len]);
        self.vfo.tx_freq10 = next;
        self.shift_skim(applied_hz);
        self.tune_err_hz = 0;
        self.meter.tune_err = 0;
        Some((old_hz, applied_hz))
    }

    /// Push a decoded RX CW character into the rolling display buffer and auto-capture caller callsigns.
    pub fn push_rx_char(&mut self, ch: u8) {
        if ch < 0x20 || ch > 0x7E {
            return;
        }
        if ch == b' ' && self.rx_len > 0 && self.rx_buf[(self.rx_len - 1) as usize] == b' ' {
            return;
        }
        if ch == b' ' {
            let copy = self.rx_buf;
            let len = self.rx_len as usize;
            self.capture_token_from(&copy[..len]);
        }
        if (self.rx_len as usize) < RX_BUF_LEN {
            self.rx_buf[self.rx_len as usize] = ch;
            self.rx_len += 1;
        } else {
            self.rx_buf.copy_within(1..RX_BUF_LEN, 0);
            self.rx_buf[RX_BUF_LEN - 1] = ch;
        }
    }

    fn capture_token_from(&mut self, buf: &[u8]) {
        let len = buf.len();
        if len == 0 {
            return;
        }
        let mut start = len;
        while start > 0 && buf[start - 1] != b' ' {
            start -= 1;
        }
        let tok = &buf[start..len];
        if tok.len() < 3 || tok.len() > 9 {
            return;
        }
        if tok == b"5NN" || tok == b"599" || tok == b"579" || tok == b"RST" {
            return;
        }
        let mut has_alpha = false;
        let mut has_digit = false;
        for &b in tok {
            if b.is_ascii_uppercase() {
                has_alpha = true;
            } else if b.is_ascii_digit() {
                has_digit = true;
            } else if b != b'/' {
                return;
            }
        }
        if has_alpha && has_digit {
            let n = tok.len().min(self.caller.len());
            self.caller[..n].copy_from_slice(&tok[..n]);
            self.caller_len = n as u8;
        }
    }

    /// Push an echoed TX CW character into the rolling TX display buffer.
    pub fn push_tx_char(&mut self, ch: u8) {
        if ch < 0x20 || ch > 0x7E {
            return;
        }
        if (self.tx_len as usize) < TX_BUF_LEN {
            self.tx_buf[self.tx_len as usize] = ch;
            self.tx_len += 1;
        } else {
            self.tx_buf.copy_within(1..TX_BUF_LEN, 0);
            self.tx_buf[TX_BUF_LEN - 1] = ch;
        }
    }

    /// Combined active paddle input according to `paddle_src` (always honors wireless BLE touch paddle in Auto/Serial).
    pub fn paddles(&self) -> PaddleInput {
        match self.paddle_src {
            PaddleSource::Auto => PaddleInput {
                dit: self.btn_dit || self.ext_dit || self.bt_dit,
                dah: self.btn_dah || self.ext_dah || self.bt_dah,
            },
            PaddleSource::SideButtons => PaddleInput {
                dit: self.btn_dit,
                dah: self.btn_dah,
            },
            PaddleSource::AccPort => PaddleInput {
                dit: self.ext_dit,
                dah: self.ext_dah,
            },
            PaddleSource::Serial => PaddleInput {
                dit: self.ext_dit || self.bt_dit,
                dah: self.ext_dah || self.bt_dah,
            },
        }
    }

    /// Advance the iambic keyer by `dt_ms` (typically 1..5 ms).
    pub fn tick_keyer(&mut self, dt_ms: u16) -> KeyerOutput {
        let out = self.keyer.tick(dt_ms, self.paddles());
        if let Some(ch) = out.echoed_char {
            self.push_tx_char(ch);
        }
        self.rf_key_down = out.rf_key_down;
        self.sidetone_on = out.sidetone_on;
        out
    }

    /// SI4732 USB RX dial frequency (10 Hz units) for zero-beat reception at `pitch_hz`.
    pub fn rx_dial10(&self) -> Freq10 {
        self.vfo.rx_usb_dial10(self.pitch_hz)
    }

    /// Queue one of 9 CW memories (`digit = 1..=9`), expanding `$M` (`<MYCALL>`), `$C` (`<CALLER>`), `$G` (`<GRID>`).
    pub fn send_macro(&mut self, digit: u8, my_call: &[u8], grid: &[u8]) {
        if !(1..=9).contains(&digit) {
            return;
        }
        let tmpl = self.memory_template(digit);
        let call = if my_call.is_empty() { b"DE" as &[u8] } else { my_call };
        let caller = if self.caller_len > 0 {
            &self.caller[..self.caller_len as usize]
        } else {
            call
        };
        let mut msg = [0u8; 48];
        let mut n = 0usize;
        let mut push = |s: &[u8]| {
            for &b in s {
                if n < msg.len() {
                    msg[n] = b;
                    n += 1;
                }
            }
        };
        let mut i = 0;
        while i < tmpl.len() {
            if tmpl[i] == b'$' && i + 1 < tmpl.len() {
                match tmpl[i + 1] {
                    b'M' => push(call),
                    b'C' => push(caller),
                    b'G' => {
                        if !grid.is_empty() {
                            push(grid);
                        }
                    }
                    other => push(&[other]),
                }
                i += 2;
            } else {
                push(&[tmpl[i]]);
                i += 1;
            }
        }
        if n > 0 {
            self.keyer.send_text(&msg[..n]);
        }
    }

    /// Feed one byte from `BT_IN` into the framed wireless BLE CW keyer parser:
    /// - `0xAA 0x55 0xC7 <0xE0..=0xE3> <0xC7 ^ cmd>`: real-time paddle state (bit 0 = Dit, bit 1 = Dah)
    /// - `0xAA 0x55 0xC7 0xE4 <0xC7 ^ 0xE4>`: release paddles and abort active macro
    /// - `0xAA 0x55 0xC7 0xE5 <len:1..=48> <ascii[len]> <xor>`: send printable ASCII via onboard keyer
    /// - `0xAA 0x55 0xC7 0xE6 <wpm> <0xC7 ^ 0xE6 ^ wpm>`: set keyer speed (`5..=45` WPM)
    ///
    /// Returns `true` only once the 3-byte magic header has matched and the byte belongs to a framed
    /// BLE keyer packet, so Link/CAT/terminal bytes are never hijacked or miskeyed.
    pub fn feed_bt_byte(&mut self, b: u8, now: u32) -> bool {
        const M0: u8 = BtKeyerParser::MAGIC[0];
        const M1: u8 = BtKeyerParser::MAGIC[1];
        const M2: u8 = BtKeyerParser::MAGIC[2];

        // If user locked paddles to physical-only sources, ignore BLE keying completely.
        if matches!(self.paddle_src, PaddleSource::SideButtons | PaddleSource::AccPort) {
            self.bt_parser.reset();
            self.bt_dit = false;
            self.bt_dah = false;
            return false;
        }

        match self.bt_parser.state {
            // Waiting for magic byte 0 (`0xAA`); do not consume so Link handshakes pass untouched.
            0 => {
                if b == M0 {
                    self.bt_parser.state = 1;
                }
                false
            }
            // Waiting for magic byte 1 (`0x55`).
            1 => {
                if b == M1 {
                    self.bt_parser.state = 2;
                } else {
                    self.bt_parser.state = u8::from(b == M0);
                }
                false
            }
            // Waiting for magic byte 2 (`0xC7`).
            2 => {
                if b == M2 {
                    self.bt_parser.state = 3;
                    self.bt_parser.xor = M2;
                    true
                } else {
                    self.bt_parser.state = u8::from(b == M0);
                    false
                }
            }
            // Command byte (`0xE0..=0xE6`).
            3 => {
                if (0xE0..=0xE6).contains(&b) {
                    self.bt_parser.cmd = b;
                    self.bt_parser.xor ^= b;
                    self.bt_parser.len = 0;
                    self.bt_parser.state = match b {
                        0xE0..=0xE4 => 4, // expect checksum next
                        0xE5 => 5,        // expect text length next
                        0xE6 => 7,        // expect WPM byte next
                        _ => 0,
                    };
                    true
                } else {
                    self.bt_parser.reset();
                    false
                }
            }
            // Checksum for 0xE0..=0xE4.
            4 => {
                let cmd = self.bt_parser.cmd;
                let ok = b == self.bt_parser.xor;
                self.bt_parser.reset();
                if ok {
                    match cmd {
                        0xE0..=0xE3 => {
                            let mask = cmd & 0x03;
                            self.bt_dit = (mask & 1) != 0;
                            self.bt_dah = (mask & 2) != 0;
                            self.bt_at_ms = now;
                        }
                        0xE4 => {
                            self.bt_dit = false;
                            self.bt_dah = false;
                            self.keyer.abort_macro();
                        }
                        _ => {}
                    }
                }
                true
            }
            // Text length (`1..=48`) for 0xE5.
            5 => {
                if (1..=48).contains(&b) {
                    self.bt_parser.expect_len = b;
                    self.bt_parser.len = 0;
                    self.bt_parser.xor ^= b;
                    self.bt_parser.state = 6;
                } else {
                    self.bt_parser.reset();
                }
                true
            }
            // Text payload bytes + final XOR checksum for 0xE5.
            6 => {
                let cur = self.bt_parser.len as usize;
                let exp = self.bt_parser.expect_len as usize;
                if cur < exp {
                    if !(0x20..=0x7E).contains(&b) {
                        self.bt_parser.reset();
                        return true;
                    }
                    self.bt_parser.buf[cur] = b;
                    self.bt_parser.len = (cur + 1) as u8;
                    self.bt_parser.xor ^= b;
                    true
                } else {
                    let ok = b == self.bt_parser.xor;
                    let text = self.bt_parser.buf;
                    self.bt_parser.reset();
                    if ok && exp > 0 {
                        self.keyer.send_text(&text[..exp]);
                    }
                    true
                }
            }
            // WPM byte for 0xE6.
            7 => {
                self.bt_parser.buf[0] = b;
                self.bt_parser.xor ^= b;
                self.bt_parser.state = 8;
                true
            }
            // Checksum for 0xE6.
            8 => {
                let wpm = self.bt_parser.buf[0];
                let ok = b == self.bt_parser.xor;
                self.bt_parser.reset();
                if ok {
                    self.keyer.cfg.wpm = wpm.clamp(5, 45);
                }
                true
            }
            _ => {
                self.bt_parser.reset();
                false
            }
        }
    }
}

impl App {
    /// True while the RTCW screen is open or underneath a child screen (or Contest desk in CW).
    pub fn rtcw_open(&self) -> bool {
        matches!(self.screen, crate::screens::Screen::Rtcw(_))
            || matches!(self.screen, crate::screens::Screen::Contest(c) if c.page == 1 && self.contest.uses_rtcw())
            || self.back.iter().flatten().any(|s| matches!(s, crate::screens::Screen::Rtcw(_)))
    }

    /// Called by `activity::start_cmds(Mode::Rtcw)`.
    pub(crate) fn rtcw_start(&mut self) {
        if let Some(h) = self.rad950d.as_deref() {
            self.rtcw.rx_corr_hz = h.profile.effective_rx_corr_hz(self.rtcw.rx_dial10());
        }
        self.rtcw.btn_dit = false;
        self.rtcw.btn_dah = false;
        self.rtcw.ext_dit = false;
        self.rtcw.ext_dah = false;
        self.rtcw.bt_dit = false;
        self.rtcw.bt_dah = false;
        self.rtcw.bt_parser.reset();
        self.rtcw.tx_hold = false;
        self.rtcw.keyer.abort_macro();
        let dial = self.rtcw.rx_dial10();
        let rx_corr_hz = self.rtcw.rx_corr_hz.saturating_add(self.rtcw.shift_hz);
        let bw_on = self.rtcw.pack_bw_on();
        self.out.push(RadioCmd::RtcwRx { dial, rx_corr_hz, bw_on });
    }

    /// Called by `activity::stop_mode(Mode::Rtcw)`.
    pub(crate) fn rtcw_stop(&mut self) {
        self.rtcw.keyer.abort_macro();
        self.rtcw.btn_dit = false;
        self.rtcw.btn_dah = false;
        self.rtcw.ext_dit = false;
        self.rtcw.ext_dah = false;
        self.rtcw.bt_dit = false;
        self.rtcw.bt_dah = false;
        self.rtcw.bt_parser.reset();
        if self.rtcw.tx_hold {
            self.rtcw.tx_hold = false;
            self.out.push(RadioCmd::RtcwStop);
        }
        self.out.push(RadioCmd::RtcwRx { dial: 0, rx_corr_hz: 0, bw_on: 0 });
    }

    /// Retune the RTCW receiver (`SI4732` below 30 MHz; Dual-BK4829 Internal BFO at `>= 30 MHz`).
    pub(crate) fn rtcw_retune(&mut self) {
        if self.radio.mode == crate::screens::activity::Mode::Rtcw {
            let dial = self.rtcw.rx_dial10();
            if dial < 3_000_000 {
                if let Some(h) = self.rad950d.as_deref() {
                    if h.profile.freq_cal_done || h.profile.rx_ppm != 0 || h.profile.rx_corr_hz != 0 {
                        self.rtcw.rx_corr_hz = h.profile.effective_rx_corr_hz(dial);
                    }
                }
            }
            let rx_corr_hz = if dial >= 3_000_000 {
                self.rtcw.shift_hz
            } else {
                self.rtcw.rx_corr_hz.saturating_add(self.rtcw.shift_hz)
            };
            let bw_on = self.rtcw.pack_bw_on();
            self.out.push(RadioCmd::RtcwRx { dial, rx_corr_hz, bw_on });
        }
    }

    /// Latch or release semi-break-in CW TX through the ordered `app.out` command queue.
    pub fn rtcw_set_tx_hold(&mut self, on: bool) {
        if on && !self.rtcw.vfo.band().tx_ok {
            return; // RX-only HF band (160m..20m): never key BK4829 out of calibrated TX bands
        }
        if on == self.rtcw.tx_hold {
            return;
        }
        self.rtcw.tx_hold = on;
        if on {
            self.radio.refusals_at_key = self.radio.refusals_seen;
            let rf_freq = self.rtcw.vfo.tx_freq10;
            let power = self.rtcw.tx_power;
            let region = self.settings().tx_region();
            let extend = self.settings().extend_tx;
            self.out.push(RadioCmd::RtcwTx { freq: rf_freq, power, region, extend });
        } else {
            self.out.push(RadioCmd::RtcwStop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_up_is_one_command_with_the_selected_region_and_release_has_no_payload() {
        use ferrite_core::txplan::Region;
        let mut app = crate::App::new(crate::tests::set(), crate::tests::alert());
        while app.pop_cmd().is_some() {}
        app.set.set_region(Some(Region::Canada));
        app.set.extend_tx = true;
        let freq = app.rtcw.vfo.tx_freq10;
        let power = app.rtcw.tx_power;
        app.rtcw_set_tx_hold(true);
        app.rtcw_set_tx_hold(true);
        app.rtcw_set_tx_hold(false);
        assert_eq!(app.pop_cmd(), Some(RadioCmd::RtcwTx { freq, power, region: Region::Canada, extend: true }));
        assert_eq!(app.pop_cmd(), Some(RadioCmd::RtcwStop));
        assert!(app.pop_cmd().is_none());
    }

    #[test]
    fn vfo_step_cycles_cleanly() {
        let mut h = RtcwHost::new();
        let start = h.vfo.step_hz();
        for _ in 0..ferrite_core::urtcw::TUNE_STEPS_HZ.len() {
            h.cycle_vfo_step();
        }
        assert_eq!(h.vfo.step_hz(), start);
    }

    #[test]
    fn caller_auto_capture_and_macros() {
        let mut h = RtcwHost::new();
        for &b in b"CQ DE W1AW 5NN " {
            h.push_rx_char(b);
        }
        assert_eq!(h.caller_bytes(), b"W1AW");

        for d in 1..=9u8 {
            h.keyer.abort_macro();
            h.send_macro(d, b"NQ6N", b"EN61");
            assert!(h.keyer.macro_active(), "macro {d} should activate keyer");
        }
    }

    #[test]
    fn panafall_ring_and_passband_bins() {
        let mut h = RtcwHost::new();
        let mut col = [0u8; 12];
        col[2] = 0x0F; // bin 5 (~687 Hz) = 15
        h.push_wf(col, false);
        assert_eq!(h.wf_level(0, 5), 15);
        assert!(h.bin_in_passband(5)); // 700 Hz pitch inside 500 Hz BW
        assert!(!h.bin_in_passband(16)); // ~2062 Hz in stopband for 500 Hz BW
        h.bw_idx = 4; // 3.0 kHz
        assert!(h.bin_in_passband(16));
    }

    #[test]
    fn bt_keyer_rejects_unframed_and_random_traffic() {
        let mut h = RtcwHost::new();
        // Old single-byte commands and COBS/ASCII/random bytes must NEVER key or send CW.
        let noise: &[u8] = &[
            0xE1, 0xE2, 0xE3, 0xE5, b'C', b'Q', b'\n', 0x00, 0x05, 0xE1, 0xAA, 0x55, 0x00, 0xAA, 0x55, 0xC7,
            0xE1, 0x00, // bad checksum
            0xAA, 0x55, 0xC7, 0xE5, 2, b'H', b'I', 0xFF, // bad checksum
        ];
        for &b in noise {
            let _ = h.feed_bt_byte(b, 100);
            assert!(!h.bt_dit && !h.bt_dah, "unframed byte {b:#04x} must not key paddles");
            assert!(!h.keyer.macro_active(), "unframed byte {b:#04x} must not start text macro");
        }
    }

    #[test]
    fn bt_keyer_accepts_framed_packets_with_checksum() {
        let mut h = RtcwHost::new();
        // Framed dit press: AA 55 C7 E1 (C7 ^ E1)
        for &b in &[0xAA, 0x55, 0xC7, 0xE1, 0xC7 ^ 0xE1] {
            let _ = h.feed_bt_byte(b, 250);
        }
        assert!(h.bt_dit && !h.bt_dah);
        assert_eq!(h.bt_at_ms, 250);

        // Framed WPM set to 24
        for &b in &[0xAA, 0x55, 0xC7, 0xE6, 24, 0xC7 ^ 0xE6 ^ 24] {
            let _ = h.feed_bt_byte(b, 260);
        }
        assert_eq!(h.keyer.cfg.wpm, 24);

        // Framed text send "CQ"
        let chk = 0xC7 ^ 0xE5 ^ 2 ^ b'C' ^ b'Q';
        for &b in &[0xAA, 0x55, 0xC7, 0xE5, 2, b'C', b'Q', chk] {
            let _ = h.feed_bt_byte(b, 270);
        }
        assert!(h.keyer.macro_active());

        // Framed abort
        for &b in &[0xAA, 0x55, 0xC7, 0xE4, 0xC7 ^ 0xE4] {
            let _ = h.feed_bt_byte(b, 280);
        }
        assert!(!h.bt_dit && !h.bt_dah);
        assert!(!h.keyer.macro_active());

        // Locked to physical side buttons -> framed BLE packet ignored
        h.paddle_src = PaddleSource::SideButtons;
        for &b in &[0xAA, 0x55, 0xC7, 0xE3, 0xC7 ^ 0xE3] {
            assert!(!h.feed_bt_byte(b, 300));
        }
        assert!(!h.bt_dit && !h.bt_dah);
    }

    #[test]
    fn skim_slots_merge_capture_and_shift() {
        let mut h = RtcwHost::new();
        // Station near 700 Hz (bin 15 = 703 Hz, drifts to bin 16 = 750 Hz -> merges into same slot!)
        for &b in b"CQ DE " {
            h.push_skim_char(15, b);
        }
        for &b in b"K2LAB " {
            h.push_skim_char(16, b);
        }
        assert_eq!(h.skim[0].text(), b"CQ DE K2LAB ");
        assert_eq!(h.skim[1].len, 0);
        // Auto-captured caller from tuned-pitch skimmer slot!
        assert_eq!(h.caller_bytes(), b"K2LAB");

        // Second station at 1547 Hz (bin 33) -> allocates slot 1
        for &b in b"TEST W1AW" {
            h.push_skim_char(33, b);
        }
        assert_eq!(h.skim[1].text(), b"TEST W1AW");
        assert_eq!(h.skim[1].freq_hz, 1547);

        // Tuning VFO up +500 Hz shifts USB audio frequencies down by -500 Hz
        h.shift_skim(500);
        assert_eq!(h.skim[0].freq_hz, 250);
        assert_eq!(h.skim[1].freq_hz, 1047);
    }

    #[test]
    fn spot_and_skimmer_qsy_snap_vfo_and_copy_caller() {
        let mut h = RtcwHost::new();
        let f0 = h.vfo.tx_freq10;
        // Signal +230 Hz above pitch -> SPOT tunes VFO up +230 Hz (+23 in Freq10)
        h.tune_err_hz = 230;
        assert_eq!(h.spot(), Some(230));
        assert_eq!(h.vfo.tx_freq10, f0 + 23);
        assert_eq!(h.tune_err_hz, 0);

        // Skimmer station at bin 32 (1500 Hz) when pitch is 700 Hz -> QSY tunes VFO up +800 Hz (+80)
        for &b in b"CQ DE W1AW " {
            h.push_skim_char(32, b);
        }
        let f1 = h.vfo.tx_freq10;
        let q = h.qsy_next_skim().expect("should QSY to 1500 Hz skimmer station");
        assert_eq!(q, (1500, 800));
        assert_eq!(h.vfo.tx_freq10, f1 + 80);
        assert_eq!(h.caller_bytes(), b"W1AW");
        // Station marker shifted cleanly right onto 700 Hz pitch!
        assert_eq!(h.skim[0].freq_hz, 700);
    }

    #[test]
    fn custom_cw_memories_and_tags() {
        let mut h = RtcwHost::new();
        assert!(!h.memory_is_custom(1));
        assert_eq!(h.memory_template(1), b"CQ CQ DE $M $M K");
        let rev0 = h.mem_rev;

        // Setting custom memory (0-based slot 0 = digit 1) updates template, tag, and mem_rev
        h.set_custom_memory(0, b"cq pota de $m k");
        assert!(h.memory_is_custom(1));
        assert_eq!(h.memory_template(1), b"CQ POTA DE $M K");
        assert!(h.mem_rev > rev0);

        let mut tag_buf = [0u8; 4];
        assert_eq!(h.memory_tag_into(1, &mut tag_buf), b"CQPO");

        // Send custom macro and confirm keyer activates
        h.keyer.abort_macro();
        h.send_macro(1, b"NQ6N", b"EN61");
        assert!(h.keyer.macro_active());

        // Setting empty/whitespace restores preset
        h.set_custom_memory(0, b"   ");
        assert!(!h.memory_is_custom(1));
        assert_eq!(h.memory_template(1), b"CQ CQ DE $M $M K");
        assert_eq!(h.memory_tag_into(1, &mut tag_buf), b"CQ");

        // Out-of-range slot is safely ignored
        let rev1 = h.mem_rev;
        h.set_custom_memory(9, b"TEST");
        assert_eq!(h.mem_rev, rev1);
    }

    #[test]
    fn rtcw_mem_mode_menu_opens_direct_editor_and_text_screen() {
        use crate::chan::Table;
        use ferrite_core::keys::Key;
        use crate::screens::Screen;
        use ferrite_core::msg::LiveAll;
        use ferrite_ui::text::Buf;

        let store = Table { zones: &[], channels: &[] };
        let live = LiveAll::default();
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let mut t = 1000u32;
        let press = |app: &mut App, t: &mut u32, k: Key, hold: u32| {
            app.key_down(k, *t, &store);
            let end = *t + hold;
            while *t < end {
                *t += 10;
                app.tick(*t, &live, &store);
            }
            app.key_up(k, *t, &store);
            *t += 50;
            app.tick(*t, &live, &store);
        };
        let title_of = |app: &App| -> Buf<10> {
            let mut b = Buf::<10>::new();
            app.screen.title(app, &mut b);
            b
        };

        app.screen = crate::screens::rtcw::open(&mut app);
        app.rtcw.mem_keypad = true;

        // Short MENU in MEM mode jumps straight to CW MEM
        press(&mut app, &mut t, Key::Menu, 60);
        assert_eq!(title_of(&app).as_bytes(), b"CW MEM");
        assert!(app.rtcw_open());

        // Short MENU (= OK) opens Text editor pre-filled with slot 1 while keeping CW alive in back stack!
        press(&mut app, &mut t, Key::Menu, 60);
        assert!(matches!(app.screen, Screen::Text(_)));
        assert_eq!(app.text.as_bytes(), b"CQ CQ DE $M $M K");
        assert!(app.rtcw_open());

        // Backspace once + save via MENU -> updates custom memory slot 1 and returns to CW MEM
        press(&mut app, &mut t, Key::Exit, 60);
        press(&mut app, &mut t, Key::Menu, 60);
        assert_eq!(title_of(&app).as_bytes(), b"CW MEM");
        assert!(app.rtcw.memory_is_custom(1));
        assert_eq!(app.rtcw.memory_template(1), b"CQ CQ DE $M $M");

        // Pressing Right clears custom override and cycles preset
        press(&mut app, &mut t, Key::Right, 60);
        assert!(!app.rtcw.memory_is_custom(1));

        // BACK from CW MEM returns straight to CW Operate
        press(&mut app, &mut t, Key::Exit, 60);
        assert_eq!(title_of(&app).as_bytes(), b"CW");

        // Long MENU in MEM mode also opens CW MEM directly (own_hold_menu = true)
        press(&mut app, &mut t, Key::Menu, 700);
        assert_eq!(title_of(&app).as_bytes(), b"CW MEM");

        // V/M from CW MEM jumps to CW SET
        press(&mut app, &mut t, Key::VfoMem, 60);
        assert_eq!(title_of(&app).as_bytes(), b"CW SET");
    }
}
