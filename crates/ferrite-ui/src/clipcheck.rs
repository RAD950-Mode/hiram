//! Host only (the `clipcheck` feature): text the drawing cut off without being asked to. A field, a list row, a
//! value or a toast narrower than its text drops the end silently; a text running past its region or off the
//! screen loses its edge. A deliberate cut goes through [`crate::widgets::fit`] first, so what is drawn already
//! fits and nothing is noted here. The screens' coverage tests and the simulator's end-to-end tests turn the
//! check on and fail listing every cut ([`take`]).
//!
//! The radio's image never has this module: the hooks in the drawing code are `cfg`'d out with the feature.

use core::cell::{Cell, RefCell};
use core::fmt;
use core::panic::Location;
use std::string::String;
use std::vec::Vec;

/// One cut: the text as given, the room it had and the width it needed, in pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    /// What happened: "cut" (a field or widget's room), "lines" (a wrapped text with lines left over), "region"
    /// (past its banded region's edge), "screen" (past the screen's edge), "word" (a wrapped word split across
    /// lines: longer than its line), "hint" (a screen's drawing in the hint bar's rows), "wrap" (the app's own
    /// wrap, `screens::parts::wrap`, with lines left over); "over", "hidden", "nick", "touch", "close", "rows", "edge", "out" and "left": one thing drawn over
    /// another ([`crate::overlap`]; `width` is the pixels it spoils).
    pub kind: &'static str,
    pub text: String,
    pub room: i32,
    pub width: i32,
    /// Where the widget was called from, when known.
    pub at: Option<&'static Location<'static>>,
    /// What the test harness said it was drawing (the screen's name).
    pub context: String,
}

impl fmt::Display for Clip {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if overlap(self.kind) {
            write!(f, "{}: {} ({} px)", self.kind, self.text, self.width)?;
        } else {
            write!(f, "{} {:?}: {} px in {} px", self.kind, self.text, self.width, self.room)?;
        }
        if let Some(at) = self.at {
            write!(f, " at {}:{}", at.file(), at.line())?;
        }
        if !self.context.is_empty() {
            write!(f, " ({})", self.context)?;
        }
        Ok(())
    }
}

const RULES: &[&str] = &["margin", "marginv", "tightx", "tighty", "boxcut", "row", "centrey", "centrex", "short", "near", "words", "hintword", "dropped", "ended", "unit", "fitted"];

/// How many findings are noted so far.
pub(crate) fn count() -> usize {
    CLIPS.with(|c| c.borrow().len())
}

/// The findings from number `n` on, a line each.
pub(crate) fn since(n: usize) -> String {
    CLIPS.with(|c| report(&c.borrow()[n..]))
}

/// Whether a kind is [`crate::overlap`]'s.
fn overlap(kind: &str) -> bool {
    matches!(kind, "over" | "hidden" | "nick" | "touch" | "left" | "rows" | "close" | "edge" | "out") || RULES.contains(&kind)
}

std::thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static SITE: Cell<Option<&'static Location<'static>>> = const { Cell::new(None) };
    static CONTEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static CLIPS: RefCell<Vec<Clip>> = const { RefCell::new(Vec::new()) };
}

/// Start noting cuts on this thread (each test thread has its own), from none.
pub fn start() {
    ON.with(|o| o.set(true));
    CLIPS.with(|c| c.borrow_mut().clear());
    HINT_PENDING.with(|p| p.borrow_mut().clear());
    HINT_SEEN.with(|s| s.set(false));
}

/// Whether cuts are noted on this thread.
pub fn on() -> bool {
    ON.with(|o| o.get())
}

/// The widget being drawn, by its call site.
pub(crate) fn site() -> Option<&'static Location<'static>> {
    SITE.with(|s| s.get())
}

/// Note an overlap ([`crate::overlap`]): `px` pixels of it.
pub(crate) fn found(kind: &'static str, text: String, px: i32, at: Option<&'static Location<'static>>) {
    let clip = Clip { kind, text, room: 0, width: px, at, context: CONTEXT.with(|c| c.borrow().clone()) };
    CLIPS.with(|c| {
        let mut c = c.borrow_mut();
        if !c.iter().any(|o| o.kind == clip.kind && o.text == clip.text && o.context == clip.context) {
            c.push(clip);
        }
    });
}

