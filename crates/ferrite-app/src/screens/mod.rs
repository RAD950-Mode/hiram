//! # Screens
//!
//! One module per screen (or family of screens), plugged into the App through this registry. A screen is a
//! small `Copy` state struct (its cursor, its page; reset each time it opens) that implements [`View`]: what
//! its keys, the knob and PTT do, how it times out, how it draws, and what its hint bar says. Everything the
//! screens share lives on the [`App`] (slots, toast, undo, commands), in [`crate::settings`] (radio-wide
//! settings, outside the App) and in [`shared`] (region dirty-tracking, pages, status bar, hint bar, list rows,
//! the edit grid, help box), with [`lists`] (group C's list pages), [`forms`] (group A's fields and pickers),
//! [`parts`] (group B's meters and strips) and [`table`] (label + value pages as data) for families of screens.
//!
//! One key is MENU and OK: on every screen a short press is OK (the screen's main action) and holding it opens
//! that screen's options (MENU-25); home is the exception the manual makes (MENU: quick settings, hold:
//! advanced).
//!
//! ## Adding a screen
//!
//! 1. A new file `screens/<name>.rs`: `pub struct Name { .. }` deriving `Clone, Copy, Debug, PartialEq, Eq,
//!    Hash`, and `impl View for Name`. Only `name`, `key`, `render` and `hints` are required; copy
//!    [`coming`] or [`status`] as a start.
//! 2. Here, three lines: `pub mod name;`, a variant `Name(name::Name)` in [`Screen`], and the matching line in
//!    `each!`.
//! 3. In [`nav`]: its [`nav::Dest`] arm in [`nav::enter`] (the placeholder used until then), so every way in
//!    (hold-digit shortcuts, MENU 0 paths, PTT, digits, OK on a row) opens the real screen.
//!
//! A screen changes screens by assigning `app.screen` (moving within itself, or to a screen it knows), by
//! [`App::open`] (anything in the manual, remembered for BACK), or by `app.back()` / `app.go_home()`.
//! Screens own regions `shared::R_*` while they are up; the content area is cleared and every region forgotten
//! when the screen's variant changes.
//!
//! RAM: the [`Screen`] enum is as large as its largest state, and it is held in the App and in the BACK stack
//! (five copies), so keep screen state to a few bytes (8 is the aim; the forms that hold a draft, Save and
//! Tones, are 12-16 for now). Lists read their items on demand (channels from the
//! store, settings from tables), never a copy.

/// DISP-25: `$body` (drawing on `$lcd`) straight onto the panel; or, when `$clear` (a box whose layout changed), off
/// the screen in bands over the box, so its old content goes to the new without a blank between.
macro_rules! redraw_box {
    // Literal `false`: draw directly on `$lcd` without constructing a pass-through `Band` wrapper + closure.
    (false, $lcd:ident, ($x:expr, $y:expr, $w:expr, $h:expr, $bg:expr), $body:block) => {{
        let _ = ($x, $y, $w, $h, $bg);
        $body
    }};
    // The body is compiled once, as one closure on a `Band`: straight to the panel when not clearing (size review #9).
    ($clear:expr, $lcd:ident, ($x:expr, $y:expr, $w:expr, $h:expr, $bg:expr), $body:block) => {{
        let mut draw = |$lcd: &mut ferrite_ui::canvas::Band| $body;
        if $clear {
            ferrite_ui::canvas::banded($lcd, $x, $y, $w, $h, $bg, &mut draw);
        } else {
            draw(&mut ferrite_ui::canvas::direct($lcd));
        }
    }};
}

pub mod activity;
pub mod advanced;
pub mod alert;
pub mod aprs;
pub mod contacts;
pub mod browse;
pub mod chedit;
#[cfg(not(target_os = "none"))]
pub mod coming;
pub mod confirm;
pub mod dtmf;
pub mod edit;
pub mod entry;
pub mod fm;
pub(crate) mod forms;
pub mod gps;
pub mod groups;
#[cfg(feature = "flavour-hiram")]
pub mod hiram_sat;
pub(crate) mod held;
pub mod help;
pub mod hf;
pub mod home;
/// A screen's drawing for this build's UI: `layout!("home");` in `screens/home/mod.rs` builds its `layout` module from
/// the UI's own file or its fallback's (build.rs, FALLBACK; UI-LAYERS.md).
macro_rules! layout {
    ($screen:literal) => {
        include!(concat!(env!("OUT_DIR"), "/layouts/", $screen, ".rs"));
    };
}
pub(crate) use layout;

// Each UI's numbers for the screens whose drawing differs only in them: `geometry::<screen>::NAME`
// (ui/<ui>/geometry.rs, picked by build.rs; ui/UI-LAYERS.md).
include!(concat!(env!("OUT_DIR"), "/layouts/geometry.rs"));

/// Two strings the same, in a constant (the layouts' check that ferrite-app and ferrite-ui build the same UI).
pub(crate) const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

