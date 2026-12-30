//! What the scan's review before 0.9.20 found (ferrite#911), each failing without its fix, and wide random runs.
use super::*;
use std::{println, vec};

fn rnd(s: &mut u32) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s
}

struct L(u16, Vec<u16>);
impl List for L {
    fn len(&self) -> u16 { self.0 }
    fn at(&self, i: u16) -> Option<Freq10> { Some(mhz(146) + i as u32 * 1_250) }
    fn priority(&self, k: u8) -> Option<u16> { self.1.get(k as usize).copied() }
}

/// one visit to `pos` with a carrier; tone heard from `at` ms on. Returns (left after, hit)
fn visit(s: &mut Scan, l: &L, pos: u16, t: u32, heard_at: u32) -> (u32, bool) {
    (s.pos, s.st, s.look) = (pos, St::Step(t), None);
    (t + 1..t + 1_000).find_map(|n| {
        let o = s.tick_toned(l, n, n - t > 20, Tone::Ctcss(n - t >= heard_at));
        (o.hit.is_some() || s.pos != pos).then_some((n - t, o.hit.is_some()))
    }).unwrap()
}

#[test]
fn a_hit_between_clears_the_failed_wait() {
    let (l, mut s) = (L(10, vec![]), Scan::new());
    assert!(!visit(&mut s, &l, 3, 1_000, 900).1);
    assert!(visit(&mut s, &l, 3, 3_000, 150).1, "its call heard");
    assert!(!visit(&mut s, &l, 3, 6_000, 900).1, "the repeater's tail, no tone");
    assert!(visit(&mut s, &l, 3, 9_000, 150).1, "the answer, its tone 150 ms in: heard");
}

#[test]
fn a_carrier_drop_in_a_known_tone_wait_forgets() {
    let (l, mut s) = (L(10, vec![]), Scan::new());
    visit(&mut s, &l, 3, 1_000, 900);
    visit(&mut s, &l, 3, 2_000, 900);
    // known; the carrier is seen to drop while on the stop
    (s.pos, s.st) = (3, St::Step(3_000));
    s.tick_toned(&l, 3_036, true, Tone::Ctcss(false));
    s.tick_toned(&l, 3_037, false, Tone::Ctcss(false));
    assert!(visit(&mut s, &l, 3, 4_000, 150).1, "a new carrier with the right tone");
}

fn prio_setup(len: u16) -> (ChanScans, [Scan; 3]) {
    let (mut cs, mut sc) = (ChanScans::new(), [Scan::new(); 3]);
    for c in [C::ScanSet { slot: 0, len }, C::ScanPrio { slot: 0, k: 0, pos: 7 }, C::ScanResume { slot: 0, code: 5 }, C::ScanChans { slot: 0, from: 2, prio_s: 2 }] {
        cs.cmd(&c, &mut sc, 0);
    }
    for p in 0..len {
        cs.cmd(&C::ScanEntry { slot: 0, pos: p, rx: mhz(146) + p as u32 * 1_250 }, &mut sc, 0);
    }
    (cs, sc)
}

/// on a call at 2, the list goes again as the priority look falls due: the call must not become a hit on 7
#[test]
fn a_list_sent_again_makes_no_false_priority_hit() {
    let (mut cs, mut sc) = prio_setup(10);
    let mut t = 0;
    while t < 1_900 { t += 10; cs.tick(0, &mut sc[0], t, true, Tone::Off); }
    assert!(sc[0].on_hit() && sc[0].pos() == 2);
    cs.cmd(&C::ScanSet { slot: 0, len: 10 }, &mut sc, t);
    cs.cmd(&C::ScanPrio { slot: 0, k: 0, pos: 7 }, &mut sc, t);
    let mut tuned = 2;
    while t < 2_500 {
        t += 10;
        let o = cs.tick(0, &mut sc[0], t, tuned == 2, Tone::Off); // only 2 has a carrier
        if let Some(f) = o.tune { tuned = (f - mhz(146)) / 1_250; }
        assert_ne!(o.hit, Some(7), "t {t}: a hit on the priority channel while tuned to {tuned}");
        if t % 100 == 0 {
            if let Some((_, p)) = cs.want(&sc) {
                if let Some((_, f)) = cs.cmd(&C::ScanEntry { slot: 0, pos: p, rx: mhz(146) + p as u32 * 1_250 }, &mut sc, t) { tuned = (f - mhz(146)) / 1_250; }
            }
        }
    }
}

