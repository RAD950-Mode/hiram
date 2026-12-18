//! The window's Terminal menu (macOS menu bar), for the radio's terminal on the simulator's cable (manual chapter
//! 37):
//! - Show / Hide Terminal: the terminal in a Terminal.app window (a `screen` session on the cable), or closed;
//! - Copy Connect Command: the command for another terminal program;
//! - Export / Import Settings: the terminal's `dump` and `load` as files (TERM-13; sim-web's `dump` and `load`);
//! - Recording: what the terminal showed, kept while on, exported as plain text.

use crate::termport::Port;
use ferrite_sim::simcore::SimCore;
use crate::macmenu::{Item, MacMenu};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const SHOW: usize = 1;
const COPY: usize = 2;
const DUMP: usize = 3;
const LOAD: usize = 4;
const RECORD: usize = 5;
const EXPORT: usize = 6;
const CLEAR: usize = 7;

/// The recording keeps the newest 8 MB.
const MAX_LOG: usize = 8 << 20;

pub struct TermMenu {
    /// The command for another program, and the one `screen` runs in the Terminal window (None: no cable).
    command: Option<(String, Vec<String>)>,
    /// The `screen` session's name (one per simulator run).
    session: String,
    dir: PathBuf,
    show_item: Option<Item>,
    record_item: Option<Item>,
    /// Whether the Terminal window's session runs (checked every second on its own thread), and as last shown.
    open: Arc<AtomicBool>,
    shown: bool,
    recording: bool,
    log: Vec<u8>,
    /// Dump files read on the Open dialog's thread, to load on this one.
    loads: (Sender<Vec<u8>>, Receiver<Vec<u8>>),
}

impl TermMenu {
    /// Adds the menu to the menu bar. `dir` is where the Terminal.app script goes (`target/sim`).
    pub fn new(cable: Option<&Port>, dir: &Path) -> TermMenu {
        let command = cable.and_then(|c| Some((c.connect_command()?, c.screen_args()?)));
        let session = format!("ferrite-sim-{}", std::process::id());
        let open = Arc::new(AtomicBool::new(false));
        let mut m = TermMenu {
            command,
            session: session.clone(),
            dir: dir.to_path_buf(),
            show_item: None,
            record_item: None,
            open: open.clone(),
            shown: false,
            recording: true,
            log: Vec::new(),
            loads: channel(),
        };
        std::thread::spawn(move || loop {
            open.store(session_runs(&session), Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(1));
        });
        let mut menu = MacMenu::new("Terminal");
        let on = m.command.is_some();
        m.show_item = Some(menu.item("Show Terminal", SHOW, on));
        menu.item("Copy Connect Command", COPY, on);
        menu.separator();
        menu.item("Export Settings (dump)…", DUMP, true);
        menu.item("Import Settings (load)…", LOAD, true);
        menu.separator();
        m.record_item = Some(menu.item("Stop Recording", RECORD, true));
        menu.item("Export Recording…", EXPORT, true);
        menu.item("Clear Recording", CLEAR, true);
        menu.add_to_bar();
        m
    }

    /// What the radio sent to the terminal, kept while recording.
    pub fn record(&mut self, bytes: &[u8]) {
        if !self.recording || bytes.is_empty() {
            return;
        }
        self.log.extend_from_slice(bytes);
        if self.log.len() > MAX_LOG {
            let cut = self.log.len() - MAX_LOG;
            self.log.drain(..cut);
        }
    }

    /// Once a loop: the Show/Hide item follows the Terminal window, and a chosen dump file is loaded.
    pub fn tick(&mut self, sim: &mut SimCore) {
        let open = self.open.load(Ordering::Relaxed);
        if open != self.shown {
            self.shown = open;
            if let Some(item) = self.show_item {
                item.set_title(if open { "Hide Terminal" } else { "Show Terminal" });
            }
        }
        while let Ok(text) = self.loads.1.try_recv() {
            alert(&sim.load_text(&text));
        }
    }

    /// A menu item was chosen.
    pub fn handle(&mut self, id: usize, sim: &mut SimCore) {
        match id {
            SHOW if session_runs(&self.session) => {
                let _ = Command::new("screen").args(["-S", &self.session, "-X", "quit"]).status();
                self.open.store(false, Ordering::Relaxed);
            }
            SHOW => self.show(),
            COPY => {
                if let Some((cmd, _)) = &self.command {
                    copy(cmd);
                }
            }
            DUMP => {
                if sim.booting() {
                    alert("The radio is off or starting: switch it on first.");
                    return;
                }
                save_as("Export the radio's settings (dump)", "ferrite-dump", sim.dump_text());
            }
            LOAD => {
                let tx = self.loads.0.clone();
                std::thread::spawn(move || {
                    let script = "POSIX path of (choose file with prompt \"Import settings: a dump file (load)\" default location (path to downloads folder))";
                    let Some(path) = osascript(script) else { return };
                    match std::fs::read(&path) {
                        Ok(text) => {
                            let _ = tx.send(text);
                        }
                        Err(e) => alert(&format!("Couldn't read {path}: {e}")),
                    }
                });
            }
            RECORD => {
                self.recording = !self.recording;
                if let Some(item) = self.record_item {
                    item.set_title(if self.recording { "Stop Recording" } else { "Start Recording" });
                }
            }
            EXPORT if self.log.is_empty() => alert(if self.recording {
                "Nothing recorded yet: show the terminal (Terminal ▸ Show Terminal) and use it first."
            } else {
                "Nothing recorded: recording is stopped (Terminal ▸ Start Recording)."
            }),
            EXPORT => save_as("Export the terminal recording", "ferrite-terminal", plain_text(&self.log).into_bytes()),
            CLEAR => self.log.clear(),
            _ => {}
        }
    }

