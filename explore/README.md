# rm08-explore

The first image for a real RM-08: a read-only test image with pages on the screen. It reads the pins, the mic
line, the ADC, the SPI flash, the chip IDs and the serial modules, and shows them. It changes nothing on the
radio. Plan: `~/Code/rm08/analysis/port-plan.md`, "The first image".

## Build

```sh
just explore         # target/rm08-explore.binX (what the flasher sends) and target/rm08-explore.bin (raw)
just explore-pages   # every page drawn on the PC with the image's own code: target/explore/*.png, plus its tests
```

`just explore` builds with `cargo fw-explore`, checks the image with `tools/explore_check.py`, and packs it with
`tools/binx.py pack`. The pack step pads the image with at least 1 KB of 0xFF, encodes it, and checks the round
trip. `tools/explore_check.py` needs the arm-none-eabi binutils.

The image loads at 0x08004000, after the RM-08's 16 KB bootloader, and carries the model tag `C8000       ` at
0x3E0 and 0x7E0. It uses the RM-08 board file (`firmware/src/board/rm08.rs`) and runs on the internal 8 MHz
clock (HICK). The crystal isn't started: its value isn't checked yet.

## Read only, and how that's checked

| Never | How |
| --- | --- |
| writes SPI flash | w25q built without `write` (a compile-time assert); the driver only gets `flash::Guard`, which never selects the chip for a command other than read (0x03), JEDEC ID (0x9F), unique ID (0x4B), status read (0x05) or wake (0xAB) |
| touches the MCU's flash or option bytes | no code for it; the check fails on any store there, or on the flash controller's address or unlock keys anywhere in the image |
| sends a byte on any port | the three ports (UART4 mic, USART3 GPS, USART1 Bluetooth) are turned on with the receiver only (CTRL1 = 0x2024, no TEN); their TX pins stay inputs. The check fails on a store to any of their data registers or a CTRL1 value with TEN set or that it can't follow |
| writes a BK4829 register | the chips page reads REG_00 only (a read is an address byte 0x80 out, 16 bits in; no write is needed) |
| transmits | RF paths, PE6 (TX enable) and PA5 (PA drive) stay as the board's safe state sets them; bk4829 is built without `tx` |
| powers the SI4732 | held in reset (PA6 low) |
| answers the mic | only stock's 3-byte reply after each good mic frame, UART4 alone, PC10 driven only while it goes out (`listen::mic_reply`; the user, Dec 7, 2026). The check allows a UART4 data store and CTRL1 = 0x2008 in that function only |

`tools/explore_check.py` follows each register's constant value through the disassembly and checks every store
whose address it can work out. It fails if it sees nothing: each UART's CTRL1 write, the SPI data register and
VTOR = 0x08004000 must be found. It also checks the vector table and the model tags. `tools/tests/test_explore_check.py`
assembles small programs that do each forbidden thing and makes sure the check catches them.

## Getting around

The key names in `keypad.md` come from stock's code and haven't been checked on a radio, so moving between pages
doesn't depend on them:

- **Next page:** turn the channel knob, or tap any front key (PC0-PC4). On the **Keys** page (the first) the keys
  and the knob are under test: only a tap of the power knob (PE0) goes on.
- **Previous page:** turn the knob the other way, or tap the power knob (PE0).
- A key counts only after it has been seen up once. The knob is still held from switching on, and a pin that is
  stuck low never fires anything.

## Getting out (every page, and after a fault)

- **Off: hold the power knob (PE0) for 2 s, then let go.** PC15 (the power hold) goes low, as stock does when it
  switches off. If the radio is still on 1.5 s after you let go, PC15 goes high again, and the About page says
  "PC15 low did not switch off". Write that down.
