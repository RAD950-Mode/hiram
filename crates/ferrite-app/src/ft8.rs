//! Clean-room FT8 QSO sequencer, band table, TX frequency/mantissa planner, and decoded activity ring.
//! Supports Standard QSOs, Compound/Nonstandard callsigns (`i3=4` + `h10`/`h12`/`h22`),
//! WSJT-X Fox & Hound (`Hound` auto-QSY + `i3=0, n3=1` DXpedition decode), and Contest exchanges
//! (`NA VHF` grid-only, `ARRL Field Day` `0.3/0.4`, `ARRL RTTY Roundup` `i3=3`).

use ferrite_core::freq::Freq10;
use ferrite_core::uft8::{
    encode_js8_message, encode_js8_tones, encode_tones, pack_field_day, pack_free_text,
    pack_js8_directed, pack_js8_heartbeat, pack_qso, pack_rtty_ru, strip_call_brackets,
    unpack_js8_v2, unpack_with, CallHashTable, Decoded, Ft8Msg, ARRL_RAC_SECTION_COUNT,
    JS8_CMD_73, JS8_CMD_ACK, JS8_CMD_HB_SNR, JS8_CMD_QSL, JS8_CMD_RR, JS8_CMD_SNR,
    JS8_CMD_SNR_QUERY, JS8_FLAG_FIRST, JS8_FLAG_LAST, N_SYMBOLS, STATE_PROVINCE_COUNT,
};
use crate::rad950::GridAward;

/// Minimum / maximum FT8 TX audio offset (Hz). Widened to `200..=2800 Hz` for Fox & Hound.
pub const FT8_MIN_HZ: u16 = 200;
pub const FT8_MAX_HZ: u16 = 2_800;
pub const HOUND_MIN_CALL_HZ: u16 = 1_000;
pub const HOUND_DEFAULT_HZ: u16 = 1_500;

/// Special FT8 operating activity / contest mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ft8Activity {
    Normal = 0,
    Hound = 1,
    NaVhf = 2,
    FieldDay = 3,
    RttyRu = 4,
}

impl Ft8Activity {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hound,
            2 => Self::NaVhf,
            3 => Self::FieldDay,
            4 => Self::RttyRu,
            _ => Self::Normal,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Normal => Self::Hound,
            Self::Hound => Self::NaVhf,
            Self::NaVhf => Self::FieldDay,
            Self::FieldDay => Self::RttyRu,
            Self::RttyRu => Self::Normal,
        }
    }

    pub const fn short_label(self) -> &'static [u8] {
        match self {
            Self::Normal => b"Norm",
            Self::Hound => b"Hound",
            Self::NaVhf => b"VHF",
            Self::FieldDay => b"FD",
            Self::RttyRu => b"RTTY",
        }
    }

    pub const fn badge(self) -> &'static [u8] {
        match self {
            Self::Normal => b"",
            Self::Hound => b"HND",
            Self::NaVhf => b"VHF",
            Self::FieldDay => b"FD",
            Self::RttyRu => b"RU",
        }
    }
}

/// Standard worldwide JS8Call USB dial frequencies (10 Hz units), matching `FT8_DIALS` band order.
pub const JS8_DIALS: [Freq10; 13] = [
    2_807_800,  // 10m:   28.078 MHz (TX allowed)
    2_492_200,  // 12m:   24.922 MHz (TX allowed)
    2_107_800,  // 15m:   21.078 MHz (TX allowed)
    1_810_400,  // 17m:   18.104 MHz (TX allowed)
    1_407_800,  // 20m:   14.078 MHz (RX-only on RT-950 Pro)
    1_013_000,  // 30m:   10.130 MHz (RX-only on RT-950 Pro)
      707_800,  // 40m:    7.078 MHz (RX-only on RT-950 Pro)
      535_700,  // 60m:    5.357 MHz (RX-only on RT-950 Pro)
      357_800,  // 80m:    3.578 MHz (RX-only on RT-950 Pro)
      184_200,  // 160m:   1.842 MHz (RX-only on RT-950 Pro)
    5_031_800,  // 6m:    50.318 MHz (Dual-BK4829 BFO RX + TX)
   14_417_800,  // 2m:   144.178 MHz (Dual-BK4829 BFO RX + TX)
   43_217_800,  // 70cm: 432.178 MHz (Dual-BK4829 BFO RX + TX)
];

/// Standard worldwide FT8 USB dial frequencies (10 Hz units):
/// HF (`10m..=160m` via SI4732; `<18 MHz` RX-only) + VHF/UHF (`6m`, `2m`, `70cm` via Dual-BK4829 Internal BFO).
pub const FT8_DIALS: [Freq10; 13] = [
    2_807_400,  // 10m:   28.074 MHz (TX allowed)
    2_491_500,  // 12m:   24.915 MHz (TX allowed)
    2_107_400,  // 15m:   21.074 MHz (TX allowed)
    1_810_000,  // 17m:   18.100 MHz (TX allowed)
    1_407_400,  // 20m:   14.074 MHz (RX-only on RT-950 Pro)
    1_013_600,  // 30m:   10.136 MHz (RX-only on RT-950 Pro)
      707_400,  // 40m:    7.074 MHz (RX-only on RT-950 Pro)
      535_700,  // 60m:    5.357 MHz (RX-only on RT-950 Pro)
      357_300,  // 80m:    3.573 MHz (RX-only on RT-950 Pro)
      184_000,  // 160m:   1.840 MHz (RX-only on RT-950 Pro)
    5_031_300,  // 6m:    50.313 MHz (Dual-BK4829 BFO RX + TX)
   14_417_400,  // 2m:   144.174 MHz (Dual-BK4829 BFO RX + TX)
   43_217_400,  // 70cm: 432.174 MHz (Dual-BK4829 BFO RX + TX)
];

pub const FT8_ACTIVITY_CAP: usize = 8;
const MAX_TRIES: u8 = 8;

/// One decoded FT8 line shown in Band Activity.
#[derive(Clone, Copy)]
pub struct Ft8Row {
    pub text: [u8; 36],
    pub text_len: u8,
    pub peer: [u8; 11],
    pub peer_len: u8,
    pub peer_grid: [u8; 4],
    pub audio_hz: u16,
    pub dt_ds: i8,
    pub snr_db: i8,
    pub slot: u32,
    pub is_cq: bool,
    pub to_me: bool,
    pub rx_rpt: Option<i8>,
    pub worked: bool,
    pub award: GridAward,
}

impl Ft8Row {
    pub const EMPTY: Self = Self {
        text: [0; 36],
        text_len: 0,
        peer: [0; 11],
        peer_len: 0,
        peer_grid: *b"----",
        audio_hz: 0,
        dt_ds: 0,
        snr_db: -24,
        slot: 0,
        is_cq: false,
        to_me: false,
        rx_rpt: None,
        worked: false,
        award: GridAward::None,
    };

    pub fn text_bytes(&self) -> &[u8] {
        &self.text[..self.text_len as usize]
    }

