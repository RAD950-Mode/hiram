//! Flea-power BK4829 hardware FSK companion sync for two-radio full-duplex (FDX) satellite operation.
//!
//! Architecture:
//! - **Master (`FDX RX`)**: Runs continuous downlink RX (Dual-BK4829 Internal BFO for Linear SSB/CW, or FM).
//!   When entering `FDX RX`, stopping a knob trim (~300 ms debounce), changing transponder/mode/power, or on
//!   manual Sync, it briefly mutes RX audio (~145 ms) and transmits a 32-byte 2400 bps FSK burst on
//!   [`SYNC_FREQ`] (`433.920 MHz`, 70 cm amateur band across ITU Regions 1/2/3) using the spare BK4829's
//!   internal driver only (`DAC2 = 0 V`, external PA off, T/R relay unmoved = sub-milliwatt flea power).
//! - **Companion (`FDX TX`)**: Listens silently in BK4829 hardware FSK RX on [`SYNC_FREQ`] whenever unkeyed.
//!   Discovers up to [`MAX_PEERS`] nearby radios (by callsign + 16-bit UID hash), lets the operator pick and
//!   lock onto one Master radio, locally extrapolates Doppler from `up_freq` + `up_rate` (requiring no GPS lock
//!   or TLEs on the TX radio), and keys Polar SSB / CW / FM instantly on PTT while the Master stays 100% on RX.

use crate::freq::Freq10;

/// Default companion FSK sync frequency: 433.920 MHz (inside 70 cm amateur band in ITU Regions 1, 2, and 3;
/// well clear of the 145.8–146.0 and 435–438 MHz satellite sub-bands).
pub const SYNC_FREQ: Freq10 = 43_392_000;

/// Wire frame size in bytes (and 16-bit BK4829 FIFO words).
pub const LEN: usize = 32;
pub const WORDS: usize = LEN / 2;

/// Stock-verified BK4829 2400 bps FSK hardware parameters.
pub const FSK_REG58: u16 = 0x00C8;
pub const FSK_RATE_WORD: u16 = 0x60CA; // 2400 bps (2400 * 10.32444)
pub const FSK_TONE_GAIN: u8 = 0x2C;
pub const FSK_REG5C: u16 = 0x5625; // stock 0x5665 with HW CRC bit 6 cleared (we check CRC-16/CCITT-FALSE in bytes 30..32)
pub const FSK_PREAMBLE: u8 = 6;
/// Distinct 4-byte sync word ("HS" + alternating) so companion packets never collide with stock/bench FSK.
pub const FSK_SYNC: [u8; 4] = [0x48, 0x53, 0xA5, 0x5A];

pub const MAGIC0: u8 = b'H';
pub const MAGIC1: u8 = 1; // Hiram Sat Companion FSK protocol v1

/// Maximum nearby Master radios tracked simultaneously in the peer picker.
pub const MAX_PEERS: usize = 4;
/// Stale timeout for unlocked peers in the picker (ms).
pub const PEER_STALE_MS: u32 = 60_000;
/// Maximum Doppler linear extrapolation horizon from the last received packet (ms).
pub const MAX_EXTRAP_MS: u32 = 30_000;

/// Bit flags packed into [`SyncPacket::flags`].
pub const FLAG_LINEAR: u8 = 1 << 0;
pub const FLAG_CW: u8 = 1 << 1; // Linear: CW (1) vs SSB (0); FM: HD (1) vs FD (0)
pub const FLAG_PWR_SHIFT: u8 = 2;
pub const FLAG_PWR_MASK: u8 = 0b11 << FLAG_PWR_SHIFT;
pub const FLAG_TP_SHIFT: u8 = 4;
pub const FLAG_TP_MASK: u8 = 0b111 << FLAG_TP_SHIFT;
pub const FLAG_UHF_ONLY: u8 = 1 << 7;

/// RadioCmd::SatComp sub-commands (fits in 1 byte).
pub const CMD_OFF: u8 = 0;
pub const CMD_FDX_RX: u8 = 1;
pub const CMD_FDX_TX: u8 = 2;
pub const CMD_BURST_NOW: u8 = 3;

/// Companion operating role on a radio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompanionRole {
    /// Normal single-radio satellite mode.
    #[default]
    Off = 0,
    /// Master RX radio: continuous BFO/FM downlink RX + flea-power FSK sync bursts.
    FdxRx = 1,
    /// Follower TX radio: silent FSK RX peer tracker + instant Polar SSB/CW/FM PTT.
    FdxTx = 2,
}

