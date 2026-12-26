//! Host only (the `clipcheck` feature): one thing on a screen drawn over another. [`crate::clipcheck`] sees text that
//! doesn't fit its room; this sees what covers what. A text paints its font's whole line box in its background colour,
//! not just its ink, so a text a few rows from its neighbour can cut the neighbour's letters, a box's border or a bar.
//!
//! After every render that changed something the App hands its whole screen here ([`frame`]), drawn from blank. The
//! drawing primitives are recorded ([`crate::canvas::Record`]) and painted again one by one, each pixel keeping which
//! of them it belongs to, and the pairs that spoil each other are noted with clipcheck's cuts:
//!
//! - **over:** the ink of a text, an icon or a line partly covered by something drawn later.
//! - **hidden:** a text wholly covered by something drawn later.
//! - **nick:** a text's background partly over a box or a bar.
//! - **touch:** a text's ink against something that isn't its background, with no clear pixel between.
//! - **close:** two texts on one line with less than 2 px and no space between them.
//! - **rows:** a text's letters without their top or bottom rows: the rows it was given, or its region, end inside them.
//! - **edge:** a box, a pill or a tag without one of its edges: its region ends inside it.
//! - **out:** something drawn wholly outside its region ([`crate::canvas::banded`]): it never shows.
//!
//! Two plain rules or ticks may cross. What is meant to cover the screen (a popup, a toast, the quick menu: anything drawn with
//! [`crate::canvas::banded_over`], or the toast's own [`crate::clipcheck::HintArea`]) covers without a fault, though the
//! texts inside it are checked. A drawing that means to overlap says so with [`crate::widgets::overlap_ok`],
//! and a box drawn into a screen over its rows with [`crate::widgets::over_screen`].
//!
//! Not seen: drawing the App doesn't do (the boot screen, unless a test calls [`frame`]), a wrong place that touches
//! nothing. Pixels left over from an earlier frame (**left**) are found where a test hands its panel to [`left`] after
//! a render, as the screens' harness does; the simulator's repaint check (DISP-31) finds them too.
//!
//! The radio's image never has this module.

use crate::font4::{Font4, Mask4};
use crate::gfx::Gfx;
use crate::panel::{Panel, H, W};
use core::cell::{Cell, RefCell};
use core::panic::Location;
use std::collections::{BTreeMap, HashMap};
use std::string::String;
use std::vec::Vec;

pub(crate) mod rules;

type Rect = (i32, i32, i32, i32);
type At = Option<&'static Location<'static>>;

/// One recorded primitive, as the drawing gave it.
#[derive(Clone, Hash, PartialEq)]
enum Op {
    Fill(Rect, u16),
    /// A region's background ([`crate::canvas::banded`]).
    Region(Rect, u16),
    Rounded(bool, Rect, i32, u16),
    /// A 1 px circle: its middle, radius and colour.
    Circle(i32, i32, i32, u16),
    Text { x: i32, base: i32, s: Vec<u8>, f: usize, fg: u16, bg: u16, y0: i32, y1: i32 },
    Mask { x: i32, y: i32, m: usize, c: u16, m2: Option<(usize, u16)>, bg: u16 },
    Icon { x: i32, y: i32, alt: bool, code: u8, c: u16, bg: u16 },
    /// Pixels the drawing wrote itself.
    Raw(Rect, Vec<u16>),
}

struct Item {
    op: Op,
    at: At,
    site: At,
    /// Inside something meant to cover the screen.
    cover: u32,
    /// The [`Allow`] it is drawn in, 0 none.
    ok: u32,
    /// The outermost region it is drawn in, whose edges cut it.
    clip: Option<Rect>,
    /// Its region is a part of the screen drawn again, meant to be cut ([`crate::canvas::banded_part`]).
    part: bool,
}

#[derive(Default)]
struct Rec {
    items: Vec<Item>,
    /// The regions being drawn, outermost first.
    regions: Vec<Rect>,
}

std::thread_local! {
    static AGES: Cell<bool> = const { Cell::new(false) };
    static PAST: RefCell<Past> = RefCell::new(Past::default());
    static REC: RefCell<Option<Rec>> = const { RefCell::new(None) };
    static AT: Cell<At> = const { Cell::new(None) };
    static COVER: Cell<u32> = const { Cell::new(0) };
    static COVERS: Cell<u32> = const { Cell::new(0) };
    static ALLOW: Cell<u32> = const { Cell::new(0) };
    static ALLOWS: Cell<u32> = const { Cell::new(0) };
    static OFF: Cell<bool> = const { Cell::new(false) };
    /// The screens checked, each with its pixels' hash.
    static SEEN: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
    /// The last screen checked and its pixels' hash, for [`left`].
    static LAST: RefCell<Option<(std::rc::Rc<Rec>, u64)>> = const { RefCell::new(None) };
}

/// Where the primitive about to be recorded was called.
pub(crate) fn at(l: &'static Location<'static>) {
    AT.with(|a| a.set(Some(l)));
}

/// Something meant to cover what is under it, while it draws ([`crate::widgets::over_screen`]).
pub(crate) struct Cover(u32);

impl Cover {
    pub(crate) fn new() -> Self {
        let was = COVER.with(|c| c.get());
        if was == 0 {
            COVERS.with(|n| {
                n.set(n.get() + 1);
                COVER.with(|c| c.set(n.get()));
            });
        }
        Cover(was)
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        COVER.with(|c| c.set(self.0));
    }
}

/// A drawing whose own parts overlap on purpose, while it draws ([`crate::widgets::overlap_ok`]): what is drawn under
/// one guard may cover the rest of it, not what is around it.
pub(crate) struct Allow(u32);

