//! Transmitting (manual chapter 15): the checks at PTT (TX-1 to TX-5, TX-20, TX-35), the Transmit screen
//! (TX-12, TX-22, TX-30; Transmit mock-up), the refused screen with its fix (TX-20; TxRefused mock-up) and the
//! emergency-frequency prompt (TX-3).
//!
//! PTT goes home first (KEY-7) and runs the checks the UI can make: the crossband repeater (XB-14), the build,
//! the battery cut-off, the region's bands or Extend TX, busy lockout, the emergency frequencies. The Radio
//! task checks again when it keys (TX-17) and any refusal of its own comes back in `LiveAll::tx`.

use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::Item;
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, RadioCmd, SLOTS};
use ferrite_core::txplan::{self, Refusal};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// TX-30.2: the timeout bar turns to its warning colour this long before the timeout (decision 249; the Radio task's
/// beep 30 s before it is TX-30.6's); the timeout itself is 0 8 1 (`Settings::tx_timeout_s`).
pub const PREALERT_S: u32 = 10;
/// The emergency prompt waits this long for the second PTT (TX-3).
pub const EMERGENCY_MS: u32 = 5000;
/// "HF": the slot number HF mode transmits as.
pub const HF_SLOT: u8 = 3;

/// The frequency a slot transmits on: the offset applied unless reversed (TX-6 checks this one).
pub fn tx_freq(app: &App, slot: u8) -> Freq10 {
    if slot == HF_SLOT {
        return app.set.hf.freq;
    }
    if slot == crate::sat::SAT_SLOT {
        return app.sat.sent.1; // the uplink as last sent (SAT-8)
    }
    app.tuned_cfg(slot).tx_of(app.tuned_freq(slot)) // the APRS frequency on the APRS slot (APRS-20)
}

/// Why this slot can't transmit now, by the checks the UI can make. An automatic transmission (a beacon, KISS)
/// is also refused while the crossband repeater runs; a person's PTT isn't ([`ptt_refusal`], XB-14).
pub fn refusal(app: &App, slot: u8) -> Option<Refusal> {
    if app.radio.mode == super::activity::Mode::Xb {
        return Some(Refusal::Crossband);
    }
    ptt_refusal(app, slot)
}

/// [`refusal`] for PTT: the same checks, but a running crossband repeater doesn't refuse it.
pub fn ptt_refusal(app: &App, slot: u8) -> Option<Refusal> {
    if app.radio.keyed.is_some() {
        return Some(Refusal::InProgress);
    }
    if !app.radio.tx_built {
        return Some(Refusal::RxOnlyBuild);
    }
    if app.radio.batt_cut {
        return Some(Refusal::Battery);
    }
    if let Some(r) = tx_block(app, slot) {
        return Some(r);
    }
    // TX-21: busy lockout, on or off as nicFW: refuse while the squelch is open.
    if slot < SLOTS as u8 && app.rx_mask & 1 << slot != 0 && app.tuned_cfg(slot).busy != 0 {
        return Some(Refusal::Busy);
    }
    None
}

/// [`ptt_refusal`] for a person's key-up (PTT, the dialer, VOX, a remote key-up): a data key-up under way (an SSTV
/// picture, an APRS frame) refuses it too, here, before anything is sent (TX-24.2, SSTV-5.6): the Radio task's own
/// refusal was answered with an unkey, which cut the picture and left the SSTV screen stuck on "Sending". The
/// automatic transmissions wait for it instead (`App::tx_busy`).
fn key_refusal(app: &App, slot: u8) -> Option<Refusal> {
    person_refusal(app).or_else(|| ptt_refusal(app, slot))
}

/// [`key_refusal`]'s part that isn't the slot's: a satellite's uplink meets it too (`App::sat_ptt`).
pub(crate) fn person_refusal(app: &App) -> Option<Refusal> {
    if app.radio.data_keyed {
        return Some(Refusal::InProgress);
    }
    // TX-52: with Console connected over the cable, only a remote key-up (the link's own PTT) transmits, or any
    // key-up with Dry TX on (the PA held at 0, the bench's setting).
    // Not on the RM-08 (`CABLE_KEYS`: its USB-C is shielded).
    if !ferrite_core::model::CABLE_KEYS && app.cable_link && app.remote.is_none() && !app.dry_tx() {
        return Some(Refusal::Cable);
    }
    None
}

