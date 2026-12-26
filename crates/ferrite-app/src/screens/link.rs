//! Bluetooth and the link (manual chapter 29): link status (D17, MENU 0 9 2 2; LINK-17) and a write session's
//! progress (D21; LINK-9). The Link task opens the progress with [`App::open`] (`Dest::WriteProgress`) and reads
//! BACK from [`App::take_link_answer`]. Access is the cable, or Bluetooth with the radio's PIN while one is set
//! (LINK-7, LINK-30): no approval prompt and no approved-devices list (decision 104).

use super::shared::*;
use super::table::{Ctx, Table, Val};
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkPage {
    Status,
    Progress,
    /// The RM-08's Bluetooth search (MENU 0 3 9 2).
    #[cfg(feature = "bt-audio")]
    BtSearch,
    /// The RM-08's saved Bluetooth devices (MENU 0 3 9 3); true: Push forgets the device instead of connecting.
    #[cfg(feature = "bt-audio")]
    BtDevices(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub page: LinkPage,
    pub row: u8,
}

/// The user's answer on the progress screen, for the Link task (LINK-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkAnswer {
    Cancelled,
}

const ROWS: [(&str, Val<()>); 4] = [
    // The RM-08's module (its Bluetooth task): off, starting, on, audio connected, or not answering.
    #[cfg(feature = "bt-audio")]
    ("Bluetooth", |Ctx { app: a, dev: d, .. }, b| {
        if d.bt {
            b.set(if a.bt.st.audio { b"Audio connected" } else { b"Connected" });
            return BLUE;
        }
        b.set(d.bt08.word());
        TEXT
    }),
    #[cfg(not(feature = "bt-audio"))]
    ("Bluetooth", |Ctx { app: a, dev: d, .. }, b| {
        if d.bt {
            b.set(b"Connected");
            BLUE
        } else {
            b.set(if a.set.bt { b"On, waiting".as_slice() } else { b"Off" });
            TEXT
        }
    }),
    ("Cable", |Ctx { dev: d, .. }, b| {
        if !d.link.cable {
            b.set(b"Not connected");
            return SUB;
        }
        b.set(b"Connected"); // always trusted (LINK-7)
        BLUE
    }),
    ("Writes", |Ctx { dev: d, .. }, b| {
        match d.link.write_pct {
            Some(p) => {
                let _ = uwrite!(b, "Writing, {} %", p);
            }
            None => b.set(b"Idle"),
        }
        TEXT
    }),
    // LINK-30: Bluetooth asks for the radio's PIN while the PIN lock is on.
    ("BT access", |Ctx { app: a, .. }, b| {
        b.set(if a.pin_required() { b"PIN".as_slice() } else { b"Open" });
        TEXT
    }),
];

pub(crate) const STATUS: Table<()> = Table { rows: &ROWS, go: &[], y: 22 + w::TOP_DY as i16, h: 20, style: w::KV_STATUS };

impl Link {
    pub fn new(page: LinkPage) -> Self {
        Link { page, row: 0 }
    }
}

impl View for Link {
    fn name(self) -> &'static str {
        match self.page {
            LinkPage::Status => "Link status",
            LinkPage::Progress => "Writing",
            #[cfg(feature = "bt-audio")]
            LinkPage::BtSearch => "Search devices",
            #[cfg(feature = "bt-audio")]
            LinkPage::BtDevices(_) => "Devices",
        }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(match self.page {
            LinkPage::Status => b"Link".as_slice(),
            LinkPage::Progress => b"Writing",
            #[cfg(feature = "bt-audio")]
            LinkPage::BtSearch => b"Search",
            #[cfg(feature = "bt-audio")]
            LinkPage::BtDevices(_) => b"Devices",
        });
    }

    fn modal(self) -> bool {
        self.page == LinkPage::Progress // LINK-9: keys ignored but BACK
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        match (self.page, e.key, e.press) {
            (LinkPage::Progress, Key::Exit, Short | Long) => {
                app.link_answer = Some(LinkAnswer::Cancelled);
                app.back();
                app.show_toast(b"Write cancelled", b"", false);
            }
            (LinkPage::Progress, ..) => {}
            (_, Key::Exit, Short) => app.back(),
            #[cfg(feature = "bt-audio")]
            (LinkPage::BtSearch | LinkPage::BtDevices(_), ..) => bt::key(self, app, e),
            _ => {}
        }
    }

    #[cfg(feature = "bt-audio")]
    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        bt::knob(self, app, d);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down && self.page != LinkPage::Progress {
            super::nav::transmit(app);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let dev = cx.dev;
        // (a write that starts while the link's status is up: its rows stayed around the progress page)
        app.page(lcd, self.page == LinkPage::Progress);
        match self.page {
            LinkPage::Status => {
                app.table(lcd, &STATUS, cx.live, dev, &(), None);
                let (y, h) = crate::screens::geometry::link::HELP;
                app.help_txt(lcd, y, h, txt!("Ferrite Console connects by cable or Bluetooth."), b"");
            }
            LinkPage::Progress => {
                let pct = dev.link.write_pct.unwrap_or(100);
                app.message(lcd, b"Writing", b"from Ferrite Console", by_radio!(b"Keys are ignored while Console writes. BACK cancels.", rm08 = b"Keys are ignored while Console writes. EXIT cancels."), TEXT);
                if app.dirty(R_NOTE, Mix::new().h(&pct).get()) {
                    let mut t = Buf::<8>::new();
                    let _ = uwrite!(t, "{} %", pct);
                    let y = (w::HINT_Y - 30).min(210); // a short screen: up, so the percentage clears the hint bar
                    w::progress(lcd, W / 2 - 90, y, 180, 6, pct, BLUE);
                    w::field(lcd, 10, W - 20, y + 12, y + 30, y + 26, t.as_bytes(), &w::st(&ferrite_ui::fonts::BODY_B, TEXT, BG, Align::Center));
                }
            }
            #[cfg(feature = "bt-audio")]
            LinkPage::BtSearch | LinkPage::BtDevices(_) => bt::render(self, app, lcd),
        }
    }

    fn hints(self, _: &App) -> Hints {
        match self.page {
            LinkPage::Progress => hints!("BACK" "Cancel"),
            LinkPage::Status => hints!("BACK" "Back"),
            #[cfg(feature = "bt-audio")]
            LinkPage::BtSearch => hints!("Push" "Connect", "#" "Again", "EXIT" "Back"),
            #[cfg(feature = "bt-audio")]
            LinkPage::BtDevices(_) => hints!("Knob" "Action", "Push" "Do it", "EXIT" "Back"),
        }
    }
}

/// The RM-08's Bluetooth device pages (MENU 0 3 9 2 and 0 3 9 3), drawn as its menus are: the scrolling list, the
/// help beside it. Nothing here reaches the transmitter: a page asks the Bluetooth task (`App::bt_ask`) and reads
/// what it says ([`crate::z_bluetooth::BtUi`]).
#[cfg(feature = "bt-audio")]
#[path = "../ui/rm08/z_link_bt.rs"]
mod bt;

/// MENU 0 3 9 2's screen: a search starts as it opens.
#[cfg(feature = "bt-audio")]
pub(crate) fn bt_search(app: &mut App) -> crate::Screen {
    crate::Screen::Link(bt::open_search(app))
}
