//! Host only: the faults where nothing overlaps. [`super`] keeps who owns each pixel; this looks at where the texts
//! ended up: against the screen's edge, their row, their column, their box, and what they were before they were cut.

use super::*;
use crate::font4::Font4;

/// A text as it shows: its item, its clear ink's bounds (inclusive), its cell and baseline.
struct Tx<'a> {
    k: usize,
    ink: Rect,
    /// The cell from its left edge to its end, spaces at either end left out.
    x: i32,
    end: i32,
    base: i32,
    s: &'a [u8],
    f: &'static Font4,
}

/// The least ink a text keeps from the screen's sides (its cell starts 8 px in, DISP-2; a glyph's ink may start a pixel
/// before the 7 its bearing leaves), and from its top and bottom.
const MARGIN: i32 = 7;
/// (the 12 px UI's hint and status bars are laid out 3 px from the edge: its descenders are 3 px long)
const MARGIN_V: i32 = if crate::fonts::LARGE { 3 } else { 2 };
/// Ink this close on a row reads as one word.
const GAP: i32 = 3;

/// How high a font's capitals are.
fn caps(f: &Font4) -> i32 {
    f.glyph('H' as u32).or_else(|| f.glyph('0' as u32)).map_or(f.ascent as i32, |g| -g.y())
}