/// The cuts noted so far as they are, whatever the environment and the UI leave out of [`take`].
#[cfg(test)]
pub(crate) fn raw() -> Vec<Clip> {
    CLIPS.with(|c| core::mem::take(&mut *c.borrow_mut()))
}

/// Stop noting cuts on this thread.
pub fn stop() {
    ON.with(|o| o.set(false));
}

/// What is being drawn, named in each cut noted from now on (a screen's name).
pub fn context(s: &str) {
    CONTEXT.with(|c| {
        let mut c = c.borrow_mut();
        c.clear();
        c.push_str(s);
    });
}

/// The cuts noted since [`start`] or the last take, each once. A screen's drawing in the hint bar's rows counts only
/// when the hint bar (or a toast in its place) was drawn too: a screen without one may use those rows.
pub fn take() -> Vec<Clip> {
    frame();
    let mut all = CLIPS.with(|c| core::mem::take(&mut *c.borrow_mut()));
    // FERRITE_OVERLAP_SURVEY=<file>: the overlaps are written there, none failing, to list a whole run's at once
    if let Some(path) = std::env::var_os("FERRITE_OVERLAP_SURVEY") {
        use std::io::Write;
        let found: String = all.iter().filter(|c| overlap(c.kind)).map(|c| std::format!("{c} <<{}>>\n", std::thread::current().name().unwrap_or(""))).collect();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = f.write_all(found.as_bytes());
        }
        all.retain(|c| !overlap(c.kind));
    }
    // names cut cleanly on purpose: the survey lists them, no test fails
    all.retain(|c| c.kind != "fitted");
    all
}

/// A frame ends (the simulator calls it before each frame it draws): the screen's drawing in the hint bar's rows this
/// frame counts only if this frame drew the hint bar (or a toast) too. A screen without one (the boot or Off screen)
/// may use those rows, whatever an earlier frame drew.
pub fn frame() {
    HINT_TOP.with(|t| t.set(i32::MAX));
    let pending = HINT_PENDING.with(|p| core::mem::take(&mut *p.borrow_mut()));
    if HINT_SEEN.with(|s| s.replace(false)) {
        CLIPS.with(|c| {
            let mut c = c.borrow_mut();
            for p in pending {
                if !c.contains(&p) {
                    c.push(p);
                }
            }
        });
    }
}

