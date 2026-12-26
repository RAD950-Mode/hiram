# The screen stream

How to show a Ferrite radio's screen, live, in your own app. The radio sends what it draws (fills, texts, icons), and
your app draws the same picture. A screen is about 1 KB, so it is quick over Bluetooth.

- **Radios:** the RM-08, over Bluetooth. The RT-950 Pro doesn't send it yet: its Live View is the text readback
  (event kind 4).
- **Rules:** LINK-80 to LINK-80.2 in the manual. The frames and every other message are in its Appendix G.
- **Code:** [`src/tee.rs`](src/tee.rs), both ends. [`examples/screen_view.rs`](examples/screen_view.rs) is the
  smallest viewer.
- **This can change** before 1.0. The head's version and look (below) tell you when it has.

## Two ways to build a viewer

| | Pixels | Commands |
| --- | --- | --- |
| A whole screen | 10 to 25 KB, 4 to 5 s | about 1 KB, 0.1 to 0.6 s |
| What you write | a small decoder, any language | nothing: use this crate's `View` |
| Another Ferrite release | always right | only when the head matches; else ask for pixels |

(Times: one RM-08 to a Linux PC, December 2026.)

**Start with pixels.** You need them anyway, for a radio on another release. Then add the commands.

**For the commands, use `View`**, from Rust or built to WebAssembly (Ferrite Console does that). It has the radio's
fonts and drawing code, so its picture is the radio's. Writing your own means matching every font and rounded corner.

The crate is under Ferrite's licence, PolyForm Noncommercial 1.0.0. The fonts have their own (see
[THIRD-PARTY-LICENSES.md](../../THIRD-PARTY-LICENSES.md)).

## Getting the stream

1. Connect and send `HELLO` (and `AUTH` if the radio has a PIN), as Appendix G says.
2. Send `SUBSCRIBE` (0x50). Its payload, a byte each:

   | Byte | Value |
   | --- | --- |
   | mask | 4, Live View (add the bits of any other events you want) |
   | gap | 0 |
   | flags | 0 for commands, 8 for pixels |

3. `EVENT` frames come with a payload of `0B`, a flags byte, then the stream's next bytes. Flag 1 means the stream
   starts over here.
4. **Say what you have.** The radio sends at most 4 events you haven't confirmed. After every second one, send
   `SUBSCRIBE` again with the same mask and gap, flags + 1 (renew: 1 for commands, 9 for pixels) and a fourth byte:
   the frame counter (`seq`) of the last kind 11 event you got. Without it, each four events wait a second.
5. Renew every few seconds on a still screen too: with no frame from you for 10 s the subscription ends.
6. To stop, send `SUBSCRIBE` with mask 0.

**Lost an event?** The counter skips. Throw away what you hold of an op, then send `SUBSCRIBE` without the renew flag:
the radio draws the whole screen again.

## Reading it

- The stream is ops, one after another. An op can go on in the next event.
- **Read nothing before a SYNC** (`C2 53 59 4E`). It clears the colour cache, the regions, the rows and the theme.
- Numbers are little endian. Places are signed 16-bit. Colours are RGB565.
- (0, 0) is the top left. The size is in the head: 320 x 240 on the RM-08.

### Pixels

| Byte | Op |
| --- | --- |
| `00`-`3F` | one pixel, the cache's colour at that place |
| `40`-`7F` | (byte & 63) + 1 more pixels of the last colour |
| `80`-`BF` n | ((byte & 63) << 8 \| n) + 1 more pixels of the last colour |
| `C0` colour(2) | one pixel of a new colour, also put in the cache |
| `C1` x0 y0 x1 y1 | the window the next pixels fill, row by row, both ends included |

- The cache has 64 colours, all 0 after a SYNC. A colour's place is (3r + 5g + 7b) & 63, with its 5, 6 and 5 bits.
- Pixels are the colours on the screen: no theme to apply.

### The head

`C3` version(1) width(2) height(2) look(2), after a SYNC and before the first command.

- **Version** is the commands' format, now 1.
- **Look** is a hash of how the fonts, icons, shapes and themes draw.
- If the version, the size or the look isn't your viewer's, **draw no commands**. Subscribe again with flag 8.
  `View` does the check: ask `unfit()` after each `feed()`.

### Commands

| Byte | Op |
| --- | --- |
| `C4` x y w h colour | fill. Bit 14 of w: thin fills joined, which the night theme never outlines |
| `C5` / `C6` x y w h r colour | rounded fill / rounded frame |
| `C7` x baseline y0 y1 ink ground font(1) n(1) text | n bytes of text, only its rows from y0 up to y1 |
| `C8` x y mask(1) colour mask(1) colour ground | an icon; `FF`: no second mask |
| `C9` x y w h ground | a region: filled, and everything up to its end is cut to it |
| `CF` x y w h | the same without the fill |
| `CA` | the end of the last region. They nest, 32 deep at most |
| `CB` x y ink ground, 128 bytes | an APRS symbol, 16 x 16, 4-bit grey |
| `CC` x y r colour | a circle |
| `CD` y0 y1 | only the rows from y0 up to y1 from here |
| `CE` theme(1) hue(1) | the theme from here |
| `E0`-`FF` | a fill like the last one, only what changed |

- **Themes:** a command's colours are the day theme's. `View` turns them into the current theme's.
- **`E0`-`FF`:** the low bits say which bytes follow, in this order: 1 the step in x (signed), 2 y, 4 w, 8 h, 16 the
  colour (2 bytes). The new x is the last x plus the step, and the step stays until changed.
- **Regions and rows** don't cut pixels sent as pixels: the radio cut those already.
- A command stream can also carry pixels, for what is drawn that way (an SSTV picture).

The fonts and icons by number are `FONTS` and `MASKS` in `src/tee.rs`. The lists only grow at the end.

## An example

A SYNC, the head, a red box, and a second box beside it, half as high:

```hex
C2 53 59 4E
C3 01 40 01 F0 00 86 F4
C4 0A 00 14 00 64 00 32 00 00 F8
E9 69 19
```

- The first box: x 10, y 20, 100 x 50.
- `E9` is a fill like it with a new step (105) and height (25), so x 115, y 20, 100 x 25.

To see it, put the bytes in a file:

```sh
cargo run -p ferrite-ui --example screen_view --features std,tee,radio-rm08 -- stream.bin screen.ppm
```

## Using `View`

```rust
let mut view = ferrite_ui::tee::View::new();
view.feed(bytes); // an event's bytes after its flags
if view.unfit() { /* subscribe again, flag 8 */ }
if let Some((x0, y0, x1, y1)) = view.take_dirty() { /* repaint that part from view.px(), RGB565 */ }
view.resync(); // after a lost event
```

- `View` reads the pixel ops too, so one viewer does both.
- Build it for the radio it shows: the feature `radio-rm08` for the RM-08.
- Bytes that aren't an op never crash it: it stops drawing until the next SYNC. A fuzz test feeds it noise.
