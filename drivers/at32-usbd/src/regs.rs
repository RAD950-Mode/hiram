//! The USBFS device block's registers. The AT32F403A's is register-compatible with the STM32F103's USB device
//! peripheral, which stock V0.14 shows (it is built on ST's usb_lib, as Artery's own older library is):
//! - the interrupt routine (IRQ 20, 0x08026248) reads ISTR at 0x40005C44 and clears RESET / ERR / WKUP by writing
//!   0xFBFF / 0xDFFF / 0xEFFF; CNTR is 0x40005C40 (power-on: 1, then 0, ISTR = 0, mask 0x1C00, later 0xBF00);
//!   BTABLE 0x40005C50; DADDR 0x40005C4C;
//! - endpoint registers from 0x40005C00, changed with the toggle-on-write rules (EP0's handler, 0x0800AD9E,
//!   flips STAT_RX with XOR 0x1000 / 0x2000 and STAT_TX with 0x10 / 0x20, and ORs in CTR_RX | CTR_TX);
//! - packet memory at 0x40006000 (a RAM pointer, 0x20000EE8), 16 bits in each 32-bit word: buffer address `a` is
//!   at 0x40006000 + 2a (0x080236E8 reads EP0's ADDR_RX as `*(u16 *)(pma + (btable + 4) * 2)`).
//!
//! Offsets here are from [`USB_BASE`]; packet-memory addresses are the USB block's own (bytes, even).

pub const USB_BASE: u32 = 0x4000_5C00;
pub const PMA_BASE: u32 = 0x4000_6000;

pub const fn epr(n: u8) -> u32 {
    4 * n as u32
}
pub const CNTR: u32 = 0x40;
pub const ISTR: u32 = 0x44;
pub const FNR: u32 = 0x48;
pub const DADDR: u32 = 0x4C;
pub const BTABLE: u32 = 0x50;

// CNTR
pub const CNTR_CTRM: u16 = 1 << 15;
pub const CNTR_RESETM: u16 = 1 << 10;
pub const CNTR_FRES: u16 = 1 << 0;
pub const CNTR_PDWN: u16 = 1 << 1;

// ISTR (CTR, DIR and EP_ID read only; the rest cleared by writing 0)
pub const ISTR_CTR: u16 = 1 << 15;
pub const ISTR_PMAOVR: u16 = 1 << 14;
pub const ISTR_ERR: u16 = 1 << 13;
pub const ISTR_WKUP: u16 = 1 << 12;
pub const ISTR_SUSP: u16 = 1 << 11;
pub const ISTR_RESET: u16 = 1 << 10;
pub const ISTR_SOF: u16 = 1 << 9;
pub const ISTR_ESOF: u16 = 1 << 8;
pub const ISTR_EP_ID: u16 = 0x000F;

pub const DADDR_EF: u16 = 1 << 7;

// EPnR
pub const EP_CTR_RX: u16 = 1 << 15;
pub const EP_DTOG_RX: u16 = 1 << 14;
pub const EP_STAT_RX: u16 = 3 << 12;
pub const EP_SETUP: u16 = 1 << 11;
pub const EP_TYPE: u16 = 3 << 9;
pub const EP_KIND: u16 = 1 << 8;
pub const EP_CTR_TX: u16 = 1 << 7;
pub const EP_DTOG_TX: u16 = 1 << 6;
pub const EP_STAT_TX: u16 = 3 << 4;
pub const EP_EA: u16 = 0x000F;
/// The bits a write keeps as they are when written back unchanged (ST's EPREG_MASK).
pub const EPREG_MASK: u16 = EP_CTR_RX | EP_SETUP | EP_TYPE | EP_KIND | EP_CTR_TX | EP_EA;

pub const TYPE_BULK: u16 = 0 << 9;
pub const TYPE_CONTROL: u16 = 1 << 9;
pub const TYPE_INTERRUPT: u16 = 3 << 9;
/// Isochronous: always double-buffered here, the data toggle choosing the buffer (DTOG_TX for IN: 0 the TX fields' buffer
/// next, 1 the RX fields'; DTOG_RX for OUT likewise), the status staying VALID; the hardware flips the toggle after each
/// transaction.
pub const TYPE_ISO: u16 = 2 << 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Stat {
    Disabled = 0,
    Stall = 1,
    Nak = 2,
    Valid = 3,
}

