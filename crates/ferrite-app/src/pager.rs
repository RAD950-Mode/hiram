//! POCSAG pagers (manual chapter 27: DEC-4, DEC-7, DEC-18; 0 4 2): when the pager decoder is wanted, and what a
//! decoded page becomes. Shared by the firmware's UI task and the simulators.

use crate::data::{Event, Src};
use crate::App;
use ferrite_core::decoders::Page;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// DEC-4.3: how many recent pages are kept to spot one sent again.
pub const SEEN: usize = 16;
/// DEC-4.3: a page the same as one shown this long ago or less is a repeat, in seconds.
pub const REPEAT_S: u16 = 600;

/// DEC-24 (decision 514): how many capcodes can be named (the pager names, set from Ferrite Console, LINK-75).
pub const NAMES: u8 = 16;
/// DEC-24: a name's most characters (it takes the capcode's place on the pages' rows).
pub const NAME_MAX: usize = 12;

/// DEC-24: a capcode's name (one of [`NAMES`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PagerName {
    pub capcode: u32,
    pub name: Buf<NAME_MAX>,
}

impl PagerName {
    /// DEC-24: checked as the radio keeps one: a capcode 1 to 2,097,151 (21 bits) and a name of 1 to 12 printable
    /// characters; why not, in the radio's words.
    pub fn check(capcode: u32, name: &[u8]) -> Result<PagerName, &'static str> {
        if capcode == 0 || capcode > ferrite_core::decoders::CAPCODE_MAX {
            return Err("capcode: 1 to 2097151");
        }
        if name.is_empty() || name.len() > NAME_MAX || !name.iter().all(|c| (0x20..0x7F).contains(c)) || name.iter().all(|&c| c == b' ') {
            return Err("name: 1 to 12 printable characters");
        }
        Ok(PagerName { capcode, name: Buf::from(name) })
    }
}

/// DEC-24.1: a page's event as shown: its capcode's name (if it has one now) in `name`, for the rows and the page
/// view to put in the capcode's place. Pages are logged without it, so a name given later shows on the older pages
/// too.
pub fn page_named(d: &dyn crate::data::Data, e: &mut Event) {
    if e.src == Src::Pocsag && e.name.is_empty() {
        if let Some(n) = d.pager_name_of(e.id) {
            e.name = Buf::from(n.as_bytes());
        }
    }
}

/// DEC-4.2: a page with nothing to read: tone only (no text), or text without a single letter or digit (blanks,
/// padding, punctuation alone).
pub fn page_empty(p: &Page) -> bool {
    !p.text().iter().any(|c| c.is_ascii_alphanumeric())
}

/// The characters an event record's text holds (DEC-4.5: a long page takes up to four).
pub const PART_TEXT: usize = 64;
/// DEC-4.5: how many newer records a long page's later parts are looked for in (other events can land between).
const PART_LOOK: u16 = 8;

/// DEC-4.5: a long page's later parts after its first record `head` ([`App::pager_hit`]'s), each given to `log` in
/// order: read already (never unread, no toast, no count), no name, the next 64 characters. Stops at the first
/// `log` refuses (the store's queue full), so a part is never logged after a missing one.
pub fn log_parts(head: &Event, p: &Page, log: &mut dyn FnMut(&Event) -> bool) {
    if head.part & crate::data::PART_LONG == 0 {
        return;
    }
    for (k, chunk) in p.text().chunks(PART_TEXT).enumerate().skip(1).take(3) {
        let e = Event { part: k as u8, unread: false, name: Buf::new(), text: Buf::from(chunk), ..*head };
        if !log(&e) {
            return;
        }
    }
}

/// DEC-4.5: event `i`'s whole text into `out`: its own, then for a long page's first record its later parts, from
/// the next [`PART_LOOK`] newer records (the same capcode, parts 1, 2, 3 in turn). Stops at a missing part, or at
/// another page from the same capcode that isn't a part. The parts' records are read one at a time here, so only
/// `out` (240 bytes) is held by the caller.
#[inline(never)]
pub fn page_text(d: &dyn crate::data::Data, i: u16, head: &Event, out: &mut Buf<{ crate::data::PAGE_MAX }>) {
    out.set(head.text.as_bytes());
    if head.src != Src::Pocsag || head.part & crate::data::PART_LONG == 0 {
        return;
    }
    let mut want = 1;
    for j in (i.saturating_sub(PART_LOOK)..i).rev() {
        let Some(e) = d.event(j) else { continue };
        if e.src != Src::Pocsag || e.id != head.id {
            continue; // another event in between
        }
        if e.part & 3 != want {
            return; // a page of its own, or a part out of turn
        }
        out.push(e.text.as_bytes());
        want += 1;
        if want > 3 {
            return;
        }
    }
}

