//! The interactive simulator: a window running the firmware's own UI (`ferrite-app` drawing through
//! `ferrite-ui`), driven by the PC keyboard and a fake three-slot radio. Every pixel comes through [`Panel`],
//! exactly as on the radio.
//!
//! Tools for checking the drawing code against the look review:
//! - F2 flashes each region as it is redrawn (only what changed should flash, HOME-7);
//! - F3 blends the current screen's mock-up (`docs/img/screens/*.png`) over it;
//! - the title shows the pixels pushed by the last redraw and, with `--bus-mbps`, the time it would take on the
//!   radio's display bus;
//! - F12 saves a screenshot of the whole window to `target/sim/`.
//!
//! On macOS the menu bar has Radio and View menus with the event keys and the tools above ([`crate::menus`]), and
//! a Terminal menu for the radio's terminal ([`crate::termmenu`]): show or hide it in
//! Terminal.app, copy its connect command, export and import the settings (`dump` and `load`) as files, and record
//! what it showed, to export as plain text.
//!
//! The window is a thin shell over [`ferrite_sim::simcore::SimCore`], which the web page (`sim-web`) shares.
//!
//! The front panel ([`ferrite_sim::face`]) is clickable: mouse down and up are key down and up, so holds and long
//! presses work; the channel knob steps on a click (left half down, right half up) or the wheel. Pressed keys
//! light up whichever way they were pressed. The indicator is green while the active slot receives and red while
//! a PTT is held (a fake transmit: the app has no transmit yet).
//!
//! Stand-ins for what the radio would report: M a message arrives, N an alert, F5 GPS off/searching/fix,
//! F6 Bluetooth, F7 battery normal/low/cut-off, F8 the power switch, F9 an empty battery, F10 an unknown SSB
//! patch at boot, F11 a write from the web app (a fake write session, LINK-9), K a speaker mic in or out. Each calls
//! the App hook the firmware calls.