impl Allow {
    pub(crate) fn new() -> Self {
        let was = ALLOW.with(|a| a.get());
        if was == 0 {
            ALLOWS.with(|n| {
                n.set(n.get() + 1);
                ALLOW.with(|a| a.set(n.get()));
            });
        }
        Allow(was)
    }
}

impl Drop for Allow {
    fn drop(&mut self) {
        ALLOW.with(|a| a.set(self.0));
    }
}

/// No overlap check on this thread, whatever [`crate::clipcheck::start`] says: a test that counts what a render reads
/// from the store (the check draws each screen again).
pub fn off() {
    OFF.with(|o| o.set(true));
}

fn put(op: Op) {
    REC.with(|r| {
        if let Some(r) = &mut *r.borrow_mut() {
            r.items.push(Item {
                op,
                at: AT.with(|a| a.get()),
                site: crate::clipcheck::site(),
                cover: COVER.with(|c| c.get()),
                ok: ALLOW.with(|a| a.get()),
                clip: r.regions.first().copied(),
                part: crate::clipcheck::part(),
            });
        }
    });
}

/// Whether this thread is recording a frame: the canvas's recording calls below take the primitives then.
pub(crate) fn recording() -> bool {
    REC.with(|r| r.borrow().is_some())
}

pub(crate) fn fill(x: i32, y: i32, w: i32, h: i32, c: u16) {
    put(Op::Fill((x, y, w, h), c));
}

pub(crate) fn rounded(frame: bool, x: i32, y: i32, w: i32, h: i32, r: i32, c: u16) {
    put(Op::Rounded(frame, (x, y, w, h), r, c));
}

pub(crate) fn circle(x: i32, y: i32, r: i32, c: u16) {
    put(Op::Circle(x, y, r, c));
}

pub(crate) fn text(x: i32, base: i32, s: &[u8], f: &'static Font4, fg: u16, bg: u16, y0: i32, y1: i32) {
    put(Op::Text { x, base, s: s.to_vec(), f: f as *const Font4 as usize, fg, bg, y0, y1 });
}

pub(crate) fn mask(x: i32, y: i32, m: &'static Mask4, c: u16, m2: Option<(&'static Mask4, u16)>, bg: u16) {
    put(Op::Mask { x, y, m: m as *const Mask4 as usize, c, m2: m2.map(|(m, c)| (m as *const Mask4 as usize, c)), bg });
}

pub(crate) fn icon(x: i32, y: i32, alt: bool, code: u8, c: u16, bg: u16) {
    put(Op::Icon { x, y, alt, code, c, bg });
}

pub(crate) fn region(x: i32, y: i32, w: i32, h: i32, bg: u16) {
    REC.with(|r| {
        if let Some(r) = &mut *r.borrow_mut() {
            r.regions.push((x, y, w, h));
        }
    });
    AT.with(|a| a.set(None)); // (its caller isn't known here)
    put(Op::Region((x, y, w, h), bg));
}

/// The panel a frame is drawn into: the primitives are taken above, pixels written directly here.
struct Listen;

impl Panel for Listen {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        put(Op::Raw((x0, y0, x1 - x0 + 1, y1 - y0 + 1), Vec::new()));
    }
    fn push(&mut self, c: u16, n: u32) {
        self.push_buf(&std::vec![c; n as usize]);
    }
    fn push_buf(&mut self, px: &[u16]) {
        REC.with(|r| {
            if let Some(Item { op: Op::Raw(_, v), .. }) = r.borrow_mut().as_mut().and_then(|r| r.items.last_mut()) {
                v.extend_from_slice(px);
            }
        });
    }
    fn offscreen(&self) -> bool {
        true
    }
    fn rec(&mut self) -> Option<&mut dyn crate::canvas::Record> {
        Some(self)
    }
}

/// Only a region's end comes here as bytes (canvas.rs's `region`).
impl crate::canvas::Record for Listen {
    fn put(&mut self, _: &[u8]) {
        REC.with(|r| {
            if let Some(r) = &mut *r.borrow_mut() {
                r.regions.pop();
            }
        });
    }
    fn fail(&mut self) {}
}

/// `FERRITE_DRAWN=FILE`: every state the host tests draw is written there (the screen with its own state as `Debug`
/// gives it, the theme, the layout, a toast or the quick menu over it), each once a test: what the suite never draws is
/// what isn't in it. Whether the check is on or not.
pub fn drawn(say: &dyn Fn(&mut dyn core::fmt::Write) -> core::fmt::Result) {
    if AGES.with(|a| a.get()) {
        let mut s = String::new();
        let _ = say(&mut s);
        let (screen, over) = s.split_once(" toast ").unwrap_or((&s, ""));
        PAST.with(|p| {
            let mut p = p.borrow_mut();
            if p.screen != screen {
                *p = Past { screen: String::from(screen), ..Default::default() };
            }
            p.over = String::from(over);
        });
    }
    std::thread_local! {
        static FILE: Option<std::ffi::OsString> = std::env::var_os("FERRITE_DRAWN");
        static STATES: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
    }
    let Some(path) = FILE.with(|f| f.clone()) else { return };
    let mut s = String::new();
    let _ = say(&mut s);
    if STATES.with(|d| d.borrow_mut().insert(s.clone())) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = f.write_all(std::format!("{s} | {}\n", std::thread::current().name().unwrap_or("")).as_bytes());
        }
    }
}