/// One 32-byte flea-power FSK companion sync packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncPacket {
    /// 16-bit hash of the Master radio's unique ID (for unambiguous peer selection).
    pub sender_id: u16,
    /// Uppercase callsign (up to 6 ASCII bytes, space-padded; legal amateur ID + peer label).
    pub call: [u8; 6],
    /// NORAD catalog ID (e.g. 44909 for RS-44).
    pub norad: u32,
    /// Exact Doppler-corrected uplink frequency (10 Hz units).
    pub up_freq: Freq10,
    /// Exact Doppler-corrected downlink frequency (10 Hz units).
    pub down_freq: Freq10,
    /// Passband offset / trim (10 Hz units, signed).
    pub trim: i16,
    /// CTCSS/DCS access tone (0.1 Hz units; 0 for Linear transponders).
    pub tone: u16,
    /// Packed mode/power/transponder flags (`FLAG_*`).
    pub flags: u8,
    /// Monotonic sequence counter (wraps mod 256).
    pub seq: u8,
    /// Uplink Doppler drift rate in 0.1 Hz/s (signed) for local extrapolation without GPS/TLEs.
    pub up_rate: i16,
}

impl SyncPacket {
    pub fn linear(&self) -> bool {
        self.flags & FLAG_LINEAR != 0
    }
    pub fn cw(&self) -> bool {
        self.flags & FLAG_CW != 0
    }
    pub fn power(&self) -> u8 {
        ((self.flags & FLAG_PWR_MASK) >> FLAG_PWR_SHIFT).min(2)
    }
    pub fn tp(&self) -> u8 {
        (self.flags & FLAG_TP_MASK) >> FLAG_TP_SHIFT
    }

    pub fn pack_flags(linear: bool, cw: bool, power: u8, tp: u8, uhf_only: bool) -> u8 {
        (linear as u8)
            | ((cw as u8) << 1)
            | ((power.min(2) << FLAG_PWR_SHIFT) & FLAG_PWR_MASK)
            | ((tp.min(7) << FLAG_TP_SHIFT) & FLAG_TP_MASK)
            | ((uhf_only as u8) << 7)
    }

    pub fn pack_call(raw: &[u8]) -> [u8; 6] {
        let mut out = [b' '; 6];
        let mut i = 0;
        for &c in raw {
            if c == 0 || i >= 6 {
                break;
            }
            if c.is_ascii_graphic() {
                out[i] = c.to_ascii_uppercase();
                i += 1;
            }
        }
        out
    }

    pub fn call_str(&self) -> &[u8] {
        let mut n = self.call.len();
        while n > 0 && (self.call[n - 1] == b' ' || self.call[n - 1] == 0) {
            n -= 1;
        }
        &self.call[..n]
    }

    /// Locally extrapolate uplink frequency `elapsed_ms` after receiving this packet.
    /// `up_rate` is in `0.1 Hz/s`, `up_freq` is in `10 Hz` units (`100_000` `0.1 Hz*ms` per `Freq10` unit).
    pub fn extrapolated_up(&self, elapsed_ms: u32) -> Freq10 {
        if self.up_freq == 0 {
            return 0;
        }
        let dt = elapsed_ms.min(MAX_EXTRAP_MS) as i64;
        let num = self.up_rate as i64 * dt;
        let step = if num >= 0 { (num + 50_000) / 100_000 } else { (num - 50_000) / 100_000 };
        (self.up_freq as i64 + step).max(1) as Freq10
    }

    /// Encode into 32 bytes with trailing CRC-16/CCITT-FALSE.
    pub fn encode(&self) -> [u8; LEN] {
        let mut b = [0u8; LEN];
        b[0] = MAGIC0;
        b[1] = MAGIC1;
        b[2..4].copy_from_slice(&self.sender_id.to_le_bytes());
        b[4..10].copy_from_slice(&self.call);
        b[10..14].copy_from_slice(&self.norad.to_le_bytes());
        b[14..18].copy_from_slice(&self.up_freq.to_le_bytes());
        b[18..22].copy_from_slice(&self.down_freq.to_le_bytes());
        b[22..24].copy_from_slice(&self.trim.to_le_bytes());
        b[24..26].copy_from_slice(&self.tone.to_le_bytes());
        b[26] = self.flags;
        b[27] = self.seq;
        b[28..30].copy_from_slice(&self.up_rate.to_le_bytes());
        let c = crc16(&b[..30]);
        b[30..32].copy_from_slice(&c.to_le_bytes());
        b
    }

    /// Encode into 16 big-endian BK4829 FIFO words (high byte sent first).
    pub fn encode_words(&self) -> [u16; WORDS] {
        bytes_to_words(&self.encode())
    }