use ferrite_sim::simcore::{Event, SimCore, Stored, KEYMAP};
use ferrite_ui::panel::{H, W};
use minifb::{Key as K, KeyRepeat, MouseButton, MouseMode, ScaleMode, Window, WindowOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ferrite_core::keys::Key;

fn map_key(k: K) -> Option<Key> {
    Some(match k {
        K::Up => Key::Up,
        K::Down => Key::Down,
        K::Left => Key::Left,
        K::Right => Key::Right,
        K::Enter => Key::Menu,
        K::Escape => Key::Exit,
        K::S => Key::Slot,
        K::V => Key::VfoMem,
        K::Q => Key::Side(1),
        K::W => Key::Side(2),
        K::Space => Key::Ptt(0),
        K::Comma => Key::Star,
        K::Period => Key::Hash,
        K::Key0 | K::NumPad0 => Key::Digit(0),
        K::Key1 | K::NumPad1 => Key::Digit(1),
        K::Key2 | K::NumPad2 => Key::Digit(2),
        K::Key3 | K::NumPad3 => Key::Digit(3),
        K::Key4 | K::NumPad4 => Key::Digit(4),
        K::Key5 | K::NumPad5 => Key::Digit(5),
        K::Key6 | K::NumPad6 => Key::Digit(6),
        K::Key7 | K::NumPad7 => Key::Digit(7),
        K::Key8 | K::NumPad8 => Key::Digit(8),
        K::Key9 | K::NumPad9 => Key::Digit(9),
        _ => return None,
    })
}

/// The simulator's event keys.
fn map_event(k: K) -> Option<Event> {
    Some(match k {
        K::M => Event::Message,
        K::N => Event::Alert,
        K::F5 => Event::Gps,
        K::F6 => Event::Bluetooth,
        K::F7 => Event::Battery,
        K::F8 => Event::PowerSwitch,
        K::F9 => Event::EmptyBattery,
        K::F10 => Event::SsbPatch,
        K::F11 => Event::LinkWrite,
        K::X => Event::Crossband,
        K::L => Event::Layout,
        K::B => Event::Beacon,
        K::D => Event::ScreenOff,
        K::T => Event::ToneHint,
        K::R => Event::FmStation,
        K::K => Event::SpeakerMic,
        K::H => Event::FoxHunt,
        _ => return None,
    })
}

/// A 240 x 320 RGB image from a 2x mock-up PNG (480 x 640), or None.
fn load_mockup(path: &Path) -> Option<Vec<u32>> {
    let dec = png::Decoder::new(std::fs::File::open(path).ok()?);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let ch = info.color_type.samples();
    let (w, h) = (info.width as i32, info.height as i32);
    let mut out = vec![0u32; (W * H) as usize];
    for y in 0..H {
        for x in 0..W {
            let (sx, sy) = (x * w / W, y * h / H);
            let i = ((sy * w + sx) as usize) * ch;
            out[(y * W + x) as usize] = (buf[i] as u32) << 16 | (buf[i + 1] as u32) << 8 | buf[i + 2] as u32;
        }
    }
    Some(out)
}

/// A window position to panel (buffer) pixels when the panel is stretched to fill the window, keeping its shape,
/// centred (minifb's `ScaleMode::AspectRatioStretch`).
fn stretch_to_panel(m: (f32, f32), win: (usize, usize), buf: (usize, usize)) -> (i32, i32) {
    let k = (win.0 as f32 / buf.0 as f32).min(win.1 as f32 / buf.1 as f32);
    let (ox, oy) = ((win.0 as f32 - buf.0 as f32 * k) / 2.0, (win.1 as f32 - buf.1 as f32 * k) / 2.0);
    (((m.0 - ox) / k).floor() as i32, ((m.1 - oy) / k).floor() as i32)
}

/// The size of the area the panel is stretched over, in the mouse's units (points on macOS).
fn view_size(win: &Window) -> (usize, usize) {
    #[cfg(target_os = "macos")]
    if let Some(s) = macos::view_size(win) {
        return s;
    }
    win.get_size()
}

/// minifb 0.27's `get_size` on macOS changes only when a mouse drag-resize ends (`viewDidEndLiveResize` in its
/// OSXWindowFrameView.m), so after the zoom button, tiling, full screen or macOS fitting the window to the screen it
/// is stale while the picture is stretched over the real view, and clicks miss what is drawn. The view minifb draws
/// into (its MTKView: the window handle's `ns_view`) knows its real size.
#[cfg(target_os = "macos")]
mod macos {
    use minifb::{HasWindowHandle, Window};
    use raw_window_handle::RawWindowHandle;
    use std::ffi::{c_char, c_void};

    /// An NSRect: origin, then size.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        _origin: [f64; 2],
        w: f64,
        h: f64,
    }

    #[link(name = "objc")]
    extern "C" {
        fn sel_registerName(name: *const c_char) -> *const c_void;
        #[cfg(target_arch = "aarch64")]
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
    }

    pub fn view_size(win: &Window) -> Option<(usize, usize)> {
        let RawWindowHandle::AppKit(h) = win.window_handle().ok()?.as_raw() else { return None };
        #[cfg(target_arch = "aarch64")]
        let send = objc_msgSend as unsafe extern "C" fn();
        #[cfg(target_arch = "x86_64")]
        let send = objc_msgSend_stret as unsafe extern "C" fn();
        // SAFETY: `ns_view` is minifb's live MTKView (an NSView), used on the main thread as minifb does.
        // `-[NSView bounds]` takes no arguments and returns an NSRect (four f64s): arm64 returns it in registers
        // through objc_msgSend, x86_64 through a hidden pointer with objc_msgSend_stret, both as this C signature.
        let r = unsafe {
            let bounds: unsafe extern "C" fn(*mut c_void, *const c_void) -> Rect = std::mem::transmute(send);
            bounds(h.ns_view.as_ptr(), sel_registerName(c"bounds".as_ptr()))
        };
        // whole points, as minifb's drawing truncates them
        (r.w >= 1.0 && r.h >= 1.0).then_some((r.w as usize, r.h as usize))
    }
}

/// F12: the whole window to `target/sim/shot-N.png`.
fn screenshot(sim: &mut SimCore, show_flash: bool, _repo: &Path, shot: &mut usize) -> PathBuf {
    // the build's own output folder (target/sim, or its UI's beside it)
    let p: PathBuf = ferrite_sim::out_dir().join(format!("shot-{shot}.png"));
    let (w, h) = sim.size();
    ferrite_sim::save_rgb(sim.compose(show_flash, None), w, h, &p);
    *shot += 1;
    p
}

/// The Bluetooth link for a phone: the radio's Bluetooth serial side (what the BT513 module passes between a phone
/// and the radio) on this TCP port on localhost, for a helper that stands in for the module. On or off from the Radio
/// menu, remembered in `target/sim/bt-link.txt`. The radio answers only with its own Bluetooth on (0 9 2 1).
pub const BT_PORT: u16 = 7301;

