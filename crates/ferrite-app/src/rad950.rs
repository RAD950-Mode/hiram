//! RAD950 10 m weak-signal runtime host attached to [`App`] (analogous to [`crate::sat`]).
//!
//! Keeps [`App`]'s RAM footprint small (`8` bytes for `Option<&'static mut Rad950Host>`) while owning
//! the [`ferrite_core::rad950::Engine`], station profile, GPS UTC discipline state, and TX staging.

use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::msg::RadioCmd;
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::urad950::frame::encode_grid4;
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::urad950::{Callsign, Decoded, Frame, SoftCandidate, GRID_UNKNOWN};
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::{Config, CoopRxReport, Engine, OpMode, QsoRecord, SlotPlan};

/// Validate a 4-character Maidenhead grid square (`A-R`, `A-R`, `0-9`, `0-9`).
pub fn valid_grid4(g: &[u8; 4]) -> bool {
    (b'A'..=b'R').contains(&g[0].to_ascii_uppercase())
        && (b'A'..=b'R').contains(&g[1].to_ascii_uppercase())
        && g[2].is_ascii_digit()
        && g[3].is_ascii_digit()
}

/// Validate a standard amateur radio base callsign (3–6 ASCII alphanumeric chars with at least one digit).
pub fn valid_callsign(s: &[u8]) -> bool {
    #[cfg(feature = "hiram-exp")]
    {
        Callsign::encode(s).is_ok()
    }
    #[cfg(not(feature = "hiram-exp"))]
    {
        (3..=6).contains(&s.len())
            && s.iter().all(|b| b.is_ascii_alphanumeric())
            && s.iter().any(|b| b.is_ascii_digit())
            && s.iter().any(|b| b.is_ascii_alphabetic())
    }
}

/// Nominal HF USB dial windows for RAD950 (10m, 12m, 15m, 17m TX+RX; 20m & 40m RX-only on RT-950 Pro).
/// Index `0` stays `28.078 MHz` so existing `RAD950_CFG` flash records remain backward-compatible.
pub const RAD950_DIALS: [Freq10; 12] = [
    2_807_800, // 10m: 28.078 MHz (+4 kHz above FT8 28.074)
    2_808_200, // 10m: 28.082 MHz
    2_812_000, // 10m: 28.120 MHz
    2_818_000, // 10m: 28.180 MHz
    2_491_900, // 12m: 24.919 MHz (+4 kHz above FT8 24.915)
    2_492_300, // 12m: 24.923 MHz
    2_107_800, // 15m: 21.078 MHz (+4 kHz above FT8 21.074)
    2_108_200, // 15m: 21.082 MHz
    1_810_400, // 17m: 18.104 MHz (+4 kHz above FT8 18.100)
    1_810_800, // 17m: 18.108 MHz
    1_408_400, // 20m: 14.084 MHz (RX-only on RT-950 Pro)
      708_400, // 40m:  7.084 MHz (RX-only on RT-950 Pro)
];

/// Built-in VHF/UHF/10m Scatter calling USB dial frequencies (`10 Hz` units).
/// `>= 30 MHz` uses Dual-BK4829 Internal BFO (works on BOTH patched and unpatched radios!).
pub const SCATTER_DIALS: [Freq10; 7] = [
     5_026_000, // 6m:    50.260 MHz (NA MSK144 / ISCAT calling)
     5_028_000, // 6m:    50.280 MHz (alt 6m MS calling)
    14_415_000, // 2m:   144.150 MHz (NA MSK144 / ISCAT calling)
    14_436_000, // 2m:   144.360 MHz (EU MSK144 calling)
    22_215_000, // 1.25m: 222.150 MHz (222 MHz MS)
    43_215_000, // 70cm: 432.150 MHz (70cm MS / rain / tropo / JT4G)
     2_819_500, // 10m:   28.195 MHz (10m HF scatter / ISCAT / MSK144)
];

/// Short labels for the 7 Scatter submodes (`scatter_sub = 0..7`).
pub const SCATTER_SUB_NAMES: [&[u8]; 7] = [
    b"MSK144",
    b"ISCAT-A",
    b"ISCAT-B",
    b"JT4G",
    b"JT4F",
    b"JT4A",
    b"HSCW",
];

/// True if the RT-950 Pro hardware is permitted to transmit on this dial (17m–10m only; 20m/40m are RX-only).
pub const fn is_tx_allowed_dial(dial: Freq10) -> bool {
    dial >= 1_800_000
}

/// Short amateur band label for a dial frequency (`160m`..`10m`, `6m`, `2m`, `1.25m`, `70cm`).
#[inline(never)]
pub fn band_label(dial: Freq10) -> &'static str {
    const BANDS: [(u32, &str); 13] = [
        (250_000, "160m"),
        (500_000, "80m"),
        (650_000, "60m"),
        (900_000, "40m"),
        (1_200_000, "30m"),
        (1_600_000, "20m"),
        (2_000_000, "17m"),
        (2_300_000, "15m"),
        (2_650_000, "12m"),
        (3_000_000, "10m"),
        (6_400_000, "6m"),
        (20_000_000, "2m"),
        (30_000_000, "1.25m"),
    ];
    for &(lim, lbl) in &BANDS {
        if dial < lim {
            return lbl;
        }
    }
    "70cm"
}

/// Maximum GPS UTC uncertainty (ms) permitted to transmit on a 10 s slot edge (`docs/rad950-firmware-feature.md` §3).
pub const MAX_TX_UNCERT_MS: u16 = 150;

/// Scrolling horizontal panafall dimensions (`112` time slices x `24` frequency bins = `224 x 48 px` at 2x2 px/cell).
/// At 5 slices/s (`200 ms`), the strip holds `22.4 s` (~2.2 RAD950 slots) scrolling right-to-left.
pub const WF_COLS: usize = 48;
pub const WF_ROWS: usize = 24;
pub const WF_COL_BYTES: usize = WF_ROWS / 2; // 12 bytes (two 4-bit bins per byte)

/// Compact right-to-left scrolling waterfall ring (`1,378` bytes, zero heap allocation).
pub struct Rad950Waterfall {
    cols: [[u8; WF_COL_BYTES]; WF_COLS],
    slot_marks: [u8; WF_COLS / 8],
    tx_marks: [u8; WF_COLS / 8],
    head: u8,
    pub seq: u32,
}

impl Default for Rad950Waterfall {
    fn default() -> Self {
        Self::new()
    }
}

impl Rad950Waterfall {
    pub const fn new() -> Self {
        Self {
            cols: [[0; WF_COL_BYTES]; WF_COLS],
            slot_marks: [0; WF_COLS / 8],
            tx_marks: [0; WF_COLS / 8],
            head: 0,
            seq: 0,
        }
    }

    pub fn clear(&mut self) {
        self.cols = [[0; WF_COL_BYTES]; WF_COLS];
        self.slot_marks = [0; WF_COLS / 8];
        self.tx_marks = [0; WF_COLS / 8];
        self.head = 0;
        self.seq = self.seq.wrapping_add(1);
    }

    /// Append the newest 24-bin spectrum slice at the right edge (scrolling older columns left).
    pub fn push(&mut self, col: [u8; WF_COL_BYTES], slot_edge: bool, is_tx: bool) {
        let idx = self.head as usize;
        self.cols[idx] = col;
        let byte = idx >> 3;
        let bit = 1u8 << (idx & 7);
        if slot_edge {
            self.slot_marks[byte] |= bit;
        } else {
            self.slot_marks[byte] &= !bit;
        }
        if is_tx {
            self.tx_marks[byte] |= bit;
        } else {
            self.tx_marks[byte] &= !bit;
        }
        self.head = if idx + 1 == WF_COLS { 0 } else { (idx + 1) as u8 };
        self.seq = self.seq.wrapping_add(1);
    }

    /// 4-bit intensity (`0..=15`) at screen column `x_col` (`0` = oldest/left, `WF_COLS - 1` = newest/right)
    /// and frequency bin `row` (`0` = lowest ~586 Hz, `WF_ROWS - 1` = highest ~2,344 Hz).
    #[inline]
    pub fn level(&self, x_col: usize, row: usize) -> u8 {
        let idx = (self.head as usize + x_col) % WF_COLS;
        let b = self.cols[idx][row >> 1];
        if (row & 1) == 0 { b & 0x0F } else { b >> 4 }
    }

    /// True if column `x_col` (`0` = left, `WF_COLS - 1` = right) marks a 10 s UTC slot boundary.
    #[inline]
    pub fn is_slot_mark(&self, x_col: usize) -> bool {
        let idx = (self.head as usize + x_col) % WF_COLS;
        (self.slot_marks[idx >> 3] & (1u8 << (idx & 7))) != 0
    }

    /// True if column `x_col` was recorded while transmitting (rendered in warm red TX palette).
    #[inline]
    pub fn is_tx_col(&self, x_col: usize) -> bool {
        let idx = (self.head as usize + x_col) % WF_COLS;
        (self.tx_marks[idx >> 3] & (1u8 << (idx & 7))) != 0
    }
}

/// Build a 24-bin packed 4-bit waterfall column for our own transmitted 4-FSK tone at `subchannel_hz + tone * 50`.
pub fn tx_wf_col(subchannel_hz: u16, tone: u8) -> [u8; WF_COL_BYTES] {
    let mut col = [0u8; WF_COL_BYTES];
    let f_hz = (subchannel_hz as i32) + (tone as i32 & 3) * 50;
    // Map `586..2344 Hz` (1,758 Hz span) across `0..24` rows.
    let pos_x16 = ((f_hz - 586).clamp(0, 1757) * (WF_ROWS as i32 * 16)) / 1758;
    let center = (pos_x16 >> 4).clamp(0, WF_ROWS as i32 - 1) as usize;
    let frac = (pos_x16 & 15) as usize;
    let mut set = |r: usize, v: u8| {
        if r < WF_ROWS {
            let cur = if (r & 1) == 0 { col[r >> 1] & 0x0F } else { col[r >> 1] >> 4 };
            let nv = cur.max(v & 0x0F);
            if (r & 1) == 0 {
                col[r >> 1] = (col[r >> 1] & 0xF0) | nv;
            } else {
                col[r >> 1] = (col[r >> 1] & 0x0F) | (nv << 4);
            }
        }
    };
    set(center, 15);
    if frac >= 8 && center + 1 < WF_ROWS {
        set(center + 1, 9);
    } else if frac < 8 && center > 0 {
        set(center - 1, 9);
    }
    col
}

/// Cooperative RX mode under RAD950 Setup (`docs/rad950-cooperative-reception.md`).
/// Pilot exposes `Off` and `Capture`; future live cooperation will add `Lead` and `Help`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CoopRxMode {
    Off = 0,
    Capture = 1,
}

impl CoopRxMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Capture,
            _ => Self::Off,
        }
    }
}

/// Transport link for Cooperative RX team data sharing (independent of radio role).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CoopLink {
    Usb = 0,
    Bluetooth = 1,
}

impl CoopLink {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Bluetooth,
            _ => Self::Usb,
        }
    }
}

/// Effective grid source displayed in the RAD950 header and saved with contacts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridSource {
    Gps,
    Manual,
    Unset,
}

/// Compact contact record shared between `Rad950Host`, UI Log/Stats/Grids screens, and flash storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedContact {
    pub utc_sec: u32,
    pub dial_hz10: Freq10,
    pub peer_id: [u8; 16],
    pub my_id: [u8; 16],
    pub peer_grid: [u8; 4],
    pub my_grid: [u8; 4],
    pub rx_snr_db: i8,
    pub tx_snr_db: i8,
    pub my_grid_src: GridSource,
    pub slot: u32,
    pub seq: u32,
}

impl SavedContact {
    pub const EMPTY: Self = Self {
        utc_sec: 0,
        dial_hz10: 0,
        peer_id: [0; 16],
        my_id: [0; 16],
        peer_grid: *b"----",
        my_grid: *b"----",
        rx_snr_db: 0,
        tx_snr_db: 0,
        my_grid_src: GridSource::Unset,
        slot: 0,
        seq: 0,
    };

    pub fn peer_bytes(&self) -> &[u8] {
        let n = self.peer_id.iter().position(|&b| b == 0).unwrap_or(self.peer_id.len());
        &self.peer_id[..n]
    }

    pub fn my_bytes(&self) -> &[u8] {
        let n = self.my_id.iter().position(|&b| b == 0).unwrap_or(self.my_id.len());
        &self.my_id[..n]
    }
}

/// Aggregated contact statistics (`All saved` or `Today (UTC)`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SavedStats {
    pub contacts: u16,
    pub unique_stations: u16,
    pub unique_grids: u16,
    pub best_rx_snr: i8,
    pub best_tx_snr: i8,
    pub has_snr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved(u32),
    Duplicate,
    LogFull,
    Error,
}

/// Award classification for a Maidenhead 4-char grid relative to the saved log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridAward {
    /// Grid has already been worked on this band (or grid is unknown).
    None,
    /// Grid was worked on another band, but is new on the current band.
    NewBandGrid,
    /// Grid has never been worked on any band.
    NewGrid,
}

/// Call-list badge status for a heard peer relative to the saved log on the active band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerCallStatus {
    /// True if a QSO with this station is already saved on the current band (or this session).
    pub worked: bool,
    /// New-grid / new-band-grid status (for unworked stations: what working them yields;
    /// for worked stations: whether working them yielded a new grid or new band grid).
    pub award: GridAward,
}

/// Band identifier in meters (`160, 80, 60, 40, 30, 20, 17, 15, 12, 10, 6, 2, 70`) for a RAD950/FT8 USB dial.
pub const fn dial_band_m(dial_hz10: Freq10) -> u8 {
    if dial_hz10 >= 30_000_000 {
        70
    } else if dial_hz10 >= 10_000_000 {
        2
    } else if dial_hz10 >= 4_000_000 {
        6
    } else if dial_hz10 >= 2_800_000 {
        10
    } else if dial_hz10 >= 2_400_000 {
        12
    } else if dial_hz10 >= 2_100_000 {
        15
    } else if dial_hz10 >= 1_800_000 {
        17
    } else if dial_hz10 >= 1_400_000 {
        20
    } else if dial_hz10 >= 1_000_000 {
        30
    } else if dial_hz10 >= 650_000 {
        40
    } else if dial_hz10 >= 500_000 {
        60
    } else if dial_hz10 >= 250_000 {
        80
    } else {
        160
    }
}

/// Parse a 4-char Maidenhead grid into `(field_idx 0..324, square_idx 0..100)`.
pub fn grid4_to_field_square(g: &[u8; 4]) -> Option<(u16, u8)> {
    let lf = g[0].to_ascii_uppercase();
    let bf = g[1].to_ascii_uppercase();
    if !(b'A'..=b'R').contains(&lf) || !(b'A'..=b'R').contains(&bf) {
        return None;
    }
    if !g[2].is_ascii_digit() || !g[3].is_ascii_digit() {
        return None;
    }
    let lon_f = (lf - b'A') as u16;
    let lat_f = (bf - b'A') as u16;
    let lon_s = g[2] - b'0';
    let lat_s = g[3] - b'0';
    Some((lon_f * 18 + lat_f, lon_s * 10 + lat_s))
}

/// Format a Maidenhead field index (`0..324`) as `[lon_letter, lat_letter]`.
pub fn field_letters(field_idx: u16) -> [u8; 2] {
    let lon_f = (field_idx / 18).min(17) as u8;
    let lat_f = (field_idx % 18) as u8;
    [b'A' + lon_f, b'A' + lat_f]
}

/// Storage backend trait for RAD950 Log, Stats, and Worked Grids (implemented by flash journal or RAM store).
pub trait Rad950Store {
    fn count(&self) -> u16;
    fn is_full(&self) -> bool;
    fn field_mask(&self) -> &[u32; 11];
    fn read_newest(&self, skip: u16, grid_filter: Option<[u8; 4]>, out: &mut [Option<SavedContact>]) -> usize;
    fn stats(&self, today_utc_day: Option<u32>) -> SavedStats;
    fn field_squares(&self, field_idx: u16) -> [u16; 100];
    fn save_contact(&mut self, c: &SavedContact) -> SaveOutcome;
}

/// In-RAM recent-contact mirror capacity (the durable 64 KiB SPI flash journal holds the full log).
pub const MEM_LOG_CAP: usize = 8;
/// Durable 64 KiB SPI flash journal capacity (`16 sectors x 63 records = 1,008 contacts`).
pub const FLASH_LOG_CAP: u16 = 1_008;

/// Compact in-memory store (recent-contact RAM cache in front of the 1,008-contact SPI flash journal).
pub struct MemRad950Store {
    rows: [SavedContact; MEM_LOG_CAP],
    len: u16,
    total_count: u16,
    cap: u16,
    field_mask: [u32; 11],
    journal_best_rx: i8,
    journal_best_tx: i8,
    journal_has_snr: bool,
}

impl Default for MemRad950Store {
    fn default() -> Self {
        Self::new()
    }
}

impl MemRad950Store {
    pub const fn new() -> Self {
        Self {
            rows: [SavedContact::EMPTY; MEM_LOG_CAP],
            len: 0,
            total_count: 0,
            cap: FLASH_LOG_CAP,
            field_mask: [0; 11],
            journal_best_rx: i8::MIN,
            journal_best_tx: i8::MIN,
            journal_has_snr: false,
        }
    }

    pub fn set_capacity(&mut self, cap: u16) {
        self.cap = cap;
    }

    /// Synchronize the true SPI flash journal count, full worked-field bitmask, and all-time best SNRs on mount.
    pub fn sync_from_journal(
        &mut self,
        total_count: u16,
        field_mask: [u32; 11],
        best_rx: i8,
        best_tx: i8,
        has_snr: bool,
    ) {
        self.total_count = total_count.max(self.len);
        self.field_mask = field_mask;
        self.journal_best_rx = best_rx;
        self.journal_best_tx = best_tx;
        self.journal_has_snr = has_snr;
    }

    /// Number of recent contacts cached in RAM for on-radio Log browsing.
    pub fn cached_len(&self) -> u16 {
        self.len
    }

    /// Classify a heard peer's worked status and New Grid / New Band Grid award against the saved log.
    pub fn classify_peer(&self, call: &[u8], grid: [u8; 4], dial_hz10: Freq10, session_logged: bool) -> PeerCallStatus {
        let cur_band = dial_band_m(dial_hz10);
        let valid_grid = grid4_to_field_square(&grid).is_some();
        let mut worked = session_logged;
        let mut grid_any_count = 0u16;
        let mut grid_band_count = 0u16;
        let mut peer_in_grid_any = false;
        let mut peer_in_grid_band = false;

        for c in self.rows.iter().take(self.len as usize) {
            let same_band = dial_band_m(c.dial_hz10) == cur_band;
            let same_call = c.peer_bytes().eq_ignore_ascii_case(call);
            if same_call && same_band {
                worked = true;
            }
            if valid_grid && c.peer_grid.eq_ignore_ascii_case(&grid) {
                grid_any_count += 1;
                if same_call {
                    peer_in_grid_any = true;
                }
                if same_band {
                    grid_band_count += 1;
                    if same_call {
                        peer_in_grid_band = true;
                    }
                }
            }
        }

        let award = if !valid_grid {
            GridAward::None
        } else if !worked {
            if grid_any_count == 0 {
                GridAward::NewGrid
            } else if grid_band_count == 0 {
                GridAward::NewBandGrid
            } else {
                GridAward::None
            }
        } else if peer_in_grid_any && grid_any_count == 1 {
            // This QSO is the sole (first) contact in this grid all-time!
            GridAward::NewGrid
        } else if peer_in_grid_band && grid_band_count == 1 {
            // This QSO is the sole (first) contact in this grid on this band!
            GridAward::NewBandGrid
        } else {
            GridAward::None
        };
        PeerCallStatus { worked, award }
    }

    /// Worked Maidenhead field bitmask (`324` bits) filtered by `band_m` (`None` = all bands, `Some(10|12|15|17)`).
    pub fn field_mask_for_band(&self, band_m: Option<u8>) -> [u32; 11] {
        let Some(bm) = band_m else {
            return self.field_mask;
        };
        let mut mask = [0u32; 11];
        for c in self.rows.iter().take(self.len as usize) {
            if dial_band_m(c.dial_hz10) == bm {
                if let Some((fi, _)) = grid4_to_field_square(&c.peer_grid) {
                    let i = fi as usize;
                    if i < 324 {
                        mask[i / 32] |= 1u32 << (i % 32);
                    }
                }
            }
        }
        mask
    }

    /// Per-square worked counts (`0..100`) inside `field_idx`, filtered by `band_m` (`None` = all bands).
    pub fn field_squares_for_band(&self, field_idx: u16, band_m: Option<u8>) -> [u16; 100] {
        let mut out = [0u16; 100];
        for c in self.rows.iter().take(self.len as usize) {
            if let Some(bm) = band_m {
                if dial_band_m(c.dial_hz10) != bm {
                    continue;
                }
            }
            if let Some((fi, si)) = grid4_to_field_square(&c.peer_grid) {
                if fi == field_idx && (si as usize) < 100 {
                    out[si as usize] = out[si as usize].saturating_add(1);
                }
            }
        }
        out
    }
}

