//! Endpoint 0: the standard and HID class requests, as a state machine with no registers in it (the device layer
//! moves the packets). Enough for enumeration on Linux, macOS and Windows and for HidLibrary / hidapi: the
//! descriptors, SET_ADDRESS, SET/GET_CONFIGURATION, GET_STATUS, SET_IDLE, SET_PROTOCOL, and SET_REPORT through
//! EP0 (a host without the interrupt OUT path uses it). With the audio function ([`Control::new_audio`], LINK-78):
//! the composite descriptors, SET_INTERFACE / GET_INTERFACE on the two streaming interfaces (alternate 0 or 1), and
//! the one sampling frequency read (GET_CUR, MIN, MAX, RES) or set (SET_CUR: taken and ignored) on their endpoints.
//! With the CDC-ACM function as well ([`Control::new_full`], LINK-79): the whole configuration, SET_INTERFACE 0 on its
//! two interfaces, the endpoints' halt, and the ACM requests on interface 4 (SET/GET_LINE_CODING: kept and read back,
//! no rate behind it; SET_CONTROL_LINE_STATE: DTR kept; SEND_BREAK: taken). Anything else stalls.

use crate::desc;
use crate::frame::REPORT_LEN;

pub const MAX_PACKET: usize = 64;

/// A decoded SETUP packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl Setup {
    pub fn parse(b: &[u8; 8]) -> Self {
        Self {
            request_type: b[0],
            request: b[1],
            value: u16::from_le_bytes([b[2], b[3]]),
            index: u16::from_le_bytes([b[4], b[5]]),
            length: u16::from_le_bytes([b[6], b[7]]),
        }
    }
    fn is_in(&self) -> bool {
        self.request_type & 0x80 != 0
    }
}

/// What endpoint 0 does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Load this IN packet (data stage) and send it; the status OUT may come any time after.
    In(Chunk),
    /// Send a zero-length IN packet (the status stage of a request without data or with OUT data).
    StatusIn,
    /// Receive OUT data (SET_REPORT's data stage).
    ReceiveOut,
    /// Wait for the host (the status OUT of a read, or the next SETUP).
    Wait,
    /// Stall both directions until the next SETUP.
    Stall,
}

/// One IN packet: `len` bytes from `Control::chunk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub len: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Src {
    Static(&'static [u8]),
    Serial,
    Scratch,
    Line,
}

/// Where an OUT data stage goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// SET_REPORT: the HID report.
    Report,
    /// SET_LINE_CODING.
    Line,
    /// An audio SET_CUR: dropped.
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    /// Sending `src[off..len]`; `zlp`: end with a zero-length packet (a multiple of 64 shorter than asked for).
    DataIn { src: Src, off: u16, len: u16, zlp: bool },
    /// SET_REPORT data coming (`keep`), or an audio SET_CUR's (dropped): bytes so far.
    DataOut { got: u16, want: u16, keep: Keep },
    /// Our status ZLP is out; on its completion apply `address` (SET_ADDRESS).
    StatusIn,
}

/// GET_DESCRIPTOR, GET_CONFIGURATION, ... (USB 2.0 chapter 9).
const GET_STATUS: u8 = 0x00;
const CLEAR_FEATURE: u8 = 0x01;
const SET_FEATURE: u8 = 0x03;
const SET_ADDRESS: u8 = 0x05;
const GET_DESCRIPTOR: u8 = 0x06;
const GET_CONFIGURATION: u8 = 0x08;
const SET_CONFIGURATION: u8 = 0x09;
const GET_INTERFACE: u8 = 0x0A;
const SET_INTERFACE: u8 = 0x0B;
/// HID class requests.
const HID_GET_REPORT: u8 = 0x01;
const HID_GET_IDLE: u8 = 0x02;
const HID_GET_PROTOCOL: u8 = 0x03;
const HID_SET_REPORT: u8 = 0x09;
const HID_SET_IDLE: u8 = 0x0A;
const HID_SET_PROTOCOL: u8 = 0x0B;
/// UAC1 class requests (endpoint recipient: the sampling frequency control).
const UAC_SET_CUR: u8 = 0x01;
const UAC_GET_CUR: u8 = 0x81;
const UAC_GET_MIN: u8 = 0x82;
const UAC_GET_MAX: u8 = 0x83;
const UAC_GET_RES: u8 = 0x84;
/// CDC ACM class requests (interface recipient, the communication interface).
const CDC_SET_LINE_CODING: u8 = 0x20;
const CDC_GET_LINE_CODING: u8 = 0x21;
const CDC_SET_CONTROL_LINE_STATE: u8 = 0x22;
const CDC_SEND_BREAK: u8 = 0x23;

