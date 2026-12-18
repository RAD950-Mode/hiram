# The RM-08's USB link

The RM-08 (also sold as the BT-C8000) talks to a PC over USB HID on its USB-C "DATA" port: the bootloader for
updates, the stock app for the CPS, and (once an image carries it) Ferrite's console. This note is the protocol as
far as it is known, where each fact comes from, and the order to try things on the bench.

| Part | Where |
| --- | --- |
| Host tool: probe, settings backup, enter bootloader, flash, pack, console | `tools/rm08.py` (tests: `tools/tests/test_rm08.py`, run by `just test`) |
| Device side: USB driver, descriptors, framing, console pipe | `drivers/at32-usbd` (no_std; host tests with a model of the USB block) |
| How an image calls it | `drivers/at32-usbd/examples/rm08_console.rs` |

Sources, and how much to trust them:

- **V0.14**: stock firmware V0.14, decoded (`RM08_V0.14_decoded.bin`, load 0x08004000), read in the disassembly.
  Addresses below are V0.14's. This is the strongest evidence short of a radio.
- **Flasher**: Radtel's `BT-C8000_HidBootloader.exe` v1.0.0, decompiled earlier (FINDINGS.md "USB update
  protocol"). The bootloader binary itself is not available, so its side is known only through the flasher.
- **CPS**: `BT-C8000_CPS.exe` v1.0.7 (FINDINGS.md "App-mode protocol"). Not re-decompiled for this work: the
  installer is Inno Setup and no unpacker was available here, so the CPS's own request layout for 'R' is not
  checked against the tool; it is checked against V0.14's code, which is what answers it.
- **Guess**: inferred, not seen. The tool stops at the first reply that doesn't fit.

## USB identity (V0.14, verbatim)

Stock's descriptors are Artery's "custom HID" demo with Radtel's IDs; `at32-usbd/src/desc.rs` has them byte for byte
(checked against the image) and the tests check the lengths agree.

| Descriptor | V0.14 address | Content |
| --- | --- | --- |
| Device (18) | 0x0806A2A6 | USB 2.00, class 0, EP0 64 bytes, **VID 0x2E3C, PID 0x5745**, bcdDevice 2.00, strings 1/2/3, 1 configuration |
| Configuration (41) | 0x0806A2B8 | self-powered (0xC0), 100 mA; interface 0: HID, 2 endpoints; HID 1.10, report descriptor 126 bytes; **EP 0x81 IN and EP 0x01 OUT, interrupt, 64 bytes, interval 2 ms** |
| Report (126) | 0x0806A2E1 | vendor page 0xFF00; reports 2, 3, 4, 5 (Artery's demo, unused); **report 0xF0: 63 bytes output (usage 6), 63 bytes input (usage 7)** |
| String 0 | 0x0806A35F | 0x0409 |
| String 1 | 0x0806A363 | "USBHID " padded with NULs to 36 bytes |
| String 2 | 0x0806A387 | "Custm HID" (sic) padded with NULs to 30 bytes |
| String 3 | RAM 0x20000DC1 | 12 hex digits from the chip UID (0x08016E88): `uid[0] + uid[2]` (8 digits), then the top 4 digits of `uid[1]`; "KD32" if the sum is 0 |

So **the report ID is 0xF0**: the "header byte 0xF0" of the PC tools is the report ID HidLibrary puts in byte 0. A
report on the wire is 64 bytes with the ID. With hidapi: write 64 bytes starting with 0xF0; reads return 64 bytes
starting with 0xF0 (`rm08.py` puts the ID back if a backend drops it).

The bootloader's own descriptors are unknown (no bootloader binary). The flasher opens the same VID/PID, so they are
probably the same; `probe` prints what it finds.

## Report layout (V0.14 code; the same in the flasher)

```
[0] 0xF0   [1] len = 3 + n + 2   [2] cmd   [3..4] arg, big-endian   [5..5+n) data   [5+n..7+n) CRC, big-endian   padding
CRC-16/XMODEM (poly 0x1021, init 0) over [2 .. len), i.e. cmd, arg and data
```

- Parser (V0.14 0x0800C790): checks `[0] == 0xF0`, then the CRC at `[len]`, `[len+1]`; over USB at most 56 data
  bytes (`len - 2 < 60`). Commands 0x05 and 0x06 (picture sub-packets) skip this check.
- CRC routine 0x0800D714: exactly CRC-16/XMODEM.
- Replies (builder 0x0801D7B0): `[2]` = the request's command echoed, `[3]` = 0, **`[4]` = status** (0x06 ACK,
  0xE3 wrong command for the state, 0xE4 bad frame / CRC), then the data, then the CRC over `[2 .. 5+n)`; the rest
  of the report 0x00 (the PC tools pad with 0xFF). So a reply's `arg` is its status.