/// the look falls due after the stop's own frequency came again, before the priority channel's
#[test]
fn a_priority_look_not_yet_known_doesnt_stop_the_scan_for_good() {
    let (mut cs, mut sc) = prio_setup(10);
    let mut t = 0;
    while t < 1_900 { t += 10; cs.tick(0, &mut sc[0], t, true, Tone::Off); }
    cs.cmd(&C::ScanSet { slot: 0, len: 10 }, &mut sc, t);
    cs.cmd(&C::ScanPrio { slot: 0, k: 0, pos: 7 }, &mut sc, t);
    cs.cmd(&C::ScanEntry { slot: 0, pos: 2, rx: mhz(146) + 2_500 }, &mut sc, t);
    while t < 2_010 { t += 10; cs.tick(0, &mut sc[0], t, true, Tone::Off); }
    let (mut tunes, from) = (0, t);
    while t < from + 60_000 {
        t += 10;
        tunes += cs.tick(0, &mut sc[0], t, false, Tone::Off).tune.is_some() as u32;
        if let Some((_, p)) = cs.want(&sc) {
            cs.cmd(&C::ScanEntry { slot: 0, pos: p, rx: mhz(146) + p as u32 * 1_250 }, &mut sc, t);
        }
    }
    assert!(tunes > 10, "{tunes} tunes in a minute; pending {:?}, look {:?}", cs.pending, sc[0].look);
}

#[test]
fn stop_on_hit_stops_on_a_priority_hit_too() {
    let l = L(10, vec![7]);
    let mut s = Scan { resume: Resume::Never, prio_ms: 1_000, ..Scan::new() };
    s.start(0, 0);
    let (mut t, mut tuned) = (0, l.at(0));
    let o = loop {
        t += 10;
        let look = s.look.is_some();
        let o = s.tick(&l, t, look && tuned == l.at(7));
        if o.tune.is_some() { tuned = o.tune; }
        if o.hit.is_some() { break o; }
        assert!(t < 5_000);
    };
    assert!(o.ended && !s.running(), "{o:?} {:?}", s.st);
}

/// a priority channel with a call every few seconds: how often each stop is visited
fn prio_share(len: u16, prio: u16, every: u32) -> Vec<u32> {
    let l = L(len, vec![prio]);
    let mut s = Scan { resume: Resume::Time(1), prio_ms: 1_000, ..Scan::new() };
    s.start(0, 0);
    let (mut t, mut tuned, mut n) = (0u32, 0u16, vec![0; len as usize]);
    while t < 600_000 {
        t += 10;
        let open = tuned == prio && t % every < 1_500;
        s.quiet = !open;
        let o = s.tick(&l, t, open);
        if let Some(f) = o.tune {
            tuned = ((f - mhz(146)) / 1_250) as u16;
            if s.look.is_none() && tuned < len { n[tuned as usize] += 1; }
        }
    }
    n
}

#[test]
fn a_busy_priority_channel_starves_nothing() {
    for (len, prio) in [(200, 5), (200, 200), (256, 100)] {
        let n = prio_share(len, prio, 3_000);
        let (lo, hi) = (n.iter().min().unwrap(), n.iter().max().unwrap());
        println!("len {len} prio {prio}: least {lo}, most {hi}, never {}", n.iter().filter(|x| **x == 0).count());
    }
    for (len, prio) in [(200, 5), (200, 200), (256, 100)] {
        assert!(prio_share(len, prio, 3_000).iter().all(|&x| x > 0), "{len} {prio}");
    }
}

