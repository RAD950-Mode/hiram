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
    /// A strip is being drawn: what of it is lost, [`at32_usbd::screen::Strips::done`] sends again.
    strip: bool,
    /// LINK-80.1: the viewer is on Bluetooth: the drawing goes as commands, and only what is drawn pixel by pixel as
    /// pixels.
    cmds: bool,
    tee: ferrite_ui::tee::Tee,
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
        Mirror { coder: at32_usbd::screen::Coder::new(), strips: at32_usbd::screen::Strips::new(H), live: false, dark: false, strip: false, cmds: false, tee: ferrite_ui::tee::Tee::new() }
    }

    /// The start of a UI pass, before its drawing: `start`, a viewer's start (the link's `mirror_take_repaint`).
    pub fn pass(&mut self, start: bool) -> MirrorPass {
        use crate::tasks::link;
        self.live = link::MIRROR_ON.load(core::sync::atomic::Ordering::Relaxed);
        if !self.live {
            self.strips.stop();
            self.coder.drop_all();
            self.cmds = false;
            return MirrorPass { live: false, strip: false, hold: false };
        }
        self.cmds = link::mirror_cmds();
        if start {
            // the ring was emptied under the coder: the whole screen again, from a SYNC
            self.coder.drop_all();
            self.strips.start();
        }
        let strip = !self.strips.idle() && link::mirror_empty();
        if self.coder.lost() && !strip {
            // the drawing in a round goes on for the rows already sent, from a SYNC (the caches may differ)
            self.sync();
        }
        let (y0, y1) = self.strips.sent_rows();
        self.rows(y0, y1);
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
        screen.1.flush(true); // the pass's own drawing
        screen.1.rows(y0, y1);
        screen.1.coder.count();
        if screen.1.coder.lost() {
            screen.1.sync();
        }
        (screen.1.dark, screen.1.strip) = (true, true);
        draw(screen);
        screen.1.flush(true);
        (screen.1.dark, screen.1.strip) = (false, false);
        let m = &mut screen.1;
        let bytes = m.coder.count();
        m.strips.done(!m.coder.lost(), bytes, link::mirror_size());
        let (y0, y1) = m.strips.sent_rows();
        m.rows(y0, y1);
    }

    /// The pass's drawing is done: what it coded goes now; a round still under way wants a quick next pass.
    pub fn end(&mut self) -> bool {
        self.flush(true);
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

    fn sync(&mut self) {
        self.coder.sync(&mut crate::tasks::link::mirror_put);
        self.tee.synced();
    }

    fn rows(&mut self, y0: i32, y1: i32) {
        self.coder.rows(y0, y1);
        self.tee.rows(y0, y1);
    }

    /// LINK-80.1: the waiting command goes; what of the panel's own drawing the viewer doesn't get goes in a round.
    #[inline(never)]
    fn flush(&mut self, all: bool) {
        let coder = &mut self.coder;
        let out = &mut |o: &[u8]| coder.raw(o, &mut crate::tasks::link::mirror_put);
        let Some((y0, y1)) = (if all { self.tee.finish(out) } else { self.tee.flush(out) }) else { return };
        if !self.strip {
            self.strips.drew(y0, y1);
            if self.coder.lost() {
                self.strips.missed(y0, y1);
            }
        }
    }

    /// A window of the panel's own drawing: what of it the viewer doesn't get goes in a round.
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        if self.cmds {
            if self.tee.muted() {
                return; // it went as a command
            }
            self.flush(true);
        }
        self.coder.window(x0, y0, x1, y1);
        if !self.strip {
            self.strips.drew(y0, y1 + 1);
        }
        self.missed();
    }

    /// After an op of the panel's own drawing: lost, the window's rows go again.
    #[inline(always)]
    fn missed(&mut self) {
        if self.coder.lost() && !self.strip {
            let (y0, y1) = self.coder.window_rows();
            self.strips.missed(y0, y1);
        }
    }

    #[inline(always)]
    fn on(&self) -> bool {
        self.live && !self.coder.lost() && !self.tee.muted()
    }
}

/// LINK-80.1: the drawing's commands, one op at a time.
#[cfg(feature = "screen-mirror")]
impl ferrite_ui::canvas::Record for Mirror {
    fn op(&mut self, op: u8) {
        self.flush(false);
        self.tee.put(&[ferrite_ui::tee::BASE + op]);
    }
    fn put(&mut self, b: &[u8]) {
        self.tee.put(b);
    }
    fn fail(&mut self) {
        self.tee.fail();
    }
    fn wire(&self) -> bool {
        true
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
            self.1.window(x0, y0, x1, y1);
            return;
        }
        self.0.window(x0 as u16, y0 as u16, (x1 - x0 + 1) as u16, (y1 - y0 + 1) as u16);
        #[cfg(feature = "screen-mirror")]
        if self.1.live {
            self.1.window(x0, y0, x1, y1);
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
            self.1.missed();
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
            self.1.missed();
        }
    }
    /// LINK-80.1: a strip for Bluetooth's viewer is a recording: drawn once, not a band at a time.
    #[cfg(feature = "screen-mirror")]
    fn offscreen(&self) -> bool {
        self.1.dark && self.1.cmds
    }
    /// LINK-80.1: drawn for Bluetooth's viewer alone: the commands, and no pixels at all.
    #[cfg(feature = "screen-mirror")]
    fn rec(&mut self) -> Option<&mut dyn ferrite_ui::canvas::Record> {
        if self.1.dark && self.1.cmds {
            Some(&mut self.1)
        } else {
            None
        }
    }
    #[cfg(feature = "screen-mirror")]
    fn tee(&mut self) -> Option<&mut dyn ferrite_ui::canvas::Record> {
        if self.1.cmds && !self.1.dark && !self.1.tee.muted() {
            Some(&mut self.1)
        } else {
            None
        }
    }
    #[cfg(feature = "screen-mirror")]
    fn tee_mute(&mut self, on: bool) {
        self.1.tee.mute(on);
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