/// Checks a whole screen: `draw` draws it from blank into the panel given. Nothing when the check is off
/// ([`crate::clipcheck::start`]) or this very screen was checked already.
pub fn frame(draw: impl FnOnce(&mut dyn Panel)) {
    if !crate::clipcheck::on() || OFF.with(|o| o.get()) {
        return;
    }
    let (cover, allow) = (COVER.with(|c| c.replace(0)), ALLOW.with(|a| a.replace(0)));
    REC.with(|r| *r.borrow_mut() = Some(Rec::default()));
    rules::clear();
    draw(&mut Listen);
    let rec = std::rc::Rc::new(REC.with(|r| r.borrow_mut().take()).unwrap_or_default());
    COVER.with(|c| c.set(cover));
    ALLOW.with(|a| a.set(allow));
    use core::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (crate::theme::get(), crate::theme::color()).hash(&mut h);
    rec.items.iter().for_each(|i| (&i.op, i.part).hash(&mut h));
    let ops = h.finish();
    let px = SEEN.with(|s| s.borrow().get(&ops).copied()).unwrap_or_else(|| {
        let b = Board::painted(&rec.items);
        let before = crate::clipcheck::count();
        b.judge();
        b.rules();
        shot(&b.px, before);
        let px = hash(&b.px);
        SEEN.with(|s| s.borrow_mut().insert(ops, px));
        px
    });
    if AGES.with(|a| a.get()) {
        PAST.with(|p| {
            let mut p = p.borrow_mut();
            // (one of the last few shown again, as the meter's: kept already)
            if !p.frames.iter().rev().take(8).any(|f| f.0 == p.over && f.1 == px) {
                if p.frames.len() == PAST_FRAMES {
                    p.frames.remove(0);
                }
                let over = p.over.clone();
                p.frames.push((over, px, rec.clone(), Default::default()));
            }
        });
    }
    LAST.with(|l| *l.borrow_mut() = Some((rec, px)));
}

/// `FERRITE_OVERLAP_SHOTS=DIR`: a frame with new findings (from number `before` on) saved as `DIR/<n>.ppm`, the findings in
/// `DIR/<n>.txt`.
fn shot(px: &[u16], before: usize) {
    #[cfg(not(target_os = "none"))]
    if let Some(d) = std::env::var_os("FERRITE_OVERLAP_SHOTS") {
        let new = crate::clipcheck::since(before);
        if new.is_empty() {
            return;
        }
        let dir = std::path::Path::new(&d);
        let name = std::format!("{:016x}", hash(px));
        let mut out = std::format!("P6 {W} {H} 255\n").into_bytes();
        px.iter().for_each(|&c| out.extend([((c >> 11) * 255 / 31) as u8, (((c >> 5) & 63) * 255 / 63) as u8, ((c & 31) * 255 / 31) as u8]));
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(std::format!("{name}.ppm")), out);
        let _ = std::fs::write(dir.join(std::format!("{name}.txt")), new);
    }
}

/// The frames drawn from blank of the screen that is up, in the state it is in, each with what was over it.
#[derive(Default)]
struct Past {
    screen: String,
    over: String,
    frames: Vec<PastFrame>,
}

/// What was over it, its pixels' hash, what drew it, and once they were asked for the pixels and which are a popup's.
type PastFrame = (String, u64, std::rc::Rc<Rec>, std::cell::OnceCell<(Vec<u16>, Vec<bool>)>);

/// How many frames of a screen are kept.
const PAST_FRAMES: usize = 90;

/// While time passes (the simulator): a value may wait for its next redraw (an age, by the minute), so the panel may
/// have a line as an earlier frame of the same state had it, where nothing lay over that line, or the same popup as now.
/// A page's, a row's or a popup's leftovers are still found: their state was another, or their pixels the popup's.
pub fn ages_wait() {
    AGES.with(|a| a.set(true));
    PAST.with(|p| *p.borrow_mut() = Past::default());
}

/// Whether the panel's row `y`, where it is stale (`xs`, first and last) and a little around it, is an earlier frame's.
fn waits(px: &[u16], y: i32, xs: (i32, i32)) -> bool {
    let (a, b) = ((y * W + (xs.0 - 8).max(0)) as usize, (y * W + (xs.1 + 8).min(W - 1)) as usize);
    PAST.with(|p| {
        let p = p.borrow();
        p.frames.iter().any(|(over, _, rec, f)| {
            let (was, covered) = f.get_or_init(|| {
                let b = Board::painted(&rec.items);
                let covered = b.own.iter().map(|o| o.k != NONE && rec.items[o.k].cover != 0).collect();
                (b.px, covered)
            });
            was[a..=b] == px[a..=b] && (*over == p.over || over.starts_with(NOTHING_OVER) || !covered[a..=b].contains(&true))
        })
    })
}

/// [`crate::widgets::overlap_state`]'s end with no toast and no quick menu up.
const NOTHING_OVER: &str = "0 menu 0";

/// The last screen checked is forgotten: a panel that isn't its own is about to be drawn on ([`left`] and [`differs`]
/// look at nothing until the next [`frame`]).
pub fn forget() {
    LAST.with(|l| *l.borrow_mut() = None);
}

/// A screen's pixels hashed.
fn hash(px: &[u16]) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    px.hash(&mut h);
    h.finish()
}

/// Whether there is a [`frame`] to compare with since [`forget`].
pub fn drew() -> bool {
    LAST.with(|l| l.borrow().is_some())
}

/// Whether `px` (the panel, W x H) isn't the screen [`frame`] just drew from blank, but for the rows `skip` (first, end).
pub fn differs(px: &[u16], skip: Option<(u16, u16)>) -> bool {
    LAST.with(|l| l.borrow().as_ref().is_some_and(|(rec, want)| hash(px) != *want && !stale(rec, px, skip).1.is_empty()))
}

