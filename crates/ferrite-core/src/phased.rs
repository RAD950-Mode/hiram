//! Narrowband complex I/Q digital down-converter (DDC) and timestamped packetizer for
//! multi-radio HF / 630m phased-array reception over Bluetooth BLE or USB serial.
//!
//! Runs inside the shared `Decoder` union (`0 B` extra static RAM) on 24 kHz SSB audio
//! from the SI4732 (with AGC frozen so element amplitudes stay linear):
//! - Quadrature NCO mixes `center_hz` (default 1,200 Hz) to DC baseband.
//! - 2-stage decimation (`÷48` → `500 sps`, `±250 Hz` BW, or `÷24` → `1,000 sps`, `±500 Hz` BW).
//! - Packs `BLOCK_SAMPLES` (32) complex `(I: i8, Q: i8)` samples with a 10-byte header
//!   (`seq: u16`, `t_us: u32`, `center_hz: u16`, `rate_hz: u16`) = **74 bytes / packet**.
//! - At 500 sps, packet rate is `15.625 Hz` = **`1,156 B/s`**, fitting cleanly over BT513 BLE UART.

/// Input sample rate from the radio's ADC/DSP task (Hz).
pub const IN_RATE_HZ: u32 = 24_000;
/// Number of complex `(I, Q)` samples per uncompressed 8-bit wire packet.
pub const BLOCK_SAMPLES: usize = 32;
/// Number of complex `(I, Q)` samples per 4-bit Block-Floating-Point (BFP4) wire packet.
/// 64 samples × (4-bit I + 4-bit Q) = 64 bytes -> fits inside the exact same 76-byte `PACKET_BYTES`!
pub const BLOCK_SAMPLES_BFP4: usize = 64;
/// Top bit of `rate_hz` wire field: `1` = 64-sample BFP4 packet (`bits 8..14 = scale 1..127`, `bits 0..7 = rate/10`).
pub const RATE_FLAG_BFP4: u16 = 0x8000;
/// A single, atomically comparable DSP configuration. Bit 15 of the center field
/// identifies the destination. The rate field preserves the BFP4 wire flag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stream(u32);

impl Stream {
    pub const OFF: Self = Self(0);

    pub fn start(center: u16, rate: u16, bt: bool) -> Self {
        Self(u32::from(center.clamp(300, 2500)) | ((bt as u32) << 15) | (u32::from(rate) << 16))
    }

    pub fn over_bt(self) -> bool { self.0 & 0x8000 != 0 }
    pub fn center(self) -> u16 { self.0 as u16 & 0x7fff }
    pub fn rate(self) -> u16 { (self.0 >> 16) as u16 }
    pub fn word(self) -> u32 { self.0 }

    /// Submit one change at a time. A full queue leaves the desired change pending.
    /// Return true only when the requested stream is actually ready for forwarding.
    pub fn reconcile(self, sent: &mut Self, applied: u32, enqueue: impl FnOnce(Self) -> bool) -> bool {
        if sent.0 != applied {
            return false;
        }
        if *sent != self {
            if enqueue(self) {
                *sent = self;
            }
            return false;
        }
        self != Self::OFF
    }
}

#[test]
fn stream_stop_survives_backpressure_and_inflight_start() {
    let a = Stream::start(1200, 500 | RATE_FLAG_BFP4, true);
    let b = Stream::start(1200, 500 | RATE_FLAG_BFP4, false);
    assert_ne!(a, b);
    assert_eq!((a.center(), a.rate()), (1200, 500 | RATE_FLAG_BFP4));
    let mut sent = Stream::OFF;
    assert!(!a.reconcile(&mut sent, 0, |_| false));
    assert_eq!(sent, Stream::OFF);
    assert!(!a.reconcile(&mut sent, 0, |_| true));
    assert!(!Stream::OFF.reconcile(&mut sent, 0, |_| panic!()));
    assert!(!Stream::OFF.reconcile(&mut sent, a.word(), |_| false));
    assert_eq!(sent, a);
    assert!(!Stream::OFF.reconcile(&mut sent, a.word(), |_| true));
    assert!(!b.reconcile(&mut sent, a.word(), |_| panic!()));
    assert!(!b.reconcile(&mut sent, 0, |_| true));
    assert!(b.reconcile(&mut sent, b.word(), |_| panic!()));
}

