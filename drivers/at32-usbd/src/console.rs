//! Ferrite's console over the HID reports: a byte pipe each way, so the reader image's line console
//! (`ferrite_core::reader`: `sys`, `flash`, `fdump`, `flashcrc`, `mdump`) and its binary `fdump` frames run over USB
//! exactly as over the UART: the image feeds [`Console::read`] to its line parser and writes its output with
//! [`Console::write`].
//!
//! On the wire (framing in [`crate::frame`]):
//! - Host -> radio: [`HANDSHAKE`] with `PROGRAMC8000U` (what the CPS sends) is answered with [`ACK`] and the data
//!   [`FERRITE_HELLO`], so a host tells our image from stock (stock's ACK has no data). [`CONSOLE`] reports carry
//!   typed bytes; `arg` counts them. Anything else gets stock's "wrong command" reply, 0xE3, and a report that
//!   fails its CRC gets 0xE4, as stock does.
//! - [`CPS_TO_BOOTLOADER`] ('U') after the handshake: [`ACK`], as stock's app answers it, and [`Pipe::boot_asked`]
//!   from then on: the image jumps to the stock bootloader once the ACK has left (stock's update path). Before a
//!   handshake it is refused like any other stock command.
//! - [`SCREEN`] after the handshake: the screen mirror asked for (`arg` 1 start, 2 keep on, 0 stop), no reply; the
//!   image reads it with [`Pipe::take_screen`] and sends the stream itself.
//! - Radio -> host: [`CONSOLE`] reports with up to 57 output bytes, `arg` counting them, so a host sees a lost one.
//!
//! No bytes are lost on the radio's side: a host report waits in the endpoint (NAKed) until [`Console`] has room.

use crate::frame::{self, Frame, ACK, APP_HELLO, CONSOLE, CPS_TO_BOOTLOADER, E_ADDRESS, E_WRITE, FERRITE_HELLO, HANDSHAKE, MAX_DATA, REPORT_LEN, SCREEN};

/// A fixed-size byte queue.
pub struct Ring<const N: usize> {
    buf: [u8; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Ring<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], head: 0, len: 0 }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn room(&self) -> usize {
        N - self.len
    }
    /// Queues as much of `b` as fits; returns how much.
    pub fn push(&mut self, b: &[u8]) -> usize {
        let n = b.len().min(self.room());
        for &c in &b[..n] {
            self.buf[(self.head + self.len) % N] = c;
            self.len += 1;
        }
        n
    }
    pub fn pop(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }
        let c = self.buf[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(c)
    }
    pub fn clear(&mut self) {
        self.len = 0;
    }
}

impl<const N: usize> Default for Ring<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Bytes each way the console holds: room for a whole `fdump` block (4 KB plus header) going out, and a few
/// command lines coming in.
pub const TX_BYTES: usize = 4608;
pub const RX_BYTES: usize = 256;

/// The reader's console: a [`Pipe`] with room for a whole `fdump` block.
pub type Console = Pipe<TX_BYTES, RX_BYTES>;

/// The byte pipe with `TX` bytes of output and `RX` of input queued (`RX` at least [`MAX_DATA`]): [`Console`] for the
/// reader; Ferrite's firmware keeps smaller rings, as its link rings hold the rest.
pub struct Pipe<const TX: usize, const RX: usize> {
    rx: Ring<RX>,
    tx: Ring<TX>,
    /// Replies to send before console output (one is enough: the host waits for each).
    reply: Option<[u8; REPORT_LEN]>,
    seq_out: u16,
    /// The `arg` the next host console report should carry, and how many arrived out of order.
    pub seq_in: u16,
    pub gaps: u32,
    /// A host has sent the handshake since the last reset.
    pub connected: bool,
    /// 'U' was acknowledged: the stock bootloader next ([`Pipe::boot_asked`]).
    boot: bool,
    /// The last screen mirror request not taken yet ([`Pipe::take_screen`]).
    screen: Option<u8>,
}

impl<const TX: usize, const RX: usize> Pipe<TX, RX> {
    pub const fn new() -> Self {
        Self { rx: Ring::new(), tx: Ring::new(), reply: None, seq_out: 0, seq_in: 0, gaps: 0, connected: false, boot: false, screen: None }
    }

    /// Back to no host (a bus reset): nothing queued either way, the next host handshakes first.
    pub fn reset(&mut self) {
        *self = Self { boot: self.boot, ..Self::new() };
    }