impl Rad950Store for MemRad950Store {
    fn count(&self) -> u16 {
        self.total_count
    }

    fn is_full(&self) -> bool {
        self.total_count >= self.cap
    }

    fn field_mask(&self) -> &[u32; 11] {
        &self.field_mask
    }

    fn read_newest(&self, skip: u16, grid_filter: Option<[u8; 4]>, out: &mut [Option<SavedContact>]) -> usize {
        for slot in out.iter_mut() {
            *slot = None;
        }
        let mut skipped = 0u16;
        let mut written = 0usize;
        for idx in (0..self.len as usize).rev() {
            if written >= out.len() {
                break;
            }
            let c = self.rows[idx];
            if let Some(gf) = grid_filter {
                if !c.peer_grid.eq_ignore_ascii_case(&gf) {
                    continue;
                }
            }
            if skipped < skip {
                skipped += 1;
                continue;
            }
            out[written] = Some(c);
            written += 1;
        }
        written
    }

    fn stats(&self, today_utc_day: Option<u32>) -> SavedStats {
        let mut st = SavedStats { best_rx_snr: i8::MIN, best_tx_snr: i8::MIN, ..SavedStats::default() };
        for i in 0..self.len as usize {
            let c = self.rows[i];
            if let Some(day) = today_utc_day {
                if c.utc_sec / 86_400 != day {
                    continue;
                }
            }
            st.contacts = st.contacts.saturating_add(1);
            if !st.has_snr {
                st.best_rx_snr = c.rx_snr_db;
                st.best_tx_snr = c.tx_snr_db;
                st.has_snr = true;
            } else {
                st.best_rx_snr = st.best_rx_snr.max(c.rx_snr_db);
                st.best_tx_snr = st.best_tx_snr.max(c.tx_snr_db);
            }
            let mut seen_peer = false;
            let has_grid = grid4_to_field_square(&c.peer_grid).is_some();
            let mut seen_grid = !has_grid;
            for &p in self.rows.iter().take(i) {
                if let Some(day) = today_utc_day {
                    if p.utc_sec / 86_400 != day {
                        continue;
                    }
                }
                if p.peer_id == c.peer_id {
                    seen_peer = true;
                }
                if has_grid && p.peer_grid.eq_ignore_ascii_case(&c.peer_grid) {
                    seen_grid = true;
                }
            }
            if !seen_peer {
                st.unique_stations = st.unique_stations.saturating_add(1);
            }
            if !seen_grid {
                st.unique_grids = st.unique_grids.saturating_add(1);
            }
        }
        if today_utc_day.is_none() && self.total_count > st.contacts {
            st.contacts = self.total_count;
            let field_cnt: u16 = self.field_mask.iter().map(|w| w.count_ones() as u16).sum();
            st.unique_grids = st.unique_grids.max(field_cnt);
            if self.journal_has_snr {
                if !st.has_snr {
                    st.best_rx_snr = self.journal_best_rx;
                    st.best_tx_snr = self.journal_best_tx;
                    st.has_snr = true;
                } else {
                    st.best_rx_snr = st.best_rx_snr.max(self.journal_best_rx);
                    st.best_tx_snr = st.best_tx_snr.max(self.journal_best_tx);
                }
            }
        }
        if !st.has_snr {
            st.best_rx_snr = 0;
            st.best_tx_snr = 0;
        }
        st
    }

    fn field_squares(&self, field_idx: u16) -> [u16; 100] {
        let mut sqs = [0u16; 100];
        for row in self.rows.iter().take(self.len as usize) {
            if let Some((f, sq)) = grid4_to_field_square(&row.peer_grid) {
                if f == field_idx {
                    sqs[sq as usize] = sqs[sq as usize].saturating_add(1);
                }
            }
        }
        sqs
    }

    fn save_contact(&mut self, c: &SavedContact) -> SaveOutcome {
        for i in (0..self.len as usize).rev() {
            let e = self.rows[i];
            if e.peer_id == c.peer_id && e.dial_hz10 == c.dial_hz10 && c.slot.abs_diff(e.slot) < 30 {
                return SaveOutcome::Duplicate;
            }
        }
        if self.is_full() {
            return SaveOutcome::LogFull;
        }
        self.total_count = self.total_count.saturating_add(1);
        let mut rec = *c;
        rec.seq = self.total_count as u32;
        if (self.len as usize) < MEM_LOG_CAP {
            self.rows[self.len as usize] = rec;
            self.len += 1;
        } else {
            // Ring-evict the oldest RAM cache entry so contacts #9..1,008 keep flowing to SPI flash!
            self.rows.copy_within(1..MEM_LOG_CAP, 0);
            self.rows[MEM_LOG_CAP - 1] = rec;
        }
        if let Some((f, _)) = grid4_to_field_square(&rec.peer_grid) {
            let fi = f as usize;
            self.field_mask[fi / 32] |= 1u32 << (fi % 32);
        }
        SaveOutcome::Saved(rec.seq)
    }
}

/// Station identity and radio configuration for RAD950.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rad950Profile {
    pub base_call: [u8; 6],
    pub call_len: u8,
    pub prefix: [u8; 4],
    pub prefix_len: u8,
    /// Optional numeric suffix (`0` = none, `1..=15` = `-1`..`-15`).
    pub suffix: u8,
    pub use_gps_grid: bool,
    pub manual_grid: [u8; 4],
    pub dial_idx: u8,
    /// Signed SI4732 RX BFO correction in Hz (default `0`).
    pub rx_corr_hz: i16,
    /// TX power level (`0` Low, `1` Mid, `2` High).
    pub tx_power: u8,
    /// Cooperative RX mode (`Off` default; `Capture` exports RX + 92-byte soft candidates to host).
    pub coop_rx: CoopRxMode,
    /// Cooperative RX link transport (`Usb` or `Bluetooth`).
    pub coop_link: CoopLink,
    /// `RAD950-60` 1-minute weak-signal cycle (`5 × 10 s` v1 bursts in `:00..:49`, `:50..:59` cooldown/decode).
    pub mode60: bool,
    /// Play optional chimes when a new station/grid is heard (`Ding`) or worked (`Mail` rising fifth).
    pub alert_tones: bool,
    /// Calibrated HEXT crystal offset in tenths of ppm (positive = crystal runs fast).
    pub hext_ppm_x10: i16,
    /// True once `hext_ppm_x10` has been measured against GPS.
    pub hext_cal_valid: bool,
    /// BK4829 TX crystal trim in ppm (`-80..=+80`, positive shifts TX frequency higher).
    pub tx_ppm: i8,
    /// SI4732 RX crystal trim in ppm (`-80..=+80`, scaled to Hz by dial frequency and added to `rx_corr_hz`).
    pub rx_ppm: i8,
    /// True once frequency calibration has been saved (WWV/CHU carrier cal or manual trim).
    pub freq_cal_done: bool,
    /// Per-band onboard SSB PA calibrated MOSFET knee (`DAC2` 8-bit; `0` = uncalibrated).
    /// Slots: `[0]=17/15/12m, [1]=10m, [2]=6m, [3]=2m, [4]=70cm`.
    pub ssb_pa_knee: [u8; 5],
    /// Per-band onboard SSB PA calibrated linear ceiling (`DAC2` 8-bit; `0` = factory default).
    pub ssb_pa_cap: [u8; 5],
    /// Personal SSB voice setup: mic gain (`2..=20`, default `10`).
    pub ssb_mic_gain: u8,
    /// Personal SSB voice setup: noise gate (`0..=30`, default `12`).
    pub ssb_gate: u8,
    /// Personal SSB voice setup: packed `SsbVoiceCfg` (`ap_prof | eq_prof<<2 | drive_prof<<4`).
    pub ssb_voice_cfg: u8,
    /// True once Zero-RF Personal Voice Setup has been saved.
    pub ssb_voice_cal: bool,
}

impl Default for Rad950Profile {
    fn default() -> Self {
        Self::new()
    }
}

impl Rad950Profile {
    pub const fn new() -> Self {
        Self {
            base_call: [0; 6],
            call_len: 0,
            prefix: [0; 4],
            prefix_len: 0,
            suffix: 0,
            use_gps_grid: true,
            manual_grid: *b"FN31",
            dial_idx: 0,
            rx_corr_hz: 0,
            tx_power: 0,
            coop_rx: CoopRxMode::Off,
            coop_link: CoopLink::Usb,
            mode60: false,
            alert_tones: true,
            hext_ppm_x10: 0,
            hext_cal_valid: false,
            tx_ppm: 0,
            rx_ppm: 0,
            freq_cal_done: false,
            ssb_pa_knee: [0; 5],
            ssb_pa_cap: [0; 5],
            ssb_mic_gain: 10,
            ssb_gate: 12,
            ssb_voice_cfg: 0,
            ssb_voice_cal: false,
        }
    }

    pub const fn dial(&self) -> Freq10 {
        RAD950_DIALS[self.dial_idx as usize % RAD950_DIALS.len()]
    }

    /// Effective SI4732 BFO correction in Hz at `dial` (`rx_corr_hz + dial_hz * rx_ppm / 1e6`).
    pub const fn effective_rx_corr_hz(&self, dial: Freq10) -> i16 {
        let ppm_hz = ((dial as i64) * 10 * (self.rx_ppm as i64)) / 1_000_000;
        let sum = self.rx_corr_hz as i64 + ppm_hz;
        if sum > 15_000 {
            15_000
        } else if sum < -15_000 {
            -15_000
        } else {
            sum as i16
        }
    }

    /// Apply `tx_ppm` crystal trim to a BK4829 TX frequency (`Freq10` = 10 Hz units).
    pub const fn apply_tx_ppm(&self, rf_freq: Freq10) -> Freq10 {
        if self.tx_ppm == 0 {
            return rf_freq;
        }
        let num = (rf_freq as i64) * (self.tx_ppm as i64);
        let round = if num >= 0 { 500_000 } else { -500_000 };
        let delta = (num + round) / 1_000_000;
        let out = rf_freq as i64 + delta;
        if out < 0 { 0 } else { out as Freq10 }
    }

    pub fn set_base_call(&mut self, s: &[u8]) {
        self.base_call = [0; 6];
        let mut n = 0usize;
        for &b in s {
            if n >= 6 {
                break;
            }
            let c = b.to_ascii_uppercase();
            if c.is_ascii_alphanumeric() {
                self.base_call[n] = c;
                n += 1;
            }
        }
        self.call_len = n as u8;
    }

    pub fn set_prefix(&mut self, s: &[u8]) {
        self.prefix = [0; 4];
        let mut n = 0usize;
        for &b in s {
            if n >= 4 {
                break;
            }
            let c = b.to_ascii_uppercase();
            if c.is_ascii_alphanumeric() {
                self.prefix[n] = c;
                n += 1;
            }
        }
        self.prefix_len = n as u8;
    }

    pub fn base_call_bytes(&self) -> &[u8] {
        &self.base_call[..self.call_len as usize]
    }

    pub fn has_callsign(&self) -> bool {
        self.call_len > 0 && valid_callsign(self.base_call_bytes())
    }

    #[cfg(feature = "hiram-exp")]
    pub fn callsign(&self) -> Option<Callsign> {
        if self.call_len == 0 {
            return None;
        }
        Callsign::encode(self.base_call_bytes()).ok()
    }

    /// Format `[PREFIX/]BASE[-SUFFIX]` into `out`, returning the byte length.
    pub fn format_identity(&self, out: &mut [u8; 16]) -> usize {
        let mut n = 0usize;
        if self.prefix_len > 0 {
            let pl = (self.prefix_len as usize).min(4);
            out[n..n + pl].copy_from_slice(&self.prefix[..pl]);
            n += pl;
            out[n] = b'/';
            n += 1;
        }
        if self.call_len > 0 {
            let cl = (self.call_len as usize).min(6);
            out[n..n + cl].copy_from_slice(&self.base_call[..cl]);
            n += cl;
        } else {
            let unk = b"NO CALL";
            out[n..n + unk.len()].copy_from_slice(unk);
            n += unk.len();
        }
        if (1..=15).contains(&self.suffix) && n + 3 <= out.len() {
            out[n] = b'-';
            n += 1;
            if self.suffix >= 10 {
                out[n] = b'1';
                out[n + 1] = b'0' + (self.suffix - 10);
                n += 2;
            } else {
                out[n] = b'0' + self.suffix;
                n += 1;
            }
        }
        n
    }

    /// Effective 4-char Maidenhead grid and its source.
    pub fn effective_grid(&self, gps_grid: Option<[u8; 4]>) -> ([u8; 4], GridSource) {
        if self.use_gps_grid {
            if let Some(g) = gps_grid {
                return (g, GridSource::Gps);
            }
            return (*b"----", GridSource::Unset);
        }
        if valid_grid4(&self.manual_grid) {
            (self.manual_grid, GridSource::Manual)
        } else {
            (*b"----", GridSource::Unset)
        }
    }
}

/// Session-only attended Auto-Answer ("Hunter / Pounce") filter for decoded CQs.
/// Never persisted across reboot; cleared by `0` (Stop).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AutoAnswer {
    /// Manual `OK` to answer (default).
    Off,
    /// Auto-answer only all-time unworked 4-char grids (`NEW`).
    NewGrid,
    /// Auto-answer `NEW` or `BND` (grid not yet worked on this band).
    NewBandGrid,
    /// Auto-answer any unworked callsign on this band (or `NEW` / `BND`).
    AnyNeeded,
}

impl AutoAnswer {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::NewGrid,
            2 => Self::NewBandGrid,
            3 => Self::AnyNeeded,
            _ => Self::Off,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::NewGrid,
            Self::NewGrid => Self::NewBandGrid,
            Self::NewBandGrid => Self::AnyNeeded,
            Self::AnyNeeded => Self::Off,
        }
    }

    pub const fn badge(self) -> &'static [u8] {
        match self {
            Self::Off => b"",
            Self::NewGrid => b"HUNT:NEW",
            Self::NewBandGrid => b"HUNT:BND",
            Self::AnyNeeded => b"HUNT:ALL",
        }
    }

    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::Off => b"Off",
            Self::NewGrid => b"New Grid",
            Self::NewBandGrid => b"New Band+Grid",
            Self::AnyNeeded => b"Any Needed",
        }
    }

    pub fn matches(self, st: PeerCallStatus) -> bool {
        if st.worked {
            return false;
        }
        match self {
            Self::Off => false,
            Self::NewGrid => st.award == GridAward::NewGrid,
            Self::NewBandGrid => matches!(st.award, GridAward::NewGrid | GridAward::NewBandGrid),
            Self::AnyNeeded => true,
        }
    }
}

/// Discipline source for `Rad950Host`'s 10 s UTC slot clock.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClockSource {
    /// No synchronized UTC time available.
    None,
    /// `bench`-feature indoor monotonic fallback (not GPS-disciplined, no PNT).
    Bench,
    /// UTC set via Ferrite Link (`CLOCK 0x63` / Console) or `0 6 6` manual clock (coasting on HEXT).
    Manual,
    /// Slot phase locked over-the-air from decoded RAD950 signals on the band.
    Ota,
    /// Disciplined by WWV / WWVH / CHU shortwave time signal (coasting on HEXT).
    Wwv,
    /// Disciplined by a prior onboard GPS fix, currently coasting on the `HEXT` crystal within `MAX_TX_UNCERT_MS`.
    GpsHoldover,
    /// Live onboard GPS-disciplined UTC clock.
    Gps,
}

/// Decoder timing can be synchronized to a station's slot or minute boundary
/// without knowing the date. It is deliberately distinct from satellite UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotTime {
    pub seconds: u32,
    pub millis: u16,
    pub uncertainty_ms: u16,
    pub source: ClockSource,
}

impl SlotTime {
    pub const fn new(seconds: u32, millis: u16, uncertainty_ms: u16, source: ClockSource) -> Self {
        Self { seconds, millis, uncertainty_ms, source }
    }
}

/// Crystal frequency calibration tracker for `HEXT` (2 kHz tick driver = 0.5 ms/tick).
///
/// Measures crystal ppm offset against sustained GPS UTC fixes (≥60 s) so holdover
/// compensates for crystal error and extends TX-grade holdover from ~33 min (50 ppm)
/// to ~2.8 hours (10 ppm residual drift budget).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CrystalClockCal {
    /// Calibrated offset in tenths of ppm (`+100` = crystal runs +10.0 ppm fast).
    pub ppm_x10: i16,
    /// True once at least one valid ≥60 s GPS calibration window has completed.
    pub valid: bool,
    ref_unix: u32,
    ref_tick: u32,
}

impl CrystalClockCal {
    pub const TICKS_PER_SEC: i64 = 2_000;
    pub const CAL_MIN_SECS: u32 = 60;
    pub const MAX_PPM_X10: i16 = 2_000; // ±200.0 ppm

    pub const fn new() -> Self {
        Self {
            ppm_x10: 0,
            valid: false,
            ref_unix: 0,
            ref_tick: 0,
        }
    }

    pub const fn from_saved(ppm_x10: i16, valid: bool) -> Self {
        Self {
            ppm_x10: if ppm_x10 > Self::MAX_PPM_X10 {
                Self::MAX_PPM_X10
            } else if ppm_x10 < -Self::MAX_PPM_X10 {
                -Self::MAX_PPM_X10
            } else {
                ppm_x10
            },
            valid,
            ref_unix: 0,
            ref_tick: 0,
        }
    }

    /// Feed a fresh GPS UTC burst `(unix_sec, burst_tick)`.
    /// Returns `true` when calibration updated meaningfully (caller may persist to flash).
    pub fn observe_gps(&mut self, unix: u32, burst_tick: u32) -> bool {
        if unix == 0 || burst_tick == 0 {
            return false;
        }
        if self.ref_unix == 0 || unix < self.ref_unix || unix.saturating_sub(self.ref_unix) > 3_600 {
            self.ref_unix = unix;
            self.ref_tick = burst_tick;
            return false;
        }
        let dt_s = unix - self.ref_unix;
        if dt_s < Self::CAL_MIN_SECS {
            return false;
        }
        let dt_ticks = burst_tick.wrapping_sub(self.ref_tick);
        if dt_ticks >= u32::MAX / 2 {
            self.ref_unix = unix;
            self.ref_tick = burst_tick;
            return false;
        }
        let expected = (dt_s as i64) * Self::TICKS_PER_SEC;
        let err = (dt_ticks as i64) - expected;
        let raw_ppm_x10 = (err * 10_000_000) / expected;
        self.ref_unix = unix;
        self.ref_tick = burst_tick;
        if raw_ppm_x10.abs() > Self::MAX_PPM_X10 as i64 {
            return false;
        }
        let measured = raw_ppm_x10 as i16;
        let was_valid = self.valid;
        let prev = self.ppm_x10;
        self.ppm_x10 = if was_valid {
            ((prev as i32 * 3 + measured as i32) / 4) as i16
        } else {
            measured
        };
        self.valid = true;
        !was_valid || (self.ppm_x10 - prev).abs() >= 5
    }

    /// Convert raw 2 kHz tick delta since anchor into `(compensated_elapsed_ms, uncertainty_ms)`.
    pub fn holdover_elapsed_ms(&self, diff_ticks: u32) -> (u32, u16) {
        let raw_ms = (diff_ticks / 2) as i64;
        let corr_ms = if self.valid {
            raw_ms - (raw_ms * self.ppm_x10 as i64) / 10_000_000
        } else {
            raw_ms
        };
        let elapsed_ms = corr_ms.max(0) as u32;
        let secs = elapsed_ms / 1000;
        // 50 ms base NMEA burst jitter + 10 ppm residual drift when calibrated (~2.8 h) vs 50 ppm uncalibrated (~33 min)
        let drift_ms = if self.valid { secs / 100 } else { secs / 20 };
        let unc = 50u16.saturating_add(drift_ms.min(u16::MAX as u32) as u16);
        (elapsed_ms, unc)
    }
}

/// Over-the-Air (OTA) 10 s slot-edge synchronizer driven by decoded RAD950 signals.
///
/// When no GPS/WWV clock is available, runs a free-running `10.60 s` RX search cycle
/// (a full `9.55 s` capture window + `1.05 s` finish/step gap) so every search slot
/// captures all `110` symbols (`8.80 s`) without truncation while sweeping `+600 ms`
/// per slot across the full `10.0 s` UTC cycle. Once any valid LDPC+CRC frame decodes,
/// snaps the local 10 s slot edge to `time_offset_ms` and tracks it via `ClockSource::Ota`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OtaSlotSync {
    pub locked: bool,
    anchor_tick: u32,
    anchor_sec: u32,
    search_origin_tick: u32,
}