/// DEC-4.3: what makes two pages the same: capcode, function and text (FNV-1a), never 0 (an unused entry).
fn page_hash(p: &Page) -> u32 {
    let mut h = 0x811c_9dc5u32;
    for &b in p.capcode.to_le_bytes().iter().chain(&[p.function]).chain(p.text()) {
        h = (h ^ b as u32).wrapping_mul(0x0100_0193);
    }
    h | 1
}

impl App {
    /// The pager slot: C in Pager mode (DEC-20; PWR-24: never in Low Power Mode).
    pub fn pager_slot(&self, _live: &LiveAll) -> Option<u8> {
        self.pager_on().then_some(crate::aprs::APRS_SLOT)
    }

    /// DEC-23: the speed 0 4 2 5 sets, in baud.
    pub fn pager_baud(&self) -> u16 {
        *ferrite_core::pagerrx::BAUDS.get(self.set.pocsag_fast as usize).unwrap_or(&1200) // a value from newer firmware: 1200
    }

    /// Whether the DSP task should run the pager decoder (DEC-18: it gets the slot when APRS doesn't want it).
    pub fn pager_wanted(&self, live: &LiveAll) -> bool {
        self.pager_slot(live).is_some()
    }

    /// A page the decoder heard: through the capcode filter (0 4 2 4) and Named only (0 4 2 6, DEC-24.2), past the
    /// empty pages (DEC-4.2) and the repeats (DEC-4.3), into the inbox with a toast if Popups is on (DEC-7), and the
    /// event log record to keep (INBOX-6). `names` are the pager names (DEC-24, the store's). None when it is
    /// dropped.
    pub fn pager_hit(&mut self, p: &Page, live: &LiveAll, names: &dyn crate::data::Data) -> Option<Event> {
        let cap = self.set.pocsag_cap;
        if cap != 0 && p.capcode != cap {
            return None;
        }
        let name = names.pager_name_of(p.capcode);
        // DEC-24.2: Named only keeps the named capcodes' pages (the capcode filter, when set, goes first)
        if cap == 0 && self.set.pocsag_named && name.is_none() {
            return None;
        }
        // DEC-4.2: a tone-only or empty page is shown only for the capcode the filter names or a named one (a
        // pager's own alert, DEC-24.1); DEC-20.1: the card counts what was hidden
        if cap == 0 && name.is_none() && page_empty(p) || self.page_repeat(p) {
            self.pages_hidden = self.pages_hidden.saturating_add(1);
            return None;
        }
        let s = &self.set;
        let slot = self.pager_slot(live).unwrap_or(0);
        let freq = s.pocsag_freq;
        let mut head = Buf::<20>::new();
        // DEC-24.1: the name in the capcode's place
        match &name {
            Some(n) => {
                head.push(b"Pager ");
                head.push(n.as_bytes());
            }
            None => _ = uwrite!(head, "Pager {}", p.capcode),
        }
        let text: &[u8] = if p.len == 0 { b"(tone only)" } else { p.text() };
        self.notify_decode(head.as_bytes(), text);
        self.pages_unread = self.pages_unread.saturating_add(1); // DEC-22: in the mail badge
        self.pages_boot = self.pages_boot.saturating_add(1); // DEC-20.1: the card's count and newest page
        self.last_page = (p.capcode, self.now);
        self.last_page_name = name.unwrap_or_default();
        // DEC-7.1 (ferrite#433): a page shown plays the message sound, as a message to you does (APRS-6.1); from
        // DAC1, so the slot's quick mute (HOME-15, the received audio only) doesn't silence it
        if self.aprs.sound != 0 {
            self.out.push(RadioCmd::Chime { sound: self.aprs.sound, level: self.set.msg_level() });
        }
        // DEC-4.5: past the record's 64 characters, the first record of a long page ([`log_parts`] logs the rest)
        let part = if text.len() > PART_TEXT { crate::data::PART_LONG } else { 0 };
        Some(Event { part, src: Src::Pocsag, ago_s: 0, freq, slot, unread: true, id: p.capcode, x: p.baud, y: p.function as u16, pos: None, name: Buf::new(), text: Buf::from(text) })
    }

