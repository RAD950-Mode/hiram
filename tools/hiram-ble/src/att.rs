//! Minimal L2CAP (CID 0x0004) reassembler + ATT/GATT Central PDU encoders/decoders.

pub const L2CAP_CID_ATT: u16 = 0x0004;

// ATT Opcodes (Core Spec Vol 3 Part F §3.4.8)
pub const ATT_ERROR_RSP: u8 = 0x01;
pub const ATT_EXCHANGE_MTU_REQ: u8 = 0x02;
pub const ATT_EXCHANGE_MTU_RSP: u8 = 0x03;
pub const ATT_FIND_INFO_REQ: u8 = 0x04;
pub const ATT_FIND_INFO_RSP: u8 = 0x05;
pub const ATT_READ_BY_TYPE_REQ: u8 = 0x08;
pub const ATT_READ_BY_TYPE_RSP: u8 = 0x09;
pub const ATT_READ_REQ: u8 = 0x0A;
pub const ATT_READ_RSP: u8 = 0x0B;
pub const ATT_READ_BY_GROUP_TYPE_REQ: u8 = 0x10;
pub const ATT_READ_BY_GROUP_TYPE_RSP: u8 = 0x11;
pub const ATT_WRITE_REQ: u8 = 0x12;
#[allow(dead_code)]
pub const ATT_WRITE_RSP: u8 = 0x13;
pub const ATT_HANDLE_VALUE_NTF: u8 = 0x1B;
pub const ATT_WRITE_CMD: u8 = 0x52;

pub const UUID_PRIMARY_SVC: u16 = 0x2800;
pub const UUID_CHARACTERISTIC: u16 = 0x2803;
pub const UUID_CCCD: u16 = 0x2902;

/// Reassembles HCI ACL fragments into complete L2CAP PDUs for one connection handle.
#[derive(Default)]
pub struct L2capReassembler {
    expected_len: usize,
    cid: u16,
    buf: Vec<u8>,
}

impl L2capReassembler {
    /// Feed the ACL payload (`pkt[5..]`) and PB flag (`(handle_word >> 12) & 0x3`).
    /// Returns `Some((cid, payload))` once a complete L2CAP PDU is assembled.
    pub fn push(&mut self, pb_flag: u8, acl_data: &[u8]) -> Option<(u16, Vec<u8>)> {
        if pb_flag == 0x02 || pb_flag == 0x00 {
            if acl_data.len() < 4 {
                self.buf.clear();
                self.expected_len = 0;
                return None;
            }
            self.expected_len = u16::from_le_bytes([acl_data[0], acl_data[1]]) as usize;
            self.cid = u16::from_le_bytes([acl_data[2], acl_data[3]]);
            self.buf.clear();
            self.buf.extend_from_slice(&acl_data[4..]);
        } else if pb_flag == 0x01 {
            if self.expected_len == 0 {
                return None;
            }
            self.buf.extend_from_slice(acl_data);
        } else {
            return None;
        }
        if self.expected_len > 0 && self.buf.len() >= self.expected_len {
            let mut out = std::mem::take(&mut self.buf);
            out.truncate(self.expected_len);
            let cid = self.cid;
            self.expected_len = 0;
            Some((cid, out))
        } else {
            None
        }
    }
}

/// Wrap an ATT PDU inside an L2CAP header (CID `0x0004`) and fragment into HCI ACL frames
/// respecting `max_acl_data_len` (from `HCI_LE_Read_Buffer_Size`).
pub fn wrap_att_to_acl(handle: u16, att_pdu: &[u8], max_acl_len: usize) -> Vec<Vec<u8>> {
    let mut l2cap = Vec::with_capacity(4 + att_pdu.len());
    l2cap.extend_from_slice(&(att_pdu.len() as u16).to_le_bytes());
    l2cap.extend_from_slice(&L2CAP_CID_ATT.to_le_bytes());
    l2cap.extend_from_slice(att_pdu);

    let chunk = max_acl_len.max(27);
    let mut frames = Vec::new();
    for (idx, part) in l2cap.chunks(chunk).enumerate() {
        frames.push(crate::hci::build_acl(handle, idx == 0, part));
    }
    frames
}

