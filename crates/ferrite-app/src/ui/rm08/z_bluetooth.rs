//! The RM-08's Bluetooth group, MENU 0 3 9 (the `bt-audio` feature: its dual-mode audio module, `ferrite_core::rm08bt`;
//! UI-RULES rule 13, the third kind: a group whose contents are the radio's own). Its rows and help lines, where the
//! saved devices and the two levels are stored, and what the App asks of the Bluetooth task.
//!
//! The file's name keeps it last in the text pack's scan (build.rs reads `src/` in name order): the help lines here
//! are the pack's last texts, so every other text keeps its number and the RT-950 Pro's images don't change.
//!
//! Stored in the settings record's 30 spare bytes (`Settings::spare_tokens`, zeros on the RT-950 and in older
//! records): byte 0 BT volume + 1, byte 1 BT mic gain + 1 (0: stock's default level, 3), byte 2 the saved devices
//! (at most [`SAVED`]), then their addresses, 6 bytes each, the newest first. Stock keeps up to 10 with names at SPI
//! 0x7F000, inside Ferrite's messages area: Ferrite keeps its own, 4, without names (the name shows while a search
//! has it). Byte [`USE_BYTE`]: what the module is for; [`PTT_BYTE`]: a headset's PTT.

use crate::screens::groups::Items;
use crate::settings::Settings;
use ferrite_core::rm08bt::{Dev, Req, Status, Use, ADDR_LEN, DAC_GAINS, DEVICES, MIC_GAINS};

/// MENU 0 3 9, the group's row in Tools: a whole item for `items!`'s tail.
macro_rules! row {
    () => {
        concat!("Bluetooth|Off|", txtc!("Headsets and speakers: search, connect, volume."), "\0")
    };
}
pub(crate) use row;

/// MENU 0 3 9's rows.
pub(crate) const ITEMS: Items = Items(concat!(
    "Bluetooth|Off|", txtc!("The Bluetooth module on or off (also 0 9 2 1)."), "\0",
    "Search devices||", txtc!("Search, then Push on a device to connect."), "\0",
    "Devices||", txtc!("Devices connected before: connect or forget."), "\0",
    "Disconnect||", txtc!("Drop the connected headset or speaker."), "\0",
    "BT volume|4|", txtc!("The headset's level: 1 to 5."), "\0",
    "BT mic gain|4|", txtc!("The headset mic's level: 1 to 6."), "\0",
    "Use for|Phone / PC|", txtc!("One at a time: a phone or PC app, or a headset or speaker."), "\0",
    "Headset PTT|Off|", txtc!("On: a connected headset's PTT button transmits."), "\0",
));

/// 0 3 9 7's choices.
pub const USES: ferrite_core::strtab::List = ferrite_core::strtab::List("Phone / PC\0Headset\0");
const USE_BYTE: usize = 28;

/// 0 3 9 7: what the module is for (a phone or PC on a fresh record, and for a damaged byte).
pub fn uses(s: &Settings) -> Use {
    if use_byte(s) == 1 { Use::Headset } else { Use::Data }
}

pub fn use_byte(s: &Settings) -> u8 {
    s.spare_tokens[USE_BYTE]
}

pub fn set_use(s: &mut Settings, v: u8) {
    s.spare_tokens[USE_BYTE] = v;
}

const PTT_BYTE: usize = 27;

/// 0 3 9 8 (LINK-36.4): a headset's PTT keys the radio. Off on a fresh record, and for a damaged byte.
pub fn ptt(s: &Settings) -> bool {
    ptt_byte(s) == 1
}

pub fn ptt_byte(s: &Settings) -> u8 {
    s.spare_tokens[PTT_BYTE]
}

pub fn set_ptt(s: &mut Settings, v: u8) {
    s.spare_tokens[PTT_BYTE] = v;
}

/// Saved devices kept.
pub const SAVED: usize = 4;

/// The BT volume level (0-4, stock's table) as stored.
pub fn vol(s: &Settings) -> u8 {
    level(s.spare_tokens[0], DAC_GAINS.len())
}

/// The BT mic gain level (0-5).
pub fn mic(s: &Settings) -> u8 {
    level(s.spare_tokens[1], MIC_GAINS.len())
}

fn level(b: u8, n: usize) -> u8 {
    if b == 0 || b as usize > n { 3 } else { b - 1 }
}

pub fn set_vol(s: &mut Settings, v: u8) {
    s.spare_tokens[0] = v.min(DAC_GAINS.len() as u8 - 1) + 1;
}

pub fn set_mic(s: &mut Settings, v: u8) {
    s.spare_tokens[1] = v.min(MIC_GAINS.len() as u8 - 1) + 1;
}

/// The values the module is sent (`AT+MICGAIN=`, `AT+DACGAIN=`).
pub fn gains(s: &Settings) -> (u8, u8) {
    (MIC_GAINS[mic(s) as usize], DAC_GAINS[vol(s) as usize])
}