impl OtaSlotSync {
    /// Synthetic non-zero epoch base (multiple of 10, 15, and 60, clearly below Unix timestamps `> 1e9`).
    /// Synthetic UTC epoch (divisible by 10, 15, 60, and 120 s) so all four HF modes align cleanly.
    pub const SYNTH_EPOCH: u32 = 10_080;
    /// Search slot period (`10.35 s` = full `9.55 s` RX capture + `+350 ms` phase step per slot,
    /// i.e. `700 ms` per 2-slot CQ cycle so an unlocked receiver never straddles a 20 s CQ station).
    pub const SEARCH_PERIOD_MS: u32 = 10_350;
    /// FT8 search slot period (`15.45 s` = full `13.76 s` RX capture + `+450 ms` phase step per slot
    /// so an off-grid FT8 receiver without GPS/WWV sweeps all 15 s and locks onto any heard station).
    pub const FT8_SEARCH_PERIOD_MS: u32 = 15_450;
    /// Ticks per `10.35 s` search slot at 2 kHz.
    const SEARCH_PERIOD_TICKS: u32 = Self::SEARCH_PERIOD_MS * 2;
    /// Ticks per `10.00 s` locked slot at 2 kHz.
    const SLOT_TICKS: u32 = 20_000;

    pub const fn new() -> Self {
        Self {
            locked: false,
            anchor_tick: 0,
            anchor_sec: Self::SYNTH_EPOCH,
            search_origin_tick: 0,
        }
    }

    /// Restart OTA slot-phase sweep from scratch (used when operator explicitly selects OTA sync).
    pub fn reset_search(&mut self) {
        self.locked = false;
        self.anchor_tick = 0;
        self.search_origin_tick = 0;
    }

    /// Record a valid decoded frame's `time_offset_ms` (`[-320, +360]`) at `now_tick` (2 kHz).
    /// Returns `true` on initial lock transition.
    pub fn on_decode(&mut self, time_offset_ms: i16, now_tick: u32, cal: &CrystalClockCal) -> bool {
        if time_offset_ms.abs() > 400 {
            return false;
        }
        if !self.locked {
            if self.search_origin_tick == 0 {
                self.search_origin_tick = now_tick;
            }
            let diff = now_tick.wrapping_sub(self.search_origin_tick);
            let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
            let cur_slot = elapsed_ms / Self::SEARCH_PERIOD_MS;
            // Exact start tick of the `10.60 s` search slot that just decoded
            let slot_start_tick = self
                .search_origin_tick
                .wrapping_add(cur_slot.wrapping_mul(Self::SEARCH_PERIOD_TICKS));
            // Positive time_offset_ms means the burst arrived late -> our slot started early -> retard anchor
            let corr_ticks = (time_offset_ms as i32) * 2;
            self.anchor_tick = slot_start_tick.wrapping_add(corr_ticks as u32);
            self.anchor_sec = Self::SYNTH_EPOCH.wrapping_add(cur_slot.wrapping_mul(10));
            self.locked = true;
            return true;
        }

        // Already locked: re-anchor to the current slot and gently slew by 50% of time_offset_ms.
        let diff = now_tick.wrapping_sub(self.anchor_tick);
        let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
        let cur_slot = elapsed_ms / 10_000;
        let slot_start_tick = self
            .anchor_tick
            .wrapping_add(cur_slot.wrapping_mul(Self::SLOT_TICKS));
        let slew_ticks = (time_offset_ms as i32) / 2 * 2;
        self.anchor_tick = slot_start_tick.wrapping_add(slew_ticks as u32);
        self.anchor_sec = self.anchor_sec.wrapping_add(cur_slot.wrapping_mul(10));
        false
    }

    /// Record a decoded FT8 station's `dt_ds` (tenths of a second relative to nominal `+0.50 s` start)
    /// at `now_tick` (2 kHz). Locks FT8's 15 s slot phase completely off-grid without GPS, WWV, or phone.
    /// Returns `true` on initial lock transition.
    pub fn on_ft8_decode(&mut self, dt_ds: i8, now_tick: u32, cal: &CrystalClockCal) -> bool {
        let dt_ms = (dt_ds as i32) * 100;
        if dt_ms.abs() > 2_000 {
            return false;
        }
        if !self.locked {
            if self.search_origin_tick == 0 {
                self.search_origin_tick = now_tick;
            }
            let diff = now_tick.wrapping_sub(self.search_origin_tick);
            let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
            let cur_slot = elapsed_ms / Self::FT8_SEARCH_PERIOD_MS;
            let slot_start_tick = self
                .search_origin_tick
                .wrapping_add(cur_slot.wrapping_mul(Self::FT8_SEARCH_PERIOD_MS * 2));
            // Positive dt_ms means peer arrived late -> our slot started early -> retard anchor
            self.anchor_tick = slot_start_tick.wrapping_add((dt_ms * 2) as u32);
            self.anchor_sec = Self::SYNTH_EPOCH.wrapping_add(cur_slot.wrapping_mul(15));
            self.locked = true;
            return true;
        }
        let diff = now_tick.wrapping_sub(self.anchor_tick);
        let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
        let cur_slot = elapsed_ms / 15_000;
        let slot_start_tick = self
            .anchor_tick
            .wrapping_add(cur_slot.wrapping_mul(30_000));
        // Gentle 50% slew keeps OTA holdover tightly aligned with the band
        let slew_ticks = (dt_ms / 2) * 2;
        self.anchor_tick = slot_start_tick.wrapping_add(slew_ticks as u32);
        self.anchor_sec = self.anchor_sec.wrapping_add(cur_slot.wrapping_mul(15));
        false
    }

    /// Snap or gently slew OTA slot timing from a decoded WSPR-2 spot's `dt_ds` (tenths of a second).
    pub fn on_wspr_decode(&mut self, dt_ds: i8, now_tick: u32, cal: &CrystalClockCal) -> bool {
        let dt_ms = (dt_ds as i32) * 100;
        if !self.locked {
            if self.search_origin_tick == 0 {
                self.search_origin_tick = now_tick;
            }
            let diff = now_tick.wrapping_sub(self.search_origin_tick);
            let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
            let cur_slot = elapsed_ms / 121_500;
            let slot_start_tick = self.search_origin_tick.wrapping_add(cur_slot.wrapping_mul(243_000));
            self.anchor_tick = slot_start_tick.wrapping_add((dt_ms * 2) as u32);
            self.anchor_sec = Self::SYNTH_EPOCH.wrapping_add(cur_slot.wrapping_mul(120));
            self.locked = true;
            return true;
        }
        let diff = now_tick.wrapping_sub(self.anchor_tick);
        let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
        let cur_slot = elapsed_ms / 120_000;
        let slot_start_tick = self.anchor_tick.wrapping_add(cur_slot.wrapping_mul(240_000));
        self.anchor_tick = slot_start_tick.wrapping_add(dt_ms as u32);
        self.anchor_sec = self.anchor_sec.wrapping_add(cur_slot.wrapping_mul(120));
        false
    }

    /// Compute slot timing for RAD950 (10 s), FT8 (15 s), or WSPR (120 s).
    pub fn clock_for_mode(&mut self, now_tick: u32, cal: &CrystalClockCal, ft8_mode: bool, wspr_mode: bool) -> SlotTime {
        if self.locked {
            let diff = now_tick.wrapping_sub(self.anchor_tick);
            if diff < u32::MAX / 2 {
                let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
                if unc <= MAX_TX_UNCERT_MS {
                    return SlotTime::new(
                        self.anchor_sec.wrapping_add(elapsed_ms / 1000),
                        (elapsed_ms % 1000) as u16,
                        unc,
                        ClockSource::Ota,
                    );
                }
            }
            self.locked = false;
            self.search_origin_tick = now_tick;
        }

        if self.search_origin_tick == 0 {
            self.search_origin_tick = now_tick;
        }
        let diff = now_tick.wrapping_sub(self.search_origin_tick);
        let (elapsed_ms, _) = cal.holdover_elapsed_ms(diff);
        let (period_ms, slot_s, max_ms) = if wspr_mode {
            (121_500u32, 120u32, 119_999u32)
        } else if ft8_mode {
            (Self::FT8_SEARCH_PERIOD_MS, 15u32, 14_999u32)
        } else {
            (Self::SEARCH_PERIOD_MS, 10u32, 9_999u32)
        };
        let search_slot = elapsed_ms / period_ms;
        let in_slot_ms = (elapsed_ms % period_ms).min(max_ms);
        SlotTime::new(
            Self::SYNTH_EPOCH
                .wrapping_add(search_slot.wrapping_mul(slot_s))
                .wrapping_add(in_slot_ms / 1000),
            (in_slot_ms % 1000) as u16,
            u16::MAX,
            ClockSource::None,
        )
    }

    /// Compute slot timing for RAD950 (10 s search) or FT8 (15 s search).
    pub fn clock_for(&mut self, now_tick: u32, cal: &CrystalClockCal, ft8_mode: bool) -> SlotTime {
        self.clock_for_mode(now_tick, cal, ft8_mode, false)
    }

    /// Compute slot timing for the current 2 kHz `now_tick` (10 s RAD950 search).
    pub fn clock(&mut self, now_tick: u32, cal: &CrystalClockCal) -> SlotTime {
        self.clock_for(now_tick, cal, false)
    }
}

/// Packed 2-bit RAD950 symbol buffer (`110` 4-FSK tones × 2 bits = `28` bytes).
#[cfg(feature = "hiram-exp")]
pub const RAD950_PACKED_TONES: usize = ferrite_core::rad950::urad950::N_SYMBOLS.div_ceil(4);

#[cfg(feature = "hiram-exp")]
fn pack_rad950_tones(tones: &[u8; ferrite_core::rad950::urad950::N_SYMBOLS]) -> [u8; RAD950_PACKED_TONES] {
    let mut out = [0u8; RAD950_PACKED_TONES];
    for (i, &t) in tones.iter().enumerate() {
        out[i >> 2] |= (t & 0x03) << ((i & 3) * 2);
    }
    out
}

#[cfg(feature = "hiram-exp")]
fn unpack_rad950_tones(packed: &[u8; RAD950_PACKED_TONES]) -> [u8; ferrite_core::rad950::urad950::N_SYMBOLS] {
    let mut out = [0u8; ferrite_core::rad950::urad950::N_SYMBOLS];
    for (i, dst) in out.iter_mut().enumerate() {
        *dst = (packed[i >> 2] >> ((i & 3) * 2)) & 0x03;
    }
    out
}

/// Platform-owned RAD950 / HF digital runtime state attached to [`App`] via [`App::rad950_attach`].
pub struct Rad950Host {
    #[cfg(feature = "hiram-exp")]
    pub engine: Engine,
    pub profile: Rad950Profile,
    /// Latest GPS UTC second and millisecond within that second.
    pub utc_sec: u32,
    pub utc_ms_in_sec: u16,
    /// Estimated UTC timing uncertainty in ms (`u16::MAX` when unsynchronized).
    pub utc_uncert_ms: u16,
    /// Discipline source for the current UTC slot clock (GPS vs bench fallback vs none).
    pub clock_src: ClockSource,
    /// Calibrated HEXT crystal offset & holdover estimator.
    pub clock_cal: CrystalClockCal,
    /// Over-the-air 10 s slot-edge synchronizer (when GPS/WWV are unavailable).
    pub ota_sync: OtaSlotSync,
    /// True while the user is on the WWV / CHU shortwave time sync screen.
    pub wwv_active: bool,
    /// Selected index into `ferrite_core::wwv::WWV_PRESETS`.
    pub wwv_preset: u8,
    /// Incremented whenever WWV Freq Cal or preset changes so the DSP task resets `WwvReceiver` cleanly.
    pub wwv_gen: u8,
    /// Latest 1 Hz status from `WwvReceiver`.
    pub wwv_status: Option<ferrite_core::wwv::WwvStatus>,
    /// True while on the standalone Ionospheric Doppler / SID monitor screen (`PAGE_DOPPLER`).
    pub doppler_active: bool,
    /// Latest live `ToneCal` frequency in 0.1 Hz (`10002` = `1000.2 Hz`).
    pub doppler_live_dhz: u16,
    /// Baseline carrier frequency in 0.1 Hz (auto-seeded on first sample, re-zeroed with `1`).
    pub doppler_base_dhz: u16,
    /// Scrolling signed Doppler history in `0.1 Hz` units (32 samples).
    pub doppler_hist: [i8; 32],
    pub doppler_n: u8,
    /// Standalone Aux Digital TX screen selections (`0=FT4`, `1=BPSK31`, `2=FM-Hell`, `3=RTTY`, `4=QRSS-3`, `5=Polar SSB`).
    pub aux_mode: u8,
    pub aux_band: u8,
    pub aux_msg: u8,
    /// Optional custom RX/TX dial frequency in Hz for `PAGE_AUX_TX` (`0` = use mode/band default).
    pub aux_custom_hz: u32,
    /// Bits 0..2: Aux TX power (`0=Flea 0V, 1=Low, 2=Mid, 3=High`).
    /// Bits 2..4: SI4732 RX hardware roofing filter (`0=2.2 kHz, 1=3.0 kHz default, 2=4.0 kHz`).
    pub aux_pwr: u8,
    pub aux_tx_active: bool,
    pub aux_tx_req: Option<crate::link::AuxDigReq>,
    pub wspr_drift_mhpm: i16,
    pub wspr_drift_dirty: bool,
    pub reg40_slope_1e4: u16,
    /// 2 kHz HEXT tick of the locked WWV/CHU `:00` minute edge (`0` = unlocked).
    pub wwv_anchor_tick: u32,
    /// Synthetic minute boundary at `wwv_anchor_tick`. The decoder does not recover a date.
    pub wwv_anchor_sec: u32,
    /// Latest onboard GPS 4-char grid (never from fixed position `0 6 9`).
    pub gps_grid: Option<[u8; 4]>,
    pub last_slot: u32,
    /// RF and Cooperative RX state captured at the start of the current 10 s receive slot. The dial can change in
    /// Setup while the decoder is still ingesting samples, so end-of-slot telemetry must use this snapshot.
    #[cfg(feature = "hiram-exp")]
    rx_slot_start: u32,
    #[cfg(feature = "hiram-exp")]
    rx_slot_dial_hz: u32,
    #[cfg(feature = "hiram-exp")]
    rx_slot_coop_capture: bool,
    /// Metadata frozen when a slot finish is queued. It remains valid if the UI reaches the next UTC slot before
    /// the DSP task can start the previous slot's decode.
    #[cfg(feature = "hiram-exp")]
    finish_utc_slot: u32,
    #[cfg(feature = "hiram-exp")]
    finish_dial_hz: u32,
    #[cfg(feature = "hiram-exp")]
    finish_coop_capture: bool,
    pub finish_sent_slot: u32,
    /// Last 10 s UTC slot that ran TX (so the following RX slot resets `urad950::Receiver` cleanly).
    pub tx_slot: u32,
    /// A live RAD950 TX burst is currently keyed on BK4829.
    pub tx_in_flight: bool,
    /// Last `RAD950_TX_DONE` completion code (`0` = ok, non-zero = refusal/abort diagnostic).
    pub last_tx_err: u8,
    /// Next frame staged by `Engine::on_slot_start` for the platform to hand to `RAD950_TX` + `RadioCmd::Rad950Tx`.
    #[cfg(feature = "hiram-exp")]
    pub pending_tx: Option<(Freq10, u8, Frame)>,
    /// Immediate 110-symbol 2-bit packed tone burst staged over the USB cable (`msg::RAD950_TX`) by `rad950-node --backend rt950`.
    #[cfg(feature = "hiram-exp")]
    pub pending_link_tx: Option<(Freq10, u8, [u8; RAD950_PACKED_TONES])>,
    /// True when the platform should send `DspCmd::Rad950Finish` at the end of the active RX slot.
    pub finish_due: bool,
    /// True when the platform should send `DspCmd::Rad950Reset` to clear muted TX-slot samples before RX.
    pub reset_due: bool,
    /// True when the platform should send `DspCmd::Rad950Subslot` (`:10..:40` of a `RAD950-60` RX minute).
    pub subslot_due: bool,
    /// Active `RAD950-60` TX minute (`utc_sec / 60`) and repeated burst `(rf_freq, power, subch_hz, frame)`.
    #[cfg(feature = "hiram-exp")]
    tx60_min: u32,
    #[cfg(feature = "hiram-exp")]
    tx60_frame: Option<(Freq10, u8, u16, Frame)>,
    /// Set true only after durable storage confirms a completed contact was written.
    pub saved_ack: bool,
    /// Set true if durable flash log is full (non-overwriting).
    pub log_full: bool,
    /// Most recently completed QSO record (awaiting or confirmed in durable storage).
    #[cfg(feature = "hiram-exp")]
    pub last_qso: Option<QsoRecord>,
    /// Whether `last_qso` earned a New Grid or New Band Grid award.
    pub last_qso_award: GridAward,
    /// Peer currently targeted by Answer (for Active screen display).
    #[cfg(feature = "hiram-exp")]
    pub target_peer: Option<Callsign>,
    /// Session-only attended Auto-Answer ("Hunter") filter (never persisted across reboot).
    pub auto_answer: AutoAnswer,
    /// Remaining Semi-Auto hunting session duration in UTC seconds (`0` = inactive/expired).
    pub auto_rem_s: u16,
    /// Optional 4-char grid filter when opening Log from Worked Grids drill-down.
    pub log_grid_filter: Option<[u8; 4]>,
    /// True when Setup changed the profile and the firmware should write `RAD950_CFG`.
    pub profile_dirty: bool,
    /// Completed contact waiting for durable SPI flash persistence (`RAD950_LOG`).
    pub pending_save: Option<SavedContact>,
    /// In-memory / mirrored durable contact store for Log, Stats, and Worked Grids.
    pub store: MemRad950Store,
    pub notice: [u8; 28],
    pub notice_len: u8,
    /// Diagnostic counters copied from the DSP task: `[finishes, last_syms, last_tracks, total_decoded]`.
    pub diag: [u32; 4],
    /// Live right-to-left scrolling passband panafall (`224 x 48 px`).
    pub wf: Rad950Waterfall,
    /// Active TX burst subchannel (Hz), 2-bit packed 110-symbol tone sequence, and last 200 ms TX waterfall tick.
    #[cfg(feature = "hiram-exp")]
    tx_subch_hz: u16,
    #[cfg(feature = "hiram-exp")]
    tx_tones: [u8; RAD950_PACKED_TONES],
    #[cfg(feature = "hiram-exp")]
    tx_wf_tick: u32,
    /// Most recent failed-CRC soft candidate `(slot, SoftCandidate)` for Cooperative RX host capture.
    #[cfg(feature = "hiram-exp")]
    pub last_soft: Option<(u32, SoftCandidate)>,
    /// Most recent finished receive slot for the Cooperative RX host link.
    #[cfg(feature = "hiram-exp")]
    pub last_coop: Option<CoopRxReport>,
    /// Conversation extension session state (`docs/rad950-conversation-extension.md`).
    #[cfg(feature = "hiram-exp")]
    pub chat: crate::rad950_chat::ChatState,
    /// Ad-hoc hourly UTC rendezvous state (`docs/rad950-rendezvous-addendum.md`).
    #[cfg(feature = "hiram-exp")]
    pub rdv: crate::rad950_rdv::RdvState,
    /// Pending optional alert chime index into `tonegen::CHIMES` (`0` = none, `1` = new heard, `2` = new worked).
    pub pending_chime: u8,
    /// True when RX audio tone is near passband edge or uncalibrated TX gets no replies.
    pub freq_offset_warn: bool,
    /// Consecutive TX bursts completed without a reply (reset on RX or QSO completion).
    pub unacked_tx_count: u8,
    /// True when the operator toggled speaker monitor ON (PF1 / SIDE1) to listen to the HF USB passband.
    pub spk_monitor: bool,
    /// In-flight / staged TX frame kind (`0` = none, `1` = CQ, `2` = RX report ACK=0, `3` = R+RX ACK=1, `4` = Chat/Distress).
    pub tx_frame_kind: u8,
    /// True when operating in clean-room FT8 (15 s GFSK) mode on standard FT8 calling frequencies.
    pub ft8_mode: bool,
    /// Clean-room FT8 QSO sequencer, decoded activity ring, and automatic BK4829 -> Si4732 self-calibration state.
    pub ft8: crate::ft8::Ft8State,
    /// True when operating in clean-room WSPR-2 (2-minute 4-FSK) mode on standard WSPR calling frequencies.
    pub wspr_mode: bool,
    /// Clean-room WSPR-2 beacon scheduler and decoded spots ring.
    pub wspr: crate::wspr::WsprState,
    /// True when operating in VHF/UHF/HF Scatter mode (MSK144 / ISCAT-A / ISCAT-B / JT4 / HSCW).
    pub scatter_mode: bool,
    /// Active Scatter submode (`0=MSK144`, `1=ISCAT-A`, `2=ISCAT-B`, `3=JT4G`, `4=JT4F`, `5=JT4A`, `6=HSCW`).
    pub scatter_sub: u8,
    /// Index into [`SCATTER_DIALS`] (`0=6m 50.260`, `2=2m 144.150`, `5=70cm 432.150`, ...).
    pub scatter_dial_idx: u8,
    /// Transmit on odd UTC periods (`:15/:45` or odd minutes) when true, else even (`:00/:30`).
    pub scatter_tx_odd: bool,
    /// Auto-sequence CQ bursts on every matching Even/Odd UTC slot while true.
    pub scatter_tx_armed: bool,
    /// Last UTC slot index serviced by Scatter mode (prevents double-triggering).
    pub scatter_last_slot: u32,
    /// One-shot trigger to run `DspCmd::ScatterFinish` at the end of an ISCAT / JT4G RX slot.
    pub scatter_finish_due: bool,
    /// One-shot trigger to run `DspCmd::ScatterReset` after a Scatter TX burst.
    pub scatter_reset_due: bool,
    /// True when `PAGE_AUX_TX` ("Digital Modes") is active for two-way FT4/BPSK31/FM-Hell/RTTY/QRSS RX+TX.
    pub aux_rx_mode: bool,
    /// Rolling 48-character live decoded text buffer for RTTY 45.45 and Polar BPSK31 RX.
    pub aux_rx_text: [u8; 48],
    pub aux_rx_len: u8,
    pub aux_rx_count: u16,
    /// Last locked RTTY Space bin index (`0..=38`, `space_hz = 800 + pair * 34`) for automatic S&P TX zero-beat netting.
    pub aux_rtty_pair: u8,
    /// Rolling 96-column live 7-row vertical pixel tape for FM-Hell 105 LCD rendering.
    pub hell_cols: [u8; 96],
    pub hell_n: u8,
    pub hell_ink_cols: u16,
    /// FT4 7.5 s slot scheduler state on `PAGE_AUX_TX`.
    pub ft4_last_slot: u32,
    pub ft4_finish_due: bool,
    pub ft4_reset_due: bool,
}