/// PTT down for a slot (KEY-7): home first, then refuse, prompt (emergency) or key.
pub fn ptt(app: &mut App, slot: u8) {
    if app.qmenu.is_some() || app.remote_tx_refused() {
        return; // HOME-17 (safety): never while the quick menu is up (its PTTs never get here: the last check)
    }
    if app.radio.mode != super::activity::Mode::Xb {
        app.go_home();
    } // XB-14: while the repeater runs, PTT transmits on its own slot and the repeater carries on after
    if slot < SLOTS as u8 && app.off_refuse(slot) {
        return; // HOME-15.4: an off slot is turned on first (\*)
    }
    if let Some(r) = key_refusal(app, slot) {
        return refuse(app, slot, r);
    }
    let emergency = txplan::emergency(tx_freq(app, slot));
    if emergency || app.aprs_voice_gate(slot) {
        // TX-3, APRS-21.3: the second PTT within 5 s transmits.
        app.radio.t0 = app.now.wrapping_add(EMERGENCY_MS);
        app.screen = Screen::Emergency(Emergency { slot, aprs: !emergency });
        return;
    }
    key(app, slot);
}

/// TX-30: unkey at the timeout; PTT must come up before the next transmission. Every tick, whatever screen shows: hold
/// BACK goes home still keyed, and there nothing ended it but the Radio task's own limit, the screen left saying TX.
pub(crate) fn timeout(app: &mut App) {
    if app.radio.keyed.is_some() && app.now.wrapping_sub(app.radio.t0) >= app.set.tx_timeout_s() * 1000 {
        app.ptt_released();
        if matches!(app.screen, Screen::Transmit(_)) {
            app.back();
        }
        app.show_toast(b"TX timeout", b"release PTT", false);
        app.timeout_beep = app.now.wrapping_add(400).max(1); // TX-30.2: a beep once it is off
    }
}

/// The dialer's Send (DTMF-1): the transmit checks, then the sequence to the Radio task, keyed like PTT; the
/// Radio task waits the first digit delay, sends each digit (DTMF-3) and says so, and the Transmit screen unkeys.
/// Not on an emergency frequency (its second-PTT prompt is for a person talking). True when it keyed.
pub fn dial(app: &mut App, slot: u8, keys: &[u8]) -> bool {
    if app.remote_tx_refused() {
        return false; // LINK-19: the dialer's Send from a remote key
    }
    if let Some(r) = key_refusal(app, slot) {
        refuse(app, slot, r);
        return false;
    }
    if txplan::emergency(tx_freq(app, slot)) {
        app.show_toast(b"No DTMF", b"emergency frequency", false);
        return false;
    }
    let n = keys.len().min(16);
    for chunk in 0..n.div_ceil(5) as u8 {
        let mut k = [0u8; 5];
        for (j, b) in k.iter_mut().enumerate() {
            *b = keys.get(chunk as usize * 5 + j).copied().filter(|_| chunk as usize * 5 + j < n).unwrap_or(0);
        }
        app.out.push(RadioCmd::DtmfSeq { chunk, keys: k });
    }
    key(app, slot);
    if app.radio.keyed != Some(slot) {
        return false;
    }
    app.out.push(RadioCmd::DtmfSend { len: n as u8 });
    if let Screen::Transmit(t) = &mut app.screen {
        t.dial = true;
    }
    true
}

/// Key up (after the checks): the Transmit screen over where it was.
pub fn key(app: &mut App, slot: u8) {
    key_as(app, slot, false);
}

/// [`key`], saying whether a person's second PTT on the emergency prompt confirmed it (TX-3): the Radio task
/// refuses an emergency frequency without it (TX-35, TX audit F11).
fn key_as(app: &mut App, slot: u8, confirmed: bool) {
    // HOME-17 (safety): nothing keys while the quick menu is up. Its PTTs never get this far and the side
    // connector's closes it first; this is the last check before the one key-up command.
    if app.qmenu.is_some() {
        return;
    }
    // LINK-19 (safety): nothing a remote key does keys the transmitter; the last check before the key-up too.
    if app.remote_tx_refused() {
        return;
    }
    if slot < SLOTS as u8 && app.off_refuse(slot) {
        return; // HOME-15.4: VOX, the dialer and a remote key-up too
    }
    if let Some(r) = key_refusal(app, slot) {
        return refuse(app, slot, r);
    }
    app.radio.keyed = Some(slot);
    app.radio.refusals_at_key = app.radio.refusals_seen; // TX-50: only a refusal after this one ends it
    app.reconcile_mode(); // MODE-1: a mode that doesn't run keyed stops before the key-up (BCR-16, SCOPE-12)
    app.radio.t0 = app.now;
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.sync_now(slot); // a channel just stepped to: the rest of its settings first, its power among them
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed });
    app.out.push(RadioCmd::Transmit { slot, on: true });
    app.open(Dest::Transmit);
    if let Screen::Transmit(t) = &mut app.screen {
        t.slot = slot;
    }
}

