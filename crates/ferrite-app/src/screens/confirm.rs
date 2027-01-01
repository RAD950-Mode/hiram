//! Confirm, shared by every destructive action (manual chapters 11, 10, 34 and 22; MENU-23, CHAN-12, CHAN-13,
//! PIN-6, PIN-7, TSRCH-4): it names what goes and what is kept; OK confirms, BACK cancels. The reset (MENU 0 9 7
//! 2, or MENU held at power on: BOOT-14, PIN-6) is one, with the same deliberate steps both ways: what goes, OK,
//! then hold # for 3 s. Other screens ask with [`ask`] (the browser's delete, the zones list, tone search's "TX
//! too?").

use crate::hints;
use crate::text::Txt;
use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::{ChanWrite, ChannelStore, ZoneId};
use crate::data::Op;
use crate::keys::{KeyEvent, Press};
use crate::slot::chan_label;
use crate::{App, Screen, Slot, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::msg::{RadioCmd, SLOTS};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

/// What is being confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ask {
    /// The reset (BOOT-14): what goes, then (armed) hold # for 3 s.
    Reset { armed: bool },
    /// Delete a channel, by number (CHAN-13).
    DeleteChannel(u16),
    /// Delete a zone (CHAN-12).
    DeleteZone(ZoneId),
    /// Delete a range preset, by index (MENU 0 1 4).
    DeletePreset(u8),
    /// The tone hint's tone is the RX tone now: set it as the TX tone too (TSRCH-16, as tone search's TSRCH-4).
    ToneTx(u16),
    /// Hold 9 on a channel (KEY-23): the active slot's channel to its VFO (VFO-23).
    CopyToVfo,
    /// CAL-20: OK on About while the calibration reads "Changed": use the sector as it is now.
    AcceptCal,
    /// SCAN-17.1: # on the skip list clears it all (one at a time is OK there).
    ClearSkips,
    /// HF-28.1: # on HF mode's recent list clears it all.
    ClearRecent,
}

