//! HF mode's memories (HF-37) and the editor of a stored channel (EDIT-8).

use super::*;
use crate::chan::{ChanWrite, Channel, ChannelStore, FLAG_HIDDEN, FLAG_RX_ONLY, NO_ZONE};
use crate::screens::browse::Browse;
use crate::screens::chedit::ChEdit;
use crate::screens::hf::{self, Hf};
use ferrite_core::freq::Freq10;
use ferrite_core::msg::ModeLive;

fn mem(num: u16, zone: crate::chan::ZoneId, rx: Freq10, mode: u8, name: &str) -> Channel {
    let mut c = crate::chan::channel(num, zone, rx, "", crate::slot::DEFAULT_CFG);
    (c.cfg.mode, c.cfg.narrow) = (mode, mode == 1);
    c.set_name(name.as_bytes());
    c
}

/// HF memories in two zones and none, among the sample's VHF and UHF channels; HF mode open on 9.580 AM.
fn open_with(mems: &[Channel]) -> T {
    let mut t = T::ready();
    for n in (0..t.s.count()).filter_map(|i| t.s.by_number(i)).filter(|c| c.is_hf()).map(|c| c.num).collect::<Vec<_>>() {
        t.s.apply(ChanWrite::Delete(n));
    }
    for &ch in mems {
        t.s.apply(ChanWrite::Put { ch, from: None });
    }
    t.dev.selftest.ssb_patch = true;
    t.draw();
    t.live.mode = ModeLive::Hf { freq: 958_000, rssi: -80, snr: 12, si4732: true, loading: 255 };
    t.open(Dest::HfMode);
    t.wait(100);
    assert_eq!(t.name(), "HF mode");
    t
}

fn mems() -> [Channel; 4] {
    [mem(100, 0, 707_400, 4, "FT8 40"), mem(101, NO_ZONE, 600_000, 2, "Time signal"), mem(102, 1, 2_718_500, 1, "CB 19"), mem(103, 1, 2_960_000, 0, "10 m FM")]
}

fn open() -> T {
    open_with(&mems())
}

fn listed(t: &mut T) -> Vec<&'static str> {
    let d = t.texts();
    ["FT8 40", "Time signal", "CB 19", "10 m FM"].into_iter().filter(|n| d.contains(n)).collect()
}

fn sel(t: &T) -> Option<Channel> {
    match t.screen() {
        Screen::Browse(b) => (0..t.s.count()).filter_map(|i| t.s.by_number(i)).filter(|c| c.is_hf()).nth(b.cur.sel as usize),
        s => panic!("not the list: {}", s.name()),
    }
}

/// HF-37: V/M in HF mode lists every channel below 64 MHz, of any zone, and no other; ▲▼ and the knob move and wrap; V/M or
/// BACK go back to HF mode as it was. HF mode stays on throughout (HF-4), and the hint bar names V/M.
#[test]
fn vm_lists_the_memories() {
    let mut t = open();
    t.reads("\"V/M\" \"Memory\"");
    t.cmds();
    for back in [Key::VfoMem, Key::Exit] {
        t.tap(Key::VfoMem);
        assert_eq!(t.name(), "Channel browser");
        assert_eq!(listed(&mut t), ["FT8 40", "Time signal", "CB 19", "10 m FM"]);
        t.shows("HF memories");
        t.shows("4 channels");
        assert_eq!(sel(&t).unwrap().num, 100, "the first");
        t.tap(Key::Up);
        assert_eq!(sel(&t).unwrap().num, 103, "round the end");
        t.knob(2);
        assert_eq!(sel(&t).unwrap().num, 101);
        t.tap(Key::Down);
        assert_eq!(sel(&t).unwrap().num, 102);
        t.tap(back);
        assert!(matches!(t.screen(), Screen::Hf(Hf { loaded: true, menu: false, .. })));
        assert_eq!((t.app.set.hf.freq, t.app.set.hf.mode), (958_000, hf::AM), "as it was");
    }
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { .. })), "nothing retuned or left");
}