impl Default for Rad950Host {
    fn default() -> Self {
        Self::new()
    }
}

/// Human-readable notice for a non-zero `RAD950_TX_DONE` completion code (`100 + Refusal` or `200 + Refusal`).
fn tx_err_notice(code: u8) -> &'static [u8] {
    let r = if code >= 200 {
        Some(code - 200)
    } else if code >= 100 {
        Some(code - 100)
    } else {
        None
    };
    if let Some(why) = r {
        return match why {
            0 => b"TX: Out of band",
            1 => b"TX: Not calibrated",
            2 | 9 => b"TX: RX-only freq",
            3 => b"TX: Channel busy",
            4 => b"TX: Low battery",
            5 => b"TX: Cal/MCU locked",
            7 => b"TX: Set callsign",
            8 => b"TX: RX-only build",
            10 => b"TX: Stop repeater",
            15 | 16 => b"TX: Release PTT",
            17 => b"TX: Cooling down",
            _ => b"TX refused",
        };
    }
    match code {
        4 => b"TX: Release PTT",
        6 => b"TX: Not calibrated",
        3 | 5 | 7 | 8 => b"TX: Radio locked",
        _ => b"TX aborted",
    }
}

#[inline(never)]
fn push_slice(out: &mut [u8], n: &mut usize, s: &[u8]) {
    let rem = out.len().saturating_sub(*n);
    let take = s.len().min(rem);
    out[*n..*n + take].copy_from_slice(&s[..take]);
    *n += take;
}

impl Rad950Host {
    pub const fn new() -> Self {
        let mut storage = core::mem::MaybeUninit::uninit();
        Self::init_in_place(&mut storage);
        // SAFETY: init_in_place initializes every field.
        unsafe { storage.assume_init() }
    }

    /// One exhaustive field list for both the host and the firmware's static storage.
    #[inline(never)]
    pub const fn init_in_place(storage: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let profile = Rad950Profile::new();
        #[cfg(feature = "hiram-exp")]
        let engine = {
            let my_call = match Callsign::from_raw(0) {
                Some(c) => c,
                None => unreachable!(),
            };
            let cfg = Config {
                my_call,
                my_suffix: 0,
                my_grid4: GRID_UNKNOWN,
                tx_pwr: 0,
                mode: OpMode::Monitor,
                windows: [profile.dial(); 8],
                n_windows: 1,
            };
            Engine::new(cfg)
        };
        let dst = storage.as_mut_ptr();
        // SAFETY: storage is exclusive and aligned. init_fields checks that every field is written.
        unsafe {
            ferrite_core::init_fields!(dst, Rad950Host {
                #[cfg(feature = "hiram-exp")]
                engine: engine,
                profile: profile,
                utc_sec: 0,
                utc_ms_in_sec: 0,
                utc_uncert_ms: u16::MAX,
                clock_src: ClockSource::None,
                clock_cal: CrystalClockCal::new(),
                ota_sync: OtaSlotSync::new(),
                wwv_active: false,
                wwv_preset: 0,
                wwv_gen: 0,
                wwv_status: None,
                doppler_active: false,
                doppler_live_dhz: 0,
                doppler_base_dhz: 0,
                doppler_hist: [0; 32],
                doppler_n: 0,
                aux_mode: 0,
                aux_band: 3, // 10m default
                aux_msg: 0,
                aux_custom_hz: 0,
                aux_pwr: 1 << 2, // Flea (0V) aux power + 3.0 kHz default SI4732 SSB filter
                aux_tx_active: false,
                aux_tx_req: None,
                wspr_drift_mhpm: 0,
                wspr_drift_dirty: false,
                reg40_slope_1e4: 3612,
                wwv_anchor_tick: 0,
                wwv_anchor_sec: 60_000,
                gps_grid: None,
                last_slot: u32::MAX,
                #[cfg(feature = "hiram-exp")]
                rx_slot_start: 0,
                #[cfg(feature = "hiram-exp")]
                rx_slot_dial_hz: 0,
                #[cfg(feature = "hiram-exp")]
                rx_slot_coop_capture: false,
                #[cfg(feature = "hiram-exp")]
                finish_utc_slot: 0,
                #[cfg(feature = "hiram-exp")]
                finish_dial_hz: 0,
                #[cfg(feature = "hiram-exp")]
                finish_coop_capture: false,
                finish_sent_slot: u32::MAX,
                tx_slot: u32::MAX,
                tx_in_flight: false,
                last_tx_err: 0,
                #[cfg(feature = "hiram-exp")]
                pending_tx: None,
                #[cfg(feature = "hiram-exp")]
                pending_link_tx: None,
                finish_due: false,
                reset_due: false,
                subslot_due: false,
                #[cfg(feature = "hiram-exp")]
                tx60_min: u32::MAX,
                #[cfg(feature = "hiram-exp")]
                tx60_frame: None,
                saved_ack: false,
                log_full: false,
                #[cfg(feature = "hiram-exp")]
                last_qso: None,
                last_qso_award: GridAward::None,
                #[cfg(feature = "hiram-exp")]
                target_peer: None,
                auto_answer: AutoAnswer::Off,
                auto_rem_s: 0,
                log_grid_filter: None,
                profile_dirty: false,
                pending_save: None,
                store: MemRad950Store::new(),
                notice: [0; 28],
                notice_len: 0,
                diag: [0; 4],
                wf: Rad950Waterfall::new(),
                #[cfg(feature = "hiram-exp")]
                tx_subch_hz: 1100,
                #[cfg(feature = "hiram-exp")]
                tx_tones: [0; RAD950_PACKED_TONES],
                #[cfg(feature = "hiram-exp")]
                tx_wf_tick: u32::MAX,
                #[cfg(feature = "hiram-exp")]
                last_soft: None,
                #[cfg(feature = "hiram-exp")]
                last_coop: None,
                #[cfg(feature = "hiram-exp")]
                chat: crate::rad950_chat::ChatState::new(),
                #[cfg(feature = "hiram-exp")]
                rdv: crate::rad950_rdv::RdvState::new(),
                pending_chime: 0,
                freq_offset_warn: false,
                unacked_tx_count: 0,
                spk_monitor: false,
                tx_frame_kind: 0,
                ft8_mode: false,
                ft8: crate::ft8::Ft8State::new(),
                wspr_mode: false,
                wspr: crate::wspr::WsprState::new(),
                scatter_mode: false,
                scatter_sub: 0,
                scatter_dial_idx: 0,
                scatter_tx_odd: false,
                scatter_tx_armed: false,
                scatter_last_slot: u32::MAX,
                scatter_finish_due: false,
                scatter_reset_due: false,
                aux_rx_mode: false,
                aux_rx_text: [b' '; 48],
                aux_rx_len: 0,
                aux_rx_count: 0,
                aux_rtty_pair: 6,
                hell_cols: [0; 96],
                hell_n: 0,
                hell_ink_cols: 0,
                ft4_last_slot: u32::MAX,
                ft4_finish_due: false,
                ft4_reset_due: false,
            });
            storage.assume_init_mut()
        }
    }

    /// Compute and save `rx_ppm` from a locked WWV/CHU carrier measurement.
    /// Returns the new `rx_ppm` on success, or `None` if the carrier is not yet locked.
    pub fn apply_wwv_freq_cal(&mut self) -> Option<i8> {
        let st = self.wwv_status?;
        if !st.carrier_locked {
            return None;
        }
        let presets = &ferrite_core::wwv::WWV_PRESETS;
        let dial = presets[self.wwv_preset as usize % presets.len()].0;
        // Carrier is dial + 1 kHz (e.g., 9999 kHz USB -> 10000 kHz carrier).
        let carrier_khz = (dial / 100) as i64 + 1;
        if carrier_khz <= 0 {
            return None;
        }
        let applied_hz = self.profile.effective_rx_corr_hz(dial) as i64;
        let needed_hz = applied_hz - st.carrier_err_hz as i64;
        let round = if needed_hz >= 0 { carrier_khz / 2 } else { -(carrier_khz / 2) };
        let ppm = ((needed_hz * 1000 + round) / carrier_khz).clamp(-125, 125) as i8;
        self.profile.rx_ppm = ppm;
        self.profile.rx_corr_hz = 0;
        self.profile.freq_cal_done = true;
        self.freq_offset_warn = false;
        self.unacked_tx_count = 0;
        self.profile_dirty = true;
        self.wwv_gen = self.wwv_gen.wrapping_add(1);
        Some(ppm)
    }

    /// Current logical protocol slot (`10 s` index in standard mode, `60 s` minute index in `RAD950-60`).
    pub fn current_slot(&self) -> u32 {
        if self.last_slot == u32::MAX {
            0
        } else if self.profile.mode60 {
            self.last_slot / 6
        } else {
            self.last_slot
        }
    }

    /// Cancel any remaining repeated sub-bursts staged for the current `RAD950-60` TX minute.
    #[cfg(feature = "hiram-exp")]
    pub fn clear_tx60(&mut self) {
        self.tx60_frame = None;
        self.tx60_min = u32::MAX;
    }

    pub fn utc_ready(&self) -> bool {
        self.utc_sec != 0 && self.utc_uncert_ms <= MAX_TX_UNCERT_MS
    }

    pub fn set_notice(&mut self, s: &[u8]) {
        let n = s.len().min(self.notice.len());
        self.notice[..n].copy_from_slice(&s[..n]);
        self.notice_len = n as u8;
    }

    pub fn notice_bytes(&self) -> &[u8] {
        &self.notice[..self.notice_len as usize]
    }

    /// Push the current profile + effective grid into the underlying `Engine`.
    pub fn sync_engine_config(&mut self) {
        #[cfg(feature = "hiram-exp")]
        {
            if let Some(c) = self.profile.callsign() {
                self.rdv.set_seed_from_call(c.raw() ^ ((self.profile.suffix as u32) << 24));
            }
            let my_call = self.profile.callsign().unwrap_or_else(|| Callsign::from_raw(0).unwrap());
            let (grid_bytes, src) = self.profile.effective_grid(self.gps_grid);
            let my_grid4 = if src == GridSource::Unset {
                GRID_UNKNOWN
            } else {
                encode_grid4(&grid_bytes).unwrap_or(GRID_UNKNOWN)
            };
            let mut cfg = *self.engine.config();
            cfg.my_call = my_call;
            cfg.my_suffix = self.profile.suffix & 0x0F;
            cfg.my_grid4 = my_grid4;
            cfg.tx_pwr = self.profile.tx_power.min(2);
            cfg.windows[0] = self.profile.dial();
            cfg.n_windows = 1;
            self.engine.set_config(cfg);
        }
    }

    /// Active USB dial (10 Hz units): WWV preset while syncing WWV, FT8 calling dial in FT8 mode,
    /// negotiated chat QSY dial while a chat is Active, otherwise the RAD950 calling dial.
    #[inline(never)]
    pub fn active_dial(&self) -> Freq10 {
        if self.wwv_active || self.doppler_active {
            let presets = &ferrite_core::wwv::WWV_PRESETS;
            return presets[self.wwv_preset as usize % presets.len()].0;
        }
        if self.scatter_mode {
            return SCATTER_DIALS[(self.scatter_dial_idx as usize) % SCATTER_DIALS.len()];
        }
        if self.aux_rx_mode {
            return self.aux_freq_hz() / 10;
        }
        if self.wspr_mode {
            return self.wspr.dial();
        }
        if self.ft8_mode {
            return self.ft8.dial();
        }
        #[cfg(feature = "hiram-exp")]
        {
            self.chat.active_chat_dial().unwrap_or_else(|| self.profile.dial())
        }
        #[cfg(not(feature = "hiram-exp"))]
        {
            self.profile.dial()
        }
    }

    /// Active RX BFO correction (Hz) for [`Self::active_dial`]: `0` at `>= 30 MHz` (Dual-BK4829 shares one
    /// 26 MHz crystal), otherwise uses per-dial BK4829 -> SI4732 leakage calibration or profile offset.
    #[inline(never)]
    pub fn active_rx_corr_hz(&self) -> i16 {
        let d = self.active_dial();
        if d >= 3_000_000 {
            return 0;
        }
        if let Some((cd, corr)) = self.ft8.cal_corr {
            if cd == d {
                return corr;
            }
        }
        self.profile.effective_rx_corr_hz(d)
    }

    /// Start automatic BK4829 -> Si4732 leakage self-calibration for the current dial (SI4732 TX-allowed HF bands only).
    #[inline(never)]
    pub fn start_self_cal(&mut self) -> bool {
        let d = self.active_dial();
        if self.tx_in_flight
            || self.wwv_active
            || !is_tx_allowed_dial(d)
            || d >= 3_000_000
            || matches!(
                self.ft8.cal_phase,
                crate::ft8::SelfCalPhase::Pulsing | crate::ft8::SelfCalPhase::Measuring
            )
        {
            return false;
        }
        self.ft8.cal_dial = d;
        self.ft8.cal_phase = crate::ft8::SelfCalPhase::ArmDsp;
        self.set_notice(b"Self-calibrating...");
        true
    }

    /// Apply a completed `ToneCal` leakage frequency measurement (`f_expected = 1500.1 Hz = 15001 dHz`).
    pub fn on_self_cal_result(&mut self, res: Option<ferrite_core::uft8::CalResult>) -> bool {
        self.ft8.cal_phase = crate::ft8::SelfCalPhase::Idle;
        if self.active_dial() != self.ft8.cal_dial {
            return false;
        }
        let Some(r) = res else {
            self.set_notice(b"Self-Cal: no signal");
            return false;
        };
        self.ft8.cal_last_snr = r.snr_db;
        if r.snr_db < 8 {
            self.set_notice(b"Self-Cal: weak signal");
            return false;
        }
        // Cal tone was pure unmodulated BK4829 carrier at `dial + 1,500.0 Hz` (`15,000 dHz`).
        let err_dhz = r.freq_dhz as i32 - 15_000;
        let err_hz = (err_dhz + if err_dhz >= 0 { 5 } else { -5 }) / 10;
        let applied = self.active_rx_corr_hz() as i32;
        let new_corr = (applied - err_hz).clamp(-4_500, 4_500) as i16;
        self.ft8.cal_corr = Some((self.ft8.cal_dial, new_corr));
        let dial_khz = (self.ft8.cal_dial / 100) as i64;
        if dial_khz > 0 {
            let round = if new_corr >= 0 { dial_khz / 2 } else { -(dial_khz / 2) };
            let ppm = ((new_corr as i64 * 1000 + round) / dial_khz).clamp(-125, 125) as i8;
            self.profile.rx_ppm = ppm;
            self.profile.rx_corr_hz = 0;
            self.profile_dirty = true;
        }
        self.profile.freq_cal_done = true;
        self.freq_offset_warn = false;
        self.unacked_tx_count = 0;
        // Format concise confirmation notice: "Cal OK +1234Hz"
        let mut msg = [0u8; 28];
        let mut n = 0usize;
        for &b in b"Cal OK " {
            msg[n] = b;
            n += 1;
        }
        msg[n] = if new_corr < 0 { b'-' } else { b'+' };
        n += 1;
        let mut v = new_corr.unsigned_abs();
        let mut tmp = [0u8; 6];
        let mut k = 0usize;
        if v == 0 {
            tmp[0] = b'0';
            k = 1;
        } else {
            while v > 0 {
                tmp[k] = b'0' + (v % 10) as u8;
                v /= 10;
                k += 1;
            }
        }
        for i in (0..k).rev() {
            msg[n] = tmp[i];
            n += 1;
        }
        for &b in b"Hz" {
            msg[n] = b;
            n += 1;
        }
        self.set_notice(&msg[..n]);
        true
    }

    /// Selected RF frequency in Hz for the standalone Aux Digital TX screen (`17m..70cm`, or custom VFO).
    #[inline(never)]
    pub fn aux_freq_hz(&self) -> u32 {
        if self.aux_custom_hz != 0 {
            return self.aux_custom_hz;
        }
        const BANDS: [u32; 7] = [
            18_104_000, 21_140_000, 24_919_000, 28_180_000, 50_318_000, 144_170_000, 432_200_000,
        ];
        const RTTY_BANDS: [u32; 7] = [
            18_100_000, 21_085_000, 24_920_000, 28_085_000, 50_305_000, 144_170_000, 432_200_000,
        ];
        const SSB_BANDS: [u32; 7] = [
            18_130_000, 21_280_000, 24_940_000, 28_400_000, 50_125_000, 144_200_000, 432_200_000,
        ];
        let b = (self.aux_band as usize) % BANDS.len();
        match self.aux_mode % 6 {
            5 => SSB_BANDS[b],
            3 => RTTY_BANDS[b],
            m if b == 3 => match m {
                1 => 28_120_000, // BPSK31
                2 => 28_089_000, // FM-Hell
                4 => 28_001_000, // QRSS
                _ => BANDS[b],   // FT4 28.180
            },
            _ => BANDS[b],
        }
    }

    /// Whether `PAGE_AUX_TX` currently has Live Microphone Polar EER SSB (`USB` or `LSB`) selected.
    pub const fn is_polar_mic_selected(&self) -> bool {
        self.aux_mode % 6 == 5 && (self.aux_msg % 5) >= 3
    }

    /// Format the active Aux Digital TX message into `out` (`<= 48 B`), returning its length.
    #[inline(never)]
    pub fn aux_format_msg(&self, out: &mut [u8; 48]) -> usize {
        if self.aux_mode % 6 == 5 {
            let s: &[u8] = match self.aux_msg % 5 {
                1 => b"2-Tone USB (500+900)",
                2 => b"700 Hz LSB test",
                3 => b"Live Mic USB (PTT)",
                4 => b"Live Mic LSB (PTT)",
                _ => b"700 Hz USB test",
            };
            out[..s.len()].copy_from_slice(s);
            return s.len();
        }
        let call = self.profile.base_call_bytes();
        let call = if call.is_empty() { b"N0CALL".as_slice() } else { call };
        let grid = &self.profile.manual_grid[..];
        let mut n = 0usize;
        let rtty = self.aux_mode % 6 == 3;
        match self.aux_msg % if rtty { 5 } else { 4 } {
            0 => {
                push_slice(out, &mut n, if rtty { b"CQ RU DE " } else { b"CQ DE " });
                push_slice(out, &mut n, call);
                if rtty {
                    push_slice(out, &mut n, b" ");
                    push_slice(out, &mut n, call);
                    push_slice(out, &mut n, b" K");
                } else if !grid.is_empty() {
                    push_slice(out, &mut n, b" ");
                    push_slice(out, &mut n, grid);
                }
            }
            1 => {
                if rtty {
                    push_slice(out, &mut n, b"599 ");
                    let mut sb = [b'0'; 3];
                    let ex: &[u8] = if self.ft8.ru_state != 255 {
                        ferrite_core::uft8::state_province(self.ft8.ru_state)
                    } else {
                        let v = self.ft8.ru_serial.clamp(1, 999);
                        sb[0] = b'0' + (v / 100) as u8;
                        sb[1] = b'0' + ((v / 10) % 10) as u8;
                        sb[2] = b'0' + (v % 10) as u8;
                        &sb
                    };
                    push_slice(out, &mut n, ex);
                    push_slice(out, &mut n, b" ");
                    push_slice(out, &mut n, ex);
                    push_slice(out, &mut n, b" DE ");
                    push_slice(out, &mut n, call);
                } else {
                    push_slice(out, &mut n, call);
                    push_slice(out, &mut n, b" BEACON");
                }
            }
            2 => {
                push_slice(out, &mut n, b"RYRY DE ");
                push_slice(out, &mut n, call);
            }
            3 => {
                push_slice(out, &mut n, if rtty { b"TU DE " } else { b"73 DE " });
                push_slice(out, &mut n, call);
                if rtty {
                    push_slice(out, &mut n, b" CQ");
                }
            }
            _ => {
                push_slice(out, &mut n, b"AGN? DE ");
                push_slice(out, &mut n, call);
            }
        }
        n
    }

