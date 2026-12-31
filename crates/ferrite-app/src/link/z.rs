//! LINK-51 (decision 286): link compression, one shared block for the one session that asked first. Frames on the
//! owning port go through here: out, each frame's payload is coded with the radio-to-PC window and sent as a `Z`
//! frame (type 0x7D, 0xFD for an answer: the inner type, the frame count, the coded bytes) when that is shorter,
//! else plain; in, `Z` frames are decoded with the PC-to-radio window and handed on plain. Every frame either way,
//! plain or coded, goes into its direction's window and count, so a lost one shows as a count that doesn't match:
//! the frame is dropped, and the PC starts over with a `HELLO`, which resets both ends (as does every `HELLO` answer).

use crate::term::Sink;
use ferrite_core::link::{self as wire, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::linkz::{LzDec, LzEnc, DOWN, UP};

/// A `Z` frame's type (| 0x80 for an answer).
pub const Z: u8 = 0x7D;

/// The shared block: the windows, the counts, the frames being put together, and which session owns it.
pub struct Zip {
    enc: LzEnc<DOWN>,
    dec: LzDec<UP>,
    down_n: u8,
    up_n: u8,
    /// Latched on any upstream framing/count/decode fault: invalidates compressed history and blocks all
    /// subsequent coded or non-control frames (preventing silent u8 wrap recovery) until `reset()` (`HELLO`).
    up_fault: bool,
    /// Diagnostic counters for upstream framing/CRC and LZ stream faults (cleared only via `clear_diag`).
    crc_errs: u32,
    lz_faults: u32,
    /// The port whose session owns it (LINK-51: first come, first served).
    pub owner: Option<usize>,
    out: [u8; MAX_WIRE],
    out_n: usize,
    inb: [u8; MAX_WIRE],
    in_n: usize,
}

impl Default for Zip {
    fn default() -> Self {
        Self::new()
    }
}

/// Plain control frames that must remain deliverable even after a compressed-stream fault so the host can
/// always release PTT / stop TX, clean up safely, query status/diagnostics, or restart with a valid `HELLO`.
/// Rejects PTT-on, keepalive, unrelated keys, diagnostic arm, start, and sample pushes while faulted.
fn is_fault_safe_control(ty: u8, payload: &[u8]) -> bool {
    match ty {
        wire::msg::HELLO => payload.first() == Some(&wire::PROTOCOL),
        wire::msg::KEY => wire::Ptt::decode(payload) == Some(wire::Ptt::Off),
        wire::msg::UI => payload == [2],
        #[cfg(feature = "flavour-hiram")]
        wire::msg::PHASED_IQ => matches!(payload, [8, 0] | [8, 0, 1] | [8, 1] | [9, 0] | [13] | [22] | [22, 0] | [22, 2]),
        _ => false,
    }
}

impl Zip {
    pub const fn new() -> Self {
        Zip {
            enc: LzEnc::new(),
            dec: LzDec::new(),
            down_n: 0,
            up_n: 0,
            up_fault: false,
            crc_errs: 0,
            lz_faults: 0,
            owner: None,
            out: [0; MAX_WIRE],
            out_n: 0,
            inb: [0; MAX_WIRE],
            in_n: 0,
        }
    }

    /// Both windows and counts start over (a `HELLO` answer, a new owner, a release).
    pub fn reset(&mut self) {
        self.enc.reset();
        self.dec.reset();
        self.up_fault = false;
        (self.down_n, self.up_n, self.out_n, self.in_n) = (0, 0, 0, 0);
    }

    /// Whether the upstream compressed stream is currently fault-latched awaiting a synchronized reset (`HELLO`).
    pub fn faulted(&self) -> bool {
        self.up_fault
    }

    /// Cumulative `(crc_or_framing_errs, lz_faults)` seen by this compression block.
    pub fn diag_counts(&self) -> (u32, u32) {
        (self.crc_errs, self.lz_faults)
    }

    /// Zero diagnostic error counters (never clears `up_fault` or history).
    pub fn clear_diag(&mut self) {
        self.crc_errs = 0;
        self.lz_faults = 0;
    }

    fn latch_fault(&mut self, is_lz: bool) {
        self.up_fault = true;
        self.dec.reset();
        if is_lz {
            self.lz_faults = self.lz_faults.wrapping_add(1);
        } else {
            self.crc_errs = self.crc_errs.wrapping_add(1);
        }
    }

    /// One received byte from the owning port; `feed` gets the frames to hand on (plain), each with its closing 0.
    pub fn take(&mut self, b: u8, feed: &mut impl FnMut(u8)) {
        if b != 0 {
            if self.in_n < self.inb.len() {
                self.inb[self.in_n] = b;
                self.in_n += 1;
            } else {
                self.in_n = usize::MAX; // too long: dropped at its end
            }
            return;
        }
        let n = core::mem::take(&mut self.in_n);
        if n == 0 || n == usize::MAX {
            if n == 0 {
                feed(0); // a sync
            } else {
                self.latch_fault(false); // lost delimiter / overflow: invalidate compressed history
            }
            return;
        }
        let mut raw = [0u8; MAX_WIRE];
        raw[..n].copy_from_slice(&self.inb[..n]);
        let Ok(f) = wire::parse(&mut self.inb[..n]) else {
            self.latch_fault(false); // CRC or COBS damage: invalidate history so later wrap cannot corrupt stream
            raw[..n].iter().for_each(|&c| feed(c)); // the session answers `bad frame`
            feed(0);
            return;
        };
        let (ty, seq) = (f.ty, f.seq);
        if self.up_fault {
            // While fault-latched, never accept coded frames (even after u8 wrap) or non-control data.
            // Preserve safe plain controls (HELLO resync, KEY, PHASED_IQ abort/clear/diag, UI status).
            if (ty & 0x7F) != Z && is_fault_safe_control(ty, f.payload) {
                raw[..n].iter().for_each(|&c| feed(c));
                feed(0);
            } else {
                self.lz_faults = self.lz_faults.wrapping_add(1);
            }
            return;
        }
        let mut plain = [0u8; MAX_PAYLOAD];
        let (ty, len) = if ty & 0x7F == Z {
            let (Some(&inner), Some(&cnt)) = (f.payload.first(), f.payload.get(1)) else {
                self.latch_fault(true);
                return;
            };
            if cnt != self.up_n {
                self.latch_fault(true); // a frame lost on the way: invalidate history; refuse wrap until HELLO
                return;
            }
            match self.dec.decode(&f.payload[2..], &mut plain) {
                Some(k) => (inner, k),
                None => {
                    self.latch_fault(true);
                    return;
                }
            }
        } else {
            self.dec.seen(f.payload);
            let k = f.payload.len();
            plain[..k].copy_from_slice(f.payload);
            (ty, k)
        };
        self.up_n = self.up_n.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        if let Some(k) = wire::build(ty, seq, &plain[..len], &mut w) {
            w[..k].iter().for_each(|&c| feed(c));
        }
    }

    /// One whole frame the owning session sent (with its 0), out to `sink`: coded when shorter, else plain.
    fn send(&mut self, sink: &mut impl Sink) {
        let n = core::mem::take(&mut self.out_n);
        let mut raw = [0u8; MAX_WIRE];
        raw[..n].copy_from_slice(&self.out[..n]);
        let Ok(f) = wire::parse(&mut self.out[..n - 1]) else {
            sink.put(&raw[..n]);
            return;
        };
        if f.ty == wire::msg::HELLO | wire::ANSWER {
            sink.put(&raw[..n]); // always plain: reset codec ONLY on an accepted Status::Ok HELLO answer
            if f.payload.first() == Some(&(wire::Status::Ok as u8)) {
                self.reset();
            }
            return;
        }
        if self.up_fault {
            sink.put(&raw[..n]); // fault-latched: send control/error replies plain without mutating enc
            return;
        }
        let mut coded = [0u8; MAX_PAYLOAD];
        coded[0] = f.ty;
        coded[1] = self.down_n;
        let k = self.enc.encode(f.payload, &mut coded[2..]);
        self.down_n = self.down_n.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        match k.filter(|&k| k + 2 < f.payload.len()) {
            Some(k) => {
                if let Some(m) = wire::build(Z | (f.ty & wire::ANSWER), f.seq, &coded[..k + 2], &mut w) {
                    sink.put(&w[..m]);
                }
            }
            None => sink.put(&raw[..n]), // the window took it anyway, as the PC's will
        }
    }
}

/// The owning session's output, through the block.
pub struct ZOut<'a, S: Sink> {
    pub z: &'a mut Zip,
    pub inner: &'a mut S,
}