/// Wire packet header size in bytes (`seq:u16`, `t_us:u32`, `center_hz:u16`, `rate_word:u16`, `flags:u16`).
pub const HEADER_BYTES: usize = 12;
/// Total wire packet size in bytes (`12 + 64 = 76 B` for both 32-sample 8-bit and 64-sample BFP4).
pub const PACKET_BYTES: usize = HEADER_BYTES + BLOCK_SAMPLES * 2;

/// Inline per-packet node telemetry flags (`IqPacket::flags`):
/// - Bits `0..2`: GNSS PNT fix kind (`0` = off/no fix, `1` = searching, `2` = 2D, `3` = 3D)
/// - Bits `2..6`: GNSS satellites used (`0..=15`)
/// - Bit `6`: AGC locked to Fixed (`1..=26`), `0` = Auto AGC
/// - Bit `7`: RF/ADC clip detected in this 32-sample block (`|I| >= 126` or `|Q| >= 126`)
/// - Bit `8`: Speaker muted
/// - Bit `9`: Host Reference Beacon lock bit echoed back by node
/// - Bit `10`: Radio TX-keyed / blanked
/// - Bit `11`: GNSS Stationary Kalman model active
/// - Bits `12..16`: Battery level (`0..=15`, ~6.7% per step)
pub const FLAG_AGC_FIXED: u16 = 1 << 6;
pub const FLAG_CLIPPED: u16 = 1 << 7;
pub const FLAG_MUTED: u16 = 1 << 8;
pub const FLAG_REF_LOCK: u16 = 1 << 9;
pub const FLAG_TX_BLANK: u16 = 1 << 10;
pub const FLAG_GPS_STAT: u16 = 1 << 11;

/// Pack node telemetry into the 16-bit inline `IqPacket::flags` word.
#[allow(clippy::too_many_arguments)]
#[inline]
pub const fn pack_flags(
    pnt_fix: u8,
    sats: u8,
    agc_fixed: bool,
    clipped: bool,
    muted: bool,
    ref_lock: bool,
    tx_blank: bool,
    gps_stat: bool,
    batt_pct: u8,
) -> u16 {
    let f = (pnt_fix & 0x03) as u16;
    let s = ((if sats > 15 { 15 } else { sats }) as u16) << 2;
    let b = (((batt_pct as u16) * 15 / 100) & 0x0F) << 12;
    f | s
        | if agc_fixed { FLAG_AGC_FIXED } else { 0 }
        | if clipped { FLAG_CLIPPED } else { 0 }
        | if muted { FLAG_MUTED } else { 0 }
        | if ref_lock { FLAG_REF_LOCK } else { 0 }
        | if tx_blank { FLAG_TX_BLANK } else { 0 }
        | if gps_stat { FLAG_GPS_STAT } else { 0 }
        | b
}

/// Quarter-wave sine table (65 entries, Q15: `sin(i * pi / 128) * 32767`).
#[cfg_attr(target_os = "none", link_section = ".rodata.phased_sin")]
static SIN_Q15: [i16; 65] = [
        0,   804,  1608,  2410,  3212,  4011,  4808,  5602,
     6393,  7179,  7962,  8739,  9512, 10278, 11039, 11793,
    12539, 13279, 14010, 14732, 15446, 16151, 16846, 17530,
    18204, 18868, 19519, 20159, 20787, 21403, 22005, 22594,
    23170, 23731, 24279, 24811, 25329, 25832, 26319, 26790,
    27245, 27683, 28105, 28510, 28898, 29268, 29621, 29956,
    30273, 30571, 30852, 31113, 31356, 31580, 31785, 31971,
    32137, 32285, 32412, 32521, 32609, 32678, 32728, 32757,
    32767,
];