- **Bootloader: hold the key on PC1 (EXIT in stock's table) for 2 s.** This jumps to the stock bootloader with no
  reset and the two update keys reading as held (`firmware/src/board/rm08_boot.rs` `jump_into_bootloader`): the
  radio stays on and the update screen comes up (bench, Dec 7, 2026). Stock's own jump switches the RM-08 off.
- The footer shows both exits on every page, and counts down while you hold one ("OFF in 1.4 s: let go to cancel").
- **After a fault**, the screen turns red, shows the pc, and the same two holds work. Keys must be let go once first.
  The safe state is set, the red LED is on, and nothing else runs.
- If even that fails, take the radio off its power supply.

## Pages

| Page | Shows |
| --- | --- |
| Keys | every key as a cell: the six front keys, PTT PE2 / PE3, the channel knob each way, the mic's 21 keys and its knob's four codes; amber while held, green once pressed, a count of those pressed |
| Inputs | IDR of GPIOA-GPIOE as bits and hex; the six keys by pin with stock's name, up or DOWN (`*` = not armed yet); PTT PE2 / PE3; PC7 / PC8 (Bluetooth lines); encoder PB5 / PB4, count, bad transitions |
| Mic | UART4 receive at 9600 on PC11: byte, burst and frame counts; framing / overrun / noise errors; the last good frame decoded (`A5 type code sum`: down / up / long / repeat / knob, key by stock's wire table); the last five bursts in hex. A burst ends after 10 ms of silence, as stock's frame does |
| Analog | PA0 (VOX / mic level), PA1 (supply sense) raw and mV, the divider PA1 would have if the supply is 13.8 V now, PA2 (receive audio) with min / max over 1 s, the MCU's temperature and VREFINT (VDDA) |
| SPI flash | JEDEC ID, maker, size, status, unique ID; the CRC-32 of every 64 KB block as it is read (`-` = blank, all 0xFF), then the whole chip's CRC-32. More blocks on the "Flash CRCs" pages after About |
| Chips | BK4829 #0 (CS PE8) and #1 (CS PE15): REG_00 found as 0x4829 or not, and its value; SI4732 in reset; MCU IDCODE, flash size, clock, UID |
| Serial | GPS (USART3 RX PB11 9600, powered: PA8 low): counts and the last three lines. Bluetooth (USART1 RX PA10 115200): **off** until a front key other than PC1 is held for 1 s on this page (PB9 and PA3 high, as stock powers it). Nothing is ever sent to it. The same hold turns it off |
| About | version and build, what the image does and doesn't do, the exits, uptime, reset cause, armed keys, the power-off note |
| Flash CRCs n/m | the rest of the 64 KB block CRCs, 40 to a page |

## At the bench: what to write down

Take a photo of each page as you go. Each line fills an (L) or (?) row in `analysis/pinmap.md` or
`analysis/keypad.md`.

1. **Start-up:** the image comes up and stays on when you let go of the knob, so PC15 is the power hold. Note
   whether the screen is the right way round (MADCTL 0x60) and its colours (inversion on).
2. **Front keys** (Inputs): press each key once. Note which pin goes DOWN for each printed key: "-", EXIT, MENU,
   BAND, the channel knob's push, the power knob's push. Note anything that reads DOWN with no key pressed.
3. **Channel knob** (Inputs): one click each way. Note the count change per click (2 or 4) and which way is +.
   Note any "bad" counts.
4. **PTT** (Inputs): press each PTT on the mic or jack. Note which of E2 / E3 goes DOWN for jack pin 1 (PTT-A)
   and pin 3 (PTT-B). Note PC7 / PC8 too.
5. **Port bits** (Inputs): note any other pin that changes when you use a control (volume knob, mic plugged in or
   out, a cable in a jack).
6. **Mic** (measure the line on jack pin 6 with a meter first): press every mic key and turn its knob both ways,
   one step and fast. For each one, note the frames: type byte for press / release / hold, the code, and whether
   code 0x00 shows up (and on which key). Note the framing error count: if it climbs, the line isn't 9600 8N1.
   Note whether the mic repeats frames because nothing answers it. Unplug the mic and plug it in again, and note
   any frame it sends on its own.
7. **Analog:** note PA1 raw with the supply at two known voltages (for example 13.8 V and 12.0 V, measured with a
   meter); that gives the divider. Note PA0 while talking into the mic, PA2 min / max with and without a signal,
   and the temperature.
8. **SPI flash:** note the JEDEC ID, the size and the whole-chip CRC. Photograph all the CRC pages. Do the same
   again after a stock update, to see which blocks the bootloader touches (FINDINGS: the boot picture at
   0x090000-0x0B57FF).
9. **Chips:** note whether both BK4829s answer 0x4829, and which bit alignment each uses.
10. **Serial:** note whether GPS lines arrive at 9600 (no framing errors) and get a fix. Turn Bluetooth on and
    note what the module says by itself (nothing is sent to it), then turn it off.
11. **LEDs:** at start both LEDs are off (PC13 / PC14 low, active high assumed). If one is lit, the polarity is
    the other way. After a fault the red LED (PC13) is on.
12. **Exits:** hold the power knob 2 s and let go. Note whether the radio goes off (PC15) or the About page shows
    the note. Hold PC1 2 s. Note whether the bootloader stays in update mode (the HID flasher sees it) or starts
    the app again.