impl Board<'_> {
    /// Every text that shows whole, by reading order.
    fn texts(&self) -> Vec<Tx<'_>> {
        let n = self.items.len();
        let mut ink = std::vec![(W, H, -1, -1); n];
        for (i, o) in self.own.iter().enumerate() {
            if o.k != NONE && o.ink {
                let (x, y) = (i as i32 % W, i as i32 / W);
                let b = &mut ink[o.k];
                *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
            }
        }
        let mut lost = std::vec![false; n];
        self.lost.keys().for_each(|k| lost[k.0] = true);
        let mut v: Vec<_> = (0..n)
            .filter_map(|k| {
                let Op::Text { x, base, s, f, .. } = &self.items[k].op else { return None };
                if ink[k].2 < 0 || lost[k] || s.trim_ascii().is_empty() {
                    return None;
                }
                // SAFETY: recorded from a `&'static` font just before.
                let f = unsafe { &*(*f as *const Font4) };
                let w = |s: &[u8]| crate::gfx::text4_width(s, f);
                let t = s.trim_ascii_start();
                Some(Tx { k, ink: ink[k], x: x + w(s) - w(t), end: x + w(s.trim_ascii_end()), base: *base, s: s.trim_ascii(), f })
            })
            .collect();
        v.sort_by_key(|t| (t.base, t.x));
        v
    }

    fn say(&self, kind: &'static str, t: &Tx, what: String, px: i32) {
        let it = &self.items[t.k];
        crate::clipcheck::found(kind, std::format!("{} {what}", name(it)), px, it.site.or(it.at));
    }

    pub(super) fn rules(&self) {
        let t = self.texts();
        self.margin(&t);
        self.tight(&t);
        self.row(&t);
        self.centre(&t);
        self.boxes();
        self.short(&t);
        self.near(&t);
        self.words(&t);
    }

    /// Two texts from different calls on one line, their letters closer than a word's own gaps read.
    fn near(&self, t: &[Tx]) {
        for a in t {
            for b in t.iter().filter(|b| b.k != a.k && !b.s.starts_with(b",") && (b.base - a.base).abs() <= 2 && b.x - a.end >= 2 && (1..=GAP).contains(&(b.ink.0 - a.ink.2 - 1))) {
                // (one widget's parts are its business, as in `close`)
                let (p, q) = (&self.items[a.k], &self.items[b.k]);
                if self.meant(a.k, b.k) || (p.site.is_some() && p.site.map(|l| (l.file(), l.line())) == q.site.map(|l| (l.file(), l.line()))) {
                    continue;
                }
                self.say("near", a, std::format!("G={} before {}", b.ink.0 - a.ink.2 - 1, name(&self.items[b.k])), b.ink.0 - a.ink.2 - 1);
            }
        }
    }

    /// The RM-08's keys by the names printed on them.
    fn words(&self, t: &[Tx]) {
        if crate::fonts::UI != "rm08" {
            return;
        }
        for a in t {
            let s = String::from_utf8_lossy(a.s);
            // (a check that passed: "OK", "OK (above 12.3 V)", "Supply OK, ..."; in the hint bar "OK" is a key)
            let s = s.strip_prefix("Supply ").unwrap_or(&s);
            let s = if a.base < crate::widgets::HINT_Y { s.strip_prefix("OK").filter(|r| r.is_empty() || r.starts_with(" (") || r.starts_with(',')).unwrap_or(s) } else { s };
            if s.split(|c: char| !c.is_alphanumeric()).any(|w| w == "OK" || w == "BACK") || (s.contains("PTT B") && s != "PTT B") {
                // ("PTT B" alone: the setting's own name, MENU 0 9 1 4, one list on every radio)
                self.say("words", a, String::from("names a key this radio hasn't"), 1);
            }
        }
    }

    fn margin(&self, t: &[Tx]) {
        for a in t {
            let m = a.ink.0.min(W - 1 - a.ink.2);
            if m < MARGIN {
                self.say("margin", a, std::format!("M={m} from the screen's edge"), m);
            }
            let v = a.ink.1.min(H - 1 - a.ink.3);
            if v < MARGIN_V {
                self.say("marginv", a, std::format!("M={v} from the screen's top or bottom"), v);
            }
        }
    }

    /// The colour at (x, y) stands out from a text's background.
    fn mark(&self, x: i32, y: i32, t: &Tx) -> Option<usize> {
        let i = (y * W + x) as usize;
        let o = self.own[i];
        (o.k != NONE && o.k != t.k && o.ink && !matches!(self.kind[o.k], Kind::Ground | Kind::Text) && dist(self.px[i], self.paper[t.k]) * 4 >= dist(self.ink[t.k], self.paper[t.k])).then_some(o.k)
    }

    fn tight(&self, t: &[Tx]) {
        for a in t {
            let (x0, y0, x1, y1) = a.ink;
            let run = |x: i32| if (0..W).contains(&x) { (y0..=y1).filter_map(|y| self.mark(x, y, a)).collect::<Vec<_>>() } else { Vec::new() };
            for (d, x) in [(1, x0 - 2), (1, x1 + 2)] {
                let v = run(x);
                if v.len() as i32 * 2 > y1 - y0 && !self.meant(v[0], a.k) && !self.meant(a.k, v[0]) {
                    self.say("tightx", a, std::format!("G={d} from {}", name(&self.items[v[0]])), d);
                    break;
                }
            }
            // the arrow a later word starts with, closer than half a space ("# changes" and "◀ delete")
            let icon = (2..=1 + crate::fonts::BODY_ADV / 2).find_map(|d| run(x1 + d).first().map(|&k| (d - 1, k)));
            if let Some((d, k)) = icon.filter(|&(_, k)| self.arrow(k, a, t) && !self.meant(k, a.k) && !self.meant(a.k, k)) {
                let (p, q) = (&self.items[a.k], &self.items[k]);
                if p.site.or(p.at).map(|l| (l.file(), l.line())) != q.site.or(q.at).map(|l| (l.file(), l.line())) {
                    self.say("near", a, std::format!("G={d} before {}", name(q)), d);
                }
            }
            for y in [y0 - 2, y1 + 2] {
                // (a tail or a slash alone near it isn't crowded: its row has a few pixels of the text's)
                let row = if y < y0 { y0 } else { y1 };
                let ends = (x0..=x1).filter(|x| self.own[(row * W + x) as usize].k == a.k && self.own[(row * W + x) as usize].ink).count() as i32;
                if !(0..H).contains(&y) || ends * 8 < x1 - x0 {
                    continue;
                }
                // (a box the text is in, or a rule: its row's height; another's box: a fault)
                let v: Vec<_> = (x0..=x1).filter_map(|x| self.mark(x, y, a)).filter(|&k| self.outside(k, a)).collect();
                if v.len() as i32 * 2 > x1 - x0 && !self.meant(v[0], a.k) && !self.meant(a.k, v[0]) {
                    self.say("tighty", a, std::format!("G=1 {} {}", if y < y0 { "under" } else { "over" }, name(&self.items[v[0]])), 1);
                }
            }
        }
    }

    /// Item `k` is a part of an arrow drawn before a text on `a`'s line (not of an icon: the status bar's own gaps).
    fn arrow(&self, k: usize, a: &Tx, t: &[Tx]) -> bool {
        self.items[k].ok == 0 && matches!(self.items[k].op, Op::Fill((x, _, w, h), _) if w.min(h) == 1 && w.max(h) <= 12 && t.iter().any(|b| b.base == a.base && (3..=16).contains(&(b.x - x))))
    }

    /// Item `k` is a box or a frame the text is not in.
    fn outside(&self, k: usize, a: &Tx) -> bool {
        matches!(&self.items[k].op, Op::Rounded(_, (_, y, _, h), ..) if *h > 8 && !(a.base > *y && a.base <= y + h))
    }

    /// Two texts side by side whose baselines are a pixel or two apart.
    fn row(&self, t: &[Tx]) {
        for (i, a) in t.iter().enumerate() {
            for b in &t[i + 1..] {
                let d = b.base - a.base;
                if d > 2 {
                    break;
                }
                let same = core::ptr::eq(a.f, b.f);
                // (the 12 px letters in a 13 px badge or a 15 px tag sit a pixel over their line's: DISP-19's boxes)
                if d < if crate::fonts::LARGE { 1 } else { 2 } || !(a.end <= b.x || b.end <= a.x) || caps(a.f) != caps(b.f) {
                    continue;
                }
                // (the RM-08's: a letter or a word in a badge, a tag or a chip is centred in its own box)
                if crate::fonts::UI == "rm08" && self.own_box(a, b) {
                    continue;
                }
                // side by side: nothing between them on the row
                let (l, r) = if a.end <= b.x { (a, b) } else { (b, a) };
                if self.wall(l, r) {
                    continue;
                }
                self.say("row", a, std::format!("D={d} above {}{}", name(&self.items[b.k]), if same { "" } else { " F" }), d);
            }
        }
    }

    /// Item `k` is a small box round this text (a chip, a badge).
    fn round(&self, k: usize, a: &Tx) -> bool {
        k != NONE && matches!(&self.items[k].op, Op::Rounded(_, (x, y, w, h), ..) if *h < 24 && a.ink.0 >= *x && a.ink.2 < x + w && a.base > *y && a.base <= y + h)
    }

    /// One of the texts stands in a small box (a chip, a badge, a picker's row) that the other isn't in.
    fn own_box(&self, a: &Tx, b: &Tx) -> bool {
        (0..self.items.len()).any(|k| self.round(k, a) != self.round(k, b))
    }

    /// Something other than the ground between two texts on a row.
    fn wall(&self, l: &Tx, r: &Tx) -> bool {
        let y = l.base - caps(l.f) / 2;
        (l.end..r.x).any(|x| {
            let i = (y * W + x) as usize;
            (0..W).contains(&x) && (0..H).contains(&y) && dist(self.px[i], self.paper[l.k]) > 6 && self.own[i].k != l.k && self.own[i].k != r.k && !self.round(self.own[i].k, l) && !self.round(self.own[i].k, r)
        })
    }

    /// A bigger box drawn later lies over a part of box `k` (a popup, a toast).
    fn popup_on(&self, k: usize, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
        self.items[k + 1..].iter().any(|o| matches!(o.op, Op::Rounded(_, (px, py, pw, ph), ..) if pw > w && ph > h && py < y + h && py + ph > y && px < x + w && px + pw > x))
    }

    /// The text stands in a taller box drawn after box `k` and before it: a popup's own, not box `k`'s (the RM-08's
    /// satellite page's wide strip under a popup).
    fn in_popup(&self, k: usize, h: i32, a: &Tx) -> bool {
        let boxes = self.items.get(k + 1..a.k).unwrap_or(&[]);
        boxes.iter().any(|o| matches!(o.op, Op::Rounded(_, (x, y, w, ph), ..) if ph > h && a.ink.0 >= x && a.ink.2 < x + w && a.base - caps(a.f) >= y && a.base <= y + ph))
    }

    /// The one text (or the texts on one line) in a chip or a box, off its middle.
    fn centre(&self, t: &[Tx]) {
        for (k, it) in self.items.iter().enumerate() {
            let Op::Rounded(_, (x, y, w, h), ..) = it.op else { continue };
            // (nor one a popup covers a part of)
            if !(10..=36).contains(&h) || w < 10 || !self.own.iter().any(|o| o.k == k) || self.popup_on(k, (x, y, w, h)) {
                continue;
            }
            let inside: Vec<_> = t.iter().filter(|a| a.ink.0 < x + w && a.ink.2 >= x && a.base - caps(a.f) >= y && a.base <= y + h && !self.in_popup(k, h, a)).collect();
            let Some(a) = inside.first() else { continue };
            if inside.iter().all(|b| (b.base - a.base).abs() <= 1 && caps(b.f) == caps(a.f)) {
                let d = (a.base - caps(a.f) - y) - (y + h - a.base);
                // (10 and more: one line in a box made for two)
                // (a toast or a popup over part of it isn't in it)
                let mid = a.base - caps(a.f) / 2;
                let beside = (x..x + 3).any(|x| (0..W).contains(&x) && (0..H).contains(&mid) && self.own[(mid * W + x) as usize].k == k);
                if (4..8).contains(&d.abs()) && beside {
                    self.say("centrey", a, std::format!("D={d} H={h} in {}", name(it)), d.abs());
                }
            }
            if let ([a], true) = (&inside[..], w < 120) {
                let (l, r) = (a.ink.0 - x, x + w - 1 - a.ink.2);
                if (4..=8).contains(&(l - r).abs()) {
                    self.say("centrex", a, std::format!("L={l} R={r} in {}", name(it)), (l - r).abs());
                }
            }
        }
    }

    /// A small box (a badge, a chip) whose first or last row something later took: it reads as cut off.
    fn boxes(&self) {
        for (k, it) in self.items.iter().enumerate() {
            let Op::Rounded(_, (x, y, w, h), ..) = it.op else { continue };
            if !(10..=36).contains(&h) || !(12..120).contains(&w) || x < 0 || y < 0 || x + w > W || y + h > H {
                continue;
            }
            // (the fill and the frame round it are one box)
            let same = |o: usize| o != NONE && (o == k || matches!(self.items[o].op, Op::Rounded(_, r, ..) if r == (x, y, w, h)));
            let row = |y: i32| (x + 2..x + w - 2).filter(|x| same(self.own[(y * W + x) as usize].k)).count() as i32 * 2 > w;
            let side = |y: i32| same(self.own[(y * W + x) as usize].k) || same(self.own[(y * W + x + w - 1) as usize].k);
            if (y + 2..y + h - 2).all(side) && (!row(y) || !row(y + h - 1)) {
                let lost = if row(y) { y + h - 1 } else { y };
                let by = (x + 2..x + w - 2).rev().map(|x| self.own[(lost * W + x) as usize].k).find(|&o| !same(o)).unwrap_or(NONE);
                // (a popup or a toast over part of the box covers more than its edge)
                let popup = self.items[k + 1..].iter().any(|o| matches!(o.op, Op::Rounded(_, (px, py, pw, ph), ..) if pw > w && ph > h && (py..py + ph).contains(&lost) && px < x + w && px + pw > x));
                if popup || by != NONE && (y + 2..y + h - 2).any(|y| (x..x + w).any(|x| self.own[(y * W + x) as usize].k == by)) {
                    continue;
                }
                let what = std::format!("{} lost its row {lost}{}", name(it), if by == NONE { String::new() } else { std::format!(" to {}", name(&self.items[by])) });
                crate::clipcheck::found("boxcut", what, 1, it.site.or(it.at));
            }
        }
    }

    /// A text shown as the start of a longer one, its end nowhere: a value always, a name where a number, a call or a
    /// unit is cut.
    fn short(&self, t: &[Tx]) {
        CUTS.with(|c| {
            for (whole, cut, name, by) in c.borrow().iter() {
                let rest = whole[cut.len()..].trim_ascii_start();
                let rest = rest.strip_prefix(b",").unwrap_or(rest);
                if rest.trim_ascii().is_empty() {
                    continue;
                }
                let kind = if *name && !cut_value(whole, cut.len()) && !loose(whole, cut) { "fitted" } else { "short" };
                // (among everything drawn: a toast may lie over the second line)
                let on = |a: &Tx, k: usize| matches!(&self.items[k].op, Op::Text { base, s, .. } if k != a.k && *base > a.base - 2 && !s.trim_ascii().is_empty() && rest.trim_ascii().starts_with(s.trim_ascii()));
                let shown = || t.iter().filter(|a| a.s == cut.trim_ascii());
                if shown().any(|a| (0..self.items.len()).any(|k| on(a, k))) {
                    continue; // it goes on in the next line
                }
                if let Some(a) = shown().next() {
                    // (named by who cut it, not by another text that reads the same: a card's big "443.475")
                    let it = &self.items[a.k];
                    let at = if by.file().ends_with("widgets.rs") || by.file().ends_with("text.rs") { it.site.or(it.at) } else { Some(*by) };
                    crate::clipcheck::found(kind, std::format!("{} of {:?}", super::name(it), String::from_utf8_lossy(whole)), rest.len() as i32, at);
                }
            }
        });
    }
}