/// Fast Q15 `(cos, sin)` from a 32-bit phase accumulator (`0..2^32` = `0..2π`).
#[inline]
pub fn cos_sin_q15(phase: u32) -> (i16, i16) {
    let idx = (phase >> 24) as usize; // 0..255
    let sin_v = sin_u8(idx);
    let cos_v = sin_u8((idx + 64) & 0xFF);
    (cos_v, sin_v)
}

#[inline]
fn sin_u8(idx: usize) -> i16 {
    match idx {
        0..=64 => SIN_Q15[idx],
        65..=128 => SIN_Q15[128 - idx],
        129..=192 => -SIN_Q15[idx - 128],
        _ => -SIN_Q15[256 - idx],
    }
}

/// Decoded/encoded timestamped narrowband I/Q block for multi-radio phased-array transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IqPacket {
    /// Wrapping packet sequence counter (detects BLE/USB drops).
    pub seq: u16,
    /// Microsecond timestamp of sample 0 (GPS-1PPS disciplined when locked).
    pub t_us: u32,
    /// Audio passband center frequency mixed to DC (Hz).
    pub center_hz: u16,
    /// Output complex sample rate (Hz; 250/500 for BLE, 1000 for USB).
    pub rate_hz: u16,
    /// Inline node telemetry bitfield (PNT fix/sats, AGC fixed, RF clip, mute, ref lock, TX blank, battery).
    pub flags: u16,
    /// Interleaved `(I, Q)` 8-bit signed baseband samples.
    pub iq: [(i8, i8); BLOCK_SAMPLES],
}

impl IqPacket {
    /// Serialize into a 76-byte little-endian wire buffer.
    pub fn encode(&self, out: &mut [u8; PACKET_BYTES]) {
        out[0..2].copy_from_slice(&self.seq.to_le_bytes());
        out[2..6].copy_from_slice(&self.t_us.to_le_bytes());
        out[6..8].copy_from_slice(&self.center_hz.to_le_bytes());
        out[8..10].copy_from_slice(&self.rate_hz.to_le_bytes());
        out[10..12].copy_from_slice(&self.flags.to_le_bytes());
        for (k, &(i, q)) in self.iq.iter().enumerate() {
            out[HEADER_BYTES + 2 * k] = i as u8;
            out[HEADER_BYTES + 2 * k + 1] = q as u8;
        }
    }

    /// Deserialize from a 76-byte little-endian wire buffer.
    pub fn decode(src: &[u8]) -> Option<Self> {
        if src.len() < PACKET_BYTES {
            return None;
        }
        let seq = u16::from_le_bytes([src[0], src[1]]);
        let t_us = u32::from_le_bytes([src[2], src[3], src[4], src[5]]);
        let center_hz = u16::from_le_bytes([src[6], src[7]]);
        let rate_hz = u16::from_le_bytes([src[8], src[9]]);
        let flags = u16::from_le_bytes([src[10], src[11]]);
        let mut iq = [(0i8, 0i8); BLOCK_SAMPLES];
        for (k, slot) in iq.iter_mut().enumerate() {
            *slot = (src[HEADER_BYTES + 2 * k] as i8, src[HEADER_BYTES + 2 * k + 1] as i8);
        }
        Some(Self { seq, t_us, center_hz, rate_hz, flags, iq })
    }
}

/// Quantize one signed `i8` sample into a 4-bit signed integer (`-7..=+7`) scaled by `scale` (`1..=127`).
#[inline]
fn quant4(v: i8, scale: i32) -> i8 {
    let x = v as i32 * 7;
    let rounded = if x >= 0 { (x + scale / 2) / scale } else { (x - scale / 2) / scale };
    rounded.clamp(-7, 7) as i8
}