    /// A new Terminal.app window with a `screen` session on the cable (a `.command` script: no permission
    /// prompt). Hide ends the session cleanly, so Terminal closes the window.
    fn show(&mut self) {
        let Some((_, args)) = &self.command else { return };
        let path = self.dir.join("terminal.command");
        let args: Vec<String> = args.iter().map(|a| format!("'{a}'")).collect();
        let script = format!(
            "#!/bin/sh\n# Opened by the Ferrite sim's Terminal menu: the radio's terminal. Press Enter to start it.\nclear\nexec screen -S {} {}\n",
            self.session,
            args.join(" ")
        );
        let ok = std::fs::create_dir_all(&self.dir).is_ok() && std::fs::write(&path, script).is_ok() && {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).is_ok()
        };
        if ok {
            let _ = Command::new("open").arg("-a").arg("Terminal").arg(&path).spawn();
        } else {
            alert(&format!("Couldn't write {}", path.display()));
        }
    }
}

impl Drop for TermMenu {
    /// The simulator is closing: its cable goes, so the Terminal window's session ends too.
    fn drop(&mut self) {
        let _ = Command::new("screen").args(["-S", &self.session, "-X", "quit"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

/// Whether the `screen` session runs.
fn session_runs(session: &str) -> bool {
    Command::new("screen")
        .arg("-ls")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim_start().split('\t').next().is_some_and(|s| s.ends_with(&format!(".{session}")))))
}

/// A Save dialog (in Downloads, named `stem-date.txt`), then the bytes to that file, shown in Finder. On its own
/// thread: the window keeps running while the dialog is open.
fn save_as(prompt: &'static str, stem: &'static str, bytes: Vec<u8>) {
    std::thread::spawn(move || {
        let stamp = Command::new("date").arg("+%Y-%m-%d-%H%M").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        let name = format!("{stem}-{}.txt", stamp.unwrap_or_default());
        let script = format!("POSIX path of (choose file name with prompt \"{prompt}\" default name \"{name}\" default location (path to downloads folder))");
        let Some(path) = osascript(&script) else { return };
        match std::fs::write(&path, bytes) {
            Ok(()) => {
                let _ = Command::new("open").arg("-R").arg(&path).status();
            }
            Err(e) => alert(&format!("Couldn't save {path}: {e}")),
        }
    });
}

/// An AppleScript's answer, or None (cancelled).
fn osascript(script: &str) -> Option<String> {
    let out = Command::new("osascript").arg("-e").arg(script).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn copy(text: &str) {
    if let Ok(mut p) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = p.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = p.wait();
    }
}

/// A small dialog, without stopping the window.
pub(crate) fn alert(msg: &str) {
    let msg = msg.trim_end().replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("display dialog \"{msg}\" with title \"Ferrite sim\" buttons {{\"OK\"}} default button 1");
    let _ = Command::new("osascript").arg("-e").arg(script).stdout(Stdio::null()).spawn();
}

/// What the terminal showed, as plain text: colours and other escape codes dropped, a cleared screen marked by a
/// line, a line redrawn in place (`\r`, then the new text) kept once, backspaces applied.
pub fn plain_text(raw: &[u8]) -> String {
    fn newline(out: &mut Vec<u8>) {
        if out.last().is_some_and(|&c| c != b'\n') {
            out.push(b'\n');
        }
    }
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        i += 1;
        match b {
            0x1b => match raw.get(i) {
                Some(b'[') => {
                    let start = i + 1;
                    let mut j = start;
                    while j < raw.len() && !(0x40..=0x7e).contains(&raw[j]) {
                        j += 1;
                    }
                    let Some(&fin) = raw.get(j) else { break };
                    match fin {
                        b'J' if &raw[start..j] == b"2" => {
                            newline(&mut out);
                            out.extend_from_slice(b"----- screen cleared -----\n");
                        }
                        b'H' | b'f' => newline(&mut out),
                        _ => {}
                    }
                    i = j + 1;
                }
                Some(b'O') => i += 2,
                Some(_) => i += 1,
                None => {}
            },
            b'\r' if raw.get(i) == Some(&b'\n') => {}
            b'\r' => {
                let start = out.iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
                out.truncate(start);
            }
            0x08 | 0x7f => {
                if out.last().is_some_and(|&c| c != b'\n') {
                    while out.pop().is_some_and(|c| c & 0xC0 == 0x80) {}
                }
            }
            b'\n' | b'\t' => out.push(b),
            c if c < 0x20 => {}
            c => out.push(c),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::plain_text;

    #[test]
    fn the_recording_reads_as_plain_text() {
        // the banner, a prompt redrawn as each key is typed, a backspace, then the answer
        let raw = b"\x1b[0m\r\nFerrite 0.9.9 terminal\r\n\r\x1b[K> f\r\x1b[K> fx\x08 \x08\r\x1b[K> fr\r\nok \xc2\xb0C\r\n";
        assert_eq!(plain_text(raw), "\nFerrite 0.9.9 terminal\n> fr\nok °C\n");
        // a full-screen page: cleared, then rows placed by the cursor, in colour
        let page = b"\x1b[0m\x1b[2J\x1b[1;1H\x1b[7mTitle\x1b[0m\x1b[K\x1b[2;1HRow two\x1b[0m\x1b[K";
        assert_eq!(plain_text(page), "----- screen cleared -----\nTitle\nRow two");
        // an escape cut off at the end is dropped, not shown
        assert_eq!(plain_text(b"ok\x1b[1;"), "ok");
    }
}