    /// 'U' was acknowledged (the ACK may still be waiting to go: [`Pipe::pending`]); stays set.
    pub fn boot_asked(&self) -> bool {
        self.boot
    }

    /// Room for one more host report's bytes (the device layer leaves the OUT endpoint NAKed until there is).
    pub fn can_take(&self) -> bool {
        self.rx.room() >= MAX_DATA && self.reply.is_none()
    }

    /// A report from the host (EP1 OUT or SET_REPORT).
    pub fn on_report(&mut self, r: &[u8]) {
        match frame::decode(r) {
            Ok(Frame { cmd: HANDSHAKE, data, .. }) if data == APP_HELLO => {
                self.connected = true;
                self.seq_in = 0;
                self.seq_out = 0;
                self.rx.clear();
                self.tx.clear();
                self.reply = Some(frame::reply(HANDSHAKE, ACK, FERRITE_HELLO));
            }
            Ok(Frame { cmd: CPS_TO_BOOTLOADER, .. }) if self.connected => {
                self.boot = true;
                self.reply = Some(frame::reply(CPS_TO_BOOTLOADER, ACK, &[]));
            }
            Ok(Frame { cmd: SCREEN, arg: a @ 0..=3, .. }) if self.connected => self.screen = Some(a as u8),
            Ok(Frame { cmd: CONSOLE, arg, data }) => {
                if arg != self.seq_in {
                    self.gaps += 1;
                }
                self.seq_in = arg.wrapping_add(1);
                self.rx.push(data);
            }
            Ok(f) => self.reply = Some(frame::reply(f.cmd, E_ADDRESS, &[])),
            Err(_) => self.reply = Some(frame::reply(HANDSHAKE, E_WRITE, &[])),
        }
    }

    /// The next report for the host, if any (a reply first, then up to 57 bytes of output).
    pub fn next_report(&mut self) -> Option<[u8; REPORT_LEN]> {
        if let Some(r) = self.reply.take() {
            return Some(r);
        }
        if self.tx.is_empty() {
            return None;
        }
        let mut d = [0u8; MAX_DATA];
        let mut n = 0;
        while n < MAX_DATA {
            match self.tx.pop() {
                Some(c) => {
                    d[n] = c;
                    n += 1;
                }
                None => break,
            }
        }
        // `arg` is the sequence here, not a status.
        let r = frame::encode(CONSOLE, self.seq_out, &d[..n], 0);
        self.seq_out = self.seq_out.wrapping_add(1);
        Some(r)
    }

    /// The screen mirror request that came (0 stop, 1 start, 2 keep on, 3 start or keep on with the stream on the bulk
    /// endpoint, [`crate::desc::MIRROR_EP`]), once.
    pub fn take_screen(&mut self) -> Option<u8> {
        self.screen.take()
    }

    /// A typed byte, if one came.
    pub fn read(&mut self) -> Option<u8> {
        self.rx.pop()
    }

    /// Queues output; returns how much fitted (the caller polls the device and tries the rest again).
    pub fn write(&mut self, b: &[u8]) -> usize {
        self.tx.push(b)
    }

    /// Room for more output ([`Pipe::write`] takes this much).
    pub fn room(&self) -> usize {
        self.tx.room()
    }

    /// Output still waiting for the host.
    pub fn pending(&self) -> usize {
        self.tx.len() + self.reply.is_some() as usize
    }

    pub fn clear_rx(&mut self) {
        self.rx.clear()
    }
}

