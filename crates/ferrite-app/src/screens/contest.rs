//! Compact on-radio Contest Mode UI (`page = 0`: 7-Contest Picker, `page = 1`: Operating Desk
//! with 3-row Caller Queue + One-Thumb `OK` ESM bar across RTTY, CW, FT8, and SSB).

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::contest::{ContestMode, EsmAction, CONTESTS, CONTEST_COUNT};
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::ModeLive;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const CYAN: u16 = BLUE;
const TOP_Y: i32 = w::SBAR_H;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ContestScr {
    pub page: u8,
    pub sel: u8,
}

pub fn open(app: &mut App) -> Screen {
    app.contest.ensure_init();
    Screen::Contest(ContestScr { page: 0, sel: app.contest.kind as u8 })
}

#[inline(never)]
pub(super) fn push_i32(b: &mut Buf<32>, mut v: i32) {
    if v < 0 {
        b.push(b"-");
        v = -v;
    }
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    let mut u = v as u32;
    loop {
        tmp[n] = b'0' + (u % 10) as u8;
        n += 1;
        u /= 10;
        if u == 0 || n == tmp.len() { break; }
    }
    while n > 0 {
        n -= 1;
        b.push(&tmp[n..n + 1]);
    }
}

#[inline(never)]
fn t12(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], fg: u16, bg: u16, bold: bool) {
    lcd.text4(x, y, s, if bold { &UI_12B } else { &UI_12 }, fg, bg);
}

#[inline(never)]
fn pill(lcd: &mut impl Panel, x: i32, y: i32, h: i32, s: &[u8], fg: u16, bg: u16) -> i32 {
    let pw = text4_width(s, &UI_12B) + 8;
    lcd.fill_r(x, y, pw, h, 3, bg);
    lcd.text4(x + 4, y + h - 4, s, &UI_12B, fg, bg);
    pw
}

#[inline(never)]
fn clamp_add(cur: u32, delta: i32, lo: u32, hi: u32) -> u32 {
    cur.saturating_add_signed(delta).clamp(lo, hi)
}

impl View for ContestScr {
    fn name(self) -> &'static str { "Contest" }
    fn title(self, _app: &App, b: &mut Buf<10>) { b.set(b"CONTEST"); }
    fn own_arrows(self) -> bool { true }

    fn key(mut self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) { return; }
        let k = e.key;
        if self.page == 0 {
            match k {
                Key::Up | Key::Down => {
                    self.sel = crate::contest::wrap_step(self.sel, if k == Key::Up { -1 } else { 1 }, CONTEST_COUNT as u8);
                    app.contest.select_contest(self.sel);
                }
                Key::Left | Key::Right => app.contest.cycle_mode(if k == Key::Left { -1 } else { 1 }),
                Key::Star => app.contest.sp = !app.contest.sp,
                Key::Hash => app.contest.cycle_my_exch(),
                Key::Digit(1..=7) | Key::Menu => {
                    if let Key::Digit(d) = k { self.sel = d - 1; }
                    app.contest.select_contest(self.sel);
                    self.page = 1;
                    app.screen = Screen::Contest(self);
                    app.contest_apply_radio();
                    return;
                }
                Key::Exit => { app.back(); return; }
                _ => {}
            }
            app.screen = Screen::Contest(self);
            return;
        }