/// Sign-extend a 4-bit two's-complement nibble (`0..=15`) to `-8..=+7`.
#[inline]
fn sext4(n: u8) -> i8 {
    let v = (n & 0x0F) as i8;
    if v >= 8 { v - 16 } else { v }
}

/// Encode 64 complex `(I, Q)` samples into a 76-byte 4-bit Block-Floating-Point (`BFP4`) packet.
/// Header bytes `8..10` carry `RATE_FLAG_BFP4 | ((scale & 0x7F) << 8) | ((rate_hz / 10) & 0xFF)`.
pub fn encode_bfp4(
    seq: u16,
    t_us: u32,
    center_hz: u16,
    rate_hz: u16,
    flags: u16,
    samples: &[(i8, i8); BLOCK_SAMPLES_BFP4],
    out: &mut [u8; PACKET_BYTES],
) -> u8 {
    let mut peak = 1u8;
    for &(i, q) in samples {
        peak = peak.max(i.unsigned_abs()).max(q.unsigned_abs());
    }
    let scale = peak.clamp(1, 127);
    let rate_word = RATE_FLAG_BFP4 | ((scale as u16) << 8) | ((rate_hz / 10).min(255));
    out[0..2].copy_from_slice(&seq.to_le_bytes());
    out[2..6].copy_from_slice(&t_us.to_le_bytes());
    out[6..8].copy_from_slice(&center_hz.to_le_bytes());
    out[8..10].copy_from_slice(&rate_word.to_le_bytes());
    out[10..12].copy_from_slice(&flags.to_le_bytes());
    let sc = scale as i32;
    for (k, &(i, q)) in samples.iter().enumerate() {
        let qi = (quant4(i, sc) as u8) & 0x0F;
        let qq = (quant4(q, sc) as u8) & 0x0F;
        out[HEADER_BYTES + k] = (qi << 4) | qq;
    }
    peak
}

/// Decode a 76-byte 4-bit BFP packet into `(seq, t_us, center_hz, rate_hz, flags, scale, iq[64])`.
pub fn decode_bfp4(src: &[u8]) -> Option<(u16, u32, u16, u16, u16, u8, [(i8, i8); BLOCK_SAMPLES_BFP4])> {
    if src.len() < PACKET_BYTES {
        return None;
    }
    let rate_word = u16::from_le_bytes([src[8], src[9]]);
    if (rate_word & RATE_FLAG_BFP4) == 0 {
        return None;
    }
    let seq = u16::from_le_bytes([src[0], src[1]]);
    let t_us = u32::from_le_bytes([src[2], src[3], src[4], src[5]]);
    let center_hz = u16::from_le_bytes([src[6], src[7]]);
    let scale = (((rate_word >> 8) & 0x7F) as u8).max(1);
    let rate_hz = (rate_word & 0xFF) * 10;
    let flags = u16::from_le_bytes([src[10], src[11]]);
    let mut iq = [(0i8, 0i8); BLOCK_SAMPLES_BFP4];
    let sc = scale as i32;
    for (k, slot) in iq.iter_mut().enumerate() {
        let b = src[HEADER_BYTES + k];
        let qi = sext4(b >> 4) as i32;
        let qq = sext4(b & 0x0F) as i32;
        let ri = ((qi * sc + if qi >= 0 { 3 } else { -3 }) / 7).clamp(-127, 127) as i8;
        let rq = ((qq * sc + if qq >= 0 { 3 } else { -3 }) / 7).clamp(-127, 127) as i8;
        *slot = (ri, rq);
    }
    Some((seq, t_us, center_hz, rate_hz, flags, scale, iq))
}

