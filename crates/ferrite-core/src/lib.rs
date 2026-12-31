//! # ferrite-core
//!
//! Everything in Ferrite that is plain logic: what the tasks say to each other ([`msg`]), frequencies ([`freq`]),
//! keys ([`keys`]), the SPI flash map with its protected ranges ([`layout`]), the one decoder slot all decoders
//! share ([`decoders`]), and chip identification ([`chipid`]). No registers, no async runtime: it all builds and
//! tests on the PC.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod acars;
pub mod acarsrx;
pub mod acc;
pub mod airlines;
pub mod hangmark;
pub mod inplace;
pub mod audio;
#[cfg(feature = "cat")]
pub mod cat;
pub mod audioout;
pub mod battery;
pub mod flashstats;
pub mod chipid;
pub mod chipown;
pub mod clocktree;
pub mod cmdq;
pub mod screenpwm;
pub mod sha256;
#[cfg(feature = "hiram-exp")]
pub mod rad950;
#[cfg(feature = "flavour-hiram")]
pub mod polar_test;
#[cfg(feature = "flavour-hiram")]
pub mod digital_tx;
#[cfg(feature = "hiram-exp")]
pub mod lab;
#[cfg(feature = "flavour-hiram")]
pub mod hiram_sat;
#[cfg(feature = "flavour-hiram")]
pub use uft8;
#[cfg(feature = "flavour-hiram")]
pub use uwspr;
#[cfg(feature = "flavour-hiram")]
pub use urtcw;
#[cfg(feature = "flavour-hiram")]
pub mod wwv;
pub mod ssb;
pub mod strtab;
pub mod stuck;
pub mod counttone;
pub mod dcs;
#[cfg(not(feature = "flavour-hiram"))]
pub mod decoders;
#[cfg(feature = "flavour-hiram")]
#[path = "decoders_hiram.rs"]
pub mod decoders;
pub mod cwrx;
pub mod dtmfrx;
#[cfg(feature = "bench")]
pub mod fskbench;
pub mod freq;
pub mod gps;
pub mod gpspower;
pub mod keys;
pub mod layout;
pub mod lease;
pub mod link;
pub mod linkz;
pub mod linkz_data;
#[cfg(test)]
mod linkz_vectors;
pub mod liveview;
pub mod mcutemp;
#[cfg(feature = "bench")]
pub mod memmap;
pub mod mic;
pub mod model;
pub mod msg;
#[cfg(feature = "flavour-hiram")]
pub mod subhz;
#[cfg(feature = "flavour-hiram")]
pub mod bfo;
pub mod name;
pub mod bootpic;
pub mod part;
pub mod pagerrx;
#[cfg(feature = "flavour-hiram")]
pub mod phased;
pub mod path;
pub mod rawaudio;
pub mod rxmeter;
#[cfg(feature = "bench")]
pub mod synthfsk;
pub mod threadloop;
pub mod reader;
pub mod restore;
pub mod rxaudio;
pub mod rxlevel;
pub mod rxsleep;
/// The RM-08's Bluetooth module (its AT commands, lines and state machine).
#[cfg(feature = "bt-audio")]
pub mod rm08bt;
pub mod same;
pub mod same_rx;
pub mod sat;
pub mod scan;
pub mod settle;
pub mod softsq;
pub mod sstv;
/// The SSTV codec, for the App and the firmware.
pub use usstv;
pub mod aprssq;
pub mod permit;
pub mod sqcal;
pub mod sweephold;
pub mod tonegen;
pub mod tonehint;
pub mod tonesearch;
pub mod txcal;
pub mod txeq;
pub mod txfilters;
pub mod txplan;
pub mod txseq;
#[cfg(feature = "bench")]
pub mod txsuite;
#[cfg(feature = "bench")]
pub mod txtest;
pub mod uid;
pub mod vox;
pub mod wakehush;
pub mod watch;
pub mod xb;

/// Shown on the boot screen and in the link's hello.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

/// What the version marker starts with ([`VERSION_MARK`]).
pub const VERSION_MARK_HEAD: &[u8; 16] = b"FERRITE-VERSION:";

/// The version where a program can read it from an image (ferrite#518): [`VERSION_MARK_HEAD`], [`VERSION`], then NULs
/// (one at least). The firmware, the reader and the restorer each keep one at image offset 0x7C0, before the
/// bootloader's model tag (their `memory.x`). Console reads it instead of looking for a `vN.N.N` among the code and
/// the strings, where code can read as a version by chance (console#202).
pub const VERSION_MARK: [u8; 32] = {
    let mut m = [0; 32];
    let (h, v) = (VERSION_MARK_HEAD, VERSION.as_bytes());
    assert!(h.len() + v.len() < m.len(), "the version marker: the version and its NUL don't fit");
    let mut i = 0;
    while i < h.len() {
        m[i] = h[i];
        i += 1;
    }
    while i < h.len() + v.len() {
        m[i] = v[i - h.len()];
        i += 1;
    }
    m
};

/// The build (SELF-5): the git commit, short, "+" when built from uncommitted changes (build.rs).
pub const BUILD: &str = env!("FERRITE_BUILD");
/// The vendored `urad950` build commit (build.rs).
#[cfg(feature = "hiram-exp")]
pub const RAD950_BUILD: &str = env!("RAD950_BUILD");

/// SELF-5.1 (decision 466): built by FerriteFW's release workflow, the only build that sets `FERRITE_OFFICIAL=1`
/// (build.rs). Everything else (a local build, a bench build, a fork's) says "Unofficial" on About, in `ui radio`
/// and in the link's build byte ([`link::build::UNOFFICIAL`]). A marker, not a lock: the names policy
/// (TRADEMARKS.md) is what keeps a modified build from passing as Ferrite.
pub const OFFICIAL: bool = cfg!(ferrite_official);

/// Set by the simulators' screenshot tests, so pictures don't change with every commit: [`build`] then reads
/// "0000000".
pub static BUILD_FIXED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The build ID to show (SELF-5).
pub fn build() -> &'static str {
    if BUILD_FIXED.load(core::sync::atomic::Ordering::Relaxed) { "0000000" } else { BUILD }
}

#[cfg(test)]
mod build_tests {
    use core::sync::atomic::Ordering::Relaxed;

    /// ferrite#518: the marker is its head, the version as shown, and NULs to its end (what Console reads).
    #[test]
    fn version_mark_holds_the_version() {
        let m = &super::VERSION_MARK;
        let text = m.strip_prefix(b"FERRITE-VERSION:").expect("the head");
        let end = text.iter().position(|&b| b == 0).expect("a NUL after the version");
        assert_eq!(&text[..end], super::VERSION.as_bytes());
        assert!(text[end..].iter().all(|&b| b == 0));
    }

    /// SELF-5: the commit, or the fixed ID the screenshot tests set (nothing else in this crate reads it).
    #[test]
    fn build_id_or_fixed() {
        assert_eq!(super::build(), super::BUILD);
        super::BUILD_FIXED.store(true, Relaxed);
        assert_eq!(super::build(), "0000000");
        super::BUILD_FIXED.store(false, Relaxed);
        assert_eq!(super::build(), super::BUILD);
    }
}