        match k {
            Key::Up | Key::Down => app.contest_select_caller(if k == Key::Up { -1 } else { 1 }),
            Key::Left | Key::Right => app.contest.step_fix_exch(if k == Key::Left { -1 } else { 1 }),
            Key::Menu => app.contest_step_esm(),
            Key::Digit(d @ 1..=5) => {
                app.contest_send_macro(d);
                if d == 3 && !matches!(app.contest.mode, ContestMode::Ft8 | ContestMode::Ssb) {
                    let _ = app.contest.log_current_qso();
                }
            }
            Key::Digit(6) => match app.contest.mode {
                ContestMode::Ft8 => if let Some(h) = app.rad950_host_mut() {
                    let next = h.auto_answer.next();
                    h.set_auto_answer(next, 60);
                },
                ContestMode::Cw => app.rtcw.keyer.cfg.wpm = if app.rtcw.keyer.cfg.wpm >= 36 { 16 } else { app.rtcw.keyer.cfg.wpm + 2 },
                ContestMode::Rtty => if let Some(h) = app.rad950_host_mut() { h.aux_pwr = (h.aux_pwr & !3) | (((h.aux_pwr & 3) + 1) % 4); },
                ContestMode::Ssb => app.rtssb.cessb = !app.rtssb.cessb,
            },
            Key::Digit(d @ (7 | 9)) => if app.contest.step_band(if d == 7 { -1 } else { 1 }) { app.contest_apply_radio(); },
            Key::Digit(8) => match app.contest.mode {
                ContestMode::Cw => if app.rtcw.spot().is_some() { app.rtcw_retune(); },
                ContestMode::Rtty | ContestMode::Ft8 => if let Some(h) = app.rad950_host_mut() { let _ = h.start_self_cal(); },
                ContestMode::Ssb => app.rtssb.cal_pending = true,
            },
            Key::Star => { app.contest.sp = !app.contest.sp; app.contest.sp_called = false; }
            Key::Digit(0) => {
                app.contest.clear_target();
                match app.contest.mode {
                    ContestMode::Rtty => if let Some(h) = app.rad950_host_mut() { h.abort_aux_tx(); },
                    ContestMode::Ft8 => if let Some(h) = app.rad950_host_mut() { h.ft8.stop(); },
                    ContestMode::Cw => app.rtcw.keyer.abort_macro(),
                    ContestMode::Ssb => app.rtssb_ptt(false),
                }
            }
            Key::Side(1) if app.contest.uses_rad950() => {
                let _ = app.rad950_toggle_monitor();
            }
            Key::Hash | Key::Exit => {
                self.page = 0;
                self.sel = app.contest.kind as u8;
            }
            _ => {}
        }
        app.screen = Screen::Contest(self);
    }

    fn knob(mut self, app: &mut App, delta: i32, _store: &impl ChannelStore) {
        if delta == 0 { return; }
        if self.page == 0 {
            self.sel = crate::contest::wrap_step(self.sel, if delta < 0 { -1 } else { 1 }, CONTEST_COUNT as u8);
            app.contest.select_contest(self.sel);
            app.screen = Screen::Contest(self);
            return;
        }
        match app.contest.mode {
            ContestMode::Rtty => {
                if let Some(h) = app.rad950_host_mut() {
                    h.aux_custom_hz = clamp_add(h.aux_freq_hz(), delta * 100, 18_000_000, 440_000_000);
                }
                app.rad950_retune();
            }
            ContestMode::Cw => {
                let b = app.rtcw.vfo.band();
                let old = app.rtcw.vfo.tx_freq10;
                let next = clamp_add(old, delta * 5, b.min_freq10, b.max_freq10);
                app.rtcw.vfo.tx_freq10 = next;
                app.rtcw.shift_skim((next as i32 - old as i32) * 10);
                app.rtcw_retune();
            }
            ContestMode::Ssb => {
                let b = app.rtssb.band();
                app.rtssb.freq10 = clamp_add(app.rtssb.freq10, delta * 100, b.min_freq10, b.max_freq10);
                app.rtssb_retune();
            }
            ContestMode::Ft8 => if let Some(h) = app.rad950_host_mut() {
                h.ft8.tx_audio_hz = clamp_add(h.ft8.tx_audio_hz as u32, delta * 50, 300, 2700) as u16;
            },
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        if self.page != 1 { return; }
        match app.contest.mode {
            ContestMode::Ssb => app.rtssb_ptt(down),
            ContestMode::Rtty | ContestMode::Cw if down => app.contest_step_esm(),
            _ => {}
        }
    }

    fn tick(self, app: &mut App, live: &ferrite_core::msg::LiveAll) {
        if self.page == 1 {
            if app.contest.uses_rtcw() { super::rtcw::RtcwScr::default().tick(app, live); }
            app.contest_sync_rx();
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, self.page);
        if self.page == 0 {
            draw_picker(self, app, lcd);
        } else {
            draw_desk(app, lcd, cx.live);
        }
    }

    fn hints(self, _app: &App) -> Hints {
        if self.page == 0 {
            crate::hints!("OK" "Start", "<>" "Mode", "#" "Exch")
        } else {
            crate::hints!("^v" "Pick", "OK" "ESM", "0" "Stop")
        }
    }
}

