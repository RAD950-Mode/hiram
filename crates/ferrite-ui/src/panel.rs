//! What the drawing code needs from a panel: the ST7789 on the radio (st7789.rs), a frame buffer on the
//! host (sim.rs). RGB565, the radio's screen as it is used (`ferrite_core::model`): 240 x 320 portrait on the
//! RT-950 Pro, 320 x 240 landscape on the RM-08.

/// The screen's width and height in pixels. Constants, so the compiler folds every layout sum for the radio.
pub const W: i32 = ferrite_core::model::MODEL.screen.0 as i32;
pub const H: i32 = ferrite_core::model::MODEL.screen.1 as i32;

pub trait Panel {
    /// Inclusive; starts a RAM write. Pixels then fill it row by row.
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32);
    /// `count` pixels of one colour.
    fn push(&mut self, color: u16, count: u32);
    fn push_buf(&mut self, px: &[u16]);
    /// The text just drawn into the box (x0, y0)-(x1, y1) inclusive, before its pixels: for the simulator's
    /// end-to-end tests, which read the screen as text. Panels ignore it (the radio's inlines to nothing).
    #[inline(always)]
    fn text_hint(&mut self, _x0: i32, _y0: i32, _x1: i32, _y1: i32, _s: &[u8]) {}
    /// The font and colours of the text whose [`Panel::text_hint`] comes next (LINK-19.5: the readback's screen
    /// texts). Panels ignore it.
    #[inline(always)]
    fn text_style(&mut self, _f: &'static crate::font4::Font4, _fg: u16, _bg: u16) {}
    /// A mask (an icon, a dot) about to be drawn in the box (x0, y0)-(x1, y1) inclusive, in `c` (LINK-19.5's
    /// listener: the screen as drawn). Panels ignore it.
    #[inline(always)]
    fn mask_hint(&mut self, _x0: i32, _y0: i32, _x1: i32, _y1: i32, _c: u16) {}
    /// This panel only reads the texts (LINK-19.5's listener): the drawing stops after each text's hint, no glyph
    /// is rasterised. Only the listener says so.
    #[inline(always)]
    fn text_only(&self) -> bool {
        false
    }
    /// The rows y0..y1 this panel keeps; drawing may skip the others. A band of an off-screen canvas keeps a few
    /// (canvas.rs); the panel itself keeps all, which compiles to nothing.
    #[inline(always)]
    fn rows(&self) -> (i32, i32) {
        (0, H)
    }
    /// Input (a key or knob step) is waiting: a long redraw that can be finished later (the scope's bars, home's
    /// strip) stops here, so the input is handled first (SCOPE-14). Only the radio's panel ever says so.
    #[inline(always)]
    fn input_pending(&self) -> bool {
        false
    }
    /// Drawing here is off the screen already (a band of a canvas): a canvas inside draws straight into it.
    #[inline(always)]
    fn offscreen(&self) -> bool {
        false
    }
    /// A canvas recording its drawing to replay into each band (DISP-29): the drawing primitives go there instead.
    #[inline(always)]
    fn rec(&mut self) -> Option<&mut dyn crate::canvas::Record> {
        None
    }
    /// The drawing goes to a viewer as commands too, besides the panel's pixels (LINK-80.1, [`crate::tee`]): a
    /// primitive or a region says itself here, then draws as ever with this off ([`Panel::tee_mute`]).
    #[cfg(feature = "tee")]
    #[inline(always)]
    fn tee(&mut self) -> Option<&mut dyn crate::canvas::Record> {
        None
    }
    #[cfg(feature = "tee")]
    #[inline(always)]
    fn tee_mute(&mut self, _on: bool) {}
}