/// A cut name that says too little: four letters or fewer of a word ("Nort", "Down").
fn loose(whole: &[u8], cut: &[u8]) -> bool {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric());
    cut.len() < 5 && word(whole.get(cut.len()))
}

/// `whole` cut at `n` ends inside a word with a digit, or leaves a number without its unit.
fn cut_value(whole: &[u8], n: usize) -> bool {
    let sep = |b: &u8| *b == b' ';
    let kept = whole[..n].rsplit(sep).next().unwrap_or(b"");
    if kept.len() + whole[n..].iter().take_while(|b| !sep(b)).count() > 16 {
        return false; // a code string, ACARS' "POSN49123W123158,0712,350": its own page has it
    }
    if whole[n..].starts_with(b", ") {
        return false; // a list's first parts, whole
    }
    if whole.get(n) != Some(&b' ') {
        let after = whole[n..].split(sep).next().unwrap_or(b"");
        return kept.iter().chain(after).any(|b| b.is_ascii_digit());
    }
    let number = kept.last().is_some_and(|b| b.is_ascii_digit()) && kept.iter().all(|b| b.is_ascii_digit() || b".,-+".contains(b));
    let next = whole[n..].trim_ascii_start().split(sep).next().unwrap_or(b"");
    number && [&b"MHz"[..], b"kHz", b"Hz", b"MH", b"km", b"km/h", b"mi", b"mph", b"m", b"ft", b"min", b"s", b"h", b"days", b"V", b"W", b"mA", b"dB", b"dBm", b"%"].contains(&next)
}