    /// DEC-4.3: whether this page is one shown in the last [`REPEAT_S`] (the same capcode, function and text);
    /// if not, it is noted in place of the oldest.
    fn page_repeat(&mut self, p: &Page) -> bool {
        let (h, now) = (page_hash(p), (self.now / 1000) as u16);
        let (hs, ts) = &mut self.page_seen;
        if hs.iter().zip(ts.iter()).any(|(&x, &t)| x == h && now.wrapping_sub(t) <= REPEAT_S) {
            return true;
        }
        let old = (0..SEEN).max_by_key(|&i| if hs[i] == 0 { u16::MAX } else { now.wrapping_sub(ts[i]) }).unwrap_or(0);
        (hs[old], ts[old]) = (h, now);
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::App;
    use ferrite_core::decoders::{Page, PAGE_TEXT};
    use ferrite_core::msg::LiveAll;

    struct Harness {
        app: App,
    }

    fn page(capcode: u32, text: &[u8]) -> Page {
        let mut p = Page { capcode, baud: 1200, function: 3, numeric: false, len: text.len() as u8, text: [0; PAGE_TEXT] };
        p.text[..text.len()].copy_from_slice(text);
        p
    }

    /// DEC-20: Decode (0 4 2 2) is Pager mode: slot C on the pager frequency, the decoder there; off puts back
    /// the APRS mode it replaced; none in Low Power Mode.
    #[test]
    fn pager_mode_holds_c() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        let live = LiveAll::default();
        assert!(!t.app.pager_wanted(&live), "POCSAG off by default");
        t.app.set_aprs_select(2); // APRS mode On
        t.app.set_pager(true);
        assert_eq!(t.app.aprs_holder(), Some(crate::aprs::Holder::Pager));
        assert_eq!(t.app.set.aprs_select(), 4, "0 5 3 says Pager");
        assert!(!t.app.set.aprs_mode && !t.app.aprs_on(), "APRS off meanwhile");
        assert_eq!(t.app.pager_slot(&live), Some(crate::aprs::APRS_SLOT));
        assert_eq!(t.app.tuned_freq(crate::aprs::APRS_SLOT), 43_998_750, "C on 0 4 2's frequency");
        let x = t.app.toast.expect("a toast");
        assert_eq!((x.head.as_bytes(), x.body.as_bytes()), (&b"Pager on"[..], &b"C muted, APRS off"[..]), "Mute speaker is on by default (APRS-2)");
        t.app.set_pager(false);
        assert_eq!(t.app.aprs_holder(), Some(crate::aprs::Holder::Mode), "APRS mode back");
        assert!(!t.app.pager_wanted(&live));
        t.app.set.aprs_mute = false;
        t.app.set_pager(true);
        assert_eq!(t.app.toast.expect("a toast").body.as_bytes(), b"C on 439.987, APRS off");
    }