/// Fixed-point quadrature DDC + 2-stage CIC decimator (`~210 B` total state inside shared `Decoder` union).
pub struct PhasedDdc {
    center_hz: u16,
    rate_hz: u16,
    bfp4: bool,
    decim: u16,
    phase: u32,
    phase_inc: u32,
    /// Stage-1 CIC integrators (I, Q).
    int1_i: i64,
    int1_q: i64,
    int2_i: i64,
    int2_q: i64,
    /// Stage-2 CIC comb delays (I, Q).
    comb1_i: i64,
    comb1_q: i64,
    comb2_i: i64,
    comb2_q: i64,
    dec_cnt: u16,
    /// Right-shift scaling for 2nd-order CIC gain (`decim^2 * 32768 / 127`).
    shift: u8,
    seq: u16,
    buf: [(i8, i8); BLOCK_SAMPLES_BFP4],
    buf_n: u8,
    block_t_us: u32,
}

impl PhasedDdc {
    /// Create a new DDC at `center_hz` (Hz) and `rate_hz` (`250` BLE, `500` BLE/USB, `1000` USB).
    /// Setting bit 15 (`RATE_FLAG_BFP4`) in `rate_hz` enables 64-sample 4-bit BFP compression.
    pub const fn new(center_hz: u16, rate_hz: u16) -> Self {
        let bfp4 = (rate_hz & RATE_FLAG_BFP4) != 0;
        let raw_rate = rate_hz & !RATE_FLAG_BFP4;
        let rate = if raw_rate >= 1000 {
            1000
        } else if raw_rate >= 500 {
            500
        } else {
            250
        };
        let decim = (IN_RATE_HZ / rate as u32) as u16; // 96 @ 250 Hz, 48 @ 500 Hz, 24 @ 1000 Hz
        // phase_inc = round(center_hz * 2^32 / 24_000)
        let phase_inc = (((center_hz as u64) << 32) / IN_RATE_HZ as u64) as u32;
        // 2nd-order CIC DC gain = decim^2 (9216 @ 250 Hz, 2304 @ 500 Hz, 576 @ 1000 Hz), mixed by Q15 (~32768/2).
        // Bench-measured on RT-950 Pro SI4732 SSB (AVC ON): >> 31/29/27 saturated band noise at rms ~0.85 and clipped
        // >85% of packets on strong local carriers. Shifting +2 bits (-12 dB: >> 33/31/29) puts band noise cleanly at
        // rms ~0.21 and strong carriers at ~0.35..0.65 with zero clipping and linear phase/amplitude for MVDR/Ref Lock.
        let shift = if decim >= 96 {
            33
        } else if decim >= 48 {
            31
        } else {
            29
        };
        Self {
            center_hz,
            rate_hz: rate,
            bfp4,
            decim,
            phase: 0,
            phase_inc,
            int1_i: 0,
            int1_q: 0,
            int2_i: 0,
            int2_q: 0,
            comb1_i: 0,
            comb1_q: 0,
            comb2_i: 0,
            comb2_q: 0,
            dec_cnt: 0,
            shift,
            seq: 0,
            buf: [(0, 0); BLOCK_SAMPLES_BFP4],
            buf_n: 0,
            block_t_us: 0,
        }
    }

    pub const fn center_hz(&self) -> u16 {
        self.center_hz
    }

    pub const fn rate_hz(&self) -> u16 {
        self.rate_hz
    }

    pub const fn is_bfp4(&self) -> bool {
        self.bfp4
    }