/// The value to write to an EPnR at `cur` so STAT_TX becomes `s` and nothing else changes (CTR bits written 1:
/// kept; the other toggle bits written 0: kept).
pub const fn with_stat_tx(cur: u16, s: Stat) -> u16 {
    ((cur & (EPREG_MASK | EP_STAT_TX)) ^ ((s as u16) << 4)) | EP_CTR_RX | EP_CTR_TX
}

pub const fn with_stat_rx(cur: u16, s: Stat) -> u16 {
    ((cur & (EPREG_MASK | EP_STAT_RX)) ^ ((s as u16) << 12)) | EP_CTR_RX | EP_CTR_TX
}

/// Clears CTR_RX only (CTR_TX written 1: a completion arriving meanwhile is not lost).
pub const fn clear_ctr_rx(cur: u16) -> u16 {
    (cur & EPREG_MASK & !EP_CTR_RX) | EP_CTR_TX
}

pub const fn clear_ctr_tx(cur: u16) -> u16 {
    (cur & EPREG_MASK & !EP_CTR_TX) | EP_CTR_RX
}

/// Type and address, every toggle bit kept.
pub const fn with_type(cur: u16, ty: u16, ea: u16) -> u16 {
    (cur & EPREG_MASK & !(EP_TYPE | EP_EA | EP_KIND)) | ty | ea | EP_CTR_RX | EP_CTR_TX
}

/// Both data toggles back to DATA0 (write 1 where the bit is set now).
pub const fn reset_dtogs(cur: u16) -> u16 {
    (cur & (EPREG_MASK | EP_DTOG_RX | EP_DTOG_TX)) | EP_CTR_RX | EP_CTR_TX
}

/// COUNTn_RX for a buffer of `n` bytes (n <= 62 in 2-byte blocks, else 32-byte blocks).
pub const fn count_rx_blocks(n: u16) -> u16 {
    if n > 62 {
        0x8000 | ((n / 32 - 1) << 10)
    } else {
        (n / 2) << 10
    }
}

/// Packet memory layout (stock's, 0x0800D880): buffer table at 0, EP0 OUT 0x18, EP0 IN 0x58, EP1 IN 0x100,
/// EP1 OUT 0x180, 64 bytes each.
pub const BTABLE_ADDR: u16 = 0x000;
pub const EP0_RX: u16 = 0x018;
pub const EP0_TX: u16 = 0x058;
pub const EP1_TX: u16 = 0x100;
pub const EP1_RX: u16 = 0x180;

/// Packet memory with the audio function (LINK-78), still in the 512 bytes (CAN's share untouched, CRM_MISC1's
/// USBBUFS left 0, so the stock bootloader finds the block as it expects): the table for four endpoints at 0, then
/// 64 bytes each for EP0 and EP1 both ways, then the isochronous endpoints' two buffers each (40 bytes, room for
/// 34): EP2 IN at 0x120 and 0x148, EP3 OUT at 0x170 and 0x198; to 0x1C0.
pub mod audio {
    pub const EP0_RX: u16 = 0x020;
    pub const EP0_TX: u16 = 0x060;
    pub const EP1_TX: u16 = 0x0A0;
    pub const EP1_RX: u16 = 0x0E0;
    pub const EP2_TX0: u16 = 0x120;
    pub const EP2_TX1: u16 = 0x148;
    pub const EP3_RX0: u16 = 0x170;
    pub const EP3_RX1: u16 = 0x198;
    pub const END: u16 = 0x1C0;
    /// Each isochronous buffer's room.
    pub const ISO_BUF: u16 = 40;
}

/// The enlarged packet memory (LINK-79, the user's decision of Dec 8, 2026): CRM_MISC1's USBBUFS (bit 24, Artery's
/// `misc1_bit.usbbufs`, `usb_usbbufs_enable`) set moves the block's packet memory to its own window at
/// [`PMA_BASE_EX`] (0x40007800, the same 2-bytes-in-4 access), 768 to 1280 bytes: 1280 with both CANs off, 1024 with
/// one on, 768 with both (Artery's at32f403a_407_usb.c). The RM-08 uses no CAN; the map below stays inside 768 so it
/// holds whatever CAN does. Stock's value is 0 (the 512 bytes at [`PMA_BASE`]): the stock bootloader expects that,
/// so every path that leaves Ferrite's USB puts it back after the block is off ([`crate::at32::leave`]).
pub const PMA_BASE_EX: u32 = 0x4000_7800;
/// The enlarged packet memory's size this map relies on (CAN in any state).
pub const PMA_EX_LEN: u16 = 768;

