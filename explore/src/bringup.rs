//! The fault path's own part (board::fault_at calls it after the safe state, interrupts off, red LED on): the
//! fault on screen with the pc, then only the two exits, on raw pin reads and the cycle counter. Never returns.
//! A fault inside this (the panel's start-up faulting again) skips the screen and keeps the exits alone.
use crate::board::{KEY_EXIT, KNOB_SW};
use crate::exits;
use crate::hal::gpio::Mode;
use crate::hal::time;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use ferrite_explore::nav::{Action, FaultExits};
use ferrite_explore::pages::{self, View};

static IN_FAULT: AtomicBool = AtomicBool::new(false);

pub fn fault(pc: Option<u32>, _restarting: bool) {
    KNOB_SW.config(Mode::InPu);
    KEY_EXIT.config(Mode::InPu);
    let mut lcd = None;
    if !IN_FAULT.swap(true, Relaxed) {
        let mut s = crate::screen::Screen::new();
        let mut sc = pages::Screen::default();
        pages::fault(pc, &mut sc);
        View::new().draw(&mut s, &sc);
        lcd = Some(s);
    }
    let mut ex = FaultExits::new();
    let (mut ms, mut last, mut part) = (0u32, time::cycles(), 0u32);
    let per = 1000 * crate::hal::clock::mhz();
    loop {
        let c = time::cycles();
        part += c.wrapping_sub(last);
        last = c;
        ms += part / per;
        part %= per;
        match ex.step(ms, exits::knob_down(), exits::pc1_down()) {
            Action::PowerOff => {
                exits::power_off(lcd.as_mut());
                if let Some(s) = lcd.as_mut() {
                    let mut sc = pages::Screen::default();
                    pages::fault(pc, &mut sc);
                    View::new().draw(s, &sc);
                }
                last = time::cycles();
            }
            Action::Bootloader => exits::bootloader(lcd.as_mut()),
            _ => {}
        }
        time::delay_us(1000);
    }
}