impl<const TX: usize, const RX: usize> Default for Pipe<TX, RX> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{decode, encode, CPS_READ, E_ADDRESS};

    #[test]
    fn handshake_says_ferrite() {
        let mut c = Console::new();
        c.on_report(&encode(HANDSHAKE, 0, APP_HELLO, 0xFF));
        let r = c.next_report().unwrap();
        let f = decode(&r).unwrap();
        assert_eq!((f.cmd, f.arg, f.data), (HANDSHAKE, ACK as u16, FERRITE_HELLO));
        assert!(c.connected);
        assert!(c.next_report().is_none());
    }

    #[test]
    fn a_stock_command_is_refused_like_stock() {
        let mut c = Console::new();
        c.on_report(&encode(CPS_READ, 0x1000, &[], 0xFF));
        let f = decode(&c.next_report().unwrap()).unwrap().arg;
        assert_eq!(f, E_ADDRESS as u16);
        let mut bad = encode(CONSOLE, 0, b"sys\r", 0xFF);
        bad[6] ^= 0x40;
        c.on_report(&bad);
        assert_eq!(decode(&c.next_report().unwrap()).unwrap().arg, E_WRITE as u16);
        assert!(c.read().is_none());
    }

    #[test]
    fn bytes_both_ways_with_sequence() {
        let mut c = Console::new();
        c.on_report(&encode(CONSOLE, 0, b"fla", 0xFF));
        c.on_report(&encode(CONSOLE, 1, b"sh\r", 0xFF));
        let got: Vec<u8> = core::iter::from_fn(|| c.read()).collect();
        assert_eq!(got, b"flash\r");
        assert_eq!(c.gaps, 0);
        c.on_report(&encode(CONSOLE, 5, b"x", 0xFF));
        assert_eq!(c.gaps, 1);

        let out: Vec<u8> = (0..130u32).map(|i| i as u8).collect();
        assert_eq!(c.write(&out), 130);
        let mut back = Vec::new();
        let mut seqs = Vec::new();
        while let Some(r) = c.next_report() {
            let f = decode(&r).unwrap();
            assert_eq!(f.cmd, CONSOLE);
            seqs.push(f.arg);
            back.extend_from_slice(f.data);
        }
        assert_eq!(back, out);
        assert_eq!(seqs, [0, 1, 2]);
    }

    /// 'U' after the handshake: ACK (stock's reply, no data), and the image is told; before one, 0xE3.
    #[test]
    fn bootloader_after_the_handshake_only() {
        let mut c = Console::new();
        c.on_report(&encode(CPS_TO_BOOTLOADER, 0, &[], 0xFF));
        assert_eq!(decode(&c.next_report().unwrap()).unwrap().arg, E_ADDRESS as u16);
        assert!(!c.boot_asked());
        c.on_report(&encode(HANDSHAKE, 0, APP_HELLO, 0xFF));
        c.next_report().unwrap();
        c.on_report(&encode(CPS_TO_BOOTLOADER, 0, &[], 0xFF));
        assert!(c.boot_asked());
        assert_eq!(c.pending(), 1, "the ACK still to go");
        let r = c.next_report().unwrap();
        let f = decode(&r).unwrap();
        assert_eq!((f.cmd, f.arg, f.data), (CPS_TO_BOOTLOADER, ACK as u16, &[][..]));
        assert_eq!(c.pending(), 0);
        c.reset();
        assert!(c.boot_asked() && !c.connected, "a bus reset doesn't take the request back");
    }

    /// LINK-80: the screen mirror's requests after the handshake (no reply, the console untouched); before one, or
    /// with an unknown `arg`, refused as any stock command.
    #[test]
    fn screen_requests() {
        let mut c = Console::new();
        c.on_report(&encode(SCREEN, 1, &[], 0xFF));
        assert_eq!(decode(&c.next_report().unwrap()).unwrap().arg, E_ADDRESS as u16);
        assert_eq!(c.take_screen(), None);
        c.on_report(&encode(HANDSHAKE, 0, APP_HELLO, 0xFF));
        c.next_report().unwrap();
        c.on_report(&encode(SCREEN, 1, &[], 0xFF));
        assert!(c.next_report().is_none());
        assert_eq!(c.take_screen(), Some(1));
        assert_eq!(c.take_screen(), None);
        c.on_report(&encode(SCREEN, 0, &[], 0xFF));
        assert_eq!(c.take_screen(), Some(0));
        c.on_report(&encode(SCREEN, 9, &[], 0xFF));
        assert_eq!(decode(&c.next_report().unwrap()).unwrap().arg, E_ADDRESS as u16);
    }

    /// A handshake starts over: what was queued before it is dropped, the counts begin again.
    #[test]
    fn handshake_starts_over() {
        let mut c = Pipe::<256, 64>::new();
        c.write(b"before");
        c.on_report(&encode(CONSOLE, 0, b"typed", 0xFF));
        c.on_report(&encode(HANDSHAKE, 0, APP_HELLO, 0xFF));
        assert_eq!(decode(&c.next_report().unwrap()).unwrap().data, FERRITE_HELLO);
        assert!(c.next_report().is_none() && c.read().is_none());
        assert!(c.can_take());
    }

    #[test]
    fn output_never_overflows() {
        let mut c = Console::new();
        assert_eq!(c.write(&[1; TX_BYTES + 10]), TX_BYTES);
        assert_eq!(c.write(&[1]), 0);
        assert_eq!(c.pending(), TX_BYTES);
    }
}