// The landscape screen's list helpers: the RM-08's (ui/rm08/land.rs), reached only by its drawing, built only for it.
#[cfg(ui = "rm08")]
#[path = "../ui/rm08/land.rs"]
mod land;
// Ferrite XL's helpers its drawing shares (ui/rt950xl/xl.rs): the slot line and the like, built only for it.
#[cfg(ui = "rt950xl")]
#[path = "../ui/rt950xl/xl.rs"]
mod xl;
pub mod info;
pub mod keytest;
pub mod layouts;
pub mod link;
pub(crate) mod lists;
pub mod log;
pub mod lowpower;
pub mod map;
pub mod msgcard;
pub(crate) mod chat;
pub mod msgs;
pub mod nav;
pub mod opts;
pub mod posentry;
pub mod parts;
pub mod permit;
pub mod pin;
pub mod probe;
pub mod qgrid;
pub mod qmenu;
pub mod quick;
pub mod recall;
pub mod save;
pub mod samecodes;
pub mod autoreply;
pub mod smartbeacon;
pub mod sat;
#[cfg(feature = "flavour-hiram")]
pub mod rad950;
#[cfg(feature = "flavour-hiram")]
pub mod rtcw;
#[cfg(feature = "flavour-hiram")]
pub mod rtssb;
#[cfg(feature = "flavour-hiram")]
pub mod hiram;
#[cfg(feature = "flavour-hiram")]
pub mod contest;
#[cfg(feature = "hiram-exp")]
pub mod lab;
pub mod acars;
#[cfg(feature = "hiram-exp")]
pub mod rfi;
#[cfg(feature = "flavour-hiram")]
pub mod phased;
pub mod scan;
pub mod scanlists;
pub mod scope;
pub mod setup;
#[doc(hidden)]
pub mod hintplan;
pub(crate) mod shared;
pub mod shortcut;
pub mod squelch;
pub mod status;
pub(crate) mod table;
pub mod text;
pub mod sstv;
pub mod fox;
pub mod tones;
pub mod transmit;
pub mod value;
pub mod xb;
pub mod zones;

#[cfg(test)]
mod cov;

use crate::chan::ChannelStore;
use crate::keys::KeyEvent;
use crate::App;
use ferrite_core::msg::{Device, LiveAll, SLOTS};
use ferrite_ui::gfx::{Gfx as _, BG};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
pub use shared::{Cx, HintList, Hints};

/// SAFE-14's popup head: home keeps drawing under it (it lasts as long as PTT is held).
pub(crate) const STUCK_HEAD: &[u8] = b"PTT stuck";

/// Which screen is up, with its state. One variant per screen module.
/// No `PartialEq` outside the tests (ferrite#470: the derived one was built twice, about 3 KB, for a handful of
/// comparisons): compare a variant with `matches!`.
/// `repr(u8)` fixes the layout: the variant's byte, then the state at its own alignment ([`state`] reads it there).
#[derive(Clone, Copy, Debug)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[repr(u8)]
pub enum Screen {
    /// Home (chapter 6): stateless, so a plain variant.
    Home,
    Edit(edit::Edit),
    Quick(quick::Quick),
    /// MENU-34: the APRS slot's quick page (hold ABC).
    QGrid(qgrid::QGrid),
    Advanced(advanced::Advanced),
    Status(status::Status),
    Entry(entry::Entry),
    ChEdit(chedit::ChEdit),
    Value(value::Value),
    Tones(tones::Tones),
    Text(text::Text),
    Save(save::Save),
    Confirm(confirm::Confirm),
    Shortcut(shortcut::Shortcut),
    // Group B, radio activity.
    Transmit(transmit::Transmit),
    TxRefused(transmit::TxRefused),
    Emergency(transmit::Emergency),
    Scan(scan::Scan),
    Scope(scope::Scope),
    Probe(probe::Probe),
    Crossband(xb::Crossband),
    Squelch(squelch::Squelch),
    Group(groups::Group),
    Setup(setup::Setup),
    ExtendTx(setup::ExtendTx),
    Pin(pin::Pin),
    Info(info::Info),
    KeyTest(keytest::KeyTest),
    Link(link::Link),
    Hf(hf::Hf),
    Alert(alert::Alert),
    /// APRS-6.6: the message card over home.
    MsgCard(msgcard::MsgCard),
    /// A screen not built yet: its name and "coming" (any [`nav::Dest`] without its own screen). Host builds only:
    /// every destination has a screen now, and on the radio its code could never run (2.7 KB of flash, with the chapters and IDs it names).
    #[cfg(not(target_os = "none"))]
    Coming(coming::Coming),
    // Group C: lists and data
    Log(log::Log),
    Options(opts::Options),
    Aprs(aprs::Aprs),
    AprsSent(aprs::Sent),
    AprsTraffic(aprs::Traffic),
    /// APRS-60: the map, stations and channels around you.
    Map(map::Map),
    Msgs(msgs::Msgs),
    Compose(msgs::Compose),
    QuickMsgs(msgs::QuickMsgs),
    Contacts(contacts::Contacts),
    Gps(gps::Gps),
    Browse(browse::Browse),
    Zones(zones::Zones),
    ScanLists(scanlists::ScanLists),
    Recall(recall::Recall),
    PosEntry(posentry::PosEntry),
    SameCodes(samecodes::SameCodes),
    AutoReply(autoreply::AutoReply),
    /// APRS-24.2: SmartBeaconing (MENU 0 5 6 6).
    SmartBeacon(smartbeacon::SmartBeacon),
    Dtmf(dtmf::DtmfPad),
    /// TONE-21: talk permit (MENU 0 7 5 7).
    Permit(permit::Permit),
    /// Satellite mode (chapter 28a): the pass list, pass page and pointing page.
    Sat(sat::SatScr),
    /// SSTV pictures (chapter 27a).
    Sstv(sstv::Sstv),
    /// ACARS messages (chapter 27b, on trial).
    Acars(acars::Acars),
    /// RAD950 HF weak-signal mode (MENU 0 3 9).
    #[cfg(feature = "flavour-hiram")]
    Rad950(rad950::Rad950Scr),
    /// RTCW ("Radtel CW") HF CW transceiver mode (MENU 0 3 10).
    #[cfg(feature = "flavour-hiram")]
    Rtcw(rtcw::RtcwScr),
    /// HF/VHF RFI Hunter mode (MENU 0 3 10, `hiram-exp` variant).
    #[cfg(feature = "hiram-exp")]
    Rfi(rfi::RfiScr),
    /// Phased-Array Receiver Node mode (MENU 0 3 11).
    #[cfg(feature = "flavour-hiram")]
    Phased(phased::PhasedScr),
    /// RTSSB ("Radtel SSB") HF/VHF/UHF SSB transceiver mode (MENU 0 3 12).
    #[cfg(feature = "flavour-hiram")]
    Rtssb(rtssb::RtssbScr),
    /// Hiram Hub single-screen startup launcher (MENU 0 3 13).
    #[cfg(feature = "flavour-hiram")]
    HiramHub(hiram::HiramHubScr),
    /// Standalone Contest Mode (Picker + 3-row Caller Queue & One-Thumb ESM Operating Desk).
    #[cfg(feature = "flavour-hiram")]
    Contest(contest::ContestScr),
    /// Hiram Lab v1 dual-BK4829 internal RF laboratory (`hiram-exp` variant).
    #[cfg(feature = "hiram-exp")]
    HiramLab(lab::HiramLabScr),
    /// HIRAM-SAT orbital payload mode (A/B/C on Hub / MENU 0 3 0).
    #[cfg(feature = "flavour-hiram")]
    HiramSat(hiram_sat::HiramSatScr),
    /// Fox hunt (MENU 0 4 7): the active slot's signal level, big, with its peak and history.
    Fox(fox::Fox),
}