/// The items painted again, and the pixels of `px` that aren't theirs.
fn stale<'a>(rec: &'a Rec, px: &[u16], skip: Option<(u16, u16)>) -> (Board<'a>, Vec<(i32, i32)>) {
    let b = Board::painted(&rec.items);
    let rows = skip.map_or(0..0, |(a, b)| a as i32..b as i32);
    let mut off: Vec<(i32, i32)> = (0..W * H).filter(|&i| px[i as usize] != b.px[i as usize] && !rows.contains(&(i / W))).map(|i| (i % W, i / W)).collect();
    if AGES.with(|a| a.get()) && !off.is_empty() {
        let row = |y| off.iter().filter(|p| p.1 == y).fold((W, -1), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let ok: std::collections::HashSet<i32> = (0..H).filter(|&y| row(y).1 >= 0 && waits(px, y, row(y))).collect();
        off.retain(|p| !ok.contains(&p.1));
    }
    (b, off)
}

/// After a render, where [`differs`] still says so once the screen had its next frame (some parts redraw then): the
/// pixels left over from an earlier frame, or cut and not drawn again, are noted; their rows, first and last.
pub fn left(px: &[u16], skip: Option<(u16, u16)>) -> Option<(i32, i32)> {
    let (rec, want) = LAST.with(|l| l.borrow_mut().take())?;
    if hash(px) == want {
        return None;
    }
    let (b, off) = stale(&rec, px, skip);
    if off.is_empty() {
        return None;
    }
    #[cfg(not(target_os = "none"))]
    if let Some(d) = std::env::var_os("FERRITE_OVERLAP_DUMP") {
        // the panel, then the screen drawn from blank, RGB565 little-endian
        let raw = |p: &[u16]| p.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>();
        let n = std::thread::current().name().unwrap_or("x").replace("::", "-");
        let _ = std::fs::write(std::path::Path::new(&d).join(std::format!("{n}-{}.raw", rec.items.len())), [raw(px), raw(&b.px)].concat());
    }
    let (x0, y0, x1, y1) = bounds(&off);
    // what should be there
    let k = off.iter().map(|&(x, y)| b.own[(y * W + x) as usize].k).find(|&k| k != NONE);
    let over = k.map_or(String::from("the blank screen"), |k| name(&rec.items[k]));
    crate::clipcheck::found("left", std::format!("an earlier frame's pixels over {over}, at x {x0}..{x1}, y {y0}..{y1}"), off.len() as i32, k.and_then(|k| rec.items[k].site.or(rec.items[k].at)));
    Some((y0, y1))
}

fn bounds(px: &[(i32, i32)]) -> Rect {
    px.iter().fold((W, H, 0, 0), |(a, b, c, d), &(x, y)| (a.min(x), b.min(y), c.max(x), d.max(y)))
}

/// What a primitive is, to what covers it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// The screen's or a region's background: may be drawn over.
    Ground,
    /// A box, a bar, a picture: drawn on, but not nicked by a text's background.
    Shape,
    /// 1 or 2 px wide: a frame, a rule, a tick.
    Line,
    Text,
    Icon,
}

/// A primitive's pixels, one at a time, in drawing order.
struct Cap<'a>(Rect, (i32, i32), &'a mut dyn FnMut(i32, i32, u16));

impl Panel for Cap<'_> {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.0 = (x0, y0, x1, y1);
        self.1 = (x0, y0);
    }
    fn push(&mut self, c: u16, n: u32) {
        for _ in 0..n {
            let (x, y) = self.1;
            if (0..W).contains(&x) && (0..H).contains(&y) {
                self.2(x, y, c);
            }
            self.1 = if x + 1 > self.0 .2 { (self.0 .0, y + 1) } else { (x + 1, y) };
        }
    }
    fn push_buf(&mut self, px: &[u16]) {
        px.iter().for_each(|&c| self.push(c, 1));
    }
    fn offscreen(&self) -> bool {
        true
    }
}

/// The distance between two colours: 0 to 93.
fn dist(a: u16, b: u16) -> i32 {
    let ch = |c: u16| [(c >> 11) as i32, ((c >> 6) & 31) as i32, (c & 31) as i32];
    ch(a).iter().zip(ch(b)).map(|(a, b)| (a - b).abs()).sum()
}

/// A pixel's state: which primitive painted it last, and whether as clear ink (not a text's background, nor the faint
/// edge of a letter).
#[derive(Clone, Copy)]
struct Own {
    k: usize,
    ink: bool,
    paper: bool,
}

const NONE: usize = usize::MAX;

struct Board<'a> {
    items: &'a [Item],
    px: Vec<u16>,
    own: Vec<Own>,
    kind: Vec<Kind>,
    /// Each text's or icon's background as drawn.
    paper: Vec<u16>,
    ink: Vec<u16>,
    painted: Vec<u32>,
    /// Each primitive's pixels but a background's: inside its region, and cut by the region's edge.
    cut: Vec<(u32, u32)>,
    /// (covered, by) -> the pixels lost.
    lost: BTreeMap<(usize, usize), Vec<(i32, i32)>>,
    nick: BTreeMap<(usize, usize), Vec<(i32, i32)>>,
    /// A text's clear ink outside the rows it may paint.
    rows: BTreeMap<usize, Vec<(i32, i32)>>,
}

impl<'a> Board<'a> {
    fn new(items: &'a [Item]) -> Self {
        let n = (W * H) as usize;
        Board {
            items,
            px: std::vec![0; n],
            own: std::vec![Own { k: NONE, ink: false, paper: false }; n],
            kind: items.iter().map(kind).collect(),
            paper: Vec::new(),
            ink: Vec::new(),
            painted: Vec::new(),
            cut: std::vec![(0, 0); items.len()],
            lost: BTreeMap::new(),
            nick: BTreeMap::new(),
            rows: BTreeMap::new(),
        }
    }

    /// All of `items` painted, in order.
    fn painted(items: &'a [Item]) -> Self {
        let mut b = Board::new(items);
        (0..items.len()).for_each(|k| b.paint(k));
        b
    }