    pub fn peer_bytes(&self) -> &[u8] {
        &self.peer[..self.peer_len as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ft8Stage {
    Idle,
    Cq,      // Tx6: CQ MYCALL MYGRID (or CQ TEST / CQ FD / CQ RU)
    Call,    // Tx1: PEER MYCALL MYGRID (or contest exchange)
    Report,  // Tx2: PEER MYCALL -dd (or contest exchange)
    RReport, // Tx3: PEER MYCALL R-dd (or R MYGRID / R 1B IL / R 599 IL)
    Rr73,     // Tx4: PEER MYCALL RR73
    Send73,   // Tx5: PEER MYCALL 73
    FreeText, // 13-char FT8 free text / SOS beacon (WSJT-X compatible)
}

/// Completed FT8 QSO record ready for logging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ft8QsoLog {
    pub peer: [u8; 11],
    pub peer_len: u8,
    pub peer_grid: [u8; 4],
    pub rx_snr_db: i8,
    pub tx_snr_db: i8,
    pub dial: Freq10,
}

/// BK4829 -> Si4732 automatic leakage self-calibration state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelfCalPhase {
    Idle,
    /// Waiting one UI tick for DSP to switch to `DecoderKind::ToneCal` before keying low-drive pulse.
    ArmDsp,
    /// Radio task is keying the 900 ms low-drive `PA = 0x40` leakage pulse.
    Pulsing,
    /// Waiting for `DspCmd::ToneCalFinish` result from DSP task.
    Measuring,
}

/// Compute BK4829 base PLL frequency (`10 Hz` units) and exact `REG_40` (`exp = 2`) base mantissa `m0`
/// for CDCSS all-ones (gain 64) FT8 TX at `dial + audio_hz`:
/// measured `f_off(m) = 91.1 + 0.3612 * m` Hz (`91.1..183.2 Hz`), so `m0` in `27..=55` cancels
/// 10 Hz PLL quantization to `±0.18 Hz` and all 8 FT8 tones (`43.75 Hz` = `121.1 LSB`) fit cleanly
/// inside `m0..=m0+121 <= 176 <= 255`.
pub fn plan_tx_pll_m0(dial: Freq10, audio_hz: u16) -> (Freq10, u8) {
    let target_dhz: u64 = (dial as u64) * 100 + (audio_hz as u64) * 10;
    let pll_10hz = target_dhz.saturating_sub(1_010) / 100;
    let rem_dhz = target_dhz.saturating_sub(pll_10hz * 100);
    let m0 = ((rem_dhz.saturating_sub(911) * 256 + 462) / 925).min(130) as u8;
    (pll_10hz as Freq10, m0)
}

/// Format signed FT8 signal report (`-30`..`+30`, optional leading `R`) into `out`.
fn fmt_report(snr: i8, roger: bool, out: &mut [u8; 6]) -> usize {
    let mut n = 0usize;
    if roger {
        out[n] = b'R';
        n += 1;
    }
    let clamped = snr.clamp(-30, 30);
    out[n] = if clamped < 0 { b'-' } else { b'+' };
    let mag = clamped.unsigned_abs();
    out[n + 1] = b'0' + (mag / 10);
    out[n + 2] = b'0' + (mag % 10);
    n + 3
}

fn is_valid_grid4(g: &[u8]) -> bool {
    g.len() == 4
        && !g.eq_ignore_ascii_case(b"RR73")
        && (b'A'..=b'R').contains(&g[0].to_ascii_uppercase())
        && (b'A'..=b'R').contains(&g[1].to_ascii_uppercase())
        && g[2].is_ascii_digit()
        && g[3].is_ascii_digit()
}

fn copy_call(src: &[u8], dst: &mut [u8; 11]) -> u8 {
    let clean = strip_call_brackets(src);
    if clean.is_empty() || clean == b"..." {
        return 0;
    }
    let n = clean.len().min(11);
    dst[..n].copy_from_slice(&clean[..n]);
    n as u8
}

/// Complete FT8 operating & QSO state (lives inside `Rad950Host`).
pub struct Ft8State {
    pub dial_idx: u8,
    /// When `true`, runs JS8Call Normal (15 s, 6.25 Hz, JS8 v2 Costas + CRC-12 + multi-frame chat).
    pub js8_mode: bool,
    pub js8_frames: [[u8; 10]; 3],
    pub js8_frame_idx: u8,
    pub js8_frame_cnt: u8,
    pub tx_audio_hz: u16,
    pub tx_parity: u8, // 0 = even 15s slots (:00/:30), 1 = odd (:15/:45)
    pub stage: Ft8Stage,
    pub peer: [u8; 11],
    pub peer_len: u8,
    pub peer_grid: [u8; 4],
    pub rx_snr_db: i8,
    pub tx_snr_db: i8,
    pub tries: u8,
    pub logged_current: bool,
    pub rows: [Ft8Row; FT8_ACTIVITY_CAP],
    pub row_count: u8,
    pub last_slot: u32,
    pub finish_sent_slot: u32,
    /// Last RX slot that actually queued `Ft8Finish` (never overwritten by TX slots).
    pub rx_finish_slot: u32,
    pub tx_slot: u32,
    pub last_tx_text: [u8; 28],
    pub last_tx_len: u8,
    /// Staged 13-character FT8 free-text / SOS emergency message (`i3=0, n3=0`).
    pub free_text: [u8; 13],
    pub free_text_len: u8,
    pub finish_due: bool,
    pub reset_due: bool,
    pub pending_tx: Option<(Freq10, u8, u8, [u8; N_SYMBOLS])>, // (pll_10hz, power, m0, tones)
    pub pending_log: Option<Ft8QsoLog>,
    /// Automatic BK4829 -> Si4732 leakage self-calibration state.
    pub cal_phase: SelfCalPhase,
    pub cal_dial: Freq10,
    /// Per-dial calibrated BFO correction `(dial, corr_hz)` applied automatically on that band.
    pub cal_corr: Option<(Freq10, i16)>,
    pub cal_last_snr: i8,
    /// Special operating activity (Normal, Hound F/H, NA VHF, ARRL Field Day, ARRL RTTY Roundup).
    pub activity: Ft8Activity,
    /// Saved calling offset (`>= 1000 Hz`) restored after Hound auto-QSY completes or aborts.
    pub hound_call_hz: u16,
    /// True while Hound TX is temporarily QSY'd down onto Fox's `< 1000 Hz` audio slot.
    pub hound_qsy_active: bool,
    /// ARRL Field Day exchange: TX count `1..=32` (default `1`), class `0..=5` (`A..F`, default `1`='B'),
    /// ARRL/RAC section index `0..=83` (default `18` = `IL`).
    pub fd_tx_cnt: u8,
    pub fd_class: u8,
    pub fd_sec: u8,
    /// ARRL RTTY Roundup exchange: state/province index `0..=64` (default `12` = `IL`), or `255` for DX serial.
    pub ru_state: u8,
    pub ru_serial: u16,
    /// ARRL RTTY Roundup FT8 contest subband offset in kHz above `.080` (`0, 2, 4, 6..=20`).
    pub ru_dial_off_khz: u8,
    /// Latest received contest exchange for the active peer (e.g. `CT`, `0042`, `2A IL`).
    pub peer_exch: [u8; 8],
    pub peer_exch_len: u8,
    /// Recent callsign hash table (`h10`/`h12`/`h22`) for DXpedition (`0.1`), compound (`4`), and hashed (`1/2`) frames.
    pub hashes: CallHashTable,
    /// Short 4-minute (16-slot) Semi-Auto cooldown for the last unworked station that didn't reply or was busy.
    pub skip_peer: [u8; 11],
    pub skip_peer_len: u8,
    pub skip_until_slot: u32,
}

impl Ft8State {
    pub const fn new() -> Self {
        Self {
            dial_idx: 0,
            js8_mode: false,
            js8_frames: [[0; 10]; 3],
            js8_frame_idx: 0,
            js8_frame_cnt: 0,
            tx_audio_hz: 900,
            tx_parity: 0,
            stage: Ft8Stage::Idle,
            peer: [0; 11],
            peer_len: 0,
            peer_grid: *b"----",
            rx_snr_db: 0,
            tx_snr_db: 0,
            tries: 0,
            logged_current: false,
            rows: [Ft8Row::EMPTY; FT8_ACTIVITY_CAP],
            row_count: 0,
            last_slot: u32::MAX,
            finish_sent_slot: u32::MAX,
            rx_finish_slot: u32::MAX,
            tx_slot: u32::MAX,
            last_tx_text: [0; 28],
            last_tx_len: 0,
            free_text: [0; 13],
            free_text_len: 0,
            finish_due: false,
            reset_due: false,
            pending_tx: None,
            pending_log: None,
            cal_phase: SelfCalPhase::Idle,
            cal_dial: 0,
            cal_corr: None,
            cal_last_snr: 0,
            activity: Ft8Activity::Normal,
            hound_call_hz: HOUND_DEFAULT_HZ,
            hound_qsy_active: false,
            fd_tx_cnt: 1,
            fd_class: 1, // 'B' (1-2 person portable / battery)
            fd_sec: 18,  // "IL"
            ru_state: 12, // "IL"
            ru_serial: 1,
            ru_dial_off_khz: 0,
            peer_exch: [0; 8],
            peer_exch_len: 0,
            hashes: CallHashTable::new(),
            skip_peer: [0; 11],
            skip_peer_len: 0,
            skip_until_slot: 0,
        }
    }

    #[inline(never)]
    pub fn dial(&self) -> Freq10 {
        let idx = self.dial_idx as usize % FT8_DIALS.len();
        if self.js8_mode {
            return JS8_DIALS[idx];
        }
        let base = FT8_DIALS[idx];
        if self.activity == Ft8Activity::RttyRu {
            // ARRL RTTY Roundup FT8 contest subbands: .080 MHz + selectable kHz offset on 10/15/20/40/80m.
            // Indices in FT8_DIALS: 0=10m, 2=15m, 4=20m, 6=40m, 8=80m.
            if (idx & 1) == 0 && idx <= 8 {
                let adj = if idx == 8 { 700 } else { 600 };
                return base + adj + (self.ru_dial_off_khz.min(20) as u32) * 100;
            }
        }
        base
    }

    pub fn peer_exch_bytes(&self) -> &[u8] {
        &self.peer_exch[..self.peer_exch_len as usize]
    }

    pub fn peer_bytes(&self) -> &[u8] {
        &self.peer[..self.peer_len as usize]
    }

    pub fn last_tx_bytes(&self) -> &[u8] {
        &self.last_tx_text[..self.last_tx_len as usize]
    }