impl<S: Sink> Sink for ZOut<'_, S> {
    fn room(&self) -> usize {
        self.inner.room().saturating_sub(self.z.out_n)
    }

    fn put(&mut self, b: &[u8]) {
        for &c in b {
            if self.z.out_n < self.z.out.len() {
                self.z.out[self.z.out_n] = c;
                self.z.out_n += 1;
            }
            if c == 0 {
                self.z.send(self.inner);
            }
        }
    }
}

#[cfg(all(test, feature = "flavour-hiram"))]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct VecSink {
        buf: Vec<u8>,
        cap: usize,
    }
    impl Sink for VecSink {
        fn room(&self) -> usize {
            self.cap.saturating_sub(self.buf.len())
        }
        fn put(&mut self, b: &[u8]) {
            if self.room() >= b.len() {
                self.buf.extend_from_slice(b);
            }
        }
    }

    fn encode_up(enc: &mut LzEnc<UP>, up_n: &mut u8, ty: u8, seq: u8, payload: &[u8]) -> (Vec<u8>, bool) {
        let mut c = [0u8; MAX_PAYLOAD + 4];
        let k = enc.encode(payload, &mut c[2..]);
        c[0] = ty;
        c[1] = *up_n;
        *up_n = up_n.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        match k.filter(|&k| k + 2 < payload.len()) {
            Some(k) => {
                let n = wire::build(Z, seq, &c[..k + 2], &mut w).unwrap();
                (w[..n].to_vec(), true)
            }
            None => {
                let n = wire::build(ty, seq, payload, &mut w).unwrap();
                (w[..n].to_vec(), false)
            }
        }
    }

    fn feed_zip(zip: &mut Zip, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in bytes {
            zip.take(b, &mut |c| out.push(c));
        }
        out
    }

    fn parse_one(out: &mut [u8]) -> Option<(u8, u8, Vec<u8>)> {
        let seg = out.split_mut(|&b| b == 0).find(|s| !s.is_empty())?;
        let f = wire::parse(seg).ok()?;
        Some((f.ty, f.seq, f.payload.to_vec()))
    }

    #[test]
    fn normal_u8_wrap_without_loss_is_exact() {
        let mut zip = Zip::new();
        let mut enc = LzEnc::<UP>::new();
        let mut up_n = 0u8;
        let mut coded_n = 0usize;
        for i in 0..320u16 {
            let mut pl = [0u8; 111];
            pl[0] = 13;
            for j in 1..111 {
                pl[j] = ((i as usize * 7 + j * 3) & 0x3F) as u8 | 0x40;
            }
            let (wire_b, is_z) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, (i & 0xFF) as u8, &pl);
            if is_z {
                coded_n += 1;
            }
            let mut out = feed_zip(&mut zip, &wire_b);
            let (ty, seq, got) = parse_one(&mut out).expect("intact frame decoded");
            assert_eq!((ty, seq), (wire::msg::PHASED_IQ, (i & 0xFF) as u8));
            assert_eq!(got, pl);
        }
        assert!(coded_n > 250, "must exercise coded frames across u8 wrap ({coded_n})");
        assert!(!zip.faulted());
        assert_eq!(zip.diag_counts(), (0, 0));
    }

    #[test]
    fn single_missing_coded_frame_never_recovers_on_u8_wrap() {
        let mut zip = Zip::new();
        let mut enc = LzEnc::<UP>::new();
        let mut up_n = 0u8;
        let mut delivered_ok = 0usize;
        let mut delivered_bad = 0usize;
        for i in 0..542u16 {
            let mut pl = [0u8; 111];
            pl[0] = 13;
            for j in 1..111 {
                pl[j] = (((i as usize + j) % 24) as u8) | 0x80;
            }
            let (wire_b, _) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, (i & 0xFF) as u8, &pl);
            if i == 29 {
                continue; // drop one frame!
            }
            let mut out = feed_zip(&mut zip, &wire_b);
            if let Some((_, _, got)) = parse_one(&mut out) {
                if got == pl {
                    delivered_ok += 1;
                } else {
                    delivered_bad += 1;
                }
            }
        }
        assert_eq!(delivered_ok, 29, "only frames before loss delivered");
        assert_eq!(delivered_bad, 0, "zero corrupted payloads even after u8 wrap at frame 285");
        assert!(zip.faulted());
        assert!(zip.diag_counts().1 >= 512);
    }

    #[test]
    fn mixed_plain_and_coded_fault_blocks_both_until_hello_reset() {
        let mut zip = Zip::new();
        let mut enc = LzEnc::<UP>::new();
        let mut up_n = 0u8;
        // First: incompressible plain frame, then compressible coded frame
        let plain_pl: Vec<u8> = (0..111u8).map(|i| i.wrapping_mul(37).wrapping_add(11)).collect();
        let (w0, z0) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, 1, &plain_pl);
        assert!(!z0, "incompressible goes plain");
        assert!(parse_one(&mut feed_zip(&mut zip, &w0)).is_some());
        // Drop frame 1 (coded), then send frame 2 (coded) -> latches fault!
        let rep_pl = [13u8; 111];
        let (_dropped, _) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, 2, &rep_pl);
        let (w2, z2) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, 3, &rep_pl);
        assert!(z2);
        assert!(parse_one(&mut feed_zip(&mut zip, &w2)).is_none());
        assert!(zip.faulted());
        // Subsequent plain non-control voice push must ALSO be rejected while faulted!
        let plain_pl2: Vec<u8> = (0..111u8).map(|i| i.wrapping_mul(73).wrapping_add(199)).collect();
        let (w3, z3) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, 4, &plain_pl2);
        assert!(!z3);
        assert!(parse_one(&mut feed_zip(&mut zip, &w3)).is_none());
    }

    #[test]
    fn crc_failure_latches_fault_and_preserves_abort_and_hello_restart() {
        let mut zip = Zip::new();
        let mut enc = LzEnc::<UP>::new();
        let mut up_n = 0u8;
        let rep_pl = [13u8; 111];
        let (mut bad_w, _) = encode_up(&mut enc, &mut up_n, wire::msg::PHASED_IQ, 10, &rep_pl);
        bad_w[2] ^= 0xFF; // corrupt byte -> CRC error
        let out_bad = feed_zip(&mut zip, &bad_w);
        assert!(!out_bad.is_empty(), "corrupt frame forwarded so Session replies BadFrame");
        assert!(zip.faulted());
        assert_eq!(zip.diag_counts().0, 1);

        // Even while faulted (and even under blocked output), safe plain controls pass:
        // stop [9,0], PTT release, cleanup [13], UI status [2], diag read [22,0], arm cancel [22,2], valid HELLO.
        let mut w = [0u8; MAX_WIRE];
        for (ty, p) in [
            (wire::msg::PHASED_IQ, &[8, 0][..]),
            (wire::msg::PHASED_IQ, &[8, 0, 1][..]),
            (wire::msg::PHASED_IQ, &[8, 1][..]),
            (wire::msg::PHASED_IQ, &[9, 0][..]),
            (wire::msg::KEY, &[wire::key::PTT, wire::key::OFF][..]),
            (wire::msg::PHASED_IQ, &[13][..]),
            (wire::msg::UI, &[2][..]),
            (wire::msg::PHASED_IQ, &[22, 0][..]),
            (wire::msg::PHASED_IQ, &[22, 2][..]),
        ] {
            let n = wire::build(ty, 11, p, &mut w).unwrap();
            let mut out = feed_zip(&mut zip, &w[..n]);
            assert_eq!(parse_one(&mut out), Some((ty, 11, p.to_vec())));
        }

        // Unsafe requests MUST be rejected while faulted: PTT-on, keepalive, unrelated key, arm, start, sample push, bad HELLO
        for (ty, p) in [
            (wire::msg::KEY, &[wire::key::PTT, wire::key::ON, 0][..]),
            (wire::msg::KEY, &[wire::key::PTT, wire::key::ALIVE][..]),
            (wire::msg::KEY, &[0][..]),
            (wire::msg::PHASED_IQ, &[22, 1, 9, 0, 0, 0, 1, 0, 0, 0, 0][..]),
            (wire::msg::PHASED_IQ, &[9, 6, 0, 0, 0, 0, 0, 0, 0, 0][..]),
            (wire::msg::PHASED_IQ, &[13, 0x55, 0x55][..]),
            (wire::msg::UI, &[0][..]),
            (wire::msg::HELLO, &[0xFF][..]),
        ] {
            let n = wire::build(ty, 12, p, &mut w).unwrap();
            let out = feed_zip(&mut zip, &w[..n]);
            assert!(out.is_empty(), "must reject ({ty:#x}, {p:?}) while faulted");
        }

        // An error response (BadFrame) to a malformed HELLO MUST NOT reset/synchronize the codec!
        {
            let mut open = VecSink { buf: Vec::new(), cap: 512 };
            let mut zout = ZOut { z: &mut zip, inner: &mut open };
            let n_bad_hans = wire::build(wire::msg::HELLO | wire::ANSWER, 12, &[wire::Status::BadFrame as u8], &mut w).unwrap();
            zout.put(&w[..n_bad_hans]);
            assert!(!open.buf.is_empty());
        }
        assert!(zip.faulted(), "error HELLO answer must not clear fault");

        // Blocked output (0-room sink) does not panic or clear fault
        {
            let mut blocked = VecSink { buf: Vec::new(), cap: 0 };
            let mut zout = ZOut { z: &mut zip, inner: &mut blocked };
            let n_ans = wire::build(wire::msg::PHASED_IQ | wire::ANSWER, 11, &[0], &mut w).unwrap();
            zout.put(&w[..n_ans]);
            assert!(blocked.buf.is_empty());
        }
        assert!(zip.faulted());

        // Plain valid HELLO passes through, and Status::Ok HELLO answer resets both ends cleanly
        let n_hello = wire::build(wire::msg::HELLO, 13, &[wire::PROTOCOL, 1], &mut w).unwrap();
        let mut out_hello = feed_zip(&mut zip, &w[..n_hello]);
        assert_eq!(parse_one(&mut out_hello), Some((wire::msg::HELLO, 13, std::vec![wire::PROTOCOL, 1])));
        {
            let mut open = VecSink { buf: Vec::new(), cap: 512 };
            let mut zout = ZOut { z: &mut zip, inner: &mut open };
            let n_hans = wire::build(wire::msg::HELLO | wire::ANSWER, 13, &[wire::Status::Ok as u8], &mut w).unwrap();
            zout.put(&w[..n_hans]);
            assert!(!open.buf.is_empty());
        }
        assert!(!zip.faulted(), "Status::Ok HELLO answer cleared fault and reset history");

        // Fresh compressed stream after HELLO works cleanly
        let mut enc2 = LzEnc::<UP>::new();
        let mut up_n2 = 0u8;
        let (w_ok, _) = encode_up(&mut enc2, &mut up_n2, wire::msg::PHASED_IQ, 14, &rep_pl);
        let mut out_ok = feed_zip(&mut zip, &w_ok);
        assert_eq!(parse_one(&mut out_ok), Some((wire::msg::PHASED_IQ, 14, rep_pl.to_vec())));
    }
}
