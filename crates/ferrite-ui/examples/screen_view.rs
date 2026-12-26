//! The smallest viewer of the radio's screen stream (SCREEN-STREAM.md): a file of its bytes in, a PPM picture out.
//!
//! ```sh
//! cargo run -p ferrite-ui --example screen_view --features std,tee,radio-rm08 -- stream.bin screen.ppm
//! ```
//!
//! The file holds the kind 11 events' bytes after their flags, one after the other.

use ferrite_ui::panel::{H, W};
use ferrite_ui::tee::View;
use std::io::Write;

fn main() -> std::io::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let [_, stream, picture] = &a[..] else {
        eprintln!("screen_view STREAM PICTURE.ppm");
        std::process::exit(2);
    };
    let mut v = View::new();
    v.feed(&std::fs::read(stream)?);
    if v.unfit() {
        eprintln!("another release's commands: subscribe again with the flag for pixels (8)");
        std::process::exit(1);
    }
    let mut out = format!("P6\n{W} {H}\n255\n").into_bytes();
    for &c in v.px() {
        let (r, g, b) = ((c >> 11) as u32, (c >> 5 & 63) as u32, (c & 31) as u32);
        out.extend([(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8]);
    }
    std::fs::File::create(picture)?.write_all(&out)
}
