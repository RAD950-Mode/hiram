//! A simulator standing beside a real radio (`--twin`, tools/camera.py): the radio's flash image, the same keys, and
//! what the radio says about its world in place of the fake radio's. The world comes as the radio's own readback
//! ([`ferrite_app::uistate`]: `ui`, and `ui radio`, LINK-19.6), so nothing here needs a format of its own and a saved
//! readback replays the same screen later: the battery, GPS, temperature, MCU clock, chips and restart lines, and
//! each card's signal and squelch.
//!
//! What the readback doesn't say stays the simulator's: the band scope's levels over the radio's noise floor, the microphone's level, a scan's
//! position at a moment.

use ferrite_core::gpspower::GpsPhase;
use ferrite_core::msg::{CalFault, CalState, Device, GpsState, LiveAll};
use ferrite_ui::widgets as w;

/// One line's words: `key=value` pairs, quotes taken off.
struct Words<'a>(&'a str);

impl<'a> Words<'a> {
    fn get(&self, key: &str) -> Option<&'a str> {
        let mut rest = self.0;
        // skip quoted text while looking for ` key=`
        let mut quoted = false;
        let b = rest.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\\' if quoted => i += 1,
                b'"' => quoted = !quoted,
                b' ' if !quoted && rest[i + 1..].starts_with(key) && rest[i + 1 + key.len()..].starts_with('=') => {
                    rest = &rest[i + 2 + key.len()..];
                    return Some(match rest.strip_prefix('"') {
                        Some(q) => &q[..q.find('"').unwrap_or(q.len())],
                        None => rest.split(' ').next().unwrap_or(""),
                    });
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    fn num<T: TryFrom<i64>>(&self, key: &str) -> Option<T> {
        let v = self.get(key)?;
        let n = match v.strip_prefix("0x") {
            Some(h) => i64::from_str_radix(h, 16).ok()?,
            None => v.parse().ok()?,
        };
        T::try_from(n).ok()
    }

    fn flag(&self, key: &str, out: &mut bool) {
        if let Some(n) = self.num::<i64>(key) {
            *out = n != 0;
        }
    }

    fn put<T: TryFrom<i64>>(&self, key: &str, out: &mut T) {
        if let Some(n) = self.num(key) {
            *out = n;
        }
    }

    fn one_of(&self, key: &str, words: &str) -> Option<usize> {
        let v = self.get(key)?;
        words.split(' ').position(|w| w == v)
    }
}

/// One slot as the radio's card said it: the level (dBm) and whether it receives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub rssi: i16,
    pub open: bool,
}

/// The radio's world, as its readback said it.
#[derive(Clone, Debug, Default)]
pub struct Twin {
    /// The readback's lines about the device, applied over the simulator's own at every step.
    lines: Vec<String>,
    pub slots: [Option<Heard>; 3],
    /// Short wave's level (dBm) and SNR, as its page's `signal` said them (HF-15).
    pub hf: Option<(i16, Option<u8>)>,
    pub dry: bool,
    /// The active slot, as `state` said it: the squelch page reads back its level without a card.
    active: usize,
    /// The band scope's noise floor (dBm), as its scale said it (SCOPE-15).
    floor: Option<i16>,
    /// The broadcast on a slot, as its card said it (BCR-26, BCR-24).
    fm: Option<Fm>,
    /// More's Recent row, as read (its settings' labels).
    pub recent: Option<Vec<String>>,
    /// The GPS module's sleep (GPS-26), as the Status page drew it.
    gps_sleep: Option<u16>,
    /// The counter's signal: frequency (10 Hz units, 0 none) and level. The fake radio finds one by itself.
    counter: (u32, i16),
    /// The SSB patch as it loads, %, while its card is up on the short-wave page (HF-3).
    patch: Option<u8>,
    /// Each card's kind of programme and its state, for its broadcast line.
    cards: [(String, String); 3],
    /// Each card's DTMF digits heard ("DTMF 101#", DEC-6.1) and the frequency its scan is on (SCAN's own hits are
    /// each radio's).
    dtmf: [ferrite_core::dtmfrx::Heard; 3],
    scan: [Option<u32>; 3],
    /// Each card's scan hits (they stay on the card after the scan), None until a card is read.
    hits: [Option<u8>; 3],
}

/// A broadcast as heard by the radio.
#[derive(Clone, Debug, Default)]
struct Fm {
    text: String,
    stereo: bool,
    dbuv: u8,
    snr: u8,
    pty: u8,
    heard: bool,
}

