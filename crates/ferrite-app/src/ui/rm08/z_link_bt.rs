//! The RM-08's Bluetooth device pages (MENU 0 3 9 2 and 0 3 9 3), drawn as its menus are: the scrolling list, the
//! help beside it. Nothing here reaches the transmitter: a page asks the Bluetooth task (`App::bt_ask`) and reads
//! what it says ([`crate::z_bluetooth::BtUi`]).

use super::*;
use crate::screens::land::{nm, val, M_ROWS};
use crate::z_bluetooth::{colons, forget, saved};
use ferrite_core::rm08bt::Req;

/// MENU 0 3 9 2: a search starts as the page opens.
pub(crate) fn open_search(app: &mut App) -> Link {
    app.bt_ask(Req::Search, b"Searching");
    Link::new(LinkPage::BtSearch)
}

fn rows(app: &App, page: LinkPage) -> usize {
    match page {
        LinkPage::BtSearch => app.bt.found().len(),
        _ => saved(app.settings()).1,
    }
}

fn set_row(l: Link, app: &mut App, row: u8) {
    app.screen = crate::Screen::Link(Link { row, ..l });
}

pub(crate) fn key(l: Link, app: &mut App, e: KeyEvent) {
    use Press::*;
    let n = rows(app, l.page) as u8;
    match (l.page, e.key, e.press) {
        (_, Key::Up, Short | Repeat) if n > 0 => set_row(l, app, (l.row + n - 1) % n),
        (_, Key::Down, Short | Repeat) if n > 0 => set_row(l, app, (l.row + 1) % n),
        (LinkPage::BtSearch, Key::Hash, Short) => app.bt_ask(Req::Search, b"Searching"),
        (LinkPage::BtSearch, Key::Menu, Short) if l.row < n => app.bt_ask(Req::Connect(l.row), b"Connecting"),
        (LinkPage::BtDevices(true), Key::Menu, Short) if l.row < n => {
            forget(app.settings_mut(), l.row as usize);
            set_row(Link { page: LinkPage::BtDevices(false), ..l }, app, l.row.min(n.saturating_sub(2)));
            app.show_toast(b"Bluetooth", b"Forgotten", false);
        }
        (LinkPage::BtDevices(false), Key::Menu, Short) if l.row < n => {
            let a = saved(app.settings()).0[l.row as usize];
            app.bt_ask(Req::ConnectAddr(a), b"Connecting");
        }
        _ => {}
    }
}

/// The knob: on the search page it moves; on the saved devices it picks Connect or Forget.
pub(crate) fn knob(l: Link, app: &mut App, d: i32) {
    let n = rows(app, l.page) as i32;
    match l.page {
        LinkPage::BtDevices(f) if n > 0 => {
            if d % 2 != 0 {
                app.screen = crate::Screen::Link(Link { page: LinkPage::BtDevices(!f), ..l });
            }
        }
        LinkPage::BtSearch if n > 0 => set_row(l, app, (l.row as i32 + d).rem_euclid(n) as u8),
        _ => {}
    }
}

pub(crate) fn render(l: Link, app: &mut App, lcd: &mut impl Panel) {
    let n = rows(app, l.page);
    let bt = app.bt;
    let (saved, _) = saved(app.settings());
    app.new_page(lcd, Mix::new().h(&matches!(l.page, LinkPage::BtSearch)).get());
    let gone = app.menu_list(lcd, w::SBAR_H, M_ROWS, n, l.row as usize, |_, i| {
        let mut v = Buf::<24>::new();
        let name = match l.page {
            LinkPage::BtSearch => {
                let d = &bt.found()[i];
                if bt.st.peer == Some(d.addr) {
                    v.set(b"Connected");
                } else {
                    colons(&d.addr, &mut v);
                    if d.name_n > 0 {
                        // beside a name, the address's end: what tells two of a kind apart (whole, it was cut)
                        v = Buf::from(&v.as_bytes()[9..]);
                    }
                }
                nm(if d.name_n > 0 { d.name() } else { b"(no name)" })
            }
            LinkPage::BtDevices(forget) => {
                let a = &saved[i];
                let mut b = Buf::<24>::new();
                colons(a, &mut b);
                let shown = bt.name_of(a).map_or(nm(b.as_bytes()), nm);
                if i == l.row as usize {
                    v.set(if forget { b"Forget" } else { b"Connect" });
                } else if bt.st.peer == Some(*a) {
                    v.set(b"Connected");
                }
                shown
            }
            _ => nm(b""),
        };
        (Some(i as u8 + 1), name, val(v.as_bytes()), false, false)
    });
    let st = &bt.st;
    let note: &[u8] = match (l.page, st.phase) {
        (_, ferrite_core::rm08bt::Phase::Off) => b"Bluetooth off",
        (_, ferrite_core::rm08bt::Phase::Ready) => match l.page {
            LinkPage::BtSearch if st.searching => b"Searching",
            LinkPage::BtSearch if n == 0 => b"None found",
            LinkPage::BtSearch => b"Push: connect",
            _ if n == 0 => b"None yet",
            _ => b"Knob: action",
        },
        _ => b"Not answering",
    };
    let path: &[u8] = if matches!(l.page, LinkPage::BtSearch) { b"MENU 0 3 9 2" } else { b"MENU 0 3 9 3" };
    app.menu_help_text(lcd, w::SBAR_H, note, path, gone.as_bytes());
}