/// The refused screen (TX-20) and the refusal beep (SND-4), over the screen BACK returns to: a PTT's refusal and
/// a remote key-up's alike (LINK-20.3).
pub fn refuse(app: &mut App, slot: u8, why: Refusal) {
    // SSTV-5.6: a PTT refused while a data transmission (an SSTV picture, an APRS frame) is under way doesn't beep:
    // DAC1 is playing it. The screen still says why.
    if !(why == Refusal::InProgress && app.radio.data_keyed) {
        app.beep_refused();
    }
    app.open(Dest::TxRefused);
    app.screen = Screen::TxRefused(TxRefused { why, slot });
}

/// TX-35: an automatic transmission (beacon, KISS frame, VOX, remote KEY) on this slot may go, or is refused
/// with a toast saying why. Only a person pressing PTT twice transmits on an emergency frequency.
pub fn auto_tx(app: &mut App, slot: u8, what: &[u8]) -> bool {
    let f = tx_freq(app, slot);
    let why: &[u8] = if txplan::emergency(f) {
        b"emergency frequency"
    } else if app.set.callsign.as_bytes().is_empty() {
        b"no callsign set"
    } else if app.set.callsign.as_bytes().split(|&c| c == b'-').next().map_or(0, <[u8]>::len) > AX25_CALL && what != b"KISS" && what != b"SSTV" {
        // SETUP-13: AX.25 carries 6; KISS frames carry the client's own addresses; SSTV draws it, any length. An
        // SSID typed into the callsign isn't counted: 0 5 5 1's replaces it (APRS-30).
        b"callsign over 6"
    } else if let Some(r) = refusal(app, slot) {
        short(r).as_bytes()
    } else {
        return true;
    };
    not_sent(app, what, why);
    false
}

/// SETUP-13: an AX.25 address holds 6 characters of callsign (the SSID apart).
pub const AX25_CALL: usize = 6;

/// APRS-7, APRS-20: a data transmission on `slot` (the APRS task's frame): an automatic one's checks (TX-35,
/// [`auto_tx`]), then the plan and the data key-up at `power` (0 5 6 3). No screen opens (the card shows it).
/// True when it was asked for; the Radio task may still refuse ([`ferrite_core::msg::TxLive`]), and the caller
/// unkeys with [`data_unkey`] once the frame is out.
pub fn data_key(app: &mut App, slot: u8, power: u8, what: &[u8]) -> bool {
    // APRS-10.1: a data frame keys only while APRS mode, KISS or beacons hold C, so it goes on the APRS frequency,
    // never on C's own channel given back meanwhile (refused quietly: the frame was dropped as it was let go).
    // TX-51 (HF-6, SCOPE-13, SAT-14): none while HF mode, the scope, the counter, tone search or the satellite
    // screen runs (refused quietly: the APRS task holds its frames until the mode ends).
    if (slot == crate::aprs::APRS_SLOT && !app.aprs_c()) || app.auto_tx_paused() {
        return false;
    }
    if app.remote_tx_refused() || !auto_tx(app, slot, what) {
        return false;
    }
    data_begin(app);
    app.sync_now(slot); // as a PTT's: all its settings before the key-up
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed: false });
    app.out.push(RadioCmd::TransmitData { slot, power, on: true });
    true
}

/// SSTV-5.2: a picture's data transmission on `slot`, any slot (no APRS gate): the automatic transmission's checks
/// (TX-35), then the plan and the data key-up at `power`. Never on a slot turned off (HOME-15.4), nor while
/// a frame goes out (the Radio task would refuse it, and the unkey after that cut the frame). Unkey with [`data_unkey`].
pub fn sstv_key(app: &mut App, slot: u8, power: u8) -> bool {
    if app.remote_tx_refused() || app.off_refuse(slot) {
        return false;
    }
    if app.radio.data_keyed {
        not_sent(app, b"SSTV", short(Refusal::InProgress).as_bytes());
        return false;
    }
    if !auto_tx(app, slot, b"SSTV") {
        return false;
    }
    data_begin(app); // TX-24.1: the broadcast stops first
    app.sync_now(slot);
    let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: tx_freq(app, slot), region, extend: app.set.extend_tx, confirmed: false });
    app.out.push(RadioCmd::TransmitData { slot, power, on: true });
    true
}