type Cut = (Vec<u8>, Vec<u8>, bool, &'static core::panic::Location<'static>);

std::thread_local! {
    /// The texts cut to their room on purpose this frame: whole, as cut, and by [`crate::widgets::fit_name`].
    static CUTS: RefCell<Vec<Cut>> = const { RefCell::new(Vec::new()) };
}

/// A text cut to its room ([`crate::widgets::fit`]) while a frame is recorded.
#[track_caller]
pub(crate) fn cut(whole: &[u8], cut: &[u8], name: bool) {
    let by = core::panic::Location::caller();
    if recording() && cut.len() < whole.len() && !cut.trim_ascii().is_empty() {
        CUTS.with(|c| {
            let mut c = c.borrow_mut();
            if !c.iter().any(|(a, b, ..)| a == whole && b == cut) {
                c.push((whole.to_vec(), cut.to_vec(), name, by));
            }
        });
    }
}

pub(super) fn clear() {
    CUTS.with(|c| c.borrow_mut().clear());
}

#[cfg(test)]
mod tests {
    use super::super::frame;
    use super::*;
    use crate::fonts::{BODY, INK_DOWN, INK_UP};
    use crate::gfx::{BG, LINE, SUB, TEXT};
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

    fn line(p: &mut impl Panel, x: i32, base: i32, s: &[u8]) -> i32 {
        p.text4_rows(x, base, s, &BODY, TEXT, BG, base - INK_UP, base + INK_DOWN)
    }

