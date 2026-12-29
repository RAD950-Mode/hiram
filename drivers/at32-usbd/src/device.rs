//! The device: bus reset, endpoint 0 through [`Control`], EP1's two 64-byte interrupt endpoints, and with the audio
//! function ([`Usbd::new_audio`], LINK-78) EP2 IN and EP3 OUT isochronous, double-buffered. Polled: call
//! [`Usbd::poll`] from the USB low-priority interrupt (IRQ 20, USB_LP / CAN1_RX0) or a loop. The registers go through
//! [`Regs`], so the host tests run the same code against a model of the block ([`tests`]). With the CDC-ACM function
//! as well ([`Usbd::new_full`], LINK-79): EP4 bulk both ways (the serial port's data, 64-byte packets) and EP5's
//! notification endpoint, declared and never armed; its packet memory is the enlarged buffer ([`FULL_LAYOUT`]).

use crate::control::{Action, Control, Effects};
use crate::desc::{AUDIO_IN_IF, AUDIO_OUT_IF, AUDIO_PACKET, CDC_PACKET, MIRROR_EP, MIRROR_PACKET};
use crate::desc;
use crate::frame::REPORT_LEN;
use crate::regs::*;

/// Register and packet-memory access (16-bit; offsets from [`USB_BASE`], packet addresses the block's own).
pub trait Regs {
    fn read(&self, off: u32) -> u16;
    fn write(&mut self, off: u32, v: u16);
    fn pma_read(&self, addr: u16) -> u16;
    fn pma_write(&mut self, addr: u16, v: u16);
}

/// What [`Usbd::poll`] saw, for the caller's log or screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Seen {
    pub resets: u32,
    pub setups: u32,
    pub reports_in: u32,
    pub reports_out: u32,
    /// Isochronous packets: sent on EP2 IN, received on EP3 OUT.
    pub audio_in: u32,
    pub audio_out: u32,
    /// CDC data packets: sent on EP4 IN, received on EP4 OUT.
    pub cdc_in: u32,
    pub cdc_out: u32,
    /// Screen mirror packets sent on EP6 IN.
    pub mirror_in: u32,
}

/// The audio function's ties to the image, called from [`Usbd::poll`] (the USB interrupt): plain functions, so the
/// driver keeps no state of the image's.
#[derive(Clone, Copy)]
pub struct AudioHooks {
    /// The next IN packet into the buffer: its length in bytes (at most [`AUDIO_PACKET`], even).
    pub fill: fn(&mut [u8; AUDIO_PACKET]) -> usize,
    /// An OUT packet as it came.
    pub sink: fn(&[u8]),
    /// A streaming interface's alternate setting changed (interface, alternate; 0 also at a bus reset or a new
    /// configuration), before its endpoint's first packet.
    pub alt: fn(u8, u8),
}

pub struct Usbd<R: Regs> {
    pub regs: R,
    ctl: Control,
    layout: Layout,
    audio: Option<AudioHooks>,
    /// EP2 IN's buffer due next when it was last served (its DTOG_TX): the same again, two packets went since.
    iso_next: bool,
    out: Option<[u8; REPORT_LEN]>,
    in_busy: bool,
    /// The CDC function (LINK-79): a packet from the host not taken yet (EP4 OUT NAKed meanwhile), and EP4 IN busy.
    cdc_out: Option<([u8; CDC_PACKET], u8)>,
    cdc_busy: bool,
    /// The screen mirror's bulk endpoint (LINK-80): EP6 IN busy, and its last packet was a full 64 (a burst then owes
    /// the host a short one).
    mirror_busy: bool,
    mirror_full: bool,
    pub seen: Seen,
}

/// The interrupts the device takes: transfers and bus reset (stock also takes suspend, wake-up, errors and the
/// frame interrupts; nothing here needs them).
pub const CNTR_RUN: u16 = CNTR_CTRM | CNTR_RESETM;

impl<R: Regs> Usbd<R> {
    /// `uid`: the chip's unique ID ([`crate::at32::uid`]), for stock's serial number string.
    pub fn new(regs: R, uid: [u32; 3]) -> Self {
        Self::with(regs, Control::new(desc::serial(uid)), STOCK_LAYOUT, None)
    }

    fn with(regs: R, ctl: Control, layout: Layout, audio: Option<AudioHooks>) -> Self {
        Self { regs, ctl, layout, audio, iso_next: false, out: None, in_busy: false, cdc_out: None, cdc_busy: false, mirror_busy: false, mirror_full: false, seen: Seen::default() }
    }

    /// The composite device (LINK-78): stock's HID interface as [`Usbd::new`]'s, and a USB Audio Class 1 function,
    /// 16 kHz mono 16-bit each way, its samples through `hooks`. Packet memory in [`AUDIO_LAYOUT`].
    pub fn new_audio(regs: R, uid: [u32; 3], hooks: AudioHooks) -> Self {
        Self::with(regs, Control::new_audio(desc::serial(uid)), AUDIO_LAYOUT, Some(hooks))
    }

    /// The whole composite (LINK-79): [`Usbd::new_audio`]'s device and a CDC-ACM serial port (the CAT port), its bytes
    /// through [`Usbd::cdc_take`] and [`Usbd::cdc_send`]. Packet memory in [`FULL_LAYOUT`], past 512 bytes: `regs`
    /// must address the enlarged buffer (`at32::At32Ex`, with CRM_MISC1's USBBUFS set before the block's clock).
    pub fn new_full(regs: R, uid: [u32; 3], hooks: AudioHooks) -> Self {
        Self::with(regs, Control::new_full(desc::serial(uid)), FULL_LAYOUT, Some(hooks))
    }

    fn has_cdc(&self) -> bool {
        self.layout.cdc != [0; 3]
    }

    /// The host holds the serial port's DTR (a program has it open).
    pub fn cdc_dtr(&self) -> bool {
        self.ctl.dtr()
    }

    /// A packet from the host on the serial port (EP4 OUT), once: its bytes and count. Taking it lets the next in.
    pub fn cdc_take(&mut self) -> Option<([u8; CDC_PACKET], usize)> {
        let (b, n) = self.cdc_out.take()?;
        if self.ctl.configured() {
            self.set_rx(4, Stat::Valid);
        }
        Some((b, n as usize))
    }

    /// Queues up to 63 bytes on EP4 IN; how many went (0 while the last packet hasn't gone, or not configured).
    /// Never a whole 64: a full packet would leave the host's read waiting for a short one to end the transfer.
    pub fn cdc_send(&mut self, b: &[u8]) -> usize {
        if !self.ctl.configured() || self.cdc_busy || !self.has_cdc() || b.is_empty() {
            return 0;
        }
        let n = b.len().min(CDC_PACKET - 1);
        self.pma_put(self.layout.cdc[0], &b[..n]);
        self.regs.pma_write(count_tx(4), n as u16);
        self.set_tx(4, Stat::Valid);
        self.cdc_busy = true;
        self.seen.cdc_in += 1;
        n
    }

    /// EP4 IN can take a packet now.
    pub fn cdc_can_send(&self) -> bool {
        self.ctl.configured() && !self.cdc_busy && self.has_cdc()
    }

    fn has_mirror(&self) -> bool {
        self.layout.mirror != 0
    }

    /// EP6 IN (the screen mirror's bulk endpoint, LINK-80) can take a packet now.
    pub fn mirror_can_send(&self) -> bool {
        self.ctl.configured() && !self.mirror_busy && self.has_mirror()
    }