    /// Switch FT8 operating activity (Normal / Hound / NA VHF / Field Day / RTTY RU).
    /// When entering Hound mode, enforces calling TX offset `>= 1000 Hz`.
    pub fn set_activity(&mut self, act: Ft8Activity) {
        if self.hound_qsy_active && act != Ft8Activity::Hound {
            self.restore_hound_hz();
        }
        self.activity = act;
        if act == Ft8Activity::Hound {
            if self.tx_audio_hz < HOUND_MIN_CALL_HZ {
                self.tx_audio_hz = HOUND_DEFAULT_HZ;
            }
            self.hound_call_hz = self.tx_audio_hz.clamp(HOUND_MIN_CALL_HZ, FT8_MAX_HZ);
        }
    }

    /// Configure ARRL Field Day exchange (`tx_cnt`: 1..=32, `class`: 0..=5 for A..F, `sec`: 0..=83).
    pub fn set_field_day(&mut self, tx_cnt: u8, class: u8, sec: u8) {
        self.fd_tx_cnt = tx_cnt.clamp(1, 32);
        self.fd_class = class.min(5);
        self.fd_sec = sec.min((ARRL_RAC_SECTION_COUNT - 1) as u8);
    }

    /// Configure ARRL RTTY Roundup exchange (`state`: 0..=64 or 255 for DX serial; `serial`: 1..=7999).
    pub fn set_rtty_ru(&mut self, state: u8, serial: u16) {
        self.ru_state = if state == 255 {
            255
        } else {
            state.min((STATE_PROVINCE_COUNT - 1) as u8)
        };
        if serial > 0 {
            self.ru_serial = serial.clamp(1, 7999);
        }
    }

    /// Seed a callsign into the hash cache (used by Browser FT8+ assist for compound/Fox calls).
    pub fn seed_hash(&mut self, call: &[u8]) {
        self.hashes.insert(call);
    }

    fn restore_hound_hz(&mut self) {
        if self.hound_qsy_active {
            self.tx_audio_hz = self.hound_call_hz.clamp(HOUND_MIN_CALL_HZ, FT8_MAX_HZ);
            self.hound_qsy_active = false;
        }
    }

    /// True if `call` is currently on Semi-Auto retry cooldown at `cur_slot`.
    pub fn is_peer_cooled_down(&self, call: &[u8], cur_slot: u32) -> bool {
        self.skip_peer_len > 0
            && cur_slot < self.skip_until_slot
            && call.eq_ignore_ascii_case(&self.skip_peer[..self.skip_peer_len as usize])
    }

    fn note_peer_cooldown(&mut self, cur_slot: u32) {
        if self.peer_len > 0 {
            self.skip_peer = self.peer;
            self.skip_peer_len = self.peer_len;
            self.skip_until_slot = cur_slot.saturating_add(16); // 16 slots = 4 minutes
        }
    }

    pub fn stop(&mut self) {
        self.stage = Ft8Stage::Idle;
        self.pending_tx = None;
        self.tries = 0;
        self.js8_frame_idx = 0;
        self.js8_frame_cnt = 0;
        self.last_tx_len = 0;
        self.restore_hound_hz();
        if self.cal_phase == SelfCalPhase::ArmDsp {
            self.cal_phase = SelfCalPhase::Idle;
        }
    }

    /// Pick the clearest 50 Hz TX audio offset maximizing minimum frequency distance from all recently
    /// heard stations in Band Activity (`1000..=2500 Hz` in Hound mode; `650..=1250 Hz` otherwise).
    pub fn pick_clear_tx_hz(&mut self) -> u16 {
        let (lo, hi) = if self.activity == Ft8Activity::Hound {
            (HOUND_MIN_CALL_HZ, 2_500u16)
        } else {
            (650u16, 1_250u16)
        };
        let n = self.row_count as usize;
        if n == 0 {
            if self.activity == Ft8Activity::Hound && self.tx_audio_hz < HOUND_MIN_CALL_HZ {
                self.tx_audio_hz = HOUND_DEFAULT_HZ;
                self.hound_call_hz = self.tx_audio_hz;
            }
            return self.tx_audio_hz;
        }
        let mut best_hz = self.tx_audio_hz.clamp(lo, hi);
        let mut best_gap = 0u16;
        let mut cand = lo;
        while cand <= hi {
            let mut min_gap = u16::MAX;
            for r in &self.rows[..n] {
                if r.audio_hz != 0 {
                    min_gap = min_gap.min(r.audio_hz.abs_diff(cand));
                }
            }
            if min_gap > best_gap {
                best_gap = min_gap;
                best_hz = cand;
            }
            cand += 50;
        }
        self.tx_audio_hz = best_hz;
        if self.activity == Ft8Activity::Hound && !self.hound_qsy_active {
            self.hound_call_hz = best_hz;
        }
        best_hz
    }

    pub fn start_cq(&mut self, cur_slot: u32) {
        self.restore_hound_hz();
        // Auto-dodge occupied frequencies if a recently heard station sits within ±75 Hz of our TX offset
        let cur = self.tx_audio_hz;
        if self.rows[..self.row_count as usize]
            .iter()
            .any(|r| r.audio_hz != 0 && r.audio_hz.abs_diff(cur) < 75)
        {
            self.pick_clear_tx_hz();
        }
        self.stage = Ft8Stage::Cq;
        self.peer_len = 0;
        self.peer_grid = *b"----";
        self.tries = 0;
        self.logged_current = false;
        self.last_tx_len = 0;
        self.tx_parity = (cur_slot.wrapping_add(1) & 1) as u8;
    }

    pub fn is_sos(&self) -> bool {
        self.free_text_len >= 4 && self.free_text.starts_with(b"SOS ")
    }

    /// Stage a 13-character standard FT8 free-text transmission (`i3=0, n3=0`, WSJT-X compatible).
    pub fn start_free_text(&mut self, text: &[u8], cur_slot: u32) -> bool {
        self.free_text = [0; 13];
        let mut n = 0usize;
        for &b in text {
            if n >= 13 {
                break;
            }
            let c = b.to_ascii_uppercase();
            if b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ+-./?".contains(&c) {
                self.free_text[n] = c;
                n += 1;
            }
        }
        if n == 0 {
            return false;
        }
        self.free_text_len = n as u8;
        self.peer_len = 0;
        self.tries = 0;
        self.logged_current = false;
        self.last_tx_len = 0;
        self.tx_parity = (cur_slot.wrapping_add(1) & 1) as u8;
        self.stage = Ft8Stage::FreeText;
        true
    }

    /// Format a standard 13-char FT8 SOS emergency beacon (`SOS <CALL> <GRID>` or `SOS <CALL>`).
    pub fn format_sos(my_call: &[u8], grid: &[u8; 4], buf: &mut [u8; 13]) -> usize {
        *buf = [0; 13];
        let mut n = 0usize;
        for &b in b"SOS " {
            buf[n] = b;
            n += 1;
        }
        let valid_grid = is_valid_grid4(grid);
        let reserve_grid = if valid_grid { 5 } else { 0 };
        for &b in my_call {
            if n + reserve_grid >= 13 {
                break;
            }
            buf[n] = b.to_ascii_uppercase();
            n += 1;
        }
        if valid_grid && n + 5 <= 13 {
            buf[n] = b' ';
            n += 1;
            for &b in grid {
                buf[n] = b.to_ascii_uppercase();
                n += 1;
            }
        }
        n
    }

    /// Format and arm a standard 13-char FT8 SOS emergency beacon (`SOS <CALL> <GRID>` or `SOS <CALL>`).
    pub fn start_sos(&mut self, my_call: &[u8], grid: &[u8; 4], cur_slot: u32) {
        let mut buf = [0u8; 13];
        let n = Self::format_sos(my_call, grid, &mut buf);
        self.start_free_text(&buf[..n], cur_slot);
    }

    /// Answer a decoded Band Activity row (sets opposite parity to the row's slot and enters Tx1/Tx2/Tx3).
    pub fn answer_row(&mut self, idx: usize) -> bool {
        if idx >= self.row_count as usize {
            return false;
        }
        let r = self.rows[idx];
        if r.peer_len == 0 {
            return false;
        }
        self.restore_hound_hz();
        if self.activity == Ft8Activity::Hound {
            if self.tx_audio_hz < HOUND_MIN_CALL_HZ {
                self.tx_audio_hz = HOUND_DEFAULT_HZ;
            }
            self.hound_call_hz = self.tx_audio_hz.clamp(HOUND_MIN_CALL_HZ, FT8_MAX_HZ);
        }
        self.peer = r.peer;
        self.peer_len = r.peer_len;
        self.peer_grid = r.peer_grid;
        self.peer_exch_len = 0;
        self.rx_snr_db = r.snr_db;
        self.tx_snr_db = r.rx_rpt.unwrap_or(0);
        self.tries = 0;
        self.logged_current = false;
        self.last_tx_len = 0;
        self.tx_parity = (r.slot.wrapping_add(1) & 1) as u8;
        if r.to_me {
            if r.rx_rpt.is_some() {
                if self.activity == Ft8Activity::Hound && r.audio_hz >= FT8_MIN_HZ && r.audio_hz < HOUND_MIN_CALL_HZ {
                    self.hound_call_hz = self.tx_audio_hz.clamp(HOUND_MIN_CALL_HZ, FT8_MAX_HZ);
                    self.tx_audio_hz = r.audio_hz;
                    self.hound_qsy_active = true;
                }
                self.stage = Ft8Stage::RReport;
            } else {
                self.stage = match self.activity {
                    Ft8Activity::NaVhf | Ft8Activity::FieldDay | Ft8Activity::RttyRu => Ft8Stage::RReport,
                    _ => Ft8Stage::Report,
                };
            }
        } else {
            self.stage = Ft8Stage::Call;
        }
        true
    }