#[inline(never)]
fn draw_picker(scr: ContestScr, app: &mut App, lcd: &mut impl Panel) {
    let (_, _, g4) = app.contest_id_grid();
    let mut ex = [0u8; 10];
    let ex_n = app.contest.format_my_exch(g4, &mut ex);
    let (mode, sp) = (app.contest.mode, app.contest.sp);

    if app.dirty(R_TOP, 1) {
        lcd.fill(0, TOP_Y, W, 18, SURFACE);
        t12(lcd, 8, TOP_Y + 13, b"SELECT CONTEST", TEXT, SURFACE, true);
        t12(lcd, W - 58, TOP_Y + 13, b"7 MODES", CYAN, SURFACE, true);
    }

    let row_y0 = TOP_Y + 20;
    const ROW_H: i32 = 31;
    for i in 0..CONTEST_COUNT {
        let sel = scr.sel as usize == i;
        if app.dirty(R_ROW + i, Mix::new().n(((i as u32) << 1) | sel as u32).b(if sel { &ex[..ex_n] } else { b"" }).get()) {
            let spc = &CONTESTS[i];
            let y = row_y0 + (i as i32) * ROW_H;
            let (bg, fg, sub) = if sel { (BLUE, BLUE_FG, BLUE_FG) } else { (BG, TEXT, SUB) };
            lcd.fill(0, y, W, ROW_H, bg);
            t12(lcd, 8, y + 13, spc.name, fg, bg, true);
            t12(lcd, 8, y + 26, spc.sub, sub, bg, false);
            if sel {
                let ew = text4_width(&ex[..ex_n], &UI_12B) + 8;
                pill(lcd, W - ew - 6, y + 6, 18, &ex[..ex_n], BG, AMBER);
            } else {
                t12r(lcd, y + 17, spc.short, DIM, bg, false);
                lcd.fill(6, y + ROW_H - 1, W - 12, 1, LINE);
            }
        }
    }

    if app.dirty(R_NOTE, Mix::new().b(&ex[..ex_n]).n(((mode as u32) << 1) | sp as u32).get()) {
        let y = row_y0 + (CONTEST_COUNT as i32) * ROW_H + 4;
        lcd.fill_r(4, y, W - 8, 32, 4, SURFACE);
        let mut b = Buf::<32>::new();
        b.push(b"Exch:"); b.push(&ex[..ex_n]); b.push(b"  Mode:"); b.push(mode.label());
        t12(lcd, 10, y + 14, b.as_bytes(), CYAN, SURFACE, true);
        t12(lcd, 10, y + 27, if sp { b"Style: S&P (*:RUN) #:Exch" } else { b"Style: RUN (*:S&P) #:Exch" }, GREEN, SURFACE, false);
    }
}

#[inline(never)]
fn t12r(lcd: &mut impl Panel, y: i32, s: &[u8], fg: u16, bg: u16, bold: bool) {
    lcd.text4_aligned(W - 6, y, Align::Right, s, if bold { &UI_12B } else { &UI_12 }, fg, bg);
}

