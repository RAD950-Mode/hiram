//! The window's side of "Ferrite Sim Bar" (tools/sim-bt-bridge: the menu-bar app for this Mac's sim and its
//! Bluetooth stand-in), through three small files in `target/sim`:
//! - `bt-link.txt` ("on" / "off"): the Bluetooth link for a phone (window.rs `BT_PORT`), followed within a second
//!   whoever writes it (this window's Radio menu or the bar);
//! - `status.txt`: this window's pid, the build it runs (the Ferrite Sim app's launcher says) and the link, while
//!   it is open;
//! - `request.txt` ("quit"): the bar asks the window to close as Ctrl-Q does, saving the flash.

use crate::termport::Port;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Outside {
    link_path: PathBuf,
    status_path: PathBuf,
    request_path: PathBuf,
    checked: Instant,
    /// The link as `status.txt` last said, and why it couldn't open (once per wish, not every second).
    told: Option<bool>,
    failed: bool,
}

impl Outside {
    pub fn new(dir: &Path) -> Outside {
        let _ = std::fs::create_dir_all(dir);
        let o = Outside {
            link_path: dir.join("bt-link.txt"),
            status_path: dir.join("status.txt"),
            request_path: dir.join("request.txt"),
            checked: Instant::now() - Duration::from_secs(2),
            told: None,
            failed: false,
        };
        let _ = std::fs::remove_file(&o.request_path); // a request left from an earlier window isn't for this one
        o
    }

    fn wanted(&self) -> bool {
        std::fs::read_to_string(&self.link_path).is_ok_and(|s| s.trim() == "on")
    }

    /// The link on or off as wished (the Radio menu's item): remembered, then done now.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn set_link(&mut self, bt: &mut Option<Port>, on: bool) -> Result<(), String> {
        let _ = std::fs::write(&self.link_path, if on { "on\n" } else { "off\n" });
        self.failed = false;
        self.apply(bt)
    }

    /// The link as `bt-link.txt` wishes it; the error when the port won't open.
    pub fn apply(&mut self, bt: &mut Option<Port>) -> Result<(), String> {
        let want = self.wanted();
        let mut result = Ok(());
        if want && bt.is_none() && !self.failed {
            match Port::tcp_bt(crate::window::BT_PORT) {
                Ok(p) => {
                    println!("{}", p.describe());
                    *bt = Some(p);
                }
                Err(e) => {
                    self.failed = true;
                    result = Err(format!("Couldn't open the Bluetooth link on port {}: {e}", crate::window::BT_PORT));
                    println!("{}", result.as_ref().unwrap_err());
                }
            }
        } else if !want {
            self.failed = false;
            if bt.take().is_some() {
                println!("Bluetooth link: closed");
            }
        }
        self.status(bt.is_some());
        result
    }

    /// Once a loop: about once a second, the link as wished, and true if the bar asked the window to close.
    pub fn poll(&mut self, bt: &mut Option<Port>) -> bool {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.checked = Instant::now();
        let _ = self.apply(bt);
        match std::fs::read_to_string(&self.request_path) {
            Ok(r) => {
                let _ = std::fs::remove_file(&self.request_path);
                r.trim() == "quit"
            }
            Err(_) => false,
        }
    }

    fn status(&mut self, link: bool) {
        if self.told == Some(link) {
            return;
        }
        self.told = Some(link);
        let running = std::env::var("FERRITE_SIM_RUNNING").unwrap_or_default();
        let text = format!("pid={}\nversion={running}\nlink={}\n", std::process::id(), if link { "on" } else { "off" });
        let _ = std::fs::write(&self.status_path, text);
    }
}

impl Drop for Outside {
    /// The window has closed: no status left behind.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.status_path);
    }
}