    /// Process a decoded FT8 or JS8Call frame from `uft8::Ft8Receiver`, update Band Activity, and advance QSO.
    pub fn on_rx(&mut self, d: Decoded, my_call: &[u8]) {
        let rx_slot = if self.rx_finish_slot != u32::MAX {
            self.rx_finish_slot
        } else if self.last_slot != u32::MAX {
            self.last_slot
        } else {
            0
        };
        let _ = self.on_rx_slot(d, my_call, rx_slot);
    }

    #[inline(never)]
    fn push_row(&mut self, row: Ft8Row) {
        for i in (1..FT8_ACTIVITY_CAP).rev() {
            self.rows[i] = self.rows[i - 1];
        }
        self.rows[0] = row;
        if (self.row_count as usize) < FT8_ACTIVITY_CAP {
            self.row_count += 1;
        }
    }

    #[inline(never)]
    fn on_rx_js8(&mut self, d: Decoded, my_call: &[u8], rx_slot: u32) -> (usize, bool) {
        let j = unpack_js8_v2(&d.payload);
        let text = j.text;
        let len = j.text_len;
        // Deduplicate same-slot identical JS8 frame (MCU + Browser JS8+ assist)
        for i in 0..self.row_count as usize {
            let r = &self.rows[i];
            if r.slot == rx_slot && r.text_len == len && r.text[..len as usize] == text[..len as usize] {
                return (i, false);
            }
        }
        let my_clean = strip_call_brackets(my_call);
        let to_me = !my_clean.is_empty() && j.to_len > 0 && j.to_bytes().eq_ignore_ascii_case(my_clean);
        self.push_row(Ft8Row {
            text,
            text_len: len,
            peer: j.from,
            peer_len: j.from_len,
            peer_grid: j.grid,
            audio_hz: d.audio_hz,
            dt_ds: d.dt_ds,
            snr_db: d.snr_db,
            slot: rx_slot,
            is_cq: j.is_cq,
            to_me,
            rx_rpt: j.snr,
            worked: false,
            award: GridAward::None,
        });

        // Advance active JS8Call directed QSO state machine
        if !to_me || j.from_len == 0 {
            return (0, true);
        }
        let from_active_peer = self.peer_len > 0 && j.from_bytes().eq_ignore_ascii_case(self.peer_bytes());
        if self.stage == Ft8Stage::Cq {
            self.peer = j.from;
            self.peer_len = j.from_len;
            if j.grid != *b"----" {
                self.peer_grid = j.grid;
            }
            self.rx_snr_db = d.snr_db;
            self.tries = 0;
            self.logged_current = false;
            self.js8_frame_cnt = 0;
            self.js8_frame_idx = 0;
            self.tx_parity = (rx_slot.wrapping_add(1) & 1) as u8;
            if let Some(snr) = j.snr {
                self.tx_snr_db = snr;
                self.stage = Ft8Stage::RReport;
            } else {
                self.stage = Ft8Stage::Report;
            }
            return (0, true);
        }
        if !from_active_peer {
            return (0, true);
        }
        self.rx_snr_db = d.snr_db;
        if j.grid != *b"----" {
            self.peer_grid = j.grid;
        }
        self.tries = 0;
        self.js8_frame_cnt = 0;
        self.js8_frame_idx = 0;
        if j.cmd == JS8_CMD_73 {
            self.queue_log_once();
            self.stage = Ft8Stage::Idle;
        } else if matches!(j.cmd, JS8_CMD_ACK | JS8_CMD_RR | JS8_CMD_QSL) {
            self.queue_log_once();
            self.stage = Ft8Stage::Send73;
        } else if matches!(j.cmd, JS8_CMD_SNR | JS8_CMD_HB_SNR) {
            if let Some(snr) = j.snr {
                self.tx_snr_db = snr;
            }
            if self.stage == Ft8Stage::Call {
                self.stage = Ft8Stage::RReport;
            } else {
                self.queue_log_once();
                self.stage = Ft8Stage::Rr73;
            }
        } else if j.cmd == JS8_CMD_SNR_QUERY {
            self.stage = Ft8Stage::Report;
        }
        (0, true)
    }