/// Packet memory of the whole composite device (LINK-79, in the enlarged buffer): the table for six endpoints at 0
/// (48 bytes), then 64 bytes each for EP0 and EP1 both ways, the isochronous endpoints' two buffers each (40 bytes,
/// room for 34) as in [`audio`], the CDC data endpoint EP4 64 bytes each way (bulk 0x84 IN, 0x04 OUT) and its
/// notification endpoint EP5 16 bytes (interrupt 0x85 IN, declared, never armed), and the screen mirror's bulk
/// endpoint EP6 64 bytes (0x86 IN, LINK-80); to 0x2B0 of [`PMA_EX_LEN`].
pub mod full {
    pub const ENDPOINTS: u16 = 7;
    pub const EP0_RX: u16 = 0x040;
    pub const EP0_TX: u16 = 0x080;
    pub const EP1_TX: u16 = 0x0C0;
    pub const EP1_RX: u16 = 0x100;
    pub const EP2_TX0: u16 = 0x140;
    pub const EP2_TX1: u16 = 0x168;
    pub const EP3_RX0: u16 = 0x190;
    pub const EP3_RX1: u16 = 0x1B8;
    pub const EP4_TX: u16 = 0x1E0;
    pub const EP4_RX: u16 = 0x220;
    pub const EP5_TX: u16 = 0x260;
    pub const EP5_LEN: u16 = 16;
    pub const EP6_TX: u16 = 0x270;
    pub const END: u16 = 0x2B0;
}

/// Where each endpoint's buffers are: stock's layout, the audio one's, or the whole composite's ([`full`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub ep0_rx: u16,
    pub ep0_tx: u16,
    pub ep1_tx: u16,
    pub ep1_rx: u16,
    /// EP2 IN's two buffers, EP3 OUT's two (0: no audio function).
    pub iso: [u16; 4],
    /// EP4 IN, EP4 OUT, EP5 IN (0: no CDC function).
    pub cdc: [u16; 3],
    /// EP6 IN, the screen mirror's bulk endpoint (0: none).
    pub mirror: u16,
}

pub const STOCK_LAYOUT: Layout = Layout { ep0_rx: EP0_RX, ep0_tx: EP0_TX, ep1_tx: EP1_TX, ep1_rx: EP1_RX, iso: [0; 4], cdc: [0; 3], mirror: 0 };
pub const AUDIO_LAYOUT: Layout = Layout {
    ep0_rx: audio::EP0_RX,
    ep0_tx: audio::EP0_TX,
    ep1_tx: audio::EP1_TX,
    ep1_rx: audio::EP1_RX,
    iso: [audio::EP2_TX0, audio::EP2_TX1, audio::EP3_RX0, audio::EP3_RX1],
    cdc: [0; 3],
    mirror: 0,
};
pub const FULL_LAYOUT: Layout = Layout {
    ep0_rx: full::EP0_RX,
    ep0_tx: full::EP0_TX,
    ep1_tx: full::EP1_TX,
    ep1_rx: full::EP1_RX,
    iso: [full::EP2_TX0, full::EP2_TX1, full::EP3_RX0, full::EP3_RX1],
    cdc: [full::EP4_TX, full::EP4_RX, full::EP5_TX],
    mirror: full::EP6_TX,
};