    fn paint(&mut self, k: usize) {
        use crate::theme::{ink_on, map, map_bg};
        let it = &self.items[k];
        let (bg, fg) = match it.op {
            Op::Text { fg, bg, .. } => (map_bg(bg), ink_on(map(fg), map_bg(bg))),
            Op::Mask { c, bg, .. } | Op::Icon { c, bg, .. } => (map_bg(bg), ink_on(map(c), map_bg(bg))),
            _ => (0, 0),
        };
        self.paper.push(bg);
        self.ink.push(fg);
        self.painted.push(0);
        let lettered = matches!(self.kind[k], Kind::Text | Kind::Icon);
        let full = dist(fg, bg);
        let clip = it.clip;
        let cut = &mut self.cut[k];
        let mut each = |x: i32, y: i32, c: u16| {
            let out = clip.is_some_and(|(a, b, w, h)| x < a || y < b || x >= a + w || y >= b + h);
            if !lettered || c != bg {
                *(if out { &mut cut.1 } else { &mut cut.0 }) += 1;
            }
            if out {
                return; // cut by its region's edge
            }
            let i = (y * W + x) as usize;
            let paper = lettered && c == bg;
            // clear ink: 2/5 of the way from the background to the text's colour (a letter's faint edge isn't)
            let ink = !lettered || dist(c, bg) * 5 >= full * 2;
            let (was, o) = (self.px[i], self.own[i]);
            if was == c && paper {
                return; // the background already there: the pixel stays whose it was
            }
            if was != c && o.k != NONE {
                match self.kind[o.k] {
                    Kind::Text | Kind::Icon | Kind::Line if o.ink => self.lost.entry((o.k, k)).or_default().push((x, y)),
                    Kind::Shape if paper => self.nick.entry((o.k, k)).or_default().push((x, y)),
                    _ => {}
                }
            }
            self.painted[k] += 1;
            self.px[i] = c;
            self.own[i] = Own { k, ink: ink && !paper, paper };
        };
        let mut cap = Cap((0, 0, 0, 0), (0, 0), &mut each);
        // SAFETY: every pointer was recorded from a `&'static` font or mask just before.
        let font = |f: usize| unsafe { &*(f as *const Font4) };
        let m4 = |m: usize| unsafe { &*(m as *const Mask4) };
        match &it.op {
            Op::Fill((x, y, w, h), c) | Op::Region((x, y, w, h), c) => cap.fill(*x, *y, *w, *h, *c),
            Op::Rounded(true, (x, y, w, h), r, c) => cap.frame_r(*x, *y, *w, *h, *r, *c),
            Op::Rounded(false, (x, y, w, h), r, c) => cap.fill_r(*x, *y, *w, *h, *r, *c),
            Op::Circle(x, y, r, c) => cap.circle(*x, *y, *r, *c),
            Op::Text { x, base, s, f, fg, bg, y0, y1 } => {
                cap.text4_rows(*x, *base, s, font(*f), *fg, *bg, *y0, *y1);
            }
            Op::Mask { x, y, m, c, m2, bg } => cap.mask4(*x, *y, m4(*m), *c, m2.map(|(m, c)| (m4(m), c)), *bg),
            Op::Icon { x, y, alt, code, c, bg } => cap.sym_icon(*x, *y, *alt, *code, *c, *bg),
            Op::Raw((x, y, w, h), v) => {
                cap.window(*x, *y, x + w - 1, y + h - 1);
                cap.push_buf(v);
            }
        }
        // the letters' own rows, whatever the text was given (a part of the screen drawn again cuts on purpose: the
        // parts beside it have the rest)
        if let Op::Text { x, base, s, f, fg: c, bg: b, y0, y1 } = &it.op {
            let (top, end) = clip.filter(|_| !it.part).map_or((*y0, *y1), |(_, y, _, h)| ((*y0).max(y), (*y1).min(y + h)));
            let mut out = Vec::new();
            let mut each = |x: i32, y: i32, c: u16| {
                if (y < top || y >= end) && c != bg && dist(c, bg) * 5 >= full * 2 {
                    out.push((x, y));
                }
            };
            Cap((0, 0, 0, 0), (0, 0), &mut each).text4(*x, *base, s, font(*f), *c, *b);
            if !out.is_empty() {
                self.rows.insert(k, out);
            }
        }
    }

    fn covered(&self, x: i32, y: i32, under: u32) -> bool {
        let k = self.own[(y * W + x) as usize].k;
        k != NONE && self.items[k].cover != 0 && self.items[k].cover != under
    }

    /// Whether `by` may cover `k`: something meant to cover the screen, or parts of a drawing that said so.
    fn meant(&self, k: usize, by: usize) -> bool {
        let (a, b) = (&self.items[k], &self.items[by]);
        (a.ok != 0 && a.ok == b.ok) || (b.cover != 0 && a.cover != b.cover)
    }