/// HF-37, CHAN-26: OK tunes the memory, back in HF mode: its frequency and mode, and the bandwidth its mode has (NFM is FM
/// through chip 1's narrow filter, HF-10.3; it came up as AM on the screen). The list opens on the memory tuned.
#[test]
fn ok_recalls() {
    let mut t = open();
    let mut cmds = Vec::new();
    for (n, c) in mems().into_iter().enumerate() {
        t.tap(Key::VfoMem);
        assert_eq!(sel(&t).unwrap().num, 100 + (n as u16).saturating_sub(1), "on the one tuned");
        if n > 0 {
            t.tap(Key::Down);
        }
        t.cmds();
        t.tap(Key::Menu);
        assert!(matches!(t.screen(), Screen::Hf(_)), "{}", t.name());
        assert!(t.toast().starts_with("HF mode / CH 1"), "{}", t.toast());
        assert_eq!(t.app.set.hf.freq, c.rx);
        cmds.extend(t.cmds().into_iter().filter_map(|c| if let RadioCmd::Hf { freq, mode, on: true } = c { Some((freq, mode)) } else { None }));
    }
    assert_eq!(cmds, [(707_400, 4), (600_000, 2), (2_718_500, 1), (2_960_000, 0)], "each memory's own mode, NFM as NFM");
    let i = (0..t.s.count()).find(|&i| t.s.by_number(i).unwrap().num == 102).unwrap();
    let cb = t.s.by_number(i).unwrap();
    hf::recall(&mut t.app, &cb);
    t.draw();
    assert_eq!((t.app.set.hf.mode, t.app.set.hf.bw), (hf::FM, 1));
    t.reads("Narrow");
}

/// HF-10.3: the filter picked on chip 1 is told to the Radio task as the mode (narrow: NFM), saved so, and the SI4732's filter
/// isn't taken for it on the way up.
#[test]
fn chip1_filter_is_sent() {
    let mut t = open();
    t.app.set.hf.bw = 1; // 4 kHz AM
    t.app.set.hf.freq = 2_960_000 - 100;
    t.app.set.hf.mode = hf::USB;
    t.blind = true; // (Ferrite XL leaves the AGC chip out beside this filter: its own matter)
    t.tap(Key::Side(2)); // LSB, CW, FM
    t.tap(Key::Side(2));
    t.tap(Key::Side(2));
    t.blind = false;
    assert_eq!((t.app.set.hf.mode, t.app.set.hf.bw), (hf::FM, 0), "wide until narrowed on chip 1");
    t.cmds();
    t.tap(Key::Star);
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { mode: 1, on: true, .. })), "narrow");
    t.hold(Key::Digit(9));
    t.tap(Key::Up);
    t.app.pop_write();
    t.app.key_down(Key::Menu, t.t, &t.s);
    t.app.key_up(Key::Menu, t.t + 50, &t.s);
    assert!(matches!(t.app.pop_write(), Some(ChanWrite::Put { ch, .. }) if ch.cfg.mode == 1 && ch.cfg.narrow), "saved as NFM");
    t.tap(Key::Hash);
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { mode: 0, on: true, .. })), "wide again");
}

/// HF-37: the list opens on the memory tuned without scrolling when it fits on one page, and scrolls only as far as that
/// memory needs on a longer one (it opened with the memory in the top row, those before it out of sight).
#[test]
fn opens_scrolled_no_further_than_needed() {
    let mut t = open();
    let cur = |t: &T| match t.screen() {
        Screen::Browse(b) => b.cur,
        s => panic!("not the list: {}", s.name()),
    };
    let at = |t: &mut T, f| {
        t.app.set.hf.freq = f;
        t.tap(Key::VfoMem);
        let c = cur(t);
        t.tap(Key::VfoMem);
        (c.sel, c.top)
    };
    let last = t.s.get(103).unwrap();
    assert_eq!(at(&mut t, last.rx), (3, 0), "four memories: all in sight, the last one lit");
    let vis = crate::screens::lists::ROWS2;
    let extra = 12;
    for k in 0..extra {
        t.s.apply(ChanWrite::Put { ch: Channel { num: 200 + k, rx: 1_800_000 + k as u32 * 100, ..last }, from: None });
    }
    for r in [4, vis.max(5) - 1, vis, vis + 1, 3 + extra] {
        assert_eq!(at(&mut t, 1_800_000 + (r - 4) as u32 * 100), (r, (r + 1).saturating_sub(vis)), "row {r}");
    }
}