/// What the device layer must do to the hardware after a request (besides endpoint 0 itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effects {
    /// Program this device address (after the status stage).
    pub address: Option<u8>,
    /// The configuration changed to this (1: set up EP1; 0: EP1 off).
    pub configured: Option<u8>,
    /// An endpoint's halt changed (EP1 IN or OUT, a CDC endpoint): (endpoint address, halted).
    pub halt: Option<(u8, bool)>,
    /// A streaming interface's alternate setting changed: (interface, alternate).
    pub alt: Option<(u8, u8)>,
}

pub struct Control {
    stage: Stage,
    pending_address: Option<u8>,
    config: u8,
    idle: u8,
    protocol: u8,
    halted_in: bool,
    halted_out: bool,
    serial: [u8; desc::SERIAL_LEN],
    scratch: [u8; 3],
    /// The composite device with the audio function (LINK-78), else stock's.
    audio: bool,
    /// The streaming interfaces' alternate settings: [`desc::AUDIO_IN_IF`]'s, [`desc::AUDIO_OUT_IF`]'s.
    alt: [u8; 2],
    report: [u8; REPORT_LEN],
    report_ready: bool,
    /// The CDC-ACM function too (LINK-79).
    cdc: bool,
    line: [u8; 7],
    dtr: bool,
    /// The CDC endpoints halted: bit 0 0x84, bit 1 0x04, bit 2 0x85; and bit 3 the screen mirror's 0x86 (the same
    /// composite).
    cdc_halt: u8,
}

impl Control {
    pub fn new(serial: [u8; desc::SERIAL_LEN]) -> Self {
        Self::with(serial, false)
    }

    /// The composite device: stock's HID interface and the audio function.
    pub fn new_audio(serial: [u8; desc::SERIAL_LEN]) -> Self {
        Self::with(serial, true)
    }

    /// The whole composite: stock's HID interface, the audio function and the CDC-ACM function (LINK-79).
    pub fn new_full(serial: [u8; desc::SERIAL_LEN]) -> Self {
        Self { cdc: true, ..Self::with(serial, true) }
    }

    fn with(serial: [u8; desc::SERIAL_LEN], audio: bool) -> Self {
        Self {
            stage: Stage::Idle,
            pending_address: None,
            config: 0,
            idle: 0,
            protocol: 1,
            halted_in: false,
            halted_out: false,
            serial,
            scratch: [0; 3],
            audio,
            alt: [0; 2],
            report: [0; REPORT_LEN],
            report_ready: false,
            cdc: false,
            line: desc::LINE_CODING,
            dtr: false,
            cdc_halt: 0,
        }
    }

    /// A bus reset: unconfigured, address 0.
    pub fn reset(&mut self) {
        *self = Self { cdc: self.cdc, ..Self::with(self.serial, self.audio) };
    }

    /// A streaming interface's alternate setting (0 with no audio function or unconfigured).
    pub fn alt(&self, iface: u8) -> u8 {
        match iface {
            desc::AUDIO_IN_IF => self.alt[0],
            desc::AUDIO_OUT_IF => self.alt[1],
            _ => 0,
        }
    }

