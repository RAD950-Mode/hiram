//! The RT-950 Pro's matrix (stock's code table), debouncing, events and the encoder.
#![allow(clippy::needless_range_loop)]

use std::cell::RefCell;
use std::rc::Rc;
use keypad::{Encoder, Event, Keys, Matrix, NONE};
use uradio_bus::mock::MockDelay;
use uradio_bus::{InPin, OutPin};

/// A switch matrix: which (row, column) keys are down; row 4 is the ground row.
#[derive(Default)]
struct Board {
    down: Vec<(usize, usize)>,
    driven: Option<usize>,
    direct: Vec<bool>,
}
type B = Rc<RefCell<Board>>;
struct Row(B, usize);
struct Col(B, usize);
struct Direct(B, usize);
impl OutPin for Row {
    fn set(&mut self, high: bool) {
        let mut b = self.0.borrow_mut();
        if high {
            if b.driven == Some(self.1) {
                b.driven = None;
            }
        } else {
            assert!(b.driven.is_none(), "two rows driven at once");
            b.driven = Some(self.1);
        }
    }
}
impl InPin for Col {
    fn is_high(&mut self) -> bool {
        let b = self.0.borrow();
        !b.down.iter().any(|&(r, c)| c == self.1 && (r == 4 || Some(r) == b.driven))
    }
}
impl InPin for Direct {
    fn is_high(&mut self) -> bool {
        !self.0.borrow().direct[self.1]
    }
}

// Stock's table (analysis/keypad.md): ground row, then PC0..PC3 low; direct keys PE5 -> 0, PA12 -> 1.
const GROUND: [u8; 4] = [10, 14, 18, 13];
const CODES: [[u8; 4]; 4] = [[6, 3, 9, 2], [12, 16, 20, 21], [11, 15, 19, 17], [7, 8, 4, 5]];

fn matrix(b: &B) -> Matrix<Row, Col, Direct, 4, 4, 2> {
    Matrix::new(
        core::array::from_fn(|r| Row(b.clone(), r)),
        core::array::from_fn(|c| Col(b.clone(), c)),
        core::array::from_fn(|d| Direct(b.clone(), d)),
        Some(GROUND),
        CODES,
        [0, 1],
        20,
    )
}

/// The event kept, and taken.
fn took(ev: &mut Vec<Event>, e: Event) -> bool {
    ev.push(e);
    true
}

/// KEY-25.1: a release (a PTT let go) the queue had no room for is offered on every tick until it is taken, once; a
/// press after it waits its turn; a tap that came and went while the queue was full is neither pressed nor released.
#[test]
fn a_refused_release_is_offered_again() {
    let mut k = Keys::new(2, 0, 0);
    let mut ev = Vec::new();
    (0..2).for_each(|_| k.tick(1 << 9, |e| took(&mut ev, e)));
    assert_eq!(std::mem::take(&mut ev), [Event::Press(9)]);
    let mut offered = 0;
    for _ in 0..5 {
        k.tick(1 << 3, |e| {
            assert_eq!(e, Event::Release(9), "the release first");
            offered += 1;
            false
        });
    }
    assert_eq!((offered, k.down()), (4, 1 << 9), "each tick from the second on; still down for the reader");
    (0..3).for_each(|_| k.tick(1 << 3, |e| took(&mut ev, e)));
    assert_eq!(std::mem::take(&mut ev), [Event::Release(9), Event::Press(3)], "then both, once");
    (0..3).for_each(|_| k.tick(1 << 3 | 1 << 5, |_| false));
    (0..3).for_each(|_| k.tick(1 << 3, |e| took(&mut ev, e)));
    assert!(ev.is_empty() && k.down() == 1 << 3, "{ev:?}");
}

#[test]
fn every_key_scans_to_its_code() {
    let b: B = Rc::new(RefCell::new(Board { direct: vec![false, false], ..Default::default() }));
    let mut m = matrix(&b);
    let mut d = MockDelay::default();
    assert_eq!(m.scan(&mut d), 0);
    for r in 0..5 {
        for c in 0..4 {
            b.borrow_mut().down = vec![(r, c)];
            let want = if r == 4 { GROUND[c] } else { CODES[r][c] };
            assert_eq!(m.scan(&mut d), 1 << want, "row {r} col {c}");
        }
    }
    // A ground-row key masks its column: the other keys in that column do not ghost.
    b.borrow_mut().down = vec![(4, 2), (1, 0)];
    assert_eq!(m.scan(&mut d), 1 << GROUND[2] | 1 << CODES[1][0]);
    b.borrow_mut().down = vec![];
    b.borrow_mut().direct = vec![true, true];
    assert_eq!(m.scan(&mut d), 0b11);
    // 23 scans so far, 4 driven rows each, 20 us settle per row.
    assert_eq!(d.total_us, 23 * 4 * 20);
    assert!(b.borrow().driven.is_none(), "rows released after the scan");
    let _ = NONE;
}