/// HF-37: with no memories the list says how to save one; every key is safe on it, and it leaves as ever. Hidden channels are left
/// out as in every list (decision 63).
#[test]
fn empty_list() {
    let mut hidden = mems()[0];
    hidden.flags |= FLAG_HIDDEN;
    let mut t = open_with(&[hidden]);
    t.tap(Key::VfoMem);
    t.shows("No HF memories");
    t.shows("Hold 9 in HF mode saves one");
    for k in [Key::Menu, Key::Slot, Key::Up, Key::Down, Key::Left, Key::Right, Key::Hash, Key::Star] {
        t.tap(k);
        assert!(matches!(t.screen(), Screen::Browse(b) if b.mode == crate::screens::browse::Mode::List), "{k:?}: {}", t.name());
    }
    t.knob(3);
    assert_eq!(t.app.set.hf.freq, 958_000);
    t.tap(Key::VfoMem);
    assert_eq!(t.name(), "HF mode");
}

/// HF-37, HF-4: hold BACK from the list goes home and HF mode stops; PTT there transmits or refuses on HF mode's frequency
/// (HF-23.2, HF-24); idle, the list, the editor and what it opened go back to HF mode, never home with the receiver off.
#[test]
fn leaving() {
    let mut t = open();
    t.tap(Key::VfoMem);
    t.ptt(true);
    t.ptt(false);
    assert_eq!(t.name(), "Transmit refused", "9.58 MHz is the SI4732's");
    t.tap(Key::Exit);
    assert_eq!(t.name(), "Channel browser");
    t.cmds();
    t.wait(crate::MENU_TIMEOUT_MS + 1000);
    assert_eq!(t.name(), "HF mode", "idle");
    for k in [&[][..], &[Key::Down, Key::Menu], &[Key::Down, Key::Down, Key::Menu]] {
        t.taps(&[Key::VfoMem, Key::Slot, Key::Menu]);
        t.taps(k);
        t.wait(crate::MENU_TIMEOUT_MS + 1000);
        assert_eq!(t.name(), "HF mode", "idle after {k:?}");
    }
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { on: false, .. })), "HF mode never stopped");
    t.tap(Key::VfoMem);
    t.hold(Key::Exit);
    assert_eq!(t.screen(), Screen::Home);
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { on: false, .. })));
    assert!(!hf::in_hf(&t.app));
}

/// PWR-24.4: Low Power Mode coming on under the memories closes them and HF mode with them.
#[test]
fn low_power_closes_it() {
    if ferrite_core::model::NO_LPM {
        return;
    }
    let mut t = open();
    t.tap(Key::VfoMem);
    t.app.set_lpm_mode(1);
    t.wait(200);
    assert_eq!(t.screen(), Screen::Home);
    assert!(!hf::in_hf(&t.app));
}