/// An automatic transmission refused or that couldn't be built, in a toast (TX-35): "Beacon not sent: no position".
/// Where the reason doesn't fit after that head, the head is the transmission alone ("Beacon: outside the band
/// plan"), then "Not sent:" ("Query reply" is long); the reason is cut to the line only if it fits after none of
/// them (WFM's after some: never an automatic transmission's slot but SSTV's, which fits).
#[inline(never)]
pub fn not_sent(app: &mut App, what: &[u8], why: &[u8]) {
    use ferrite_ui::widgets as w;
    let mut h = Buf::<24>::new();
    // (the 16 px UIs try a fourth head, "Not sent" alone: its colon's room is the reason's)
    for i in 0..layout::NOT_SENT_HEADS {
        h.clear();
        match i {
            0 => {
                h.push(what);
                h.push(b" not sent:");
            }
            1 => {
                h.push(what);
                h.push(b":");
            }
            2 => h.push(b"Not sent:"),
            _ => h.push(b"Not sent"),
        }
        if h.as_bytes().len() <= 20 && w::toast_fits(h.as_bytes(), why, false) {
            break;
        }
    }
    app.show_toast(h.as_bytes(), w::fit(why, &ferrite_ui::fonts::BODY, w::toast_room(h.as_bytes(), false)), false);
}

/// TX-50: the Radio task's answer to a data key-up asked for when its refusal count was `at_key`: the refusal,
/// once the count has moved (a refusal from before isn't this one's), else None (keyed, or no answer yet).
pub fn data_refused(tx: &ferrite_core::msg::TxLive, at_key: u8) -> Option<Refusal> {
    tx.refused.filter(|_| tx.refusals != at_key)
}

/// The data transmission's end (after [`data_key`]).
pub fn data_unkey(app: &mut App, slot: u8) {
    app.out.push(RadioCmd::TransmitData { slot, power: 0, on: false });
    app.radio.data_keyed = false;
    app.reconcile_mode(); // TX-24.1: the broadcast back
}

/// TX-24.1: before a data key-up (APRS, SSTV), the broadcast stops as it does before PTT's: the Radio task refuses
/// any key-up while it plays (TX-24), and a data key-up has no screen to say so. [`data_unkey`] starts it again.
pub fn data_begin(app: &mut App) {
    app.radio.data_keyed = true;
    app.reconcile_mode();
}

/// A refusal in a few words (toasts).
pub fn short(r: Refusal) -> &'static str {
    match r {
        Refusal::OutOfBand => "outside the band plan",
        Refusal::NotCalibrated => "not calibrated there",
        Refusal::RxOnlyChannel => "receive-only channel",
        Refusal::Busy => "channel busy",
        Refusal::Battery => "battery low",
        Refusal::Locked => "transmit locked",
        Refusal::InProgress => "already transmitting",
        Refusal::NoCallsign => "no callsign set",
        Refusal::RxOnlyBuild => "receive-only build",
        Refusal::ReceiveOnlyHere => "receive only here",
        Refusal::Crossband => "repeater running",
        Refusal::RelayMismatch => "TX needs the HF relay",
        Refusal::AmRxOnly => "AM is receive only",
        Refusal::WfmRxOnly => "WFM is broadcast: RX only",
        Refusal::Emergency => "emergency: PTT twice",
        Refusal::ReleasePtt => "release PTT first",
        Refusal::PttAtBoot => "PTT held at power-on",
        Refusal::Hot => "transmitter cooling",
        Refusal::Broadcast => "broadcast playing",
        Refusal::Cable => "cable connected",
    }
}

