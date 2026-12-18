//! The ST7789 as ferrite-ui's panel (the reader's screen.rs), the backlight PC6 on as a plain GPIO (the firmware's
//! backlight module drives PB3 too, an audio gate on the RM-08).
use crate::board::SCREEN_LIGHT;
use crate::bus::{BusyDelay, Lcd};
use crate::hal::gpio::Mode;
use ferrite_ui::gfx::BG;
use ferrite_ui::panel::{Panel, H, W};
use st7789::St7789;

pub struct Screen(St7789<Lcd>);

impl Screen {
    /// The panel's start-up (about 400 ms) in the RM-08's orientation (MADCTL 0x60), cleared, the light on.
    pub fn new() -> Self {
        let mut p = St7789::new(Lcd::new(), W as u16, H as u16);
        const MADCTL: [u8; 1] = [ferrite_core::model::MODEL.madctl];
        p.init_with(&st7789::startup(&MADCTL), &mut BusyDelay, BG);
        SCREEN_LIGHT.output(true, Mode::OutPp);
        Screen(p)
    }
}

impl Panel for Screen {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.0.window(x0 as u16, y0 as u16, (x1 - x0 + 1) as u16, (y1 - y0 + 1) as u16);
    }
    fn push(&mut self, color: u16, count: u32) {
        self.0.repeat(color, count)
    }
    fn push_buf(&mut self, px: &[u16]) {
        self.0.pixels(px)
    }
}