    /// Decode and validate magic, version, CRC-16, and plausible frequencies.
    pub fn decode(b: &[u8; LEN]) -> Option<Self> {
        if b[0] != MAGIC0 || b[1] != MAGIC1 {
            return None;
        }
        let want = u16::from_le_bytes([b[30], b[31]]);
        if crc16(&b[..30]) != want {
            return None;
        }
        let up_freq = u32::from_le_bytes([b[14], b[15], b[16], b[17]]);
        let down_freq = u32::from_le_bytes([b[18], b[19], b[20], b[21]]);
        if down_freq < 10_000_000 || down_freq > 130_000_000 {
            return None;
        }
        if up_freq != 0 && (up_freq < 10_000_000 || up_freq > 130_000_000) {
            return None;
        }
        let mut call = [b' '; 6];
        call.copy_from_slice(&b[4..10]);
        Some(Self {
            sender_id: u16::from_le_bytes([b[2], b[3]]),
            call,
            norad: u32::from_le_bytes([b[10], b[11], b[12], b[13]]),
            up_freq,
            down_freq,
            trim: i16::from_le_bytes([b[22], b[23]]),
            tone: u16::from_le_bytes([b[24], b[25]]),
            flags: b[26],
            seq: b[27],
            up_rate: i16::from_le_bytes([b[28], b[29]]),
        })
    }

    /// Decode from 16 big-endian BK4829 FIFO words.
    pub fn decode_words(w: &[u16; WORDS]) -> Option<Self> {
        Self::decode(&words_to_bytes(w))
    }
}

pub fn bytes_to_words(b: &[u8; LEN]) -> [u16; WORDS] {
    let mut w = [0u16; WORDS];
    for i in 0..WORDS {
        w[i] = u16::from_be_bytes([b[2 * i], b[2 * i + 1]]);
    }
    w
}