    /// Queues up to [`MIRROR_PACKET`] bytes on EP6 IN (none: a zero-length packet); false while the last hasn't gone
    /// (or not configured).
    pub fn mirror_send(&mut self, b: &[u8]) -> bool {
        if !self.mirror_can_send() {
            return false;
        }
        let n = b.len().min(MIRROR_PACKET);
        self.pma_put(self.layout.mirror, &b[..n]);
        self.regs.pma_write(count_tx(6), n as u16);
        self.set_tx(6, Stat::Valid);
        self.mirror_busy = true;
        self.mirror_full = n == MIRROR_PACKET;
        self.seen.mirror_in += 1;
        true
    }

    /// The last EP6 packet was a full one: a burst that ends now owes the host a short (zero-length) packet, so its
    /// read completes rather than waiting for more.
    pub fn mirror_owes_short(&self) -> bool {
        self.mirror_full
    }

    /// The streaming interface's alternate setting (1: the host is streaming on it).
    pub fn audio_alt(&self, iface: u8) -> u8 {
        self.ctl.alt(iface)
    }

    /// The block out of power-down and reset, interrupts on (stock's 0x0801CC90). The USB clock must run first.
    /// The host sees the device when the pull-up on D+ comes on with the block (see [`crate::at32`]).
    pub fn power_on(&mut self) {
        self.regs.write(CNTR, CNTR_FRES);
        // tSTARTUP (1 us) between leaving power-down and leaving reset: plenty at any clock.
        for _ in 0..200 {
            core::hint::spin_loop();
        }
        self.regs.write(CNTR, 0);
        self.regs.write(ISTR, 0);
        self.regs.write(CNTR, CNTR_RUN);
    }

    /// Reset and power down (the pull-up goes, the host sees a disconnect).
    pub fn power_off(&mut self) {
        self.regs.write(CNTR, CNTR_FRES);
        self.regs.write(ISTR, 0);
        self.regs.write(CNTR, CNTR_FRES | CNTR_PDWN);
        self.ctl.reset();
    }

    pub fn configured(&self) -> bool {
        self.ctl.configured()
    }

    /// Handles everything pending.
    pub fn poll(&mut self) {
        for _ in 0..64 {
            let istr = self.regs.read(ISTR);
            if istr & ISTR_RESET != 0 {
                self.regs.write(ISTR, !ISTR_RESET);
                self.bus_reset();
            } else if istr & ISTR_CTR != 0 {
                match (istr & ISTR_EP_ID) as u8 {
                    0 => self.ep0(),
                    1 => self.ep1(),
                    2 if self.audio.is_some() => self.ep2(),
                    3 if self.audio.is_some() => self.ep3(),
                    4 if self.has_cdc() => self.ep4(),
                    6 if self.has_mirror() => self.ep6(),
                    n => {
                        // Not ours: clear both flags so it can't hold the loop.
                        let e = self.regs.read(epr(n));
                        self.regs.write(epr(n), clear_ctr_rx(e) & !EP_CTR_TX);
                    }
                }
            } else {
                // Anything else stock would act on: clear and ignore.
                let other = istr & (ISTR_PMAOVR | ISTR_ERR | ISTR_WKUP | ISTR_SUSP | ISTR_SOF | ISTR_ESOF);
                if other != 0 {
                    self.regs.write(ISTR, !other);
                }
                return;
            }
        }
    }

    /// A report from the host (EP1 OUT or SET_REPORT), once. Taking it lets the next one in.
    pub fn take_report(&mut self) -> Option<[u8; REPORT_LEN]> {
        if let Some(r) = self.ctl.take_report() {
            return Some(r);
        }
        let r = self.out.take()?;
        if self.ctl.configured() {
            self.set_rx(1, Stat::Valid);
        }
        Some(r)
    }

    /// Queues a report on EP1 IN; false while the last one hasn't gone yet (or not configured).
    pub fn send_report(&mut self, r: &[u8; REPORT_LEN]) -> bool {
        if !self.ctl.configured() || self.in_busy {
            return false;
        }
        self.pma_put(self.layout.ep1_tx, r);
        self.regs.pma_write(count_tx(1), REPORT_LEN as u16);
        self.set_tx(1, Stat::Valid);
        self.in_busy = true;
        self.seen.reports_in += 1;
        true
    }

    /// EP1 IN can take a report now.
    pub fn can_send(&self) -> bool {
        self.ctl.configured() && !self.in_busy
    }

    /// Moves reports between the device and a [`crate::console::Pipe`] ([`crate::Console`]): call after
    /// [`poll`](Self::poll).
    pub fn pump<const TX: usize, const RX: usize>(&mut self, con: &mut crate::console::Pipe<TX, RX>) {
        if con.can_take() {
            if let Some(r) = self.take_report() {
                con.on_report(&r);
            }
        }
        if self.can_send() {
            if let Some(r) = con.next_report() {
                self.send_report(&r);
            }
        }
    }

    fn bus_reset(&mut self) {
        self.seen.resets += 1;
        self.ctl.reset();
        self.out = None;
        self.in_busy = false;
        self.regs.write(BTABLE, BTABLE_ADDR);
        let l = self.layout;
        for (n, tx, rx) in [(0u8, l.ep0_tx, l.ep0_rx), (1, l.ep1_tx, l.ep1_rx)] {
            self.regs.pma_write(addr_tx(n), tx);
            self.regs.pma_write(count_tx(n), 0);
            self.regs.pma_write(addr_rx(n), rx);
            self.regs.pma_write(count_rx(n), count_rx_blocks(64));
        }
        // A bus reset clears every EPnR; EP0 is a control endpoint, ready for a SETUP.
        let e = self.regs.read(epr(0));
        self.regs.write(epr(0), with_type(e, TYPE_CONTROL, 0));
        self.set_rx(0, Stat::Valid);
        self.set_tx(0, Stat::Nak);
        self.ep1_off();
        self.audio_off();
        self.cdc_off();
        self.mirror_off();
        self.regs.write(DADDR, DADDR_EF);
    }

    /// Both streams stopped (a bus reset, a configuration set): their endpoints disabled, the image told.
    fn audio_off(&mut self) {
        if let Some(h) = self.audio {
            self.iso_in(false);
            self.iso_out(false);
            (h.alt)(AUDIO_IN_IF, 0);
            (h.alt)(AUDIO_OUT_IF, 0);
        }
    }

    /// EP2 IN, isochronous: both buffers filled and the endpoint VALID, or disabled. Buffer 0 is the table's TX
    /// fields (sent while DTOG_TX is 0), buffer 1 its RX fields; the toggle starts at 0.
    fn iso_in(&mut self, on: bool) {
        let Some(h) = self.audio else { return };
        if !on {
            self.set_tx(2, Stat::Disabled);
            return;
        }
        let e = self.regs.read(epr(2));
        self.regs.write(epr(2), with_type(e, TYPE_ISO, 2));
        let e = self.regs.read(epr(2));
        self.regs.write(epr(2), reset_dtogs(e));
        let [b0, b1, ..] = self.layout.iso;
        self.regs.pma_write(addr_tx(2), b0);
        self.regs.pma_write(addr_rx(2), b1);
        self.iso_fill(h, false);
        self.iso_fill(h, true);
        self.iso_next = false;
        self.set_rx(2, Stat::Disabled);
        self.set_tx(2, Stat::Valid);
    }