/// HF-37, EDIT-8: ABC opens a memory's actions; Edit changes it where it is stored: no slot moves, HF mode's tuning stays, and
/// BACK returns through the list to HF mode. On main, Edit on a channel below 18 MHz opened the save form or the active
/// slot's channel.
#[test]
fn edit_in_place() {
    let mut t = open();
    let slots = t.app.slots.map(|s| (s.ch, s.vfo, s.vfo_mode));
    t.taps(&[Key::VfoMem, Key::Slot]);
    t.shows("Edit");
    t.tap(Key::Menu);
    assert_eq!(t.screen(), Screen::ChEdit(ChEdit::stored(100)));
    t.shows("FT8 40");
    // the frequency, typed below 18 MHz
    t.taps(&[Key::Down, Key::Down, Key::Menu]);
    t.shows("0.15-64 MHz");
    t.taps(&[Key::Digit(7), Key::Star, Key::Digit(0), Key::Digit(3), Key::Menu]);
    assert_eq!(t.s.get(100).unwrap().rx, 703_000);
    assert_eq!(t.name(), "Channel editor");
    // refused past 64 MHz, the digits left
    t.tap(Key::Menu);
    t.taps(&[Key::Digit(1), Key::Digit(4), Key::Digit(5), Key::Star, Key::Digit(5), Key::Menu]);
    assert_eq!((t.name(), t.toast().as_str()), ("Frequency entry", "HF memory / 0.15 to 64 MHz"));
    for _ in 0..8 {
        if t.name() == "Frequency entry" {
            t.tap(Key::Exit);
        }
    }
    assert_eq!(t.name(), "Channel editor");
    // its mode on the knob: only the modes HF has there (CHAN-26.2)
    t.tap(Key::Down);
    t.knob(1);
    assert_eq!(t.s.get(100).unwrap().cfg.mode, 5, "CHAN-26.5: LSB to CW");
    t.knob(1);
    assert_eq!(t.s.get(100).unwrap().cfg.mode, 2, "round to AM: no FM below 18 MHz");
    t.knob(2); // a fast turn, both detents at once
    assert_eq!(t.s.get(100).unwrap().cfg.mode, 4, "AM, USB, LSB");
    assert_eq!(t.app.slots.map(|s| (s.ch, s.vfo, s.vfo_mode)), slots, "no slot touched");
    assert_eq!((t.app.set.hf.freq, t.app.set.hf.mode), (958_000, hf::AM));
    t.tap(Key::Exit);
    assert_eq!(t.name(), "Channel browser");
    t.taps(&[Key::Exit, Key::Exit]);
    assert!(matches!(t.screen(), Screen::Hf(_)));
}

/// EDIT-8: the channel browser's Edit on a channel below 18 MHz, outside HF mode: the channel itself, and home is as it was.
#[test]
fn edit_from_the_browser() {
    let mut t = open();
    t.hold(Key::Exit);
    let i = (0..t.s.count()).find(|&i| t.s.by_number(i).unwrap().num == 101).unwrap();
    let all = Browse { view: 1, cur: crate::screens::lists::Cursor { sel: i, top: i }, ..Browse::new() };
    t.app.open_screen(Screen::Browse(all));
    t.taps(&[Key::Menu, Key::Menu]);
    assert_eq!(t.screen(), Screen::ChEdit(ChEdit::stored(101)));
    assert!(!hf::in_hf(&t.app), "HF mode isn't opened for it");
    t.wait(crate::EDIT_IDLE_MS + 500);
    assert_eq!(t.screen(), Screen::Home, "EDIT-6");
}

/// EDIT-8: on the radio the store writes a moment after the key: the knob goes on from the last change, not from the record not
/// written yet, and a renumbered channel stays open. (The pull request read the store: steps were lost, and a renumber
/// closed the editor.) Each change is handed to the store once.
#[test]
fn edits_before_the_store_has_written() {
    let mut t = open();
    t.taps(&[Key::VfoMem, Key::Slot, Key::Menu, Key::Down, Key::Down]);
    let knob = |t: &mut T, d: i8| {
        t.app.knob(d, t.t, &t.s);
        let w = t.app.pop_write();
        assert_eq!(t.app.pop_write(), None, "once");
        assert!(!t.app.write_pending(), "the link and the terminal don't wait for the editor");
        w
    };
    let mut rx = Vec::new();
    for _ in 0..3 {
        match knob(&mut t, 1) {
            Some(ChanWrite::Put { ch, from: None }) => rx.push(ch.rx),
            w => panic!("{w:?}"),
        }
    }
    let step = rx[0] - 707_400;
    assert_eq!(rx, [707_400 + step, 707_400 + 2 * step, 707_400 + 3 * step]);
    assert_eq!(t.s.get(100).unwrap().rx, 707_400, "none written yet");
    // the number: Up from the grid's row of it
    t.app.screen = Screen::ChEdit(ChEdit { cell: 13, num: Some(100) });
    let w = knob(&mut t, 1);
    let Some(ChanWrite::Put { ch, from: Some(100) }) = w else { panic!("{w:?}") };
    assert_eq!((ch.num, ch.rx), (104, rx[2]));
    t.app.key_down(Key::Up, t.t, &t.s);
    t.app.key_up(Key::Up, t.t + 50, &t.s);
    assert!(matches!(t.screen(), Screen::ChEdit(ChEdit { num: Some(104), .. })), "still open: {}", t.name());
    assert_eq!(crate::term::radio_channel(&t.app), Some(104), "TERM-17: the terminal and the link leave it alone");
    // a write the queue had no room for is tried again (CHAN-38)
    t.app.keep_write(w.unwrap());
    assert_eq!(t.app.pop_write(), w);
}