pub fn words_to_bytes(w: &[u16; WORDS]) -> [u8; LEN] {
    let mut b = [0u8; LEN];
    for i in 0..WORDS {
        let [hi, lo] = w[i].to_be_bytes();
        b[2 * i] = hi;
        b[2 * i + 1] = lo;
    }
    b
}

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF).
pub fn crc16(data: &[u8]) -> u16 {
    let mut c = 0xFFFFu16;
    for &byte in data {
        c ^= (byte as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}

/// Compact 16-bit non-zero sender ID derived from MCU unique ID (or callsign fallback).
pub fn sender_id_from_bytes(seed: &[u8]) -> u16 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in seed {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    let id = ((h ^ (h >> 16)) & 0xFFFF) as u16;
    if id == 0 { 1 } else { id }
}

/// One discovered Master RX radio heard over flea-power FSK.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Peer {
    pub active: bool,
    pub rssi: i16,
    pub last_ms: u32,
    pub pkt: SyncPacket,
}

/// Small fixed table of nearby Master radios heard by a Companion TX radio.
#[derive(Clone, Copy, Debug, Default)]
pub struct PeerTable {
    pub peers: [Peer; MAX_PEERS],
    /// Locked Master `sender_id` (`0` = unpaired, showing peer picker).
    pub locked: u16,
    /// Highlighted row in the peer picker.
    pub sel: u8,
}

impl PeerTable {
    pub const fn new() -> Self {
        Self {
            peers: [Peer { active: false, rssi: -127, last_ms: 0, pkt: SyncPacket { sender_id: 0, call: [b' '; 6], norad: 0, up_freq: 0, down_freq: 0, trim: 0, tone: 0, flags: 0, seq: 0, up_rate: 0 } }; MAX_PEERS],
            locked: 0,
            sel: 0,
        }
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// Record a freshly decoded packet. Returns `true` if it updated the currently locked peer.
    pub fn observe(&mut self, pkt: SyncPacket, rssi: i16, now_ms: u32) -> bool {
        if pkt.sender_id == 0 {
            return false;
        }
        // Update existing slot for this sender_id if present.
        if let Some(slot) = self.peers.iter_mut().find(|p| p.active && p.pkt.sender_id == pkt.sender_id) {
            slot.pkt = pkt;
            slot.rssi = rssi;
            slot.last_ms = now_ms;
            return self.locked == pkt.sender_id;
        }
        // Otherwise insert into first empty slot, or evict oldest unlocked peer.
        let idx = self
            .peers
            .iter()
            .position(|p| !p.active)
            .or_else(|| {
                self.peers
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.pkt.sender_id != self.locked)
                    .max_by_key(|(_, p)| now_ms.wrapping_sub(p.last_ms))
                    .map(|(i, _)| i)
            });
        if let Some(i) = idx {
            self.peers[i] = Peer { active: true, rssi, last_ms: now_ms, pkt };
        }
        self.locked == pkt.sender_id
    }

    /// Expire unlocked peers not heard within [`PEER_STALE_MS`].
    pub fn prune(&mut self, now_ms: u32) {
        for p in &mut self.peers {
            if p.active && p.pkt.sender_id != self.locked && now_ms.wrapping_sub(p.last_ms) > PEER_STALE_MS {
                p.active = false;
            }
        }
        let n = self.count();
        if n == 0 {
            self.sel = 0;
        } else if self.sel as usize >= n {
            self.sel = (n - 1) as u8;
        }
    }

    pub fn count(&self) -> usize {
        self.peers.iter().filter(|p| p.active).count()
    }

    pub fn nth(&self, i: usize) -> Option<&Peer> {
        self.peers.iter().filter(|p| p.active).nth(i)
    }

    pub fn locked_peer(&self) -> Option<&Peer> {
        if self.locked == 0 {
            return None;
        }
        self.peers.iter().find(|p| p.active && p.pkt.sender_id == self.locked)
    }

    pub fn lock_selected(&mut self) -> Option<u16> {
        let id = self.nth(self.sel as usize)?.pkt.sender_id;
        self.locked = id;
        Some(id)
    }

    pub fn unlock(&mut self) {
        self.locked = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_packet_roundtrip_and_crc() {
        let pkt = SyncPacket {
            sender_id: 0x3A7C,
            call: SyncPacket::pack_call(b"nq6n"),
            norad: 44_909,
            up_freq: 14_596_524,
            down_freq: 43_564_012,
            trim: 1240,
            tone: 0,
            flags: SyncPacket::pack_flags(true, false, 2, 0, false),
            seq: 42,
            up_rate: -1185,
        };
        assert_eq!(pkt.call_str(), b"NQ6N");
        assert!(pkt.linear());
        assert!(!pkt.cw());
        assert_eq!(pkt.power(), 2);

        let words = pkt.encode_words();
        assert_eq!(SyncPacket::decode_words(&words), Some(pkt));

        // Flip any bit -> CRC must reject.
        let mut bad = words;
        bad[5] ^= 0x0010;
        assert_eq!(SyncPacket::decode_words(&bad), None);
    }

    #[test]
    fn doppler_extrapolation() {
        let pkt = SyncPacket { up_freq: 14_596_500, up_rate: -1205, ..Default::default() };
        // -120.5 Hz/s over 10 s = -1205 Hz = -120.5 Freq10 units -> -121 rounded
        assert_eq!(pkt.extrapolated_up(10_000), 14_596_500 - 121);
        // Positive rate: +85.0 Hz/s over 4 s = +340 Hz = +34 Freq10 units
        let pkt2 = SyncPacket { up_freq: 43_525_000, up_rate: 850, ..Default::default() };
        assert_eq!(pkt2.extrapolated_up(4_000), 43_525_034);
        // Capped at MAX_EXTRAP_MS (30 s)
        assert_eq!(pkt2.extrapolated_up(90_000), pkt2.extrapolated_up(MAX_EXTRAP_MS));
    }

    #[test]
    fn peer_table_discover_lock_and_update() {
        let mut t = PeerTable::new();
        let p1 = SyncPacket { sender_id: 0x1111, call: SyncPacket::pack_call(b"NQ6N"), down_freq: 43_564_000, up_freq: 14_596_500, seq: 1, ..Default::default() };
        let p2 = SyncPacket { sender_id: 0x2222, call: SyncPacket::pack_call(b"W1AW"), down_freq: 43_680_000, up_freq: 14_585_000, seq: 1, ..Default::default() };
        assert!(!t.observe(p1, -55, 1000));
        assert!(!t.observe(p2, -72, 1500));
        assert_eq!(t.count(), 2);
        t.sel = 0;
        assert_eq!(t.lock_selected(), Some(0x1111));
        assert_eq!(t.locked_peer().unwrap().pkt.call_str(), b"NQ6N");

        // Update from locked peer returns true; update from other peer returns false.
        let p1_new = SyncPacket { trim: 500, up_freq: 14_596_000, seq: 2, ..p1 };
        assert!(t.observe(p1_new, -52, 2000));
        assert!(!t.observe(p2, -70, 2100));
        assert_eq!(t.locked_peer().unwrap().pkt.trim, 500);

        // Stale prune drops unlocked p2 after PEER_STALE_MS, keeps locked p1.
        t.prune(2100 + PEER_STALE_MS + 1);
        assert_eq!(t.count(), 1);
        assert!(t.locked_peer().is_some());
    }
}