    fn config_desc(&self) -> &'static [u8] {
        if self.cdc {
            &desc::CONFIG_FULL
        } else if self.audio {
            &desc::CONFIG_AUDIO
        } else {
            &desc::CONFIG
        }
    }

    fn is_audio_ep(&self, ep: u8) -> bool {
        self.audio && (ep == desc::AUDIO_IN_EP || ep == desc::AUDIO_OUT_EP)
    }

    /// A CDC endpoint's bit in `cdc_halt` (or the screen mirror's).
    fn cdc_bit(&self, ep: u8) -> Option<u8> {
        match ep {
            _ if !self.cdc => None,
            desc::CDC_IN_EP => Some(1),
            desc::CDC_OUT_EP => Some(2),
            desc::CDC_INT_EP => Some(4),
            desc::MIRROR_EP => Some(8),
            _ => None,
        }
    }

    /// The host holds DTR (SET_CONTROL_LINE_STATE): a terminal or rig program has the port open.
    pub fn dtr(&self) -> bool {
        self.dtr
    }

    /// The line coding the host last set (or [`desc::LINE_CODING`]).
    pub fn line_coding(&self) -> [u8; 7] {
        self.line
    }

    pub fn configured(&self) -> bool {
        self.config != 0
    }

    /// A report the host sent through SET_REPORT (once).
    pub fn take_report(&mut self) -> Option<[u8; REPORT_LEN]> {
        core::mem::take(&mut self.report_ready).then_some(self.report)
    }

    /// The bytes of the IN packet [`Action::In`] asked for.
    pub fn chunk(&self) -> &[u8] {
        match self.stage {
            Stage::DataIn { src, off, len, .. } => {
                let all = self.src(src);
                let end = (off as usize + MAX_PACKET).min(len as usize);
                &all[off as usize..end]
            }
            _ => &[],
        }
    }

    fn src(&self, s: Src) -> &[u8] {
        match s {
            Src::Static(b) => b,
            Src::Serial => &self.serial,
            Src::Scratch => &self.scratch,
            Src::Line => &self.line,
        }
    }

    /// A SETUP packet arrived (always accepted: it ends whatever was going on).
    pub fn setup(&mut self, raw: &[u8; 8], fx: &mut Effects) -> Action {
        let s = Setup::parse(raw);
        self.stage = Stage::Idle;
        self.pending_address = None;
        match (s.request_type & 0x60, s.request) {
            (0x00, _) => self.standard(s, fx),
            (0x20, _) => self.class(s),
            // MS OS 2.0's descriptor set (LINK-80), asked by Windows after the BOS descriptor names it
            (0x40, desc::MS_VENDOR_CODE) if self.cdc && s.is_in() && s.index == desc::MS_OS_20_INDEX => {
                self.send(Src::Static(&desc::MS_OS_20), s.length)
            }
            _ => Action::Stall,
        }
    }

    fn standard(&mut self, s: Setup, fx: &mut Effects) -> Action {
        let recipient = s.request_type & 0x1F;
        match (s.is_in(), s.request) {
            (true, GET_DESCRIPTOR) => self.descriptor(s),
            (true, GET_CONFIGURATION) => self.send_scratch(&[self.config], s.length),
            (true, GET_INTERFACE) if self.config != 0 => self.send_scratch(&[self.alt(s.index as u8)], s.length),
            (true, GET_STATUS) => {
                let v: u16 = match (recipient, s.index as u8) {
                    (0, _) => 1, // self-powered (CONFIG's 0xC0), no remote wake-up
                    (1, _) => 0,
                    (2, 0x81) => self.halted_in as u16,
                    (2, 0x01) => self.halted_out as u16,
                    (2, 0x00 | 0x80) => 0,
                    (2, ep) if self.is_audio_ep(ep) => 0,
                    (2, ep) if self.cdc_bit(ep).is_some() => (self.cdc_halt & self.cdc_bit(ep).unwrap_or(0) != 0) as u16,
                    _ => return Action::Stall,
                };
                self.send_scratch(&v.to_le_bytes(), s.length)
            }
            (false, SET_ADDRESS) if s.value < 128 => {
                self.pending_address = Some(s.value as u8);
                self.status_in()
            }
            (false, SET_CONFIGURATION) if s.value <= 1 => {
                self.config = s.value as u8;
                self.alt = [0; 2];
                self.halted_in = false;
                self.halted_out = false;
                self.cdc_halt = 0;
                fx.configured = Some(self.config);
                self.status_in()
            }
            (false, SET_INTERFACE) if self.config != 0 && s.value == 0 && (s.index == 0
                    || self.audio && s.index == desc::AUDIO_CONTROL_IF as u16
                    || self.cdc && (s.index == desc::CDC_COMM_IF as u16 || s.index == desc::CDC_DATA_IF as u16
                        || s.index == desc::MIRROR_IF as u16)) =>
            {
                self.status_in()
            }
            (false, SET_INTERFACE)
                if self.config != 0 && self.audio && s.value <= 1 && matches!(s.index as u8, desc::AUDIO_IN_IF | desc::AUDIO_OUT_IF) && s.index < 256 =>
            {
                let i = (s.index as u8 == desc::AUDIO_OUT_IF) as usize;
                self.alt[i] = s.value as u8;
                fx.alt = Some((s.index as u8, s.value as u8));
                self.status_in()
            }
            (false, CLEAR_FEATURE | SET_FEATURE) if recipient == 2 && s.value == 0 => {
                let halt = s.request == SET_FEATURE;
                match s.index as u8 {
                    0x81 => self.halted_in = halt,
                    0x01 => self.halted_out = halt,
                    0x00 | 0x80 => return self.status_in(),
                    // an isochronous endpoint has no halt: clearing it is nothing, setting it stalls
                    ep if self.is_audio_ep(ep) && !halt => return self.status_in(),
                    ep if self.cdc_bit(ep).is_some() => {
                        let b = self.cdc_bit(ep).unwrap_or(0);
                        self.cdc_halt = if halt { self.cdc_halt | b } else { self.cdc_halt & !b };
                    }
                    _ => return Action::Stall,
                }
                fx.halt = Some((s.index as u8, halt));
                self.status_in()
            }
            // Remote wake-up isn't offered (CONFIG says so): device features stall.
            _ => Action::Stall,
        }
    }

    fn class(&mut self, s: Setup) -> Action {
        // UAC1's sampling frequency control on a streaming endpoint: one rate, so SET_CUR is taken and dropped and the
        // reads all give it (no host should ask: the format says there is no such control; Windows may anyway).
        if s.request_type & 0x1F == 2 && self.is_audio_ep(s.index as u8) && s.index < 256 && s.value >> 8 == 1 {
            return match (s.is_in(), s.request) {
                (false, UAC_SET_CUR) if s.length <= 3 && s.length > 0 => {
                    self.stage = Stage::DataOut { got: 0, want: s.length, keep: Keep::Drop };
                    Action::ReceiveOut
                }
                (true, UAC_GET_CUR | UAC_GET_MIN | UAC_GET_MAX) => self.send_scratch(&desc::AUDIO_RATE, s.length),
                (true, UAC_GET_RES) => self.send_scratch(&desc::AUDIO_RATE_RES, s.length),
                _ => Action::Stall,
            };
        }
        // CDC ACM on the communication interface (LINK-79)
        if self.cdc && s.request_type & 0x1F == 1 && s.index == desc::CDC_COMM_IF as u16 {
            return match (s.is_in(), s.request) {
                (false, CDC_SET_LINE_CODING) if s.length == 7 => {
                    self.stage = Stage::DataOut { got: 0, want: 7, keep: Keep::Line };
                    Action::ReceiveOut
                }
                (true, CDC_GET_LINE_CODING) => self.send(Src::Line, s.length),
                (false, CDC_SET_CONTROL_LINE_STATE) => {
                    self.dtr = s.value & 1 != 0;
                    self.status_in()
                }
                (false, CDC_SEND_BREAK) => self.status_in(),
                _ => Action::Stall,
            };
        }
        if s.request_type & 0x1F != 1 || s.index != 0 {
            return Action::Stall;
        }
        match (s.is_in(), s.request) {
            (false, HID_SET_IDLE) => {
                self.idle = (s.value >> 8) as u8;
                self.status_in()
            }
            (false, HID_SET_PROTOCOL) => {
                self.protocol = s.value as u8;
                self.status_in()
            }
            (true, HID_GET_IDLE) => self.send_scratch(&[self.idle], s.length),
            (true, HID_GET_PROTOCOL) => self.send_scratch(&[self.protocol], s.length),
            // Output report 0xF0 (type 2) through EP0: 64 bytes with the ID.
            (false, HID_SET_REPORT) if s.value == 0x02F0 && s.length as usize == REPORT_LEN => {
                self.stage = Stage::DataOut { got: 0, want: s.length, keep: Keep::Report };
                Action::ReceiveOut
            }
            // GET_REPORT has nothing to give (replies come on EP1 IN): stall, as Artery's demo does for 0xF0.
            (true, HID_GET_REPORT) => Action::Stall,
            _ => Action::Stall,
        }
    }

    fn descriptor(&mut self, s: Setup) -> Action {
        let (ty, idx) = ((s.value >> 8) as u8, s.value as u8);
        let src = match (ty, idx) {
            (1, 0) if self.cdc => Src::Static(&desc::DEVICE_FULL),
            (1, 0) if self.audio => Src::Static(&desc::DEVICE_AUDIO),
            (1, 0) => Src::Static(&desc::DEVICE),
            (2, 0) => Src::Static(self.config_desc()),
            (3, 0) => Src::Static(&desc::LANG),
            (3, 1) => Src::Static(&desc::MANUFACTURER),
            (3, 2) if self.audio => Src::Static(&desc::PRODUCT_AUDIO),
            (3, 2) => Src::Static(&desc::PRODUCT),
            (3, 3) => Src::Serial,
            (0x21, 0) => Src::Static(&self.config_desc()[desc::HID_OFFSET..desc::HID_OFFSET + 9]),
            (0x22, 0) => Src::Static(&desc::REPORT),
            (0x0F, 0) if self.cdc => Src::Static(&desc::BOS),
            _ => return Action::Stall,
        };
        self.send(src, s.length)
    }

    fn send_scratch(&mut self, b: &[u8], asked: u16) -> Action {
        self.scratch = [0; 3];
        self.scratch[..b.len()].copy_from_slice(b);
        // `src` for Scratch is the whole 3-byte array: cut to what was put there.
        let len = (b.len() as u16).min(asked);
        self.stage = Stage::DataIn { src: Src::Scratch, off: 0, len, zlp: false };
        self.first_in()
    }

    fn send(&mut self, src: Src, asked: u16) -> Action {
        let total = self.src(src).len() as u16;
        let len = total.min(asked);
        let zlp = len < asked && len.is_multiple_of(MAX_PACKET as u16);
        self.stage = Stage::DataIn { src, off: 0, len, zlp };
        self.first_in()
    }

    fn first_in(&mut self) -> Action {
        match self.stage {
            Stage::DataIn { off, len, .. } => Action::In(Chunk { len: (len - off).min(MAX_PACKET as u16) as u8 }),
            _ => Action::Wait,
        }
    }

    fn status_in(&mut self) -> Action {
        self.stage = Stage::StatusIn;
        Action::StatusIn
    }

    /// The IN packet we loaded went out (the host acknowledged it).
    pub fn in_done(&mut self, fx: &mut Effects) -> Action {
        match self.stage {
            Stage::DataIn { src, off, len, zlp } => {
                let sent = (len - off).min(MAX_PACKET as u16);
                let off = off + sent;
                if off < len {
                    self.stage = Stage::DataIn { src, off, len, zlp };
                    Action::In(Chunk { len: (len - off).min(MAX_PACKET as u16) as u8 })
                } else if zlp {
                    self.stage = Stage::DataIn { src, off, len, zlp: false };
                    Action::In(Chunk { len: 0 })
                } else {
                    // The last packet: the host's status OUT comes next.
                    self.stage = Stage::DataIn { src, off, len, zlp: false };
                    Action::Wait
                }
            }
            Stage::StatusIn => {
                fx.address = self.pending_address.take();
                self.stage = Stage::Idle;
                Action::Wait
            }
            _ => Action::Wait,
        }
    }

    /// An OUT packet (not a SETUP): SET_REPORT data, or the status OUT that ends a read.
    pub fn out(&mut self, data: &[u8]) -> Action {
        match self.stage {
            Stage::DataOut { got, want, keep } => {
                let n = data.len().min((want - got) as usize);
                match keep {
                    Keep::Report => self.report[got as usize..got as usize + n].copy_from_slice(&data[..n]),
                    Keep::Line => self.line[got as usize..got as usize + n].copy_from_slice(&data[..n]),
                    Keep::Drop => {}
                }
                let got = got + n as u16;
                if got >= want || data.len() < MAX_PACKET {
                    self.report_ready = keep == Keep::Report && got == want;
                    self.status_in()
                } else {
                    self.stage = Stage::DataOut { got, want, keep };
                    Action::ReceiveOut
                }
            }
            _ => {
                self.stage = Stage::Idle;
                Action::Wait
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctl() -> Control {
        Control::new(desc::serial([1, 2, 3]))
    }

    fn get(c: &mut Control, ty: u8, idx: u8, len: u16) -> Vec<u8> {
        let mut fx = Effects::default();
        let raw = [0x80, GET_DESCRIPTOR, idx, ty, 0, 0, len as u8, (len >> 8) as u8];
        let mut a = c.setup(&raw, &mut fx);
        let mut out = Vec::new();
        let mut packets = 0;
        while let Action::In(ch) = a {
            assert_eq!(c.chunk().len(), ch.len as usize);
            out.extend_from_slice(c.chunk());
            packets += 1;
            a = c.in_done(&mut fx);
        }
        assert_eq!(a, Action::Wait);
        assert!(packets >= 1);
        assert_eq!(c.out(&[]), Action::Wait);
        out
    }

    #[test]
    fn descriptors() {
        let mut c = ctl();
        assert_eq!(get(&mut c, 1, 0, 64), desc::DEVICE);
        assert_eq!(get(&mut c, 1, 0, 8), &desc::DEVICE[..8]);
        assert_eq!(get(&mut c, 2, 0, 9), &desc::CONFIG[..9]);
        assert_eq!(get(&mut c, 2, 0, 0xFF), desc::CONFIG);
        assert_eq!(get(&mut c, 0x22, 0, 0x1FF), desc::REPORT);
        assert_eq!(get(&mut c, 0x21, 0, 9)[1], 0x21);
        assert_eq!(get(&mut c, 3, 3, 255), desc::serial([1, 2, 3]));
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x80, 6, 0xEE, 3, 0, 0, 0x12, 0], &mut fx), Action::Stall);
    }

    #[test]
    fn exact_multiple_of_64_ends_with_a_zlp() {
        static B128: [u8; 128] = [7; 128];
        let mut c = ctl();
        let mut fx = Effects::default();
        c.setup(&[0x80, 6, 0, 1, 0, 0, 0, 1], &mut fx);
        c.stage = Stage::Idle;
        assert_eq!(c.send(Src::Static(&B128), 256), Action::In(Chunk { len: 64 }));
        assert_eq!(c.in_done(&mut fx), Action::In(Chunk { len: 64 }));
        assert_eq!(c.in_done(&mut fx), Action::In(Chunk { len: 0 }));
        assert_eq!(c.in_done(&mut fx), Action::Wait);
        // Asked for exactly 128: no ZLP.
        assert_eq!(c.send(Src::Static(&B128), 128), Action::In(Chunk { len: 64 }));
        assert_eq!(c.in_done(&mut fx), Action::In(Chunk { len: 64 }));
        assert_eq!(c.in_done(&mut fx), Action::Wait);
    }

    #[test]
    fn address_after_the_status_stage() {
        let mut c = ctl();
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x00, SET_ADDRESS, 9, 0, 0, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.address, None);
        c.in_done(&mut fx);
        assert_eq!(fx.address, Some(9));
    }

    #[test]
    fn configuration_and_status() {
        let mut c = ctl();
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.configured, Some(1));
        assert!(c.configured());
        assert_eq!(c.setup(&[0x80, GET_CONFIGURATION, 0, 0, 0, 0, 1, 0], &mut fx), Action::In(Chunk { len: 1 }));
        assert_eq!(c.chunk(), &[1]);
        assert_eq!(c.setup(&[0x80, GET_STATUS, 0, 0, 0, 0, 2, 0], &mut fx), Action::In(Chunk { len: 2 }));
        assert_eq!(c.chunk(), &[1, 0]);
        assert_eq!(c.setup(&[0x02, SET_FEATURE, 0, 0, 0x81, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.halt, Some((0x81, true)));
        c.setup(&[0x82, GET_STATUS, 0, 0, 0x81, 0, 2, 0], &mut fx);
        assert_eq!(c.chunk(), &[1, 0]);
        assert_eq!(c.setup(&[0x00, SET_CONFIGURATION, 2, 0, 0, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(c.setup(&[0x00, SET_FEATURE, 1, 0, 0, 0, 0, 0], &mut fx), Action::Stall);
    }

    #[test]
    fn audio_descriptors_and_interfaces() {
        let mut c = Control::new_audio(desc::serial([1, 2, 3]));
        assert_eq!(get(&mut c, 1, 0, 64), desc::DEVICE_AUDIO);
        assert_eq!(get(&mut c, 2, 0, 9)[2], 0xD6);
        assert_eq!(get(&mut c, 2, 0, 0xFFFF), desc::CONFIG_AUDIO);
        assert_eq!(get(&mut c, 0x21, 0, 9), &desc::CONFIG[desc::HID_OFFSET..desc::HID_OFFSET + 9]);
        let mut fx = Effects::default();
        c.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx);
        // alternate 1 on the IN stream, then back to 0
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 1, 0, 2, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.alt, Some((2, 1)));
        assert_eq!(c.alt(2), 1);
        assert_eq!(c.setup(&[0x81, GET_INTERFACE, 0, 0, 2, 0, 1, 0], &mut fx), Action::In(Chunk { len: 1 }));
        assert_eq!(c.chunk(), &[1]);
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 1, 0, 3, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.alt, Some((3, 1)));
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 2, 0, 3, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 0, 0, 1, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 1, 0, 0, 0, 0, 0], &mut fx), Action::Stall);
        // a new configuration puts both streams back to alternate 0
        c.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx);
        assert_eq!((c.alt(2), c.alt(3)), (0, 0));
        // the sampling frequency: read as 16000, a SET_CUR taken and dropped (never a HID report)
        assert_eq!(c.setup(&[0xA2, UAC_GET_CUR, 0, 1, 0x82, 0, 3, 0], &mut fx), Action::In(Chunk { len: 3 }));
        assert_eq!(c.chunk(), &desc::AUDIO_RATE);
        assert_eq!(c.setup(&[0x22, UAC_SET_CUR, 0, 1, 0x03, 0, 3, 0], &mut fx), Action::ReceiveOut);
        assert_eq!(c.out(&[0x44, 0xAC, 0]), Action::StatusIn);
        assert_eq!(c.take_report(), None);
        // endpoint status and clearing a halt that can't be
        assert_eq!(c.setup(&[0x82, GET_STATUS, 0, 0, 0x82, 0, 2, 0], &mut fx), Action::In(Chunk { len: 2 }));
        assert_eq!(c.setup(&[0x02, CLEAR_FEATURE, 0, 0, 0x03, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(c.setup(&[0x02, SET_FEATURE, 0, 0, 0x03, 0, 0, 0], &mut fx), Action::Stall);
        // stock's device has none of it
        let mut s = ctl();
        s.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx);
        assert_eq!(s.setup(&[0x01, SET_INTERFACE, 1, 0, 2, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(s.setup(&[0xA2, UAC_GET_CUR, 0, 1, 0x82, 0, 3, 0], &mut fx), Action::Stall);
        assert_eq!(get(&mut s, 2, 0, 0xFF), desc::CONFIG);
    }

    /// LINK-80: the whole composite says USB 2.01 and answers the BOS descriptor and MS OS 2.0's set, which gives
    /// the screen mirror's vendor interface WinUSB (Windows listed it with driver error 28 before). Stock's device and
    /// the audio-only one stay USB 2.00 and answer neither.
    #[test]
    fn winusb_for_the_mirror_interface() {
        let mut c = Control::new_full(desc::serial([1, 2, 3]));
        let dev = get(&mut c, 1, 0, 18);
        assert_eq!(&dev[2..4], &[0x01, 0x02], "bcdUSB 2.01");
        assert_eq!(&dev[4..], &desc::DEVICE_AUDIO[4..], "the rest as the audio device's");
        // BOS: its own total length, the platform capability's length and the set's length and vendor code
        let bos = get(&mut c, 0x0F, 0, 5);
        assert_eq!(bos, &desc::BOS[..5]);
        let bos = get(&mut c, 0x0F, 0, 0xFF);
        assert_eq!(bos.len(), u16::from_le_bytes([bos[2], bos[3]]) as usize);
        assert_eq!(bos[5] as usize, bos.len() - 5);
        assert_eq!(&bos[29..33], &[desc::MS_OS_20.len() as u8, 0, desc::MS_VENDOR_CODE, 0]);
        // the set by its vendor request: every header's length adds up, interface 6, "WINUSB"
        let mut fx = Effects::default();
        let a = c.setup(&[0xC0, desc::MS_VENDOR_CODE, 0, 0, 7, 0, 0xFF, 0], &mut fx);
        assert_eq!(a, Action::In(Chunk { len: 46 }));
        let set = c.chunk().to_vec();
        assert_eq!(set, desc::MS_OS_20);
        assert_eq!(u16::from_le_bytes([set[8], set[9]]) as usize, set.len());
        assert_eq!(u16::from_le_bytes([set[16], set[17]]) as usize, set.len() - 10);
        assert_eq!(set[22], desc::MIRROR_IF);
        assert_eq!(u16::from_le_bytes([set[24], set[25]]) as usize, set.len() - 18);
        assert_eq!(&set[30..38], b"WINUSB\0\0");
        // another wIndex or vendor code: stalled
        assert_eq!(c.setup(&[0xC0, desc::MS_VENDOR_CODE, 0, 0, 8, 0, 0xFF, 0], &mut fx), Action::Stall);
        assert_eq!(c.setup(&[0xC0, 0x21, 0, 0, 7, 0, 0xFF, 0], &mut fx), Action::Stall);
        // stock's device and the audio-only one: USB 2.00, no BOS, no set
        for mut c in [ctl(), Control::new_audio(desc::serial([1, 2, 3]))] {
            assert_eq!(&get(&mut c, 1, 0, 18)[2..4], &[0x00, 0x02]);
            assert_eq!(c.setup(&[0x80, GET_DESCRIPTOR, 0, 0x0F, 0, 0, 5, 0], &mut fx), Action::Stall);
            assert_eq!(c.setup(&[0xC0, desc::MS_VENDOR_CODE, 0, 0, 7, 0, 0xFF, 0], &mut fx), Action::Stall);
        }
    }

    /// LINK-79: the whole composite's descriptors and the ACM requests; the CDC endpoints' halt; stock's and the
    /// audio-only device answer none of it.
    #[test]
    fn cdc_requests() {
        let mut c = Control::new_full(desc::serial([1, 2, 3]));
        assert_eq!(get(&mut c, 2, 0, 0xFFFF), desc::CONFIG_FULL);
        assert_eq!(get(&mut c, 1, 0, 18), desc::DEVICE_FULL);
        let mut fx = Effects::default();
        c.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx);
        // GET_LINE_CODING: the default; SET_LINE_CODING kept and read back
        assert_eq!(c.setup(&[0xA1, CDC_GET_LINE_CODING, 0, 0, 4, 0, 7, 0], &mut fx), Action::In(Chunk { len: 7 }));
        assert_eq!(c.chunk(), &desc::LINE_CODING);
        let lc = [0x80, 0x25, 0, 0, 0, 0, 8];
        assert_eq!(c.setup(&[0x21, CDC_SET_LINE_CODING, 0, 0, 4, 0, 7, 0], &mut fx), Action::ReceiveOut);
        assert_eq!(c.out(&lc), Action::StatusIn);
        assert_eq!(c.line_coding(), lc);
        assert_eq!(c.take_report(), None, "never a HID report");
        // DTR
        assert_eq!(c.setup(&[0x21, CDC_SET_CONTROL_LINE_STATE, 3, 0, 4, 0, 0, 0], &mut fx), Action::StatusIn);
        assert!(c.dtr());
        assert_eq!(c.setup(&[0x21, CDC_SEND_BREAK, 0xFF, 0xFF, 4, 0, 0, 0], &mut fx), Action::StatusIn);
        // on the data interface or the HID one: not ACM
        assert_eq!(c.setup(&[0x21, CDC_SET_CONTROL_LINE_STATE, 0, 0, 5, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(c.setup(&[0x21, CDC_SET_CONTROL_LINE_STATE, 0, 0, 0, 0, 0, 0], &mut fx), Action::Stall);
        assert!(c.dtr());
        // interfaces 4 and 5 have alternate 0 only
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 0, 0, 5, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 1, 0, 5, 0, 0, 0], &mut fx), Action::Stall);
        // halt on the bulk IN endpoint, read back, cleared
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x02, SET_FEATURE, 0, 0, 0x84, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.halt, Some((0x84, true)));
        c.setup(&[0x82, GET_STATUS, 0, 0, 0x84, 0, 2, 0], &mut fx);
        assert_eq!(c.chunk(), &[1, 0]);
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x02, CLEAR_FEATURE, 0, 0, 0x84, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.halt, Some((0x84, false)));
        c.setup(&[0x82, GET_STATUS, 0, 0, 0x84, 0, 2, 0], &mut fx);
        assert_eq!(c.chunk(), &[0, 0]);
        // LINK-80: the screen mirror's interface 6 (alternate 0 only) and its bulk endpoint's halt
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 0, 0, desc::MIRROR_IF, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(c.setup(&[0x01, SET_INTERFACE, 1, 0, desc::MIRROR_IF, 0, 0, 0], &mut fx), Action::Stall);
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x02, SET_FEATURE, 0, 0, desc::MIRROR_EP, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.halt, Some((desc::MIRROR_EP, true)));
        c.setup(&[0x82, GET_STATUS, 0, 0, desc::MIRROR_EP, 0, 2, 0], &mut fx);
        assert_eq!(c.chunk(), &[1, 0]);
        c.setup(&[0x82, GET_STATUS, 0, 0, 0x84, 0, 2, 0], &mut fx);
        assert_eq!(c.chunk(), &[0, 0], "its own bit");
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x02, CLEAR_FEATURE, 0, 0, desc::MIRROR_EP, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(fx.halt, Some((desc::MIRROR_EP, false)));
        // a bus reset keeps the function, forgets DTR and the coding
        c.reset();
        assert!(!c.dtr());
        assert_eq!(get(&mut c, 2, 0, 0xFFFF), desc::CONFIG_FULL);
        // the audio-only device has none of it
        let mut a = Control::new_audio(desc::serial([1, 2, 3]));
        a.setup(&[0x00, SET_CONFIGURATION, 1, 0, 0, 0, 0, 0], &mut fx);
        assert_eq!(a.setup(&[0xA1, CDC_GET_LINE_CODING, 0, 0, 4, 0, 7, 0], &mut fx), Action::Stall);
        assert_eq!(a.setup(&[0x02, SET_FEATURE, 0, 0, 0x84, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(a.setup(&[0x02, SET_FEATURE, 0, 0, desc::MIRROR_EP, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(a.setup(&[0x01, SET_INTERFACE, 0, 0, desc::MIRROR_IF, 0, 0, 0], &mut fx), Action::Stall);
        assert_eq!(get(&mut a, 2, 0, 0xFFFF), desc::CONFIG_AUDIO);
    }

    #[test]
    fn hid_requests() {
        let mut c = ctl();
        let mut fx = Effects::default();
        assert_eq!(c.setup(&[0x21, HID_SET_IDLE, 0, 0, 0, 0, 0, 0], &mut fx), Action::StatusIn);
        assert_eq!(c.setup(&[0xA1, HID_GET_REPORT, 0xF0, 1, 0, 0, 64, 0], &mut fx), Action::Stall);
        // SET_REPORT 0xF0 output, 64 bytes in one packet.
        assert_eq!(c.setup(&[0x21, HID_SET_REPORT, 0xF0, 2, 0, 0, 64, 0], &mut fx), Action::ReceiveOut);
        let mut r = [0u8; 64];
        r[0] = 0xF0;
        r[1] = 5;
        assert_eq!(c.out(&r), Action::StatusIn);
        assert_eq!(c.take_report(), Some(r));
        assert_eq!(c.take_report(), None);
        // Other reports stall.
        assert_eq!(c.setup(&[0x21, HID_SET_REPORT, 0x02, 2, 0, 0, 64, 0], &mut fx), Action::Stall);
    }
}