/// Buffer-table entries for endpoint `n`.
pub const fn addr_tx(n: u8) -> u16 {
    BTABLE_ADDR + 8 * n as u16
}
pub const fn count_tx(n: u8) -> u16 {
    addr_tx(n) + 2
}
pub const fn addr_rx(n: u8) -> u16 {
    addr_tx(n) + 4
}
pub const fn count_rx(n: u8) -> u16 {
    addr_tx(n) + 6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_writes_flip_only_what_changes() {
        // STAT_TX NAK (10) -> VALID (11): write 01 in STAT_TX; STAT_RX bits written 0.
        let cur = EP_CTR_RX | TYPE_CONTROL | (2 << 4) | (3 << 12) | EP_DTOG_RX;
        let w = with_stat_tx(cur, Stat::Valid);
        assert_eq!(w & EP_STAT_TX, 1 << 4);
        assert_eq!(w & (EP_STAT_RX | EP_DTOG_RX | EP_DTOG_TX), 0);
        assert_eq!(w & (EP_CTR_RX | EP_CTR_TX), EP_CTR_RX | EP_CTR_TX);
        assert_eq!(w & EP_TYPE, TYPE_CONTROL);
        // The XOR stock's EP0 handler uses for STAT_RX VALID from NAK: 0x1000.
        assert_eq!(with_stat_rx(2 << 12, Stat::Valid) & EP_STAT_RX, 0x1000);
    }

    #[test]
    fn count_rx_for_64() {
        assert_eq!(count_rx_blocks(64), 0x8400);
        assert_eq!(count_rx_blocks(8), 4 << 10);
    }

    #[test]
    fn audio_layout_fits_and_never_overlaps() {
        let mut spans = [
            (0, 4 * 8),
            (audio::EP0_RX, 64),
            (audio::EP0_TX, 64),
            (audio::EP1_TX, 64),
            (audio::EP1_RX, 64),
            (audio::EP2_TX0, audio::ISO_BUF),
            (audio::EP2_TX1, audio::ISO_BUF),
            (audio::EP3_RX0, audio::ISO_BUF),
            (audio::EP3_RX1, audio::ISO_BUF),
        ];
        spans.sort();
        for w in spans.windows(2) {
            assert!(w[0].0 + w[0].1 <= w[1].0, "{w:?}");
        }
        let last = spans[spans.len() - 1];
        assert_eq!(last.0 + last.1, audio::END);
        const { assert!(audio::END <= 512) };
        assert!(audio::ISO_BUF as usize >= crate::desc::AUDIO_PACKET);
    }

    /// Every buffer of a layout: (start, length), the buffer table's entries first.
    fn spans(l: &Layout, endpoints: u16) -> Vec<(u16, u16)> {
        let mut v = vec![(BTABLE_ADDR, 8 * endpoints), (l.ep0_rx, 64), (l.ep0_tx, 64), (l.ep1_tx, 64), (l.ep1_rx, 64)];
        v.extend(l.iso.iter().filter(|&&a| a != 0).map(|&a| (a, audio::ISO_BUF)));
        if l.cdc != [0; 3] {
            v.extend([(l.cdc[0], 64), (l.cdc[1], 64), (l.cdc[2], full::EP5_LEN)]);
        }
        if l.mirror != 0 {
            v.push((l.mirror, 64));
        }
        v.sort();
        v
    }

    fn assert_apart(v: &[(u16, u16)]) {
        for w in v.windows(2) {
            assert!(w[0].0 + w[0].1 <= w[1].0, "{w:?} overlap");
        }
        for (a, _) in v {
            assert_eq!(a % 2, 0, "buffers start on a 16-bit word");
        }
    }

    /// LINK-79: the whole composite's map in the enlarged buffer: no overlaps, inside the 768 bytes any CAN state
    /// leaves, every CDC buffer a full 64-byte bulk packet; the stock and audio layouts still inside the 512 bytes
    /// with USBBUFS clear (the identity the reader and the stock bootloader use is unaffected).
    #[test]
    fn full_layout_fits_the_enlarged_buffer() {
        let v = spans(&FULL_LAYOUT, full::ENDPOINTS);
        assert_apart(&v);
        let last = v[v.len() - 1];
        assert_eq!(last.0 + last.1, full::END);
        const _: () = assert!(full::END <= PMA_EX_LEN && full::END > 512, "inside 768, and past 512: why USBBUFS is set");
        const _: () = assert!(full::EP5_LEN >= 10, "room for a SERIAL_STATE notification");
        const _: () = assert!(BTABLE_ADDR + 8 * full::ENDPOINTS <= full::EP0_RX, "the table's seven entries before EP0's buffers");
        let stock = spans(&STOCK_LAYOUT, 2);
        assert_apart(&stock);
        assert!(stock.iter().all(|(a, n)| a + n <= 512));
        assert_eq!(STOCK_LAYOUT, Layout { ep0_rx: 0x18, ep0_tx: 0x58, ep1_tx: 0x100, ep1_rx: 0x180, iso: [0; 4], cdc: [0; 3], mirror: 0 });
        let au = spans(&AUDIO_LAYOUT, 4);
        assert_apart(&au);
        assert!(au.iter().all(|(a, n)| a + n <= 512));
    }

    #[test]
    fn clearing_ctr() {
        let cur = EP_CTR_RX | EP_CTR_TX | 1;
        assert_eq!(clear_ctr_rx(cur), EP_CTR_TX | 1);
        assert_eq!(clear_ctr_tx(cur), EP_CTR_RX | 1);
    }
}