/// The saved devices, newest first.
pub fn saved(s: &Settings) -> ([[u8; ADDR_LEN]; SAVED], usize) {
    let n = (s.spare_tokens[2] as usize).min(SAVED);
    let mut out = [[0u8; ADDR_LEN]; SAVED];
    for (i, a) in out.iter_mut().enumerate().take(n) {
        let b = &s.spare_tokens[3 + 6 * i..9 + 6 * i];
        for (k, x) in b.iter().enumerate() {
            a[2 * k] = HEX[(x >> 4) as usize];
            a[2 * k + 1] = HEX[(x & 15) as usize];
        }
    }
    (out, n)
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn unhex(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0,
    }
}

fn put(s: &mut Settings, list: &[[u8; ADDR_LEN]]) {
    let n = list.len().min(SAVED);
    s.spare_tokens[2] = n as u8;
    s.spare_tokens[3..3 + 6 * SAVED].fill(0);
    for (i, a) in list.iter().take(n).enumerate() {
        for k in 0..6 {
            s.spare_tokens[3 + 6 * i + k] = unhex(a[2 * k]) << 4 | unhex(a[2 * k + 1]);
        }
    }
}

/// A device just connected: first in the list (once; the oldest goes past [`SAVED`]).
pub fn remember(s: &mut Settings, a: [u8; ADDR_LEN]) {
    let (old, n) = saved(s);
    let mut list = [[0u8; ADDR_LEN]; SAVED];
    list[0] = a;
    let mut k = 1;
    for x in old.iter().take(n) {
        if !x.eq_ignore_ascii_case(&a) && k < SAVED {
            list[k] = *x;
            k += 1;
        }
    }
    put(s, &list[..k]);
}

/// Forget saved device `i`.
pub fn forget(s: &mut Settings, i: usize) {
    let (old, n) = saved(s);
    if i >= n {
        return;
    }
    let mut list = [[0u8; ADDR_LEN]; SAVED];
    let mut k = 0;
    for (j, x) in old.iter().take(n).enumerate() {
        if j != i {
            list[k] = *x;
            k += 1;
        }
    }
    put(s, &list[..k]);
}

/// "00:11:22:33:44:55" for a 12-character address.
pub fn colons(a: &[u8; ADDR_LEN], b: &mut ferrite_ui::text::Buf<24>) {
    for (i, c) in a.chunks(2).enumerate() {
        if i > 0 {
            b.push(b":");
        }
        b.push(c);
    }
}

/// The App's side of the module: what the Bluetooth task last said, and the request for its next turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BtUi {
    /// Set by the firmware's UI task each turn (the simulators leave it off).
    pub st: Status,
    pub found: [Dev; DEVICES],
    /// A request the menu made, taken by the firmware's UI task for the Bluetooth task.
    pub ask: Option<Req>,
    /// [`Status::conns`] when last looked at (a new connection is saved).
    seen_conns: u8,
}

impl BtUi {
    /// The devices the last search found.
    pub fn found(&self) -> &[Dev] {
        &self.found[..(self.st.found as usize).min(DEVICES)]
    }

    /// A found device's name for an address, if the last search had it.
    pub fn name_of(&self, a: &[u8; ADDR_LEN]) -> Option<&[u8]> {
        self.found().iter().find(|d| d.addr.eq_ignore_ascii_case(a)).map(|d| d.name())
    }
}

impl crate::App {
    /// The Bluetooth task's state, each turn (the firmware's UI task): a connection Ferrite asked for that came up
    /// is saved (MENU 0 3 9 3).
    pub fn bt_update(&mut self, st: Status, found: &[Dev]) {
        let n = found.len().min(DEVICES);
        self.bt.found[..n].copy_from_slice(&found[..n]);
        self.bt.st = st;
        if st.conns != self.bt.seen_conns {
            self.bt.seen_conns = st.conns;
            if let Some(a) = st.peer {
                remember(self.set, a);
            }
        }
    }

    /// A request for the Bluetooth task, or a toast saying why not.
    pub(crate) fn bt_ask(&mut self, r: Req, said: &[u8]) {
        match ferrite_core::rm08bt::refused(&self.bt.st, r) {
            Some(_) if self.bt.st.phase != ferrite_core::rm08bt::Phase::Ready => {
                self.show_toast(b"Bluetooth", if self.set.bt { b"not answering yet" } else { b"is off: 0 3 9 1" }, false)
            }
            Some(why) => self.show_toast(b"Bluetooth", why.as_bytes(), false),
            None => {
                self.bt.ask = Some(r);
                self.show_toast(b"Bluetooth", said, false);
            }
        }
    }
}

#[cfg(test)]
#[path = "z_bluetooth/tests.rs"]
mod tests;