    /// Each kind on the fault it is for, in small.
    #[test]
    fn each_rule_fires() {
        assert_eq!(kinds(|p| _ = line(p, 3, 60, b"HF")), ["margin"]);
        assert_eq!(kinds(|p| _ = line(p, 8, H - 1, b"HF")), ["marginv"]);
        // a mark one clear pixel from the letters (two: nothing to say)
        let at = |gap: i32| kinds(|p| {
            let x = 8 + line(p, 8, 60, b"HHH");
            p.fill(x + gap, 40, 2, 30, TEXT);
        });
        // (each gap once: a screen seen before isn't checked again)
        let last = (-4..5).rev().map(at).find(|k| !k.is_empty()).expect("a gap that fails");
        assert_eq!(last, ["tightx"]);
        // a tag's lower edge one row over the capitals of the line under it, which isn't in it
        assert_eq!(kinds(|p| {
            line(p, 8, 90, b"HHHH");
            let cap = 90 - caps(&BODY);
            p.frame_r(8, cap - 22, 80, 21, 1, SUB);
        }), ["tighty"]);
        // a label and its value two rows apart
        assert_eq!(kinds(|p| {
            line(p, 8, 60, b"Tone");
            line(p, 100, 62, b"88.5");
        }), ["row"]);
        // two texts nearly run together
        let gap = |g: i32| kinds(|p| {
            let x = 8 + line(p, 8, 60, b"WW");
            line(p, x + g, 60, b"WW");
        });
        assert_eq!((0..9).rev().map(gap).find(|k| !k.is_empty()).expect("a gap that fails"), ["near"]);
        // the arrow of a key after a text of another call
        let gap = |g: i32| kinds(|p| {
            let x = 8 + line(p, 8, 60, b"WW");
            crate::widgets::key_line(p, x + g, 200, 60, "\x1b", "delete", BG);
        });
        assert_eq!((0..9).rev().map(gap).find(|k| !k.is_empty()).expect("a gap that fails"), ["near"]);
        // a word low in its chip, and to its left
        assert!(kinds(|p| {
            p.frame_r(8, 40, 100, 30, 2, SUB);
            p.text4_rows(40, 43 + (30 + caps(&BODY)) / 2, b"HHH", &BODY, TEXT, BG, 42, 69);
        }).contains(&"centrey"));
        assert_eq!(kinds(|p| {
            let wd = crate::gfx::text4_width(b"HHH", &BODY) + 12;
            let base = 40 + (24 + caps(&BODY)) / 2;
            p.frame_r(8, 40, wd, 24, 2, SUB);
            p.text4_rows(8 + 3, base, b"HHH", &BODY, TEXT, BG, 42, 63);
        }), ["centrex"]);
    }