    /// Feed a block of 24 kHz real audio samples starting at microsecond timestamp `t0_us`.
    /// Calls `on_packet` whenever 32 complex baseband samples are ready (legacy uncompressed path).
    pub fn push(&mut self, samples: &[i16], t0_us: u32, mut on_packet: impl FnMut(&IqPacket)) {
        for (idx, &s) in samples.iter().enumerate() {
            let (c, sn) = cos_sin_q15(self.phase);
            self.phase = self.phase.wrapping_add(self.phase_inc);
            let x = s as i64;
            let mi = x * (c as i64);
            let mq = -x * (sn as i64);

            self.int1_i = self.int1_i.wrapping_add(mi);
            self.int1_q = self.int1_q.wrapping_add(mq);
            self.int2_i = self.int2_i.wrapping_add(self.int1_i);
            self.int2_q = self.int2_q.wrapping_add(self.int1_q);

            self.dec_cnt += 1;
            if self.dec_cnt >= self.decim {
                self.dec_cnt = 0;
                let d1_i = self.int2_i.wrapping_sub(self.comb1_i);
                let d1_q = self.int2_q.wrapping_sub(self.comb1_q);
                self.comb1_i = self.int2_i;
                self.comb1_q = self.int2_q;

                let d2_i = d1_i.wrapping_sub(self.comb2_i);
                let d2_q = d1_q.wrapping_sub(self.comb2_q);
                self.comb2_i = d1_i;
                self.comb2_q = d1_q;

                let oi = (d2_i >> self.shift).clamp(-127, 127) as i8;
                let oq = (d2_q >> self.shift).clamp(-127, 127) as i8;

                if self.buf_n == 0 {
                    let dt_us = ((idx as u64) * 1_000_000 / IN_RATE_HZ as u64) as u32;
                    self.block_t_us = t0_us.wrapping_add(dt_us);
                }
                self.buf[self.buf_n as usize] = (oi, oq);
                self.buf_n += 1;
                if self.buf_n as usize == BLOCK_SAMPLES {
                    let mut iq = [(0i8, 0i8); BLOCK_SAMPLES];
                    iq.copy_from_slice(&self.buf[..BLOCK_SAMPLES]);
                    let mut clipped = false;
                    for &(bi, bq) in &iq {
                        if bi.saturating_abs() >= 126 || bq.saturating_abs() >= 126 {
                            clipped = true;
                            break;
                        }
                    }
                    let pkt = IqPacket {
                        seq: self.seq,
                        t_us: self.block_t_us,
                        center_hz: self.center_hz,
                        rate_hz: self.rate_hz,
                        flags: if clipped { FLAG_CLIPPED } else { 0 },
                        iq,
                    };
                    self.seq = self.seq.wrapping_add(1);
                    self.buf_n = 0;
                    on_packet(&pkt);
                }
            }
        }
    }

