//! RAD950 weak-signal HF mode UI preview gallery (`target/sim/rad950-*.png`):
//! Operate, Active QSO, Setup, Log, Log Detail, Stats, Worked Grids overview, and Field drill-down.

use crate::fake;
use ferrite_app::rad950::{GridSource, SavedContact, Rad950Host, Rad950Store};
use ferrite_app::App;
use ferrite_core::keys::Key;
use ferrite_core::rad950::urad950::frame::encode_grid4;
use ferrite_core::rad950::urad950::{Callsign, Decoded, Frame};
use ferrite_ui::fb::FrameBuffer;

pub fn run(scale: u32) {
    let store = fake::store();
    let mut radio = fake::FakeRadio::new();
    let mut dev = fake::device();
    dev.clock_min = Some(19 * 60 + 24);
    dev.tx_built = true;
    let mut app = fake::app();
    app.settings_mut().backlight = 0;
    fake::sample(&mut app, &store, &mut radio);
    app.settings_mut().tz = 14; // UTC

    let host = Box::leak(Box::new(Rad950Host::new()));
    host.profile.set_base_call(b"NQ6N");
    host.profile.manual_grid = *b"CM87";
    host.profile.use_gps_grid = true;
    host.sync_engine_config();
    app.rad950_attach(host);

    let mut fb = FrameBuffer::new();
    let mut t = 0u32;
    let base_utc = 1_763_580_240u32; // 19:24:00 UTC

    let mut step = |app: &mut App, fb: &mut FrameBuffer, radio: &mut fake::FakeRadio, ms: u32, t: &mut u32| {
        let end = *t + ms;
        while *t <= end {
            while let Some(c) = app.pop_cmd() {
                radio.cmd(c);
            }
            radio.step(*t as f32 / 1000.0, app.active());
            if let Some(h) = app.rad950_host_mut() {
                h.update_clock(
                    base_utc + *t / 1000,
                    (*t % 1000) as u16,
                    35,
                    ferrite_app::rad950::ClockSource::Gps,
                    Some(*b"CM87"),
                );
            }
            dev.clock_min = Some(((base_utc + *t / 1000) / 60 % 1440) as u16);
            app.tick(*t, &radio.live, &store);
            app.render(fb, &radio.live, &dev, &store);
            *t += 20;
        }
    };
    let press = |app: &mut App, key: Key, t: &mut u32| {
        app.key_down(key, *t, &store);
        *t += 60;
        app.key_up(key, *t, &store);
        *t += 80;
    };

    step(&mut app, &mut fb, &mut radio, 200, &mut t);
    app.open(ferrite_app::screens::nav::Dest::Rad950);
    step(&mut app, &mut fb, &mut radio, 200, &mut t);

    // Populate realistic heard peers & saved contacts across 10m / 12m / 15m / 17m.
    if let Some(h) = app.rad950_host_mut() {
        let peers = [
            (b"K1ABC".as_slice(), *b"FN31", -12i8, 1130u16),
            (b"W6XYZ".as_slice(), *b"CM87", -16i8, 1380u16),
            (b"G4DEF".as_slice(), *b"IO91", -18i8, 1620u16),
            (b"JA1GHI".as_slice(), *b"PM95", -19i8, 1850u16),
        ];
        for (call, grid, snr, hz) in peers {
            h.on_rx_frame(Decoded {
                frame: Frame::Cq {
                    sender: Callsign::encode(call).unwrap(),
                    grid4: encode_grid4(&grid).unwrap(),
                    tx_pwr: 10,
                    reserved: 0,
                },
                audio_hz: hz,
                time_offset_ms: 40,
                snr_db: snr,
            });
        }

        let make_saved = |utc: u32, dial: u32, peer: &[u8], pgrid: [u8; 4], rx: i8, tx: i8, slot: u32| {
            let mut peer_id = [0u8; 16];
            peer_id[..peer.len()].copy_from_slice(peer);
            let mut my_id = [0u8; 16];
            my_id[..4].copy_from_slice(b"NQ6N");
            SavedContact {
                utc_sec: utc,
                dial_hz10: dial,
                peer_id,
                my_id,
                peer_grid: pgrid,
                my_grid: *b"CM87",
                rx_snr_db: rx,
                tx_snr_db: tx,
                my_grid_src: GridSource::Gps,
                slot,
                seq: 0,
            }
        };
        let saved = [
            make_saved(base_utc - 3600, 2_807_800, b"K1ABC", *b"FN31", -14, -12, 100),
            make_saved(base_utc - 2400, 2_491_900, b"W1AW", *b"FN31", -11, -10, 200),
            make_saved(base_utc - 1200, 2_107_800, b"N2JKL", *b"FN20", -16, -15, 300),
            make_saved(base_utc - 600, 1_810_400, b"G4DEF", *b"IO91", -17, -18, 400),
            make_saved(base_utc - 300, 2_807_800, b"JA1GHI", *b"PM95", -19, -17, 500),
        ];
        for c in &saved {
            h.store.save_contact(c);
        }

        // Pre-fill 22.4 s (112 cols) with real `urad950::Receiver` waterfall slices from synthesized 4-FSK + AWGN.
        let wf_seq = ferrite_sim::rad950_wf::sample_panafall();
        for i in 0..112usize {
            let (col, edge) = wf_seq[i % wf_seq.len()];
            h.wf.push(col, edge, false);
        }
    }

    // 1. Operate screen (activity list + status header)
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-operate", scale);

    // 2. Active QSO screen (answering selected peer, showing live red TX 4-FSK trace scrolling in!)
    press(&mut app, Key::Menu, &mut t);
    if let Some(h) = app.rad950_host_mut() {
        let tx_frame = Frame::Rx {
            sender: Callsign::encode(b"NQ6N").unwrap(),
            recipient: Callsign::encode(b"K1ABC").unwrap(),
            snr_db: -12,
            ack: false,
            reserved: false,
        };
        let tones = ferrite_core::rad950::urad950::encode_tones(tx_frame);
        for k in 0..35usize {
            let sym = (k * 200) / 80;
            let col = ferrite_app::rad950::tx_wf_col(1525, tones[sym.min(tones.len() - 1)]);
            h.wf.push(col, k == 0, true);
        }
        h.tx_in_flight = true;
    }
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-active", scale);
    if let Some(h) = app.rad950_host_mut() {
        h.tx_in_flight = false;
    }

    // Return to Operate
    press(&mut app, Key::Digit(0), &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);

    // 3. Setup screen (STAR, scrolled to show Band/Dial + Coop RX + Coop link)
    press(&mut app, Key::Star, &mut t);
    for _ in 0..8 {
        press(&mut app, Key::Down, &mut t);
    }
    press(&mut app, Key::Right, &mut t); // Coop RX -> Capture
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-setup", scale);
    press(&mut app, Key::Left, &mut t); // Restore Coop RX -> Off
    press(&mut app, Key::Exit, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);

    // 4. Log screen (Digit 2)
    press(&mut app, Key::Digit(2), &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-log", scale);

    // 5. Log Detail screen (OK)
    press(&mut app, Key::Menu, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-log-detail", scale);
    press(&mut app, Key::Exit, &mut t);
    press(&mut app, Key::Exit, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);

    // 6. Stats screen (Digit 3)
    press(&mut app, Key::Digit(3), &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-stats", scale);
    press(&mut app, Key::Exit, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);

    // 7. Worked Grids 1x World Map (Digit 4, cursor on FN, All bands)
    press(&mut app, Key::Digit(4), &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-grids", scale);

    // 7b. Worked Grids 3x Region Map (OK -> 3x zoom centered on FN, showing worked 4-char squares over North America!)
    press(&mut app, Key::Menu, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-grids-region", scale);

    // 8. Worked Grids 10x FN field drill-down (OK -> 10x zoom over coastline, toggle * to 10m band!)
    press(&mut app, Key::Menu, &mut t);
    press(&mut app, Key::Star, &mut t); // Band filter -> 10m (amber)
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-grids-field", scale);
    // Exit back to Operate (10x -> 3x -> 1x -> Operate)
    press(&mut app, Key::Exit, &mut t);

    // 9. Chat conversation flow via real keypad navigation:
    //    Operate -> OK (answer K1ABC) -> TX report -> peer R+RX saves QSO -> 2 (Chat) -> peer Accept + Question
    press(&mut app, Key::Exit, &mut t);
    press(&mut app, Key::Exit, &mut t);
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    press(&mut app, Key::Menu, &mut t); // Active QSO with K1ABC (Answering)
    t = (t / 10_000 + 1) * 10_000 + 100; // advance to our TX slot
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    if let Some(h) = app.rad950_host_mut() {
        h.on_tx_done(true); // our report finished transmitting
    }
    t = (t / 10_000 + 1) * 10_000 + 100; // advance to peer's reply slot
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    if let Some(h) = app.rad950_host_mut() {
        let peer = Callsign::encode(b"K1ABC").unwrap();
        let me = Callsign::encode(b"NQ6N").unwrap();
        h.on_rx_frame(Decoded {
            frame: Frame::Rx { sender: peer, recipient: me, snr_db: -13, ack: true, reserved: false },
            audio_hz: 1130,
            time_offset_ms: 20,
            snr_db: -14,
        });
    }
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    crate::save(&fb, "rad950-qso-logged", scale);

    // 9b. Peer's Incoming Chat Invite view (captured cleanly before accepting)
    press(&mut app, Key::Digit(2), &mut t); // 2 Chat -> sends Invite & opens CHAT (Inviting...)
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    crate::save(&fb, "rad950-chat-inviting", scale);

    if let Some(h) = app.rad950_host_mut() {
        let saved_phase = h.chat.phase;
        h.chat.phase = ferrite_app::rad950_chat::ChatPhase::IncomingInvite;
        step(&mut app, &mut fb, &mut radio, 40, &mut t);
        crate::save(&fb, "rad950-chat-incoming", scale);
        if let Some(h2) = app.rad950_host_mut() {
            h2.chat.phase = saved_phase;
        }
    }
    if let Some(h) = app.rad950_host_mut() {
        use ferrite_core::rad950::urad950::chat::{encode_chat_frame, ChatBody, ChatCtrl, ChatPacket};
        let sref = h.chat.session_ref;
        for (seq, body) in [
            (0u8, ChatBody::Ctrl(ChatCtrl::Accept)),
            (1u8, ChatBody::Question { topic: 0, variant: 0 }),
        ] {
            h.on_rx_frame(Decoded {
                frame: encode_chat_frame(ChatPacket { session_ref: sref, seq, body }),
                audio_hz: 1130,
                time_offset_ms: 20,
                snr_db: -12,
            });
        }
    }
    step(&mut app, &mut fb, &mut radio, 60, &mut t);

    // 10. Chat Reply menu (context-aware: "My station" auto-highlighted because peer asked about antenna!)
    press(&mut app, Key::Menu, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-chat-reply", scale);

    // Queue My station card (OK -> Preview, OK -> Queue TX -> returns to CHAT)
    press(&mut app, Key::Menu, &mut t);
    press(&mut app, Key::Menu, &mut t);
    // Position clock at +4 s into the peer's slot so "TX in 6s" is clearly displayed.
    t = (t / 10_000) * 10_000 + 4_000;
    // 10b. Mark Station Card delivered + show a 3rd incoming reply ("Solid copy here, 73!") so the Chat
    //      screenshot shows a rich multi-message back-and-forth ABOVE the panafall!
    if let Some(h) = app.rad950_host_mut() {
        use ferrite_core::rad950::urad950::chat::{encode_chat_frame, ChatBody, ChatCtrl, ChatPacket};
        let sref = h.chat.session_ref;
        h.on_tx_done(true);
        h.on_rx_frame(Decoded {
            frame: encode_chat_frame(ChatPacket {
                session_ref: sref,
                seq: 0,
                body: ChatBody::Ctrl(ChatCtrl::Ack { ack_seq: 0, frag_mask: 1 }),
            }),
            audio_hz: 1130,
            time_offset_ms: 20,
            snr_db: -12,
        });
        h.on_rx_frame(Decoded {
            frame: encode_chat_frame(ChatPacket {
                session_ref: sref,
                seq: 2,
                body: ChatBody::Phrase(2), // "Solid copy here, 73!"
            }),
            audio_hz: 1130,
            time_offset_ms: 20,
            snr_db: -11,
        });
    }
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-chat", scale);

    // 10c. Lockstep End Chat ("Ending..." / "0:Exit now" before returning to calling dial)
    press(&mut app, Key::Digit(0), &mut t);
    step(&mut app, &mut fb, &mut radio, 60, &mut t);
    crate::save(&fb, "rad950-chat-ending", scale);
    // Restore active phase so subsequent Chat Reply/Preview/More shots work cleanly
    if let Some(h) = app.rad950_host_mut() {
        h.chat.pending_end_qsy = false;
        h.chat.phase = ferrite_app::rad950_chat::ChatPhase::Active;
    }

    // 11. Chat Preview screen for multi-burst typed message ("HEY MATT HOW HAVE YOU BEEN?", 6 bursts ~1m 49s)
    press(&mut app, Key::Menu, &mut t); // Reply
    press(&mut app, Key::Menu, &mut t); // Preview
    if let Some(h) = app.rad950_host_mut() {
        h.chat.set_literal_draft(b"HEY MATT HOW HAVE YOU BEEN?");
    }
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-chat-preview", scale);

    // 12. Chat More menu (Weather, About me, Schedule QSO, Move freq)
    press(&mut app, Key::Exit, &mut t); // back to Reply (sel = 0)
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t); // More... (row 4)
    press(&mut app, Key::Menu, &mut t);
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-chat-more", scale);

    // 13. Standalone Distress preview screen (selected from bottom of More menu, confirmed -> 3x PTT interlock)
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t);
    press(&mut app, Key::Down, &mut t); // Send distress... (row 4)
    press(&mut app, Key::Menu, &mut t);
    press(&mut app, Key::Right, &mut t); // Category -> Medical
    press(&mut app, Key::Menu, &mut t); // Confirm -> shows 3x PTT hold prompt
    step(&mut app, &mut fb, &mut radio, 100, &mut t);
    crate::save(&fb, "rad950-distress", scale);

    // 14. Automated Rendezvous visual (10m window active at :01:24 UTC, 10m+12m+17m selected, Follow ON, Call & listen ARMED)
    press(&mut app, Key::Exit, &mut t); // Chat
    press(&mut app, Key::Exit, &mut t); // Operate
    press(&mut app, Key::Digit(5), &mut t); // Rendezvous
    if let Some(h) = app.rad950_host_mut() {
        h.rdv.band_mask = 0b1011; // 10m, 12m, 17m enabled; 15m disabled (no antenna)
        h.rdv.follow_schedule = true;
        h.rdv.call_listen_armed = true;
    }
    // Position UTC clock at 19:01:24Z (inside the 10m :00-:04 window, 4s into a 10s slot!)
    let base_hour = (base_utc / 3600) * 3600;
    let rdv_utc = base_hour + 84; // :01:24 UTC
    if let Some(h) = app.rad950_host_mut() {
        h.update_clock(
            rdv_utc,
            0,
            35,
            ferrite_app::rad950::ClockSource::Gps,
            Some(*b"CM87"),
        );
    }
    dev.clock_min = Some(((rdv_utc / 60) % 1440) as u16);
    app.render(&mut fb, &radio.live, &dev, &store);
    crate::save(&fb, "rad950-rendezvous", scale);

    // -----------------------------------------------------------------------
    // 15. Hiram Wave 1 & Wave 2 User Manual Screens (FT8, JS8, WSPR, # Menu,
    //     Aux Digital TX, Live Mic CESSB+ Polar SSB, Iono Doppler/SID, Phased)
    // -----------------------------------------------------------------------
    let mut render_now = |app: &mut App, fb: &mut FrameBuffer, radio: &mut fake::FakeRadio, t: &mut u32| {
        for _ in 0..4 {
            while let Some(c) = app.pop_cmd() {
                radio.cmd(c);
            }
            radio.step(*t as f32 / 1000.0, app.active());
            if let Some(h) = app.rad950_host_mut() {
                h.update_clock(
                    base_utc + *t / 1000,
                    (*t % 1000) as u16,
                    35,
                    ferrite_app::rad950::ClockSource::Gps,
                    Some(*b"CM87"),
                );
            }
            dev.clock_min = Some(((base_utc + *t / 1000) / 60 % 1440) as u16);
            app.tick(*t, &radio.live, &store);
            app.render(fb, &radio.live, &dev, &store);
            *t += 20;
        }
    };
    press(&mut app, Key::Exit, &mut t); // Back to Operate
    if let Some(h) = app.rad950_host_mut() {
        h.chat.phase = ferrite_app::rad950_chat::ChatPhase::Idle;
    }

    // 15a. FT8 Operate screen with realistic decoded signals & self-cal offset
    if let Some(h) = app.rad950_host_mut() {
        h.ft8_mode = true;
        h.ft8.js8_mode = false;
        h.wspr_mode = false;
        h.ft8.dial_idx = 3; // 10m 28.074 MHz
        h.ft8.cal_corr = Some((h.ft8.dial(), -12));
        h.reg40_slope_1e4 = 3584;
        for (a, b, c, hz, snr) in [
            (b"CQ".as_slice(), b"JA1ABC".as_slice(), b"PM95".as_slice(), 1180u16, -9i8),
            (b"CQ".as_slice(), b"K5XYZ".as_slice(), b"EM10".as_slice(), 1495u16, -4i8),
            (b"NQ6N".as_slice(), b"W1AW".as_slice(), b"-11".as_slice(), 1820u16, -11i8),
            (b"CQ".as_slice(), b"VK2DEF".as_slice(), b"QF56".as_slice(), 2140u16, -16i8),
        ] {
            if let Some(payload) = ferrite_core::uft8::pack_standard(a, b, c) {
                h.ft8.on_rx(
                    ferrite_core::uft8::Decoded { payload, audio_hz: hz, dt_ds: 1, snr_db: snr },
                    b"NQ6N",
                );
            }
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-ft8-operate", scale);

    // 15b. JS8Call Normal Operate screen with decoded JS8 frames
    if let Some(h) = app.rad950_host_mut() {
        h.ft8_mode = true;
        h.ft8.js8_mode = true;
        h.wspr_mode = false;
        h.ft8.row_count = 0;
        for (txt, hz, snr) in [
            (b"@ALLCALL ?".as_slice(), 1120u16, -6i8),
            (b"K2LAB: NQ6N".as_slice(), 1460u16, -3i8),
            (b"GRID CM87 OK".as_slice(), 1460u16, -4i8),
            (b"W6ABC HB CM9".as_slice(), 1940u16, -13i8),
        ] {
            let payload = ferrite_core::uft8::pack_js8_frame(
                txt,
                ferrite_core::uft8::JS8_FLAG_FIRST
                    | ferrite_core::uft8::JS8_FLAG_LAST
                    | ferrite_core::uft8::JS8_FLAG_DATA,
            );
            h.ft8.on_rx(
                ferrite_core::uft8::Decoded { payload, audio_hz: hz, dt_ds: 1, snr_db: snr },
                b"NQ6N",
            );
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-js8-operate", scale);

    // 15c. WSPR-2 Operate screen with global DX spots
    if let Some(h) = app.rad950_host_mut() {
        h.ft8_mode = false;
        h.ft8.js8_mode = false;
        h.wspr_mode = true;
        h.wspr.dial_idx = 6; // 10m 28.1246 MHz
        h.wspr.tx_dbm = 23; // 200 mW
        h.wspr_drift_mhpm = -180;
        let spots = [
            (b"K1ABC".as_slice(), *b"FN42", 23u8, 14_600u16, -18i8, 0i8),
            (b"G4DEF".as_slice(), *b"IO91", 30u8, 15_100u16, -24i8, -1i8),
            (b"VK2GH".as_slice(), *b"QF56", 27u8, 15_450u16, -26i8, 0i8),
            (b"JA1JK".as_slice(), *b"PM95", 20u8, 14_850u16, -21i8, 1i8),
        ];
        for (call, grid, dbm, dhz, snr, drift) in spots {
            let mut cbuf = [b' '; 6];
            cbuf[..call.len()].copy_from_slice(call);
            h.wspr.on_rx(
                ferrite_core::uwspr::Decoded {
                    msg: ferrite_core::uwspr::WsprMsg { call: cbuf, call_len: call.len() as u8, grid, dbm },
                    audio_dhz: dhz,
                    dt_ds: 2,
                    snr_db: snr,
                    drift_hz: drift,
                },
                ferrite_app::rad950::GridAward::NewGrid,
            );
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-wspr-operate", scale);

    // 15d. RAD950 # Menu scrolled down to show Cycle mode, Self-Cal, WWV/CHU, Aux Digital TX, Iono Doppler
    press(&mut app, Key::Hash, &mut t);
    for _ in 0..11 {
        press(&mut app, Key::Down, &mut t);
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-operate-menu", scale);

    // 15e. Digital QSO screen — Polar BPSK31 live RX+TX
    press(&mut app, Key::Menu, &mut t); // Opens Digital QSO (row 11)
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 1; // BPSK31
        h.aux_band = 3; // 10m 28.120 MHz
        h.aux_msg = 0;  // CQ DE NQ6N CM87
        h.aux_pwr = 1;  // Low
        h.aux_tx_active = false;
        h.clear_aux_rx();
        for &b in b"CQ DE WP2Z FN31 " {
            h.on_aux_char(b);
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-aux-tx-digital", scale);

    // 15e2. Digital QSO — FT4 live decode + 7.5s slot progress bar
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 0; // FT4
        h.aux_band = 3; // 10m 28.180 MHz
        h.utc_sec = 4;
        h.utc_ms_in_sec = 700;
        h.ft8.row_count = 0;
        if let Some(pl) = ferrite_core::uft8::pack_standard(b"CQ", b"WP2Z", b"FN31") {
            h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: pl, audio_hz: 708, dt_ds: 2, snr_db: -11 });
        }
        if let Some(pl) = ferrite_core::uft8::pack_standard(b"CQ", b"K1JT", b"FN20") {
            h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: pl, audio_hz: 1420, dt_ds: 0, snr_db: 4 });
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-digi-ft4", scale);

    // 15e3. Digital QSO — FM-Hell 105 live scrolling LCD ticker tape ("CQ WP2Z")
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 2; // FM-Hell 105
        h.aux_band = 3; // 10m 28.089 MHz
        h.clear_aux_rx();
        let mut px = [0u8; 96];
        let n_px = ferrite_core::uft8::encode_fmhell_pixels(b"CQ WP2Z", &mut px);
        for c in 0..(n_px / 7) {
            let mut col = 0u8;
            for r in 0..7usize {
                let idx = c * 7 + r;
                if ((px[idx >> 3] >> (idx & 7)) & 1) != 0 {
                    col |= 1 << r;
                }
            }
            h.on_hell_col(col);
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-digi-fmhell", scale);

    // 15e4. Digital QSO — RTTY 45.45 live ITA2 Baudot RX+TX on 10m 28.085 MHz
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 3; // RTTY 45
        h.aux_band = 3; // 10m 28.085 MHz
        h.aux_msg = 0;
        h.aux_pwr = 1;
        h.aux_tx_active = false;
        h.clear_aux_rx();
        for &b in b"CQ DE WP2Z 73 " {
            h.on_aux_char(b);
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-digi-rtty", scale);

    // 15e5. Digital QSO — QRSS-3 slow DFCW grabber beacon on 10m 28.001 MHz
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 4; // QRSS-3
        h.aux_band = 3; // 10m 28.001 MHz
        h.aux_msg = 1;  // NQ6N BEACON
        h.aux_pwr = 1;
        h.aux_tx_active = false;
        h.clear_aux_rx();
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-digi-qrss", scale);

    // 15f. Aux Digital TX screen — Live Mic Polar EER SSB (CESSB+ PTT active with live mic bar!)
    if let Some(h) = app.rad950_host_mut() {
        h.aux_mode = 5; // Polar SSB
        h.aux_band = 6; // 70cm 432.200 MHz
        h.aux_msg = 3;  // Live Mic USB (PTT)
        h.aux_pwr = 1;  // Low
        h.aux_tx_active = true;
    }
    radio.live.tx.mic = 92;
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-aux-tx-polar-mic", scale);
    radio.live.tx.mic = 0;
    if let Some(h) = app.rad950_host_mut() {
        h.aux_tx_active = false;
    }

    // 15g. Iono Doppler / SID monitor screen (WWV 10 MHz with realistic F2-layer solar-flare SID spike!)
    press(&mut app, Key::Exit, &mut t); // back to # Menu (sel = 0)
    for _ in 0..12 {
        press(&mut app, Key::Down, &mut t); // row 12: Iono Doppler
    }
    press(&mut app, Key::Menu, &mut t);
    if let Some(h) = app.rad950_host_mut() {
        h.doppler_base_dhz = 10_000; // 1000.0 Hz baseline
        let curve: [i16; 32] = [
            0, 1, 0, -1, 0, 1, 1, 0, 2, 1, 0, -1, 1, 2, 5, 11,
            14, 13, 10, 8, 6, 5, 4, 3, 2, 2, 1, 1, 0, 1, 0, 1,
        ];
        for &d in &curve {
            h.on_doppler_sample((10_000i32 + d as i32) as u16);
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-iono-doppler", scale);

    // 15h. Phased Array Node screen (MENU 0 3 11) on 160m (1.825 MHz) SI4732 USB + Fixed AGC + Ref Locked
    app.open(ferrite_app::screens::nav::Dest::Phased);
    app.settings_mut().hf.agc = 1; // Fixed AGC 1 for phase stability across low-band elements
    app.phased.freq = 182_500; // 1.825.00 MHz (160m)
    app.phased.streaming = true;
    app.phased.over_bt = false;
    app.phased.center_hz = 1200;
    app.phased.rate_hz = 1000;
    app.phased.pkts = 14_820;
    app.phased.drops = 0;
    app.phased.iq_rms = 84;
    app.phased.ref_state = 2; // LOCKED
    app.phased.ref_df_01hz = 14; // +1.4 Hz
    app.phased.ref_snr_db = 28;
    app.phased.bfo_stat = [0; 7]; // SI4732 HF receiver path
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-phased", scale);

    // 15i. Hiram Hub startup launcher screen
    app.open(ferrite_app::screens::nav::Dest::HiramHub);
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-hub", scale);

    // 15j. SSB Operate screen on 10m 28.400 MHz USB with live voice panafall + Auto-Notch locked
    press(&mut app, Key::Digit(1), &mut t); // 1 -> SSB Voice
    app.rtssb.auto_notch = true;
    app.rtcw.notch_hz = 1440;
    app.rtcw.rf_atten_live = 0;
    // Fill realistic SSB voice formants (300–2,700 Hz) across the 36-row panafall
    for row in 0..36usize {
        let mut col = [0u8; 12];
        for b in 0..24usize {
            let v: u8 = if b >= 2 && b <= 20 {
                let formant = ((row * 5 + b * 7) % 9) as u8;
                let base = if (3..=6).contains(&b) || (10..=14).contains(&b) { 7 } else { 4 };
                (base + formant).min(15)
            } else {
                ((row + b) % 3) as u8
            };
            if b & 1 == 0 {
                col[b >> 1] |= v << 4;
            } else {
                col[b >> 1] |= v & 0x0F;
            }
        }
        app.rtcw.push_wf(col, false);
    }
    let mut dev_ssb = fake::device();
    dev_ssb.clock_min = Some(19 * 60 + 24);
    dev_ssb.tx_built = true;
    let mut ssb_live = radio.live;
    ssb_live.mode = ferrite_core::msg::ModeLive::Rtcw {
        rx_ready: true,
        tx_active: false,
        rssi: -86,
        loading: 255,
    };
    app.render(&mut fb, &ssb_live, &dev_ssb, &store);
    crate::save(&fb, "hiram-rtssb", scale);

    // 15k. RTSSB live Polar EER CESSB+ TX screen (PTT held, live mic meter + red TX banner)
    app.rtssb.tx_active = true;
    ssb_live.tx.mic = 178;
    ssb_live.mode = ferrite_core::msg::ModeLive::Rtcw {
        rx_ready: true,
        tx_active: true,
        rssi: -127,
        loading: 255,
    };
    app.render(&mut fb, &ssb_live, &dev_ssb, &store);
    crate::save(&fb, "hiram-rtssb-tx", scale);
    app.rtssb.tx_active = false;

    // 15l. RTSSB Settings page (MENU)
    press(&mut app, Key::Menu, &mut t);
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-rtssb-settings", scale);

    // 15m. Scatter MS (MSK144 / ISCAT / JT4 / HSCW) Operate screen on 6m 50.260 MHz (Dual-BK4829 BFO)
    app.open(ferrite_app::screens::nav::Dest::HiramHub);
    press(&mut app, Key::Digit(9), &mut t); // 9 -> Scatter MS
    if let Some(h) = app.rad950_host_mut() {
        h.ft8.row_count = 0;
        h.scatter_tx_armed = true;
        h.scatter_tx_odd = false;
        for (to, de, ex, hz, snr, dt) in [
            (&b"CQ"[..], &b"K1JT"[..], &b"FN20"[..], 1512u16, 6i8, 18i8),
            (&b"K1JT"[..], &b"W5ADD"[..], &b"EM40"[..], 1496, 2, 42),
            (&b"CQ"[..], &b"K9AN"[..], &b"EN50"[..], 1504, -2, 76),
        ] {
            if let Some(pl) = ferrite_core::uft8::pack_standard(to, de, ex) {
                h.on_ft8_rx(ferrite_core::uft8::Decoded {
                    payload: pl,
                    audio_hz: hz,
                    dt_ds: dt,
                    snr_db: snr,
                });
            }
        }
        // Paint two crisp meteor pings across the live scrolling panafall
        for x in 0..48usize {
            let mut col = [0u8; 12];
            let ping = x == 14 || x == 15 || x == 34 || x == 35 || x == 36;
            for b in 0..24usize {
                let v: u8 = if ping && (5..=19).contains(&b) {
                    if b == 6 || b == 18 { 15 } else { 11 }
                } else {
                    ((x * 3 + b * 5) % 3) as u8
                };
                if (b & 1) == 0 {
                    col[b >> 1] |= v;
                } else {
                    col[b >> 1] |= v << 4;
                }
            }
            h.wf.push(col, x == 24, false);
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-scatter-operate", scale);

    // 15n. Scatter MS — JT4G (315 Hz Fano) 60s RX+TX on 10m 28.195 MHz
    if let Some(h) = app.rad950_host_mut() {
        h.scatter_sub = 3; // JT4G
        h.scatter_dial_idx = 0; // 10m 28.195 MHz
        h.scatter_tx_armed = false;
        h.ft8.row_count = 0;
        if let Some(pl) = ferrite_core::uft8::pack_standard(b"CQ", b"WP2Z", b"FN31") {
            h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: pl, audio_hz: 798, dt_ds: 0, snr_db: 15 });
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-scatter-jt4g", scale);

    // 15o. Scatter MS — ISCAT-A 42-FSK on 6m 50.280 MHz
    if let Some(h) = app.rad950_host_mut() {
        h.scatter_sub = 1; // ISCAT-A
        h.scatter_dial_idx = 1; // 6m 50.280 MHz
        h.scatter_tx_armed = false;
        h.ft8.row_count = 0;
        if let Some(pl) = ferrite_core::uft8::pack_standard(b"CQ", b"WP2Z", b"FN31") {
            h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: pl, audio_hz: 1120, dt_ds: 4, snr_db: 3 });
        }
        if let Some(pl) = ferrite_core::uft8::pack_standard(b"CQ", b"W5ADD", b"EM40") {
            h.on_ft8_rx(ferrite_core::uft8::Decoded { payload: pl, audio_hz: 1380, dt_ds: 8, snr_db: -4 });
        }
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-scatter-iscat", scale);

    // 15p. Scatter MS — HSCW 1000 lpm meteor scatter CW on 2m 144.150 MHz
    if let Some(h) = app.rad950_host_mut() {
        h.scatter_sub = 6; // HSCW
        h.scatter_dial_idx = 2; // 2m 144.150 MHz
        h.scatter_tx_armed = true;
        h.scatter_tx_odd = false;
        h.ft8.row_count = 0;
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-scatter-hscw", scale);

    // 15q. CW Morse transceiver screen on 10m 28.032.50 MHz (TX+RX) with 3-row 52-bin FFT CW Skimmer
    app.open(ferrite_app::screens::nav::Dest::Rtcw);
    app.rtcw.vfo.set_band(9); // 10m (TX+RX)
    app.rtcw.vfo.tx_freq10 = 2_803_250; // 28.032.50 MHz
    app.rtcw.bw_idx = 4; // 3.0 kHz wide skim passband
    app.rtcw.rx_dsp = 2; // APF active badge
    app.rtcw.rf_atten_live = 0;
    app.rtcw.tune_err_hz = 0;
    app.rtcw.meter.tone_on = true;
    app.rtcw.clear_skim();
    for row in 0..36usize {
        let mut col = [0u8; 12];
        for b in 0..24usize {
            // 3 stations matching 703 Hz (b=5), 1359 Hz (b=11), 2016 Hz (b=16)
            let sig = (b == 5 && (row % 5 != 0)) || (b == 11 && (row % 3 != 0)) || (b == 16 && (row % 4 < 2));
            let v: u8 = if sig { 14 } else { ((row * 3 + b * 7) % 3) as u8 };
            if b & 1 == 0 {
                col[b >> 1] |= v << 4;
            } else {
                col[b >> 1] |= v & 0x0F;
            }
        }
        app.rtcw.push_wf(col, false);
    }
    for &c in b"CQ CQ DE K1JT K " { app.rtcw.push_skim_char(15, c); }   // 703 Hz (tuned green!)
    for &c in b"TEST W5ADD 5NN " { app.rtcw.push_skim_char(29, c); }    // 1359 Hz
    for &c in b"CQ POTA DE NQ6N " { app.rtcw.push_skim_char(43, c); }   // 2016 Hz
    for &c in b"CQ CQ DE K1JT K " { app.rtcw.push_rx_char(c); }
    let mut cw_live = radio.live;
    cw_live.mode = ferrite_core::msg::ModeLive::Rtcw {
        rx_ready: true,
        tx_active: false,
        rssi: -82,
        loading: 255,
    };
    app.render(&mut fb, &cw_live, &dev_ssb, &store);
    crate::save(&fb, "hiram-rtcw", scale);

    // 15r. RFI Hunter screen (Hunting SMPS harmonic culprit on 40m with live RSSI trace)
    let rfi_host: &'static mut ferrite_app::rfi::RfiHost = Box::leak(Box::new(ferrite_app::rfi::RfiHost::new()));
    app.rfi_attach(rfi_host);
    app.open(ferrite_app::screens::nav::Dest::RfiHunter);
    if let Some(rh) = app.rfi_host_mut() {
        rh.state = ferrite_app::rfi::RfiState::Hunting;
        rh.floor_dbm = -108;
        rh.count = 3;
        rh.idx = 0;
        rh.harmonic = 1;
        rh.culprits[0] = ferrite_app::rfi::RfiCulprit {
            freq: 706_500, rssi: -68, above_floor: 40, snr: 18, kind: ferrite_app::rfi::RfiKind::Smps(65),
        };
        rh.culprits[1] = ferrite_app::rfi::RfiCulprit {
            freq: 713_000, rssi: -74, above_floor: 34, snr: 15, kind: ferrite_app::rfi::RfiKind::Smps(65),
        };
        rh.culprits[2] = ferrite_app::rfi::RfiCulprit {
            freq: 14_130_00, rssi: -79, above_floor: 29, snr: 12, kind: ferrite_app::rfi::RfiKind::Broadband,
        };
        rh.live_freq = 706_500;
        rh.live_rssi = -66;
        rh.peak_rssi = -62;
        rh.live_snr = 19;
        rh.live_si4732 = true;
        let hist_vals: [i16; 24] = [
            -96, -94, -90, -88, -84, -81, -78, -75, -72, -70, -68, -64,
            -62, -65, -67, -66, -68, -66, -64, -66, -67, -66, -65, -66,
        ];
        for (i, &v) in hist_vals.iter().enumerate() {
            rh.history[i] = v as i8;
        }
        rh.hist_len = hist_vals.len();
    }
    render_now(&mut app, &mut fb, &mut radio, &mut t);
    crate::save(&fb, "hiram-rfi-hunter", scale);
}