/// A short-wave reading ("S5  SNR 12", "S9+40"): the lowest level it stands for, and the SNR.
fn hf(signal: &str) -> Option<(i16, Option<u8>)> {
    let mut words = signal.split_whitespace();
    let s = words.next()?.strip_prefix('S')?;
    let dbm = match s.split_once('+') {
        Some((_, over)) => -73 + over.parse::<i16>().ok()?,
        None => (-127 + 6 * s.parse::<i16>().ok()?).min(-73),
    };
    Some((dbm, words.nth(1).and_then(|n| n.parse().ok())))
}

/// The level a card's reading stands for: the readback says the meter's segments and the S-units (or dBm), so any
/// level giving both draws the same card.
pub fn level(meter: u8, s: &str) -> Option<i16> {
    (-140..=20).find(|&d| w::meter_level(d) == meter && (w::s_text(d).as_bytes() == s.as_bytes() || w::dbm_text(d).as_bytes() == s.as_bytes()))
}

impl Twin {
    /// The world from a readback: `ui`'s text, `ui radio`'s, or both. Lines it doesn't know are left alone; what an
    /// earlier readback said and this one doesn't stays.
    pub fn read(&mut self, text: &str) {
        for line in text.lines() {
            let (kind, _) = line.split_once(' ').unwrap_or((line, ""));
            let words = Words(line);
            match kind {
                "card" => {
                    let Some(i) = line.as_bytes().get(5).and_then(|c| (*c).checked_sub(b'A')).filter(|i| *i < 3) else { continue };
                    let kind = words.get("head").and_then(|h| h.rsplit(" \u{b7} ").next()).unwrap_or_default();
                    self.cards[i as usize] = (kind.into(), words.get("state").unwrap_or_default().into());
                    self.dtmf[i as usize] = ferrite_core::dtmfrx::Heard::NONE;
                    for c in words.get("hint").and_then(|h| h.strip_prefix("DTMF ")).unwrap_or_default().bytes() {
                        if let Some(code) = b"0123456789ABCD*#".iter().position(|&d| d == c) {
                            self.dtmf[i as usize].push(code as u8);
                        }
                    }
                    self.hits[i as usize] = Some(words.num("hits").unwrap_or(0));
                    let mhz = words.get("freq").and_then(|f| f.replace('.', "").parse().ok());
                    self.scan[i as usize] = mhz.filter(|_| words.num::<u8>("scan") == Some(1));
                    let (Some(m), Some(s)) = (words.num::<u8>("meter"), words.get("s")) else { continue };
                    if let Some(rssi) = level(m, s) {
                        self.slots[i as usize] = Some(Heard { rssi, open: words.num::<u8>("rx") == Some(1) });
                    }
                }
                "bcast" => {
                    let Some(i) = line.as_bytes().get(6).and_then(|c| (*c).checked_sub(b'A')).filter(|i| *i < 3) else { continue };
                    let (kind, state) = &self.cards[i as usize];
                    let text = line.split('"').nth(1).unwrap_or_default();
                    if text.starts_with("Broadcast plays on") {
                        continue; // another slot has it: its own line says what is heard
                    }
                    self.fm = Some(Fm {
                        text: text.into(),
                        stereo: words.num::<u8>("stereo") == Some(1),
                        dbuv: words.num("dbuv").unwrap_or(0),
                        snr: words.num("snr").unwrap_or(0),
                        pty: (1..32).find(|&p| ferrite_app::bcast::pty_name(p, None) == kind).unwrap_or(0),
                        heard: state != "muted",
                    });
                }
                "recent" => self.recent = Some(line.split('"').skip(1).step_by(2).map(String::from).collect()),
                "screen" => {
                    // what only a drawn text says is told again by this readback's own, or is over
                    self.patch = None;
                    self.gps_sleep = self.gps_sleep.filter(|_| !line.starts_with("screen Status "));
                }
                "state" => self.active = words.one_of("active", "A B C").unwrap_or(self.active),
                "fox" => {
                    if let Some(rssi) = words.get("level").and_then(|v| v.strip_suffix(" dBm").unwrap_or(v).trim().parse().ok()) {
                        let open = self.slots[self.active].is_some_and(|h| h.open);
                        self.slots[self.active] = Some(Heard { rssi, open });
                    }
                }
                "scope" => {
                    let lo = words.get("scale").and_then(|v| v.split('/').next()).and_then(|v| v.parse::<i16>().ok());
                    self.floor = lo.filter(|_| words.num::<u8>("manual") == Some(0)).or(self.floor);
                }
                "t" if line.contains("\"Loading SSB patch\"") => {
                    self.patch = line.split('"').find_map(|w| w.strip_suffix('%')?.trim().parse().ok()).or(Some(0));
                }
                "t" if line.contains("\"Sleep ") => self.gps_sleep = line.split("\"Sleep ").nth(1).and_then(|r| r.split(' ').next()?.parse().ok()),
                "squelch" | "tsearch" | "t" => {
                    // (the squelch editor over a menu says its level only in what it draws: "Noise S5 · audio opens")
                    let drawn = || line.split("\"Noise ").nth(1).filter(|_| kind == "t").and_then(|r| r.split(' ').next());
                    let Some(s) = words.get("s").or_else(drawn) else { continue };
                    if let Some(rssi) = (-140..=20).find(|&d| w::s_text(d).as_bytes() == s.as_bytes()) {
                        // the card's own level stays while it reads the same: finer than an S unit
                        if self.slots[self.active].is_none_or(|h| w::s_text(h.rssi).as_bytes() != s.as_bytes()) {
                            self.slots[self.active] = Some(Heard { rssi, open: words.num::<u8>("open") == Some(1) });
                        }
                    }
                }
                "counter" => {
                    // what it hears now (`raw`, 10 Hz units; 0: listening, or a held hit)
                    let raw = words.num("raw").unwrap_or(0);
                    let rssi = words.num("meter").and_then(|m| level(m, words.get("s").unwrap_or_default())).unwrap_or(-120);
                    self.counter = (raw, rssi);
                }
                "hf" => {
                    if let Some(h) = words.get("signal").and_then(hf) {
                        self.hf = Some(h);
                    }
                }
                "firmware" | "mcu" | "flash" | "cal" | "chips" | "power" | "gps" | "restart" | "bar" => {
                    if kind == "bar" || kind == "firmware" {
                        words.flag("dry", &mut self.dry);
                    }
                    self.lines.retain(|l| l.split(' ').next() != Some(kind));
                    self.lines.push(line.into());
                }
                _ => {}
            }
        }
    }