/// The hint bar (or a toast in its place) drawing: its own writes to its rows are its, not a screen's overflow.
pub struct HintArea(#[allow(dead_code)] Option<crate::overlap::Cover>);

impl HintArea {
    pub fn new() -> Self {
        HINT_OWN.with(|o| o.set(o.get() + 1));
        HINT_SEEN.with(|s| s.set(true));
        HintArea(Some(crate::overlap::Cover::new()))
    }

    /// The hint bar's own: unlike a toast it has its rows to itself, so what it covers there is a screen's overflow.
    pub(crate) fn bar() -> Self {
        HINT_OWN.with(|o| o.set(o.get() + 1));
        HINT_SEEN.with(|s| s.set(true));
        HintArea(None)
    }
}

impl Default for HintArea {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HintArea {
    fn drop(&mut self) {
        HINT_OWN.with(|o| o.set(o.get() - 1));
    }
}

/// Low Power Mode's hint band starts at row `y`, over the hint bar's: this frame's drawing in it is the band's.
pub(crate) fn hint_from(y: i32) {
    HINT_TOP.with(|t| t.set(y));
}

/// A pixel written at (x, y) through the panel window `win` (x0, y0, x1, y1): a screen's drawing reaching into the
/// hint bar's rows ("hint"), unless the hint bar draws it or the window is the whole screen (a screen change's
/// clear). Noted once per window.
pub fn pixel(x: i32, y: i32, win: (i32, i32, i32, i32)) {
    let _ = x;
    let (x0, y0, x1, y1) = win;
    let hy = crate::widgets::HINT_Y;
    if y0 >= HINT_TOP.with(|t| t.get()) {
        return;
    }
    // overflow: a drawing that starts above the hint bar and runs into it (one inside its rows is the hint bar's,
    // a toast's or what a screen draws in its place; one over the whole screen is a screen change's clear)
    if !ON.with(|o| o.get()) || y < hy || y0 >= hy || HINT_OWN.with(|o| o.get()) > 0 {
        return;
    }
    let (w, h) = (crate::panel::W, crate::panel::H);
    // the whole screen (a screen change's clear), or a band in the hint bar's place a little taller than it, full
    // width to the bottom (Low Power Mode's amber hint band)
    if x0 <= 0 && x1 >= w - 1 && y1 >= h - 1 && (y0 <= 0 || y0 >= hy - 4) {
        return;
    }
    let clip = Clip {
        kind: "hint",
        text: std::format!("drawing at x {x0}..{x1}, y {y0}..{y1}"),
        room: crate::widgets::HINT_Y,
        width: y1 + 1,
        at: SITE.with(|s| s.get()),
        context: CONTEXT.with(|c| c.borrow().clone()),
    };
    HINT_PENDING.with(|p| {
        let mut p = p.borrow_mut();
        if !p.contains(&clip) {
            p.push(clip);
        }
    });
}

/// The cuts as lines, for a test's failure message.
pub fn report(clips: &[Clip]) -> String {
    let mut s = String::new();
    for c in clips {
        s.push_str(&std::format!("  {c}\n"));
    }
    s
}

/// A widget's call site, kept while it draws (its inner fields and texts are noted under it), unless an outer
/// widget's site is kept already.
pub struct Site(bool);

impl Site {
    #[track_caller]
    pub fn new() -> Self {
        let at = Location::caller();
        Site(SITE.with(|s| s.get().is_none() && ON.with(|o| o.get()) && {
            s.set(Some(at));
            true
        }))
    }
}

impl Default for Site {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        if self.0 {
            SITE.with(|s| s.set(None));
        }
    }
}

/// A region whose drawing is meant to be cut at its edges ([`crate::canvas::banded_part`]: part of the screen
/// drawn again), kept while it draws: texts crossing a region's edge aren't noted under it.
pub struct PartCut;

impl PartCut {
    pub fn new() -> Self {
        PART.with(|p| p.set(p.get() + 1));
        PartCut
    }
}

/// Whether a [`PartCut`] is drawing.
pub(crate) fn part() -> bool {
    PART.with(|p| p.get()) > 0
}

impl Default for PartCut {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PartCut {
    fn drop(&mut self) {
        PART.with(|p| p.set(p.get() - 1));
    }
}

std::thread_local! {
    static PART: Cell<u32> = const { Cell::new(0) };
    static HINT_OWN: Cell<u32> = const { Cell::new(0) };
    static HINT_SEEN: Cell<bool> = const { Cell::new(false) };
    static HINT_TOP: Cell<i32> = const { Cell::new(i32::MAX) };
    static HINT_PENDING: RefCell<Vec<Clip>> = const { RefCell::new(Vec::new()) };
}

/// Note a cut of `text`, `width` px wide, in `room` px.
pub fn note(kind: &'static str, text: &[u8], room: i32, width: i32) {
    if !ON.with(|o| o.get()) || (kind == "region" && PART.with(|p| p.get()) > 0) {
        return;
    }
    let clip = Clip {
        kind,
        text: String::from_utf8_lossy(text).into_owned(),
        room,
        width,
        at: SITE.with(|s| s.get()),
        context: CONTEXT.with(|c| c.borrow().clone()),
    };
    CLIPS.with(|c| {
        let mut c = c.borrow_mut();
        if !c.contains(&clip) {
            c.push(clip);
        }
    });
}

#[cfg(test)]
mod tests {
    use crate::fonts::BODY;
    use crate::fb::FrameBuffer;
    use crate::gfx::Align;
    use crate::widgets as w;

    /// A field too narrow for its text is noted, with the caller; the same text fitted first is not.
    #[test]
    fn notes_unasked_cuts_only() {
        super::start();
        let mut fb = FrameBuffer::new();
        let s = b"A long line of text";
        w::field(&mut fb, 8, 40, 0, 17, 13, s, const { &w::st(&BODY, 0xFFFF, 0, Align::Left) });
        let clips = super::take();
        assert_eq!(clips.len(), 1, "{clips:?}");
        assert_eq!((clips[0].kind, clips[0].text.as_str(), clips[0].room), ("cut", "A long line of text", 40));
        assert!(clips[0].at.is_some_and(|l| l.file().ends_with("clipcheck.rs")));
        w::field(&mut fb, 8, 40, 0, 17, 13, w::fit(s, &BODY, 40), const { &w::st(&BODY, 0xFFFF, 0, Align::Left) });
        assert!(super::take().is_empty());
        super::stop();
    }
}
