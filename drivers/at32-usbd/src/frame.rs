//! Radtel's HID report framing, both ways (the bootloader, the stock app's CPS mode, and our console).
//!
//! Every report is 64 bytes: the report ID 0xF0 first (stock's report descriptor declares it, so it is also the
//! "header byte" the PC tools write), then
//!
//! ```text
//! [1] len = 3 + n + 2   [2] cmd   [3..5] arg, big-endian   [5..5+n] data   [5+n..7+n] CRC-16/XMODEM, big-endian
//! ```
//!
//! The CRC covers `cmd`, `arg` and the data (`len - 2` bytes from [2]). Unused bytes are padding: the PC tools pad
//! with 0xFF, stock's replies with 0x00 (it clears the buffer first, V0.14 0x0801D7B0).
//!
//! A stock reply puts its status in `arg` (high byte 0, low byte [`ACK`] or an error) and echoes the request's
//! command (V0.14 0x0801D7B0). Stock's parser (0x0800C790) checks the 0xF0, then the CRC at `[len]`, `[len + 1]`,
//! and takes at most 56 data bytes from the USB side; [`MAX_DATA`] (57) is what fits the report.

use crate::crc::crc16_xmodem;

pub const REPORT_LEN: usize = 64;
pub const REPORT_ID: u8 = 0xF0;
/// The most data a framed report carries (64 - id, len, cmd, arg, CRC).
pub const MAX_DATA: usize = REPORT_LEN - 7;
/// The data stock's app accepts in one request over USB (len - 2 < 60).
pub const STOCK_MAX_DATA: usize = 56;

/// Status codes in a reply's `arg` (FINDINGS "USB update protocol"; the app uses 0xE3 and 0xE4 too).
pub const ACK: u8 = 0x06;
pub const E_HANDSHAKE: u8 = 0xE1;
pub const E_DATA: u8 = 0xE2;
pub const E_ADDRESS: u8 = 0xE3;
pub const E_WRITE: u8 = 0xE4;

/// Commands. The first group is stock's (bootloader and CPS); only those a read-only tool or our image needs are
/// named. [`CONSOLE`] is ours.
pub const HANDSHAKE: u8 = 0x01;
pub const CPS_VERSION: u8 = 0x02;
pub const CPS_SESSION: u8 = b'F';
pub const CPS_READ: u8 = b'R';
pub const CPS_END: u8 = b'E';
pub const CPS_TO_BOOTLOADER: u8 = b'U';
/// Ferrite's console bytes (either way): `arg` counts reports in each direction (wraps), the data is the bytes.
pub const CONSOLE: u8 = b'c';
/// Ferrite's screen mirror (LINK-80). Host -> radio, after the handshake: `arg` 1 starts it (a whole screen
/// follows), 2 keeps it on (starts it, a whole screen too, only if it had stopped), 0 stops it; no reply. Radio ->
/// host: the stream's bytes ([`crate::screen`]), `arg` counting the reports, sent only when no console bytes wait.
pub const SCREEN: u8 = b's';

/// The app handshake string (CPS); the bootloader's is `BOOTLOADER`.
pub const APP_HELLO: &[u8] = b"PROGRAMC8000U";
pub const BOOT_HELLO: &[u8] = b"BOOTLOADER";
/// What our image puts in its handshake reply, so a host tells it from stock (whose reply has no data).
pub const FERRITE_HELLO: &[u8] = b"FERRITE";

/// A decoded report: borrowed from the report it came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    pub cmd: u8,
    pub arg: u16,
    pub data: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Shorter than `len` says, or `len` below 5 or past the report.
    Length,
    /// The first byte isn't 0xF0.
    ReportId,
    Crc,
}

/// Builds a report. `data` longer than [`MAX_DATA`] is cut there (callers chunk first).
pub fn encode(cmd: u8, arg: u16, data: &[u8], pad: u8) -> [u8; REPORT_LEN] {
    let n = data.len().min(MAX_DATA);
    let mut r = [pad; REPORT_LEN];
    r[0] = REPORT_ID;
    r[1] = (n + 5) as u8;
    r[2] = cmd;
    r[3..5].copy_from_slice(&arg.to_be_bytes());
    r[5..5 + n].copy_from_slice(&data[..n]);
    let crc = crc16_xmodem(&r[2..5 + n]);
    r[5 + n..7 + n].copy_from_slice(&crc.to_be_bytes());
    r
}

/// A reply as stock builds one: the command echoed, the status in `arg`, zero padding.
pub fn reply(cmd: u8, status: u8, data: &[u8]) -> [u8; REPORT_LEN] {
    encode(cmd, status as u16, data, 0)
}

/// Checks and splits a report (`r` may be longer than the frame: the padding is ignored).
pub fn decode(r: &[u8]) -> Result<Frame<'_>, FrameError> {
    if r.len() < 7 {
        return Err(FrameError::Length);
    }
    if r[0] != REPORT_ID {
        return Err(FrameError::ReportId);
    }
    let len = r[1] as usize;
    if len < 5 || len + 2 > r.len() || len + 2 > REPORT_LEN {
        return Err(FrameError::Length);
    }
    let body = &r[2..len];
    if crc16_xmodem(body) != u16::from_be_bytes([r[len], r[len + 1]]) {
        return Err(FrameError::Crc);
    }
    Ok(Frame { cmd: r[2], arg: u16::from_be_bytes([r[3], r[4]]), data: &r[5..len] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_is_framed_as_the_tools_do() {
        let r = encode(HANDSHAKE, 0, APP_HELLO, 0xFF);
        assert_eq!(&r[..5], &[0xF0, 18, 0x01, 0, 0]);
        assert_eq!(&r[5..18], APP_HELLO);
        assert_eq!(u16::from_be_bytes([r[18], r[19]]), crc16_xmodem(&r[2..18]));
        assert!(r[20..].iter().all(|&b| b == 0xFF));
        assert_eq!(decode(&r), Ok(Frame { cmd: 1, arg: 0, data: APP_HELLO }));
    }

    /// The vector the Python tool's tests check too (tools/tests/test_rm08.py): 'R' at 0x1240, no data.
    #[test]
    fn read_request_vector() {
        let r = encode(CPS_READ, 0x1240, &[], 0xFF);
        assert_eq!(&r[..7], &[0xF0, 0x05, 0x52, 0x12, 0x40, 0x1D, 0x7B]);
    }

    #[test]
    fn stock_reply_layout() {
        let r = reply(CPS_READ, ACK, &[0xAA; 32]);
        assert_eq!(&r[..5], &[0xF0, 37, b'R', 0, ACK]);
        assert!(r[39..].iter().all(|&b| b == 0));
        let f = decode(&r).unwrap();
        assert_eq!((f.cmd, f.arg, f.data.len()), (b'R', 6, 32));
    }

    #[test]
    fn full_report_and_errors() {
        let d = [0x5A; MAX_DATA + 3];
        let r = encode(CONSOLE, 7, &d, 0);
        assert_eq!(r[1] as usize, 62);
        assert_eq!(decode(&r).unwrap().data.len(), MAX_DATA);
        let mut bad = r;
        bad[10] ^= 1;
        assert_eq!(decode(&bad), Err(FrameError::Crc));
        bad = r;
        bad[0] = 0;
        assert_eq!(decode(&bad), Err(FrameError::ReportId));
        bad = r;
        bad[1] = 63;
        assert_eq!(decode(&bad), Err(FrameError::Length));
        bad[1] = 4;
        assert_eq!(decode(&bad), Err(FrameError::Length));
        assert_eq!(decode(&r[..20]), Err(FrameError::Length));
    }
}