/// The screen and menu path that fix a refusal (TX-20), if one does.
pub(crate) fn fix(app: &App, r: Refusal) -> Option<(&'static str, &'static str, Dest)> {
    match r {
        Refusal::OutOfBand if app.set.region().is_none() => Some(("MENU 0 9 4", "Region", Dest::Group(9))),
        Refusal::OutOfBand => Some(("MENU 0 8 8 4", "Extend TX", Dest::Sub(8, 8))), // TX-10: the row itself, not 0 8 8
        Refusal::NotCalibrated => Some(("MENU 0 9 9 2", "Calibration", Dest::Calibration)),
        Refusal::RxOnlyChannel => Some(("MENU 8", "Channel editor", Dest::ChannelEdit)),
        Refusal::Busy => Some(("MENU 0 8 7", "Busy lockout", Dest::Group(8))),
        Refusal::Battery => Some(("MENU 0 0", "Status page", Dest::Status)), // # is the quick help since decision 376
        Refusal::Locked | Refusal::RxOnlyBuild => Some(("MENU 0 9 8", "About", Dest::About)),
        Refusal::NoCallsign => Some(("MENU 0 8 6 1", "Callsign", Dest::Setup)),
        Refusal::RelayMismatch => Some(("MENU 5", "Offset", Dest::Value(Item::Offset))),
        Refusal::AmRxOnly | Refusal::WfmRxOnly => Some(("MENU 3", "Mode", Dest::Value(Item::Mode))),
        Refusal::InProgress
        | Refusal::ReceiveOnlyHere
        | Refusal::Crossband
        | Refusal::Emergency
        | Refusal::ReleasePtt
        | Refusal::PttAtBoot
        | Refusal::Hot
        | Refusal::Broadcast
        | Refusal::Cable => None,
    }
}

/// The Radio task refused or ended the key-up on `slot` (its own checks: calibration, read-back, battery under load),
/// after it was asked for (TX-50: an earlier refusal still in its status isn't this one's): why; unkeyed all the
/// same, in case it keyed.
fn radio_stopped(app: &mut App, live: &LiveAll, slot: u8) -> Option<Refusal> {
    let r = live.tx.refused.filter(|_| live.tx.slot == slot && app.radio.keyed == Some(slot) && live.tx.refusals != app.radio.refusals_at_key)?;
    app.out.push(RadioCmd::Transmit { slot, on: false });
    app.radio.keyed = None;
    Some(r)
}

/// Every tick: a transmission whose own screen was left (hold BACK goes home with PTT held, TX-22) still ends by the
/// Radio task's stop (its timeout: [`timeout`]).
pub(crate) fn left_tick(app: &mut App, live: &LiveAll) {
    let Some(slot) = app.radio.keyed else { return };
    if matches!(app.screen, Screen::Transmit(_)) || slot == crate::sat::SAT_SLOT && matches!(app.screen, Screen::Sat(_)) {
        return; // the screen's own tick did
    }
    if let Some(r) = radio_stopped(app, live, slot) {
        refuse(app, slot, r);
    }
}

// ---- Transmit ----

/// TX-48: the Transmit screen's note while the PA drive is held at 0.
pub const DRY_NOTE: &[u8] = b"Dry TX: no RF";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Transmit {
    /// The slot keyed (3 = HF mode).
    pub slot: u8,
    /// A dialled sequence is being sent (DTMF-1): the transmission ends by itself when the Radio task has sent it.
    pub dial: bool,
}

/// HOME-4.2: why PTT can never transmit on this slot where it is now, whatever happens meanwhile: a receive-only
/// build or channel, AM, outside the band plan or the calibration, the relay. The checks in
/// [`ptt_refusal`] that pass with time (busy, battery, cooling, keyed elsewhere) aren't these.
pub fn tx_block(app: &App, slot: u8) -> Option<Refusal> {
    if !app.radio.tx_built {
        return Some(Refusal::RxOnlyBuild);
    }
    // CHAN-4 (safety): a receive-only channel never transmits.
    if app.rx_only(slot) {
        return Some(Refusal::RxOnlyChannel);
    }
    // TX-20: the BK4829 has no AM modulator; BCR-33: WFM is broadcast listening, receive only.
    if slot < SLOTS as u8 && crate::slot::mode_am(app.tuned_cfg(slot).mode) {
        return Some(Refusal::AmRxOnly);
    }
    if slot < SLOTS as u8 && app.tuned_cfg(slot).mode == crate::slot::WFM {
        return Some(Refusal::WfmRxOnly); // TX-20.6: says it's broadcast FM, not HF mode's "receive only here"
    }
    if let Err(r) = txplan::check(tx_freq(app, slot), app.set.tx_region(), app.set.extend_tx) {
        return Some(r);
    }
    // TX-37: the band relay never switches at key-up. A split (or a VFO retuned under one) whose TX needs the
    // other relay state from RX is refused here, as a backstop to the check when it is set.
    if slot < SLOTS as u8 && !txplan::relay_ok(app.tuned_cfg(slot).rx_of(app.tuned_freq(slot)), tx_freq(app, slot)) {
        return Some(Refusal::RelayMismatch);
    }
    None
}