/// `scale` is the whole scale the panel is drawn at (2 by default, the most detail); the window then stretches it
/// to whatever size the window is dragged to, keeping its shape (nearest pixel: sharp, not blurred). The window's
/// size is kept in `target/sim/window.txt` between runs.
///
/// The flash is kept in `target/sim/flash.bin` between runs (no file: the sample data; `fresh`: blank, so setup
/// runs), written about a second after it changes and at quit.
pub fn run(scale: usize, bus_mbps: Option<f64>, owner_card: bool, term_tcp: Option<u16>, fresh: bool) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let shots = repo.join("../docs/img/screens");
    let image_path = ferrite_sim::out_dir().join("flash.bin");
    let flash = match std::fs::read(&image_path) {
        _ if fresh => Stored::Blank,
        Ok(img) => Stored::Image(img),
        Err(_) => Stored::Sample,
    };
    println!("Flash: {} ({})", image_path.display(), if fresh { "blank: setup runs" } else { "kept between runs; --fresh for a blank one" });
    let mut sim = SimCore::with_flash(scale, owner_card, flash);
    let save_image = |sim: &SimCore| {
        let _ = std::fs::create_dir_all(image_path.parent().unwrap());
        let _ = std::fs::write(&image_path, sim.flash_image());
    };
    save_image(&sim);
    let mut changed_at: Option<Instant> = None;
    let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    sim.set_clock(utc);

    let (ww, wh) = sim.size();
    // The window's last size, or three quarters of the 2x panel (472 x 759: fits a laptop's screen).
    let size_path = repo.join("target/sim/window.txt");
    let start_size = std::fs::read_to_string(&size_path)
        .ok()
        .and_then(|s| s.split_once(' ').and_then(|(w, h)| Some((w.trim().parse::<usize>().ok()?, h.trim().parse::<usize>().ok()?))))
        .filter(|&(w, h)| w >= 100 && h >= 160)
        .unwrap_or((ww * 3 / 4, wh * 3 / 4));
    let opts = WindowOptions { resize: true, scale_mode: ScaleMode::AspectRatioStretch, ..WindowOptions::default() };
    let mut win = Window::new("Ferrite sim", start_size.0, start_size.1, opts).expect("open window");
    win.set_background_color(0x0E, 0x0F, 0x12); // the bench behind the radio, as the panel draws it
    // Input is polled every ~2 ms so a quick trackpad tap (down and up inside one 16 ms frame) is never missed;
    // the window is redrawn at 60 Hz.
    win.set_target_fps(0);
    let mut last_present = Instant::now() - Duration::from_secs(1);
    println!("{KEYMAP}");
    // The programming cable for the terminal (chapter 37): a pseudo-terminal, or TCP with --term-tcp PORT.
    let mut cable = match term_tcp {
        Some(p) => crate::termport::Port::tcp(p),
        None => crate::termport::Port::pty(),
    };
    match &cable {
        Ok(c) => println!("{}", c.describe()),
        Err(e) => println!("Terminal: no cable ({e}); try --term-tcp 7300"),
    }
    // The Bluetooth link for a phone, and what Ferrite Sim Bar (the menu-bar app) sees and asks (simbar.rs).
    let mut outside = crate::simbar::Outside::new(&repo.join("target/sim"));
    let mut bt = None;
    let _ = outside.apply(&mut bt);
    #[cfg(target_os = "macos")]
    let mut sim_menus = crate::menus::SimMenus::new();
    #[cfg(target_os = "macos")]
    let mut term_menu = crate::termmenu::TermMenu::new(cable.as_ref().ok(), &repo.join("target/sim"));
    #[cfg(target_os = "macos")]
    crate::macmenu::add_window_menu();
    let mut quit = false; // Ferrite Sim Bar's Quit Sim closes the window

    let start = Instant::now();
    let ms = || start.elapsed().as_millis() as u32;
    let (mut show_flash, mut overlay) = (false, false);
    let mut mockups: HashMap<&str, Option<Vec<u32>>> = HashMap::new();
    let mut size = view_size(&win);
    let mut shot = 0;
    let save_size = |s: (usize, usize)| {
        let _ = std::fs::create_dir_all(size_path.parent().unwrap());
        let _ = std::fs::write(&size_path, format!("{} {}\n", s.0, s.1));
    };

    while win.is_open() && !quit && !(win.is_key_down(K::LeftCtrl) && win.is_key_down(K::Q)) {
        let now = ms();
        // Keys: down and up go to the app, which makes short, long and repeat presses of them (KEY-3, KEY-4).
        for k in win.get_keys_pressed(KeyRepeat::No) {
            match k {
                K::F2 => show_flash = !show_flash,
                K::F3 => overlay = !overlay,
                K::F12 => {
                    screenshot(&mut sim, show_flash, &repo, &mut shot);
                }
                _ => {
                    if let Some(e) = map_event(k) {
                        sim.event(e);
                    } else if let Some(key) = map_key(k) {
                        sim.key(key, true);
                    }
                }
            }
        }
        for k in win.get_keys_released() {
            if let Some(key) = map_key(k) {
                sim.key(key, false);
            }
        }
        // The mouse on the front panel: down and up are the key's down and up.
        let down = win.get_mouse_down(MouseButton::Left);
        let view = view_size(&win);
        let pos = win.get_unscaled_mouse_pos(MouseMode::Pass).map(|m| stretch_to_panel(m, view, (ww, wh)));
        let (mx, my) = pos.unwrap_or((-1, -1));
        sim.mouse(mx, my, down);
        // The knob: [ and ] (with the PC's auto-repeat), or the mouse wheel.
        if !sim.booting() {
            for k in win.get_keys_pressed(KeyRepeat::Yes) {
                match k {
                    K::LeftBracket => sim.knob(-1),
                    K::RightBracket => sim.knob(1),
                    _ => {}
                }
            }
            if let Some((_, dy)) = win.get_scroll_wheel() {
                if dy.abs() >= 1.0 {
                    sim.knob(if dy > 0.0 { 1 } else { -1 });
                }
            }
        }
        sim.step(now);
        if let Ok(c) = &mut cable {
            #[cfg(target_os = "macos")]
            c.pump_tap(&mut sim, &mut |b| term_menu.record(b));
            #[cfg(not(target_os = "macos"))]
            c.pump(&mut sim);
        }
        if let Some(b) = &mut bt {
            b.pump(&mut sim);
        }
        if outside.poll(&mut bt) {
            quit = true;
        }
        #[cfg(target_os = "macos")]
        {
            use crate::menus::Action;
            match win.is_menu_pressed().map(|id| (id, sim_menus.action(id))) {
                Some((_, Some(Action::Event(e)))) => sim.event(e),
                Some((_, Some(Action::Flash))) => show_flash = !show_flash,
                Some((_, Some(Action::Overlay))) => overlay = !overlay,
                Some((_, Some(Action::Screenshot))) => {
                    let p = screenshot(&mut sim, show_flash, &repo, &mut shot);
                    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
                }
                Some((_, Some(Action::BluetoothLink))) => {
                    let on = bt.is_none();
                    if let Err(e) = outside.set_link(&mut bt, on) {
                        crate::termmenu::alert(&e);
                    }
                }
                Some((id, None)) => term_menu.handle(id, &mut sim),
                None => {}
            }
            sim_menus.sync(show_flash, overlay, bt.is_some());
            term_menu.tick(&mut sim);
        }

        if last_present.elapsed() < Duration::from_millis(16) {
            win.update();
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        last_present = Instant::now();

        // A resized window: the panel stretches by itself; the size is kept for next time.
        if view_size(&win) != size {
            size = view_size(&win);
            save_size(size);
        }

        let mockup = if overlay {
            let name = sim.mockup_name();
            mockups.entry(name).or_insert_with(|| load_mockup(&shots.join(name))).as_deref()
        } else {
            None
        };
        let bus = bus_mbps.map(|m| format!(" ≈ {:.1} ms", sim.last_px() as f64 * 2.0 / (m * 1e6) * 1e3)).unwrap_or_default();
        let title = format!(
            "Ferrite sim · {}{bus}{}{}{}",
            sim.status(),
            if show_flash { " · F2" } else { "" },
            if overlay { " · F3 mock-up" } else { "" },
            if bt.is_some() { " · BT link" } else { "" }
        );
        win.update_with_buffer(sim.compose(show_flash, mockup), ww, wh).expect("draw");
        win.set_title(&title);
        // The flash image to disk a second after the last change.
        if sim.flash_changed() {
            changed_at = Some(Instant::now());
        }
        if changed_at.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
            save_image(&sim);
            changed_at = None;
        }
    }
    sim.flush();
    save_image(&sim);
}

#[cfg(test)]
mod tests {
    use super::stretch_to_panel;

    #[test]
    fn clicks_map_back_through_the_stretched_panel() {
        let buf = (630, 1012);
        // a tall window (bars above and below) and a wide one (bars left and right): the corners map to the panel's
        for win in [(630, 1400), (1600, 1012), (901, 1098)] {
            let k = (win.0 as f32 / 630.0).min(win.1 as f32 / 1012.0);
            let (ox, oy) = ((win.0 as f32 - 630.0 * k) / 2.0, (win.1 as f32 - 1012.0 * k) / 2.0);
            assert_eq!(stretch_to_panel((ox + 0.5, oy + 0.5), win, buf), (0, 0), "{win:?}");
            let far = stretch_to_panel((ox + 630.0 * k - 0.5, oy + 1012.0 * k - 0.5), win, buf);
            assert_eq!(far, (629, 1011), "{win:?}");
        }
        // a click logged on a Mac (Dec 1, 2026): the bottom edge of the 0 key (panel y 960..1004)
        assert_eq!(stretch_to_panel((503.5, 1089.9), (901, 1098), buf), (363, 1004));
    }
}