    /// Night red: a [`w::field`] on a LINE button draws nothing beside its text (its ground was two outlined boxes).
    #[test]
    fn a_button_in_night_red_is_one_box() {
        crate::theme::set(crate::theme::NIGHT_RED);
        let k = kinds(|p| {
            p.fill_r(6, 40, 228, 24, 2, LINE);
            w::field(p, 16, 208, 42, 62, 57, b"Can't start yet", &w::st(&BODY, SUB, LINE, crate::gfx::Align::Center));
        });
        crate::theme::set(crate::theme::DARK);
        assert_eq!(k, [""; 0]);
    }

    /// `boxcut`: a badge whose last row a rule took.
    #[test]
    fn a_cut_box_shows() {
        let badge = |rule: i32| kinds(|p| {
            w::badge(p, 8, 40, 0, true, BG);
            p.fill(0, rule, W, 1, SUB);
        });
        assert!(badge(40 + w::BADGE - 1).contains(&"boxcut"));
        assert_eq!(badge(40 + w::BADGE + 2), [""; 0]);
    }

    /// `short`: a value or a help text cut to its room fails, a name doesn't, but a call or a unit in one does.
    #[test]
    fn a_cut_shows() {
        let adv = crate::fonts::BODY_ADV;
        let cut = |s: &'static [u8], n: i32| kinds(|p| _ = line(p, 8, 60, w::fit(s, &BODY, n * adv)));
        let name = |s: &'static [u8], n: i32| kinds(|p| _ = line(p, 8, 60, w::fit_name(s, &BODY, n * adv)));
        assert_eq!(cut(b"439.9875", 7), ["short"]);
        assert_eq!(cut(b"439.9875", 8), [""; 0]);
        assert_eq!(cut(b"Club repeater", 6), ["short"]);
        assert_eq!(name(b"Club repeater", 6), ["fitted"]); // (the survey's list, no failure)
        assert_eq!(name(b"Club repeater", 3), ["short"]);
        assert_eq!(name(b"VE3RSB-1", 6), ["short"]);
        assert_eq!(name(b"about 45 min", 8), ["fitted"]); // "about"
        // it goes on in the next text: nothing is lost
        assert!(kinds(|p| {
            let s = b"One line of text and another";
            let a = w::fit(s, &BODY, 9 * adv);
            line(p, 8, 60, a);
            line(p, 8, 90, &s[a.len()..]);
        })
        .is_empty());
    }