#[test]
fn debounce_long_press_and_repeat() {
    let mut k = Keys::new(2, 50, 10);
    let mut ev = Vec::new();
    // A one-tick glitch: ignored.
    k.tick(1 << 5, |e| took(&mut ev, e));
    k.tick(0, |e| took(&mut ev, e));
    assert!(ev.is_empty());
    // Press: reported on the second agreeing scan.
    k.tick(1 << 5, |e| took(&mut ev, e));
    k.tick(1 << 5, |e| took(&mut ev, e));
    assert_eq!(ev, vec![Event::Press(5)]);
    ev.clear();
    for _ in 0..80 {
        k.tick(1 << 5, |e| took(&mut ev, e));
    }
    // Long at 50 ticks held, then repeats every 10.
    assert_eq!(ev, vec![Event::Long(5), Event::Repeat(5), Event::Repeat(5), Event::Repeat(5)]);
    ev.clear();
    k.tick(0, |e| took(&mut ev, e));
    k.tick(0, |e| took(&mut ev, e));
    assert_eq!(ev, vec![Event::Release(5)]);
    // Two keys together: presses, but no long press for a chord.
    ev.clear();
    for _ in 0..100 {
        k.tick(1 << 1 | 1 << 2, |e| took(&mut ev, e));
    }
    assert_eq!(ev, vec![Event::Press(1), Event::Press(2)]);
}

#[test]
fn encoder_detents_and_glitches() {
    let mut e = Encoder::new(4);
    // One clockwise detent: 00 -> 01 -> 11 -> 10 -> 00.
    let cw = [(false, true), (true, true), (true, false), (false, false)];
    let steps: Vec<i8> = cw.iter().map(|&(a, b)| e.update(a, b)).collect();
    assert_eq!(steps.iter().sum::<i8>().abs(), 1);
    let dir = steps.iter().sum::<i8>();
    // Back the other way: the opposite sign.
    let back: i8 = cw.iter().rev().skip(1).chain([(false, false)].iter()).map(|&(a, b)| e.update(a, b)).sum();
    assert_eq!(back, -dir);
    // Contact bounce (a step forward and back) adds nothing.
    let mut e = Encoder::new(4);
    let s: i8 = [(false, true), (false, false), (false, true), (false, false)].iter().map(|&(a, b)| e.update(a, b)).sum();
    assert_eq!(s, 0);
}

/// A matrix with no ground row, an empty position (`NONE`) and a code past the 32-bit mask: those two are
/// never reported, the rest are.
#[test]
fn no_ground_row_and_unused_positions() {
    let b: B = Rc::new(RefCell::new(Board::default()));
    let mut m: Matrix<Row, Col, Direct, 2, 2, 0> = Matrix::new(
        core::array::from_fn(|r| Row(b.clone(), r)),
        core::array::from_fn(|c| Col(b.clone(), c)),
        [],
        None,
        [[3, NONE], [40, 31]],
        [],
        5,
    );
    let mut d = MockDelay::default();
    b.borrow_mut().down = vec![(0, 0), (0, 1), (1, 0), (1, 1)];
    assert_eq!(m.scan(&mut d), 1 << 3 | 1 << 31);
    // A column grounded with no row driven: no ground-row table, so nothing is reported for it, and the column
    // is still masked in every row.
    b.borrow_mut().down = vec![(4, 0), (1, 1)];
    assert_eq!(m.scan(&mut d), 1 << 31);
    assert_eq!(d.total_us, 2 * 2 * 5);
    assert!(b.borrow().driven.is_none());
}

/// Debounce 0 acts as 1 (the first scan counts); `down` follows the debounced state; with no long time and no
/// repeat, a held key sends nothing more.
#[test]
fn zero_debounce_no_long_no_repeat() {
    let mut k = Keys::new(0, 0, 0);
    let mut ev = Vec::new();
    assert_eq!(k.down(), 0);
    k.tick(1 << 7, |e| took(&mut ev, e));
    assert_eq!(ev, vec![Event::Press(7)]);
    assert_eq!(k.down(), 1 << 7);
    for _ in 0..200 {
        k.tick(1 << 7, |e| took(&mut ev, e));
    }
    assert_eq!(ev, vec![Event::Press(7)]);
    // A change of keys in one scan: the release comes before the press.
    k.tick(1 << 2, |e| took(&mut ev, e));
    assert_eq!(ev[1..], [Event::Release(7), Event::Press(2)]);
    assert_eq!(k.down(), 1 << 2);
}

/// Long press with no repeat: one Long, then quiet while held.
#[test]
fn long_press_without_repeat() {
    let mut k = Keys::new(1, 5, 0);
    let mut ev = Vec::new();
    for _ in 0..50 {
        k.tick(1 << 0, |e| took(&mut ev, e));
    }
    assert_eq!(ev, vec![Event::Press(0), Event::Long(0)]);
}