pub fn att_exchange_mtu_req(client_mtu: u16) -> Vec<u8> {
    let mut p = vec![ATT_EXCHANGE_MTU_REQ];
    p.extend_from_slice(&client_mtu.to_le_bytes());
    p
}

pub fn att_read_by_group_type_req(start: u16, end: u16, uuid16: u16) -> Vec<u8> {
    let mut p = vec![ATT_READ_BY_GROUP_TYPE_REQ];
    p.extend_from_slice(&start.to_le_bytes());
    p.extend_from_slice(&end.to_le_bytes());
    p.extend_from_slice(&uuid16.to_le_bytes());
    p
}

pub fn att_read_by_type_req(start: u16, end: u16, uuid16: u16) -> Vec<u8> {
    let mut p = vec![ATT_READ_BY_TYPE_REQ];
    p.extend_from_slice(&start.to_le_bytes());
    p.extend_from_slice(&end.to_le_bytes());
    p.extend_from_slice(&uuid16.to_le_bytes());
    p
}

pub fn att_find_info_req(start: u16, end: u16) -> Vec<u8> {
    let mut p = vec![ATT_FIND_INFO_REQ];
    p.extend_from_slice(&start.to_le_bytes());
    p.extend_from_slice(&end.to_le_bytes());
    p
}

pub fn att_read_req(handle: u16) -> Vec<u8> {
    let mut p = vec![ATT_READ_REQ];
    p.extend_from_slice(&handle.to_le_bytes());
    p
}

pub fn att_write_req(handle: u16, value: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(3 + value.len());
    p.push(ATT_WRITE_REQ);
    p.extend_from_slice(&handle.to_le_bytes());
    p.extend_from_slice(value);
    p
}

pub fn att_write_cmd(handle: u16, value: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(3 + value.len());
    p.push(ATT_WRITE_CMD);
    p.extend_from_slice(&handle.to_le_bytes());
    p.extend_from_slice(value);
    p
}

#[derive(Debug, Clone)]
pub struct GattService {
    pub start: u16,
    pub end: u16,
    pub uuid: String,
}

#[derive(Debug, Clone)]
pub struct GattChar {
    pub decl_handle: u16,
    pub props: u8,
    pub value_handle: u16,
    pub uuid: String,
    pub cccd_handle: Option<u16>,
}

pub fn format_uuid(raw: &[u8]) -> String {
    if raw.len() == 2 {
        format!("0x{:04X}", u16::from_le_bytes([raw[0], raw[1]]))
    } else if raw.len() == 16 {
        let mut b = [0u8; 16];
        for i in 0..16 {
            b[i] = raw[15 - i];
        }
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    } else {
        format!("{raw:02X?}")
    }
}

pub fn format_props(p: u8) -> String {
    let mut names = Vec::new();
    if p & 0x02 != 0 { names.push("R"); }
    if p & 0x04 != 0 { names.push("WNR"); }
    if p & 0x08 != 0 { names.push("W"); }
    if p & 0x10 != 0 { names.push("NTF"); }
    if p & 0x20 != 0 { names.push("IND"); }
    names.join("|")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l2cap_reassembles_fragmented_notification() {
        let mut r = L2capReassembler::default();
        // L2CAP len=6, CID=0x0004, ATT NTF handle=0x0012 data=[1,2,3]
        assert!(r.push(0x02, &[6, 0, 4, 0, ATT_HANDLE_VALUE_NTF, 0x12, 0x00]).is_none());
        let (cid, pdu) = r.push(0x01, &[1, 2, 3]).unwrap();
        assert_eq!(cid, L2CAP_CID_ATT);
        assert_eq!(pdu, vec![ATT_HANDLE_VALUE_NTF, 0x12, 0x00, 1, 2, 3]);
    }
}