    /// Process a decoded FT8 or JS8Call frame with an explicit UTC 15 s `rx_slot` (used by both MCU
    /// `on_rx` and Browser FT8+ assist via `PHASED_IQ [14, 5]`). Returns `(row_idx, is_new)`.
    #[inline(never)]
    pub fn on_rx_slot(&mut self, d: Decoded, my_call: &[u8], rx_slot: u32) -> (usize, bool) {
        if self.js8_mode {
            return self.on_rx_js8(d, my_call, rx_slot);
        }

        let my_clean = strip_call_brackets(my_call);
        if !my_clean.is_empty() {
            self.hashes.insert(my_clean);
        }
        let msg = unpack_with(&d.payload, Some(&self.hashes), my_clean);
        let mut text = [0u8; 36];
        let text_len = msg.format(&mut text) as u8;
        let slot = rx_slot;

        // Deduplicate same-slot identical message (e.g. MCU + Browser FT8+ both decoded the same frame)
        for i in 0..self.row_count as usize {
            let r = &self.rows[i];
            if r.slot == slot && r.text_len == text_len && r.text[..text_len as usize] == text[..text_len as usize] {
                return (i, false);
            }
        }

        let mut peer = [0u8; 11];
        let mut peer_len = 0u8;
        let mut peer_grid = *b"----";
        let mut is_cq = false;
        let mut to_me = false;
        let mut rx_rpt: Option<i8> = None;
        let mut is_roger = false;
        let mut is_contest_exch = false;
        let mut has_grid_exch = false;
        let mut extra_is_73 = false;
        let mut extra_is_rr73 = false;
        let mut from_dxped_msg = false;
        let mut rx_exch = [0u8; 8];
        let mut rx_exch_len = 0u8;

        match &msg {
            Ft8Msg::Standard {
                to, to_len, de, de_len, extra, extra_len,
                is_cq: cq, snr_report, is_roger: rog, is_contest, is_tu: _,
            } => {
                is_cq = *cq;
                let to_s = &to[..*to_len as usize];
                let de_s = &de[..*de_len as usize];
                let ex_s = &extra[..*extra_len as usize];
                let to_clean = strip_call_brackets(to_s);
                let de_clean = strip_call_brackets(de_s);
                // Seed hash table with any newly heard non-hashed callsigns
                if !to_s.starts_with(b"<") {
                    self.hashes.insert(to_clean);
                }
                if !de_s.starts_with(b"<") {
                    self.hashes.insert(de_clean);
                }
                to_me = !my_clean.is_empty() && to_clean.eq_ignore_ascii_case(my_clean);
                peer_len = copy_call(de_clean, &mut peer);
                // Grid extraction: either `"EN51"` or `"R EN51"`
                let grid_cand = if ex_s.len() == 6 && ex_s[0] == b'R' && ex_s[1] == b' ' {
                    &ex_s[2..]
                } else {
                    ex_s
                };
                if is_valid_grid4(grid_cand) {
                    peer_grid.copy_from_slice(grid_cand);
                    has_grid_exch = true;
                }
                rx_rpt = *snr_report;
                is_roger = *rog;
                is_contest_exch = *is_contest;
                if *is_contest {
                    // Strip leading `"R "` and `"5x9 "` (RTTY RU) so `rx_exch` holds e.g. `"CT"`, `"0042"`, or `"2A IL"`.
                    let mut s = if ex_s.len() > 2 && ex_s[0] == b'R' && ex_s[1] == b' ' { &ex_s[2..] } else { ex_s };
                    if s.len() > 4 && s[0] == b'5' && s[2] == b'9' && s[3] == b' ' {
                        s = &s[4..];
                    }
                    let n = s.len().min(8);
                    rx_exch[..n].copy_from_slice(&s[..n]);
                    rx_exch_len = n as u8;
                } else if self.activity == Ft8Activity::NaVhf && has_grid_exch {
                    rx_exch[..4].copy_from_slice(&peer_grid);
                    rx_exch_len = 4;
                }
                extra_is_73 = ex_s == b"73";
                extra_is_rr73 = ex_s == b"RR73" || ex_s == b"RRR";
            }
            Ft8Msg::Dxpedition { rr73_call, rr73_len, rpt_call, rpt_len, fox, fox_len, snr_db } => {
                from_dxped_msg = true;
                let c1 = strip_call_brackets(&rr73_call[..*rr73_len as usize]);
                let c2 = strip_call_brackets(&rpt_call[..*rpt_len as usize]);
                let fx = strip_call_brackets(&fox[..*fox_len as usize]);
                if !rr73_call[..*rr73_len as usize].starts_with(b"<") {
                    self.hashes.insert(c1);
                }
                if !rpt_call[..*rpt_len as usize].starts_with(b"<") {
                    self.hashes.insert(c2);
                }
                peer_len = copy_call(fx, &mut peer);
                let rr73_me = !my_clean.is_empty() && c1.eq_ignore_ascii_case(my_clean);
                let rpt_me = !my_clean.is_empty() && c2.eq_ignore_ascii_case(my_clean);
                if rr73_me {
                    to_me = true;
                    extra_is_rr73 = true;
                    is_roger = true;
                } else if rpt_me {
                    to_me = true;
                    rx_rpt = Some(*snr_db);
                }
                if to_me && peer_len == 0 && self.peer_len > 0 {
                    peer = self.peer;
                    peer_len = self.peer_len;
                }
            }
            Ft8Msg::FreeText { .. } | Ft8Msg::Other { .. } => {}
        }

        self.push_row(Ft8Row {
            text,
            text_len,
            peer,
            peer_len,
            peer_grid,
            audio_hz: d.audio_hz,
            dt_ds: d.dt_ds,
            snr_db: d.snr_db,
            slot,
            is_cq,
            to_me,
            rx_rpt,
            worked: false,
            award: GridAward::None,
        });

        // Advance active QSO state machine (or abort calling if target station answers someone else).
        if peer_len == 0 {
            return (0, true);
        }
        let from_active_peer = self.peer_len > 0
            && (peer[..peer_len as usize].eq_ignore_ascii_case(self.peer_bytes())
                || (from_dxped_msg && peer_len == self.peer_len && peer == self.peer));
        if !to_me {
            if self.stage == Ft8Stage::Call
                && from_active_peer
                && self.activity != Ft8Activity::Hound
                && !is_cq
                && !extra_is_rr73
                && !extra_is_73
            {
                self.note_peer_cooldown(slot);
                self.stop();
            }
            return (0, true);
        }
        let contest_exch = is_contest_exch || (self.activity == Ft8Activity::NaVhf && has_grid_exch);

        // Calling CQ and someone answers us -> lock onto them and reply according to active activity!
        if self.stage == Ft8Stage::Cq {
            self.peer = peer;
            self.peer_len = peer_len;
            if peer_grid != *b"----" {
                self.peer_grid = peer_grid;
            }
            self.peer_exch = rx_exch;
            self.peer_exch_len = rx_exch_len;
            self.rx_snr_db = d.snr_db;
            self.tries = 0;
            self.logged_current = false;
            self.tx_parity = (slot.wrapping_add(1) & 1) as u8;
            if contest_exch {
                self.stage = if is_roger { Ft8Stage::Rr73 } else { Ft8Stage::RReport };
                if is_roger {
                    self.queue_log_once();
                }
            } else if let Some(snr) = rx_rpt {
                self.tx_snr_db = snr;
                self.stage = Ft8Stage::RReport;
            } else {
                self.stage = Ft8Stage::Report;
            }
            return (0, true);
        }

        if !from_active_peer {
            return (0, true);
        }
        self.rx_snr_db = d.snr_db;
        if peer_grid != *b"----" {
            self.peer_grid = peer_grid;
        }
        if rx_exch_len > 0 {
            self.peer_exch = rx_exch;
            self.peer_exch_len = rx_exch_len;
        }
        self.tries = 0;

        if extra_is_73 {
            self.queue_log_once();
            self.stage = Ft8Stage::Idle;
            self.restore_hound_hz();
        } else if extra_is_rr73 {
            self.queue_log_once();
            if self.activity == Ft8Activity::Hound || from_dxped_msg {
                self.stage = Ft8Stage::Idle;
                self.restore_hound_hz();
            } else {
                self.stage = Ft8Stage::Send73;
            }
        } else if contest_exch {
            if is_roger {
                self.queue_log_once();
                self.stage = Ft8Stage::Rr73;
            } else {
                self.stage = Ft8Stage::RReport;
            }
        } else if let Some(snr) = rx_rpt {
            self.tx_snr_db = snr;
            if is_roger {
                self.queue_log_once();
                self.stage = Ft8Stage::Rr73;
            } else {
                if self.activity == Ft8Activity::Hound && d.audio_hz >= FT8_MIN_HZ && d.audio_hz < HOUND_MIN_CALL_HZ {
                    if !self.hound_qsy_active {
                        self.hound_call_hz = self.tx_audio_hz.clamp(HOUND_MIN_CALL_HZ, FT8_MAX_HZ);
                    }
                    self.tx_audio_hz = d.audio_hz;
                    self.hound_qsy_active = true;
                }
                self.stage = Ft8Stage::RReport;
            }
        }
        (0, true)
    }

    fn queue_log_once(&mut self) {
        if self.logged_current || self.peer_len == 0 {
            return;
        }
        self.logged_current = true;
        if self.activity == Ft8Activity::RttyRu && self.ru_state == 255 {
            self.ru_serial = (self.ru_serial.saturating_add(1)).min(7999);
        }
        self.pending_log = Some(Ft8QsoLog {
            peer: self.peer,
            peer_len: self.peer_len,
            peer_grid: self.peer_grid,
            rx_snr_db: self.rx_snr_db,
            tx_snr_db: self.tx_snr_db,
            dial: self.dial(),
        });
    }

    /// Drive 15-second FT8 slot boundaries (`:00, :15, :30, :45`) and stage `Ft8Finish`, `Ft8Reset`, or `pending_tx`.
    #[inline(never)]
    pub fn on_clock(
        &mut self,
        utc_sec: u32,
        ms_in_sec: u16,
        utc_ok: bool,
        tx_in_flight: bool,
        tx_allowed: bool,
        tx_power: u8,
        my_call: &[u8],
        my_grid: &[u8; 4],
    ) {
        if utc_sec == 0 || self.cal_phase != SelfCalPhase::Idle {
            return;
        }
        let slot = utc_sec / 15;
        let sec_in_slot = utc_sec % 15;
        if ((sec_in_slot == 13 && ms_in_sec >= 450) || sec_in_slot == 14) && self.finish_sent_slot != slot {
            self.finish_sent_slot = slot;
            if !tx_in_flight {
                self.finish_due = true;
                self.rx_finish_slot = slot;
            }
        }
        if slot == self.last_slot {
            return;
        }
        if self.last_slot != u32::MAX {
            self.reset_due = true;
        }
        self.last_slot = slot;

        if self.stage == Ft8Stage::Idle || !utc_ok || !tx_allowed || tx_in_flight || my_call.is_empty() || sec_in_slot >= 2 {
            return;
        }
        if (slot & 1) as u8 != self.tx_parity {
            return;
        }
        if self.tries >= MAX_TRIES {
            if self.stage == Ft8Stage::Call {
                self.note_peer_cooldown(slot);
            }
            self.stop();
            return;
        }
        if self.js8_mode {
            if self.js8_frame_cnt == 0 || self.stage != Ft8Stage::FreeText {
                self.js8_frame_cnt = self.build_js8_tx(my_call, my_grid) as u8;
                if self.js8_frame_cnt == 0 {
                    return;
                }
                self.js8_frame_idx = 0;
            }
            let idx = (self.js8_frame_idx as usize).min(2);
            let payload = self.js8_frames[idx];
            let tones = encode_js8_tones(&payload);
            let dec = unpack_js8_v2(&payload);
            let tlen = (dec.text_len as usize).min(28);
            self.last_tx_text = [0; 28];
            self.last_tx_text[..tlen].copy_from_slice(&dec.text[..tlen]);
            self.last_tx_len = tlen as u8;
            let (pll_10hz, m0) = plan_tx_pll_m0(self.dial(), self.tx_audio_hz);
            self.pending_tx = Some((pll_10hz, tx_power, m0, tones));
            self.finish_sent_slot = slot;
            self.tx_slot = slot;
            self.tries = self.tries.saturating_add(1);
            return;
        }
        let Some(payload) = self.build_tx_payload(my_call, my_grid) else {
            return;
        };
        let tones = encode_tones(&payload);
        let msg = unpack_with(&payload, Some(&self.hashes), my_call);
        let n = msg.format(&mut self.last_tx_text);
        self.last_tx_len = n as u8;
        let (pll_10hz, m0) = plan_tx_pll_m0(self.dial(), self.tx_audio_hz);
        self.pending_tx = Some((pll_10hz, tx_power, m0, tones));
        self.finish_sent_slot = slot;
        self.tx_slot = slot;
        self.tries = self.tries.saturating_add(1);
    }

