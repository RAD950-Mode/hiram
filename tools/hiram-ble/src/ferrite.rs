//! Ferrite Link v1 COBS + CRC-16/CCITT-FALSE framing and Phased IQ packet decoder.

pub const FRAME_HELLO: u8 = 0x01;
pub const FRAME_INFO: u8 = 0x02;
pub const FRAME_BAUD: u8 = 0x20;
pub const FRAME_UI: u8 = 0x33;
pub const FRAME_EVENT: u8 = 0x51;
pub const FRAME_PHASED_IQ: u8 = 0x67;
pub const PACKET_BYTES: usize = 76;

pub const HELLO_PAYLOAD: &[u8] = b"\x03\x00\x00\x00\x00\x00\x00\x00\x00hiram-ble";

pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut c: u16 = 0xFFFF;
    for &b in data {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}

pub fn cobs_encode(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len() + 2);
    let mut code_idx = 0;
    out.push(0);
    let mut code = 1u8;
    for &b in src {
        if b == 0 {
            out[code_idx] = code;
            code_idx = out.len();
            out.push(0);
            code = 1;
        } else {
            out.push(b);
            code += 1;
            if code == 0xFF {
                out[code_idx] = code;
                code_idx = out.len();
                out.push(0);
                code = 1;
            }
        }
    }
    out[code_idx] = code;
    out
}

pub fn cobs_decode(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        let code = src[i] as usize;
        if code == 0 {
            return None;
        }
        i += 1;
        for _ in 1..code {
            if i >= src.len() {
                return None;
            }
            out.push(src[i]);
            i += 1;
        }
        if code < 0xFF && i < src.len() {
            out.push(0);
        }
    }
    Some(out)
}

pub fn build_wire_frame(msg: u8, seq: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(2 + payload.len() + 2);
    body.push(msg);
    body.push(seq);
    body.extend_from_slice(payload);
    let crc = crc16_ccitt(&body);
    body.extend_from_slice(&crc.to_le_bytes());
    let mut wire = Vec::with_capacity(body.len() + 4);
    wire.push(0);
    wire.extend_from_slice(&cobs_encode(&body));
    wire.push(0);
    wire
}

pub fn build_atomic_tune_start(seq: u8, freq_hz: u32, center_hz: u16, rate_hz: u16, agc: u8, mute: bool, bfp4: bool) -> Vec<u8> {
    let mut pl = [0u8; 11];
    pl[0] = 2;
    pl[1..5].copy_from_slice(&freq_hz.to_le_bytes());
    pl[5..7].copy_from_slice(&center_hz.to_le_bytes());
    pl[7..9].copy_from_slice(&rate_hz.to_le_bytes());
    pl[9] = agc;
    pl[10] = u8::from(mute) | if bfp4 { 2 } else { 0 };
    build_wire_frame(FRAME_PHASED_IQ, seq, &pl)
}

pub fn build_stop_stream(seq: u8) -> Vec<u8> {
    build_wire_frame(FRAME_PHASED_IQ, seq, &[0])
}

#[derive(Default)]
pub struct FrameAccumulator {
    raw: Vec<u8>,
}

impl FrameAccumulator {
    pub fn clear(&mut self) {
        self.raw.clear();
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
        self.raw.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(z) = self.raw.iter().position(|&b| b == 0) {
            let chunk: Vec<u8> = self.raw.drain(..=z).collect();
            let enc = &chunk[..chunk.len() - 1];
            if enc.is_empty() {
                continue;
            }
            if let Some(frame) = cobs_decode(enc) {
                if frame.len() < 4 {
                    continue;
                }
                let body = &frame[..frame.len() - 2];
                let crc_got = u16::from_le_bytes([frame[frame.len() - 2], frame[frame.len() - 1]]);
                if crc16_ccitt(body) == crc_got && body.len() >= 2 {
                    out.push((body[0], body[1], body[2..].to_vec()));
                }
            }
        }
        out
    }
}

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn decode_short_radio_id_from_info(body_after_status: &[u8]) -> Option<String> {
    if body_after_status.len() < 14 {
        return None;
    }
    let u = &body_after_status[body_after_status.len() - 14..body_after_status.len() - 2];
    if u.iter().all(|&b| b == 0) {
        return None;
    }
    let mut s = String::with_capacity(5);
    for i in 0..5 {
        let bit = 5 * i;
        let mut v = 0usize;
        for k in 0..5 {
            let n = bit + k;
            let on = (u[n / 8] & (0x80 >> (n % 8))) != 0;
            v = (v << 1) | usize::from(on);
        }
        s.push(CROCKFORD[v] as char);
    }
    Some(s)
}

pub fn decode_fw_build_from_ui_radio(body_after_status: &[u8]) -> Option<String> {
    if body_after_status.len() < 12 {
        return None;
    }
    let text = core::str::from_utf8(&body_after_status[1..]).ok()?;
    let rest = text.split("build=").nth(1)?;
    let tok = rest.split_whitespace().next()?;
    (!tok.is_empty()).then(|| tok.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crockford_and_fw_build_match() {
        let uid12 = [0xC0, 0x91, 0x2A, 0x3F, 0x18, 0x0E, 0x44, 0x7D, 0x93, 0x5C, 0xB6, 0xA2];
        let mut info = vec![0u8; 20];
        info[6..18].copy_from_slice(&uid12);
        assert_eq!(decode_short_radio_id_from_info(&info).as_deref(), Some("R28JM"));

        let mut ui = vec![0u8];
        ui.extend_from_slice(b"firmware version=v0.9.8 build=706a32f official=0 tx=1");
        assert_eq!(decode_fw_build_from_ui_radio(&ui).as_deref(), Some("706a32f"));
    }
}