- Test vector (both test suites): 'R' at 0x1240 = `F0 05 52 12 40 1D 7B` then padding.

## The stock app (V0.14 code)

**Normal mode** (0x0800C4C4, polled from the main loop): a valid report whose data is `PROGRAMC8000U` (13 bytes;
the command byte isn't checked) puts the radio in CPS mode and is answered `cmd 0x01, status 0x06`, no data. Any
other report is answered `0x01, 0xE4`.

**CPS mode** (0x08010E74, a loop that owns the radio until it ends), states:

| State | Accepts | Reply | Next |
| --- | --- | --- | --- |
| 1 | 0x02 | ACK, data `Ver0.14SVer1.00` (`"%sS%s"` of `Ver0.14`, `Ver1.00`) | 2 |
| 2 | 'F' (0x46) | ACK, 32 bytes (a settings block, 0x0801CFA0) | 3 |
| 2 | 'U' (0x55) | ACK, then interrupts off, MSP and reset vector from 0x08000000: **the bootloader** (0x08010F76) | – |
| 2 | 0x10 | ACK, picture mode (never sent by `rm08.py`) | 4 |
| 3 | 'R' (0x52) | ACK + 32 bytes (below) | 3 |
| 3 | 'W', 'T', 'X' | writes / other records (never sent by `rm08.py`) | 3 |
| 3 | 'E' (0x45) | ACK | ends CPS mode |
| any | a wrong command for the state | 0xE3 (states 1, 2); **no reply at all** (state 3) | same |
| any | bad frame | 0xE4 | same |

Every reply that isn't an ACK counts; five in a row end CPS mode. Each request also reloads a 2000-tick counter
(0x08010EFC; probably an idle timeout, its countdown not traced), so a host should keep requests coming and finish
with 'E'.

**'R' (read)**: `arg` = address (big-endian), no data. Handler 0x0801CFB0 (read when its argument is 0):

- 0x8000, 0x8020, 0x9000, 0x9020, 0xB000, 0xB020, 0xB040, 0xB060: 32 bytes of a **RAM structure**, not flash.
- 0x9040: 6 bytes of a RAM structure; the other 26 are whatever the request left in the buffer.
- Any other address: **32 bytes of SPI flash at that address** (0x08024BB8). Nothing is written.

Over USB the answer is 32 bytes (with the mode flag at +0x95 set, a non-USB path, 'R' answers 128 bytes from
another handler).

`rm08.py backup` therefore sends: `01 "PROGRAMC8000U"`, `02`, `'F'`, then `'R'` at 0x0000, 0x0020, ... 0xFFE0
(2,048 requests), then `'E'`. It checks every reply (cmd 'R', status 0x06, 32 bytes) and stops at the first one that
isn't; silence is resent twice (a read is harmless to repeat). Output: the 64 KB image plus a `.json` beside it
listing the nine windows that are RAM, not flash (their bytes stay in the image as returned), the version string,
the 'F' block and a SHA-256.

## The bootloader (flasher; the reply layout is a guess)

From the flasher (FINDINGS.md): handshake `0x01 "BOOTLOADER"` (any valid reply), `0x04` with the packet count
(2 bytes BE, `ceil(size / 56)`), `0x03` per packet (arg = packet index, 56 bytes of the file as it is on disk, the
last zero-padded), `0x45` finish. Each waits for 0x06; errors 0xE1 handshake, 0xE2 data, 0xE3 address, 0xE4
write. A reply within 5 ticks of 200 ms or a resend; 3 resends.

**Guess**: the status sits in `[4]` as in the app's replies (the same Radtel code, and the RT-950 bootloader's
replies have their result in the same place, `AA cmd 00 result ...`). `rm08.py flash`:

- refuses a file without `C8000       ` at 0x3E0 and 0x7E0, a stack pointer outside SRAM, a reset vector outside
  the image or not Thumb, or a file bigger than the 1008 KB app area;
- prints the plan (size, SHA-256, packet count) and sends nothing without `--yes`;
- stop-and-wait: 1 s per reply, 4 sends at most per packet; 0xE2 is resent; 0xE1 / 0xE3 / 0xE4 or anything
  unexpected stops at once. If the layout guess is wrong it stops at the handshake or the count, before any data.
- The stock V0.14 `.binX` (435,064 bytes) goes as **7,769 data packets** (tested).

`rm08.py` never sends `BOOTLOADER` outside `flash`; `probe` tells the bootloader by its not answering the CPS
handshake with an ACK (it is sent `PROGRAMC8000U` only).

`rm08.py pack` makes a `.binX` from our flat image (load 0x08004000): the tags checked, 1 KB or more of 0xFF added
(the XOR never changes 0xFF, so the unknown plain-tail rule doesn't matter: FINDINGS open question 2), length a
multiple of 56, then the "KDHT" / "RBGI" XOR. Decoding the V0.14 `.binX` with the same code reproduces
`RM08_V0.14_decoded.bin` (tested when the files are present).

## Ferrite's console over USB (ours)

The same IDs, descriptors and framing as stock, so one host tool talks to all three:

- Host `0x01 "PROGRAMC8000U"` → our image answers ACK with data `FERRITE` (stock's ACK has no data).
- `'c'` (0x63) reports carry console bytes, either way; `arg` counts reports in each direction so a gap shows.
  Up to 57 bytes each. The reader's line console (`sys`, `flash`, `fdump`, `flashcrc`, `mdump`) and `fdump`'s
  binary frames and ACK/NAK bytes ride in them unchanged; `fdump`'s baud argument means nothing on USB.
- Anything else: 0xE3; a bad frame: 0xE4 (as stock).
- No bytes are lost on the radio side: an OUT report stays NAKed in the endpoint until the console has room.
- Throughput: one 57-byte report per 2 ms interval (stock's descriptor) is about 28 KB/s: a 4 MB `fdump` in about
  2.5 minutes. A 1 ms interval would double it, at the cost of no longer matching stock's descriptor.

- `'U'` after the handshake: ACK (stock's reply, no data), then the stock bootloader. Ferrite gets there through a
  reset (its watchdog, which only a reset stops, would otherwise run on in the bootloader): the device leaves the bus,
  the radio resets, and the first thing the next start does is set stock's 120 MHz clock and make stock's jump
  (`firmware/src/board/rm08_link.rs`). Before a handshake, 'U' is 0xE3 like any stock command.

**In Ferrite's firmware the byte stream is the RM-08's programming cable** (`firmware/src/board/rm08_link.rs`): the
terminal, the link protocol (COBS frames, the first byte from the PC choosing as on the cable) and KISS run on it as
on the RT-950's UART4, trusted as the cable is. Differences: no rate (`BAUD` is answered and changes nothing), no
XON/XOFF (nothing is lost), no receive audio (`AUDIO` refused, not in `HELLO`'s caps), and the link refuses every
write while the RM-08's flash map is unknown. Its `HELLO` answer ends with the model byte 2 after the lists generation.
Output before a host's handshake is dropped. The USB clock is the HICK's 48 MHz trimmed by the ACC (the governor
moves the PLL between 24, 120 and 240 MHz, none of which USBDIV takes to 48 MHz but 120).

`rm08.py console '\r' ':' 'help\r'` sends keystrokes to Ferrite's terminal (as `term.py` over the cable);
`rm08.py console --lines sys flash` sends lines to a line console (the reader's) and prints the answers;
`rm08.py link-hello` sends a link `HELLO` and prints the answer with the model; `ferrite_link.py usb: ...` runs any
link command over USB.

## The CAT serial port and the screen mirror (ours, Dec 8, 2026)

**The whole composite** (`at32_usbd::desc::CONFIG_FULL`, 280 bytes; device class EF/02/01, product "Ferrite"):

| Interface | Function | Endpoints |
| --- | --- | --- |
| 0 | stock's HID, byte for byte (the console, link, KISS, 's' screen reports) | 0x81 IN, 0x01 OUT, interrupt, 64 B, 2 ms |
| 1-3 (IAD) | UAC1 sound card, 16 kHz mono (LINK-78) | 0x82 iso IN, 0x03 iso OUT, 34 B |
| 4-5 (IAD) | CDC-ACM serial port, the CAT port (LINK-79) | 0x85 interrupt IN 16 B (never armed); 0x84 bulk IN, 0x04 bulk OUT, 64 B |

**Packet memory**: 280 bytes of descriptors need 624 bytes of buffers, past the 512 the block has by default. CRM_MISC1
bit 24 (USBBUFS, Artery's `misc1_bit.usbbufs` / `usb_usbbufs_enable`) moves it to its own window at 0x40007800, 768
bytes with both CANs on, 1024 with one, 1280 with none (the RM-08 runs no CAN; the map stays inside 768). Map
(`at32_usbd::regs::full`): table 6 x 8 at 0x000; EP0 OUT 0x040, IN 0x080; EP1 IN 0x0C0, OUT 0x100 (64 each); EP2 IN
0x140 / 0x168, EP3 OUT 0x190 / 0x1B8 (40 each, double-buffered); EP4 IN 0x1E0, OUT 0x220 (64 each); EP5 IN 0x260 (16);
end 0x270. Stock's app and bootloader use USBBUFS 0, so the firmware sets it only before its block's clock comes on
and every way out (`at32::leave`: the bootloader jump, the power-off, the fault path) stops both iso streams, resets
and powers the block down, holds D+ low, stops its clock, then clears USBBUFS, and only then jumps. The stock identity
(the reader, the restorer, the explore image) never sets it and keeps stock's 512-byte map.

**The remote head's mic into the transmitter** (LINK-13.2, Dec 10, 2026): the sound card's OUT stream (interface 3,
alternate 1, EP 0x03, 16 kHz mono s16le) plays into the transmitter, through DAC1 and PC12 into the BK4829's mic
input, only while the link's remote PTT (`KEY` 0x30, PTT ON, LINK-20) from the USB session holds the transmitter
keyed. Audio never keys anything. What the head should do: open alternate 1 (and start sending) when it sends `KEY`
PTT ON, or before; samples that arrive before the transmitter is keyed are dropped, and the radio plays silence until
8 ms (128 samples) have queued after the key-up, so speech starts about 8 ms after the first samples that land.
Keep sending through the key-up (`ALIVE` as usual); `OFF` ends it, and samples after are dropped. Level: the
stream's full scale (32767) becomes a DAC peak of 4000, every sample clamped there (to confirm on the bench by
deviation): normalise speech to peaks near full scale, with no clipping of its own. An underrun plays silence until
8 ms have queued again; a host clock off by up to ~0.8 % is taken up by a sample dropped or repeated now and then. With
the OUT stream at alternate 0 a remote key-up uses the radio's own mic, as before.

**The speaker off** (LINK-82, `SPEAKER` 0x3A, the USB session only; 0x39 is upstream ACARS since 0.9.15): no payload reads it, `01` turns the speaker
off, `00` on; the answer is the state (1 off). Only the amp's mute (PE1) moves: the sound card's receive stream, the
decoders and Bluetooth audio go on. `STATE`'s radio flags carry it (bit 7, 128; 16 and 32 are slot C's holder since 0.9.12, 64 ACARS mode since 0.9.15). Never saved; on again at power-on, and
when the USB session ends (a `HELLO`, or no frame for 10 s).

**CAT** (LINK-81, `ferrite_core::cat`): a Kenwood TS-2000 subset on the serial port: `ID` (019), `PS`, `AI0`, `FA`/`FB`
(slot A/B frequency, 11 digits Hz; a set takes the slot to its VFO as the keypad would), `FR`/`FT` (0 A, 1 B: the
active slot; `FT` only as `FR`), `MD` (4 FM, 5 AM; NFM/WFM read as 4, NAM as 5), `IF` (38 bytes), `SM0` (0-30, S9 =
15), `SQ0` (read). `TX`, `KY` and anything else answer `?;`: the RM-08 never transmits. No rate: any line coding is
taken. With hamlib:

    rigctl -m 2014 -r /dev/ttyACM0 f            # frequency of the current VFO
    rigctl -m 2014 -r /dev/ttyACM0 F 145500000  # set it
    rigctl -m 2014 -r /dev/ttyACM0 m            # mode
    rigctld -m 2014 -r /dev/ttyACM0 &           # for WSJT-X / fldigi / Gpredict (rig "Hamlib NET rigctl")

macOS: `/dev/cu.usbmodem*`; Windows 10+: the COM port the device manager lists (usbser.sys, no driver).

**The screen mirror** (LINK-80, in place of the link's text readback and the Live View on the RM-08): after the
handshake the host sends 's' (0x73) reports: `arg` 1 starts it (the radio draws everything again), 2 keeps it on
(starts it only if it had stopped), 0 stops it; no reply. The radio sends 's' reports (`arg` counting from 0 at each
start) whenever no console bytes wait: the panel's windows and pixel runs, coded with a 64-colour cache
(`at32_usbd::screen`; the op table is in `tools/rm08_screen.py`'s docstring). A viewer reads from the first
`C2 'S' 'Y' 'N'`. A start sends the whole screen even while the radio's own screen is dark (Dec 9, 2026: it sent only
the SYNC then). The radio never waits for the link inside a draw: what doesn't fit its 2 KB ring, and a start's whole
screen, go again a strip of rows at a time (each strip begins with a SYNC, which empties the colour cache and leaves
the picture as it is), so a big change reaches the viewer at the link's pace (about 28 KB/s) without holding the
radio (Dec 9, 2026: waiting there, with the sound card streaming, reset the radio). A host that stops reading
turns it off after a second with nothing sent; its next 's' (the keep-alive) starts it again. An 's' report with
`arg` 0x00E3 and no data is not a screen report but stock's refusal (an 's' before the handshake, or an unknown
`arg`): a screen report always carries data (bug 3 of Dec 9: an earlier build refused every 's' so, and a viewer
that took the refusal for report 227 and asked again at once ping-ponged with it). `python3 tools/rm08_screen.py` shows it (`--png FILE` for one shot).
The link's `UI` what 0 and 3 are refused, `SUBSCRIBE`'s answer leaves out the UI bit, and the terminal's `ui` says
so; `ui keys`, `ui status` and `ui radio` stay.

**What Ferrite Console must change for the RM-08's Live View** (its Live View draws from the text readback, which
the RM-08 no longer builds; nothing changes for the RT-950):

1. `core/src/usbhid.rs` `Pipe::read`: a report with `cmd == b's'` becomes a new `Got::Screen { data, seq }` (today it
   falls through to `Got::Status`); a request builder for `encode(b's', arg, &[], 0xFF)`.
2. A decoder for the stream (a port of `Decoder` in `tools/rm08_screen.py`, ~80 lines; the test vector is
   `screen.rs`'s `shared_vector`), drawing into a 320x240 RGB565 buffer and reporting dirty rectangles.
3. `src/lib/components/PixelScreen.svelte` is already the slot for it: a `screen.ts` source that hands the decoder's
   dirty rectangles to `draw`, and `LiveView.svelte` showing `PixelScreen` instead of `ReadbackScreen` when the radio
   is an RM-08 on USB.
4. On opening the Live View: 's' arg 1; every second while open: arg 2; on closing: arg 0. On a gap in the reports'
   `arg` (other than a restart at 0): arg 1 again. Don't ask `SUBSCRIBE` for the UI bit on the RM-08 (its answer's
   mask leaves it out) and don't send `UI` what 0 or 3 (refused); what 2 (`ui status`) and 4 (`ui radio`) still work.

## The reader image over USB (dump-mcu, dump-spi)

`tools/mkbinx.sh reader` (or `just image reader rm08`) builds `reader/` with `radio-rm08` and packs
`target/ferrite-rm08-reader.binX`: the RT-950's backup image with its cable on this console pipe
(`reader/src/rm08.rs`) instead of UART4, which it never starts (the mic's line). About 48 KB, so it ends near
0x08010240, far below the stock app's end (0x0806E378): installing it rewrites only app bytes we already have
(`RM08_V0.14_decoded.bin`), if the bootloader erases only what it writes (unknown: see below). `tools/reader_check.py`
checks every build: no flash-controller address or key, no store to MCU flash or option bytes, no UART started
and no UART driver code, SPI2 written only by the bus's flash transfer (w25q has no write code), stock's jump once.
Its console polls the block (no interrupt), answers 'U' as Ferrite does (so `enter-bootloader --yes` works from it),
and takes the knob held for a second as the power switch.

- `rm08.py dump-mcu rm08-mcu.bin`: `mdump` over 0x08000000 up to the size `sys` reports (1 MB on the AT32F403A,
  bootloader included), in 64 KB pieces, each read twice and kept only when both reads agree (each line's byte sum
  checked too, and every report's sequence number). About 90 s a pass.
- `rm08.py dump-spi rm08-spi.bin`: the chip's size from `flash`'s JEDEC ID (16 MB at most), `fdumpz` in 1 MB pieces
  (every frame CRC-32 checked, broken frames NAKed and sent again, the end frame's CRC over the piece), then the
  radio's own `flashcrc` over the whole chip must equal the file's. `--passes 2` reads each piece twice as well;
  `--raw` uses plain `fdump`. Erased areas cost almost nothing; a full 4 MB of data takes about 2.5 minutes.
- Both write OUT.part as they go and only rename it to OUT (with OUT.json: sizes, SHA-256, CRC-32, the `sys` or
  `flash` line) when everything checked. Stopped part way (cable, timeout, reads that won't agree), the same
  command again goes on from the last whole piece in OUT.part; `--fresh` starts over.
- `rm08.py --fake reader dump-mcu x.bin` runs either against a simulated reader (the tests').
- Both into one file: `rm08.py dump-spi rm08.fbin` then `rm08.py dump-mcu rm08.fbin` (either order; each keeps the
  other's part). The `.fbin` is Ferrite Console's RM-08 backup: a zip with `manifest.json` (format `ferrite-backup`,
  version 1, `radio` `rm08`, the radio's ID as About shows it, the chip, each part's size and SHA-256), `spi.bin` and
  `mcu.bin`. `restore`, `install --backup` and `stock-image` take it (restore refuses a radio whose ID isn't the
  backup's, BACKUP-7.4); the older two files (`rm08-spi.bin`, `rm08-mcu.bin`, each with its `.json`) still work.

## Install from the update file, and the way back (install, restore, erase-ferrite)

- `rm08.py install FILE.ffw --backup rm08-spi.bin` checks the combined update file (`tools/ffw.py`, format
  `ferrite-update-2`, manual UPD-32 - UPD-36) and the whole-chip backup, then prints the plan; `--yes` with the radio in
  its bootloader sends the file's RM-08 image, waits for Ferrite on USB (switch the radio off and on: the bootloader
  doesn't start it), writes the RM-08's SPI parts over the link (`DATA_WRITE`, LINK-60), reads each back and stamps
  the layout. The stamp's restart switches the RM-08 off. `--parts-only` writes the parts to a running Ferrite;
  `--language CODE` adds that language pack.
- The restorer image (`tools/mkbinx.sh restorer` -> `ferrite-rm08-restorer.binX`, checked by `tools/restorer_check.py`)
  answers the CPS handshake as Ferrite does (`FERRITE`) and then only `STOCK_RESTORE` link frames on the console pipe
  (BACKUP-13's requests; anything else `busy`). `rm08.py restore rm08-spi.bin --yes` writes the backup back into
  `layout::WRITABLE` sector by sector where it differs (`tools/restorer.py`), `erase-ferrite --yes` erases Ferrite's
  own data for a clean install; both end with `FINISH`, on which the restorer jumps into the bootloader (no reset).
  Then `rm08.py flash rm08-stock-with-icons.binX --yes` (from `stock-image`).
- Ferrite itself refuses `STOCK_RESTORE` on the RM-08 (`model::LINK_STOCK_RESTORE`).

## The USB block and its clock (V0.14 code)

**Register-compatible with the STM32F103's USB device**, as assumed: stock is built on ST's usb_lib.

- IRQ 20 (USB_LP / CAN1_RX0, 0x08026308 → 0x08026248) is the whole USB interrupt routine: ISTR 0x40005C44; RESET,
  ERR, WKUP cleared by writing 0xFBFF, 0xDFFF, 0xEFFF. IRQ 19 (USB_HP) is an empty handler. IRQ 42 (USB wake-up)
  clears EXINT line 18. IRQ 72 is the **ACC** (0x40015800): it only clears its flags.
- Power-on (0x0801CC90): CNTR = FRES, CNTR = 0, ISTR = 0, mask 0x1C00, later 0xBF00 (CTR, ERR, WKUP, SUSP, RESET,
  SOF, ESOF).
- Bus reset (0x0800D880): BTABLE 0; EP0 control, RX at 0x18, TX at 0x58, 64 bytes; EP1 interrupt, TX 0x100,
  RX 0x180, 64 bytes. `at32-usbd` uses the same layout.
- Endpoint registers changed by the toggle-on-write rules (EP0 handler 0x0800AD9E: STAT_RX by XOR 0x1000 / 0x2000,
  STAT_TX by 0x10 / 0x20, CTR bits written 1).
- Packet memory at 0x40006000 (RAM pointer 0x20000EE8), **16 bits in each 32-bit word**: buffer address `a` at
  0x40006000 + 2a (0x080236E8).
- No write to 0x40005C60 (Artery's extra configuration register) anywhere in the image.

**The clock: stock uses the PLL, not HICK + ACC.** `usb_clock48m_select` (0x08023604) is called with 1 (0x08009C6C):
USBDIV from `SystemCoreClock` (120 MHz in `.data`) → /2.5 (CRM_CFG 0x0080_0000). The PLL is the 8 MHz crystal
x 15 (0x08023548: HEXTEN, up to 0x3000 polls for HEXTSTBL, CFG 0x8035_0000), so **stock's USB only works if the
crystal runs**; CPS working on real radios is strong (indirect) evidence that HEXT is present. The HICK 48 MHz +
ACC branch (0x08023680: ACC clock, C1 7990 / C2 8000 / C3 8010, CALON | ENTRIM, CRM_MISC1 bit 25, CRM_MISC2 bit 8,
USB clock on) exists in the image but **V0.14 never takes it**. (This corrects pinmap.md's USB row, which says HICK
+ ACC.)

`at32-usbd::at32` offers both: `clock_pll(USBDIV_120MHZ)` (stock's, for an image on stock's 120 MHz tree) and
`clock_hick48_acc()` (no crystal, core clock untouched: for the explore image, which stays on HICK 8 MHz).

## What is confirmed, read, or guessed

| Fact | Status |
| --- | --- |
| VID/PID, descriptors, report ID 0xF0, 63 + 1 bytes each way, EP1 IN/OUT interrupt 2 ms | V0.14 (byte for byte) |
| Report layout, CRC-16/XMODEM, reply = cmd echo + status in `[4]` | V0.14 (app); flasher (requests) |
| Handshake `PROGRAMC8000U`, 0x02 → version, 'F' → 32 bytes, 'R' → 32 bytes of SPI flash or RAM, 'E', 'U' | V0.14 |
| 'R' request carries the address in `arg`, no data | V0.14 (handler reads `[3]`, `[4]`); CPS not re-checked |
| Bootloader commands, packet size 56, count, finish, error codes, timing | flasher |
| Bootloader reply layout (status in `[4]`) | **guess** (app and RT-950 analogy) |
| What the bootloader does on handshake / count (erase? SPI flash?) | **unknown** (FINDINGS open question 1) |
| USB block = STM32F103 USB, 2 x 16-bit packet memory | V0.14 |
| Stock's USB clock: PLL 120 MHz / 2.5; HEXT 8 MHz crystal | V0.14 (the crystal itself: inferred) |
| HICK 48 MHz + ACC works for USB on this board | **unverified** (code path exists, unused by stock) |

## Bench order

Nothing has been sent to a radio. In order, stopping at the first surprise:

1. **Probe, passive**: `rm08.py probe --no-handshake` with the stock app running. Expect one 2E3C:5745 device,
   strings "USBHID " / "Custm HID" (sic) / 12 hex digits, report 0xF0 63 bytes each way (Linux reads the descriptor from
   sysfs without talking to the radio).
2. **Probe**: `rm08.py probe`. Expect "stock app: version 'Ver0.14SVer1.00'". The radio briefly enters and leaves
   CPS mode.
3. **Backup with stock**: `rm08.py backup rm08-<serial>-spi0000.bin`, twice; the two SHA-256 must agree. Keep both
   files and the `.json`. This is the settings (and probably calibration) area: before anything else touches the
   radio.
4. **Bootloader entry**: `rm08.py enter-bootloader --yes`, then `rm08.py probe` (expect "no CPS answer"). Power-cycle
   and probe again (expect the stock app). Also try Radtel's flasher with the stock V0.14 `.binX` once, to prove the
   round trip, and note the boot picture (FINDINGS: updates may wipe it).
5. **Flash the reader and dump both flashes** (before anything else is installed): `just image reader rm08`,
   `rm08.py enter-bootloader --yes`, `rm08.py flash target/ferrite-rm08-reader.binX` (read the plan), the same with
   `--yes`; power-cycle if the reader doesn't come up by itself. `rm08.py console --lines sys flash` (expect
   "Ferrite reader", "flash 1024 KB" and the chip's ID), then `rm08.py dump-mcu rm08-<serial>-mcu.bin` and
   `rm08.py dump-spi rm08-<serial>-spi.bin`. Bytes 0x08004000 up should equal `RM08_V0.14_decoded.bin` except where
   the reader itself now is; that also shows whether the bootloader erased more than it wrote.
6. **Flash the explore image**: `rm08.py pack`, then `enter-bootloader --yes`, `flash explore.binX` (read the plan),
   `flash explore.binX --yes`. Recovery is Radtel's flasher and V0.14.
7. Ferrite (`just image receive rm08`): `rm08.py probe` should say "Ferrite image FERRITE", then
   `rm08.py link-hello` ("radio: RM-08 (model byte 2)"), `rm08.py console '\r'` (the terminal opens), and
   `enter-bootloader --yes` (the device leaves and the bootloader's comes; power-cycle to return).

## Unverified until a radio is on the bench

- The bootloader's reply layout and descriptors; whether it accepts our stop-and-wait pace.
- HICK 48 MHz to USB with HICK_TO_SCLK clear leaving SCLK at 8 MHz (CRM_MISC1 bit 25 HICKDIV, CRM_MISC2 (0x54)
  bit 8 HICK_TO_USB; from Artery's library as stock carries it). And the ACC keeping HICK inside USB's tolerance
  (C1-C3 7990/8000/8010 as stock's dormant branch).
- USB with APB1 at 8 MHz (the explore image's HICK clock; Ferrite's clock switches pass through 8 MHz for about
  0.7 ms with interrupts off, and Low Power Mode runs APB1 at 24 MHz); the STM32F1 asks for at least 8 MHz on APB1
  when USB is used, so this is at the edge: if enumeration is flaky, run the PLL from HICK (48 MHz) instead.
- HICK kept on by Ferrite (its clock set-up turns it off, PWR-23; `clock_hick48_acc` turns it back on and waits for
  HICKSTBL, CRM_CTRL bits 0-1) and HICKDIV (MISC1 bit 25) harmless while SCLK runs from the PLL.
- The disconnect (`at32::disconnect`): CNTR FRES | PDWN, PA12 driven low as a GPIO, CRM_APB1RST bit 23 pulsed,
  APB1EN bit 23 cleared. Whether the host sees the device leave at once, and that D+ low against the pull-up is fine
  for as long as a stopped radio stays stopped.
- 'U' through a reset: that the bootloader stays in its update mode when started this way (stock jumps without a
  reset, with its PLL and USB running and no watchdog); whether the host sees the 50 ms disconnect before it.
- The D+ pull-up: stock never writes the AT32's USB configuration register (0x40005C60), so the pull-up is assumed
  to come on with the block as stock's does; PA12 is pulsed low for a host-visible disconnect first.
- USBBUFS (CRM_MISC1 bit 24) and the packet memory at 0x40007800 (from Artery's library; not yet seen working on
  this chip): enumeration of the 280-byte configuration, the CDC port and the sound card together; that Radtel's
  flasher and CPS still find the HID interface of the bigger composite (they open 2E3C:5745 by VID/PID: on Windows
  the HID interface is then `&MI_00`); that the bootloader after a 'U' enumerates with USBBUFS clear.
- Windows binding usbser.sys to interfaces 4-5 with no INF (class 02/02, IAD) and keeping the audio and HID ones.
- Windows HidLibrary writes via WriteFile (interrupt OUT); SET_REPORT through EP0 is handled too, untested.