    /// The radio's world over the simulator's device.
    pub fn device(&self, d: &mut Device) {
        for line in &self.lines {
            let l = Words(line);
            let t = &mut d.selftest;
            match line.split(' ').next().unwrap_or("") {
                "firmware" => {
                    l.flag("tx", &mut d.tx_built);
                    l.flag("bench", &mut d.bench);
                }
                "mcu" => {
                    l.put("idcode", &mut t.idcode);
                    l.flag("ok", &mut t.mcu_ok);
                    l.put("mhz", &mut d.mcu.mhz);
                    if let Some(c) = l.num("temp") {
                        d.mcu_temp = Some(c);
                    }
                    l.put("stack_free", &mut d.stack_free);
                    l.put("ram_statics", &mut d.ram_statics);
                    l.put("decoder_gap", &mut d.decoder_gap_ms);
                    if let Some(u) = l.get("uid").and_then(uid) {
                        t.uid = u;
                    }
                }
                "flash" => {
                    l.put("id", &mut t.flash_id);
                    l.put("mb", &mut t.flash_mb);
                }
                "cal" => {
                    use {CalFault as F, CalState as C};
                    if let Some(i) = l.one_of("state", "unknown ok blank invalid crc_mismatch") {
                        t.cal = [C::Unknown, C::Ok, C::Blank, C::Invalid, C::CrcMismatch][i];
                    }
                    if let Some(i) = l.one_of("fault", "none pa_curve level_order windows trim tone_gain unchecked") {
                        t.cal_fault = [F::None, F::PaCurve, F::LevelOrder, F::Windows, F::Trim, F::ToneGain, F::Unchecked][i];
                    }
                    if let Some(at) = l.get("at") {
                        for (o, v) in t.cal_at.iter_mut().zip(at.split(',')) {
                            *o = v.parse().unwrap_or(0);
                        }
                    }
                    l.put("battery_trim", &mut t.battery_trim);
                }
                "chips" => {
                    l.put("bk4829", &mut t.chips);
                    l.flag("si4732", &mut t.si4732);
                    l.flag("ssb_patch", &mut t.ssb_patch);
                    if let Some(r) = l.get("si_rev").and_then(|r| r.as_bytes().try_into().ok()) {
                        t.si_rev = r;
                    }
                }
                "power" => {
                    l.put("mv", &mut d.battery_mv);
                    l.put("pct", &mut d.battery_pct);
                    l.flag("low", &mut d.battery_low);
                    l.flag("cutoff", &mut d.battery_cutoff);
                    l.flag("spkmic", &mut d.spkmic);
                }
                "gps" => {
                    if let Some(i) = l.one_of("state", "off searching fix") {
                        d.gps = [GpsState::Off, GpsState::Searching, GpsState::Fix][i];
                        d.gps_phase = self.gps_sleep.filter(|_| i > 0).map_or([GpsPhase::Off, GpsPhase::Searching, GpsPhase::Running][i], GpsPhase::Standby);
                    }
                    l.put("sats", &mut d.sats);
                    l.flag("bt", &mut d.bt);
                    if l.num::<u8>("clock") == Some(0) {
                        d.clock_min = None;
                    }
                }
                "restart" => {
                    d.restart[0] = match (l.get("after"), l.num::<u32>("pc")) {
                        (Some("hang"), _) => 1,
                        (Some("fault"), Some(pc)) => pc,
                        _ => 0,
                    };
                    l.put("in_a_row", &mut d.restart[1]);
                }
                "bar" => {
                    l.put("mcu", &mut d.mcu.mhz);
                    l.put("switches", &mut d.mcu.switches);
                    l.put("held_us", &mut d.mcu.held_us);
                    l.put("why", &mut d.mcu.why);
                    d.cpu_pct = l.num("cpu").or(d.cpu_pct);
                    for (o, k) in d.cpu_speeds.iter_mut().zip(["cpu24", "cpu120", "at24"]) {
                        *o = l.num(k).or(*o);
                    }
                }
                _ => {}
            }
        }
    }