    /// EP3 OUT, isochronous: both buffers ready and the endpoint VALID, or disabled. Buffer 0 is the table's TX
    /// fields (written while DTOG_RX is 0), buffer 1 its RX fields.
    fn iso_out(&mut self, on: bool) {
        if self.audio.is_none() {
            return;
        }
        if !on {
            self.set_rx(3, Stat::Disabled);
            return;
        }
        let e = self.regs.read(epr(3));
        self.regs.write(epr(3), with_type(e, TYPE_ISO, 3));
        let e = self.regs.read(epr(3));
        self.regs.write(epr(3), reset_dtogs(e));
        self.regs.pma_write(addr_tx(3), self.layout.iso[2]);
        self.regs.pma_write(count_tx(3), count_rx_blocks(audio::ISO_BUF));
        self.regs.pma_write(addr_rx(3), self.layout.iso[3]);
        self.regs.pma_write(count_rx(3), count_rx_blocks(audio::ISO_BUF));
        self.set_tx(3, Stat::Disabled);
        self.set_rx(3, Stat::Valid);
    }

    /// EP2 IN: a packet went (or its frame passed); the hardware flipped DTOG_TX to the buffer it sends next, so the
    /// other one, just sent, takes the next packet but one. Two buffers ride out an interrupt held off for up to a
    /// frame (the clock governor's switch, about 0.7 ms). Held off for longer, up to two, a second packet has gone and
    /// the toggle is back where it was: both buffers are refilled, the one due next first. Only the other was, once,
    /// and the one due next went out again with what it held: the remote head heard about 19 packets a second twice.
    fn ep2(&mut self) {
        let e = self.regs.read(epr(2));
        if e & EP_CTR_TX == 0 {
            self.regs.write(epr(2), clear_ctr_rx(e) & !EP_CTR_TX);
            return;
        }
        self.regs.write(epr(2), clear_ctr_tx(e));
        let Some(h) = self.audio else { return };
        let next = e & EP_DTOG_TX != 0; // the buffer due next
        if next == self.iso_next {
            self.iso_fill(h, next);
            self.seen.audio_in += 1;
        }
        self.iso_fill(h, !next);
        self.seen.audio_in += 1;
        self.iso_next = next;
    }

    /// The next packet into EP2 IN's buffer 0 or (`one`) 1.
    fn iso_fill(&mut self, h: AudioHooks, one: bool) {
        let (at, cnt) = if one { (self.layout.iso[1], count_rx(2)) } else { (self.layout.iso[0], count_tx(2)) };
        let mut b = [0u8; AUDIO_PACKET];
        let n = (h.fill)(&mut b).min(AUDIO_PACKET);
        self.pma_put(at, &b[..n]);
        self.regs.pma_write(cnt, n as u16);
    }

    /// EP3 OUT: a packet came into the buffer the toggle pointed at before the hardware flipped it.
    fn ep3(&mut self) {
        let e = self.regs.read(epr(3));
        if e & EP_CTR_RX == 0 {
            self.regs.write(epr(3), clear_ctr_tx(e) & !EP_CTR_RX);
            return;
        }
        self.regs.write(epr(3), clear_ctr_rx(e));
        let Some(h) = self.audio else { return };
        let (at, cnt) = if e & EP_DTOG_RX != 0 { (self.layout.iso[2], count_tx(3)) } else { (self.layout.iso[3], count_rx(3)) };
        let n = (self.regs.pma_read(cnt) & 0x3FF).min(AUDIO_PACKET as u16) as usize;
        let mut b = [0u8; AUDIO_PACKET];
        self.pma_get(at, &mut b[..n]);
        (h.sink)(&b[..n]);
        self.seen.audio_out += 1;
    }

    /// EP4 bulk both ways and EP5's interrupt IN, ready (a configuration set, a halt cleared): EP4 OUT VALID unless a
    /// packet waits to be taken, EP4 IN and EP5 NAKed (EP5 stays so: no notification is ever sent).
    fn cdc_on(&mut self) {
        if !self.has_cdc() {
            return;
        }
        let [tx, rx, int] = self.layout.cdc;
        self.regs.pma_write(addr_tx(4), tx);
        self.regs.pma_write(count_tx(4), 0);
        self.regs.pma_write(addr_rx(4), rx);
        self.regs.pma_write(count_rx(4), count_rx_blocks(CDC_PACKET as u16));
        self.regs.pma_write(addr_tx(5), int);
        self.regs.pma_write(count_tx(5), 0);
        for (n, ty) in [(4u8, TYPE_BULK), (5, TYPE_INTERRUPT)] {
            let e = self.regs.read(epr(n));
            self.regs.write(epr(n), with_type(e, ty, n as u16));
            let e = self.regs.read(epr(n));
            self.regs.write(epr(n), reset_dtogs(e));
        }
        self.cdc_busy = false;
        self.set_tx(4, Stat::Nak);
        self.set_rx(4, if self.cdc_out.is_none() { Stat::Valid } else { Stat::Nak });
        self.set_tx(5, Stat::Nak);
        self.set_rx(5, Stat::Disabled);
    }

    fn cdc_off(&mut self) {
        if !self.has_cdc() {
            return;
        }
        for n in [4u8, 5] {
            self.set_tx(n, Stat::Disabled);
            self.set_rx(n, Stat::Disabled);
        }
        self.cdc_busy = false;
        self.cdc_out = None;
    }

    /// EP4: a packet went (IN), or one came (OUT: held, the endpoint NAKed, until [`Usbd::cdc_take`]).
    fn ep4(&mut self) {
        let e = self.regs.read(epr(4));
        if e & EP_CTR_TX != 0 {
            self.regs.write(epr(4), clear_ctr_tx(e));
            self.cdc_busy = false;
        }
        let e = self.regs.read(epr(4));
        if e & EP_CTR_RX != 0 {
            let n = (self.regs.pma_read(count_rx(4)) & 0x3FF).min(CDC_PACKET as u16) as usize;
            let mut b = [0u8; CDC_PACKET];
            self.pma_get(self.layout.cdc[1], &mut b[..n]);
            self.regs.write(epr(4), clear_ctr_rx(e));
            self.seen.cdc_out += 1;
            self.cdc_out = Some((b, n as u8));
        }
    }

    /// EP6 bulk IN ready (a configuration set, a halt cleared): NAKed until a packet is queued, DATA0.
    fn mirror_on(&mut self) {
        if !self.has_mirror() {
            return;
        }
        self.regs.pma_write(addr_tx(6), self.layout.mirror);
        self.regs.pma_write(count_tx(6), 0);
        let e = self.regs.read(epr(6));
        self.regs.write(epr(6), with_type(e, TYPE_BULK, 6));
        let e = self.regs.read(epr(6));
        self.regs.write(epr(6), reset_dtogs(e));
        (self.mirror_busy, self.mirror_full) = (false, false);
        self.set_tx(6, Stat::Nak);
        self.set_rx(6, Stat::Disabled);
    }

    fn mirror_off(&mut self) {
        if !self.has_mirror() {
            return;
        }
        self.set_tx(6, Stat::Disabled);
        self.set_rx(6, Stat::Disabled);
        (self.mirror_busy, self.mirror_full) = (false, false);
    }

    /// EP6: a packet went.
    fn ep6(&mut self) {
        let e = self.regs.read(epr(6));
        if e & EP_CTR_TX != 0 {
            self.regs.write(epr(6), clear_ctr_tx(e));
            self.mirror_busy = false;
        } else {
            self.regs.write(epr(6), clear_ctr_rx(e) & !EP_CTR_TX);
        }
    }