    /// Feed a block of 24 kHz real audio samples and emit ready 76-byte wire packets directly
    /// (32-sample 8-bit when `!bfp4`, or 64-sample 4-bit BFP when `bfp4`), along with block peak.
    pub fn push_wire(
        &mut self,
        samples: &[i16],
        t0_us: u32,
        extra_flags: u16,
        mut on_wire: impl FnMut(&[u8; PACKET_BYTES], u8),
    ) {
        let target_n = if self.bfp4 { BLOCK_SAMPLES_BFP4 } else { BLOCK_SAMPLES };
        for (idx, &s) in samples.iter().enumerate() {
            let (c, sn) = cos_sin_q15(self.phase);
            self.phase = self.phase.wrapping_add(self.phase_inc);
            let x = s as i64;
            let mi = x * (c as i64);
            let mq = -x * (sn as i64);

            self.int1_i = self.int1_i.wrapping_add(mi);
            self.int1_q = self.int1_q.wrapping_add(mq);
            self.int2_i = self.int2_i.wrapping_add(self.int1_i);
            self.int2_q = self.int2_q.wrapping_add(self.int1_q);

            self.dec_cnt += 1;
            if self.dec_cnt >= self.decim {
                self.dec_cnt = 0;
                let d1_i = self.int2_i.wrapping_sub(self.comb1_i);
                let d1_q = self.int2_q.wrapping_sub(self.comb1_q);
                self.comb1_i = self.int2_i;
                self.comb1_q = self.int2_q;

                let d2_i = d1_i.wrapping_sub(self.comb2_i);
                let d2_q = d1_q.wrapping_sub(self.comb2_q);
                self.comb2_i = d1_i;
                self.comb2_q = d1_q;

                let oi = (d2_i >> self.shift).clamp(-127, 127) as i8;
                let oq = (d2_q >> self.shift).clamp(-127, 127) as i8;

                if self.buf_n == 0 {
                    let dt_us = ((idx as u64) * 1_000_000 / IN_RATE_HZ as u64) as u32;
                    self.block_t_us = t0_us.wrapping_add(dt_us);
                }
                self.buf[self.buf_n as usize] = (oi, oq);
                self.buf_n += 1;
                if self.buf_n as usize == target_n {
                    let mut pk = 0u8;
                    for &(bi, bq) in &self.buf[..target_n] {
                        pk = pk.max(bi.unsigned_abs()).max(bq.unsigned_abs());
                    }
                    let flags = extra_flags | if pk >= 126 { FLAG_CLIPPED } else { 0 };
                    let mut wire = [0u8; PACKET_BYTES];
                    if self.bfp4 {
                        encode_bfp4(self.seq, self.block_t_us, self.center_hz, self.rate_hz, flags, &self.buf, &mut wire);
                    } else {
                        wire[0..2].copy_from_slice(&self.seq.to_le_bytes());
                        wire[2..6].copy_from_slice(&self.block_t_us.to_le_bytes());
                        wire[6..8].copy_from_slice(&self.center_hz.to_le_bytes());
                        wire[8..10].copy_from_slice(&self.rate_hz.to_le_bytes());
                        wire[10..12].copy_from_slice(&flags.to_le_bytes());
                        for (k, &(bi, bq)) in self.buf[..BLOCK_SAMPLES].iter().enumerate() {
                            wire[HEADER_BYTES + 2 * k] = bi as u8;
                            wire[HEADER_BYTES + 2 * k + 1] = bq as u8;
                        }
                    }
                    self.seq = self.seq.wrapping_add(1);
                    self.buf_n = 0;
                    on_wire(&wire, pk);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_round_trip_and_size() {
        assert_eq!(PACKET_BYTES, 76);
        let mut iq = [(0i8, 0i8); BLOCK_SAMPLES];
        for (k, slot) in iq.iter_mut().enumerate() {
            *slot = ((k as i8) * 3 - 40, 50 - (k as i8) * 2);
        }
        let flags = pack_flags(3, 11, true, true, true, true, false, true, 85);
        let pkt = IqPacket { seq: 1234, t_us: 987_654_321, center_hz: 1200, rate_hz: 500, flags, iq };
        let mut wire = [0u8; PACKET_BYTES];
        pkt.encode(&mut wire);
        let dec = IqPacket::decode(&wire).expect("decode");
        assert_eq!(dec, pkt);
        assert_eq!(dec.flags & 0x03, 3);
        assert_eq!((dec.flags >> 2) & 0x0F, 11);
        assert_ne!(dec.flags & FLAG_CLIPPED, 0);
        assert_ne!(dec.flags & FLAG_AGC_FIXED, 0);
    }

    #[test]
    fn ddc_preserves_phase_and_rejects_out_of_band() {
        let mut ddc = PhasedDdc::new(1200, 500);
        // Feed 0.2 s of a pure 1250 Hz tone (+50 Hz offset from 1200 Hz) at 24 kHz
        let n = 4800usize;
        let mut pcm = [0i16; 192];
        let mut out_iq = std::vec::Vec::new();
        for start in (0..n).step_by(192) {
            for (j, s) in pcm.iter_mut().enumerate() {
                let t = (start + j) as f64 / IN_RATE_HZ as f64;
                *s = ((2.0 * core::f64::consts::PI * 1250.0 * t).sin() * 1500.0) as i16;
            }
            let t0_us = (start as u64 * 1_000_000 / IN_RATE_HZ as u64) as u32;
            ddc.push(&pcm, t0_us, |pkt| {
                out_iq.extend_from_slice(&pkt.iq);
            });
        }
        assert!(out_iq.len() >= 64);
        // Check phase rotation per sample after CIC settle: +50 Hz @ 500 sps = +2π/10 = +36°/sample
        let mut mean_re = 0.0f64;
        let mut mean_im = 0.0f64;
        for w in out_iq[16..].windows(2) {
            let (i0, q0) = (w[0].0 as f64, w[0].1 as f64);
            let (i1, q1) = (w[1].0 as f64, w[1].1 as f64);
            // z1 * conj(z0)
            mean_re += i1 * i0 + q1 * q0;
            mean_im += q1 * i0 - i1 * q0;
        }
        let deg_per_samp = mean_im.atan2(mean_re).to_degrees();
        assert!((deg_per_samp - 36.0).abs() < 2.0, "expected +36 deg/samp, got {deg_per_samp:.2}");

        // Out-of-band tone at 2200 Hz (+1000 Hz = 2x Nyquist) should be strongly attenuated (>35 dB)
        let mut ddc_oob = PhasedDdc::new(1200, 500);
        let mut oob_iq = std::vec::Vec::new();
        for start in (0..n).step_by(192) {
            for (j, s) in pcm.iter_mut().enumerate() {
                let t = (start + j) as f64 / IN_RATE_HZ as f64;
                *s = ((2.0 * core::f64::consts::PI * 2200.0 * t).sin() * 1500.0) as i16;
            }
            ddc_oob.push(&pcm, 0, |pkt| {
                oob_iq.extend_from_slice(&pkt.iq);
            });
        }
        // Ignore the first 4 output samples (2-stage CIC step-response transient)
        let oob_peak = oob_iq[4..].iter().fold(0i32, |m, &(i, q)| m.max((i as i32).abs()).max((q as i32).abs()));
        assert!(oob_peak <= 2, "expected steady-state out-of-band peak <= 2, got {oob_peak}");
    }

    #[test]
    fn bfp4_64_sample_round_trip_and_sqnr() {
        let mut samples = [(0i8, 0i8); BLOCK_SAMPLES_BFP4];
        for (k, slot) in samples.iter_mut().enumerate() {
            let ph = 2.0 * core::f64::consts::PI * 50.0 * (k as f64) / 500.0;
            *slot = ((ph.cos() * 80.0) as i8, (ph.sin() * 80.0) as i8);
        }
        let mut wire = [0u8; PACKET_BYTES];
        let pk = encode_bfp4(77, 123_456, 1200, 500, FLAG_AGC_FIXED | FLAG_MUTED, &samples, &mut wire);
        assert_eq!(pk, 80);
        let (seq, t_us, center, rate, flags, scale, dec) = decode_bfp4(&wire).expect("bfp4 decode");
        assert_eq!((seq, t_us, center, rate, scale), (77, 123_456, 1200, 500, 80));
        assert_ne!(flags & FLAG_MUTED, 0);

        let mut sig_p = 0.0f64;
        let mut err_p = 0.0f64;
        for (a, b) in samples.iter().zip(dec.iter()) {
            sig_p += (a.0 as f64).powi(2) + (a.1 as f64).powi(2);
            err_p += ((a.0 - b.0) as f64).powi(2) + ((a.1 - b.1) as f64).powi(2);
        }
        let sqnr = 10.0 * (sig_p / err_p.max(1e-9)).log10();
        assert!(sqnr > 22.0, "expected BFP4 SQNR > 22 dB, got {sqnr:.2} dB");

        // Also verify PhasedDdc::push_wire in BFP4 mode produces 64-sample BFP4 packets
        let mut ddc = PhasedDdc::new(1200, 500 | RATE_FLAG_BFP4);
        assert!(ddc.is_bfp4());
        assert_eq!(ddc.rate_hz(), 500);
        let mut pcm = [0i16; 192];
        let mut got = 0usize;
        for start in (0..4800).step_by(192) {
            for (j, s) in pcm.iter_mut().enumerate() {
                let t = (start + j) as f64 / IN_RATE_HZ as f64;
                *s = ((2.0 * core::f64::consts::PI * 1250.0 * t).sin() * 1500.0) as i16;
            }
            ddc.push_wire(&pcm, 0, FLAG_AGC_FIXED, |w, _| {
                assert!(decode_bfp4(w).is_some());
                got += 1;
            });
        }
        assert!(got >= 1);
    }
}