    /// The radio's signals over the fake radio's.
    pub fn live(&self, live: &mut LiveAll) {
        for (s, h) in live.slots.iter_mut().zip(&self.slots) {
            if let Some(h) = h {
                (s.rssi, s.rssi_raw, s.squelch_open, s.carrier) = (h.rssi, h.rssi, h.open, h.open);
            }
        }
        for (i, s) in live.slots.iter_mut().enumerate() {
            s.dtmf = self.dtmf[i];
            s.hits = self.hits[i].unwrap_or(s.hits);
            if let Some(f) = self.scan[i].filter(|_| s.scanning) {
                s.freq = f;
            }
        }
        if let Some((_, state)) = self.cards.iter().find(|(_, state)| state == "WFM" || state == "muted") {
            live.bcast_heard = state == "WFM"; // BCR-24: a slot heard has the speaker
        }
        if let (ferrite_core::msg::ModeLive::Hf { rssi, snr, loading, .. }, Some((dbm, n))) = (&mut live.mode, self.hf) {
            *loading = self.patch.unwrap_or(255);
            *rssi = dbm;
            *snr = n.unwrap_or(*snr);
        }
        if let ferrite_core::msg::ModeLive::Probe { freq, rssi, tone } = &mut live.mode {
            if *freq != 0 || self.counter.0 != 0 {
                (*freq, *rssi, *tone) = (self.counter.0, self.counter.1, 0);
            }
        }
        if let (ferrite_core::msg::ModeLive::Fm { ps, rt, rssi, snr, stereo, pty, heard, .. }, Some(f)) = (&mut live.mode, &self.fm) {
            // a name (8 at most) or radio text, whichever the card shows (BCR-30)
            (*ps, *rt) = ([b' '; 8], [0; 64]);
            let t = f.text.as_bytes();
            if t.len() <= 8 { ps[..t.len()].copy_from_slice(t) } else { rt[..t.len().min(64)].copy_from_slice(&t[..t.len().min(64)]) }
            (*rssi, *snr, *stereo, *pty, *heard) = (f.dbuv, f.snr, f.stereo, f.pty, f.heard);
        }
        if let (ferrite_core::msg::ModeLive::Scope { bars, .. }, Some(lo)) = (&mut live.mode, self.floor) {
            // the simulator's own band, its quietest point at the radio's floor
            let by = bars.iter().filter(|&&b| b != 0).min().map_or(0, |&b| lo + 160 - b as i16);
            bars.iter_mut().filter(|b| **b != 0).for_each(|b| *b = (*b as i16 + by).clamp(1, 255) as u8);
        }
    }
}