/// `slots` slots scanning at once, each its own list, one answer a tick: stops a slot in 60 s (18 ms a stop each)
fn many(slots: usize, len: u16, ui: u32) -> [u32; 3] {
    let (mut cs, mut sc) = (ChanScans::new(), [Scan::new(); 3]);
    for i in 0..slots as u8 {
        cs.cmd(&C::ScanSet { slot: i, len }, &mut sc, 0);
        cs.cmd(&C::ScanChans { slot: i, from: 0, prio_s: 0 }, &mut sc, 0);
    }
    let (mut n, mut t, mut at) = ([0; 3], 0u32, 0u32);
    while t < 60_000 {
        t += 10;
        for i in 0..slots {
            sc[i].quiet = t % 20 == 0;
            if cs.tick(i, &mut sc[i], t, false, Tone::Off).tune.is_some() { n[i] += 1; }
        }
        if t >= at {
            at = t + ui;
            if let Some((s, p)) = cs.want(&sc) {
                if cs.cmd(&C::ScanEntry { slot: s, pos: p, rx: mhz(146) + p as u32 * 1_250 }, &mut sc, t).is_some() { n[s as usize] += 1; }
            }
        }
    }
    n
}

#[test]
fn slots_scanning_together_share() {
    let mut bad = vec![];
    for ui in [10, 30, 60] {
        for slots in 1..=3 {
            for len in [16, 33, 64, 200] {
                let n = many(slots, len, ui);
                println!("ui {ui} ms, {slots} slots x {len}: {n:?}");
                if n[..slots].iter().max().unwrap() > &(2 * n[..slots].iter().min().unwrap()) { bad.push((ui, slots, len, n)); }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// SCAN-22 with a slow UI: every channel's input is visited, up and down
#[test]
fn inputs_are_visited_down_too() {
    for (up, ui) in [(true, 0), (false, 0), (true, 60), (false, 60), (true, 150), (false, 150)] {
        let mut z = zone(100, 0);
        for c in z.iter_mut() { c.tx = c.rx + 60_000; }
        let mut r = Radio::new(z.clone(), false, &[]);
        r.ui_ms = ui;
        r.cmd(C::ScanTx(true));
        r.start(0, 5);
        let now = r.now;
        r.cs.dir(0, &mut r.scans[0], up, now);
        r.run(60_000);
        let n = |f: Freq10| r.tunes.iter().filter(|t| t.2 == f).count();
        let rx: usize = z.iter().map(|c| n(c.rx)).sum();
        let tx: usize = z.iter().map(|c| n(c.tx)).sum();
        println!("up {up} ui {ui}: rx visits {rx}, input visits {tx}");
        assert!(tx * 10 >= rx * 8, "up {up} ui {ui}: rx {rx}, inputs {tx}");
    }
}

#[test]
fn scan_inputs_changed_on_a_hit_keeps_the_channel() {
    let (mut cs, mut sc) = prio_setup(10);
    let mut t = 0;
    while !sc[0].on_hit() { t += 10; cs.tick(0, &mut sc[0], t, true, Tone::Off); }
    cs.cmd(&C::ScanEntry { slot: 0, pos: 6, rx: mhz(147) }, &mut sc, t);
    assert_eq!(cs.chan(&sc[0]), 2);
    cs.cmd(&C::ScanTx(true), &mut sc, t);
    assert_eq!(cs.chan(&sc[0]), 2, "still on channel 2");
}

/// every stop skipped: the scan must say it ended
#[test]
fn a_zone_of_skipped_channels_ends_and_says_so() {
    for len in [60u16, 5, 20] {
        let (mut cs, mut sc) = (ChanScans::new(), [Scan::new(); 3]);
        cs.cmd(&C::ScanSet { slot: 0, len }, &mut sc, 0);
        cs.cmd(&C::ScanChans { slot: 0, from: 0, prio_s: 0 }, &mut sc, 0);
        let (mut told, mut asks, mut t) = (false, 0, 0);
        while t < 20_000 {
            t += 10;
            if cs.is_on(0) && cs.tick(0, &mut sc[0], t, false, Tone::Off).ended { told = true; cs.off(0); }
            if let Some((_, p)) = cs.want(&sc) {
                asks += 1;
                cs.cmd(&C::ScanEntry { slot: 0, pos: p, rx: 0 }, &mut sc, t);
            }
        }
        println!("len {len}: running {}, told {told}, asks {asks}", sc[0].running());
        assert!(told, "len {len}: running {} and never said it ended; {asks} asks", sc[0].running());
    }
}

/// SCAN-9: the scan starts on a channel with its Skip flag, a call on it
#[test]
fn a_skipped_start_channel_is_no_hit() {
    let (mut cs, mut sc) = (ChanScans::new(), [Scan::new(); 3]);
    cs.cmd(&C::ScanSet { slot: 0, len: 5 }, &mut sc, 0);
    cs.cmd(&C::ScanChans { slot: 0, from: 2, prio_s: 0 }, &mut sc, 0);
    cs.cmd(&C::ScanEntry { slot: 0, pos: 2, rx: 0 }, &mut sc, 5);
    for t in [10, 20, 30, 40, 50] {
        assert_eq!(cs.tick(0, &mut sc[0], t, true, Tone::Off).hit, None);
    }
}

/// * on 2, then a channel is put in before it (or Local is found in another order): the skip stays with the channel
#[test]
fn a_skip_follows_its_channel_when_the_list_changes() {
    let (mut cs, mut sc) = prio_setup(10);
    let mut t = 0;
    while !sc[0].on_hit() { t += 10; cs.tick(0, &mut sc[0], t, true, Tone::Off); }
    cs.skip_once(0, &mut sc[0], t);
    cs.cmd(&C::ScanSet { slot: 0, len: 11 }, &mut sc, t);
    for pos in [NO_WANT, 3] {
        cs.cmd(&C::ScanSkipAt { slot: 0, pos }, &mut sc, t); // the UI's, as the channels moved
    }
    // position 0 is new: the old channel p is at p + 1 now
    let f = |p: u16| mhz(146) + p as u32 * 1_250;
    let mut seen = BTreeSet::new();
    while t < 10_000 {
        t += 10;
        if let Some(f) = cs.tick(0, &mut sc[0], t, false, Tone::Off).tune { seen.insert(f); }
        if let Some((_, p)) = cs.want(&sc) {
            let rx = if p == 0 { mhz(150) } else { f(p - 1) };
            if let Some((_, f)) = cs.cmd(&C::ScanEntry { slot: 0, pos: p, rx }, &mut sc, t) { seen.insert(f); }
        }
    }
    assert!(!seen.contains(&f(2)) && seen.contains(&f(1)), "the skipped one scanned: {}, its neighbour: {}", seen.contains(&f(2)), seen.contains(&f(1)));
}

/// sizes, bands, a slow UI, both ways: every stop comes round, about as often as the others
#[test]
fn every_stop_comes_round() {
    let mut s = 0x1234_5678u32;
    let sizes = [(1, 0), (2, 0), (16, 0), (17, 0), (31, 0), (32, 0), (33, 0), (64, 0), (128, 0), (129, 0), (200, 56), (1, 1), (1, 31), (31, 1), (3, 200), (200, 3), (16, 17), (16, 16), (250, 250), (300, 211), (300, 213)];
    for (v, u) in sizes {
        for ui in [0, 25, 70, 200] {
            for dual in [false, true] {
                let mut z = zone(v, u);
                if rnd(&mut s) % 2 == 0 { for i in (1..z.len()).rev() { z.swap(i, rnd(&mut s) as usize % (i + 1)); } }
                let n = z.len();
                let prio: Vec<u16> = if n > 4 && rnd(&mut s) % 2 == 0 { vec![rnd(&mut s) as u16 % n as u16] } else { vec![] };
                let mut r = Radio::new(z.clone(), dual, &prio);
                r.ui_ms = ui;
                r.start(rnd(&mut s) as u16 % n as u16, 5);
                let up = rnd(&mut s) % 2 == 0;
                let now = r.now;
                r.cs.dir(0, &mut r.scans[0], up, now);
                r.run(n as u32 * ui.max(20) * 2 + 3_000); // learned
                let from = r.now;
                r.run((n as u32 * ui.max(20) * 8).max(10_000));
                let mut c: BTreeMap<Freq10, usize> = z.iter().map(|c| (c.rx, 0)).collect();
                for t in r.tunes.iter().filter(|t| t.0 >= from) { *c.get_mut(&t.2).unwrap() += 1; }
                for b in [0u8, 1] {
                    let x: Vec<usize> = c.iter().filter(|(f, _)| crate::freq::band(**f).1 == b && !prio.iter().any(|&p| z[p as usize].rx == **f)).map(|x| *x.1).collect();
                    if x.len() < 2 { continue; }
                    let (lo, hi) = (*x.iter().min().unwrap(), *x.iter().max().unwrap());
                    assert!(lo > 0 && hi <= lo + 2 + if prio.is_empty() { 0 } else { hi / 5 + 3 }, "{v}+{u} ui {ui} dual {dual} up {up} prio {prio:?}, band {b}: {lo} to {hi}");
                }
            }
        }
    }
}

/// random zones and calls; a call longer than two laps with the right tone is heard, dual on and off
#[test]
fn long_calls_are_heard() {
    let mut s = 0x9E37_79B9u32;
    let mut missed = vec![];
    for case in 0..400 {
        let (v, u) = (1 + rnd(&mut s) as u16 % 40, rnd(&mut s) as u16 % 40);
        let mut z = zone(v, u);
        for c in z.iter_mut() { if rnd(&mut s) % 3 == 0 { c.tone = 885; } }
        let n = z.len();
        let ui = [0, 0, 20, 60][rnd(&mut s) as usize % 4];
        let dual = rnd(&mut s) % 2 == 0;
        let prio: Vec<u16> = (0..rnd(&mut s) % 3).map(|_| rnd(&mut s) as u16 % n as u16).collect();
        let mut r = Radio::new(z.clone(), dual, &prio);
        r.ui_ms = ui;
        r.start(rnd(&mut s) as u16 % n as u16, 1);
        r.run(4_000 + n as u32 * ui * 2);
        for k in 0..6 {
            let p = rnd(&mut s) as usize % n;
            // sometimes a wrong tone first on it, with a gap of a lap and more
            if z[p].tone != 0 && rnd(&mut s) % 2 == 0 {
                r.calls = vec![Call { f: z[p].rx, from: r.now, to: r.now + 3_000, tone: 1_000 }];
                r.run(3_000 + 500 + n as u32 * ui.max(25));
            }
            let len = 1_500 + n as u32 * ui.max(25) * 2;
            let h = r.hits.len();
            r.calls = vec![Call { f: z[p].rx, from: r.now, to: r.now + len, tone: z[p].tone }];
            r.run(len);
            if !r.hits[h..].iter().any(|x| x.f == z[p].rx) {
                println!("case {case} call {:?} hits {:?} st {:?} pos {}", (r.calls[0].from, r.calls[0].to), &r.hits[h.saturating_sub(2)..], r.scans[0].st, r.scans[0].pos());
                for t in r.tunes.iter().filter(|t| t.0 + 60 > r.calls[0].from && t.2 == z[p].rx || t.0 + 300 > r.calls[0].from && t.0 < r.calls[0].from + 100) { println!("   {t:?}"); }
                missed.push((case, k, v, u, p, z[p].tone, ui, dual, prio.clone())); }
            r.run(1_800 + rnd(&mut s) % 300);
        }
    }
    println!("missed {}: {:?}", missed.len(), &missed[..missed.len().min(12)]);
    assert!(missed.is_empty());
}

#[test]
fn stuck_case() {
    let mut s = 0x9E37_79B9u32;
    let mut stuck = vec![];
    let mut total = 0;
    for _ in 0..600 {
        let (v, u) = (1 + rnd(&mut s) as u16 % 40, rnd(&mut s) as u16 % 40);
        let z = zone(v, u);
        let n = z.len();
        let ui = [0, 20, 60][rnd(&mut s) as usize % 3];
        let dual = rnd(&mut s) % 2 == 0;
        let prio: Vec<u16> = (0..rnd(&mut s) % 3).map(|_| rnd(&mut s) as u16 % n as u16).collect();
        let mut r = Radio::new(z.clone(), dual, &prio);
        r.ui_ms = ui;
        r.start(rnd(&mut s) as u16 % n as u16, 1);
        r.run(30_000);
        let k = r.tunes.len();
        r.run(30_000);
        total += 1;
        if r.tunes.len() == k { stuck.push((v, u, ui, dual, prio.clone(), r.cs.pending[0], r.scans[0].look, r.scans[0].pos(), r.cs.want(&r.scans), r.ui_seen)); }
    }
    println!("stuck {} of {total}", stuck.len());
    for x in stuck.iter().take(12) { println!("{x:?}"); }
    assert!(stuck.is_empty());
}

/// As the watch gives turns: one path, the active slot 150 ms, each other 70 ms; a stop is left 20 ms into its listen.
#[test]
fn watched_scans_in_turns() {
    println!("CACHE {CACHE} AHEAD {AHEAD}");
    let mut starved = vec![];
    for slots in 2..=3usize {
        for len in [16u16, 33, 64, 200] {
            for ui in [10u32, 20, 30, 60] {
                let (mut cs, mut sc) = (ChanScans::new(), [Scan::new(); 3]);
                for i in 0..slots as u8 {
                    cs.cmd(&C::ScanSet { slot: i, len }, &mut sc, 0);
                    cs.cmd(&C::ScanChans { slot: i, from: 0, prio_s: 0 }, &mut sc, 0);
                }
                let (mut n, mut had, mut t, mut on, mut since, mut at, mut seen) = ([0u32; 3], [0u32; 3], 0u32, 0usize, 0u32, 0u32, None);
                while t < 60_000 {
                    t += 10;
                    if t - since >= if on == 0 { 150 } else { 70 } { (on, since) = ((on + 1) % slots, t); }
                    had[on] += 10;
                    sc[on].quiet = t % 20 == 0;
                    if cs.tick(on, &mut sc[on], t, false, Tone::Off).tune.is_some() { n[on] += 1; }
                    let w = cs.want(&sc);
                    if t >= at && w != seen {
                        (at, seen) = (t + ui, w);
                        if let Some((s, p)) = w {
                            if cs.cmd(&C::ScanEntry { slot: s, pos: p, rx: mhz(146) + p as u32 * 1_250 }, &mut sc, t).is_some() { n[s as usize] += 1; }
                        }
                    }
                }
                let rate: Vec<u32> = (0..slots).map(|i| n[i] * 1_000 / had[i]).collect();
                println!("{slots} slots x {len}, ui {ui}: stops {n:?}, a second of its own time {rate:?}");
                if rate.iter().any(|&r| r < 5) { starved.push((slots, len, ui, n)); }
            }
        }
    }
    assert!(starved.is_empty(), "{starved:?}");
}

/// The same scan, the same answers wherever the ms clock is: across its wrap and the 64 ms times' (every 70 min).
#[test]
fn the_clocks_wrap_changes_nothing() {
    let run = |base: u32, seed: u32| {
        let l = L(12, vec![5]);
        let mut s = Scan { resume: Resume::Time(2), prio_ms: 2_000, ..Scan::new() };
        s.start(0, base);
        let (mut r, mut t, mut tuned, mut at, mut out) = (seed, 0u32, 0u16, 0u32, vec![]);
        let mut on = [0u32; 12];
        while t < 120_000 {
            t += 5 + rnd(&mut r) % 12;
            if rnd(&mut r) % 60 == 0 { on[rnd(&mut r) as usize % 12] = t + rnd(&mut r) % 9_000; }
            let open = on[tuned as usize] > t && t - at > 35;
            s.quiet = on[tuned as usize] <= t && t - at > 13;
            let tone = if tuned % 3 == 0 { Tone::Ctcss(open && t - at > 130 && on[tuned as usize] % 2 == 0) } else { Tone::Off };
            let o = s.tick_toned(&l, base.wrapping_add(t), open, tone);
            if let Some(f) = o.tune { (tuned, at) = (((f - mhz(146)) / 1_250) as u16, t); }
            if o != Out::default() { out.push((t, o)); }
        }
        out
    };
    let mut total = 0;
    for seed in 1..60 {
        let a = run(0, seed * 7919);
        total += a.iter().filter(|x| x.1.hit.is_some()).count();
        for base in [0u32.wrapping_sub(60_032), (1 << 22) - 60_032, 1 << 31] { assert_eq!(a, run(base, seed * 7919), "base {base}"); }
    }
    println!("{total} hits");
    assert!(total > 200);
}

#[test]
fn stuck_share_by_ui() {
    for ui in [10u32, 20, 30, 40, 60] {
        for dual in [false, true] {
            let mut s = 77u32;
            let mut stuck = 0;
            for _ in 0..200 {
                let z = zone(20 + rnd(&mut s) as u16 % 30, 20 + rnd(&mut s) as u16 % 30);
                let n = z.len() as u32;
                let mut r = Radio::new(z, dual, &[(rnd(&mut s) % n) as u16]);
                r.ui_ms = ui;
                r.start((rnd(&mut s) % n) as u16, 1);
                r.run(20_000);
                let k = r.tunes.len();
                r.run(5_000);
                stuck += (r.tunes.len() == k) as u32;
            }
            println!("ui {ui} ms, dual {dual}: stuck {stuck} of 200");
        }
    }
}

/// A list sent again at any moment of a running scan (the channels changed): does the scan ever stall for good, or stop
/// on a channel without a call?
#[test]
fn a_list_sent_again_any_time() {
    let mut s = 4242u32;
    let (mut stuck, mut wrong, mut runs) = (0, 0, 0);
    for _ in 0..3_000 {
        let z = zone(12, 12);
        let mut r = Radio::new(z.clone(), rnd(&mut s) % 2 == 0, &[(rnd(&mut s) % 24) as u16]);
        r.start((rnd(&mut s) % 24) as u16, 1);
        // one long call on another channel than the priority one
        let p = (r.prio[0] as usize + 1 + rnd(&mut s) as usize % 23) % 24;
        r.calls = vec![Call { f: z[p].rx, from: 0, to: 9_000, tone: 0 }];
        r.run(3_000 + rnd(&mut s) % 4_000);
        r.feed();
        r.run(8_000);
        let k = r.tunes.len();
        r.run(8_000);
        runs += 1;
        stuck += (r.tunes.len() == k) as u32;
        wrong += r.hits.iter().any(|h| h.pos != p as u16) as u32;
    }
    println!("{runs} runs: {stuck} stuck for good, {wrong} with a hit on another channel than the call's");
    assert!(stuck == 0 && wrong == 0);
}

#[test]
fn watched_and_aprs_slots_beside_a_scan() {
    let mut s = 99u32;
    let mut worst = (0, 0, 0);
    for case in 0..300 {
        let (v, u) = (1 + rnd(&mut s) as u16 % 40, rnd(&mut s) as u16 % 40);
        let dual = rnd(&mut s) % 2 == 0;
        let mut r = Radio::new(zone(v, u), dual, &[]);
        r.set = [0b011, 0b101, 0b111][rnd(&mut s) as usize % 3];
        if r.set & 4 != 0 && rnd(&mut s) % 2 == 0 { r.prio_slots = 0b100; }
        r.freq[1] = [mhz(145), mhz(433)][rnd(&mut s) as usize % 2];
        r.start(0, 1);
        r.run(5_000);
        let from = r.now;
        r.turns = Default::default();
        r.run(60_000);
        let seen: BTreeSet<Freq10> = r.tunes.iter().filter(|t| t.0 >= from).map(|t| t.2).collect();
        assert_eq!(seen.len(), (v + u) as usize, "case {case}: {v}+{u} set {:b} prio {:b}", r.set, r.prio_slots);
        for i in 1..3 {
            if r.set & 1 << i != 0 {
                let gap = r.turns[i].windows(2).map(|w| w[1] - w[0]).max().unwrap_or(60_000);
                if gap > worst.0 { worst = (gap, i, case); }
            }
        }
    }
    println!("the longest between two turns of a watched slot: {worst:?}");
    assert!(worst.0 < 1_500);
}

/// Standing carriers of another tone on `n` stops of 40: the time of a lap once they could be known
#[test]
fn many_wrong_tones_are_remembered() {
    let lap = |n: usize| {
        let mut z = zone(40, 0);
        for c in z.iter_mut().take(n) { c.tone = 885; }
        let mut r = Radio::new(z.clone(), false, &[]);
        r.calls = (0..n).map(|p| Call { f: z[p].rx, from: 0, to: u32::MAX, tone: 1_000 }).collect();
        r.start(39, 1);
        r.run(20_000);
        let from = r.now;
        r.run(40_000);
        40_000 / r.tunes.iter().filter(|t| t.0 >= from && t.2 == z[39].rx).count().max(1)
    };
    let l: Vec<usize> = [0, 4, 8, 9, 10, 12].into_iter().map(lap).collect();
    println!("laps, ms, with 0 4 8 9 10 12 of them: {l:?}");
    assert!(l[3] < 2 * l[2]);
}