#[inline(never)]
fn draw_desk(app: &mut App, lcd: &mut impl Panel, live: &ferrite_core::msg::LiveAll) {
    let (mc, ml, g4) = app.contest_id_grid();
    let (mode, sp, spec) = (app.contest.mode, app.contest.sp, app.contest.spec());
    let (qso_n, mult_n, serial) = (app.contest.qso_count, app.contest.mult_count, app.contest.eff_serial());
    let (dial10, tx_now, sub_val) = match mode {
        ContestMode::Rtty => app.rad950_host().map_or((2_808_500, false, 1174u16), |h| (
            h.aux_freq_hz() / 10,
            h.tx_in_flight || h.aux_tx_active || matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }),
            800 + (h.aux_rtty_pair.min(38) as u16) * 34,
        )),
        ContestMode::Ft8 => app.rad950_host().map_or((2_808_000, false, 0u16), |h| (
            h.active_dial(),
            h.tx_in_flight || h.aux_tx_active || matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }),
            (h.utc_sec % 15) as u16,
        )),
        ContestMode::Cw => (app.rtcw.vfo.tx_freq10, app.rtcw.tx_hold || app.rtcw.keyer.macro_active(), app.rtcw.keyer.cfg.wpm as u16),
        ContestMode::Ssb => (app.rtssb.freq10, app.rtssb.tx_active, app.rtssb.cessb as u16),
    };

    let flags0 = (app.contest.kind as u32) | ((mode as u32) << 4) | ((sp as u32) << 6) | ((tx_now as u32) << 7);
    let score0 = (qso_n as u32) | ((mult_n as u32) << 16);
    let mut b = Buf::<32>::new();
    if app.dirty(R_TOP, Mix::new().n(flags0).n(score0).n(dial10).get()) {
        lcd.fill(0, TOP_Y, W, 42, BG);
        lcd.fill(0, TOP_Y + 42, 128, 13, BG);
        let bw = pill(lcd, 6, TOP_Y + 2, 16, spec.short, BG, AMBER);
        b.push(b"Q:"); push_i32(&mut b, qso_n as i32); b.push(b" M:"); push_i32(&mut b, mult_n as i32);
        t12(lcd, 12 + bw, TOP_Y + 14, b.as_bytes(), TEXT, BG, true);
        draw_txrx_pill(lcd, TOP_Y + 2, 16, if tx_now { b"TX" } else { b"TX+RX" }, if tx_now { RED } else { GREEN });

        b.clear();
        super::rad950::push_khz3(&mut b, dial10);
        draw_dig26(lcd, 8, TOP_Y + 41, b.as_bytes(), TEXT, BG);
        let (stag, scol): (&[u8], u16) = if mode == ContestMode::Ft8 { (b"FT8", CYAN) } else if sp { (b"S&P", AMBER) } else { (b"RUN", CYAN) };
        let sw = text4_width(stag, &UI_12B) + 8;
        pill(lcd, W - sw - 6, TOP_Y + 22, 17, stag, BG, scol);

        b.clear();
        b.push(crate::rad950::band_label(dial10).as_bytes()); b.push(b" "); b.push(mode.label());
        t12(lcd, 8, TOP_Y + 53, b.as_bytes(), SUB, BG, false);
        lcd.fill(0, TOP_Y + 55, W, 1, LINE);
    }
    if app.dirty(R_HELP, ((mode as u32) << 16) | sub_val as u32) {
        lcd.fill(128, TOP_Y + 42, W - 128, 13, BG);
        b.clear();
        match mode {
            ContestMode::Rtty => { b.push(b"NET "); push_i32(&mut b, sub_val as i32); b.push(b"Hz"); }
            ContestMode::Cw => { push_i32(&mut b, sub_val as i32); b.push(b" WPM"); }
            ContestMode::Ft8 => { b.push(b"SLOT "); push_i32(&mut b, sub_val as i32); b.push(b"/15s"); }
            ContestMode::Ssb => b.set(if sub_val != 0 { b"CESSB+" } else { b"SSB" }),
        }
        t12r(lcd, TOP_Y + 53, b.as_bytes(), GREEN, BG, false);
    }

    // Zero-copy RX tail slice into a 28-byte buffer (combined into R_ROW dirty region to save flash)
    let mut rx_tail = [0u8; 28];
    let rx_n = {
        let src: &[u8] = match mode {
            ContestMode::Rtty | ContestMode::Ft8 => app.rad950_host().map_or(b"", |h| &h.aux_rx_text[..(h.aux_rx_len as usize).min(48)]),
            ContestMode::Cw => &app.rtcw.rx_buf[..(app.rtcw.rx_len as usize).min(48)],
            ContestMode::Ssb => b"",
        };
        let tail = &src[src.len().saturating_sub(28)..];
        rx_tail[..tail.len()].copy_from_slice(tail);
        tail.len()
    };
    let n_call = app.contest.caller_count as usize;
    let sel_i = app.contest.sel as usize;
    let mut qm = Mix::new().n(((n_call as u32) << 8) | ((sel_i as u32) << 4) | mode as u32).b(&rx_tail[..rx_n]);
    for i in 0..n_call.min(3) {
        let c = &app.contest.callers[i];
        qm = qm.b(c.call_bytes()).b(c.exch_bytes()).n(((c.hz as u32) << 8) | c.flags as u32);
    }
    if app.dirty(R_ROW, qm.get()) {
        let y0 = TOP_Y + 56;
        lcd.fill(0, y0, W, 95, BG);
        lcd.fill(0, y0, W, 14, SURFACE);
        b.clear();
        b.push(b"CALLERS ("); push_i32(&mut b, n_call as i32); b.push(b") ^v");
        t12(lcd, 6, y0 + 11, b.as_bytes(), CYAN, SURFACE, false);
        t12r(lcd, y0 + 11, b"MULT", DIM, SURFACE, false);
        if n_call == 0 {
            t12(lcd, 10, y0 + 44, if mode == ContestMode::Ssb { b"PTT talk, OK log" } else { b"Listening... OK=CQ" }, DIM, BG, false);
        } else {
            for i in 0..n_call.min(3) {
                let c = &app.contest.callers[i];
                let sel = i == sel_i;
                let ry = y0 + 15 + (i as i32) * 21;
                let bg = if sel { BLUE } else { BG };
                let fg = if sel { BLUE_FG } else if c.is_dupe() { DIM } else { TEXT };
                lcd.fill(0, ry, W, 20, bg);
                b.clear();
                b.push(if sel { b"> " } else { b"  " });
                b.push(c.call_bytes());
                if c.exch_len > 0 { b.push(b" "); b.push(c.exch_bytes()); }
                else if mode == ContestMode::Ft8 { b.push(b" "); push_i32(&mut b, c.snr as i32); b.push(b"dB"); }
                else if c.hz > 0 { b.push(b" "); push_i32(&mut b, c.hz as i32); }
                t12(lcd, 4, ry + 14, w::fit(b.as_bytes(), &UI_12B, 170), fg, bg, true);
                let (bt, bc): (&[u8], u16) = if c.is_dupe() { (b"DUPE", RED) } else if c.is_new_mult() { (b"NEW", GREEN) } else if sel { (b"SEL", AMBER) } else { (b"NEXT", DIM) };
                t12r(lcd, ry + 14, bt, if sel { BLUE_FG } else { bc }, bg, true);
            }
        }
        let ry = TOP_Y + 135;
        lcd.fill(0, ry, W, 16, SURFACE);
        t12(lcd, 6, ry + 12, b"RX:", CYAN, SURFACE, true);
        t12(lcd, 28, ry + 12, w::fit(if rx_n == 0 { b"..." } else { &rx_tail[..rx_n] }, &UI_12, W - 34), TEXT, SURFACE, false);
    }

    let mut ex = [0u8; 10];
    let ex_n = app.contest.format_my_exch(g4, &mut ex);
    let esm = app.contest.esm_action();
    let (tc_b, tc_l) = (app.contest.target_call, (app.contest.target_len as usize).min(10));
    let (rc_b, rc_l) = (app.contest.rcvd_exch, (app.contest.rcvd_len as usize).min(8));
    let (tc, rc) = (&tc_b[..tc_l], &rc_b[..rc_l]);
    let act_flags = (esm as u32) | ((mode as u32) << 4) | ((sp as u32) << 6) | ((serial as u32) << 8);
    if app.dirty(R_NOTE, Mix::new().b(tc).b(rc).b(&ex[..ex_n]).n(act_flags).get()) {
        let y = TOP_Y + 153;
        lcd.fill(0, y, W, 123, BG);
        lcd.fill_r(4, y, W - 8, 42, 4, SURFACE);
        lcd.fill(6, y, W - 12, 2, if !rc.is_empty() { GREEN } else { LINE });
        b.clear();
        b.push(b"CALL: "); b.push(if tc.is_empty() { b"---" } else { tc });
        t12(lcd, 10, y + 15, b.as_bytes(), TEXT, SURFACE, true);
        b.clear();
        if !rc.is_empty() { b.push(b"RCVD:["); b.push(rc); b.push(b"]"); }
        else { b.push(b"SEND:"); b.push(&ex[..ex_n]); }
        t12r(lcd, y + 15, b.as_bytes(), AMBER, SURFACE, true);

        let mid: u8 = match esm { EsmAction::Cq | EsmAction::Ft8Cq => 1, EsmAction::SendExch | EsmAction::SpExchLog => 2, EsmAction::TuLog => 3, EsmAction::CallSp => 4, _ => 0 };
        if mid > 0 {
            let mut prev = [0u8; 48];
            let pn = app.contest.format_macro(mid, &mc[..ml], g4, &mut prev);
            t12(lcd, 10, y + 33, w::fit(&prev[..pn], &UI_12, W - 20), SUB, SURFACE, false);
        } else {
            t12(lcd, 10, y + 33, if mode == ContestMode::Ssb { b"PTT Voice TX, OK logs" } else { b"FT8 Auto-Seq (6=Auto)" }, SUB, SURFACE, false);
        }

        let by = y + 46;
        b.clear();
        let bar_bg = match esm {
            EsmAction::Cq | EsmAction::Ft8Cq => { b.set(b"OK: SEND CQ"); CYAN }
            EsmAction::SendExch => { b.push(b"OK: SEND "); b.push(&ex[..ex_n]); CYAN }
            EsmAction::TuLog | EsmAction::SpExchLog | EsmAction::SsbLog => { b.push(b"OK: LOG #"); push_i32(&mut b, serial as i32); GREEN }
            EsmAction::CallSp => { b.push(b"OK: CALL "); b.push(if tc.is_empty() { b"STN" } else { tc }); AMBER }
            EsmAction::Ft8Work => { b.push(b"OK: WORK "); if let Some(c) = app.contest.selected_caller() { b.push(c.call_bytes()); } CYAN }
        };
        lcd.fill_r(4, by, W - 8, 28, 4, bar_bg);
        lcd.text4_aligned(W / 2, by + 19, Align::Center, b.as_bytes(), &UI_14, BG, bar_bg);

        let ky = y + 82;
        t12(lcd, 6, ky + 12, b"1CQ 2Exch 3TU 4Call 5AGN", TEXT, BG, false);
        t12(lcd, 6, ky + 28, if mode == ContestMode::Ft8 { b"6Auto 7/9Bnd *:S&P #:Cfg" } else { b"<>Fix 7/9Bnd *:S&P #:Cfg" }, DIM, BG, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;
    use ferrite_core::msg::{Device, LiveAll};
    use ferrite_ui::fb::FrameBuffer;
    use ferrite_ui::panel::H;

    #[test]
    fn contest_picker_and_desk_second_frame_is_clean() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let store = Sample::new();
        let live = LiveAll::default();
        let dev = Device::default();
        let mut fb = FrameBuffer::new();
        app.contest.ensure_init();
        app.contest.ingest_text(b"DE W1AW 599 CT CT BK", 1174, b"NQ6N");

        for page in [0u8, 1] {
            app.screen = Screen::Contest(ContestScr { page, sel: 0 });
            app.redraw_all();
            app.render(&mut fb, &live, &dev, &store);
            fb.fill(0, 0, W, H, 0xBEEF);
            app.render(&mut fb, &live, &dev, &store);
            let repainted = (0..H)
                .flat_map(|y| (0..W).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.at(x, y) != 0xBEEF)
                .count();
            assert_eq!(repainted, 0, "steady-state frame repainted {repainted} pixels on Contest page={page}");
        }

        // Advancing the 1-second UTC clock in RTTY and FT8 Contest Desk must never repaint the frequency header.
        for mode in [ContestMode::Rtty, ContestMode::Ft8] {
            app.contest.mode = mode;
            app.screen = Screen::Contest(ContestScr { page: 1, sel: 0 });
            app.redraw_all();
            app.render(&mut fb, &live, &dev, &store);
            fb.fill(0, 0, W, H, 0xBEEF);
            if let Some(h) = app.rad950_host_mut() {
                h.utc_sec = h.utc_sec.wrapping_add(1);
            }
            app.render(&mut fb, &live, &dev, &store);
            let freq_repainted = (TOP_Y..TOP_Y + 42)
                .flat_map(|y| (0..W).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.at(x, y) != 0xBEEF)
                .count();
            assert_eq!(freq_repainted, 0, "1s UTC tick repainted {freq_repainted} pixels in frequency header ({mode:?})");
        }
    }
}