/// EDIT-8, CHAN-18: renumbering a memory carries the home channel and a slot that sits on it (18-64 MHz), and the list has a row
/// lit after it; an RX-only one has its power greyed (EDIT-7) whatever the active slot is on; # and * act on the memory only.
#[test]
fn renumbered_home_and_slot() {
    let mut t = open();
    let c = t.s.get(102).unwrap();
    crate::screens::browse::copy_to_slot(&mut t.app, &t.s, &c);
    t.app.set.home_ch = Some(102);
    let b = crate::screens::browse::hf_view(&t.s, &mut t.app);
    t.app.open_screen(Screen::Browse(b));
    t.taps(&[Key::Down, Key::Down, Key::Slot, Key::Menu]);
    assert_eq!(t.screen(), Screen::ChEdit(ChEdit::stored(102)));
    t.app.screen = Screen::ChEdit(ChEdit { cell: 13, num: Some(102) });
    t.knob(-1);
    assert!(t.s.get(102).is_none());
    let num = t.app.set.home_ch.unwrap();
    assert!(num < 100 && t.s.get(num).is_some_and(|c| c.rx == 2_718_500));
    assert_eq!(t.app.slots[0].ch.map(|c| c.num), Some(num), "the slot goes on with it");
    t.app.screen = Screen::ChEdit(ChEdit { cell: 12, num: Some(num) });
    t.knob(1);
    assert!(t.s.get(num).unwrap().flags & FLAG_RX_ONLY != 0);
    t.app.screen = Screen::ChEdit(ChEdit { cell: 7, num: Some(num) });
    t.draw();
    let was = t.s.get(num);
    t.knob(1);
    assert!(t.toast().starts_with("Power"), "{}", t.toast());
    assert_eq!(t.s.get(num), was, "refused");
    t.taps(&[Key::Star, Key::Exit]);
    assert_eq!(t.s.get(num), was);
    assert!(sel(&t).unwrap().is_hf(), "a row lit");
}

/// HF-37: a memory hidden or deleted from its actions leaves the selection on one still listed, so a row is always lit and OK never tunes
/// a VHF channel.
#[test]
fn selection_after_a_delete() {
    let mut t = open();
    t.taps(&[Key::VfoMem, Key::Up, Key::Slot]);
    for _ in 0..7 {
        t.tap(Key::Down);
    }
    t.taps(&[Key::Menu, Key::Menu]); // Delete, OK on the question
    assert!(t.s.get(103).is_none());
    assert_eq!(t.name(), "Channel browser");
    assert_eq!(sel(&t).map(|c| c.num), Some(102));
    // hidden: gone from the list, the next one lit
    t.taps(&[Key::Slot, Key::Up, Key::Up, Key::Menu]);
    assert!(t.s.get(102).unwrap().flags & FLAG_HIDDEN != 0);
    assert_eq!(sel(&t).map(|c| c.num), Some(101));
    t.shows("2 channels");
}