/// The level name (TX-12): LOW, MID, HIGH; "No TX" where PTT can't transmit (HOME-4.2).
pub fn power_name(app: &App, slot: u8) -> &'static str {
    if tx_block(app, slot).is_some() {
        return "No TX";
    }
    let p = if slot < SLOTS as u8 { app.tuned_cfg(slot).power } else { 0 }; // the APRS power on the APRS slot (APRS-19.1)
    // TX-9: 1.25 m keys Low whatever is chosen, and says so.
    ["LOW", "MID", "HIGH"][ferrite_core::txcal::band_power(tx_freq(app, slot), p) as usize % 3]
}

/// TX-12: the mic meter's segments (10, leaving room at the right for the mic in use, TX-12.4).
const MIC_SEGS: u8 = 10;

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render_transmit`, `render_refused`,
// `render_emergency` (the three screens' drawing), `NOT_SENT_HEADS` (how many heads [`not_sent`] tries).
super::layout!("transmit");

impl View for Transmit {
    fn name(self) -> &'static str {
        "Transmit"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("Transmit.png")
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"TX");
    }

    /// TX-22: while keyed, no key does anything (hold BACK still goes home, and PTT up unkeys).
    fn key(self, _: &mut App, _: KeyEvent, _: &impl ChannelStore) {}

    /// While keyed: SIDE2 sends the tone burst for as long as it is held (TONE-13), and the digits, \* and #
    /// send DTMF live for as long as each is held (DTMF-7), with A-D on MENU, ▲, ▼ and BACK (DTMF-11, as nicFW
    /// puts them on its four non-digit keys). The tones themselves are the Radio task's (milestone 4).
    fn raw(self, app: &mut App, key: Option<Key>, _: Option<u8>, down: bool) {
        if app.radio.keyed.is_none() {
            return;
        }
        match key {
            Some(Key::Side(2)) => {
                app.keys.used(Key::Side(2)); // a tone burst, not the counter (KEY-22)
                app.out.push(RadioCmd::ToneBurst { on: down })
            }
            Some(Key::Digit(d)) => app.out.push(RadioCmd::Dtmf { key: b'0' + d, on: down }),
            Some(Key::Star) => app.out.push(RadioCmd::Dtmf { key: b'*', on: down }),
            Some(Key::Hash) => app.out.push(RadioCmd::Dtmf { key: b'#', on: down }),
            Some(Key::Menu) => app.out.push(RadioCmd::Dtmf { key: b'A', on: down }),
            Some(Key::Up) => app.out.push(RadioCmd::Dtmf { key: b'B', on: down }),
            Some(Key::Down) => app.out.push(RadioCmd::Dtmf { key: b'C', on: down }),
            Some(Key::Exit) => app.out.push(RadioCmd::Dtmf { key: b'D', on: down }),
            _ => {}
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        if !down {
            app.back(); // home, or HF mode it was keyed from
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        // DTMF-1: the dialled digits are out; unkey, back to the dialer.
        if self.dial && app.radio.keyed.is_some() && live.tx.dtmf_sent != app.radio.dtmf_seen {
            app.ptt_released();
            app.back();
            return;
        }
        if let Some(r) = radio_stopped(app, live, self.slot) {
            app.beep_refused(); // SND-4: the Radio task's refusals beep as the UI's do
            app.screen = Screen::TxRefused(TxRefused { why: r, slot: self.slot });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render_transmit(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if app.remote_keyed() {
            return hints!("PTT" "Stop remote"); // LINK-20: a press on the radio ends it
        }
        hints!("PTT" "Release to stop")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TxRefused {
    pub why: Refusal,
    pub slot: u8,
}

crate::screens::shared::mix_fields!(TxRefused { why, slot });
crate::screens::shared::mix_enum!(Refusal);

impl View for TxRefused {
    fn name(self) -> &'static str {
        "Transmit refused"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("TxRefused.png")
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Refused");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Menu, Press::Short) => {
                // The fix replaces this screen: its BACK returns to where the refusal came over.
                match fix(app, self.why) {
                    Some(_) if self.why == Refusal::NoCallsign => {
                        app.back();
                        super::setup::callsign(app); // just the callsign page
                    }
                    Some((_, _, d)) => {
                        app.back();
                        app.open(d);
                    }
                    None => {}
                }
            }
            (Key::Exit, Press::Short) => app.back(),
            _ => {}
        }
    }

    /// PTT again tries again (home first), on the slot this PTT keys (KEY-7): PTT B on slot A's refusal is B's.
    fn ptt(self, app: &mut App, down: bool) {
        if down {
            if self.slot == HF_SLOT {
                app.back();
                return super::hf::transmit(app);
            }
            if self.slot == crate::sat::SAT_SLOT {
                app.back(); // SAT-10.1: the pass it came over, its uplink again
                if let Screen::Sat(s) = app.screen {
                    s.ptt(app, true);
                }
                return;
            }
            super::nav::transmit(app);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render_refused(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if fix(app, self.why).is_some() {
            hints!("OK" "Go there", "BACK" "Close")
        } else {
            hints!("BACK" "Close")
        }
    }
}

/// The refused screen's reason and the line before its fix (TX-20), from the text pack (UPD-22, ferrite#470). Without
/// the pack the reason is "TX refused (code N)", N the refusal's place in [`Refusal`] from 0, and the line is left
/// out; the refusal itself, its beep and its fix are the same.
#[inline(never)]
fn refused_text(app: &App, cx: &Cx<impl ChannelStore>, why: Refusal, f: Freq10) -> (Buf<96>, crate::text::Text) {
    use crate::term::cmd::{fmt_into, Arg};
    let fq = w::freq3(f);
    let (mut lo, mut hi, mut check) = (Buf::<96>::new(), Buf::<96>::new(), Buf::<40>::new());
    let mut band = "";
    let (reason, more) = match why {
        Refusal::OutOfBand => {
            let b = txplan::nearest(f, app.set.tx_region());
            band = b.name;
            mhz_text(b.lo, &mut lo);
            mhz_text(b.hi, &mut hi);
            let more = if app.set.region().is_none() {
                txt!("Region isn't set. To set it:")
            } else {
                txt!("To allow any band the radio is calibrated for:")
            };
            (txt!("{} MHz is outside the {} band in {} ({}-{})."), Some(more))
        }
        Refusal::NotCalibrated => (txt!("{} MHz is outside every band the radio is calibrated for."), Some(txt!("The calibration, read only:"))),
        Refusal::RxOnlyChannel => (txt!("This channel is receive only."), None),
        // SAT-13: a satellite's transponder without an uplink, not the SI4732's bands
        Refusal::ReceiveOnlyHere if app.sat_on_pass() => (txt!("This channel is receive only."), None),
        Refusal::Busy => (txt!("Busy lockout: the channel is in use."), None),
        Refusal::Battery => (txt!("The battery is below the transmit cut-off."), Some(txt!("Charge it or fit a fresh one. Its level:"))),
        // CAL-20 (issue #40): which check, so the owner isn't told "Ready" on About and "locked" here
        Refusal::Locked => {
            use ferrite_core::msg::{CalFault, CalState};
            let t = &cx.dev.selftest;
            match (t.mcu_ok, t.cal) {
                (false, _) => (txt!("Transmit is locked: the MCU isn't the one this radio has."), Some(txt!("The check:"))),
                (_, CalState::Blank) => (txt!("Transmit is locked: the calibration is blank."), Some(txt!("The check:"))),
                // CAL-6.1: the sector stands; this band's curves failed a check
                (_, CalState::Ok) if super::groups::band_locked(t).is_some() => {
                    super::groups::cal_fault_text(t.cal_fault, t.cal_at, &mut check);
                    (txt!("Transmit is locked on this band: its calibration failed a check ({})."), Some(txt!("The other bands transmit. The check:")))
                }
                (_, CalState::Invalid) => {
                    // CAL-20.4: which check, and where
                    super::groups::cal_fault_text(t.cal_fault, t.cal_at, &mut check);
                    (txt!("Transmit is locked: a calibration value failed its check ({})."), Some(txt!("The check:")))
                }
                (_, CalState::CrcMismatch) if t.cal_fault == CalFault::Unchecked => {
                    (txt!("Transmit is locked: the calibration couldn't be checked (the store isn't ready)."), Some(txt!("Turn the radio off and on. The check:")))
                }
                (_, CalState::CrcMismatch) => {
                    (txt!("Transmit is locked: the calibration changed since Ferrite first read it."), Some(txt!("OK on About uses it as it is, if it checks out:", rm08 = "Push or MENU on About uses it if it checks out:")))
                }
                _ => (txt!("Transmit is locked: a calibration or hardware check failed."), Some(txt!("Which check failed:"))),
            }
        }
        Refusal::InProgress => (txt!("Another transmission is in progress."), None),
        Refusal::NoCallsign => (txt!("Automatic transmit needs a callsign."), Some(txt!("OK sets it, on its own page:", rm08 = "Push or MENU sets it, on its own page:"))),
        Refusal::RxOnlyBuild => (txt!("This build of Ferrite has no transmit code."), Some(txt!("Flash a transmit build. The version:"))),
        Refusal::ReceiveOnlyHere => (txt!("Receive only here: below 18 MHz, USB, LSB and CW are on the SI4732."), None),
        Refusal::Crossband => (txt!("The crossband repeater is running. Any key on its screen stops it."), None),
        Refusal::RelayMismatch => {
            (txt!("Split TX needs the HF relay: not allowed with this RX frequency."), Some(txt!("Keep RX and TX on the same side of 64 MHz.")))
        }
        Refusal::AmRxOnly => (txt!("AM is receive only: the radio has no AM modulator."), None),
        Refusal::WfmRxOnly => (txt!("WFM is broadcast FM, receive only. For 25 kHz two-way FM pick FM, for 12.5 kHz NFM."), None),
        Refusal::Emergency => (txt!("An emergency frequency: only a person pressing PTT twice transmits here."), None),
        Refusal::ReleasePtt => (txt!("The timeout ended the last transmission. Release PTT, then press it again."), None),
        Refusal::Broadcast => (txt!("The broadcast receiver was still playing at key-up. Release PTT, then press it again. (TX-24)"), None),
        Refusal::Cable => (txt!("Console is connected over the cable: PTT is off until it disconnects. (TX-52)"), None),
        Refusal::PttAtBoot => (txt!("PTT was held at power-on. Release every PTT, then press it again. (SAFE-14)"), None),
        Refusal::Hot => (txt!("The transmitter is cooling after a long time keyed."), Some(txt!("It transmits again in a few minutes. (TX-31)"))),
    };
    let mut a = Buf::<96>::new();
    let t = crate::text::load(reason);
    if t.is_empty() {
        let _ = uwrite!(a, "TX refused (code {})", why as u8); // UPD-22: the pack is missing
    } else if why == Refusal::OutOfBand {
        fn s(b: &[u8]) -> &str {
            ferrite_core::strtab::utf8(b).unwrap_or("")
        }
        fmt_into(&mut a, t.as_str(), &[Arg::S(s(fq.as_bytes())), Arg::S(band), Arg::S(app.set.tx_region().name()), Arg::S(s(lo.as_bytes())), Arg::S(s(hi.as_bytes()))]);
    } else {
        // the frequency (NotCalibrated) or the failed check (Locked), where the text has a {}
        let x = if why == Refusal::NotCalibrated { fq.as_bytes() } else { check.as_bytes() };
        fmt_into(&mut a, t.as_str(), &[Arg::S(ferrite_core::strtab::utf8(x).unwrap_or(""))]);
    }
    (a, more.map_or(crate::text::Text::EMPTY, crate::text::load))
}

/// "430" or "24.89": a band edge in MHz, as short as it goes.
fn mhz_text(f: Freq10, b: &mut Buf<96>) {
    let (m, k) = (f / 100_000, f % 100_000 / 1000);
    let _ = uwrite!(b, "{}", m);
    if k != 0 {
        let _ = uwrite!(b, ".{}{}", k / 10, k % 10);
    }
}

// ---- Emergency prompt ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Emergency {
    pub slot: u8,
    /// APRS-21.3: the APRS frequency's prompt (data only), not an emergency frequency's.
    pub aprs: bool,
}

impl View for Emergency {
    fn name(self) -> &'static str {
        if self.aprs { "APRS frequency" } else { "Emergency frequency" }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(if self.aprs { b"APRS" as &[u8] } else { b"Distress" }); // 8 or fewer (SBAR-5)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        if (e.key, e.press) == (Key::Exit, Press::Short) {
            app.back();
        }
    }

    /// TX-3: the second PTT within 5 s transmits; the first one's release does nothing. VOX and remote PTT never
    /// confirm it (TX-35, LINK-20): neither is a person pressing PTT. Another slot's PTT is that slot's own (KEY-7),
    /// and the APRS frequency's prompt never confirms an emergency frequency tuned meanwhile (the link).
    fn ptt(self, app: &mut App, down: bool) {
        if down && !app.vox_on && !app.virtual_ptt {
            if app.ptt_slot != self.slot {
                return super::nav::transmit(app);
            }
            app.screen = Screen::Home;
            key_as(app, self.slot, !self.aprs);
        }
    }

    fn tick(self, app: &mut App, _: &LiveAll) {
        if crate::after(app.now, app.radio.t0) {
            app.go_home();
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        layout::render_emergency(self, app, lcd);
    }

    fn hints(self, _: &App) -> Hints {
        hints!("PTT" "Transmit", "BACK" "Cancel")
    }
}