    /// Stage a standalone Aux Digital TX burst from `PAGE_AUX_TX`.
    #[inline(never)]
    pub fn start_aux_tx(&mut self) {
        // UI order: 0=FT4(1), 1=BPSK31(0), 2=FM-Hell(2), 3=RTTY(3), 4=QRSS(4), 5=Polar SSB(5 or 6 for Live Mic)
        const WIRE_MODE: [u8; 6] = [1, 0, 2, 3, 4, 5];
        let ui_m = (self.aux_mode % 6) as usize;
        let mut wire_m = WIRE_MODE[ui_m];
        let mut text = [0u8; 48];
        let text_len = if wire_m == 5 {
            let prof = self.aux_msg % 5;
            if prof >= 3 {
                wire_m = 6; // Live Microphone Polar EER SSB (`AUX_POLAR_MIC`)
                text[0] = if prof == 4 { 1 } else { 0 }; // 0=USB, 1=LSB
                text[1] = 10; // default digital mic gain
                text[2] = 10; // default noise gate
                3
            } else {
                text[0] = prof;
                1
            }
        } else {
            self.aux_format_msg(&mut text) as u8
        };
        let pwr = self.aux_pwr % 4;
        let power_flea = if pwr == 0 { 0x80 } else { (pwr - 1).min(2) };
        let m0 = if matches!(wire_m, 5 | 6) {
            0 // firmware auto-selects 40 (USB) / 216 (LSB) + exact zero-beat PLL pre-shift
        } else if wire_m == 0 {
            100 // symmetric ±86 LSB Polar BPSK31 phase flips around center mantissa
        } else if wire_m == 3 {
            5 // RTTY: leaves 250 LSB headroom at exp=3 for full 170 Hz shift
        } else {
            10
        };
        let param = if wire_m == 4 {
            3
        } else if wire_m == 5 {
            6_000
        } else if wire_m == 6 {
            60_000 // 60 s backstop; physical PTT release or `2` stops immediately
        } else {
            0
        };
        // Standard USB digital offset: +1,000 Hz above USB dial; RTTY auto-nets to copied station's Space tone!
        let tx_rf_hz = if wire_m == 5 || wire_m == 6 {
            self.aux_freq_hz()
        } else if wire_m == 3 {
            self.aux_freq_hz().saturating_add(800 + (self.aux_rtty_pair.min(38) as u32) * 34)
        } else {
            self.aux_freq_hz().saturating_add(1_000)
        };
        self.aux_tx_req = Some(crate::link::AuxDigReq {
            freq_hz: tx_rf_hz,
            mode: wire_m,
            power_flea,
            m0,
            param,
            text_len,
            text,
        });
        self.aux_tx_active = true;
    }

    /// Append one live decoded RTTY / BPSK31 ASCII character to the scrolling 48-char tape.
    #[inline(never)]
    pub fn on_aux_char(&mut self, ch: u8) {
        if ch >= 0x80 {
            self.aux_rtty_pair = (ch & 0x3F).min(38);
            return;
        }
        if !(0x20..=0x7E).contains(&ch) {
            return;
        }
        let n = self.aux_rx_len as usize;
        if n < self.aux_rx_text.len() {
            self.aux_rx_text[n] = ch;
            self.aux_rx_len = (n + 1) as u8;
        } else {
            self.aux_rx_text.copy_within(1.., 0);
            self.aux_rx_text[47] = ch;
        }
        self.aux_rx_count = self.aux_rx_count.wrapping_add(1);
    }

    /// Append one live decoded 7-row vertical FM-Hell 105 pixel column to the scrolling 96-col LCD strip.
    pub fn on_hell_col(&mut self, col: u8) {
        let bits = col & 0x7F;
        let n = self.hell_n as usize;
        if n < self.hell_cols.len() {
            self.hell_cols[n] = bits;
            self.hell_n = (n + 1) as u8;
        } else {
            self.hell_cols.copy_within(1.., 0);
            self.hell_cols[95] = bits;
        }
        if bits != 0 {
            self.hell_ink_cols = self.hell_ink_cols.wrapping_add(1);
        }
    }

    /// Clear live Aux RX text and FM-Hell pixel tape (on mode/band change).
    #[inline(never)]
    pub fn clear_aux_rx(&mut self) {
        self.aux_rx_text = [b' '; 48];
        self.aux_rx_len = 0;
        self.aux_rtty_pair = 6;
        self.hell_cols = [0; 96];
        self.hell_n = 0;
    }

    /// Format the active Scatter TX message (`CQ <CALL> <GRID>` or `CQ NQ6N`).
    #[inline(never)]
    pub fn scatter_format_msg(&self, out: &mut [u8]) -> usize {
        let call = if self.profile.call_len > 0 {
            self.profile.base_call_bytes()
        } else {
            b"TEST"
        };
        let (grid, gsrc) = self.profile.effective_grid(self.gps_grid);
        let mut n = 0usize;
        if self.scatter_sub == 6 {
            push_slice(out, &mut n, call);
            push_slice(out, &mut n, b" ");
            push_slice(out, &mut n, call);
            if gsrc != GridSource::Unset {
                push_slice(out, &mut n, b" ");
                push_slice(out, &mut n, &grid);
            }
        } else {
            push_slice(out, &mut n, b"CQ ");
            push_slice(out, &mut n, call);
            if gsrc != GridSource::Unset {
                push_slice(out, &mut n, b" ");
                push_slice(out, &mut n, &grid);
            }
        }
        n
    }

    /// Stage one Scatter TX burst (`MSK144`, `ISCAT-A`, `ISCAT-B`, `JT4G/F/A`, or `HSCW`) right now.
    #[inline(never)]
    pub fn start_scatter_tx(&mut self) {
        let dial = SCATTER_DIALS[(self.scatter_dial_idx as usize) % SCATTER_DIALS.len()];
        let dial_hz = dial * 10;
        let sub = self.scatter_sub % 7;
        let (tone0_hz, wire_mode, m0, param): (u32, u8, u8, u16) = match sub {
            0 => (1_000, 7, 30, 14),             // MSK144: 1000/2000 Hz, 14 s repeat (194 frames)
            1 => (1_012, 8, 20, 300),            // ISCAT-A: 1012..1938 Hz, 300 syms (~13.9 s)
            2 => (560, 8, 20, 0x8000 | 600),     // ISCAT-B: 560..2411 Hz, 600 syms (~13.9 s)
            3 => (798, 9, 20, 2),                // JT4G: 315 Hz spacing (798..1743 Hz), 47.3 s
            4 => (1_034, 9, 20, 1),              // JT4F: 157.5 Hz spacing, 47.3 s
            5 => (1_264, 9, 20, 0),              // JT4A: 4.375 Hz spacing, 47.3 s
            _ => (800, 10, 10, 14),              // HSCW: 1000 lpm (200 WPM), 14 s repeat
        };
        let mut text = [0u8; 48];
        let text_len = self.scatter_format_msg(&mut text[..32]) as u8;
        let power_flea = self.profile.tx_power.min(2);
        self.aux_tx_req = Some(crate::link::AuxDigReq {
            freq_hz: dial_hz + tone0_hz,
            mode: wire_mode,
            power_flea,
            m0,
            param,
            text_len,
            text,
        });
        self.aux_tx_active = true;
        self.tx_in_flight = true;
    }

    /// Abort any active Scatter TX burst and disarm auto-sequencing.
    pub fn stop_scatter_tx(&mut self) {
        self.scatter_tx_armed = false;
        if self.aux_tx_active || self.tx_in_flight {
            self.abort_aux_tx();
            self.tx_in_flight = false;
        }
    }

    /// Abort an active standalone Aux Digital TX burst cleanly.
    pub fn abort_aux_tx(&mut self) {
        self.aux_tx_req = Some(crate::link::AuxDigReq {
            freq_hz: 0,
            mode: 0,
            power_flea: 0,
            m0: 0,
            param: 0,
            text_len: 0,
            text: [0; 48],
        });
        self.aux_tx_active = false;
    }

    /// Re-zero the standalone Ionospheric Doppler baseline (`KEY 1`).
    pub fn doppler_zero(&mut self) {
        self.doppler_base_dhz = self.doppler_live_dhz;
        self.doppler_hist = [0; 32];
        self.doppler_n = 0;
    }

    /// Record one live `ToneCal` sample (`0.1 Hz` units) on `PAGE_DOPPLER`.
    pub fn on_doppler_sample(&mut self, dhz: u16) {
        self.doppler_live_dhz = dhz;
        if self.doppler_base_dhz == 0 {
            self.doppler_base_dhz = dhz;
        }
        let df = (dhz as i32 - self.doppler_base_dhz as i32).clamp(-127, 127) as i8;
        if (self.doppler_n as usize) < 32 {
            self.doppler_hist[self.doppler_n as usize] = df;
            self.doppler_n += 1;
        } else {
            self.doppler_hist.copy_within(1..32, 0);
            self.doppler_hist[31] = df;
        }
    }

    /// Process a decoded FT8 message from DSP: classify against the unified SPI flash log (`WKD`/`NEW`/`BND`),
    /// chime on new stations/grids, drive hands-free Hunter (`AutoAnswer`), and persist completed FT8 QSOs.
    /// Handle a decoded WSPR-2 spot from `uwspr::WsprReceiver`.
    #[inline(never)]
    pub fn on_wspr_rx(&mut self, d: ferrite_core::uwspr::Decoded) {
        let my_call = if self.profile.has_callsign() { self.profile.base_call_bytes() } else { &[] };
        let is_self = !my_call.is_empty() && d.msg.call_bytes().eq_ignore_ascii_case(my_call);
        let award = if is_self {
            GridAward::None
        } else {
            let st = self.store.classify_peer(d.msg.call_bytes(), d.msg.grid, self.wspr.dial(), false);
            if self.profile.alert_tones && self.pending_chime == 0 && st.award != GridAward::None {
                self.pending_chime = 1;
            }
            st.award
        };
        self.wspr.on_rx(d, award);
    }

    pub fn on_ft8_rx(&mut self, d: ferrite_core::uft8::Decoded) {
        let rx_slot = if self.ft8.rx_finish_slot != u32::MAX {
            self.ft8.rx_finish_slot
        } else if self.ft8.last_slot != u32::MAX {
            self.ft8.last_slot
        } else {
            0
        };
        let _ = self.on_ft8_rx_ext(d, rx_slot, false);
    }

    /// Ingest a decoded FT8 frame (either from MCU DSP or Browser FT8+ assist via `PHASED_IQ [14, 5]`),
    /// update worked/award classification, drain any completed QSO log, and optionally arm an immediate reply.
    #[inline(never)]
    pub fn on_ft8_rx_ext(&mut self, d: ferrite_core::uft8::Decoded, rx_slot: u32, answer_now: bool) -> bool {
        let my_call = if self.profile.has_callsign() { self.profile.base_call_bytes() } else { &[] };
        let (row_idx, is_new) = self.ft8.on_rx_slot(d, my_call, rx_slot);
        if is_new && row_idx < self.ft8.row_count as usize {
            let dial = self.active_dial();
            let row = self.ft8.rows[row_idx];
            if row.peer_len > 0 {
                let is_self = !my_call.is_empty() && row.peer_bytes().eq_ignore_ascii_case(my_call);
                if !is_self {
                    let st = self.store.classify_peer(row.peer_bytes(), row.peer_grid, dial, false);
                    self.ft8.rows[row_idx].worked = st.worked;
                    self.ft8.rows[row_idx].award = st.award;
                    if row.is_cq {
                        if self.profile.alert_tones && self.pending_chime == 0 && !st.worked {
                            self.pending_chime = 1;
                        }
                        // Hands-free FT8 Hunter (`6` / `# -> Auto-Answer`): auto-answer qualifying CQs!
                        if !answer_now
                            && !self.scatter_mode
                            && self.ft8.stage == crate::ft8::Ft8Stage::Idle
                            && self.auto_answer != AutoAnswer::Off
                            && !self.tx_in_flight
                            && self.utc_ready()
                            && is_tx_allowed_dial(dial)
                            && self.profile.coop_rx != CoopRxMode::Capture
                            && !my_call.is_empty()
                            && !self.ft8.is_peer_cooled_down(row.peer_bytes(), rx_slot)
                            && self.auto_answer.matches(st)
                        {
                            self.ft8.answer_row(row_idx);
                        }
                    }
                }
            }
        }
        let mut ok = true;
        if answer_now {
            ok = self.ft8.answer_row(row_idx);
            if ok {
                self.saved_ack = false;
            }
        }
        self.drain_ft8_log();
        ok
    }

    fn drain_ft8_log(&mut self) {
        let Some(q) = self.ft8.pending_log.take() else { return };
        let mut my_id = [0u8; 16];
        let _ = self.profile.format_identity(&mut my_id);
        let mut peer_id = [0u8; 16];
        let pn = (q.peer_len as usize).min(16);
        peer_id[..pn].copy_from_slice(&q.peer[..pn]);
        let (my_grid, my_grid_src) = self.profile.effective_grid(self.gps_grid);
        let pre = self.store.classify_peer(&peer_id[..pn], q.peer_grid, q.dial, false);
        self.last_qso_award = pre.award;
        if self.profile.alert_tones && (!pre.worked || pre.award != GridAward::None) {
            self.pending_chime = 2;
        }
        let sc = SavedContact {
            utc_sec: self.utc_sec,
            dial_hz10: q.dial,
            peer_id,
            my_id,
            peer_grid: q.peer_grid,
            my_grid,
            rx_snr_db: q.rx_snr_db,
            tx_snr_db: q.tx_snr_db,
            my_grid_src,
            slot: self.utc_sec / 15,
            seq: 0,
        };
        #[cfg(feature = "hiram-exp")]
        if let Ok(peer_call) = Callsign::encode(&peer_id[..pn]) {
            let peer_grid4 = ferrite_core::rad950::urad950::frame::encode_grid4(&q.peer_grid)
                .unwrap_or(ferrite_core::rad950::urad950::GRID_UNKNOWN);
            self.last_qso = Some(QsoRecord {
                peer: peer_call,
                peer_grid4,
                window: q.dial,
                sent_snr: q.tx_snr_db,
                rcvd_snr: q.rx_snr_db,
                completed_slot: self.utc_sec / 15,
            });
        }
        match self.store.save_contact(&sc) {
            SaveOutcome::Saved(_) => {
                self.pending_save = Some(sc);
                self.saved_ack = true;
                self.log_full = self.store.is_full();
                self.set_notice(b"FT8 QSO saved");
            }
            SaveOutcome::Duplicate => {
                self.saved_ack = true;
                self.log_full = self.store.is_full();
            }
            SaveOutcome::LogFull => {
                self.saved_ack = false;
                self.log_full = true;
                self.set_notice(b"Log full - not saved");
            }
            SaveOutcome::Error => {
                self.saved_ack = false;
                self.set_notice(b"Save failed");
            }
        }
    }

    /// Compute slot timing from a locked WWV/CHU `:00` minute anchor if within `MAX_TX_UNCERT_MS`.
    pub fn wwv_clock(&self, now_tick: u32) -> Option<SlotTime> {
        if self.wwv_anchor_tick == 0 {
            return None;
        }
        let diff = now_tick.wrapping_sub(self.wwv_anchor_tick);
        if diff >= u32::MAX / 2 {
            return None;
        }
        let (elapsed_ms, unc) = self.clock_cal.holdover_elapsed_ms(diff);
        if unc <= MAX_TX_UNCERT_MS {
            Some(SlotTime::new(self.wwv_anchor_sec.wrapping_add(elapsed_ms / 1000), (elapsed_ms % 1000) as u16, unc, ClockSource::Wwv))
        } else {
            None
        }
    }

    /// True when the radio has full GPS PNT (live GPS-disciplined UTC clock + onboard GPS grid).
    pub fn has_pnt(&self) -> bool {
        self.clock_src == ClockSource::Gps && self.utc_ready() && self.gps_grid.is_some()
    }

    /// Configure Semi-Auto needed-station hunting mode and finite duration in minutes (`1..=240`, default `60`).
    #[inline(never)]
    pub fn set_auto_answer(&mut self, mode: AutoAnswer, dur_min: u16) {
        self.auto_answer = mode;
        self.auto_rem_s = if mode == AutoAnswer::Off {
            0
        } else {
            let mins = if dur_min == 0 { 60 } else { dur_min.clamp(1, 240) };
            mins.saturating_mul(60)
        };
    }

