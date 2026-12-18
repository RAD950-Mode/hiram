//! CRC-16/XMODEM (poly 0x1021, init 0, no reflection, no final XOR): Radtel's tools and V0.14's own routine
//! (0x0800D714) compute exactly this.

pub const fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    let mut i = 0;
    while i < data.len() {
        crc ^= (data[i] as u16) << 8;
        let mut b = 0;
        while b < 8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
            b += 1;
        }
        i += 1;
    }
    crc
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_value() {
        assert_eq!(super::crc16_xmodem(b"123456789"), 0x31C3);
        assert_eq!(super::crc16_xmodem(&[]), 0);
    }
}