    fn ep1_on(&mut self) {
        let e = self.regs.read(epr(1));
        self.regs.write(epr(1), with_type(e, TYPE_INTERRUPT, 1));
        let e = self.regs.read(epr(1));
        self.regs.write(epr(1), reset_dtogs(e));
        self.in_busy = false;
        self.set_tx(1, Stat::Nak);
        self.set_rx(1, if self.out.is_none() { Stat::Valid } else { Stat::Nak });
    }

    fn ep1_off(&mut self) {
        self.set_tx(1, Stat::Disabled);
        self.set_rx(1, Stat::Disabled);
        self.in_busy = false;
    }

    fn set_tx(&mut self, n: u8, s: Stat) {
        let e = self.regs.read(epr(n));
        self.regs.write(epr(n), with_stat_tx(e, s));
    }

    fn set_rx(&mut self, n: u8, s: Stat) {
        let e = self.regs.read(epr(n));
        self.regs.write(epr(n), with_stat_rx(e, s));
    }

    fn pma_put(&mut self, at: u16, b: &[u8]) {
        for (i, p) in b.chunks(2).enumerate() {
            let w = p[0] as u16 | (*p.get(1).unwrap_or(&0) as u16) << 8;
            self.regs.pma_write(at + 2 * i as u16, w);
        }
    }

    fn pma_get(&self, at: u16, b: &mut [u8]) {
        for i in 0..b.len().div_ceil(2) {
            let w = self.regs.pma_read(at + 2 * i as u16);
            b[2 * i] = w as u8;
            if 2 * i + 1 < b.len() {
                b[2 * i + 1] = (w >> 8) as u8;
            }
        }
    }

    fn ep0(&mut self) {
        let e = self.regs.read(epr(0));
        let mut fx = Effects::default();
        if e & EP_CTR_TX != 0 {
            self.regs.write(epr(0), clear_ctr_tx(e));
            let a = self.ctl.in_done(&mut fx);
            self.effects(fx);
            self.ep0_do(a);
            return;
        }
        if e & EP_CTR_RX != 0 {
            let n = (self.regs.pma_read(count_rx(0)) & 0x3FF).min(64) as usize;
            let mut buf = [0u8; 64];
            self.pma_get(self.layout.ep0_rx, &mut buf[..n]);
            self.regs.write(epr(0), clear_ctr_rx(e));
            let a = if e & EP_SETUP != 0 {
                self.seen.setups += 1;
                let mut s = [0u8; 8];
                s.copy_from_slice(&buf[..8]);
                self.ctl.setup(&s, &mut fx)
            } else {
                self.ctl.out(&buf[..n])
            };
            self.effects(fx);
            self.ep0_do(a);
        }
    }

    fn ep0_do(&mut self, a: Action) {
        match a {
            Action::In(c) => {
                let mut b = [0u8; 64];
                let n = c.len as usize;
                b[..n].copy_from_slice(self.ctl.chunk());
                self.pma_put(self.layout.ep0_tx, &b[..n]);
                self.regs.pma_write(count_tx(0), n as u16);
                self.set_tx(0, Stat::Valid);
                self.set_rx(0, Stat::Valid);
            }
            Action::StatusIn => {
                self.regs.pma_write(count_tx(0), 0);
                self.set_tx(0, Stat::Valid);
                self.set_rx(0, Stat::Valid);
            }
            Action::ReceiveOut | Action::Wait => self.set_rx(0, Stat::Valid),
            Action::Stall => {
                self.set_tx(0, Stat::Stall);
                self.set_rx(0, Stat::Stall);
            }
        }
    }

    fn effects(&mut self, fx: Effects) {
        if let Some(a) = fx.address {
            self.regs.write(DADDR, DADDR_EF | a as u16);
        }
        match fx.configured {
            Some(0) => {
                self.ep1_off();
                self.audio_off();
                self.cdc_off();
                self.mirror_off();
            }
            Some(_) => {
                self.ep1_on();
                self.audio_off();
                self.cdc_on();
                self.mirror_on();
            }
            None => {}
        }
        if let (Some((iface, alt)), Some(h)) = (fx.alt, self.audio) {
            (h.alt)(iface, alt);
            match iface {
                AUDIO_IN_IF => self.iso_in(alt == 1),
                AUDIO_OUT_IF => self.iso_out(alt == 1),
                _ => {}
            }
        }
        if let Some((MIRROR_EP, halt)) = fx.halt {
            if halt {
                self.set_tx(6, Stat::Stall);
            } else {
                self.mirror_on();
            }
        } else if let Some((ep, halt)) = fx.halt.filter(|&(ep, _)| ep & 0x0F >= 4) {
            let n = ep & 0x0F;
            match (halt, ep & 0x80 != 0) {
                (true, true) => self.set_tx(n, Stat::Stall),
                (true, false) => self.set_rx(n, Stat::Stall),
                // cleared: the endpoint ready again, its data toggle at DATA0
                (false, _) => self.cdc_on(),
            }
        } else if let Some((ep, halt)) = fx.halt {
            if halt {
                if ep == 0x81 {
                    self.set_tx(1, Stat::Stall)
                } else {
                    self.set_rx(1, Stat::Stall)
                }
            } else {
                self.ep1_on();
            }
        }
    }