    /// Update decoder timing and onboard grid independently. The slot counter
    /// may use a synthetic epoch during acquisition or over-the-air sync.
    #[inline(never)]
    pub fn update_clock(&mut self, time: SlotTime, gps_grid: Option<[u8; 4]>) {
        let SlotTime { seconds: utc_sec, millis: ms_in_sec, uncertainty_ms: uncert_ms, source: clock_src } = time;
        let prev_utc = self.utc_sec;
        self.utc_sec = utc_sec;
        self.utc_ms_in_sec = ms_in_sec;
        self.utc_uncert_ms = uncert_ms;
        self.clock_src = clock_src;
        if self.auto_answer != AutoAnswer::Off && self.auto_rem_s > 0 && prev_utc != 0 && utc_sec > prev_utc {
            let dt = (utc_sec - prev_utc).min(60) as u16;
            self.auto_rem_s = self.auto_rem_s.saturating_sub(dt);
            if self.auto_rem_s == 0 {
                self.auto_answer = AutoAnswer::Off;
                if matches!(self.ft8.stage, crate::ft8::Ft8Stage::Cq | crate::ft8::Ft8Stage::Idle) {
                    self.ft8.stop();
                }
                self.set_notice(b"Semi-Auto done");
            }
        }
        #[cfg(feature = "hiram-exp")]
        {
            self.chat.calling_dial_hz10 = self.profile.dial();
        }
        if gps_grid != self.gps_grid {
            self.gps_grid = gps_grid;
            self.sync_engine_config();
        }
        if utc_sec == 0 {
            return;
        }
        if self.aux_rx_mode {
            if self.aux_mode % 6 == 0 {
                // FT4 7.5 s slots (`7,500 ms` period; finish at `+6.20 s` to decode 5.04 s burst + DT slack)
                let total_ms = (utc_sec as u64) * 1_000 + ms_in_sec as u64;
                let slot = (total_ms / 7_500) as u32;
                let in_ms = (total_ms % 7_500) as u16;
                if !self.aux_tx_active && in_ms >= 6_200 && self.finish_sent_slot != slot {
                    self.finish_sent_slot = slot;
                    self.ft4_finish_due = true;
                }
                if slot != self.ft4_last_slot {
                    self.ft4_last_slot = slot;
                    if !self.aux_tx_active {
                        self.ft4_reset_due = true;
                    }
                }
            }
            return;
        }
        if self.scatter_mode {
            let sub = self.scatter_sub % 7;
            let is_jt4 = matches!(sub, 3..=5);
            let period_s: u32 = if is_jt4 { 60 } else { 15 };
            let slot = utc_sec / period_s;
            let sec_in = utc_sec % period_s;
            let finish_sec = if sub == 3 { 50 } else { period_s - 1 };
            if !self.tx_in_flight
                && matches!(sub, 1 | 2 | 3)
                && ((sec_in == finish_sec && ms_in_sec >= 400) || sec_in > finish_sec)
                && self.finish_sent_slot != slot
            {
                self.finish_sent_slot = slot;
                self.scatter_finish_due = true;
            }
            if slot != self.scatter_last_slot {
                self.scatter_last_slot = slot;
                let my_turn = ((slot & 1) != 0) == self.scatter_tx_odd;
                if self.scatter_tx_armed && my_turn && !self.tx_in_flight && sec_in <= 1 && self.utc_ready() {
                    self.start_scatter_tx();
                } else if !self.tx_in_flight {
                    self.scatter_reset_due = true;
                }
            }
            return;
        }
        if self.wspr_mode {
            let utc_ok = self.utc_ready() && self.profile.has_callsign();
            let my_call = if self.profile.has_callsign() { self.profile.base_call_bytes() } else { &[] };
            let (my_grid, _) = self.profile.effective_grid(self.gps_grid);
            let tx_ok = is_tx_allowed_dial(self.wspr.dial());
            self.wspr.on_clock(
                utc_sec,
                ms_in_sec,
                utc_ok,
                self.tx_in_flight,
                tx_ok,
                self.profile.tx_power,
                my_call,
                &my_grid,
                self.ft8.cal_phase == crate::ft8::SelfCalPhase::Idle,
            );
            return;
        }
        if self.ft8_mode {
            let utc_ok = self.utc_ready() && self.profile.has_callsign();
            let my_call = if self.profile.has_callsign() { self.profile.base_call_bytes() } else { &[] };
            let (my_grid, _) = self.profile.effective_grid(self.gps_grid);
            let tx_ok = is_tx_allowed_dial(self.ft8.dial());
            self.ft8.on_clock(
                utc_sec,
                ms_in_sec,
                utc_ok,
                self.tx_in_flight,
                tx_ok,
                self.profile.tx_power,
                my_call,
                &my_grid,
            );
            self.drain_ft8_log();
            return;
        }
        #[cfg(not(feature = "hiram-exp"))]
        {
            let _ = (utc_sec, ms_in_sec);
            return;
        }
        #[cfg(feature = "hiram-exp")]
        {
        let slot = utc_sec / 10;
        let sec_in_slot = utc_sec % 10;
        // While transmitting, push our own live 4-FSK tone trace onto the panafall at 5 Hz (200 ms).
        if self.tx_in_flight {
            let slot_ms = sec_in_slot * 1000 + ms_in_sec as u32;
            let tick = slot.wrapping_mul(50).wrapping_add(slot_ms / 200);
            if tick != self.tx_wf_tick {
                self.tx_wf_tick = tick;
                let sym = (slot_ms / 80) as usize;
                let col = if sym < ferrite_core::rad950::urad950::phy::N_SYMBOLS {
                    let tone = (self.tx_tones[sym >> 2] >> ((sym & 3) * 2)) & 0x03;
                    tx_wf_col(self.tx_subch_hz, tone)
                } else {
                    [0; WF_COL_BYTES]
                };
                self.wf.push(col, slot_ms < 220, true);
            }
        }
        // `RAD950-60` 1-minute weak-signal mode: 5× repeated 10 s v1 bursts (`:00..:40`) + `:50..:59` cooldown/decode.
        if self.profile.mode60 {
            let minute = slot / 6;
            let sub = slot % 6;
            if sub == 4 && sec_in_slot == 9 && ms_in_sec >= 550 && self.finish_sent_slot != slot {
                self.finish_sent_slot = slot;
                if !self.tx_in_flight && self.tx60_min != minute {
                    self.queue_finish();
                }
            }
            if slot != self.last_slot {
                self.last_slot = slot;
                self.rx_slot_start = utc_sec - sec_in_slot;
                self.rx_slot_dial_hz = self.active_dial().saturating_mul(10);
                self.rx_slot_coop_capture = false;
                let utc_ok = self.utc_ready() && self.profile.callsign().is_some();

                if sub == 5 {
                    // `:50..:59` PA cooldown + decode turnaround guard
                    if self.tx60_min == minute {
                        self.reset_due = true;
                    }
                    self.tx60_frame = None;
                    return;
                }
                if sub == 0 {
                    self.tx60_frame = None;
                    if self.chat.is_open() {
                        if let Some(frame) = self.chat.on_slot_start(minute, utc_ok) {
                            if utc_ok && !self.tx_in_flight {
                                let is_distress =
                                    ferrite_core::rad950::urad950::distress::decode_distress_frame(frame).is_some();
                                let tx_dial = if is_distress { self.profile.dial() } else { self.active_dial() };
                                let subchannel_hz = if is_distress { 1300u16 } else { self.chat.subch_hz() };
                                let rf_freq = tx_dial.saturating_add(subchannel_hz as u32 / 10);
                                self.tx_subch_hz = subchannel_hz;
                                self.tx_tones = pack_rad950_tones(&ferrite_core::rad950::urad950::encode_tones(frame));
                                self.tx_frame_kind = 4;
                                self.pending_tx = Some((rf_freq, self.profile.tx_power, frame));
                                self.tx60_min = minute;
                                self.tx60_frame = Some((rf_freq, self.profile.tx_power, subchannel_hz, frame));
                                self.finish_sent_slot = slot;
                                self.tx_slot = slot;
                            }
                        } else {
                            self.reset_due = true;
                        }
                        return;
                    }
                    let plan = self.engine.begin_slot(minute, utc_ok);
                    if let SlotPlan::Tx { window, subchannel_hz, frame } = plan {
                        if utc_ok && !self.tx_in_flight {
                            let rf_freq = window.saturating_add(subchannel_hz as u32 / 10);
                            self.tx_subch_hz = subchannel_hz;
                            self.tx_tones = pack_rad950_tones(&ferrite_core::rad950::urad950::encode_tones(frame));
                            self.tx_frame_kind = Self::frame_kind(frame);
                            self.pending_tx = Some((rf_freq, self.profile.tx_power, frame));
                            self.tx60_min = minute;
                            self.tx60_frame = Some((rf_freq, self.profile.tx_power, subchannel_hz, frame));
                            self.finish_sent_slot = slot;
                            self.tx_slot = slot;
                        } else {
                            self.engine.on_tx_missed_deadline(minute);
                        }
                    } else {
                        self.reset_due = true;
                    }
                } else if self.tx60_min == minute {
                    // Sub-slots 1..=4 of an active TX minute: repeat exact same v1 burst
                    if let Some((rf_freq, pwr, subch_hz, frame)) = self.tx60_frame {
                        if utc_ok && !self.tx_in_flight {
                            self.tx_subch_hz = subch_hz;
                            self.tx_frame_kind = if self.chat.is_open() { 4 } else { Self::frame_kind(frame) };
                            self.pending_tx = Some((rf_freq, pwr, frame));
                            self.finish_sent_slot = slot;
                            self.tx_slot = slot;
                        }
                    }
                } else {
                    // Sub-slots 1..=4 of an RX minute: advance Receiver60 sub-slot counter while keeping folded spectrogram
                    self.subslot_due = true;
                }
            }
            return;
        }
        // Finish the RX slot decoder at `+9.42 s` (nominal `+400 ms` burst ends at `+9.20 s`, giving `580 ms`
        // for 8-track x 3-branch LDPC `finish_slot()` so decoded frames arrive before `begin_slot(slot + 1)`).
        if sec_in_slot == 9 && ms_in_sec >= 420 && self.finish_sent_slot != slot {
            self.finish_sent_slot = slot;
            if !self.tx_in_flight {
                self.queue_finish();
            }
        }
        // Advance the session state machine on each 10 s UTC slot boundary.
        if slot != self.last_slot {
            // Safety net: if the previous slot rolled over before `ms_in_sec >= 940` was polled, still
            // flush the RX decoder once so no slot is ever silently dropped. If the previous slot was a
            // TX slot, reset the DSP receiver cleanly so muted TX-slot audio does not lock out RX acquisition.
            if self.last_slot != u32::MAX && self.last_slot == self.tx_slot {
                self.reset_due = true;
            } else if self.last_slot != u32::MAX && self.finish_sent_slot != self.last_slot && !self.tx_in_flight {
                self.finish_sent_slot = self.last_slot;
                self.queue_finish();
            }
            self.last_slot = slot;
            self.rx_slot_start = utc_sec - sec_in_slot;
            self.rx_slot_dial_hz = self.active_dial().saturating_mul(10);
            self.rx_slot_coop_capture = self.profile.coop_rx == CoopRxMode::Capture;
            let utc_ok = self.utc_ready() && self.profile.callsign().is_some();
            if self.chat.is_open() {
                if let Some(frame) = self.chat.on_slot_start(slot, utc_ok) {
                    if utc_ok && !self.tx_in_flight {
                        let is_distress = ferrite_core::rad950::urad950::distress::decode_distress_frame(frame).is_some();
                        let tx_dial = if is_distress { self.profile.dial() } else { self.active_dial() };
                        let subchannel_hz = if is_distress { 1300u16 } else { self.chat.subch_hz() };
                        let rf_freq = tx_dial.saturating_add(subchannel_hz as u32 / 10);
                        self.tx_subch_hz = subchannel_hz;
                        self.tx_tones = pack_rad950_tones(&ferrite_core::rad950::urad950::encode_tones(frame));
                        self.tx_frame_kind = 4;
                        self.pending_tx = Some((rf_freq, self.profile.tx_power, frame));
                        self.finish_sent_slot = slot; // TX slot: never fire spurious RX finish at +9.55 s
                        self.tx_slot = slot;
                    }
                }
                return;
            }
            let clear_mask = !self.engine.occupied_subch_mask();
            let plan = self.engine.begin_slot(slot, utc_ok);
            let has_active_qso =
                matches!(plan, SlotPlan::Tx { .. }) || !matches!(self.engine.mode(), OpMode::Monitor);
            let real_wall_utc = utc_ok
                && matches!(
                    self.clock_src,
                    ClockSource::Gps | ClockSource::GpsHoldover | ClockSource::Manual | ClockSource::Bench
                );
            let (new_dial, rdv_cq_hz) = if real_wall_utc {
                self.rdv.on_slot_start(utc_sec, slot, has_active_qso, self.profile.dial_idx, clear_mask)
            } else {
                (None, None)
            };
            if let Some(di) = new_dial {
                self.profile.dial_idx = di;
                self.sync_engine_config();
                self.rx_slot_dial_hz = self.active_dial().saturating_mul(10);
            }
            if let SlotPlan::Tx { window, subchannel_hz, frame } = plan {
                if utc_ok && !self.tx_in_flight {
                    let rf_freq = window.saturating_add(subchannel_hz as u32 / 10);
                    self.tx_subch_hz = subchannel_hz;
                    self.tx_tones = pack_rad950_tones(&ferrite_core::rad950::urad950::encode_tones(frame));
                    self.tx_frame_kind = Self::frame_kind(frame);
                    self.pending_tx = Some((rf_freq, self.profile.tx_power, frame));
                    self.finish_sent_slot = slot; // TX slot: never fire spurious RX finish at +9.55 s
                    self.tx_slot = slot;
                } else {
                    self.engine.on_tx_missed_deadline(slot);
                    if !self.utc_ready() {
                        self.set_notice(b"Need UTC: GPS / RX / WWV");
                    } else if self.profile.callsign().is_none() {
                        self.set_notice(b"Set callsign in Setup");
                    }
                }
            } else if let Some(subch_hz) = rdv_cq_hz {
                if utc_ok && !self.tx_in_flight && self.profile.coop_rx != CoopRxMode::Capture {
                    if let Some(me) = self.profile.callsign() {
                        let (g4_bytes, _) = self.profile.effective_grid(self.gps_grid);
                        let grid4 = ferrite_core::rad950::urad950::frame::encode_grid4(&g4_bytes).unwrap_or(0);
                        let frame = Frame::Cq {
                            sender: me,
                            grid4,
                            tx_pwr: self.profile.tx_power,
                            reserved: (self.profile.suffix & 0x0F) as u16,
                        };
                        let rf_freq = self.profile.dial().saturating_add(subch_hz as u32 / 10);
                        self.tx_subch_hz = subch_hz;
                        self.tx_tones = pack_rad950_tones(&ferrite_core::rad950::urad950::encode_tones(frame));
                        self.tx_frame_kind = 1;
                        self.pending_tx = Some((rf_freq, self.profile.tx_power, frame));
                        self.finish_sent_slot = slot;
                        self.tx_slot = slot;
                    }
                }
            }
        }
        }
    }

    #[cfg(feature = "hiram-exp")]
    fn persist_qso(&mut self, rec: QsoRecord) {
        self.last_qso = Some(rec);
        let mut peer_id = [0u8; 16];
        let mut cb = [0u8; 6];
        let cn = rec.peer.decode(&mut cb);
        peer_id[..cn].copy_from_slice(&cb[..cn]);
        let mut my_id = [0u8; 16];
        let my_n = self.profile.format_identity(&mut my_id);
        let _ = my_n;
        let peer_grid = ferrite_core::rad950::urad950::frame::decode_grid4(rec.peer_grid4).unwrap_or(*b"----");
        let (my_grid, my_grid_src) = self.profile.effective_grid(self.gps_grid);
        // Classify award BEFORE saving so we know whether this QSO earned a New Grid / New Band Grid.
        let pre = self.store.classify_peer(&cb[..cn], peer_grid, rec.window, false);
        self.last_qso_award = pre.award;
        if self.profile.alert_tones && (!pre.worked || pre.award != GridAward::None) {
            // Celebratory rising-fifth chime (`CHIMES[2]`) when a new station or grid is worked.
            self.pending_chime = 2;
        }
        let contact = SavedContact {
            utc_sec: self.utc_sec,
            dial_hz10: rec.window,
            peer_id,
            my_id,
            peer_grid,
            my_grid,
            rx_snr_db: rec.sent_snr,
            tx_snr_db: rec.rcvd_snr,
            my_grid_src,
            slot: rec.completed_slot,
            seq: 0,
        };
        match self.store.save_contact(&contact) {
            SaveOutcome::Saved(_) => {
                self.pending_save = Some(contact);
                self.saved_ack = true;
                self.log_full = self.store.is_full();
            }
            SaveOutcome::Duplicate => {
                self.saved_ack = true;
                self.log_full = self.store.is_full();
            }
            SaveOutcome::LogFull => {
                self.saved_ack = false;
                self.log_full = true;
                self.set_notice(b"Log full - not saved");
            }
            SaveOutcome::Error => {
                self.saved_ack = false;
                self.set_notice(b"Save failed");
            }
        }
        // In attended Auto-Answer (Hunter) or Rendezvous Call & Listen mode, release the completed peer
        // so we return to Monitor and can hunt or answer the next station.
        if (self.auto_answer != AutoAnswer::Off || self.rdv.call_listen_armed) && self.target_peer == Some(rec.peer) {
            self.target_peer = None;
            self.engine.stop_session();
        }
    }

    #[cfg(feature = "hiram-exp")]
    pub fn on_rx_frame(&mut self, d: Decoded) {
        // If 8-track LDPC `finish_slot()` finishes a few ms after `:00.000`, `last_slot` has already rolled
        // to `slot + 1`. Attribute the decoded frame to the frozen `finish_utc_slot / 10` so `p.last_seen_slot`
        // keeps the true RX parity and `pick_peer_to_answer` never collides with the peer's TX slot.
        let raw_slot = if self.last_slot == u32::MAX {
            0
        } else if self.finish_utc_slot != 0
            && self.utc_sec % 10 == 0
            && self.utc_ms_in_sec > 0
            && self.last_slot == (self.finish_utc_slot / 10).wrapping_add(1)
        {
            self.finish_utc_slot / 10
        } else {
            self.last_slot
        };
        let slot = if self.profile.mode60 { raw_slot / 6 } else { raw_slot };
        self.unacked_tx_count = 0;
        if d.audio_hz < 550 || d.audio_hz > 2250 {
            self.freq_offset_warn = true;
            self.set_notice(b"Freq off? #->WWV Cal");
        } else if d.audio_hz >= 700 && d.audio_hz <= 2100 {
            self.freq_offset_warn = false;
            let n = self.notice_len as usize;
            if self.notice[..n].starts_with(b"No reply") || self.notice[..n].starts_with(b"Freq off") {
                self.notice_len = 0;
            }
        }
        if self.chat.on_rx_frame(d.frame, slot) {
            if self.chat.phase == crate::rad950_chat::ChatPhase::IncomingInvite && self.chat.peer.raw() == 0 {
                if let Some(q) = self.last_qso {
                    self.chat.peer = q.peer;
                }
            }
            return;
        }
        let mut logs = [None; 4];
        let w = self.profile.dial();
        let n = self.engine.on_rx_frames(slot, w, &[d], &mut logs);
        if n > 0 {
            if let Some(rec) = logs[0] {
                self.persist_qso(rec);
            }
        }
        // When someone answers our Rendezvous CQ (or calls us directly while Hunter is armed) with RX(ACK=0),
        // promote out of Monitor to send R+RX (ACK=1) and complete the QSO.
        if (self.rdv.call_listen_armed || self.auto_answer != AutoAnswer::Off)
            && self.profile.coop_rx != CoopRxMode::Capture
            && matches!(self.engine.mode(), OpMode::Monitor)
            && self.target_peer.is_none()
        {
            if let Frame::Rx { sender, recipient, ack: false, .. } = d.frame {
                let my_call = self.engine.config().my_call;
                if recipient == my_call && sender != my_call && self.engine.answer_peer(sender, slot) {
                    self.saved_ack = false;
                    self.target_peer = Some(sender);
                    return;
                }
            }
        }
        // Optional alert tone when a new station/grid CQ is heard (`CHIMES[1]`, lower priority than worked chime).
        if let Frame::Cq { sender, grid4, .. } = d.frame {
            let my_call = self.engine.config().my_call;
            if sender != my_call {
                let mut cb = [0u8; 6];
                let cn = sender.decode(&mut cb);
                let peer_grid = ferrite_core::rad950::urad950::frame::decode_grid4(grid4).unwrap_or(*b"----");
                let st = self.store.classify_peer(&cb[..cn], peer_grid, w, false);
                if self.profile.alert_tones && self.pending_chime == 0 && (!st.worked || st.award != GridAward::None) {
                    self.pending_chime = 1;
                }
                // Attended Auto-Answer (Hunter / Pounce): when armed and idle, auto-answer needed CQs.
                if self.auto_answer != AutoAnswer::Off
                    && self.profile.coop_rx != CoopRxMode::Capture
                    && matches!(self.engine.mode(), OpMode::Monitor)
                    && self.target_peer.is_none()
                    && self.auto_answer.matches(st)
                    && self.engine.answer_peer(sender, slot)
                {
                    self.saved_ack = false;
                    self.target_peer = Some(sender);
                }
            }
        }
    }

    pub fn on_tx_done(&mut self, ok: bool) {
        self.on_tx_done_code(if ok { 0 } else { 99 });
    }

    pub fn on_tx_done_code(&mut self, code: u8) {
        let ok = code == 0;
        self.last_tx_err = code;
        self.tx_in_flight = false;
        self.tx_frame_kind = 0;
        if self.aux_tx_active {
            self.aux_tx_active = false;
            if self.scatter_mode {
                self.scatter_reset_due = true;
                self.set_notice(if ok { b"Scatter TX sent" } else { tx_err_notice(code) });
            } else {
                self.set_notice(if ok { b"Aux TX sent" } else { tx_err_notice(code) });
            }
            return;
        }
        if self.wspr_mode {
            self.wspr.on_tx_done(ok);
            if ok {
                self.set_notice(b"WSPR beacon sent");
            } else {
                self.set_notice(tx_err_notice(code));
            }
            return;
        }
        if self.ft8_mode {
            self.ft8.on_tx_done(ok);
            if !ok {
                self.set_notice(tx_err_notice(code));
            } else {
                self.notice_len = 0;
            }
            return;
        }
        #[cfg(feature = "hiram-exp")]
        {
        if self.last_slot != u32::MAX && self.last_slot != self.tx_slot {
            self.reset_due = true;
        }
        let raw_slot = if self.tx_slot != u32::MAX {
            self.tx_slot
        } else if self.last_slot == u32::MAX {
            0
        } else {
            self.last_slot
        };
        let mode60_mid_burst = self.profile.mode60 && raw_slot % 6 != 4;
        if !ok && self.profile.mode60 {
            self.clear_tx60();
        }
        if self.chat.is_open() {
            if ok && mode60_mid_burst {
                // Only finalize a 60 s chat/distress TX after the 5th repeated sub-burst (:40) completes.
                return;
            }
            self.chat.on_tx_done(ok);
            if !ok {
                self.set_notice(tx_err_notice(code));
            }
            return;
        }
        let slot = if self.profile.mode60 {
            if ok && mode60_mid_burst {
                // Only finalize the 60 s TX minute after the 5th repeated sub-burst (:40) completes.
                return;
            }
            raw_slot / 6
        } else {
            raw_slot
        };
        if ok {
            if let Some(rec) = self.engine.confirm_tx_completed(slot) {
                self.unacked_tx_count = 0;
                self.persist_qso(rec);
            } else {
                self.unacked_tx_count = self.unacked_tx_count.saturating_add(1);
                if self.unacked_tx_count >= 2
                    && !self.profile.freq_cal_done
                    && self.profile.rx_ppm == 0
                    && self.profile.tx_ppm == 0
                {
                    self.freq_offset_warn = true;
                    self.set_notice(b"No reply? #->WWV Cal");
                }
            }
        } else {
            self.engine.on_tx_missed_deadline(slot);
            self.set_notice(tx_err_notice(code));
        }
        }
    }

    /// Whether this radio is parked in receive-only Cooperative RX capture for the browser host.
    #[cfg(feature = "hiram-exp")]
    pub fn coop_bluetooth_armed(&self) -> bool {
        self.profile.coop_rx == CoopRxMode::Capture
            && self.profile.coop_link == CoopLink::Bluetooth
            && matches!(self.engine.mode(), OpMode::Monitor)
            && !self.tx_in_flight
    }

    /// Classify a wire frame for UI TX status display (`1`=CQ, `2`=RX report, `3`=R+RX, `4`=ExtFrag).
    #[cfg(feature = "hiram-exp")]
    const fn frame_kind(frame: Frame) -> u8 {
        match frame {
            Frame::Cq { .. } => 1,
            Frame::Rx { ack: false, .. } => 2,
            Frame::Rx { ack: true, .. } => 3,
            Frame::ExtFrag { .. } => 4,
        }
    }