/// Runs `$e` with `$s` bound to the screen's state: the one place that lists every variant.
macro_rules! each {
    ($screen:expr, $s:ident => $e:expr) => {
        match $screen {
            Screen::Home => {
                let $s = home::Home;
                $e
            }
            Screen::Edit($s) => $e,
            Screen::Quick($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::QGrid($s) => $e,
            Screen::Advanced($s) => $e,
            Screen::Status($s) => $e,
            Screen::Entry($s) => $e,
            Screen::ChEdit($s) => $e,
            Screen::Value($s) => $e,
            Screen::Tones($s) => $e,
            Screen::Text($s) => $e,
            Screen::Save($s) => $e,
            Screen::Confirm($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Shortcut($s) => $e,
            Screen::Transmit($s) => $e,
            Screen::TxRefused($s) => $e,
            Screen::Emergency($s) => $e,
            Screen::Scan($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Scope($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Probe($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Crossband($s) => $e,
            Screen::Squelch($s) => $e,
            Screen::Group($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Setup($s) => $e,
            Screen::ExtendTx($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Pin($s) => $e,
            Screen::Info($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::KeyTest($s) => $e,
            Screen::Link($s) => $e,
            Screen::Hf($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Alert($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::MsgCard($s) => $e,
            #[cfg(not(target_os = "none"))]
            Screen::Coming($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Log($s) => $e,
            Screen::Options($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::Aprs($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::AprsSent($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::AprsTraffic($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::Map($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::Msgs($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::Compose($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::QuickMsgs($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::Contacts($s) => $e,
            Screen::Gps($s) => $e,
            Screen::Browse($s) => $e,
            Screen::Zones($s) => $e,
            Screen::ScanLists($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Recall($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::PosEntry($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::SameCodes($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::AutoReply($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "hiram-exp")))]
            Screen::SmartBeacon($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Dtmf($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Permit($s) => $e,
            Screen::Sat($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Sstv($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Acars($s) => $e,
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            Screen::Fox($s) => $e,
            #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
            Screen::Probe(_)
            | Screen::Pin(_)
            | Screen::KeyTest(_)
            | Screen::Permit(_)
            | Screen::Log(_)
            | Screen::Sstv(_)
            | Screen::Acars(_)
            | Screen::Crossband(_)
            | Screen::SameCodes(_)
            | Screen::Scope(_)
            | Screen::Alert(_)
            | Screen::Dtmf(_)
            | Screen::Fox(_)
            | Screen::Setup(_)
            | Screen::Shortcut(_)
            | Screen::Recall(_)
            | Screen::PosEntry(_) => {
                let $s = home::Home;
                $e
            }
            #[cfg(all(target_os = "none", feature = "hiram-exp"))]
            Screen::QGrid(_)
            | Screen::MsgCard(_)
            | Screen::Aprs(_)
            | Screen::AprsSent(_)
            | Screen::AprsTraffic(_)
            | Screen::Map(_)
            | Screen::Msgs(_)
            | Screen::Compose(_)
            | Screen::QuickMsgs(_)
            | Screen::AutoReply(_)
            | Screen::Contacts(_)
            | Screen::SmartBeacon(_) => {
                let $s = home::Home;
                $e
            }
            #[cfg(feature = "flavour-hiram")]
            Screen::Rad950($s) => $e,
            #[cfg(feature = "flavour-hiram")]
            Screen::Rtcw($s) => $e,
            #[cfg(all(feature = "hiram-exp", not(feature = "hiram-sat-flight")))]
            Screen::Rfi($s) => $e,
            #[cfg(all(feature = "flavour-hiram", not(feature = "hiram-sat-flight")))]
            Screen::Phased($s) => $e,
            #[cfg(feature = "flavour-hiram")]
            Screen::Rtssb($s) => $e,
            #[cfg(all(feature = "flavour-hiram", not(feature = "hiram-sat-flight")))]
            Screen::HiramHub($s) => $e,
            #[cfg(all(feature = "flavour-hiram", not(feature = "hiram-sat-flight")))]
            Screen::Contest($s) => $e,
            #[cfg(feature = "hiram-exp")]
            Screen::HiramLab($s) => $e,
            #[cfg(all(feature = "flavour-hiram", not(all(target_os = "none", feature = "flavour-hiram", not(feature = "hiram-sat-flight")))))]
            Screen::HiramSat($s) => $e,
            #[cfg(all(target_os = "none", feature = "flavour-hiram", not(feature = "hiram-sat-flight")))]
            Screen::HiramSat(_) => {
                let $s = home::Home;
                $e
            }
            #[cfg(feature = "hiram-sat-flight")]
            Screen::Rfi(_)
            | Screen::Phased(_)
            | Screen::HiramHub(_)
            | Screen::Contest(_) => {
                let $s = home::Home;
                $e
            }
        }
    };
}

/// What a screen does. Methods take the state by value (it is a few bytes) and the App; a screen that moves
/// its cursor writes its new state back to `app.screen`.
pub trait View: Copy {
    /// The screen's name: the simulator's title, and the status bar's unless [`View::title`] says otherwise.
    fn name(self) -> &'static str;

    /// Its mock-up in `docs/img/screens`, for the simulator's overlay (F3).
    fn mockup(self) -> Option<&'static str> {
        None
    }

    /// The status bar's screen name (SBAR-5): 8 characters or fewer; screens whose name is longer have a
    /// short one here or their own `title`.
    fn title(self, _app: &App, b: &mut Buf<10>) {
        b.set(short_title(self.name()).as_bytes());
    }

    /// Idle time after which it goes home: menus use the menu timeout (MENU-28); None stays.
    fn timeout(self) -> Option<u32> {
        None
    }

    /// False for a screen that draws its own top bar instead of the status bar (setup).
    fn bar(self) -> bool {
        true
    }

    /// True while nothing else may happen: hold BACK and hold # come to the screen as keys, and it never times
    /// out (the PIN at power on, power off, a link write).
    fn modal(self) -> bool {
        false
    }

    /// A key went down or up, before any press is decided; `code` is the matrix code when the firmware knows it
    /// ([`App::raw_key`]). Only the key test listens.
    fn raw(self, _app: &mut App, _key: Option<ferrite_core::keys::Key>, _code: Option<u8>, _down: bool) {}

    /// Hold MENU (MENU-25): open this screen's options (the shared options page, [`opts`], or the screen's own
    /// options page drawn the same way) and return true; false when it has none, and a toast says "No options
    /// here". Called by the App, so every screen answers hold MENU the same way.
    fn options(self, _app: &mut App) -> bool {
        false
    }

    /// Hold MENU is this screen's own key, and comes to [`View::key`]: home (advanced settings, MENU-2), the
    /// alert (the log), the key test (a key under test), PIN entry (OK however long it is held).
    fn own_hold_menu(self) -> bool {
        false
    }

    /// ◀▶ have a job of their own here (KEY-19); otherwise they are the knob, ◀ = -1, ▶ = +1.
    fn own_arrows(self) -> bool {
        false
    }

    /// SIDE1 has a job of its own here (home's squelch and clarifier shortcuts, HF mode, the squelch screen, the
    /// crossband repeater, the key test); otherwise it is the monitor key (SQL-9.3: [`App::monitor_key`]).
    fn own_side1(self) -> bool {
        false
    }

    /// A short, long or repeat press (after the App's own: hold BACK, hold #, the lock, hold MENU).
    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore);

    /// The knob, +1 per click clockwise.
    fn knob(self, _app: &mut App, _d: i32, _store: &impl ChannelStore) {}

    /// PTT down or up. By default, down transmits from home (KEY-7: from any screen, going home first); in HF mode,
    /// on a screen over it (the recent list, the Status page), on HF mode's frequency without going home (HF-23.2:
    /// home first left HF mode and keyed slot B on PTT B, the Discord report).
    fn ptt(self, app: &mut App, down: bool) {
        if down {
            if hf::in_hf(app) {
                return hf::transmit(app);
            }
            nav::transmit(app);
        }
    }

    /// Time passed; the Radio task's latest snapshot is in `live`.
    fn tick(self, _app: &mut App, _live: &LiveAll) {}

    /// Draws what changed (HOME-7): each region through `app.dirty(region, hash)`.
    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>);

    /// The hint bar (KEY-9), while no toast covers it.
    fn hints(self, app: &App) -> Hints;
}

/// KEY-19, KEY-24: the knob on a list moves its selection as ▲▼ do, a ▼ press per click clockwise (the next row),
/// a ▲ per click back, through the screen's own ▲▼ code. For the lists whose keys are ▲▼ alone.
#[inline(never)]
pub(crate) fn knob_rows(app: &mut App, d: i32, store: &impl ChannelStore) {
    let key = if d > 0 { ferrite_core::keys::Key::Down } else { ferrite_core::keys::Key::Up };
    for _ in 0..d.unsigned_abs().min(5) {
        let s = app.screen;
        s.key(app, KeyEvent { key, press: crate::keys::Press::Short }, store);
    }
}

/// The state of a screen known to be `V`'s, read where `repr(u8)` puts a variant's one field: after the variant's byte,
/// at its own alignment.
///
/// # Safety
/// `s` must be the variant that holds a `V` (or, for home, which has no state, any).
#[inline(always)]
unsafe fn state<V: View>(s: &Screen) -> V {
    const { assert!(align_of::<V>() + size_of::<V>() <= size_of::<Screen>()) };
    // SAFETY: the caller's; a `repr(u8)` enum's variants are laid out as `repr(C)` structs of the byte and the field.
    unsafe { (s as *const Screen).cast::<u8>().add(align_of::<V>()).cast::<V>().read() }
}

/// One screen's drawing, never inlined into [`Screen::render`]'s dispatch (SAFE-8.3).
///
/// # Safety
/// [`state`]'s: `s` holds a `V`.
#[inline(never)]
unsafe fn view_render<V: View, P: Panel, S: ChannelStore>(s: &Screen, app: &mut App, lcd: &mut P, cx: &Cx<S>) {
    // SAFETY: the caller's.
    unsafe { state::<V>(s) }.render(app, lcd, cx)
}

/// One screen's keys, in a frame of its own as [`view_render`]: inlined into one [`Screen::key`] they were a 38 KB
/// function, its registers spilled and its constants out of the short loads' reach.
///
/// # Safety
/// [`state`]'s: `s` holds a `V`.
#[inline(never)]
unsafe fn view_key<V: View, S: ChannelStore>(s: &Screen, app: &mut App, e: KeyEvent, store: &S) {
    // SAFETY: the caller's.
    unsafe { state::<V>(s) }.key(app, e, store)
}

/// [`view_render`], [`view_key`] and [`view_knob`] for the type of a screen's state: what [`Screen::render`], [`Screen::key`]
/// and [`Screen::knob`] pick by the variant, a table of addresses in flash (a call written out for each of the 56
/// screens was 21 bytes). The three are functions of their own: `tools/stackcheck.py` follows the table by their names.
#[inline(always)]
fn render_of<V: View, P: Panel, S: ChannelStore>(_: V) -> unsafe fn(&Screen, &mut App, &mut P, &Cx<S>) {
    view_render::<V, P, S>
}

#[inline(always)]
fn key_of<V: View, S: ChannelStore>(_: V) -> unsafe fn(&Screen, &mut App, KeyEvent, &S) {
    view_key::<V, S>
}

/// One screen's knob, as [`view_key`].
///
/// # Safety
/// [`state`]'s: `s` holds a `V`.
#[inline(never)]
unsafe fn view_knob<V: View, S: ChannelStore>(s: &Screen, app: &mut App, d: i32, store: &S) {
    // SAFETY: the caller's.
    unsafe { state::<V>(s) }.knob(app, d, store)
}

#[inline(always)]
fn knob_of<V: View, S: ChannelStore>(_: V) -> unsafe fn(&Screen, &mut App, i32, &S) {
    view_knob::<V, S>
}

impl Screen {
    #[inline(never)]
    pub fn name(self) -> &'static str {
        each!(self, s => s.name())
    }

    pub fn mockup(self) -> Option<&'static str> {
        each!(self, s => s.mockup())
    }

    pub(crate) fn title(self, app: &App, b: &mut Buf<10>) {
        each!(self, s => s.title(app, b))
    }

    pub(crate) fn timeout(self) -> Option<u32> {
        each!(self, s => s.timeout())
    }

    #[inline(never)]
    pub(crate) fn key<S: ChannelStore>(self, app: &mut App, e: KeyEvent, store: &S) {
        let f = each!(self, s => key_of::<_, S>(s));
        // SAFETY: `each!` gave the function of the variant's own state type.
        unsafe { f(&self, app, e, store) }
    }

    pub(crate) fn options(self, app: &mut App) -> bool {
        each!(self, s => s.options(app))
    }

    pub(crate) fn own_hold_menu(self) -> bool {
        each!(self, s => s.own_hold_menu())
    }

    pub(crate) fn own_arrows(self) -> bool {
        each!(self, s => s.own_arrows())
    }

    pub(crate) fn own_side1(self) -> bool {
        each!(self, s => s.own_side1())
    }

    pub(crate) fn bar(self) -> bool {
        each!(self, s => s.bar())
    }

    pub(crate) fn modal(self) -> bool {
        each!(self, s => s.modal())
    }

    pub(crate) fn raw(self, app: &mut App, key: Option<ferrite_core::keys::Key>, code: Option<u8>, down: bool) {
        each!(self, s => s.raw(app, key, code, down))
    }

    #[inline(never)]
    pub(crate) fn knob<S: ChannelStore>(self, app: &mut App, d: i32, store: &S) {
        let f = each!(self, s => knob_of::<_, S>(s));
        // SAFETY: `each!` gave the function of the variant's own state type.
        unsafe { f(&self, app, d, store) }
    }

    pub(crate) fn ptt(self, app: &mut App, down: bool) {
        each!(self, s => s.ptt(app, down))
    }

    pub(crate) fn tick(self, app: &mut App, live: &LiveAll) {
        each!(self, s => s.tick(app, live))
    }

    /// SAFE-8.3 (Hiram's finding, Dec 2026): each screen drawn in a frame of its own ([`view_render`]), this one only
    /// the dispatch. With the screens inlined here its frame was the largest screen's (1.5 KB, 1.8 KB in Ferrite XL),
    /// held under every screen's drawing, home's too: the UI task's deepest path.
    #[inline(never)]
    fn render<P: Panel, S: ChannelStore>(self, app: &mut App, lcd: &mut P, cx: &Cx<S>) {
        let f = each!(self, s => render_of::<_, P, S>(s));
        // SAFETY: `each!` gave the function of the variant's own state type.
        unsafe { f(&self, app, lcd, cx) }
    }

    /// The hint bar's pairs (KEY-9): the screen's packed set, or the list the few screens that build theirs make.
    pub(crate) fn hints(self, app: &App) -> HintList {
        match self {
            Screen::Home if app.lpm_home() => home::Home.hint_list(app), // (Low Power Mode's band fits them its own way)
            Screen::Home => home::Home.hint_list(app).fitted(),
            Screen::Entry(s) => s.hint_list(),
            Screen::Text(s) => s.hint_list(app),
            Screen::Compose(s) => s.hint_list(app),
            _ => each!(self, s => s.hints(app)).list(),
        }
    }
}

impl App {
    /// LINK-19.5: the screen's content drawn again, all of it, as a new screen draws it, into `lcd` (the readback's
    /// text listener); what the drawing keeps of what is on the panel ([`crate::Drawn`]) is put back after, so the
    /// panel's next render goes on as if this never ran. One copy: the screens draw through a [`ferrite_ui::canvas`]
    /// band, as on the panel.
    #[inline(never)]
    pub(crate) fn render_texts<S: ChannelStore>(&mut self, lcd: &mut dyn Panel, live: &LiveAll, dev: &Device, store: &S) {
        let before = self.drawn;
        self.drawn.hash = [0; shared::REGIONS];
        self.drawn.meter = [None; SLOTS];
        let cx = Cx { live, dev, store };
        let screen = self.screen;
        screen.render(self, &mut ferrite_ui::canvas::direct(lcd), &cx);
        self.drawn = before;
    }

    /// The status bar where it changed. SAFE-8.3: out of [`App::render_all`]'s frame, so the bar as drawn and as
    /// now (192 B each) aren't held under the screen's drawing, the UI task's deepest path (Dec 21, 2026).
    #[inline(never)]
    fn render_sbar(&mut self, lcd: &mut impl Panel, live: &LiveAll, dev: &Device) {
        if self.screen.bar() && !self.lpm_home() {
            let sb = self.status_bar(live, dev);
            if self.drawn.sbar != Some(sb) {
                sb.draw(lcd, self.drawn.sbar.as_ref());
                self.drawn.sbar = Some(sb);
            }
        } else {
            self.drawn.sbar = None; // the screen draws its own; the status bar comes back whole
        }
    }

    /// Draws what changed since the last call: the status bar, the screen, then the hint bar or a toast.
    #[inline(never)]
    pub fn render(&mut self, lcd: &mut impl Panel, live: &LiveAll, dev: &Device, store: &impl ChannelStore) {
        // LINK-19's readback counts the redraws that changed something (what was drawn, as the regions record it).
        // TX-12.6 (ferrite#549, a Discord report): keyed on the speaker mic, the screen is drawn once and then left
        // still until the unkey. The panel bus's traffic (the meter, mic level and timeout bar redrawing) was heard
        // as noise in the speaker mic's audio; the radio's own mic isn't affected.
        let spk = live.tx.keyed && live.tx.mic_src == ferrite_core::msg::MIC_SRC_SPK;
        if !spk {
            self.tx_still = false;
        } else if self.tx_still {
            return;
        }
        if self.picture_render(lcd, store) {
            return; // BOOT-20: the picture is up
        }
        held::follow(self, store); // what is drawn and what the next key acts on are the same item
        let before = (self.drawn.screen, self.drawn.sbar, self.drawn.hash, self.drawn.meter, self.toast.is_some());
        self.render_all(lcd, live, dev, store);
        self.tx_still = spk;
        if before != (self.drawn.screen, self.drawn.sbar, self.drawn.hash, self.drawn.meter, self.toast.is_some()) {
            self.frames = self.frames.wrapping_add(1);
            self.drawn_at = self.now;
            w::overlap_state(|f| write!(f, "{:?} | theme {} layout {} toast {} menu {}", self.screen, self.set.theme, self.set.layout, self.toast.map_or(0, |t| 1 + t.center as u8), self.qmenu.is_some() as u8));
            w::overlap_frame(|lcd| {
                // host tests: the same screen from blank, checked for one thing drawn over another
                let (drawn, qmenu, toast) = (self.drawn, self.qmenu, self.toast);
                self.redraw_all();
                self.render_all(&mut ferrite_ui::canvas::direct(lcd), live, dev, store);
                (self.drawn, self.qmenu, self.toast) = (drawn, qmenu, toast);
            });
        }
    }

    fn render_all(&mut self, lcd: &mut impl Panel, live: &LiveAll, dev: &Device, store: &impl ChannelStore) {
        if ferrite_ui::theme::get() != self.set.theme || ferrite_ui::theme::color() != self.set.theme_color {
            // 0 7 1 1 or 0 7 1 2 changed (or the settings were loaded): everything again, in the new colours.
            ferrite_ui::theme::set(self.set.theme);
            ferrite_ui::theme::set_color(self.set.theme_color);
            self.drawn.screen = None;
            self.drawn.sbar = None;
        }
        // Ferrite XL: a two-line toast went (or now fits one line): the screen under its upper line is drawn whole
        if ferrite_ui::fonts::TOAST_TALL
            && self.drawn.hash[shared::R_HINT] == shared::TALL_TOAST
            && !self.toast.is_some_and(|t| !t.center && w::toast_tall(t.head.as_bytes(), t.body.as_bytes(), t.icon))
        {
            self.drawn.screen = None;
        }
        let id = core::mem::discriminant(&self.screen);
        let cleared = self.drawn.screen != Some(id);
        if cleared {
            // DISP-29: the content area's background goes in with the screen's first drawing, where nothing else
            // paints (below)
            self.drawn.hash = [0; shared::REGIONS];
            self.drawn.table_end = 0;
            self.drawn.meter = [None; SLOTS];
            self.drawn.screen = Some(id);
            self.drawn.popup = 0; // a popup went with the content too
            qmenu::unseen(self); // the quick menu's box went with the content: drawn again whole over the screen
        }
        self.note_device(dev);
        if matches!(self.screen, Screen::Msgs(_)) {
            msgs::read_shown(self, store.data()); // APRS-61.3: before the bar, whose envelope counts what is unread
        }
        let t0 = ferrite_ui::prof::now();
        self.render_sbar(lcd, live, dev);
        ferrite_ui::prof::add(ferrite_ui::prof::SBAR, t0);
        let popup_gone = self.drawn.popup_gone;
        if popup_gone {
            self.drawn.popup = 0;
        }
        // (Not SAFE-14's "PTT stuck": it stays up while PTT is held, and home's RX and TX must keep showing.)
        // HOME-8: a shortcut's popup on home, already on the screen: home waits under it as under the quick menu
        // (it redrew under the popup every frame and the popup over it again, 24 KB each, Nov 9, 2026); the first
        // frame draws home first, so what the shortcut changed shows at once.
        let popup_frozen = !cleared
            && !popup_gone
            && matches!(self.screen, Screen::Home)
            && self.drawn.popup != 0
            && self.toast.is_some_and(|t| t.center && t.head.as_bytes() != STUCK_HEAD);
        if popup_gone && !cleared && matches!(self.screen, Screen::Home) && home::uncover(self, lcd, w::POPUP_BOX) {
            // HOME-8: the popup went from home's cards: only the cards under it are drawn again (DISP-25)
            self.drawn.popup_gone = false;
        } else if popup_gone && !cleared {
            // The popup went: clear its box and let every region draw again over it.
            let (x, y, w_, h) = w::POPUP_BOX;
            lcd.fill(x, y, w_, h, BG);
            self.drawn.hash = [0; shared::REGIONS];
            self.drawn.meter = [None; SLOTS];
            self.drawn.popup_gone = false;
        } else if popup_gone {
            self.drawn.popup_gone = false; // the whole area is new anyway
        }
        let cx = Cx { live, dev, store };
        if self.drawn.qmenu_gone {
            qmenu::repaint(self, lcd, &cx); // HOME-17: the box went: home again where it was, straight from the box
        }
        // HOME-17: while the quick menu's box is up the screen under it waits, so nothing draws through the box
        // (DISP-25); a cleared screen (or one under a popup that just went) is drawn whole first, the box over it.
        let t0 = ferrite_ui::prof::now();
        if cleared {
            // DISP-29: a new screen (or the panel woken) is drawn once, recorded, with the background only where its
            // content doesn't paint: clearing the area first sent most pixels twice. A screen too big to record (or
            // the bench's `lcd paint old`, TERM-40) clears and draws as before, from the state before the recording.
            let before = self.drawn;
            let screen = self.screen;
            let (x, y, h) = (0, w::SBAR_H, w::HINT_Y - w::SBAR_H);
            if !ferrite_ui::canvas::fresh(lcd, x, y, W, h, BG, &mut |b| screen.render(self, b, &cx)) {
                self.drawn = before;
                lcd.fill(x, y, W, h, BG);
                self.screen.render(self, &mut ferrite_ui::canvas::direct(lcd), &cx);
            }
        } else if popup_gone || !(qmenu::frozen(self) || popup_frozen) {
            // through a band that passes straight on, so each screen's drawing is compiled once (as `fresh`'s)
            self.screen.render(self, &mut ferrite_ui::canvas::direct(lcd), &cx);
            if self.drawn.cue.h == w::Cue::GONE {
                self.drawn.cue.h = 0;
                self.screen.render(self, &mut ferrite_ui::canvas::direct(lcd), &cx); // the rows the cue left
            }
        }
        ferrite_ui::prof::add(ferrite_ui::prof::SCREEN, t0);
        let t0 = ferrite_ui::prof::now();
        // home's layout may draw in the hint bar's place (the RM-08: C's strip); else the hints
        let strip = {
            let _own = w::hint_own();
            home::hint_strip(self, lcd, &cx)
        };
        if !strip {
            self.render_hint(lcd);
        }
        qmenu::draw(self, lcd);
        // A shortcut's popup sits over the screen: drawn after it every time, as the screen may have drawn under it.
        if let Some(t) = self.toast.filter(|t| t.center) {
            let h = shared::Mix::new().b(t.head.as_bytes()).b(t.body.as_bytes()).get() | 1;
            // on home: once, then only when its text changes (home waits under it); elsewhere every time, as the
            // screen may have drawn under it
            if !matches!(self.screen, Screen::Home) || self.drawn.popup != h || !popup_frozen {
                w::popup(lcd, t.head.as_bytes(), t.body.as_bytes());
            }
            self.drawn.popup = if matches!(self.screen, Screen::Home) { h } else { 0 };
        } else {
            self.drawn.popup = 0;
        }
        ferrite_ui::prof::add(ferrite_ui::prof::HINT, t0);
    }
}

#[cfg(test)]
impl App {
    /// Host tests (`tests::contrast`): the screen as it stands drawn whole in theme `theme` (the Colour theme in
    /// colour `color`) into `lcd`, then the app's drawing state put back, so its next render goes on from what it
    /// drew last, as if this never happened.
    pub(crate) fn render_in_theme(&mut self, theme: u8, color: u8, lcd: &mut impl Panel, live: &LiveAll, dev: &Device, store: &impl ChannelStore) {
        let keep = (self.drawn, self.frames, self.drawn_at, self.tx_still, self.set.theme, self.set.theme_color);
        let was = (ferrite_ui::theme::get(), ferrite_ui::theme::color());
        self.set.theme = theme;
        self.set.theme_color = color;
        self.redraw_all();
        self.drawn.popup_gone = false;
        self.drawn.qmenu_gone = false;
        self.render_all(lcd, live, dev, store);
        (self.drawn, self.frames, self.drawn_at, self.tx_still, self.set.theme, self.set.theme_color) = keep;
        ferrite_ui::theme::set(was.0);
        ferrite_ui::theme::set_color(was.1);
    }
}

/// A screen name of more than 8 characters, shortened for the status bar (SBAR-5); others as they are.
/// A menu item's name as the status bar's title: 10 characters, whole words only.
pub(crate) fn bar_title(s: &[u8]) -> &[u8] {
    if s.len() <= 10 {
        return s;
    }
    if s == b"Connections" {
        return b"Link"; // (one word, 11 letters)
    }
    let s = &s[..s[..11].iter().rposition(|&c| c == b' ').unwrap_or(10)];
    s.strip_suffix(b" and").unwrap_or(s) // ("Setup and" of "Setup and reset")
}

pub(crate) fn short_title(name: &str) -> &str {
    match name {
        "Extend TX" => "Extend",
        "Shortcut map" => "Shortcut",
        "HF recent" => "Recent",
        "Calibrate" => "Trims",
        "SSB patch" => "SSB",
        "Add device" => "Device",
        "Self-test" => "Checks",
        "Home keys" => "Keys", // HELP-3
        "Side keys" => "Side+PTT",
        "Menu numbers" => "Menu nos", // HELP-5
        n => n,
    }
}