    fn judge(&self) {
        // each primitive's clear ink still on the screen
        let mut left = std::vec![0u32; self.items.len()];
        for o in &self.own {
            if o.k != NONE && o.ink {
                left[o.k] += 1;
            }
        }
        for (&(k, by), px) in &self.lost {
            let plain = |i: usize| matches!(self.items[i].op, Op::Fill(..)) && self.kind[i] == Kind::Line;
            if self.meant(k, by) || (plain(k) && plain(by)) {
                continue;
            }
            // what a popup covers anyway doesn't show
            let px: Vec<_> = px.iter().copied().filter(|&(x, y)| !self.covered(x, y, self.items[k].cover)).collect();
            if px.is_empty() {
                continue;
            }
            match (left[k], self.kind[k]) {
                (0, Kind::Text) => self.note("hidden", k, by, &px),
                (0, _) => {}
                _ => self.note("over", k, by, &px),
            }
        }
        for (&k, px) in &self.rows {
            // (in the 12 px rows a slash's tip, one row over the capitals, isn't seen gone)
            let tip = !crate::fonts::LARGE && px.len() <= 2 && px.iter().all(|p| p.1 == px[0].1);
            if left[k] > 0 && self.items[k].ok == 0 && !tip {
                self.note("rows", k, k, px);
            }
        }
        for (k, it) in self.items.iter().enumerate() {
            let (Op::Rounded(_, (x, y, w, h), ..), Some((cx, cy, cw, ch))) = (&it.op, it.clip) else { continue };
            // (a box wholly outside its region draws nothing; one the region only leaves a part of lost an edge)
            let cut = *x < cx || *y < cy || x + w > cx + cw || y + h > cy + ch;
            if cut && left[k] > 0 && it.ok == 0 && !it.part {
                self.note("edge", k, k, &[(cx, cy), (cx + cw - 1, cy + ch - 1)]);
            }
        }
        for (k, it) in self.items.iter().enumerate() {
            if let ((0, 1..), Some((x, y, w, h)), false) = (self.cut[k], it.clip, it.part) {
                self.note("out", k, k, &[(x, y), (x + w - 1, y + h - 1)]);
            }
        }
        for (&(k, by), px) in &self.nick {
            // a text on a box of its own colour (a picked cell, a key cap): all of its background is on the shape
            if self.meant(k, by) || px.len() as u32 * 10 >= self.painted[by] * 6 {
                continue;
            }
            let px: Vec<_> = px.iter().copied().filter(|&(x, y)| !self.covered(x, y, self.items[k].cover)).collect();
            if !px.is_empty() && left[k] > 0 {
                self.note("nick", k, by, &px);
            }
        }
        let mut touch: BTreeMap<(usize, usize), Vec<(i32, i32)>> = BTreeMap::new();
        for y in 0..H {
            for x in 0..W {
                let o = self.own[(y * W + x) as usize];
                if o.k == NONE || !o.ink || self.kind[o.k] != Kind::Text {
                    continue;
                }
                for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if !(0..W).contains(&nx) || !(0..H).contains(&ny) {
                        continue;
                    }
                    let i = (ny * W + nx) as usize;
                    let n = self.own[i];
                    // (a text going on in the next part drawn: itself)
                    if n.k != NONE && self.items[o.k].part && self.items[o.k].op == self.items[n.k].op {
                        continue;
                    }
                    if n.k == o.k || n.k == NONE || n.paper || !n.ink || self.kind[n.k] == Kind::Ground {
                        continue;
                    }
                    // against something its own background doesn't show around it
                    if dist(self.px[i], self.paper[o.k]) * 4 < dist(self.ink[o.k], self.paper[o.k]) || self.meant(n.k, o.k) || self.meant(o.k, n.k) {
                        continue;
                    }
                    touch.entry((o.k, n.k)).or_default().push((x, y));
                }
            }
        }
        for (k, by, x) in self.close(&left) {
            if !touch.contains_key(&(k, by)) && !touch.contains_key(&(by, k)) {
                let Op::Text { base, .. } = self.items[k].op else { continue };
                self.note("close", k, by, &[(x, base)]);
            }
        }
        for (&(k, by), px) in &touch {
            if self.kind[by] == Kind::Text && k > by && touch.contains_key(&(by, k)) {
                continue; // the pair, noted once
            }
            // a slash's tip; an i's dot under the 12 px rows' rule; two tight rows, each of which said so
            let dot = !crate::fonts::LARGE && px.len() == 2 && matches!(self.items[by].op, Op::Fill((_, _, _, 1), _));
            if px.len() == 1 || dot || (self.items[k].ok != 0 && self.items[by].ok != 0) {
                continue;
            }
            self.note("touch", k, by, px);
        }
    }

    /// Two texts on one line with less than 2 px between them and no space: read as one word ("Marker1296.000"). One
    /// widget's own parts (a frequency's big and small digits) are its business.
    fn close(&self, left: &[u32]) -> Vec<(usize, usize, i32)> {
        // each text's letters from where to where, its baseline
        let span = |k: usize| match &self.items[k].op {
            Op::Text { x, base, s, f, .. } if left[k] > 0 && !s.is_empty() => {
                // SAFETY: recorded from a `&'static` font just before.
                let f = unsafe { &*(*f as *const Font4) };
                let w = |s: &[u8]| crate::gfx::text4_width(s, f);
                let t = s.trim_ascii_start();
                if t.first() == Some(&b',') {
                    return None; // it goes on from the text before it
                }
                Some((x + w(s) - w(t), x + w(s.trim_ascii_end()), *base))
            }
            _ => None,
        };
        let texts: Vec<_> = (0..self.items.len()).filter_map(|k| span(k).map(|s| (k, s))).collect();
        let mut v = Vec::new();
        for &(a, (_, end, base)) in &texts {
            for &(b, (x, _, base_b)) in &texts {
                let one = self.items[a].site.is_some() && self.items[a].site.map(|l| (l.file(), l.line())) == self.items[b].site.map(|l| (l.file(), l.line()));
                if a != b && (0..2).contains(&(x - end)) && (base - base_b).abs() <= 2 && !one && !self.meant(a, b) && !self.meant(b, a) {
                    v.push((a, b, x));
                }
            }
        }
        v
    }

    fn note(&self, kind: &'static str, k: usize, by: usize, px: &[(i32, i32)]) {
        let (a, b, c, d) = bounds(px);
        let verb = match kind {
            "touch" => "against",
            "close" => "run into",
            "nick" => "cut by the background of",
            _ => "under",
        };
        if kind == "rows" {
            let text = std::format!("{} without rows {b}..{d}, at x {a}..{c}", name(&self.items[k]));
            return crate::clipcheck::found(kind, text, px.len() as i32, self.items[k].site.or(self.items[k].at));
        }
        if matches!(kind, "edge" | "out") {
            let text = std::format!("{} past its region x {a}..{c}, y {b}..{d}", name(&self.items[k]));
            return crate::clipcheck::found(kind, text, 1, self.items[k].site.or(self.items[k].at));
        }
        let text = std::format!("{} {verb} {}, at x {a}..{c}, y {b}..{d}", name(&self.items[k]), name(&self.items[by]));
        crate::clipcheck::found(kind, text, px.len() as i32, self.items[by].site.or(self.items[by].at));
    }
}