/// HF-37, CHAN-26: Copy to slot returns to HF mode: a memory from 18 MHz goes to the active slot; one below it, which no slot can sit
/// on, is tuned in HF mode, with no word of a slot. On main it opened HF mode and closed it again.
#[test]
fn copy_to_slot_stays_in_hf() {
    let mut t = open();
    let copy = [Key::Slot, Key::Down, Key::Down, Key::Down, Key::Down, Key::Menu];
    t.taps(&[Key::VfoMem, Key::Up]); // 29.600
    t.taps(&copy);
    assert!(matches!(t.screen(), Screen::Hf(_)), "{}", t.name());
    assert_eq!(t.app.slots[0].ch.unwrap().num, 103);
    assert_eq!(t.app.set.hf.freq, 958_000, "HF mode's own tuning stays");
    assert!(t.toast().starts_with("Slot A"), "{}", t.toast());
    t.tap(Key::VfoMem); // 7.074
    t.taps(&copy);
    assert!(matches!(t.screen(), Screen::Hf(_)), "{}", t.name());
    assert_eq!(t.app.slots[0].ch.unwrap().num, 103, "the slot stays");
    assert_eq!(t.app.set.hf.freq, 707_400);
    assert!(t.toast().starts_with("HF mode"), "{}", t.toast());
    // from the browser at home: HF mode opens on it
    t.hold(Key::Exit);
    let c = t.s.get(101).unwrap();
    let i = (0..t.s.count()).find(|&i| t.s.by_number(i) == Some(c)).unwrap();
    t.app.open_screen(Screen::Browse(Browse { view: 1, cur: crate::screens::lists::Cursor { sel: i, top: i }, ..Browse::new() }));
    t.taps(&[Key::Menu, Key::Down, Key::Down, Key::Down, Key::Down, Key::Menu]);
    assert!(matches!(t.screen(), Screen::Hf(_)), "{}", t.name());
    assert_eq!(t.app.set.hf.freq, 600_000);
}

/// PIN-5: in channel-only mode the memories can be tuned, not edited.
#[test]
fn channel_only_has_no_actions() {
    let mut t = open();
    t.app.set.chan_only = true;
    t.taps(&[Key::VfoMem, Key::Slot]);
    assert_eq!(t.toast(), "Channel-only / hold # to leave");
    assert!(matches!(t.screen(), Screen::Browse(b) if b.mode == crate::screens::browse::Mode::List));
    t.tap(Key::Menu);
    assert_eq!(t.app.set.hf.freq, 707_400);
}

/// HF-13: ABC and hold V/M still do nothing on the tuning screen but say why; a tap of V/M while a frequency is typed doesn't leave it.
#[test]
fn other_keys_as_before() {
    let mut t = open();
    t.tap(Key::Slot);
    assert!(t.toast().starts_with("Not in HF mode"));
    t.hold(Key::VfoMem);
    assert!(matches!(t.screen(), Screen::Hf(_)) && t.toast().starts_with("Not in HF mode"));
    t.taps(&[Key::Digit(7), Key::VfoMem]);
    assert!(matches!(t.screen(), Screen::Hf(Hf { n: 1, .. })));
}

/// CHAN-26.5: from 18 MHz too an HF memory's mode goes round HF mode's, USB, LSB and CW to 30 MHz; on a slot the same channel keeps to the
/// slot's (CHAN-26.2).
#[test]
fn memory_modes_past_18_mhz() {
    let mut t = open();
    t.app.open_screen(Screen::ChEdit(ChEdit { cell: 3, num: Some(103) }));
    let mut seen = Vec::new();
    for _ in 0..6 {
        t.knob(1);
        seen.push(t.s.get(103).unwrap().cfg.mode);
    }
    assert_eq!(seen, [1, 2, 3, 4, 5, 0]);
    let c = t.s.get(103).unwrap();
    crate::screens::browse::copy_to_slot(&mut t.app, &t.s, &c);
    t.app.screen = Screen::ChEdit(ChEdit::slot(3));
    let mut seen = Vec::new();
    for _ in 0..3 {
        t.knob(1);
        seen.push(t.app.slots[0].ch.unwrap().cfg.mode);
    }
    assert_eq!(seen, [1, 2, 0]);
}