/// The unique ID's three words from its text ([`ferrite_core::uid::text`]).
fn uid(s: &str) -> Option<[u32; 3]> {
    let mut b = [0u8; 13]; // the last digit's padding runs past the 12 bytes
    for (i, c) in s.bytes().take(20).enumerate() {
        let v = ferrite_core::uid::DIGITS.iter().position(|&d| d == c)?;
        for k in 0..5 {
            let n = 5 * i + k;
            b[n / 8] |= ((v >> (4 - k) & 1) as u8) << (7 - n % 8);
        }
    }
    let word = |i: usize| u32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]);
    let u = [word(0), word(1), word(2)];
    (ferrite_core::uid::text(u).as_slice() == s.as_bytes()).then_some(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LINK-19, LINK-19.6: a readback read into a device and a radio's live state says the same again: the values the
    /// screens draw from, each through its own word.
    #[test]
    fn a_readback_sets_the_world() {
        let id = [0x3F2A_91C0, 0x7D44_0E18, 0xA2B6_5C93];
        let uid = ferrite_core::uid::text(id);
        let mut t = Twin::default();
        t.read(&format!(
            "mcu idcode=0x70050347 ok=1 uid=\"{}\" mhz=24 temp=-3 stack_free=1200 ram_statics=9 decoder_gap=0\n\
             cal state=invalid fault=windows at=1,2,0 battery_trim=-4\n\
             power mv=7412 pct=41 low=1 cutoff=0 spkmic=0\ngps state=searching sats=4 clock=1 bt_on=1 bt=1\n\
             card A active=1 head=\"VFO s=S9\" state=\"RX\" s=\"S7\" meter=13 rx=1 scan=0 kind=slot\n\
             card B active=0 s=\"-121 dBm\" meter=1 rx=0 scan=0 kind=slot\n\
             bar lock=0 dry=1 mcu=24 cpu=7 clock=14:32 utc=0 call=\"\"\n",
            core::str::from_utf8(&uid).unwrap()
        ));
        let mut d = Device::default();
        t.device(&mut d);
        assert_eq!((d.selftest.uid, d.mcu_temp, d.stack_free), (id, Some(-3), 1200));
        assert_eq!((d.selftest.cal, d.selftest.cal_fault, d.selftest.cal_at, d.selftest.battery_trim), (CalState::Invalid, CalFault::Windows, [1, 2, 0], -4));
        assert_eq!((d.battery_mv, d.battery_pct, d.battery_low, d.gps, d.sats, d.bt), (7412, 41, true, GpsState::Searching, 4, true));
        assert_eq!((d.cpu_pct, d.mcu.mhz, t.dry), (Some(7), 24, true));
        let mut l = LiveAll::default();
        t.live(&mut l);
        assert_eq!((w::meter_level(l.slots[0].rssi), l.slots[0].squelch_open), (13, true));
        assert_eq!((l.slots[1].rssi, l.slots[1].squelch_open), (-121, false));
        // the squelch page: the active slot's level, no card
        t.read("state frame=9 active=B keyed=-\nsquelch level=4 open=0 s=\"S5\" floor=\"\"");
        t.live(&mut l);
        assert_eq!((w::s_text(l.slots[1].rssi).as_bytes(), w::meter_level(l.slots[0].rssi)), (&b"S5"[..], 13));
        // short wave's page, its reading at the start of the S unit
        assert_eq!([hf("S0  SNR 0"), hf("S5  SNR 12"), hf("S9"), hf("S9+40  SNR 45")], [Some((-127, Some(0))), Some((-97, Some(12))), Some((-73, None)), Some((-33, Some(45)))]);
        t.read("hf freq=9.58000 band=\"31 m\" signal=\"S5  SNR 12\" entry=\"\" tx=0 seek=0");
        l.mode = ferrite_core::msg::ModeLive::Hf { freq: 958_000, rssi: -20, snr: 1, si4732: true, loading: 255 };
        t.live(&mut l);
        assert!(matches!(l.mode, ferrite_core::msg::ModeLive::Hf { rssi: -97, snr: 12, loading: 255, .. }));
        t.read("t 8,132,150,17,1,f79e,-,\"Loading SSB patch\" 200,134,30,13,0,9d15,-,\"43 %\"");
        t.live(&mut l);
        assert!(matches!(l.mode, ferrite_core::msg::ModeLive::Hf { loading: 43, .. }));
        t.read("t 15,154,210,10,2966 15,154,115,10,9d15\nt 15,167,189,16,0,9d15,-,\"Noise S6 \u{b7} audio opens past\"");
        t.live(&mut l);
        assert_eq!(w::s_text(l.slots[1].rssi).as_bytes(), b"S6");
        // tone search, fox hunt: the active slot's level; the scope: its noise floor
        t.read("tsearch slot=B found=\"\" open=0 s=\"S7\" ask=0");
        t.live(&mut l);
        assert_eq!(w::s_text(l.slots[1].rssi).as_bytes(), b"S7");
        t.read("fox level=\"-91\" peak=\"-89\"\nscope centre=446.47500 scale=\"-96/-40 dBm\" manual=0 marker=446.47500");
        let mut bars = [0u8; ferrite_core::msg::SCOPE_BARS];
        bars[..4].copy_from_slice(&[40, 33, 0, 90]);
        l.mode = ferrite_core::msg::ModeLive::Scope { centre: 44_647_500, bars, n: 4, sweeps: 1, listen: 0, open: false };
        t.live(&mut l);
        assert_eq!(l.slots[1].rssi, -91);
        assert!(matches!(l.mode, ferrite_core::msg::ModeLive::Scope { bars: [71, 64, 0, 121, ..], .. }));
        // the counter: nothing until the radio hears something, then its frequency (TSRCH-6)
        l.mode = ferrite_core::msg::ModeLive::Probe { freq: 14_715_000, rssi: -40, tone: 1000 };
        t.live(&mut l);
        assert!(matches!(l.mode, ferrite_core::msg::ModeLive::Probe { freq: 0, tone: 0, .. }));
        t.read("counter freq=146.52000 s=\"S9\" meter=17 live=1 hold=0 tone=\"\" ask=0 raw=14652003");
        t.live(&mut l);
        assert!(matches!(l.mode, ferrite_core::msg::ModeLive::Probe { freq: 14_652_003, .. }));
        // a broadcast on slot A: what the radio hears of it, none of the simulator's stations
        t.read("card A active=1 head=\"VFO \u{b7} Jazz\" state=\"muted\" s=\"\" meter=0 rx=0 scan=0 kind=bcast\nbcast A \"JAZZ FM\" stereo=0 dbuv=9 snr=3\nbcast B \"Broadcast plays on A\" stereo=1 dbuv=0 snr=0");
        l.mode = ferrite_core::msg::ModeLive::Fm { freq: 9810, ps: [b'x'; 8], rt: [b'y'; 64], rssi: 60, snr: 30, stereo: true, pty: 3, heard: true };
        t.live(&mut l);
        let ferrite_core::msg::ModeLive::Fm { ps, rt, rssi: 9, snr: 3, stereo: false, pty, heard: false, .. } = l.mode else { panic!("{:?}", l.mode) };
        assert!(!l.bcast_heard, "BCR-22: the card says muted");
        assert_eq!((&ps, rt[0], ferrite_app::bcast::pty_name(pty, None)), (b"JAZZ FM ", 0, "Jazz"));
        // DTMF heard on a card (DEC-6.1), and where its scan is
        l.slots[1].scanning = true;
        t.read("card B active=0 head=\"SCAN \u{b7} VHF\" state=\"DTMF\" hint=\"DTMF 9#\" freq=147.37500 name=\"\" hits=4 s=\"S1\" meter=1 rx=1 scan=1 kind=slot");
        t.live(&mut l);
        assert_eq!((l.slots[1].dtmf.len(), l.slots[1].dtmf.char(1), l.slots[1].freq, l.slots[1].hits), (2, b'#', 14_737_500, 4));
        // the module's sleep, as the Status page draws it; More's recent settings
        t.read("t 8,187,40,13,0,9d15,-,\"GPS\" 155,187,77,13,0,9d15,-,\"Sleep 333 s\"\nrecent \"Watch\" \"Squelch\"");
        t.device(&mut d);
        assert_eq!((d.gps_phase, t.recent.clone().unwrap()), (GpsPhase::Standby(333), vec!["Watch".to_string(), "Squelch".into()]));
        // a later readback replaces what it says and leaves the rest
        t.read("power mv=8000 pct=99 low=0 cutoff=0 spkmic=0");
        t.device(&mut d);
        assert_eq!((d.battery_pct, d.battery_low, d.sats), (99, false, 4));
    }
}