    fn ep1(&mut self) {
        let e = self.regs.read(epr(1));
        if e & EP_CTR_TX != 0 {
            self.regs.write(epr(1), clear_ctr_tx(e));
            self.in_busy = false;
        }
        let e = self.regs.read(epr(1));
        if e & EP_CTR_RX != 0 {
            let n = (self.regs.pma_read(count_rx(1)) & 0x3FF).min(64) as usize;
            let mut b = [0xFFu8; REPORT_LEN];
            self.pma_get(self.layout.ep1_rx, &mut b[..n]);
            self.regs.write(epr(1), clear_ctr_rx(e));
            self.seen.reports_out += 1;
            // The endpoint stays NAKed (the hardware set it) until the report is taken.
            self.out = Some(b);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::console::Console;
    use crate::frame::{self, ACK, APP_HELLO, CONSOLE, FERRITE_HELLO, HANDSHAKE};

    /// A model of the USB block: EPnR write rules (CTR bits cleared by 0, toggles flipped by 1, the rest written),
    /// ISTR's clear-by-0 flags, packet memory (1280 bytes: the enlarged buffer's most); and a host that drives transactions through it.
    pub struct Model {
        pub ep: [u16; 8],
        pub cntr: u16,
        pub istr_flags: u16,
        pub daddr: u16,
        pub btable: u16,
        pub pma: [u16; 640],
    }

    impl Model {
        pub fn new() -> Self {
            Self { ep: [0; 8], cntr: CNTR_FRES | CNTR_PDWN, istr_flags: 0, daddr: 0, btable: 0, pma: [0; 640] }
        }
        fn ctr_ep(&self) -> Option<u8> {
            (0..8).find(|&n| self.ep[n as usize] & (EP_CTR_RX | EP_CTR_TX) != 0)
        }
        fn stat_tx(&self, n: u8) -> u16 {
            (self.ep[n as usize] & EP_STAT_TX) >> 4
        }
        fn stat_rx(&self, n: u8) -> u16 {
            (self.ep[n as usize] & EP_STAT_RX) >> 12
        }
        fn buf_rd(&self, at: u16, n: usize) -> Vec<u8> {
            (0..n).map(|i| (self.pma[(at as usize + i) / 2] >> (8 * ((at as usize + i) % 2))) as u8).collect()
        }
        fn buf_wr(&mut self, at: u16, b: &[u8]) {
            for (i, &c) in b.iter().enumerate() {
                let w = &mut self.pma[(at as usize + i) / 2];
                if (at as usize + i).is_multiple_of(2) {
                    *w = *w & 0xFF00 | c as u16;
                } else {
                    *w = *w & 0x00FF | (c as u16) << 8;
                }
            }
        }
        fn entry(&self, a: u16) -> u16 {
            self.pma[(self.btable + a) as usize / 2]
        }
    }

    impl Regs for Model {
        fn read(&self, off: u32) -> u16 {
            match off {
                0x00..=0x1C => self.ep[off as usize / 4],
                CNTR => self.cntr,
                ISTR => {
                    let mut v = self.istr_flags;
                    if let Some(n) = self.ctr_ep() {
                        v |= ISTR_CTR | n as u16;
                        if self.ep[n as usize] & EP_CTR_RX != 0 {
                            v |= 1 << 4;
                        }
                    }
                    v
                }
                DADDR => self.daddr,
                BTABLE => self.btable,
                _ => 0,
            }
        }
        fn write(&mut self, off: u32, v: u16) {
            match off {
                0x00..=0x1C => {
                    let c = self.ep[off as usize / 4];
                    let ctr = c & v & (EP_CTR_RX | EP_CTR_TX);
                    let tog = (c ^ v) & (EP_DTOG_RX | EP_STAT_RX | EP_DTOG_TX | EP_STAT_TX);
                    let rw = v & (EP_TYPE | EP_KIND | EP_EA);
                    self.ep[off as usize / 4] = ctr | tog | rw | (c & EP_SETUP);
                }
                CNTR => self.cntr = v,
                ISTR => self.istr_flags &= v,
                DADDR => self.daddr = v,
                BTABLE => self.btable = v,
                _ => {}
            }
        }
        fn pma_read(&self, addr: u16) -> u16 {
            self.pma[addr as usize / 2]
        }
        fn pma_write(&mut self, addr: u16, v: u16) {
            self.pma[addr as usize / 2] = v;
        }
    }

    /// The host side of the model: transactions as the hardware completes them.
    pub struct Host {
        pub dev: Usbd<Model>,
        pub nak: u32,
    }

    #[derive(Debug, PartialEq)]
    pub enum Hs {
        Ack,
        Nak,
        Stall,
    }

    impl Host {
        pub fn new() -> Self {
            let mut dev = Usbd::new(Model::new(), [0x1234_5678, 0x9ABC_DEF0, 0x1111_1111]);
            dev.power_on();
            assert_eq!(dev.regs.cntr, CNTR_RUN);
            Self { dev, nak: 0 }
        }

        pub fn reset(&mut self) {
            self.dev.regs.ep = [0; 8];
            self.dev.regs.daddr = 0;
            self.dev.regs.istr_flags |= ISTR_RESET;
            self.dev.poll();
            assert_eq!(self.dev.regs.istr_flags & ISTR_RESET, 0);
        }

        pub fn rx(&mut self, n: u8, data: &[u8], setup: bool) -> Hs {
            let m = &mut self.dev.regs;
            // The hardware takes a SETUP whatever STAT_RX says (unless disabled).
            if !setup {
                match m.stat_rx(n) {
                    1 => return Hs::Stall,
                    2 => {
                        self.nak += 1;
                        return Hs::Nak;
                    }
                    0 => panic!("OUT to a disabled endpoint"),
                    _ => {}
                }
            }
            let at = m.entry(addr_rx(n));
            m.buf_wr(at, data);
            let cnt = m.entry(count_rx(n)) & 0xFC00 | data.len() as u16;
            let i = (m.btable + count_rx(n)) as usize / 2;
            m.pma[i] = cnt;
            let e = &mut m.ep[n as usize];
            // Received: CTR_RX, STAT_RX -> NAK; a SETUP also sets STAT_TX NAK and the SETUP bit.
            *e = *e & !EP_STAT_RX | (2 << 12) | EP_CTR_RX;
            if setup {
                *e = (*e & !EP_STAT_TX) | (2 << 4) | EP_SETUP;
            } else {
                *e ^= EP_DTOG_RX;
                *e &= !EP_SETUP;
            }
            self.dev.poll();
            Hs::Ack
        }

        pub fn tx(&mut self, n: u8) -> Result<Vec<u8>, Hs> {
            let m = &mut self.dev.regs;
            match m.stat_tx(n) {
                1 => return Err(Hs::Stall),
                3 => {}
                _ => {
                    self.nak += 1;
                    return Err(Hs::Nak);
                }
            }
            let at = m.entry(addr_tx(n));
            let len = m.entry(count_tx(n)) & 0x3FF;
            let d = m.buf_rd(at, len as usize);
            let e = &mut m.ep[n as usize];
            *e = *e & !EP_STAT_TX | (2 << 4) | EP_CTR_TX;
            *e ^= EP_DTOG_TX;
            self.dev.poll();
            Ok(d)
        }

        /// A control read: SETUP, IN packets until a short one, status OUT.
        pub fn control_in(&mut self, setup: [u8; 8]) -> Result<Vec<u8>, Hs> {
            assert_eq!(self.rx(0, &setup, true), Hs::Ack);
            let mut all = Vec::new();
            loop {
                let p = self.tx(0)?;
                all.extend_from_slice(&p);
                if p.len() < 64 || all.len() >= u16::from_le_bytes([setup[6], setup[7]]) as usize {
                    break;
                }
            }
            assert_eq!(self.rx(0, &[], false), Hs::Ack);
            Ok(all)
        }

        /// A control write without data: SETUP, then the status IN (zero length).
        pub fn control_out(&mut self, setup: [u8; 8], data: &[u8]) -> Result<(), Hs> {
            assert_eq!(self.rx(0, &setup, true), Hs::Ack);
            for c in data.chunks(64) {
                match self.rx(0, c, false) {
                    Hs::Ack => {}
                    h => return Err(h),
                }
            }
            let z = self.tx(0)?;
            assert!(z.is_empty());
            Ok(())
        }

        pub fn enumerate(&mut self) {
            self.reset();
            let d = self.control_in([0x80, 6, 0, 1, 0, 0, 64, 0]).unwrap();
            assert_eq!(d, desc::DEVICE);
            self.reset();
            self.control_out([0x00, 5, 0x0B, 0, 0, 0, 0, 0], &[]).unwrap();
            assert_eq!(self.dev.regs.daddr, DADDR_EF | 0x0B);
            assert_eq!(self.control_in([0x80, 6, 0, 1, 0, 0, 18, 0]).unwrap(), desc::DEVICE);
            assert_eq!(self.control_in([0x80, 6, 0, 2, 0, 0, 9, 0]).unwrap(), &desc::CONFIG[..9]);
            assert_eq!(self.control_in([0x80, 6, 0, 2, 0, 0, 0xFF, 0]).unwrap(), desc::CONFIG);
            let s = self.control_in([0x80, 6, 3, 3, 0x09, 0x04, 0xFF, 0]).unwrap();
            assert_eq!(s, desc::serial([0x1234_5678, 0x9ABC_DEF0, 0x1111_1111]));
            self.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
            assert!(self.dev.configured());
            self.control_out([0x21, 0x0A, 0, 0, 0, 0, 0, 0], &[]).unwrap();
            let r = self.control_in([0x81, 6, 0, 0x22, 0, 0, 0xBE, 0]).unwrap();
            assert_eq!(r, desc::REPORT);
        }

        /// An isochronous IN transaction on endpoint `n`: the buffer DTOG_TX picks (0 the TX fields', 1 the RX
        /// fields'), then the toggle flipped and CTR_TX set, the status left VALID (as the hardware does). The interrupt
        /// isn't served.
        pub fn iso_in_late(&mut self, n: u8) -> Option<Vec<u8>> {
            let m = &mut self.dev.regs;
            if m.stat_tx(n) != 3 {
                return None;
            }
            assert_eq!(m.ep[n as usize] & EP_TYPE, TYPE_ISO);
            let (a, c) = if m.ep[n as usize] & EP_DTOG_TX == 0 { (addr_tx(n), count_tx(n)) } else { (addr_rx(n), count_rx(n)) };
            let d = m.buf_rd(m.entry(a), (m.entry(c) & 0x3FF) as usize);
            let e = &mut m.ep[n as usize];
            *e = (*e ^ EP_DTOG_TX) | EP_CTR_TX;
            Some(d)
        }

        /// [`Self::iso_in_late`] with the interrupt served at once.
        pub fn iso_in(&mut self, n: u8) -> Option<Vec<u8>> {
            let d = self.iso_in_late(n)?;
            self.dev.poll();
            Some(d)
        }

        /// An isochronous OUT transaction: into the buffer DTOG_RX picks, then the toggle flipped and CTR_RX set.
        pub fn iso_out(&mut self, n: u8, data: &[u8]) -> bool {
            let m = &mut self.dev.regs;
            if m.stat_rx(n) != 3 {
                return false;
            }
            let (a, c) = if m.ep[n as usize] & EP_DTOG_RX == 0 { (addr_tx(n), count_tx(n)) } else { (addr_rx(n), count_rx(n)) };
            let at = m.entry(a);
            assert!(data.len() <= ((m.entry(c) >> 10 & 0x1F) * 2) as usize, "more than the buffer");
            m.buf_wr(at, data);
            let i = (m.btable + c) as usize / 2;
            m.pma[i] = m.pma[i] & 0xFC00 | data.len() as u16;
            let e = &mut m.ep[n as usize];
            *e = (*e ^ EP_DTOG_RX) | EP_CTR_RX;
            self.dev.poll();
            true
        }

        pub fn out_report(&mut self, r: &[u8; 64]) -> Hs {
            self.rx(1, r, false)
        }
        pub fn in_report(&mut self) -> Result<Vec<u8>, Hs> {
            self.tx(1)
        }
    }

    #[test]
    fn enumerates_with_stock_identity() {
        let mut h = Host::new();
        h.enumerate();
        assert_eq!(h.dev.regs.stat_rx(1), 3);
        assert_eq!(h.dev.regs.stat_tx(1), 2);
        assert_eq!(h.dev.regs.ep[1] & EP_TYPE, TYPE_INTERRUPT);
        assert_eq!(h.dev.regs.ep[1] & EP_EA, 1);
        assert_eq!(h.dev.seen.resets, 2);
    }

    #[test]
    fn unknown_requests_stall_and_the_next_setup_clears_it() {
        let mut h = Host::new();
        h.enumerate();
        assert_eq!(h.control_in([0x80, 6, 0xEE, 3, 0, 0, 0x12, 0]), Err(Hs::Stall));
        assert_eq!(h.control_in([0x80, 6, 0, 1, 0, 0, 18, 0]).unwrap(), desc::DEVICE);
    }

    #[test]
    fn console_round_trip_over_ep1() {
        let mut h = Host::new();
        h.enumerate();
        let mut con = Console::new();
        assert_eq!(h.out_report(&frame::encode(HANDSHAKE, 0, APP_HELLO, 0xFF)), Hs::Ack);
        // Not taken yet: the next OUT is NAKed.
        assert_eq!(h.out_report(&frame::encode(CONSOLE, 0, b"sys\r", 0xFF)), Hs::Nak);
        h.dev.pump(&mut con);
        let r = h.in_report().unwrap();
        let f = frame::decode(&r).unwrap();
        assert_eq!((f.cmd, f.arg, f.data), (HANDSHAKE, ACK as u16, FERRITE_HELLO));
        assert_eq!(h.out_report(&frame::encode(CONSOLE, 0, b"sys\r", 0xFF)), Hs::Ack);
        h.dev.pump(&mut con);
        let line: Vec<u8> = core::iter::from_fn(|| con.read()).collect();
        assert_eq!(line, b"sys\r");
        // A long answer in several reports, each sent as the last one is collected.
        let answer: Vec<u8> = (0..200u32).map(|i| b'a' + (i % 26) as u8).collect();
        con.write(&answer);
        let mut got = Vec::new();
        for _ in 0..10 {
            h.dev.pump(&mut con);
            match h.in_report() {
                Ok(r) => got.extend_from_slice(frame::decode(&r).unwrap().data),
                Err(Hs::Nak) => break,
                Err(e) => panic!("{e:?}"),
            }
        }
        assert_eq!(got, answer);
        assert_eq!(h.dev.seen.reports_out, 2);
    }

    #[test]
    fn set_report_through_ep0() {
        let mut h = Host::new();
        h.enumerate();
        let r = frame::encode(CONSOLE, 0, b"flash\r", 0xFF);
        h.control_out([0x21, 0x09, 0xF0, 0x02, 0, 0, 64, 0], &r).unwrap();
        let mut con = Console::new();
        h.dev.pump(&mut con);
        let line: Vec<u8> = core::iter::from_fn(|| con.read()).collect();
        assert_eq!(line, b"flash\r");
    }

    #[test]
    fn a_bus_reset_unconfigures() {
        let mut h = Host::new();
        h.enumerate();
        h.reset();
        assert!(!h.dev.configured());
        assert!(!h.dev.send_report(&[0; 64]));
        assert_eq!(h.dev.regs.daddr, DADDR_EF);
    }

    #[test]
    fn halt_and_clear_on_ep1_in() {
        let mut h = Host::new();
        h.enumerate();
        h.control_out([0x02, 3, 0, 0, 0x81, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.in_report(), Err(Hs::Stall));
        h.control_out([0x02, 1, 0, 0, 0x81, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.dev.regs.ep[1] & (EP_DTOG_TX | EP_DTOG_RX), 0);
        assert!(h.dev.send_report(&[0xF0; 64]));
        assert_eq!(h.in_report().unwrap()[0], 0xF0);
    }

    mod audio_hooks {
        //! The image's side for the tests: IN packets numbered (each sample its packet's number), OUT packets kept.
        use std::sync::Mutex;
        pub static NEXT: Mutex<u16> = Mutex::new(0);
        pub static GOT: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
        pub static ALTS: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());
        /// Held by each test that uses these statics: the tests run in parallel.
        pub static ONE: Mutex<()> = Mutex::new(());
        pub fn fill(b: &mut [u8; super::AUDIO_PACKET]) -> usize {
            let mut n = NEXT.lock().unwrap();
            *n += 1;
            for c in b.chunks_mut(2).take(16) {
                c.copy_from_slice(&n.to_le_bytes());
            }
            32
        }
        pub fn sink(b: &[u8]) {
            GOT.lock().unwrap().push(b.to_vec());
        }
        pub fn alt(i: u8, a: u8) {
            ALTS.lock().unwrap().push((i, a));
        }
    }

    /// The composite device: enumerated with the audio descriptors, the HID console still answering; alternate 1
    /// on each stream starts its endpoint, packets go out in the order they were filled (the two buffers taken in
    /// turn as the toggle says) and come in to the sink; alternate 0 stops it.
    #[test]
    fn audio_streams() {
        use audio_hooks as a;
        let _one = a::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Host::new();
        h.dev = Usbd::new_audio(Model::new(), [0x1234_5678, 0x9ABC_DEF0, 0x1111_1111], AudioHooks { fill: a::fill, sink: a::sink, alt: a::alt });
        h.dev.power_on();
        h.reset();
        assert_eq!(h.control_in([0x80, 6, 0, 1, 0, 0, 18, 0]).unwrap(), desc::DEVICE_AUDIO);
        assert_eq!(h.control_in([0x80, 6, 0, 2, 0, 0, 0xFF, 0]).unwrap(), desc::CONFIG_AUDIO);
        h.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
        // the HID console as before, from its new buffers
        let mut con = Console::new();
        assert_eq!(h.out_report(&frame::encode(HANDSHAKE, 0, APP_HELLO, 0xFF)), Hs::Ack);
        h.dev.pump(&mut con);
        assert_eq!(frame::decode(&h.in_report().unwrap()).unwrap().data, FERRITE_HELLO);
        // nothing streams at alternate 0
        assert_eq!(h.iso_in(2), None);
        assert!(!h.iso_out(3, &[0; 32]));
        // IN on: the two pre-filled packets first, then each refilled as it goes
        *a::NEXT.lock().unwrap() = 0;
        h.control_out([0x01, 11, 1, 0, 2, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.dev.audio_alt(2), 1);
        assert!(a::ALTS.lock().unwrap().contains(&(2, 1)));
        let firsts: Vec<u16> = (0..20).map(|_| {
            let p = h.iso_in(2).unwrap();
            assert_eq!(p.len(), 32);
            u16::from_le_bytes([p[0], p[1]])
        }).collect();
        assert_eq!(firsts, (1..=20).collect::<Vec<u16>>());
        assert_eq!(h.dev.seen.audio_in, 20);
        // OUT on: packets into either buffer reach the sink whole and in order
        h.control_out([0x01, 11, 1, 0, 3, 0, 0, 0], &[]).unwrap();
        a::GOT.lock().unwrap().clear();
        for i in 0..6u8 {
            assert!(h.iso_out(3, &[i; 34]));
        }
        assert_eq!(*a::GOT.lock().unwrap(), (0..6u8).map(|i| vec![i; 34]).collect::<Vec<_>>());
        // a sampling-frequency read on the endpoint
        assert_eq!(h.control_in([0xA2, 0x81, 0, 1, 0x82, 0, 3, 0]).unwrap(), desc::AUDIO_RATE);
        // alternate 0 stops each; a bus reset stops both and says so
        h.control_out([0x01, 11, 0, 0, 2, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.iso_in(2), None);
        a::ALTS.lock().unwrap().clear();
        h.reset();
        assert!(!h.iso_out(3, &[0; 2]));
        assert_eq!(*a::ALTS.lock().unwrap(), [(2, 0), (3, 0)]);
    }

    /// LINK-78: the interrupt held off past a frame, two packets have gone when it comes: both buffers are refilled, so
    /// no packet goes out twice and none is out of order (the remote head heard about 19 a second again, Dec 27, 2026).
    #[test]
    fn a_late_interrupt_never_sends_a_packet_twice() {
        use audio_hooks as a;
        let _one = a::ONE.lock().unwrap_or_else(|e| e.into_inner());
        // from either buffer
        for before in [4, 5] {
            let mut h = Host::new();
            h.dev = Usbd::new_audio(Model::new(), [0x1234_5678, 0x9ABC_DEF0, 0x1111_1111], AudioHooks { fill: a::fill, sink: a::sink, alt: a::alt });
            h.dev.power_on();
            h.reset();
            h.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
            // twice: the stream stopped and started again counts from its first buffer
            for _ in 0..2 {
                *a::NEXT.lock().unwrap() = 0;
                h.control_out([0x01, 11, 1, 0, 2, 0, 0, 0], &[]).unwrap();
                let mut sent = Vec::new();
                for late in [vec![false; before], vec![true, false], vec![false; 3], vec![true, false, true, false], vec![false; 4]].concat() {
                    let p = if late { h.iso_in_late(2) } else { h.iso_in(2) }.unwrap();
                    sent.push(u16::from_le_bytes([p[0], p[1]]));
                }
                assert_eq!(sent, (1..=sent.len() as u16).collect::<Vec<_>>());
                h.control_out([0x01, 11, 0, 0, 2, 0, 0, 0], &[]).unwrap();
            }
        }
    }

    /// LINK-79: the whole composite: enumerated with its configuration, the HID console and the sound card as before,
    /// and the CDC port's bytes both ways in 64-byte bulk packets from the enlarged buffer; a packet from the host
    /// waits (NAKed) until taken; an answer never fills a whole packet; a halt on EP4 IN stalls it until cleared.
    #[test]
    fn cdc_serial_port() {
        use audio_hooks as a;
        let _one = a::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Host::new();
        h.dev = Usbd::new_full(Model::new(), [0x1234_5678, 0x9ABC_DEF0, 0x1111_1111], AudioHooks { fill: a::fill, sink: a::sink, alt: a::alt });
        h.dev.power_on();
        h.reset();
        assert_eq!(h.control_in([0x80, 6, 0, 2, 0, 0, 0xFF, 1]).unwrap(), desc::CONFIG_FULL);
        h.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.dev.regs.ep[4] & EP_TYPE, TYPE_BULK);
        assert_eq!(h.dev.regs.ep[5] & EP_TYPE, TYPE_INTERRUPT);
        assert_eq!(h.dev.regs.stat_tx(5), 2, "the notification endpoint NAKs: nothing is ever sent");
        // the HID console still answers
        let mut con = Console::new();
        assert_eq!(h.out_report(&frame::encode(HANDSHAKE, 0, APP_HELLO, 0xFF)), Hs::Ack);
        h.dev.pump(&mut con);
        assert_eq!(frame::decode(&h.in_report().unwrap()).unwrap().data, FERRITE_HELLO);
        // host -> radio: a full 64-byte packet, then the next NAKed until taken
        h.control_out([0x21, 0x22, 3, 0, 4, 0, 0, 0], &[]).unwrap();
        assert!(h.dev.cdc_dtr());
        let p: Vec<u8> = (0..64u8).collect();
        assert_eq!(h.rx(4, &p, false), Hs::Ack);
        assert_eq!(h.rx(4, b"FA;", false), Hs::Nak);
        let (b, n) = h.dev.cdc_take().unwrap();
        assert_eq!(&b[..n], &p[..]);
        assert_eq!(h.rx(4, b"FA;", false), Hs::Ack);
        let (b, n) = h.dev.cdc_take().unwrap();
        assert_eq!(&b[..n], b"FA;");
        assert!(h.dev.cdc_take().is_none());
        // radio -> host: at most 63 a packet, one at a time
        assert_eq!(h.tx(4), Err(Hs::Nak));
        let long = [b'x'; 100];
        assert_eq!(h.dev.cdc_send(&long), 63);
        assert_eq!(h.dev.cdc_send(&long), 0, "busy");
        assert_eq!(h.tx(4).unwrap().len(), 63);
        assert!(h.dev.cdc_can_send());
        assert_eq!(h.dev.cdc_send(b"FA00145500000;"), 14);
        assert_eq!(h.tx(4).unwrap(), b"FA00145500000;");
        // the buffers are where the map says, past the first 512 bytes
        assert_eq!(h.dev.regs.entry(addr_tx(4)), full::EP4_TX);
        assert_eq!(h.dev.regs.entry(addr_rx(4)), full::EP4_RX);
        const _: () = assert!(full::EP4_RX >= 512);
        // the sound card streams beside it from its own buffers
        h.control_out([0x01, 11, 1, 0, 2, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.iso_in(2).unwrap().len(), 32);
        assert_eq!(h.dev.regs.entry(addr_tx(2)), full::EP2_TX0);
        // halt EP4 IN: stalls; cleared: NAK (nothing queued), DATA0
        h.control_out([0x02, 3, 0, 0, 0x84, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.tx(4), Err(Hs::Stall));
        h.control_out([0x02, 1, 0, 0, 0x84, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.tx(4), Err(Hs::Nak));
        assert_eq!(h.dev.regs.ep[4] & EP_DTOG_TX, 0);
        // a bus reset: the port's endpoints off, nothing pending
        h.reset();
        assert!(!h.dev.cdc_can_send());
        assert_eq!(h.dev.cdc_send(b"x"), 0);
    }

    /// LINK-80: the screen mirror's bulk endpoint EP6 IN: NAKs until a packet is queued, sends it once, one at a
    /// time, a zero-length packet when asked; its buffer where the map says; a halt stalls it until cleared (DATA0);
    /// a bus reset turns it off.
    #[test]
    fn mirror_bulk_endpoint() {
        use audio_hooks as a;
        let _one = a::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Host::new();
        h.dev = Usbd::new_full(Model::new(), [1, 2, 3], AudioHooks { fill: a::fill, sink: a::sink, alt: a::alt });
        h.dev.power_on();
        h.reset();
        assert!(!h.dev.mirror_can_send(), "not configured");
        h.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.dev.regs.ep[6] & EP_TYPE, TYPE_BULK);
        assert_eq!(h.dev.regs.entry(addr_tx(6)), full::EP6_TX);
        assert_eq!(h.tx(6), Err(Hs::Nak));
        let p: Vec<u8> = (0..100u8).collect();
        assert!(h.dev.mirror_send(&p));
        assert!(!h.dev.mirror_send(b"x"), "busy");
        assert!(h.dev.mirror_owes_short());
        assert_eq!(h.tx(6).unwrap(), &p[..64]);
        assert_eq!(h.tx(6), Err(Hs::Nak), "sent once");
        assert!(h.dev.mirror_send(&p[64..]));
        assert!(!h.dev.mirror_owes_short());
        assert_eq!(h.tx(6).unwrap(), &p[64..]);
        assert!(h.dev.mirror_send(&[]));
        assert_eq!(h.tx(6).unwrap(), Vec::<u8>::new(), "a zero-length packet");
        assert_eq!(h.dev.seen.mirror_in, 3);
        // halt: stalls; cleared: NAK, DATA0; the CDC endpoint untouched
        h.control_out([0x02, 3, 0, 0, desc::MIRROR_EP, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.tx(6), Err(Hs::Stall));
        assert_eq!(h.tx(4), Err(Hs::Nak));
        h.control_out([0x02, 1, 0, 0, desc::MIRROR_EP, 0, 0, 0], &[]).unwrap();
        assert_eq!(h.tx(6), Err(Hs::Nak));
        assert_eq!(h.dev.regs.ep[6] & EP_DTOG_TX, 0);
        assert!(h.dev.mirror_send(b"ok"));
        assert_eq!(h.tx(6).unwrap(), b"ok");
        h.reset();
        assert!(!h.dev.mirror_can_send());
        assert_eq!(h.dev.regs.stat_tx(6), 0, "disabled");
    }

    /// LINK-80 beside LINK-78 (the reset of Dec 9, 2026): the screen mirror's reports streaming on EP1 IN, one per
    /// host poll, while the sound card's IN stream runs a packet a frame and the host's own reports (keep-alives)
    /// come in: in the enlarged packet memory no endpoint's buffer touches another's, every mirror report arrives
    /// once, in order and whole (its `arg` counting up, never the same report twice: the earlier build's bug 3), and
    /// every audio packet is the one filled for it.
    #[test]
    fn mirror_reports_beside_the_audio_stream() {
        use audio_hooks as a;
        let _one = a::ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Host::new();
        h.dev = Usbd::new_full(Model::new(), [0x1234_5678, 0x9ABC_DEF0, 0x1111_1111], AudioHooks { fill: a::fill, sink: a::sink, alt: a::alt });
        h.dev.power_on();
        h.reset();
        h.control_out([0x00, 9, 1, 0, 0, 0, 0, 0], &[]).unwrap();
        let mut con = Console::new();
        assert_eq!(h.out_report(&frame::encode(HANDSHAKE, 0, APP_HELLO, 0xFF)), Hs::Ack);
        h.dev.pump(&mut con);
        assert_eq!(frame::decode(&h.in_report().unwrap()).unwrap().data, FERRITE_HELLO);
        assert_eq!(h.out_report(&frame::encode(frame::SCREEN, 1, &[], 0xFF)), Hs::Ack);
        h.dev.pump(&mut con);
        assert_eq!(con.take_screen(), Some(1));
        *a::NEXT.lock().unwrap() = 0;
        h.control_out([0x01, 11, 1, 0, 2, 0, 0, 0], &[]).unwrap();
        // the stream the panel made: 12 KB, a menu's worth, sent as the firmware's screen_pump sends it
        let stream: Vec<u8> = (0..12_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let (mut at, mut seq, mut got, mut audio) = (0usize, 0u16, Vec::new(), 0u16);
        let pump = |h: &mut Host, con: &mut Console, at: &mut usize, seq: &mut u16| {
            h.dev.pump(con);
            if h.dev.can_send() && con.pending() == 0 && *at < stream.len() {
                let n = (stream.len() - *at).min(frame::MAX_DATA);
                assert!(h.dev.send_report(&frame::encode(frame::SCREEN, *seq, &stream[*at..*at + n], 0)));
                (*at, *seq) = (*at + n, seq.wrapping_add(1));
            }
        };
        for ms in 0..1000u32 {
            // a frame: the iso packet, and every other frame the HID poll (2 ms), a keep-alive every 100 ms
            let p = h.iso_in(2).expect("the stream runs");
            audio += 1;
            assert_eq!(u16::from_le_bytes([p[0], p[1]]), audio, "audio packet {audio} out of order");
            assert!(p.chunks(2).all(|c| c == &audio.to_le_bytes()[..]), "audio packet {audio} overwritten");
            if ms % 100 == 50 {
                assert_eq!(h.out_report(&frame::encode(frame::SCREEN, 2, &[], 0xFF)), Hs::Ack);
            }
            pump(&mut h, &mut con, &mut at, &mut seq);
            if ms % 2 == 0 {
                if let Ok(r) = h.in_report() {
                    let f = frame::decode(&r).expect("a whole report");
                    assert_eq!(f.cmd, frame::SCREEN);
                    assert_eq!(f.arg as usize, got.len() / frame::MAX_DATA, "a report repeated or skipped");
                    got.extend_from_slice(f.data);
                }
                pump(&mut h, &mut con, &mut at, &mut seq);
            }
        }
        assert_eq!(got, stream, "the mirror's bytes, once each and in order");
        assert_eq!(con.take_screen(), Some(2));
        assert_eq!(h.dev.seen.audio_in, 1000, "every frame's packet refilled");
    }

    #[test]
    fn power_off_is_reset_and_power_down() {
        let mut h = Host::new();
        h.dev.power_off();
        assert_eq!(h.dev.regs.cntr, CNTR_FRES | CNTR_PDWN);
    }
}
