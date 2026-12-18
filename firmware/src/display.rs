//! The ST7789 (uradio) as the drawing layer's panel. Only the UI task has one.

use crate::bus::Lcd;
use ferrite_ui::panel::{Panel, H, W};
use st7789::St7789;

pub struct Screen(pub St7789<Lcd>, #[cfg(feature = "screen-mirror")] pub Mirror);

/// The RM-08's screen mirror (LINK-80): the panel's calls also coded into the USB link's stream while a host watches
/// (`tasks::link`, `at32_usbd::screen`). Nothing is coded while nobody watches.
///
/// Nothing here waits for the link: an op that doesn't fit the ring is dropped ([`crate::tasks::link::mirror_put`]),
/// and the screen goes to the viewer again a strip of rows at a time ([`at32_usbd::screen::Strips`]), each strip drawn
/// for the viewer alone ([`Mirror::dark`]) from the top of the UI task's loop once the ring has emptied. Waiting
/// inside a draw held the UI task's deepest stack for the whole of a big redraw's sending, under the Radio and DSP
/// tasks' interrupts: with the sound card streaming (the DSP task capturing) the radio reset (Dec 9, 2026).
#[cfg(feature = "screen-mirror")]
pub struct Mirror {
    coder: at32_usbd::screen::Coder,
    strips: at32_usbd::screen::Strips,
    /// A viewer watches (the link's `MIRROR_ON` at this pass's start).
    live: bool,
    /// The panel left alone: the calls go to the viewer only (a strip, or a draw while the panel sleeps).
    pub dark: bool,
}

/// What [`Mirror::pass`] found for this pass of the UI task.
#[cfg(feature = "screen-mirror")]
#[derive(Clone, Copy)]
pub struct MirrorPass {
    /// A viewer watches: the screen is drawn even while the panel sleeps (for the viewer alone).
    pub live: bool,
    /// A strip is due: draw now, then [`Mirror::strip`].
    pub strip: bool,
    /// A round on the bulk endpoint is draining the ring: this pass's draw waits for it (the interrupt wakes the
    /// task once it has emptied), so the draw's ops find room.
    pub hold: bool,
}

#[cfg(feature = "screen-mirror")]
impl Mirror {
    const fn new() -> Self {
        Mirror { coder: at32_usbd::screen::Coder::new(), strips: at32_usbd::screen::Strips::new(H), live: false, dark: false }
    }

    /// The start of a UI pass, before its drawing: `start`, a viewer's start (the link's `mirror_take_repaint`).
    pub fn pass(&mut self, start: bool) -> MirrorPass {
        use crate::tasks::link;
        self.live = link::MIRROR_ON.load(core::sync::atomic::Ordering::Relaxed);
        if !self.live {
            self.strips.stop();
            self.coder.drop_all();
            return MirrorPass { live: false, strip: false, hold: false };
        }
        if start {
            // the ring was emptied under the coder: the whole screen again, from a SYNC
            self.coder.drop_all();
            self.strips.start();
        } else if self.coder.lost() {
            self.strips.lost();
        }
        let strip = !self.strips.idle() && link::mirror_empty();
        if self.coder.lost() && !strip {
            // the drawing in a round goes on for the rows already sent, from a SYNC (the caches may differ)
            self.coder.sync(&mut link::mirror_put);
        }
        let (y0, y1) = self.strips.sent_rows();
        self.coder.rows(y0, y1);
        self.coder.count();
        // on the bulk endpoint a round's strips fill the ring far past its size while it drains: a draw meanwhile
        // found it full, lost an op and started another round, round after round (the remote head, Dec 10, 2026)
        let hold = !self.strips.idle() && !strip && link::mirror_bulk();
        MirrorPass { live: true, strip, hold }
    }

    /// After the pass's drawing ([`MirrorPass::strip`]): the next strip of the whole screen, drawn by `draw` (the
    /// App's whole screen, for the viewer alone) into the emptied ring.
    pub fn strip(screen: &mut Screen, draw: impl FnOnce(&mut Screen)) {
        use crate::tasks::link;
        let Some((y0, y1)) = screen.1.strips.strip() else { return };
        if screen.1.coder.lost() {
            screen.1.strips.lost(); // the pass's own drawing didn't fit: another round after this one
        }
        screen.1.coder.rows(y0, y1);
        screen.1.coder.count();
        screen.1.coder.sync(&mut link::mirror_put);
        screen.1.dark = true;
        draw(screen);
        screen.1.dark = false;
        let m = &mut screen.1;
        let bytes = m.coder.count();
        m.strips.done(!m.coder.lost(), bytes, link::mirror_size());
        let (y0, y1) = m.strips.sent_rows();
        m.coder.rows(y0, y1);
    }

    /// The pass's drawing is done: what it coded goes now; a round still under way wants a quick next pass.
    pub fn end(&mut self) -> bool {
        crate::tasks::link::mirror_kick();
        let more = self.live && !self.strips.idle();
        if more {
            // the interrupt wakes this task as soon as the ring has emptied (the next strip then), not the loop's
            // 50 ms fallback: a round was about 50 ms a strip (the remote head, Dec 10, 2026: 2.3 s a whole screen)
            if crate::tasks::link::mirror_empty() {
                crate::chan::TERM_WAKE.signal(()); // already drained (the bulk endpoint): the next strip now
            }
        }
        more
    }

    #[inline(always)]
    fn on(&self) -> bool {
        self.live && !self.coder.lost()
    }
}

/// The panel's start-up and mode registers in the radio's orientation (`ferrite_core::model`).
pub const MADCTL: [u8; 1] = [ferrite_core::model::MODEL.madctl];
pub const STARTUP: [st7789::Step; 14] = st7789::startup(&MADCTL);
pub const MODES: [st7789::Step; 3] = st7789::modes(&MADCTL);

/// DISP-32: the mode registers again, in the radio's orientation (the RT-950 Pro's are the driver's own).
#[inline(always)]
pub fn modes(p: &mut St7789<Lcd>) {
    if MADCTL[0] == st7789::MADCTL_RT950 {
        p.modes()
    } else {
        p.modes_with(&MODES)
    }
}


impl Screen {
    pub fn new() -> Self {
        Screen(
            St7789::new(Lcd::new(), W as u16, H as u16),
            #[cfg(feature = "screen-mirror")]
            Mirror::new(),
        )
    }
}

impl Panel for Screen {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        // The drawing layer clips before it gets here.
        #[cfg(feature = "screen-mirror")]
        if self.1.dark {
            self.1.coder.window(x0, y0, x1, y1);
            return;
        }
        self.0.window(x0 as u16, y0 as u16, (x1 - x0 + 1) as u16, (y1 - y0 + 1) as u16);
        #[cfg(feature = "screen-mirror")]
        if self.1.live {
            self.1.coder.window(x0, y0, x1, y1);
        }
    }
    fn push(&mut self, color: u16, count: u32) {
        #[cfg(feature = "screen-mirror")]
        if !self.1.dark {
            self.0.repeat(color, count);
        }
        #[cfg(not(feature = "screen-mirror"))]
        self.0.repeat(color, count);
        #[cfg(feature = "screen-mirror")]
        if self.1.on() {
            self.1.coder.push(color, count, &mut crate::tasks::link::mirror_put);
        }
    }
    fn push_buf(&mut self, px: &[u16]) {
        #[cfg(feature = "screen-mirror")]
        if !self.1.dark {
            self.0.pixels(px);
        }
        #[cfg(not(feature = "screen-mirror"))]
        self.0.pixels(px);
        #[cfg(feature = "screen-mirror")]
        if self.1.on() {
            self.1.coder.pixels(px, &mut crate::tasks::link::mirror_put);
        }
    }
    /// SCOPE-14: a key or knob step waiting in the input channel. (Never in a strip for the mirror: a strip is
    /// drawn whole.)
    fn input_pending(&self) -> bool {
        #[cfg(feature = "screen-mirror")]
        if self.1.dark && self.1.live {
            return false;
        }
        !crate::chan::INPUT.is_empty()
    }
}
