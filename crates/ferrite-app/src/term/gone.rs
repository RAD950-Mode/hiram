//! A user build's terminal: none (no line commands, decision 347; no pages, Dec 10, 2026). A typed Enter on the
//! cable (or on Bluetooth) gets one line pointing to Ferrite Console, and nothing else is read: the port stays the
//! link's for Console's next frame (TERM-2).

use super::{Sink, GONE};
use crate::chan::ChannelStore;
use crate::App;
use ferrite_core::msg::{DebugAns, DebugReq, Device, LiveAll};

#[derive(Default)]
pub struct Term {
    /// Enter was typed: the line goes out on the next poll with room.
    say: bool,
}

impl Term {
    pub const fn new() -> Self {
        Term { say: false }
    }

    /// The line waits for room.
    pub fn busy(&self) -> bool {
        self.say
    }

    /// Takes every byte.
    pub fn ready(&self) -> bool {
        true
    }

    /// Never open.
    pub fn on(&self) -> bool {
        false
    }

    pub fn set_bluetooth(&mut self, _bt: bool) {}

    pub fn set_pin_needed(&mut self, _need: bool) {}

    /// One byte for the terminal: an Enter asks for the line.
    pub fn feed<S: ChannelStore>(&mut self, _app: &mut App, b: u8, _now: u32, _store: &S, _dev: &Device, _live: &LiveAll) {
        self.say |= b == b'\r' || b == b'\n';
    }

    pub fn poll<S: ChannelStore>(&mut self, _app: &mut App, _store: &S, _dev: &Device, _live: &LiveAll, _now: u32, out: &mut impl Sink) {
        if self.say && out.room() >= GONE.len() {
            out.put(GONE);
            self.say = false;
        }
    }

    /// No debug commands here (the bench builds' command line has them).
    pub fn debug_req(&mut self) -> Option<DebugReq> {
        None
    }

    pub fn debug_answer(&mut self, _a: DebugAns) {}
}
