//! SAME location codes (A13; manual chapter 23, WX-10; MENU 0 4 5 2): up to 8 six-digit codes, FIPS in the
//! US and CLC in Canada. A warning shows when any of its areas is in the list; with none, every warning shows.
//! OK edits the selected place (digits type, OK keeps six digits, BACK deletes one, then cancels); * clears
//! it. US and Canada only: elsewhere the screen says so (and the menu item is hidden, WX-3).

use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::settings::SAME_CODES;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SameCodes {
    pub cur: u8,
    /// Editing the selected place: the digits typed so far (packed, 6 at most) and how many; `edit` false = the list.
    edit: bool,
    buf: [u8; 3],
    n: u8,
}

const DIGITS: u8 = 6;

impl SameCodes {
    pub fn new() -> Self {
        SameCodes { cur: 0, edit: false, buf: [0; 3], n: 0 }
    }

    fn digit(self, i: u8) -> u8 {
        self.buf[i as usize / 2] >> (4 * (i % 2)) & 15
    }

    fn value(self) -> u32 {
        (0..self.n).fold(0, |v, i| v * 10 + self.digit(i) as u32)
    }

    fn typed(mut self, d: u8) -> Self {
        let i = self.n as usize;
        self.buf[i / 2] = self.buf[i / 2] & !(15 << (4 * (i % 2))) | d << (4 * (i % 2));
        self.n += 1;
        self
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("samecodes");

impl View for SameCodes {
    fn name(self) -> &'static str {
        "Location codes"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Location"); // 8 or fewer (SBAR-5)
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    /// KEY-24: the knob moves through the codes as ▲▼ do (and nothing while a code is typed).
    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        super::knob_rows(app, d, store);
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        let mut s = self;
        if !app.set.wx_region() {
            if let (Key::Exit, Short) = (e.key, e.press) {
                app.back();
            }
            return;
        }
        let i = s.cur as usize % SAME_CODES;
        match (e.key, e.press, s.edit) {
            (Key::Up | Key::Down, Short | Repeat, false) => {
                let d = if e.key == Key::Up { SAME_CODES - 1 } else { 1 };
                s.cur = ((i + d) % SAME_CODES) as u8;
            }
            (Key::Menu, Short, false) => (s.edit, s.n) = (true, 0),
            (Key::Star, Short, false) if app.set.same_codes[i] != 0 => {
                app.set.same_codes[i] = 0;
                app.toast_t(b"Location code", txt!("cleared"));
            }
            (Key::Exit, Short, false) => return app.back(),
            (Key::Digit(d), Short, true) if s.n < DIGITS => s = s.typed(d),
            (Key::Menu, Short, true) if s.n == DIGITS && s.value() != 0 => {
                app.set.same_codes[i] = s.value();
                s.edit = false;
                let mut b = Buf::<16>::new();
                let _ = uwrite!(b, "{}", Zero(s.value(), 6));
                app.show_toast(b"Location code", b.as_bytes(), false);
            }
            (Key::Menu, Short, true) => app.toast_t(b"Bad code", txt!("six digits, not all 0")),
            (Key::Exit, Short, true) if s.n > 0 => s.n -= 1,
            (Key::Exit, Short, true) => s.edit = false,
            _ => return,
        }
        app.screen = Screen::SameCodes(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd);
    }

    fn hints(self, _: &App) -> Hints {
        if self.edit {
            hints!("0-9" "Type", "OK" "Keep", "BACK" "Delete")
        } else {
            hints!("OK" "Edit", "*" "Clear", "BACK" "Back")
        }
    }
}
