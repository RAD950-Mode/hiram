//! The owner's boot picture on the screen (BOOT-20; the flash side is [`ferrite_core::bootpic`]). It comes after the
//! logo screen, over the first screen, with the radio already running under it: receive, the link, the battery and
//! the alerts wait for nothing. It goes when Picture time (0 7 3 4) is over, at any input, and as soon as another
//! screen comes up under it (an alert, a message, switching off) or the radio keys.

use crate::screens::Screen;
use crate::{settings, App, ChannelStore};
use core::mem::{discriminant, Discriminant};
use ferrite_core::bootpic;
use ferrite_core::keys::Key;
use ferrite_ui::panel::{Panel, H, W};

/// Where the boot picture is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Up {
    No,
    /// To be checked and drawn at the next redraw.
    Due,
    /// Drawn over this screen; its time counts from the next tick.
    Drawn(Discriminant<Screen>),
    /// Until this time (app ms).
    Until(Discriminant<Screen>, u32),
}

impl App {
    /// The boot picture is up, or about to be.
    pub fn picture_up(&self) -> bool {
        self.picture != Up::No
    }

    fn picture_end(&mut self) {
        self.picture = Up::No;
        self.redraw_all();
    }

    /// BOOT-20.4: an input while the picture is up takes it away and does nothing else: a key's release and holds are
    /// ignored, as a waking key's; a PTT stays dead until it is let go ([`App::ptt_block`]). True when it did.
    pub(crate) fn picture_key(&mut self, key: Option<Key>, now: u32) -> bool {
        if !self.picture_up() {
            return false;
        }
        self.picture_end();
        self.wake(now); // the backlight's time counts from here
        self.last_input = now;
        match key {
            Some(Key::Ptt(k)) => self.ptt_block |= crate::screens::qmenu::ptt_bit(k),
            Some(k) => {
                self.swallow(true);
                self.keys.down(k, now);
            }
            None => {}
        }
        true
    }

    /// The picture's time, and what ends it early.
    pub(crate) fn picture_tick(&mut self) {
        let (on, end) = match self.picture {
            Up::No | Up::Due => return,
            Up::Drawn(on) => {
                let ms = settings::PICTURE_MS[self.set.picture_time as usize % settings::PICTURE_MS.len()];
                let end = self.now.wrapping_add(ms as u32);
                self.picture = Up::Until(on, end);
                (on, end)
            }
            Up::Until(on, end) => (on, end),
        };
        if self.now.wrapping_sub(end) as i32 >= 0 || self.radio.keyed.is_some() || on != discriminant(&self.screen) {
            self.picture_end();
        }
    }

    /// Draws the picture when it is due, or when everything is to be drawn again; true while it is up (nothing else
    /// is drawn). A picture that is missing or damaged is passed over: the start goes on as with the logo (BOOT-20.1).
    #[inline(never)]
    pub(crate) fn picture_render(&mut self, lcd: &mut dyn Panel, store: &impl ChannelStore) -> bool {
        let on = discriminant(&self.screen);
        let read = &mut |a: u32, b: &mut [u8]| store.data().data_read(a, b);
        match self.picture {
            Up::No => return false,
            Up::Due if bootpic::good(W as u16, H as u16, read) => self.picture = Up::Drawn(on),
            Up::Drawn(s) | Up::Until(s, _) if s == on => {
                if self.drawn.screen.is_some() {
                    return true;
                }
            }
            _ => {
                self.picture_end();
                return false;
            }
        }
        draw(lcd, read);
        self.drawn.screen = Some(on);
        self.frames = self.frames.wrapping_add(1);
        self.drawn_at = self.now;
        true
    }
}

/// The stored rows, straight to the panel.
#[inline(never)]
fn draw(lcd: &mut dyn Panel, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) {
    const N: usize = 80; // pixels at a time: 240 and 320 both divide
    let (from, to) = lcd.rows(); // the screen's viewer takes a strip at a time (LINK-80)
    let (from, to) = (from.max(0), to.min(H));
    lcd.window(0, from, W - 1, to - 1);
    for y in from as u16..to as u16 {
        for x in (0..W as u32).step_by(N) {
            let mut b = [0u8; 2 * N];
            read(bootpic::row_addr(W as u16, y) + 2 * x, &mut b);
            let px: [u16; N] = core::array::from_fn(|i| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]));
            lcd.push_buf(&px);
        }
    }
}