impl crate::screens::shared::MixIn for Ask {
    #[inline(never)]
    fn mix(&self, m: crate::screens::shared::Mix) -> crate::screens::shared::Mix {
        let m = m.n(crate::screens::shared::variant(self));
        match *self {
            Ask::Reset { armed } => m.n(armed as u32),
            Ask::DeleteChannel(n) | Ask::DeleteZone(n) | Ask::ToneTx(n) => m.n(n as u32),
            Ask::DeletePreset(n) => m.n(n as u32),
            Ask::CopyToVfo | Ask::AcceptCal | Ask::ClearSkips | Ask::ClearRecent => m,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Confirm {
    pub ask: Ask,
    /// The settings reset asked at power on (hold MENU, PIN-6, BOOT-14): modal, so hold BACK, PTT and the menu
    /// timeout can't skip past a PIN; BACK on its first question goes on to the PIN (if one is set).
    pub boot: bool,
    /// When # went down on the armed reset (ms; 0 while it isn't held).
    pub since: u32,
}

/// The reset happens after # is held this long (BOOT-14).
pub const RESET_HOLD_MS: u32 = 3000;

/// Opens the confirm for `ask`, remembering the screen it came from for BACK.
pub fn ask(app: &mut App, ask: Ask) {
    app.open(Dest::Confirm);
    app.screen = Screen::Confirm(Confirm { ask, boot: false, since: 0 });
}

/// Title, what goes, what stays (PIN-7: what will be cleared and what is kept; the last two in the text pack, UPD-22).
pub(crate) fn words(ask: Ask) -> (&'static str, Option<Txt>, Txt, &'static str) {
    match ask {
        Ask::Reset { armed } => (
            if armed { "Hold # for 3 s to reset" } else { "Reset the radio?" },
            Some(txt!("Every setting and the PIN, channels, zones, range presets, the home channel, messages, the event log, waypoints. Setup runs again.", rm08 = "Settings, PIN, channels, zones, ranges, messages, event log, home channel, waypoints. Setup runs again.", xl = "Every setting and the PIN, channels, zones, ranges, home channel, messages, event log, waypoints. Setup runs again.")),
            txt!("Calibration, the SSB patch, the bootloader."),
            "Reset",
        ),
        Ask::DeleteChannel(_) => ("Delete this channel?", None, txt!("Every other channel, and the zone it was in."), "Delete"),
        Ask::DeleteZone(_) => ("Delete this zone?", None, txt!("Its channels: they move to no zone and stay in All."), "Delete"),
        Ask::DeletePreset(_) => ("Delete this range?", Some(txt!("Its skipped frequencies too.")), txt!("Every other range preset, and the channels."), "Delete"),
        Ask::ClearSkips => ("Clear the skip list?", None, txt!("The channels and frequencies themselves, and the range presets."), "Clear"),
        Ask::ClearRecent => ("Clear the recent list?", None, txt!("The HF VFOs and your channels."), "Clear"),
        Ask::ToneTx(_) => ("Set the TX tone too?", None, txt!("The RX tone is already set. BACK leaves TX as it is.", rm08 = "The RX tone is already set. EXIT leaves TX as it is."), "Set"),
        Ask::AcceptCal => (
            "Use the calibration as it is?",
            Some(txt!("Ferrite's record of it. It changed since Ferrite first read it: another firmware may have written it.", xl = "Ferrite's record of it: another firmware may have changed it since.")),
            txt!("The calibration, read only. Each value is checked first: it is used only if all of them pass.", rm08 = "The calibration, read only, used only if all checks pass.", xl = "The calibration, read only, used only if every value passes its check."),
            "Use it",
        ),
        Ask::CopyToVfo => (
            "Copy to VFO?",
            Some(txt!("The VFO's frequency and settings: the channel's take their place.")),
            txt!("The channel, untouched: V/M goes back to it.", rm08 = "The channel; V/M: back to it."),
            "Copy",
        ),
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("confirm");

impl View for Confirm {
    fn name(self) -> &'static str {
        "Confirm"
    }

    fn timeout(self) -> Option<u32> {
        (!self.boot).then_some(MENU_TIMEOUT_MS)
    }

    fn modal(self) -> bool {
        self.boot
    }

    fn ptt(self, app: &mut App, down: bool) {
        // At power on PTT waits, as it does for the PIN (PIN-1).
        if down && !self.boot {
            super::nav::transmit(app);
        }
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Menu, Press::Short) => match self.ask {
                Ask::Reset { armed: false } => app.screen = Screen::Confirm(Confirm { ask: Ask::Reset { armed: true }, ..self }),
                Ask::Reset { armed: true } => {}
                Ask::DeleteChannel(num) => {
                    app.delete_channel(num, store); // slots to VFO, no longer home (CHAN-18)
                    let mut l = Buf::<32>::new();
                    chan_label(num, &mut l);
                    app.show_toast(l.as_bytes(), b"deleted", false);
                    app.back();
                    if let Screen::Browse(b) = app.screen {
                        app.screen = Screen::Browse(super::browse::after_delete(b, store, app));
                    }
                }
                Ask::DeleteZone(z) => {
                    let name = store.zone_label(z, b"Zone", b"Zone");
                    if !store.data().request(Op::DeleteZone(z)) {
                        app.write(ChanWrite::DeleteZone(z));
                    }
                    app.zone_deleted(z); // CHAN-12.1
                    app.show_toast(name.as_bytes(), b"deleted", false);
                    app.back();
                    if let Screen::Zones(_) = app.screen {
                        app.screen = Screen::Zones(super::zones::after_delete(store));
                    }
                }
                Ask::DeletePreset(i) => {
                    let d = store.data();
                    let name = d.preset(i).map(|p| p.name);
                    if d.request(Op::DeletePreset(i)) {
                        app.show_toast(b"Deleted", name.as_ref().map_or(b"".as_slice(), |n| n.as_bytes()), false);
                    }
                    app.back();
                    if let Screen::ScanLists(s) = app.screen {
                        app.screen = Screen::ScanLists(super::scanlists::ScanLists { cur: Default::default(), ..s });
                    }
                }
                Ask::ClearSkips => {
                    store.data().request(Op::ClearSkips);
                    crate::chanscan::unskip(app, None);
                    app.toast_t(b"Skip list", txt!("cleared"));
                    app.back();
                    if let Screen::ScanLists(s) = app.screen {
                        app.screen = Screen::ScanLists(super::scanlists::ScanLists { cur: Default::default(), ..s });
                    }
                }
                Ask::ClearRecent => {
                    app.set.hf.recent = [0; super::hf::RECENT];
                    app.toast_t(b"Recent list", txt!("cleared"));
                    app.back();
                    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
                    if let Screen::Recall(_) = app.screen {
                        app.screen = Screen::Recall(super::recall::Recall { cur: Default::default() });
                    }
                }
                // TSRCH-16 (the tone hint), as tone search asks (TSRCH-4): TX too, loaded on a channel.
                Ask::ToneTx(t) => {
                    let a = app.active;
                    super::probe::set_tone(app, a, t, true);
                    super::probe::applied(app, a, b"RX and TX tone set");
                }
                // VFO-23, KEY-23: home, then the copy and its toast.
                Ask::CopyToVfo => {
                    app.back();
                    super::home::copy_to_vfo(app);
                }
                // CAL-20: the store checks the sector and records it; About shows the outcome (Valid or Invalid).
                Ask::AcceptCal => {
                    app.back();
                    if store.data().request(Op::AcceptCal) {
                        app.show_toast(b"Calibration", b"checking", false);
                    }
                }
            },
            (Key::Exit, Press::Short) if matches!(self.ask, Ask::ToneTx(_)) => {
                super::probe::applied(app, app.active, b"RX tone set");
            }
            // TSRCH-16, TSRCH-9: on a channel # saves the RX tone just set into its record.
            (Key::Hash, Press::Short) if matches!(self.ask, Ask::ToneTx(_)) && app.slot(app.active).on_channel() => {
                app.save_channel(app.active, None);
                app.back();
                app.toast_t(b"Tone saved", txt!("in the channel"));
            }
            (Key::Exit, Press::Short) if self.ask == (Ask::Reset { armed: true }) => {
                app.screen = Screen::Confirm(Confirm { ask: Ask::Reset { armed: false }, since: 0, ..self })
            }
            (Key::Exit, Press::Short) => app.back(),
            _ => {}
        }
    }

    /// The armed reset counts # held from its key down, not from the long press.
    fn raw(self, app: &mut App, key: Option<Key>, _: Option<u8>, down: bool) {
        if self.ask == (Ask::Reset { armed: true }) && key == Some(Key::Hash) {
            app.screen = Screen::Confirm(Confirm { since: if down { app.now.max(1) } else { 0 }, ..self });
        }
    }

    fn tick(self, app: &mut App, _: &ferrite_core::msg::LiveAll) {
        if self.since != 0 && app.now.wrapping_sub(self.since) >= RESET_HOLD_MS {
            app.screen = Screen::Confirm(Confirm { since: 0, ..self });
            app.want_reset = true; // done in App::tick, which has the store
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if matches!(self.ask, Ask::ToneTx(_)) {
            return if app.slot(app.active).on_channel() {
                hints!("OK" "TX too", "#" "Save", "BACK" "RX only")
            } else {
                hints!("OK" "TX too", "BACK" "RX only")
            };
        }
        match words(self.ask).3 {
            "Reset" if self.ask == (Ask::Reset { armed: true }) => hints!("Hold #" "Reset", "BACK" "Cancel"),
            "Reset" => hints!("OK" "Next", "BACK" "Cancel"),
            "Set" => hints!("OK" "Set", "BACK" "Cancel"),
            "Copy" => hints!("OK" "Copy", "BACK" "Cancel"),
            _ => hints!("OK" "Delete", "BACK" "Cancel"),
        }
    }
}

/// The reset (BOOT-14): every setting and the PIN, the slots to VFO, and everything the stores keep
/// ([`Op::Wipe`]); calibration and the SSB patch are never touched. Setup runs again, as on a new radio.
pub(crate) fn reset_all(app: &mut App, store: &impl ChannelStore) {
    reset_settings(app);
    app.set.setup_done = false;
    if !store.data().request(Op::Wipe) {
        app.write(ChanWrite::EraseAll); // a store without a data owner yet: its channels at least
    }
    for s in app.slots.iter_mut() {
        (s.ch, s.vfo_mode, s.zone, s.pos) = (None, true, 0, 0);
    }
    for s in 0..SLOTS as u8 {
        app.send_slot(s);
    }
    (app.inbox, app.log_unread, app.alert, app.pages_unread) = (0, 0, 0, 0);
    app.card_done(b"", None);
    app.reset_aprs();
    app.first_boot();
    app.show_toast(b"Reset done", b"", false);
}

/// Every setting back to its default, the PIN with them (PIN-4); channels, calibration and the SSB patch are
/// not touched here (PIN-8).
pub(crate) fn reset_settings(app: &mut App) {
    *app.set = crate::settings::Settings { setup_done: app.set.setup_done, ..crate::settings::Settings::DEFAULT };
    (app.watch, app.watch_on) = (1, 1);
    app.bsave = crate::BSAVE_DEFAULT;
    app.recent = [None; 3];
    app.undo = None;
    app.unlock();
    for s in app.slots.iter_mut() {
        let n = Slot::new(s.vfo);
        (s.cfg, s.mem) = (n.cfg, n.mem);
    }
    for s in 0..SLOTS as u8 {
        app.send_slot(s);
    }
    app.out.push(RadioCmd::Watch(app.watch_mask()));
    app.send_radio_settings();
    app.out.push(RadioCmd::BatterySave(crate::level(app.bsave)));
}