    /// DEC-20, HOME-15 (ferrite#573): quick-muting slot C in Pager mode silences only its audio: the pager decoder
    /// is still wanted and a page is still logged. (On black with the bladeRF, Dec 13, 2026: muted, 24 of 24 pages
    /// decoded at the squelch's edge, as unmuted.)
    #[test]
    fn dec_20_muting_the_pager_slot_keeps_decoding() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set_pager(true);
        let live = LiveAll::default();
        assert!(t.app.pager_wanted(&live));
        t.app.mute |= 1 << crate::aprs::APRS_SLOT; // \* on home (HOME-15)
        assert!(t.app.pager_wanted(&live), "still decoding, muted");
        let names = crate::sample::Sample::new();
        assert!(t.app.pager_hit(&page(1_234_567, b"MUTED BUT LOGGED"), &live, &names).is_some());
    }

    /// DEC-7.1, ferrite#433: a page shown plays the message sound (0 7 5 5, APRS-6.1) at its volume (0 7 5 6), with
    /// the pager slot quick-muted too (HOME-15 keeps only the received audio off); a page dropped (DEC-4.2) or
    /// repeated (DEC-4.3) plays nothing, nor does Off.
    #[test]
    fn dec_7_1_a_page_plays_the_message_sound_when_muted() {
        use ferrite_core::msg::RadioCmd;
        use ferrite_core::tonegen::CHIME_DEFAULT;
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set_pager(true);
        t.app.mute |= 1 << crate::aprs::APRS_SLOT; // \* on home (HOME-15)
        let live = LiveAll::default();
        let names = crate::sample::Sample::new();
        let chimes = |app: &mut App| {
            let mut n = std::vec::Vec::new();
            while let Some(c) = app.pop_cmd() {
                if let RadioCmd::Chime { sound, level } = c {
                    n.push((sound, level));
                }
            }
            n
        };
        chimes(&mut t.app);
        assert!(t.app.pager_hit(&page(1_234_567, b"CALL THE OFFICE"), &live, &names).is_some());
        assert_eq!(chimes(&mut t.app), [(CHIME_DEFAULT, t.app.set.msg_level())], "the message sound, muted or not");
        assert!(t.app.pager_hit(&page(1_234_567, b"CALL THE OFFICE"), &live, &names).is_none(), "a repeat");
        assert!(t.app.pager_hit(&page(7, b""), &live, &names).is_none(), "tone only");
        assert!(chimes(&mut t.app).is_empty(), "nothing for a page not shown");
        t.app.aprs.sound = 0;
        assert!(t.app.pager_hit(&page(1_234_568, b"ANOTHER"), &live, &names).is_some());
        assert!(chimes(&mut t.app).is_empty(), "Off");
    }

    #[test]
    fn capcode_filter_and_the_record() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        let mut live = LiveAll::default();
        live.slots[2].freq = 43_998_750;
        let before = (t.app.badge(), t.app.log_unread);
        let e = t.app.pager_hit(&page(1_234_567, b"MEETING MOVED TO 1930"), &live, &crate::sample::Sample::new()).expect("logged");
        assert_eq!((e.id, e.x, e.y, e.slot, e.freq), (1_234_567, 1200, 3, 2, 43_998_750));
        assert_eq!(e.text.as_bytes(), b"MEETING MOVED TO 1930");
        assert_eq!((t.app.badge(), t.app.log_unread), (before.0 + 1, before.1 + 1), "DEC-22: in the mail badge and the log's count");
        t.app.set.pocsag_cap = 42;
        assert!(t.app.pager_hit(&page(1_234_567, b"NOT FOR US"), &live, &crate::sample::Sample::new()).is_none(), "filtered");
        assert!(t.app.pager_hit(&page(42, b""), &live, &crate::sample::Sample::new()).is_some_and(|e| e.text.as_bytes() == b"(tone only)"));
    }

    /// DEC-4.2: tone-only pages, and pages without a letter or digit, are dropped (no toast, no record, counted as
    /// hidden), except for the capcode the filter names; any page with a letter or digit stays.
    #[test]
    fn dec_4_2_tone_only_and_empty_pages_hidden() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        let live = LiveAll::default();
        let badge = t.app.badge();
        for text in [&b""[..], b"   ", b"|%", b"-- ."] {
            assert!(t.app.pager_hit(&page(460_292, text), &live, &crate::sample::Sample::new()).is_none(), "{text:?} hidden");
        }
        assert!(t.app.toast.is_none() && t.app.badge() == badge && t.app.pages_boot == 0, "nothing counted");
        assert_eq!(t.app.pages_hidden, 4, "DEC-20.1: counted as hidden");
        for text in [&b"|u"[..], b"O%", b"---- 911 ----"] {
            assert!(t.app.pager_hit(&page(460_293, text), &live, &crate::sample::Sample::new()).is_some(), "{text:?} has a letter or digit: shown");
        }
        assert!(t.app.pager_hit(&page(873_253, b"OK"), &live, &crate::sample::Sample::new()).is_some(), "a short page stays");
        assert!(t.app.pager_hit(&page(873_254, b"5"), &live, &crate::sample::Sample::new()).is_some(), "a one-digit page stays");
        assert!(t.app.pager_hit(&page(873_255, b"555-1234"), &live, &crate::sample::Sample::new()).is_some(), "a phone number stays");
        assert!(t.app.pager_hit(&page(873_256, b"OK!"), &live, &crate::sample::Sample::new()).is_some());
        t.app.set.pocsag_cap = 460_292;
        assert!(t.app.pager_hit(&page(460_292, b""), &live, &crate::sample::Sample::new()).is_some_and(|e| e.text.as_bytes() == b"(tone only)"), "the filter's capcode shows its tones");
    }

    /// DEC-4.3: the same page (capcode, function, text) again within 10 minutes is dropped, even with 15 other
    /// pages between; from another capcode, with other text, or after 10 minutes it shows.
    #[test]
    fn dec_4_3_repeats_hidden() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        let live = LiveAll::default();
        t.app.now = 5_000;
        assert!(t.app.pager_hit(&page(1_920_424, b"CASE 0255"), &live, &crate::sample::Sample::new()).is_some());
        t.app.now = 35_000;
        assert!(t.app.pager_hit(&page(1_920_424, b"CASE 0255"), &live, &crate::sample::Sample::new()).is_none(), "repeat hidden");
        assert!(t.app.pager_hit(&page(1_920_383, b"CASE 0255"), &live, &crate::sample::Sample::new()).is_some(), "another capcode: a group page");
        assert!(t.app.pager_hit(&page(1_920_424, b"CASE 0256"), &live, &crate::sample::Sample::new()).is_some(), "other text");
        for k in 0..13 {
            assert!(t.app.pager_hit(&page(2_000 + k, b"OTHER"), &live, &crate::sample::Sample::new()).is_some());
        }
        t.app.now = 580_000;
        assert!(t.app.pager_hit(&page(1_920_424, b"CASE 0255"), &live, &crate::sample::Sample::new()).is_none(), "15 pages later, 9 min 35 s on: still a repeat");
        assert_eq!(t.app.pages_hidden, 2);
        t.app.now = 606_000;
        assert!(t.app.pager_hit(&page(1_920_424, b"CASE 0255"), &live, &crate::sample::Sample::new()).is_some(), "past 10 minutes it shows again");
        assert_eq!(t.app.pages_boot, 17);
    }

    /// DEC-24, DEC-24.1, DEC-24.2 (decision 514): a named capcode's pages carry its name (the toast's head, the
    /// card); its tone-only pages show (a pager's own alert); Named only (0 4 2 6) keeps only the named capcodes'
    /// pages, the capcode filter going first when set.
    #[test]
    fn dec_24_named_capcodes() {
        use crate::data::{Data, Op};
        use crate::pager::PagerName;
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        let live = LiveAll::default();
        let d = crate::sample::Sample::new();
        assert!(d.request(Op::PagerName(3, Some(PagerName::check(1_234_567, b"Fire hall 3").unwrap()))));
        assert_eq!(d.pager_name_of(1_234_567).unwrap().as_bytes(), b"Fire hall 3");
        assert!(d.pager_name_of(1_234_568).is_none());
        let e = t.app.pager_hit(&page(1_234_567, b"STRUCTURE FIRE"), &live, &d).expect("shown");
        assert_eq!(e.id, 1_234_567, "logged by capcode");
        assert!(e.name.is_empty(), "the name isn't stored with the page: a name given later shows on it too");
        assert_eq!(t.app.toast.unwrap().head.as_bytes(), b"Pager Fire hall 3");
        assert_eq!(t.app.last_page_name.as_bytes(), b"Fire hall 3", "for the card");
        let mut shown = e;
        super::page_named(&d, &mut shown);
        assert_eq!(shown.name.as_bytes(), b"Fire hall 3");
        // DEC-24.1: a named capcode's tone-only page shows; another's stays hidden (DEC-4.2)
        assert!(t.app.pager_hit(&page(1_234_567, b""), &live, &d).is_some_and(|e| e.text.as_bytes() == b"(tone only)"));
        assert!(t.app.pager_hit(&page(7_777, b""), &live, &d).is_none());
        assert!(t.app.pager_hit(&page(7_777, b"OTHER"), &live, &d).is_some());
        assert!(t.app.last_page_name.is_empty(), "an unnamed capcode: none");
        // DEC-24.2: Named only
        t.app.set.pocsag_named = true;
        assert!(t.app.pager_hit(&page(7_777, b"OTHER 2"), &live, &d).is_none(), "not named: dropped");
        assert!(t.app.pager_hit(&page(1_234_567, b"SECOND CALL"), &live, &d).is_some());
        t.app.set.pocsag_cap = 7_777;
        assert!(t.app.pager_hit(&page(7_777, b"OTHER 3"), &live, &d).is_some(), "the capcode filter goes first");
        assert!(t.app.pager_hit(&page(1_234_567, b"THIRD CALL"), &live, &d).is_none());
        // a name as the radio keeps one
        assert!(PagerName::check(0, b"x").is_err() && PagerName::check(2_097_152, b"x").is_err());
        assert!(PagerName::check(5, b"").is_err() && PagerName::check(5, b"   ").is_err() && PagerName::check(5, b"ABCDEFGHIJKLM").is_err());
        assert!(PagerName::check(5, b"caf\xc3\xa9").is_err() && PagerName::check(2_097_151, b"ABCDEFGHIJKL").is_ok());
    }

    /// DEC-7: with Popups (0 4 4) off a page still counts in the log's unread and is logged, but shows no toast.
    #[test]
    fn popups_off_logs_without_a_toast() {
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        t.app.set.popups = false;
        let mut live = LiveAll::default();
        live.slots[0].freq = 43_998_750;
        let before = (t.app.badge(), t.app.log_unread);
        assert!(t.app.pager_hit(&page(7, b"QUIET"), &live, &crate::sample::Sample::new()).is_some(), "still logged");
        assert_eq!((t.app.badge(), t.app.log_unread), (before.0 + 1, before.1 + 1), "DEC-22: in the mail badge and the log's count");
        assert!(t.app.toast.is_none(), "no toast with Popups off");
        t.app.set.popups = true;
        t.app.pager_hit(&page(7, b"LOUD"), &live, &crate::sample::Sample::new());
        assert!(t.app.toast.is_some(), "a toast with Popups on");
    }

    /// DEC-4.5: a long page is one first record (unread, its first 64 characters, marked long) and its later parts
    /// (64 characters each, read already, no name): one unread page in the mail badge and the log's count, one
    /// toast; a page of 64 characters or fewer has no parts. A refused part stops the rest.
    #[test]
    fn dec_4_5_long_page_parts_not_counted_as_unread() {
        use crate::data::PART_LONG;
        let mut t = Harness { app: App::new(crate::tests::set(), crate::tests::alert()) };
        t.app.set.pocsag_on = true;
        let live = LiveAll::default();
        let text: std::vec::Vec<u8> = (0..240usize).map(|i| b'A' + (i % 26) as u8).collect();
        let before = (t.app.badge(), t.app.log_unread, t.app.pages_unread);
        let p = page(1_234_567, &text);
        let e = t.app.pager_hit(&p, &live, &crate::sample::Sample::new()).expect("shown");
        assert_eq!((e.part, e.unread, e.text.as_bytes()), (PART_LONG, true, &text[..64]));
        let mut parts = std::vec::Vec::new();
        super::log_parts(&e, &p, &mut |c| {
            parts.push(*c);
            true
        });
        assert_eq!(parts.len(), 3);
        for (k, c) in parts.iter().enumerate() {
            assert_eq!((c.part as usize, c.unread, c.id, c.text.as_bytes()), (k + 1, false, 1_234_567, &text[64 * (k + 1)..(64 * (k + 2)).min(240)]));
            assert!(c.is_part() && c.name.is_empty());
        }
        assert_eq!((t.app.badge(), t.app.log_unread, t.app.pages_unread), (before.0 + 1, before.1 + 1, before.2 + 1), "one page, counted once");
        // the store's queue full after the first part: none after it
        let mut n = 0;
        super::log_parts(&e, &p, &mut |_| {
            n += 1;
            false
        });
        assert_eq!(n, 1);
        // 64 characters: a whole event, no parts
        let p = page(1_234_568, &text[..64]);
        let e = t.app.pager_hit(&p, &live, &crate::sample::Sample::new()).expect("shown");
        assert_eq!(e.part, 0);
        super::log_parts(&e, &p, &mut |_| panic!("no parts"));
        // 65: a first record and one part of one character
        let p = page(1_234_569, &text[..65]);
        let e = t.app.pager_hit(&p, &live, &crate::sample::Sample::new()).expect("shown");
        let mut parts = std::vec::Vec::new();
        super::log_parts(&e, &p, &mut |c| {
            parts.push(*c);
            true
        });
        assert_eq!((e.part, parts.len(), parts[0].text.as_bytes()), (PART_LONG, 1, &text[64..65]));
    }

    /// DEC-23, DEC-23.2: 0 4 2 5's three speeds in the order they are stored (1200 first, so older settings keep
    /// theirs); a value from newer firmware reads 1200.
    #[test]
    fn speeds_in_stored_order() {
        let app = App::new(crate::tests::set(), crate::tests::alert());
        let mut got = [0u16; 4];
        for (v, g) in got.iter_mut().enumerate() {
            app.set.pocsag_fast = v as u8;
            *g = app.pager_baud();
        }
        assert_eq!(got, [1200, 2400, 512, 1200]);
        assert_eq!(crate::settings::PAGER_SPEEDS.iter().collect::<std::vec::Vec<_>>(), ["1200", "2400", "512"]);
    }
}