    /// [`w::fit_name`] ends at a part or a word that leaves half of the room, with no loose separator.
    #[test]
    fn names_end_cleanly() {
        for n in 8..22 {
            let c = w::fit_name("13 min ago \u{b7} 9 times".as_bytes(), &BODY, n * crate::fonts::BODY_ADV);
            assert!(!c.ends_with("\u{b7}".as_bytes()) && !c.ends_with(b" "), "{n}: {:?}", String::from_utf8_lossy(c));
        }
        let f = |s: &'static str, n: i32| core::str::from_utf8(w::fit_name(s.as_bytes(), &BODY, n * crate::fonts::BODY_ADV)).unwrap();
        assert_eq!(f("Calling 70 cm", 9), "Calling");
        assert_eq!(f("Calling 70 cm", 10), "Calling"); // not "Calling 70"
        assert_eq!(f("012 \u{b7} Repeaters", 13), "012"); // never "012 \u{b7} Repeate"
        assert_eq!(f("012 \u{b7} Rep", 8), "012");
        assert_eq!(f("Ron \u{b7} 5 min \u{b7} via VE3RSB-1", 21), "Ron \u{b7} 5 min");
        assert_eq!(f("Downtown", 4), "Down");
        assert_eq!(f("Downtown", 9), "Downtown");
        assert_eq!(f("Pink Lake", 9), "Pink Lake");
    }
}