    #[inline(never)]
    fn build_tx_payload(&self, my_call: &[u8], my_grid: &[u8; 4]) -> Option<[u8; 10]> {
        let mut rpt_buf = [0u8; 6];
        let grid: &[u8] = if is_valid_grid4(my_grid) { my_grid } else { b"" };
        let peer = self.peer_bytes();
        match self.stage {
            Ft8Stage::Idle => None,
            Ft8Stage::Cq => {
                let cq_tok: &[u8] = match self.activity {
                    Ft8Activity::NaVhf => b"CQ TEST",
                    Ft8Activity::FieldDay => b"CQ FD",
                    Ft8Activity::RttyRu => b"CQ RU",
                    _ => b"CQ",
                };
                pack_qso(cq_tok, my_call, grid)
            }
            Ft8Stage::Call | Ft8Stage::Report | Ft8Stage::RReport => {
                let roger = self.stage == Ft8Stage::RReport;
                match self.activity {
                    Ft8Activity::FieldDay => {
                        pack_field_day(peer, my_call, roger, self.fd_tx_cnt, self.fd_class, self.fd_sec)
                    }
                    Ft8Activity::RttyRu => {
                        let st = (self.ru_state != 255).then_some(self.ru_state);
                        pack_rtty_ru(false, peer, my_call, roger, 9, st, self.ru_serial)
                    }
                    Ft8Activity::NaVhf if roger => {
                        if grid.len() == 4 {
                            rpt_buf[0] = b'R';
                            rpt_buf[1] = b' ';
                            rpt_buf[2..6].copy_from_slice(grid);
                            pack_qso(peer, my_call, &rpt_buf[..6])
                        } else {
                            pack_qso(peer, my_call, b"RRR")
                        }
                    }
                    Ft8Activity::NaVhf if !grid.is_empty() || self.stage == Ft8Stage::Call => {
                        pack_qso(peer, my_call, grid)
                    }
                    _ if self.stage == Ft8Stage::Call => pack_qso(peer, my_call, grid),
                    _ => {
                        let n = fmt_report(self.rx_snr_db, roger, &mut rpt_buf);
                        pack_qso(peer, my_call, &rpt_buf[..n])
                    }
                }
            }
            Ft8Stage::Rr73 => pack_qso(peer, my_call, b"RR73"),
            Ft8Stage::Send73 => pack_qso(peer, my_call, b"73"),
            Ft8Stage::FreeText if self.free_text_len > 0 => {
                Some(pack_free_text(&self.free_text[..self.free_text_len as usize]))
            }
            Ft8Stage::FreeText => None,
        }
    }

    #[inline(never)]
    fn build_js8_tx(&mut self, my_call: &[u8], my_grid: &[u8; 4]) -> usize {
        let fl = JS8_FLAG_FIRST | JS8_FLAG_LAST;
        let single = match self.stage {
            Ft8Stage::Idle => None,
            Ft8Stage::Cq => {
                let g = is_valid_grid4(my_grid).then_some(&my_grid[..]);
                pack_js8_heartbeat(my_call, g, true, 7, fl)
            }
            Ft8Stage::Call => pack_js8_directed(my_call, self.peer_bytes(), JS8_CMD_SNR_QUERY, None, fl),
            Ft8Stage::Report | Ft8Stage::RReport => {
                pack_js8_directed(my_call, self.peer_bytes(), JS8_CMD_SNR, Some(self.rx_snr_db), fl)
            }
            Ft8Stage::Rr73 | Ft8Stage::Send73 => {
                pack_js8_directed(my_call, self.peer_bytes(), JS8_CMD_73, None, fl)
            }
            Ft8Stage::FreeText if self.free_text_len > 0 => {
                let mut frames = [[0u8; 10]; 3];
                let n = encode_js8_message(&self.free_text[..self.free_text_len as usize], &mut frames);
                self.js8_frames = frames;
                return n;
            }
            Ft8Stage::FreeText => None,
        };
        if let Some(f) = single {
            self.js8_frames[0] = f;
            1
        } else {
            0
        }
    }