    /// Freeze the current receive slot's association metadata when its DSP decode is scheduled.
    #[cfg(feature = "hiram-exp")]
    fn queue_finish(&mut self) {
        self.finish_utc_slot = self.rx_slot_start;
        self.finish_dial_hz = self.rx_slot_dial_hz;
        self.finish_coop_capture = self.rx_slot_coop_capture;
        self.finish_due = true;
    }
}

impl App {
    /// Attach the platform's RAD950 runtime host (firmware static or simulator heap).
    pub fn rad950_attach(&mut self, host: &'static mut Rad950Host) {
        if host.profile.call_len == 0 && self.set.callsign.0[0] != 0 {
            let end = self.set.callsign.0.iter().position(|&b| b == 0).unwrap_or(self.set.callsign.0.len());
            host.profile.set_base_call(&self.set.callsign.0[..end]);
        }
        host.sync_engine_config();
        self.rad950d = Some(host);
    }

    pub fn rad950_host(&self) -> Option<&Rad950Host> {
        self.rad950d.as_deref()
    }

    pub fn rad950_host_mut(&mut self) -> Option<&mut Rad950Host> {
        self.rad950d.as_deref_mut()
    }

    /// True while the RAD950 screen is open or underneath a child screen (or Contest desk in RTTY/FT8).
    pub fn rad950_open(&self) -> bool {
        matches!(self.screen, Screen::Rad950(_))
            || matches!(self.screen, Screen::Contest(c) if c.page == 1 && self.contest.uses_rad950())
            || self.back.iter().flatten().any(|s| matches!(s, Screen::Rad950(_)))
    }

    /// True while RAD950/FT8/WSPR/Scatter has no valid UTC lock (USB NTP, WWV/CHU, OTA, or holdover)
    /// and is not actively syncing WWV/CHU.
    pub fn rad950_needs_gps_time(&self) -> bool {
        self.rad950d.as_ref().is_none_or(|h| !h.utc_ready() && !h.wwv_active)
    }

    /// True while RAD950/FT8/WSPR/Scatter wants an onboard GPS Maidenhead grid and has neither a Fixed QTH
    /// position (`0 6 9`) nor a cached GPS grid from this session.
    pub fn rad950_wants_gps_grid(&self) -> bool {
        if self.set.fixed_on {
            return false;
        }
        self.rad950d.as_ref().is_none_or(|h| h.profile.use_gps_grid && h.gps_grid.is_none())
    }

    /// Called by `activity::start_cmds(Mode::Rad950)`.
    pub(crate) fn rad950_start(&mut self) {
        if let Some(h) = self.rad950d.as_deref_mut() {
            h.spk_monitor = false;
        }
        let (dial, rx_corr_hz) = self
            .rad950d
            .as_ref()
            .map_or((RAD950_DIALS[0], 0), |h| (h.active_dial(), h.active_rx_corr_hz()));
        self.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz, on: true });
        // Auto-trigger one silent PA-off BFO + REG_40 slope calibration on first HF TX-band entry per boot.
        if !self.rtssb.boot_cal_done && self.radio.ssb_patch && dial >= 1_800_000 && dial < 3_000_000 {
            if let Some(h) = self.rad950d.as_deref_mut() {
                if h.ft8.cal_corr.is_none_or(|(d, _)| d != dial) && h.start_self_cal() {
                    self.rtssb.boot_cal_done = true;
                }
            }
        }
    }

    /// Called by `activity::stop_mode(Mode::Rad950)`.
    pub(crate) fn rad950_stop(&mut self) {
        if let Some(h) = self.rad950d.as_deref_mut() {
            #[cfg(feature = "hiram-exp")]
            {
                h.engine.stop_session();
                h.pending_tx = None;
            }
            h.ft8.stop();
            h.wspr.stop();
            h.ft8.cal_phase = crate::ft8::SelfCalPhase::Idle;
            h.tx_in_flight = false;
            h.tx_frame_kind = 0;
            h.spk_monitor = false;
        }
        self.out.push(RadioCmd::Rad950Rx { dial: 0, rx_corr_hz: 0, on: false });
    }

    /// Toggle RAD950 RX passband speaker monitor (`PF1` / `SIDE1`). Returns the new monitor state.
    pub fn rad950_toggle_monitor(&mut self) -> bool {
        let on = if let Some(h) = self.rad950d.as_deref_mut() {
            h.spk_monitor = !h.spk_monitor;
            h.spk_monitor
        } else {
            false
        };
        self.out.push(RadioCmd::Rad950Monitor(on));
        on
    }

    /// Retune the SI4732 USB receiver (for Setup dial change, Chat QSY on Accept, or return on End).
    pub(crate) fn rad950_retune(&mut self) {
        if self.radio.mode == crate::screens::activity::Mode::Rad950 {
            let (dial, rx_corr_hz) = self
                .rad950d
                .as_ref()
                .map_or((RAD950_DIALS[0], 0), |h| (h.active_dial(), h.active_rx_corr_hz()));
            self.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz, on: true });
        }
    }

    /// Take any pending TX burst staged for the current slot (`(rf_freq, power, frame)`).
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_take_tx(&mut self) -> Option<(Freq10, u8, Frame)> {
        let h = self.rad950d.as_deref_mut()?;
        let (rf_freq, power, frame) = h.pending_tx.take()?;
        if !is_tx_allowed_dial(rf_freq) {
            return None;
        }
        h.tx_in_flight = true;
        Some((h.profile.apply_tx_ppm(rf_freq), power, frame))
    }

    /// Take any pending TX burst (either immediate cable `msg::RAD950_TX` tones or slot-scheduled `Frame`)
    /// as ready-to-key `(rf_freq, power, hold_path, tones)`.
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_take_tx_tones(&mut self) -> Option<(Freq10, u8, bool, [u8; ferrite_core::rad950::urad950::N_SYMBOLS])> {
        let h = self.rad950d.as_deref_mut()?;
        if let Some((rf_freq, power, packed)) = h.pending_link_tx.take() {
            if !is_tx_allowed_dial(rf_freq) {
                return None;
            }
            h.tx_in_flight = true;
            h.tx_tones = packed;
            return Some((h.profile.apply_tx_ppm(rf_freq), power, false, unpack_rad950_tones(&packed)));
        }
        let (rf_freq, power, frame) = h.pending_tx.take()?;
        if !is_tx_allowed_dial(rf_freq) {
            return None;
        }
        let hold_path = h.profile.mode60 && h.tx_slot != u32::MAX && (h.tx_slot % 6) < 4;
        h.tx_in_flight = true;
        Some((h.profile.apply_tx_ppm(rf_freq), power, hold_path, ferrite_core::rad950::urad950::encode_tones(frame)))
    }

    /// Take the `DspCmd::Rad950Finish` trigger at the end of a 10 s RX slot, preserving the slot identity for
    /// Cooperative RX telemetry even while the decode finishes during the following guard interval.
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_take_finish(&mut self) -> Option<(u32, u32, bool)> {
        let h = self.rad950d.as_deref_mut()?;
        if !core::mem::take(&mut h.finish_due) {
            return None;
        }
        let coop_capture = h.finish_coop_capture
            && h.coop_bluetooth_armed()
            && h.utc_ready()
            && h.profile.dial().saturating_mul(10) == h.finish_dial_hz;
        Some((h.finish_utc_slot, h.finish_dial_hz, coop_capture))
    }

    /// Take the `DspCmd::Rad950Reset` trigger after a TX slot so the DSP receiver restarts cleanly at 0.00 s.
    pub fn rad950_take_reset(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.reset_due))
    }

    /// Take the `DspCmd::Rad950Subslot` trigger for `:10..:40` sub-slots inside a `RAD950-60` RX minute.
    pub fn rad950_take_subslot(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.subslot_due))
    }

    /// Whether `RAD950-60` (1-minute weak-signal cycle) is currently selected.
    pub fn rad950_mode60(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| !h.ft8_mode && !h.wspr_mode && h.profile.mode60)
    }

    /// Whether clean-room FT8 (15 s GFSK) mode is currently selected.
    pub fn rad950_ft8_mode(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| h.ft8_mode)
    }

    pub fn rad950_js8_mode(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| h.ft8_mode && h.ft8.js8_mode)
    }

    /// Whether clean-room WSPR-2 (2-minute 4-FSK) mode is currently selected.
    pub fn rad950_wspr_mode(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| h.wspr_mode)
    }

    /// Whether VHF/UHF/HF Scatter mode (`MSK144` / `ISCAT` / `JT4` / `HSCW`) is currently active.
    pub fn rad950_scatter_mode(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| h.scatter_mode)
    }

    /// Active Scatter submode (`0=MSK144`, `1=ISCAT-A`, `2=ISCAT-B`, `3..5=JT4`, `6=HSCW`).
    pub fn rad950_scatter_sub(&self) -> u8 {
        self.rad950d.as_ref().map_or(0, |h| h.scatter_sub)
    }

    /// Take the `DspCmd::ScatterFinish` trigger at the end of an ISCAT RX slot.
    pub fn rad950_take_scatter_finish(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.scatter_finish_due))
    }

    /// Take the `DspCmd::ScatterReset` trigger after a Scatter TX burst or slot roll.
    pub fn rad950_take_scatter_reset(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.scatter_reset_due))
    }

    /// Whether `PAGE_AUX_TX` ("Digital Modes") is active (`Some(aux_mode % 6)` when open).
    pub fn rad950_aux_rx_mode(&self) -> Option<u8> {
        self.rad950d.as_ref().filter(|h| h.aux_rx_mode).map(|h| h.aux_mode % 6)
    }

    /// Take the `DspCmd::Ft4Finish` trigger at `+6.2 s` of a 7.5 s FT4 RX slot.
    pub fn rad950_take_ft4_finish(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.ft4_finish_due))
    }

    /// Take the `DspCmd::Ft4Reset` trigger after an FT4 TX burst or slot roll.
    pub fn rad950_take_ft4_reset(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.ft4_reset_due))
    }

    /// Take the `DspCmd::WsprFinish` trigger at `+115.5 s` of a 2-minute WSPR RX slot.
    pub fn rad950_take_wspr_finish(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.wspr.finish_due))
    }

    /// Take the `DspCmd::WsprReset` trigger at a 2-minute WSPR slot boundary.
    pub fn rad950_take_wspr_reset(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.wspr.reset_due))
    }

    /// Take a staged WSPR-2 162-symbol 4-FSK TX burst `(pll_10hz, power, m0, tones)`.
    pub fn rad950_take_wspr_tx(&mut self) -> Option<(Freq10, u8, u8, [u8; ferrite_core::uwspr::N_SYMBOLS])> {
        let h = self.rad950d.as_deref_mut()?;
        let (pll_10hz, power, m0, packed) = h.wspr.pending_tx.take()?;
        if !is_tx_allowed_dial(pll_10hz) {
            return None;
        }
        h.tx_in_flight = true;
        h.last_tx_err = 0;
        Some((h.profile.apply_tx_ppm(pll_10hz), power, m0, crate::wspr::unpack_wspr_tones(&packed)))
    }

    /// Whether automatic BK4829 -> Si4732 leakage self-calibration is currently active (`DecoderKind::ToneCal`).
    pub fn rad950_tone_cal_active(&self) -> bool {
        self.rad950d
            .as_ref()
            .is_some_and(|h| h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle)
    }

    /// Whether the standalone Ionospheric Doppler / SID monitor (`PAGE_DOPPLER`) is active.
    pub fn rad950_doppler_active(&self) -> bool {
        self.rad950d.as_ref().is_some_and(|h| h.doppler_active)
    }

    /// Take a staged standalone Aux Digital TX request from `PAGE_AUX_TX`, if any.
    pub fn rad950_take_aux_tx(&mut self) -> Option<crate::link::AuxDigReq> {
        self.rad950d.as_deref_mut()?.aux_tx_req.take()
    }

    /// Take a pending WSPR PA thermal drift pre-compensation update (`mHz/min`) from `PAGE_AUX_TX`.
    pub fn rad950_take_wspr_drift(&mut self) -> Option<i16> {
        let h = self.rad950d.as_deref_mut()?;
        if core::mem::take(&mut h.wspr_drift_dirty) {
            Some(h.wspr_drift_mhpm)
        } else {
            None
        }
    }

    /// Take the `DspCmd::Ft8Finish` trigger at `+14.15 s` of a 15 s FT8 RX slot.
    pub fn rad950_take_ft8_finish(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.ft8.finish_due))
    }

    /// Take the `DspCmd::Ft8Reset` trigger after an FT8 TX slot.
    pub fn rad950_take_ft8_reset(&mut self) -> bool {
        self.rad950d.as_deref_mut().is_some_and(|h| core::mem::take(&mut h.ft8.reset_due))
    }

    /// Take a staged FT8 79-symbol GFSK TX burst `(pll_10hz, power, m0, tones)`.
    pub fn rad950_take_ft8_tx(&mut self) -> Option<(Freq10, u8, u8, [u8; ferrite_core::uft8::N_SYMBOLS])> {
        let h = self.rad950d.as_deref_mut()?;
        let (pll_10hz, power, m0, tones) = h.ft8.pending_tx.take()?;
        if !is_tx_allowed_dial(pll_10hz) {
            return None;
        }
        h.tx_in_flight = true;
        h.last_tx_err = 0;
        Some((h.profile.apply_tx_ppm(pll_10hz), power, m0, tones))
    }

    /// Once DSP is in `DecoderKind::ToneCal`, arm and return the BK4829 leakage self-cal RF frequency (`dial + 1,500 Hz`).
    pub fn rad950_take_self_cal_tx(&mut self) -> Option<Freq10> {
        let h = self.rad950d.as_deref_mut()?;
        if h.ft8.cal_phase != crate::ft8::SelfCalPhase::ArmDsp {
            return None;
        }
        h.ft8.cal_phase = crate::ft8::SelfCalPhase::Pulsing;
        Some(h.profile.apply_tx_ppm(h.ft8.cal_dial.saturating_add(150))) // pure unmodulated carrier at dial + 1,500 Hz
    }

    /// Return from WWV/CHU Sync to Operate and display a lock confirmation toast.
    pub fn rad950_wwv_locked(&mut self) {
        self.gps_auto.mark_clock_done();
        self.screen = Screen::Rad950(crate::screens::rad950::Rad950Scr::OPERATE);
        self.show_toast(b"WWV Locked", b"UTC minute aligned", false);
    }

    /// Auto-open the RAD950 Chat screen when an incoming Chat Invite arrives on Operate/Active.
    pub fn rad950_open_incoming_chat(&mut self) {
        if matches!(self.screen, Screen::Rad950(s) if s.page <= 1) {
            self.screen = Screen::Rad950(crate::screens::rad950::Rad950Scr::CHAT);
        }
    }

    /// Maximum sleep duration (ms) for the UI task while RAD950 is active, so `DspCmd::Rad950Finish`
    /// (`+9.94 s`) and `Rad950Tx` (`0.00 s`) fire within `<= 10 ms` even when the display is dark.
    pub fn rad950_next_wake_ms(&self) -> Option<u32> {
        if !self.rad950_open() {
            return None;
        }
        let h = self.rad950d.as_deref()?;
        if h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
            return Some(20);
        }
        if h.utc_sec == 0 {
            return Some(250);
        }
        if h.scatter_mode {
            let sub = h.scatter_sub % 7;
            let is_jt4 = matches!(sub, 3..=5);
            let period_s: u32 = if is_jt4 { 60 } else { 15 };
            let finish_ms: u32 = if sub == 3 { 50_400 } else { (period_s - 1) * 1000 + 400 };
            let slot_ms = (h.utc_sec % period_s) * 1000 + h.utc_ms_in_sec as u32;
            return if !(50..finish_ms).contains(&slot_ms) {
                Some(10)
            } else {
                Some((finish_ms - slot_ms).min(500))
            };
        }
        if h.wspr_mode {
            let slot_ms = (h.utc_sec % 120) * 1000 + h.utc_ms_in_sec as u32;
            return if !(50..115_500).contains(&slot_ms) {
                Some(20)
            } else {
                Some((115_500 - slot_ms).min(500))
            };
        }
        if h.ft8_mode {
            let slot_ms = (h.utc_sec % 15) * 1000 + h.utc_ms_in_sec as u32;
            return if !(50..13_450).contains(&slot_ms) {
                Some(10)
            } else {
                Some(13_450 - slot_ms)
            };
        }
        let slot_ms = (h.utc_sec % 10) * 1000 + h.utc_ms_in_sec as u32;
        if !(50..9_420).contains(&slot_ms) {
            Some(10)
        } else {
            Some(9_420 - slot_ms)
        }
    }
}

#[test]
fn in_place_defaults_match_host() {
    let mut storage = core::mem::MaybeUninit::uninit();
    let host = Rad950Host::new();
    let embedded = Rad950Host::init_in_place(&mut storage);
    for h in [&host, &*embedded] {
        assert_eq!(h.aux_freq_hz(), 28_180_000);
        assert_eq!(h.reg40_slope_1e4, 3612);
        assert_eq!(h.aux_rx_text, [b' '; 48]);
        assert!(!h.tx_in_flight && h.aux_tx_req.is_none());
    }
}

#[cfg(all(test, feature = "hiram-exp"))]
mod tests {
    use super::*;

    fn make_host(call: &[u8], grid: [u8; 4], dial_idx: u8) -> Rad950Host {
        let mut h = Rad950Host::new();
        h.profile.set_base_call(call);
        h.profile.manual_grid = grid;
        h.profile.use_gps_grid = false;
        h.profile.dial_idx = dial_idx;
        h.sync_engine_config();
        h
    }