fn kind(i: &Item) -> Kind {
    match &i.op {
        Op::Region(..) => Kind::Ground,
        Op::Fill((_, _, w, h), c) => match (*w).min(*h) {
            ..=2 => Kind::Line,
            _ if *c == crate::gfx::BG => Kind::Ground,
            _ => Kind::Shape,
        },
        Op::Rounded(true, ..) | Op::Circle(..) => Kind::Line,
        Op::Rounded(false, ..) | Op::Raw(..) => Kind::Shape,
        Op::Text { .. } => Kind::Text,
        Op::Mask { .. } | Op::Icon { .. } => Kind::Icon,
    }
}

fn name(i: &Item) -> String {
    let what = match &i.op {
        Op::Fill((x, y, w, h), c) => std::format!("the fill {x},{y} {w}x{h} #{c:04X}"),
        Op::Region((x, y, w, h), _) => std::format!("the region {x},{y} {w}x{h}"),
        Op::Rounded(f, (x, y, w, h), _, c) => std::format!("the {} {x},{y} {w}x{h} #{c:04X}", if *f { "frame" } else { "box" }),
        Op::Circle(x, y, r, _) => std::format!("the circle {x},{y} r {r}"),
        Op::Text { s, x, base, .. } => std::format!("{:?} ({x},{base})", String::from_utf8_lossy(s)),
        Op::Mask { x, y, .. } | Op::Icon { x, y, .. } => std::format!("the icon at {x},{y}"),
        Op::Raw((x, y, w, h), _) => std::format!("the pixels {x},{y} {w}x{h}"),
    };
    match i.at {
        Some(l) => std::format!("{what} [{}:{}]", l.file().rsplit('/').next().unwrap_or(""), l.line()),
        None => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::{BODY, INK_DOWN, INK_UP};
    use crate::gfx::{BG, BLUE, LINE, SUB, SURFACE, TEXT};
    use crate::widgets as w;

    /// The kinds a drawing gives, each once, sorted.
    fn kinds(draw: impl FnOnce(&mut crate::canvas::Band<'_>)) -> Vec<&'static str> {
        crate::clipcheck::start();
        frame(|p| {
            p.fill(0, 0, W, H, BG);
            draw(&mut crate::canvas::direct(p));
        });
        let mut k: Vec<_> = crate::clipcheck::raw().iter().map(|c| c.kind).collect();
        crate::clipcheck::stop();
        k.sort_unstable();
        k.dedup();
        k
    }

    /// A line's own rows: its letters', none of the next line's.
    fn line(p: &mut impl Panel, x: i32, base: i32, s: &[u8]) {
        p.text4_rows(x, base, s, &BODY, TEXT, BG, base - INK_UP, base + INK_DOWN);
    }

    /// A page drawn in strips (the map): its circles are known, and a text over the edge of two strips is one text; a
    /// strip that isn't drawn as a part, or a text that isn't in the next one, is still a cut.
    #[test]
    fn strips() {
        let strip = |p: &mut dyn Panel, y: i32, part: bool, s: &[u8]| {
            let draw = |b: &mut crate::canvas::Band<'_>| {
                b.circle(180, 60, 30, LINE);
                b.text4_rows(10, 60, s, &BODY, TEXT, BG, 60 - INK_UP, 60 + INK_DOWN);
            };
            let p = &mut crate::canvas::direct(p);
            if part {
                crate::canvas::banded_part(p, 0, y, W, 20, BG, draw)
            } else {
                crate::canvas::banded(p, 0, y, W, 20, BG, draw)
            }
        };
        let kinds = |part: bool, second: &[u8]| {
            crate::clipcheck::start();
            frame(|p| {
                p.fill(0, 0, W, H, BG);
                strip(p, 35, part, b"Hills");
                strip(p, 55, part, second);
            });
            let mut v: Vec<_> = crate::clipcheck::raw().iter().map(|c| c.kind).collect();
            v.sort();
            v.dedup();
            v
        };
        assert_eq!(kinds(true, b"Hills"), [""; 0]);
        assert_eq!(kinds(false, b"Hills"), ["rows", "touch"]);
        assert_eq!(kinds(true, b"HHHHH"), ["touch"]);
    }

    /// Text on its own, on a box, on a picked cell and two lines a step apart: nothing to say.
    #[test]
    fn clean() {
        assert!(kinds(|p| {
            line(p, 8, 40, b"Repeater gypq");
            line(p, 8, 64, b"Offset, step");
            p.fill_r(8, 80, 120, 30, 3, SURFACE);
            p.frame_r(8, 80, 120, 30, 3, LINE);
            p.text4_rows(16, 100, b"In a box", &BODY, TEXT, SURFACE, 82, 108);
            p.fill(8, 120, 1, 40, LINE);
            p.fill(4, 140, 20, 1, LINE); // plain rules may cross
        })
        .is_empty());
    }

    /// The faults of Dec 22, 2026, each in small: a line's box over the descenders above it, a heading's box over a
    /// frame, a label's box over a bar's edge, a box over a row, a text against a meter, a text cut by its rows.
    #[test]
    fn each_kind_fires() {
        assert_eq!(kinds(|p| {
            line(p, 8, 40, b"gypq");
            p.text4(8, 40 + BODY.ascent as i32, b"Next", &BODY, TEXT, BG);
        }), ["over"]);
        assert_eq!(kinds(|p| {
            p.frame_r(8, 40, 200, 60, 3, LINE);
            p.text4(16, 40 + INK_UP, b"Mode", &BODY, TEXT, BG);
        }), ["over"]);
        assert_eq!(kinds(|p| {
            p.fill(8, 30, 200, 10, BLUE);
            p.text4(8, 38 + BODY.ascent as i32, b"14.000", &BODY, SUB, BG);
        }), ["nick"]);
        assert_eq!(kinds(|p| {
            line(p, 40, 60, b"From GPS");
            p.fill_r(8, 30, 200, 60, 3, SURFACE);
        }), ["hidden"]);
        assert_eq!(kinds(|p| {
            line(p, 40, 60, b"Hold");
            p.fill(40, 60, 40, 6, BLUE);
        }), ["touch"]);
        assert_eq!(kinds(|p| {
            p.text4_rows(8, 60, b"gypq", &BODY, TEXT, BG, 40, 61);
        }), ["rows"]);
        assert_eq!(kinds(|p| {
            let x = p.text4(8, 60, b"Marker", &BODY, SUB, BG);
            p.text4(8 + x, 60, b"1296.000", &BODY, TEXT, BG);
        }), ["close"]);
        // the same cut by a region's edge
        assert_eq!(kinds(|p| crate::canvas::banded(p, 0, 40, W, 21, BG, |p| {
            line(p, 8, 60, b"gypq");
        })), ["rows"]);
        // a label under its region's last row: never seen
        assert_eq!(kinds(|p| crate::canvas::banded(p, 0, 40, W, 30, BG, |p| line(p, 8, 100, b"open"))), ["out"]);
        // a tag one row taller than its region
        assert_eq!(kinds(|p| crate::canvas::banded(p, 0, 40, W, 20, BG, |p| p.frame_r(8, 41, 60, 20, 1, LINE))), ["boxcut", "edge"]);
    }

    /// What means to cover doesn't fail, what is around it still does.
    #[test]
    fn guards() {
        assert!(kinds(|p| {
            line(p, 40, 60, b"From GPS");
            let _box = w::over_screen();
            p.fill_r(8, 30, 200, 60, 3, SURFACE);
            p.text4_rows(16, 60, b"Sure?", &BODY, TEXT, SURFACE, 40, 70);
        }).is_empty());
        assert!(kinds(|p| {
            let _dial = w::overlap_ok();
            p.fill(20, 20, 60, 2, LINE);
            p.text4(30, 26, b"N", &BODY, TEXT, BG);
        }).is_empty());
        // a text under one guard over a text outside it
        assert_eq!(kinds(|p| {
            line(p, 30, 26, b"Outside");
            let _dial = w::overlap_ok();
            p.fill(20, 20, 60, 2, LINE);
        }), ["over"]);
        // inside the covering box the texts are checked as ever
        assert_eq!(kinds(|p| {
            let _box = w::over_screen();
            p.fill_r(8, 30, 200, 60, 3, SURFACE);
            p.text4_rows(16, 60, b"Sure?", &BODY, TEXT, SURFACE, 40, 70);
            p.fill(16, 55, 100, 2, LINE);
        }), ["over"]);
    }

    /// Pixels an earlier frame left on the panel, and the rows a screen says hold the past.
    #[test]
    fn leftovers() {
        let mut fb = crate::fb::FrameBuffer::new();
        let draw = |p: &mut dyn Panel| {
            p.fill(0, 0, W, H, BG);
            line(&mut crate::canvas::direct(p), 8, 40, b"Short");
        };
        let run = |fb: &crate::fb::FrameBuffer, skip| {
            crate::clipcheck::start();
            frame(draw);
            let _ = left(&fb.px, skip);
            let k: Vec<_> = crate::clipcheck::raw().iter().map(|c| c.kind).collect();
            crate::clipcheck::stop();
            k
        };
        draw(&mut fb);
        assert!(run(&fb, None).is_empty());
        fb.fill(100, 90, 3, 1, TEXT);
        assert_eq!(run(&fb, None), ["left"]);
        assert!(run(&fb, Some((90, 91))).is_empty());
    }

    /// While time passes a line may stay as an earlier frame had it, a popup elsewhere on that frame or not; the
    /// popup's own pixels may not.
    #[test]
    fn a_line_waits_a_popup_does_not() {
        let screen = |p: &mut dyn Panel, time: &[u8], popup: bool| {
            p.fill(0, 0, W, H, BG);
            line(&mut crate::canvas::direct(p), 8, 40, time);
            if popup {
                let _box = w::over_screen();
                p.fill(8, 200, 200, 40, SURFACE);
            }
        };
        let run = |keep_popup: bool| {
            crate::clipcheck::start();
            ages_wait();
            drawn(&|f| write!(f, "Log toast 1 menu 0"));
            frame(|p| screen(p, b"19:01", true));
            drawn(&|f| write!(f, "Log toast 0 menu 0"));
            frame(|p| screen(p, b"19:00", false));
            let mut fb = crate::fb::FrameBuffer::new();
            screen(&mut fb, b"19:01", keep_popup);
            let _ = left(&fb.px, None);
            let k: Vec<_> = crate::clipcheck::raw().iter().map(|c| c.kind).collect();
            crate::clipcheck::stop();
            AGES.with(|a| a.set(false));
            k
        };
        assert!(run(false).is_empty());
        assert_eq!(run(true), ["left"]);
    }
}