    /// Called when an FT8/JS8 TX burst finishes (`ok = true`) or aborts (`ok = false`).
    pub fn on_tx_done(&mut self, ok: bool) {
        if self.js8_mode {
            if ok && self.js8_frame_idx + 1 < self.js8_frame_cnt {
                self.js8_frame_idx += 1;
                self.tx_parity ^= 1;
                return;
            }
            self.js8_frame_idx = 0;
            self.js8_frame_cnt = 0;
            if ok && matches!(self.stage, Ft8Stage::Rr73 | Ft8Stage::Send73) {
                self.stage = Ft8Stage::Idle;
            } else if ok && self.stage == Ft8Stage::FreeText && !self.free_text.starts_with(b"SOS ") {
                self.stage = Ft8Stage::Idle;
            }
            return;
        }
        if ok && matches!(self.stage, Ft8Stage::Rr73 | Ft8Stage::Send73) {
            self.stage = Ft8Stage::Idle;
            self.restore_hound_hz();
        } else if ok && self.stage == Ft8Stage::FreeText && !self.free_text.starts_with(b"SOS ") {
            self.stage = Ft8Stage::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_core::uft8::{find_arrl_section, find_state_province, pack_dxpedition, pack_standard};

    #[test]
    fn plan_tx_pll_m0_stays_in_valid_mantissa_range_for_all_hz() {
        for off in FT8_MIN_HZ..=FT8_MAX_HZ {
            let (pll, m0) = plan_tx_pll_m0(2_807_400, off);
            let f_base = (pll as f64) * 10.0 + 91.1 + (m0 as f64) * 0.36118;
            let target = 28_074_000.0 + (off as f64);
            assert!((f_base - target).abs() <= 0.3, "off={off}: f_base={f_base} vs target={target}");
            assert!((m0 as u32) + 122 <= 255, "off={off}: m0={m0} overflows 255 for tone 7");
        }
    }

    #[test]
    fn full_two_station_ft8_qso_sequencer() {
        let mut a = Ft8State::new();
        let mut b = Ft8State::new();
        a.on_clock(14, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(14, 0, true, false, true, 0, b"WP2Z", b"FK77");
        a.start_cq(0);

        a.on_clock(15, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(15, 0, true, false, true, 0, b"WP2Z", b"FK77");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"CQ N6RO CM87");
        b.on_clock(28, 500, true, false, true, 0, b"WP2Z", b"FK77");
        let cq_p = pack_standard(b"CQ", b"N6RO", b"CM87").unwrap();
        b.on_rx(Decoded { payload: cq_p, audio_hz: 1200, dt_ds: 0, snr_db: -8 }, b"WP2Z");
        assert!(b.answer_row(0));
        assert_eq!(b.stage, Ft8Stage::Call);

        a.on_clock(30, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(30, 0, true, false, true, 0, b"WP2Z", b"FK77");
        assert!(b.pending_tx.take().is_some());
        assert_eq!(b.last_tx_bytes(), b"N6RO WP2Z FK77");
        a.on_clock(43, 500, true, false, true, 0, b"N6RO", b"CM87");
        let p = pack_standard(b"N6RO", b"WP2Z", b"FK77").unwrap();
        a.on_rx(Decoded { payload: p, audio_hz: 1200, dt_ds: 0, snr_db: -6 }, b"N6RO");
        assert_eq!(a.stage, Ft8Stage::Report);

        a.on_clock(45, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(45, 0, true, false, true, 0, b"WP2Z", b"FK77");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"WP2Z N6RO -06");
        b.on_clock(58, 500, true, false, true, 0, b"WP2Z", b"FK77");
        let p = pack_standard(b"WP2Z", b"N6RO", b"-06").unwrap();
        b.on_rx(Decoded { payload: p, audio_hz: 1200, dt_ds: 0, snr_db: -9 }, b"WP2Z");
        assert_eq!(b.stage, Ft8Stage::RReport);

        a.on_clock(60, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(60, 0, true, false, true, 0, b"WP2Z", b"FK77");
        assert!(b.pending_tx.take().is_some());
        assert_eq!(b.last_tx_bytes(), b"N6RO WP2Z R-09");
        a.on_clock(73, 500, true, false, true, 0, b"N6RO", b"CM87");
        let p = pack_standard(b"N6RO", b"WP2Z", b"R-09").unwrap();
        a.on_rx(Decoded { payload: p, audio_hz: 1200, dt_ds: 0, snr_db: -7 }, b"N6RO");
        assert_eq!(a.stage, Ft8Stage::Rr73);
        assert!(a.pending_log.take().is_some());

        a.on_clock(75, 0, true, false, true, 0, b"N6RO", b"CM87");
        b.on_clock(75, 0, true, false, true, 0, b"WP2Z", b"FK77");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"WP2Z N6RO RR73");
        a.on_tx_done(true);
        assert_eq!(a.stage, Ft8Stage::Idle);
        b.on_clock(88, 500, true, false, true, 0, b"WP2Z", b"FK77");
        let p = pack_standard(b"WP2Z", b"N6RO", b"RR73").unwrap();
        b.on_rx(Decoded { payload: p, audio_hz: 1200, dt_ds: 0, snr_db: -5 }, b"WP2Z");
        assert_eq!(b.stage, Ft8Stage::Send73);
        let qso = b.pending_log.take().expect("B should log QSO on RR73");
        assert_ne!(&qso.peer_grid, b"RR73");
        assert_eq!(&qso.peer_grid, b"CM87");
    }

    #[test]
    fn hound_auto_qsy_compound_fox_and_dxpedition_0_1_qso() {
        let mut h = Ft8State::new();
        h.set_activity(Ft8Activity::Hound);
        assert!(h.tx_audio_hz >= HOUND_MIN_CALL_HZ);
        h.tx_audio_hz = 1_850;
        h.hound_call_hz = 1_850;

        // 1. Even slot 100: Fox calls CQ with compound callsign (i3=4) at 450 Hz
        let p_cq = pack_qso(b"CQ", b"KH1/KH7Z", b"").unwrap();
        h.on_rx_slot(Decoded { payload: p_cq, audio_hz: 450, dt_ds: 0, snr_db: -10 }, b"NQ6N", 100);
        assert_eq!(h.rows[0].text_bytes(), b"CQ KH1/KH7Z");
        assert_eq!(h.rows[0].peer_bytes(), b"KH1/KH7Z");

        // 2. Hound clicks Fox -> answers in odd slot 101 at 1850 Hz (> 1000 Hz) using 22-bit hash!
        assert!(h.answer_row(0));
        assert_eq!(h.tx_parity, 1);
        assert_eq!(h.tx_audio_hz, 1_850);
        h.on_clock(101 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(h.pending_tx.take().is_some());
        assert_eq!(h.last_tx_bytes(), b"<KH1/KH7Z> NQ6N EN51");

        // 3. Even slot 102: Fox replies via compound 0.1 DXpedition message at 520 Hz (< 1000 Hz)!
        let p_fox = pack_dxpedition(b"K1ABC", b"NQ6N", b"KH1/KH7Z", -12).unwrap();
        h.on_rx_slot(Decoded { payload: p_fox, audio_hz: 520, dt_ds: 0, snr_db: -9 }, b"NQ6N", 102);
        assert_eq!(h.rows[0].text_bytes(), b"K1ABC RR73; NQ6N <KH1/KH7Z> -12");
        assert_eq!(h.stage, Ft8Stage::RReport);
        assert!(h.hound_qsy_active, "Hound must auto-QSY down onto Fox's <1000 Hz offset");
        assert_eq!(h.tx_audio_hz, 520);

        // 4. Odd slot 103: Hound sends R-09 on Fox's 520 Hz offset
        h.on_clock(103 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(h.pending_tx.take().is_some());
        assert_eq!(h.last_tx_bytes(), b"<KH1/KH7Z> NQ6N R-09");

        // 5. Even slot 104: Fox sends RR73 to NQ6N in slot 1 of a 0.1 DXpedition message!
        let p_rr73 = pack_dxpedition(b"NQ6N", b"W9XYZ", b"KH1/KH7Z", -4).unwrap();
        h.on_rx_slot(Decoded { payload: p_rr73, audio_hz: 520, dt_ds: 0, snr_db: -8 }, b"NQ6N", 104);
        assert_eq!(h.stage, Ft8Stage::Idle, "Hound must NOT send 73 back to Fox");
        assert!(!h.hound_qsy_active);
        assert_eq!(h.tx_audio_hz, 1_850, "Hound must restore calling offset >= 1000 Hz");
        let qso = h.pending_log.take().expect("Hound must log QSO on Fox RR73");
        assert_eq!(&qso.peer[..qso.peer_len as usize], b"KH1/KH7Z");
        assert_eq!(qso.tx_snr_db, -12);
    }

    #[test]
    fn field_day_and_rtty_roundup_contest_sequencers() {
        // ARRL Field Day
        let mut fd = Ft8State::new();
        fd.set_activity(Ft8Activity::FieldDay);
        fd.set_field_day(2, 0, find_arrl_section(b"IL").unwrap()); // 2A IL
        fd.start_cq(100);
        fd.on_clock(101 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(fd.pending_tx.take().is_some());
        assert_eq!(fd.last_tx_bytes(), b"CQ FD NQ6N EN51");

        let wi = find_arrl_section(b"WI").unwrap();
        let p_call = pack_field_day(b"NQ6N", b"W9XYZ", false, 3, 0, wi).unwrap();
        fd.on_rx_slot(Decoded { payload: p_call, audio_hz: 1100, dt_ds: 0, snr_db: -5 }, b"NQ6N", 102);
        assert_eq!(fd.stage, Ft8Stage::RReport);
        fd.on_clock(103 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(fd.pending_tx.take().is_some());
        assert_eq!(fd.last_tx_bytes(), b"W9XYZ NQ6N R 2A IL");

        // ARRL RTTY Roundup
        let mut ru = Ft8State::new();
        assert_eq!(ru.dial(), 2_807_400);
        ru.set_activity(Ft8Activity::RttyRu);
        assert_eq!(ru.dial(), 2_808_000, "RTTY RU switches 10m to 28.080 MHz");
        ru.ru_dial_off_khz = 4;
        assert_eq!(ru.dial(), 2_808_400, "RTTY RU +4 kHz -> 28.084 MHz");
        ru.set_rtty_ru(find_state_province(b"IL").unwrap(), 1);
        ru.start_cq(200);
        ru.on_clock(201 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(ru.pending_tx.take().is_some());
        assert_eq!(ru.last_tx_bytes(), b"CQ RU NQ6N EN51");

        let p_ru = pack_rtty_ru(false, b"NQ6N", b"K1ABC", false, 9, Some(find_state_province(b"CT").unwrap()), 0).unwrap();
        ru.on_rx_slot(Decoded { payload: p_ru, audio_hz: 1300, dt_ds: 0, snr_db: -3 }, b"NQ6N", 202);
        assert_eq!(ru.stage, Ft8Stage::RReport);
        assert_eq!(ru.peer_exch_bytes(), b"CT", "RTTY RU captures peer state exchange");
        ru.on_clock(203 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(ru.pending_tx.take().is_some());
        assert_eq!(ru.last_tx_bytes(), b"K1ABC NQ6N R 599 IL");

        // NA VHF grid-only exchange (with valid grid -> R EN51, and indoor no-grid fallback -> SNR report)
        let mut vhf = Ft8State::new();
        vhf.set_activity(Ft8Activity::NaVhf);
        vhf.start_cq(300);
        vhf.on_clock(301 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(vhf.pending_tx.take().is_some());
        assert_eq!(vhf.last_tx_bytes(), b"CQ TEST NQ6N EN51");
        let p_v = pack_standard(b"NQ6N", b"K9AN", b"EN50").unwrap();
        vhf.on_rx_slot(Decoded { payload: p_v, audio_hz: 1000, dt_ds: 0, snr_db: -6 }, b"NQ6N", 302);
        assert_eq!(vhf.stage, Ft8Stage::RReport);
        assert_eq!(vhf.peer_exch_bytes(), b"EN50");
        vhf.on_clock(303 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert!(vhf.pending_tx.take().is_some());
        assert_eq!(vhf.last_tx_bytes(), b"K9AN NQ6N R EN51");

        // Indoor no-grid NA VHF fallback: never deadlocks when my_grid == "----"
        let mut vhf_ng = Ft8State::new();
        vhf_ng.set_activity(Ft8Activity::NaVhf);
        vhf_ng.start_cq(400);
        let p_ng = pack_standard(b"NQ6N", b"W6TST", b"").unwrap();
        vhf_ng.on_rx_slot(Decoded { payload: p_ng, audio_hz: 900, dt_ds: 0, snr_db: -10 }, b"NQ6N", 402);
        assert_eq!(vhf_ng.stage, Ft8Stage::Report);
        vhf_ng.on_clock(403 * 15, 0, true, false, true, 0, b"NQ6N", b"----");
        assert!(vhf_ng.pending_tx.take().is_some());
        assert_eq!(vhf_ng.last_tx_bytes(), b"W6TST NQ6N -10");
    }

    #[test]
    fn slot_rollover_never_inverts_tx_parity() {
        let mut s = Ft8State::new();
        s.start_cq(100);
        assert_eq!(s.tx_parity, 1);
        s.on_clock(100 * 15 + 13, 500, true, false, true, 0, b"NQ6N", b"EN51");
        assert_eq!(s.finish_sent_slot, 100);
        s.on_clock(101 * 15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        assert_eq!(s.last_slot, 101);
        let p = pack_standard(b"NQ6N", b"K1ABC", b"FN42").unwrap();
        s.on_rx(Decoded { payload: p, audio_hz: 1100, dt_ds: 0, snr_db: -12 }, b"NQ6N");
        assert_eq!(s.stage, Ft8Stage::Report);
        assert_eq!(s.tx_parity, 1);
    }

    #[test]
    fn browser_injected_payload_advances_qso_and_deduplicates() {
        let mut s = Ft8State::new();
        s.start_cq(100);
        let p1 = pack_standard(b"NQ6N", b"KP4RGC", b"FK68").unwrap();
        let (idx1, new1) = s.on_rx_slot(Decoded { payload: p1, audio_hz: 1200, dt_ds: 0, snr_db: -19 }, b"NQ6N", 100);
        assert!(new1 && idx1 == 0);
        assert_eq!(s.stage, Ft8Stage::Report);
        assert_eq!(s.tx_parity, 1);
        let (_, new_dup) = s.on_rx_slot(Decoded { payload: p1, audio_hz: 1200, dt_ds: 0, snr_db: -19 }, b"NQ6N", 100);
        assert!(!new_dup);
        assert_eq!(s.row_count, 1);
        let p2 = pack_standard(b"NQ6N", b"KP4RGC", b"R-17").unwrap();
        let (_, new2) = s.on_rx_slot(Decoded { payload: p2, audio_hz: 1200, dt_ds: 0, snr_db: -20 }, b"NQ6N", 102);
        assert!(new2);
        assert_eq!(s.stage, Ft8Stage::Rr73);
        let qso = s.pending_log.take().expect("browser-injected R-report should log QSO");
        assert_eq!(&qso.peer[..qso.peer_len as usize], b"KP4RGC");
        assert_eq!(&qso.peer_grid, b"FK68");
    }

    #[test]
    fn call_aborts_when_peer_answers_other_except_hound() {
        let mut s = Ft8State::new();
        let p_cq = pack_standard(b"CQ", b"W5RBD", b"EL16").unwrap();
        s.on_rx_slot(Decoded { payload: p_cq, audio_hz: 1550, dt_ds: 0, snr_db: -14 }, b"NQ6N", 100);
        assert!(s.answer_row(0));
        assert_eq!(s.stage, Ft8Stage::Call);
        // Peer finishes someone else's QSO (RR73) -> do NOT abort yet
        let p_rr73 = pack_standard(b"EA7UW", b"W5RBD", b"RR73").unwrap();
        s.on_rx_slot(Decoded { payload: p_rr73, audio_hz: 1550, dt_ds: 0, snr_db: -14 }, b"NQ6N", 102);
        assert_eq!(s.stage, Ft8Stage::Call);
        // Peer starts working another station (-13) -> immediately abort Call -> Idle!
        let p_other = pack_standard(b"W4BRY", b"W5RBD", b"-13").unwrap();
        s.on_rx_slot(Decoded { payload: p_other, audio_hz: 1550, dt_ds: 0, snr_db: -14 }, b"NQ6N", 104);
        assert_eq!(s.stage, Ft8Stage::Idle);

        // In Hound mode, Fox answering another Hound must NOT abort our call in the pileup!
        let mut h = Ft8State::new();
        h.set_activity(Ft8Activity::Hound);
        let p_fox_cq = pack_qso(b"CQ", b"KH1/KH7Z", b"").unwrap();
        h.on_rx_slot(Decoded { payload: p_fox_cq, audio_hz: 500, dt_ds: 0, snr_db: -10 }, b"NQ6N", 200);
        assert!(h.answer_row(0));
        assert_eq!(h.stage, Ft8Stage::Call);
        let p_fox_other = pack_dxpedition(b"K1ABC", b"W9XYZ", b"KH1/KH7Z", -8).unwrap();
        h.on_rx_slot(Decoded { payload: p_fox_other, audio_hz: 500, dt_ds: 0, snr_db: -10 }, b"NQ6N", 202);
        assert_eq!(h.stage, Ft8Stage::Call);
    }

    #[test]
    fn full_two_station_js8call_v2_qso_sequencer() {
        let mut a = Ft8State::new();
        let mut b = Ft8State::new();
        a.js8_mode = true;
        b.js8_mode = true;
        a.on_clock(14, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(14, 0, true, false, true, 0, b"W1AW", b"FN31");
        a.start_cq(0);

        // Slot 1: A transmits authentic JS8Call v2 CQ Heartbeat (`000`)
        a.on_clock(15, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(15, 0, true, false, true, 0, b"W1AW", b"FN31");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"NQ6N: @ALLCALL CQ EN51");
        let p_cq = pack_js8_heartbeat(b"NQ6N", Some(b"EN51"), true, 7, JS8_FLAG_FIRST | JS8_FLAG_LAST).unwrap();
        b.on_clock(28, 500, true, false, true, 0, b"W1AW", b"FN31");
        let (idx, is_new) = b.on_rx_slot(Decoded { payload: p_cq, audio_hz: 1200, dt_ds: 0, snr_db: -8 }, b"W1AW", 1);
        assert!(is_new && idx == 0);
        assert_eq!(b.rows[0].text_bytes(), b"NQ6N: @ALLCALL CQ EN51");
        assert_eq!(b.rows[0].peer_bytes(), b"NQ6N");
        assert_eq!(&b.rows[0].peer_grid, b"EN51");
        assert!(b.rows[0].is_cq);

        // B answers A -> transmits `W1AW: NQ6N SNR?`
        assert!(b.answer_row(0));
        assert_eq!(b.stage, Ft8Stage::Call);
        a.on_clock(30, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(30, 0, true, false, true, 0, b"W1AW", b"FN31");
        assert!(b.pending_tx.take().is_some());
        assert_eq!(b.last_tx_bytes(), b"W1AW: NQ6N SNR?");
        let p_q = pack_js8_directed(b"W1AW", b"NQ6N", JS8_CMD_SNR_QUERY, None, JS8_FLAG_FIRST | JS8_FLAG_LAST).unwrap();
        a.on_clock(43, 500, true, false, true, 0, b"NQ6N", b"EN51");
        a.on_rx_slot(Decoded { payload: p_q, audio_hz: 1200, dt_ds: 0, snr_db: -6 }, b"NQ6N", 2);
        assert_eq!(a.stage, Ft8Stage::Report);

        // A sends `NQ6N: W1AW SNR -06`
        a.on_clock(45, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(45, 0, true, false, true, 0, b"W1AW", b"FN31");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"NQ6N: W1AW SNR -06");
        let p_r1 = pack_js8_directed(b"NQ6N", b"W1AW", JS8_CMD_SNR, Some(-6), JS8_FLAG_FIRST | JS8_FLAG_LAST).unwrap();
        b.on_clock(58, 500, true, false, true, 0, b"W1AW", b"FN31");
        b.on_rx_slot(Decoded { payload: p_r1, audio_hz: 1200, dt_ds: 0, snr_db: -9 }, b"W1AW", 3);
        assert_eq!(b.stage, Ft8Stage::RReport);

        // B sends `W1AW: NQ6N SNR -09`
        a.on_clock(60, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(60, 0, true, false, true, 0, b"W1AW", b"FN31");
        assert!(b.pending_tx.take().is_some());
        assert_eq!(b.last_tx_bytes(), b"W1AW: NQ6N SNR -09");
        let p_r2 = pack_js8_directed(b"W1AW", b"NQ6N", JS8_CMD_SNR, Some(-9), JS8_FLAG_FIRST | JS8_FLAG_LAST).unwrap();
        a.on_clock(73, 500, true, false, true, 0, b"NQ6N", b"EN51");
        a.on_rx_slot(Decoded { payload: p_r2, audio_hz: 1200, dt_ds: 0, snr_db: -7 }, b"NQ6N", 4);
        assert_eq!(a.stage, Ft8Stage::Rr73);
        let qso_a = a.pending_log.take().expect("A should log JS8Call QSO on SNR reply");
        assert_eq!(&qso_a.peer[..qso_a.peer_len as usize], b"W1AW");

        // A sends `NQ6N: W1AW 73`, B logs QSO with A's grid `EN51`!
        a.on_clock(75, 0, true, false, true, 0, b"NQ6N", b"EN51");
        b.on_clock(75, 0, true, false, true, 0, b"W1AW", b"FN31");
        assert!(a.pending_tx.take().is_some());
        assert_eq!(a.last_tx_bytes(), b"NQ6N: W1AW 73");
        a.on_tx_done(true);
        assert_eq!(a.stage, Ft8Stage::Idle);
        let p_73 = pack_js8_directed(b"NQ6N", b"W1AW", JS8_CMD_73, None, JS8_FLAG_FIRST | JS8_FLAG_LAST).unwrap();
        b.on_clock(88, 500, true, false, true, 0, b"W1AW", b"FN31");
        b.on_rx_slot(Decoded { payload: p_73, audio_hz: 1200, dt_ds: 0, snr_db: -5 }, b"W1AW", 5);
        assert_eq!(b.stage, Ft8Stage::Idle);
        let qso_b = b.pending_log.take().expect("B should log JS8Call QSO on 73");
        assert_eq!(&qso_b.peer[..qso_b.peer_len as usize], b"NQ6N");
        assert_eq!(&qso_b.peer_grid, b"EN51");
        assert_eq!(qso_b.tx_snr_db, -6);
    }
}