    /// Run `slots` 10-second UTC slots across `hosts`, delivering every completed TX burst
    /// to all other hosts currently tuned to the same dial frequency.
    fn run_ether(hosts: &mut [Rad950Host], start_slot: u32, slots: u32, trace: bool) {
        for s in start_slot..(start_slot + slots) {
            let utc_sec = s * 10;
            // Start of 10s slot: advance clock and collect any scheduled TX bursts.
            let mut tx_bursts: [Option<(usize, Freq10, u16, Frame)>; 4] = [None; 4];
            for (idx, h) in hosts.iter_mut().enumerate() {
                h.update_clock(SlotTime::new(utc_sec, 0, 10, ClockSource::Gps), None);
                if let Some((_rf, _pwr, frame)) = h.pending_tx.take() {
                    h.tx_in_flight = true;
                    if trace {
                        std::eprintln!("  slot {s} host[{idx}] dial={} TX {:?}", h.profile.dial(), frame);
                    }
                    tx_bursts[idx] = Some((idx, h.profile.dial(), h.tx_subch_hz, frame));
                }
            }
            // End of 10s slot: TX stations finish TX, RX stations decode all bursts on their dial.
            for (rx_idx, h) in hosts.iter_mut().enumerate() {
                if h.tx_in_flight {
                    h.on_tx_done(true);
                } else {
                    let rx_dial = h.profile.dial();
                    for b in tx_bursts.iter().flatten() {
                        let (tx_idx, tx_dial, subch_hz, frame) = *b;
                        if tx_idx != rx_idx && tx_dial == rx_dial {
                            h.on_rx_frame(Decoded {
                                frame,
                                audio_hz: subch_hz,
                                snr_db: -6,
                                time_offset_ms: 0,
                            });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn three_station_hunter_modes_and_rendezvous() {
        // Scenario 1: Same grid (EN61), 2 Auto-CQ callers (W2BBB, N3CCC) + 1 Hunter in AnyNeeded (K1AAA).
        // Expected: K1AAA logs 2 QSOs (W2BBB + N3CCC), zero dupes.
        {
            let mut hosts = [
                make_host(b"K1AAA", *b"EN61", 0),
                make_host(b"W2BBB", *b"EN61", 0),
                make_host(b"N3CCC", *b"EN61", 0),
            ];
            hosts[0].auto_answer = AutoAnswer::AnyNeeded;
            hosts[1].engine.start_cq(0);
            hosts[2].engine.start_cq(0);
            run_ether(&mut hosts, 100, 30, false);
            std::eprintln!("Scenario 1 (AnyNeeded, 10m): counts = [{}, {}, {}]", hosts[0].store.count(), hosts[1].store.count(), hosts[2].store.count());
            assert_eq!(hosts[0].store.count(), 2, "AnyNeeded should work both new calls in EN61");
            assert_eq!(hosts[1].store.count(), 1, "W2BBB should log K1AAA once");
            assert_eq!(hosts[2].store.count(), 1, "N3CCC should log K1AAA once");
        }

        // Scenario 2: Same grid (EN61), Hunter in NewBandGrid across 10m then 12m.
        // Expected: 1 QSO on 10m (EN61 now worked on 10m), then +1 QSO on 12m (EN61 new on 12m) = 2 total.
        {
            let mut hosts = [
                make_host(b"K1AAA", *b"EN61", 0),
                make_host(b"W2BBB", *b"EN61", 0),
                make_host(b"N3CCC", *b"EN61", 0),
            ];
            hosts[0].auto_answer = AutoAnswer::NewBandGrid;
            hosts[1].engine.start_cq(0);
            hosts[2].engine.start_cq(0);
            run_ether(&mut hosts, 100, 20, false);
            std::eprintln!("Scenario 2a (NewBandGrid, 10m): counts = [{}, {}, {}]", hosts[0].store.count(), hosts[1].store.count(), hosts[2].store.count());
            assert_eq!(hosts[0].store.count(), 1, "NewBandGrid should work only 1 EN61 station on 10m");
            // Hop all 3 stations to 12m (RAD950_DIALS[4] = 24.919 MHz).
            for h in &mut hosts {
                h.profile.dial_idx = 4;
                h.sync_engine_config();
            }
            run_ether(&mut hosts, 120, 20, false);
            std::eprintln!("Scenario 2b (NewBandGrid, 12m): counts = [{}, {}, {}]", hosts[0].store.count(), hosts[1].store.count(), hosts[2].store.count());
            assert_eq!(hosts[0].store.count(), 2, "NewBandGrid should work 1 EN61 station on 12m");
        }

        // Scenario 3: Same grid (EN61), Hunter in NewGrid across 10m then 12m.
        // Expected: 1 QSO on 10m, then 0 more on 12m (EN61 already worked all-time) = 1 total.
        {
            let mut hosts = [
                make_host(b"K1AAA", *b"EN61", 0),
                make_host(b"W2BBB", *b"EN61", 0),
                make_host(b"N3CCC", *b"EN61", 0),
            ];
            hosts[0].auto_answer = AutoAnswer::NewGrid;
            hosts[1].engine.start_cq(0);
            hosts[2].engine.start_cq(0);
            run_ether(&mut hosts, 100, 20, false);
            assert_eq!(hosts[0].store.count(), 1, "NewGrid should work 1 EN61 station on 10m");
            for h in &mut hosts {
                h.profile.dial_idx = 4;
                h.sync_engine_config();
            }
            run_ether(&mut hosts, 120, 20, false);
            std::eprintln!("Scenario 3 (NewGrid, 10m->12m): counts = [{}, {}, {}]", hosts[0].store.count(), hosts[1].store.count(), hosts[2].store.count());
            assert_eq!(hosts[0].store.count(), 1, "NewGrid should NOT re-work EN61 on 12m");
        }

        // Scenario 4: 3 distinct grids (EN61, FN31, EM79), all 3 in Rendezvous + Hunter AnyNeeded during 10m window (:00-:04).
        {
            let mut hosts = [
                make_host(b"K1AAA", *b"EN61", 0),
                make_host(b"W2BBB", *b"FN31", 0),
                make_host(b"N3CCC", *b"EM79", 0),
            ];
            for h in &mut hosts {
                h.auto_answer = AutoAnswer::AnyNeeded;
                h.rdv.follow_schedule = true;
                h.rdv.call_listen_armed = true;
                h.sync_engine_config();
            }
            // Start at exact top of hour (slot 360 = 3600s = 01:00:00Z, 10m Rendezvous window = 30 slots).
            run_ether(&mut hosts, 360, 30, false);
            let counts = [hosts[0].store.count(), hosts[1].store.count(), hosts[2].store.count()];
            std::eprintln!("Scenario 4 (3x Rendezvous + HUNT:ALL, 30 slots): logged counts = {:?}", counts);
            assert_eq!(counts, [2, 2, 2], "All 3 distinct stations should complete all 3 unique pairs (2 QSOs each)");
        }
    }

    #[test]
    fn crystal_cal_and_holdover_duration() {
        let mut cal = CrystalClockCal::new();
        // Uncalibrated: 2,000 s (33.3 min) hits 150 ms limit; 3,600 s (1 h) exceeds it.
        let (_, unc_30m) = cal.holdover_elapsed_ms(1_800 * 2_000);
        assert!(unc_30m <= MAX_TX_UNCERT_MS);
        let (_, unc_1h) = cal.holdover_elapsed_ms(3_600 * 2_000);
        assert!(unc_1h > MAX_TX_UNCERT_MS);

        // Simulate a crystal running +25.0 ppm fast over 100 s (200,005 ticks instead of 200,000).
        assert!(!cal.observe_gps(1_700_000_000, 10_000));
        assert!(cal.observe_gps(1_700_000_100, 10_000 + 200_005));
        assert!(cal.valid);
        assert!((cal.ppm_x10 - 250).abs() <= 5, "ppm_x10={}", cal.ppm_x10);

        // Calibrated: 2 hours (7,200 s) stays well within 150 ms, and compensates +25 ppm (~180 ms).
        let (elapsed_2h, unc_2h) = cal.holdover_elapsed_ms(7_200 * 2_000 + 360);
        assert!(unc_2h <= MAX_TX_UNCERT_MS, "unc_2h={unc_2h}");
        assert!((elapsed_2h as i64 - 7_200_000).abs() <= 5, "elapsed_2h={elapsed_2h}");
    }

    #[test]
    fn ota_slot_sync_search_snap_and_holdover() {
        let cal = CrystalClockCal::new();
        let mut ota = OtaSlotSync::new();

        // Unlocked: free-running RX search runs (utc_sec != 0) but uncert is MAX (TX blocked).
        let SlotTime { seconds: sec0, millis: _ms0, uncertainty_ms: unc0, source: src0 } = ota.clock(100_000, &cal);
        assert!(sec0 >= OtaSlotSync::SYNTH_EPOCH);
        assert_eq!(unc0, u16::MAX);
        assert_eq!(src0, ClockSource::None);

        // Search slots advance every 10.60 s (full 9.55 s capture + 1.05 s gap -> +600 ms phase step per slot).
        let mut prev_slot = sec0 / 10;
        for i in 1..=18u32 {
            let slot_start = 100_000 + i * OtaSlotSync::SEARCH_PERIOD_MS * 2;
            let SlotTime { seconds: s, millis: ms, uncertainty_ms: unc, source: src } = ota.clock(slot_start, &cal);
            let slot = s / 10;
            assert_eq!(slot, prev_slot + 1, "slot must advance by 1 every 10.60 s");
            assert_eq!(ms, 0, "new search slot must start at 0 ms");
            assert_eq!(unc, u16::MAX);
            assert_eq!(src, ClockSource::None);
            // Full 9.55 s later, we must still be inside the same slot at sec_in_slot=9, ms=550
            let SlotTime { seconds: s_fin, millis: ms_fin, .. } = ota.clock(slot_start + 9_550 * 2, &cal);
            assert_eq!(s_fin / 10, slot);
            assert_eq!(s_fin % 10, 9);
            assert_eq!(ms_fin, 550);
            prev_slot = slot;
        }
        assert!(!ota.locked);

        // First decode arrives +140 ms late -> snaps anchor forward by 140 ms (280 ticks) and locks OTA.
        let decode_tick = 100_000 + 19 * OtaSlotSync::SEARCH_PERIOD_MS * 2 + 9_550 * 2;
        assert!(ota.on_decode(140, decode_tick, &cal));
        assert!(ota.locked);

        let SlotTime { seconds: _sec1, millis: ms1, uncertainty_ms: unc1, source: src1 } = ota.clock(decode_tick + 900, &cal);
        assert_eq!(src1, ClockSource::Ota);
        assert!(unc1 <= MAX_TX_UNCERT_MS);
        // Should be ~140 ms earlier than unshifted slot edge
        assert!(ms1 < 1000);
    }

    #[test]
    fn wwv_freq_cal_ppm_scaling_and_field_warnings() {
        let mut h = make_host(b"KI4NIL", *b"EN61", 4); // 12m = 24.919 MHz
        assert_eq!(h.profile.effective_rx_corr_hz(2_491_900), 0);
        assert_eq!(h.profile.apply_tx_ppm(2_491_900), 2_491_900);

        // Simulate WWV 10 MHz (preset 0, dial 9.999 MHz) with -52.7 ppm slow crystal -> carrier at 1527 Hz (+527 Hz).
        h.wwv_preset = 0;
        h.wwv_status = Some(ferrite_core::wwv::WwvStatus {
            secs: 5,
            tick_locked: false,
            ratio_x10: 10,
            minute_locked: false,
            minute_age_ms: 0,
            carrier_hz: 1527,
            carrier_err_hz: 527,
            carrier_locked: true,
        });
        let ppm = h.apply_wwv_freq_cal().expect("carrier locked -> should save cal");
        assert_eq!(ppm, -53);
        assert_eq!(h.profile.rx_ppm, -53);
        assert_eq!(h.profile.rx_corr_hz, 0);
        assert!(h.profile.freq_cal_done);
        // On 12m (24.919 MHz), -53 ppm -> -1320 Hz RX BFO correction.
        assert_eq!(h.profile.effective_rx_corr_hz(2_491_900), -1320);
        // On 10m (28.078 MHz), -53 ppm -> -1488 Hz RX BFO correction.
        assert_eq!(h.profile.effective_rx_corr_hz(2_807_800), -1488);

        // TX trim: +45 ppm on 12m (24.919 MHz) -> +1120 Hz (+112 in Freq10).
        h.profile.tx_ppm = 45;
        assert_eq!(h.profile.apply_tx_ppm(2_491_900), 2_491_900 + 112);

        // Field warning on out-of-band audio tone (> 2250 Hz) and uncalibrated unanswered TX.
        let mut uncal = make_host(b"KI4NIL", *b"EN61", 4);
        assert!(!uncal.freq_offset_warn);
        uncal.on_rx_frame(Decoded {
            frame: Frame::Cq {
                sender: Callsign::encode(b"NQ6N").unwrap(),
                grid4: 0,
                tx_pwr: 0,
                reserved: 0,
            },
            audio_hz: 2610,
            snr_db: -4,
            time_offset_ms: 0,
        });
        assert!(uncal.freq_offset_warn);
        assert_eq!(uncal.notice_bytes(), b"Freq off? #->WWV Cal");

        // Uncalibrated radio getting 2 unanswered TX bursts triggers "No reply? #->WWV Cal".
        let mut uncal2 = make_host(b"KI4NIL", *b"EN61", 4);
        uncal2.on_tx_done(true);
        assert!(!uncal2.freq_offset_warn);
        uncal2.on_tx_done(true);
        assert!(uncal2.freq_offset_warn);
        assert_eq!(uncal2.notice_bytes(), b"No reply? #->WWV Cal");
    }

    #[test]
    fn mem_store_ring_evicts_past_ram_cache_up_to_flash_cap() {
        let mut s = MemRad950Store::new();
        assert_eq!(s.cap, FLASH_LOG_CAP);
        for i in 0..20u32 {
            let mut c = SavedContact::EMPTY;
            c.peer_id[..4].copy_from_slice(b"WP2Z");
            c.peer_grid = *b"EN61";
            c.dial_hz10 = 2_807_800;
            c.slot = 100 + i * 40;
            assert_eq!(s.save_contact(&c), SaveOutcome::Saved(i + 1));
        }
        assert_eq!(s.count(), 20);
        assert!(!s.is_full());
        let mut newest = [None; 2];
        assert_eq!(s.read_newest(0, None, &mut newest), 2);
        assert_eq!(newest[0].unwrap().seq, 20);
        assert_eq!(newest[1].unwrap().seq, 19);
        // Journal sync at FLASH_LOG_CAP marks full and blocks further saves.
        s.sync_from_journal(FLASH_LOG_CAP, *s.field_mask(), 12, 8, true);
        assert!(s.is_full());
        let mut extra = SavedContact::EMPTY;
        extra.peer_id[..4].copy_from_slice(b"N6RO");
        extra.slot = 5000;
        assert_eq!(s.save_contact(&extra), SaveOutcome::LogFull);
    }

    #[test]
    fn ft8_offgrid_ota_sync_hunter_badges_qrm_dodge_and_sos() {
        // 1. Off-grid FT8 OTA clock sync locks 15 s slot phase purely from a heard station's dt_ds
        let cal = CrystalClockCal::new();
        let mut ota = OtaSlotSync::new();
        let SlotTime { seconds: sec0, uncertainty_ms: unc0, source: src0, .. } = ota.clock_for(2_000, &cal, true);
        assert_eq!(src0, ClockSource::None);
        assert_eq!(unc0, u16::MAX);
        assert!(sec0 >= OtaSlotSync::SYNTH_EPOCH);
        // Station decodes at +0.3 s late (`dt_ds = 3`) during search slot 0 -> locks OTA!
        assert!(ota.on_ft8_decode(3, 2_000 + 28_000, &cal));
        let SlotTime { seconds: sec1, millis: ms1, uncertainty_ms: unc1, source: src1 } = ota.clock_for(2_000 + 30_600, &cal, true);
        assert_eq!(src1, ClockSource::Ota);
        assert!(unc1 <= MAX_TX_UNCERT_MS);
        assert_eq!(sec1 % 15, 0);
        assert!(ms1 < 100, "locked slot boundary should align within 100 ms, got {ms1}");

        // 2. Unified NEW/BND/WKD badges + chimes + hands-free FT8 Hunter (AutoAnswer::NewGrid)
        let mut h = make_host(b"N6RO", *b"CM87", 0);
        h.ft8_mode = true;
        h.auto_answer = AutoAnswer::NewGrid;
        h.update_clock(SlotTime::new(1_760_000_010, 0, 20, ClockSource::Gps), None);
        let p_cq = ferrite_core::uft8::pack_standard(b"CQ", b"WP2Z", b"FK77").unwrap();
        h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: p_cq, audio_hz: 900, dt_ds: 0, snr_db: -11 });
        assert_eq!(h.ft8.rows[0].award, GridAward::NewGrid);
        assert!(!h.ft8.rows[0].worked);
        assert_eq!(h.pending_chime, 1, "should ding on new grid CQ");
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Call, "Hunter should auto-answer new grid CQ");

        // 3. Clear-freq QRM dodge moves away from occupied 900 Hz before CQ
        h.ft8.stop();
        h.ft8.tx_audio_hz = 900;
        h.ft8.start_cq(100);
        assert!(h.ft8.tx_audio_hz.abs_diff(900) >= 150, "expected clear-freq dodge away from 900 Hz, got {}", h.ft8.tx_audio_hz);

        // 4. 13-char FT8 SOS emergency beacon encodes & decodes cleanly via WSJT-X standard free-text
        h.ft8.start_sos(b"N6RO", b"CM87", 100);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::FreeText);
        assert_eq!(&h.ft8.free_text[..h.ft8.free_text_len as usize], b"SOS N6RO CM87");
        h.ft8.on_clock(101 * 15, 0, true, false, true, 0, b"N6RO", b"CM87");
        assert!(h.ft8.pending_tx.take().is_some());
        assert_eq!(h.ft8.last_tx_bytes(), b"SOS N6RO CM87");
        // SOS stays armed after TX completion until operator stops it
        h.ft8.on_tx_done(true);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::FreeText);
        // Normal free text returns to Idle after transmitting once
        h.ft8.start_free_text(b"OK AT CAMP", 102);
        h.ft8.on_tx_done(true);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Idle);

        // 5. Semi-Auto finite timer counts down and expires cleanly back to Off
        h.set_auto_answer(AutoAnswer::AnyNeeded, 1);
        assert_eq!(h.auto_answer, AutoAnswer::AnyNeeded);
        assert_eq!(h.auto_rem_s, 60);
        h.update_clock(SlotTime::new(1_760_000_040, 0, 20, ClockSource::Gps), None);
        assert_eq!(h.auto_answer, AutoAnswer::AnyNeeded);
        assert_eq!(h.auto_rem_s, 30);
        h.update_clock(SlotTime::new(1_760_000_070, 0, 20, ClockSource::Gps), None);
        assert_eq!(h.auto_answer, AutoAnswer::Off);
        assert_eq!(h.auto_rem_s, 0);
    }

    #[test]
    fn ft8_semi_auto_standalone_full_qso_logging_and_cooldown() {
        // Standalone MCU Semi-Auto (no Web Console): full multi-QSO cycle + flash logging + cooldown
        let mut h = make_host(b"NQ6N", *b"EN51", 0);
        h.ft8_mode = true;
        h.set_auto_answer(AutoAnswer::AnyNeeded, 60);
        let slot0 = 1_760_000_010u32 / 15;
        let t0 = slot0 * 15;
        h.update_clock(SlotTime::new(t0 + 14, 0, 20, ClockSource::Gps), None);

        // 1. Busy station: CQ W5RBD EL16 -> auto-answer -> W5RBD answers W4BRY -> abort + 4m cooldown
        let p_w5_cq = ferrite_core::uft8::pack_standard(b"CQ", b"W5RBD", b"EL16").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_w5_cq, audio_hz: 1500, dt_ds: 0, snr_db: -14 }, slot0, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Call);
        assert_eq!(h.ft8.peer_bytes(), b"W5RBD");

        let p_w5_busy = ferrite_core::uft8::pack_standard(b"W4BRY", b"W5RBD", b"-13").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_w5_busy, audio_hz: 1500, dt_ds: 0, snr_db: -14 }, slot0 + 2, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Idle, "should abort Call when peer answers another station");

        // W5RBD calls CQ again 30 s later -> MUST be skipped due to 4-minute cooldown!
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_w5_cq, audio_hz: 1500, dt_ds: 0, snr_db: -14 }, slot0 + 4, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Idle, "cooled-down peer must be skipped");

        // 2. Needed station #1: CQ K1ABC FN42 -> complete full QSO -> logged to store + pending_save!
        let p_k1_cq = ferrite_core::uft8::pack_standard(b"CQ", b"K1ABC", b"FN42").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_k1_cq, audio_hz: 1200, dt_ds: 0, snr_db: -11 }, slot0 + 4, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Call);
        assert_eq!(h.ft8.peer_bytes(), b"K1ABC");

        // TX1: K1ABC NQ6N EN51
        h.update_clock(SlotTime::new((slot0 + 5) * 15, 0, 20, ClockSource::Gps), None);
        assert!(h.ft8.pending_tx.take().is_some());
        assert_eq!(h.ft8.last_tx_bytes(), b"K1ABC NQ6N EN51");

        // RX2: NQ6N K1ABC -09 -> RReport
        let p_k1_rpt = ferrite_core::uft8::pack_standard(b"NQ6N", b"K1ABC", b"-09").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_k1_rpt, audio_hz: 1200, dt_ds: 0, snr_db: -10 }, slot0 + 6, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::RReport);

        // TX3: K1ABC NQ6N R-10
        h.update_clock(SlotTime::new((slot0 + 7) * 15, 0, 20, ClockSource::Gps), None);
        assert!(h.ft8.pending_tx.take().is_some());
        assert_eq!(h.ft8.last_tx_bytes(), b"K1ABC NQ6N R-10");

        // RX4: NQ6N K1ABC RR73 -> logs QSO to store & pending_save, stages 73!
        let p_k1_rr73 = ferrite_core::uft8::pack_standard(b"NQ6N", b"K1ABC", b"RR73").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_k1_rr73, audio_hz: 1200, dt_ds: 0, snr_db: -10 }, slot0 + 8, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Send73);
        let saved1 = h.pending_save.take().expect("standalone QSO #1 must stage SPI flash save");
        assert_eq!(&saved1.peer_id[..5], b"K1ABC");
        assert_eq!(&saved1.peer_grid, b"FN42");
        assert_eq!(saved1.rx_snr_db, -10);
        assert_eq!(saved1.tx_snr_db, -9);
        assert_eq!(h.store.count(), 1);

        // TX5: K1ABC NQ6N 73 -> completes and returns to Idle while Semi-Auto stays armed!
        h.update_clock(SlotTime::new((slot0 + 9) * 15, 0, 20, ClockSource::Gps), None);
        assert!(h.ft8.pending_tx.take().is_some());
        assert_eq!(h.ft8.last_tx_bytes(), b"K1ABC NQ6N 73");
        h.ft8.on_tx_done(true);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Idle);
        assert_eq!(h.auto_answer, AutoAnswer::AnyNeeded);

        // 3. Already-worked K1ABC calls CQ again -> classified as worked, Semi-Auto skips!
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_k1_cq, audio_hz: 1200, dt_ds: 0, snr_db: -10 }, slot0 + 10, false);
        assert!(h.ft8.rows[0].worked, "worked station must be flagged worked=true");
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Idle, "must not re-work already-logged station");

        // 4. Needed station #2: CQ W9XYZ EN52 -> immediately auto-answered & logged!
        let p_w9_cq = ferrite_core::uft8::pack_standard(b"CQ", b"W9XYZ", b"EN52").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_w9_cq, audio_hz: 1400, dt_ds: 0, snr_db: -8 }, slot0 + 10, false);
        assert_eq!(h.ft8.stage, crate::ft8::Ft8Stage::Call);
        assert_eq!(h.ft8.peer_bytes(), b"W9XYZ");
        let p_w9_rr73 = ferrite_core::uft8::pack_standard(b"NQ6N", b"W9XYZ", b"RR73").unwrap();
        h.on_ft8_rx_ext(ferrite_core::uft8::Decoded { payload: p_w9_rr73, audio_hz: 1400, dt_ds: 0, snr_db: -7 }, slot0 + 12, false);
        assert!(h.pending_save.take().is_some(), "standalone QSO #2 must also stage SPI flash save");
        assert_eq!(h.store.count(), 2);
    }
}
