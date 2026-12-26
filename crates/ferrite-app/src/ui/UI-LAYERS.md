# UI layers

An image is built with exactly one of three UIs. The drawing differs per UI; the keys, the state and the logic are
the same code for all of them. Everything one UI draws is in its own folder, so a radio's UI can be audited in one
place.

## The folder map

```
crates/ferrite-app/src/
  screens/<screen>.rs            a screen's shared code: state, keys, hints, the helpers other screens call
  screens/<screen>/mod.rs        the same, where the shared code has submodules of its own (home: its place tests)
  ui/UI-LAYERS.md                this file
  ui/rt950/<screen>.rs           the RT-950 Pro's drawing of <screen> (every split screen has one: the last fallback)
  ui/rt950/<screen>_tests.rs     the RT-950's own tests of it (crate::tests's harness)
  ui/rt950/<screen>_cov.rs       the same on screens::cov's harness
  ui/rm08/<screen>.rs            the RM-08's drawing of <screen>
  ui/rm08/<screen>/*.rs          its submodules (home/land.rs: the landscape rows; home/drive.rs: the drive view)
  ui/rm08/<screen>_tests.rs, <screen>_cov.rs
  ui/rm08/z_*.rs                 the RM-08's own modules: z_bluetooth.rs (MENU 0 3 9), z_drive.rs (0 7 3 5's row),
                                 z_link_bt.rs (the Bluetooth device pages)
  ui/rm08/land.rs                the landscape list helpers its drawing shares (built for the RM-08 only)
  ui/<ui>/geometry.rs            each UI's numbers for screens that differ only in numbers (a module per screen)
  ui/rt950xl/<screen>.rs         Ferrite XL's drawing of <screen>
  ui/rt950xl/<screen>_tests.rs, <screen>_cov.rs
crates/ferrite-ui/src/fonts.rs   each UI's name, text roles, bar heights and per-UI metrics (one `pick` block each)
crates/ferrite-app/build.rs      FALLBACK; which file builds each screen's `layout`; the text pack's reading order
sim/golden/, sim/golden/rm08/, sim/golden/rt950xl/   each UI's screen goldens
```

Every screen is split: no shared screen file asks `LARGE`, `w::SHORT` or `W > H` any more (only `zones_tests.rs`, a
test file, still branches on the screen's shape). Split by drawing: home, xb (crossband), sat, setup, transmit, groups, help, save, alert, pin, smartbeacon, scanlists, samecodes, entry, text, opts, confirm, shortcut, info, keytest, squelch, advanced, log, aprs, edit, browse, scope, msgs, sstv, quick, chedit, hf, lowpower, tones, probe, scan, gps, acars, msgcard, shared (its message page); partly (layout functions and numbers) lists, zones; by numbers alone (`geometry.rs`): permit, forms, qmenu, table, layouts, status, map. The other screens are still one file in `screens/`, their RM-08
drawing inline (`LARGE`, `SHORT`, `W > H`), until they are split. The landscape screen's list helpers are `ui/rm08/land.rs` (the module `screens::land`,
built for the RM-08 only, `cfg(ui = "rm08")`), and the RM-08's
Bluetooth device pages `ui/rm08/z_link_bt.rs` (link's `bt` module).

| UI | Feature | Screen | Text | Goldens | Tests |
|---|---|---|---|---|---|
| `rt950` (default) | `ui-rt950`, or none | 240×320 portrait | 12/14/15 px | `sim/golden/` | `just test` |
| `rm08` | `ui-rm08` (on with `radio-rm08`) | 320×240 landscape | 16/18/20 px | `sim/golden/rm08/` | `just test rm08` |
| `rt950xl` (Ferrite XL) | `ui-rt950xl` | 240×320 portrait | 16/18/20 px | `sim/golden/rt950xl/` | `just test rt950xl` |

## How a UI is chosen

- **The feature.** `ferrite-ui` has one `ui-*` feature per UI, and it is the only switch: `radio-rm08` turns on
  `ui-rm08`; the simulator and the firmware have `ui-rt950xl` for Ferrite XL. Two at once is a compile error, and so
  is `radio-rm08` without `ui-rm08`. ferrite-ui's `build.rs` publishes the UI (`links` metadata, `cargo:ui=`), and
  ferrite-app's `build.rs` reads it (`DEP_FERRITE_UI_UI`), so ferrite-app follows whoever turned the feature on
  (the reader and restorer images reach it through `ferrite-store`). ferrite-app's `build.rs` also sets
  `cfg(ui = "...")`, which only `screens/mod.rs` may use.
- **The text roles and bars.** `ferrite_ui::fonts` has one `mod pick` per UI: its name (`fonts::UI`), its fonts for
  the roles (`BODY`, `BODY_B`, `MENU`, `TITLE`), the bars' heights and the few per-UI metrics shared code needs
  (`TAG_EXTRA`). Where a screen's RM-08 difference is only a constant or a width, it goes here, not in a per-UI file.
- **A screen's numbers.** Where a screen's drawing differs per UI only in numbers, they go in `ui/<ui>/geometry.rs`, a
  module per screen with the same names in every UI's file (`geometry::permit::ROW_Y`), picked like the layouts
  (FALLBACK), and the drawing stays in the shared code. Fewer files than a layout, and nothing in the shared code
  asks which UI it is.
- **The screen size.** `ferrite_ui::panel::{W, H}`, from `ferrite_core::model::MODEL`. Shared code never writes 240
  or 320; a UI's drawing may.
- **Each screen's drawing.** For every `ui/rt950/<screen>.rs`, `build.rs` writes the `mod layout;` line that builds
  this UI's `ui/<ui>/<screen>.rs`, or its fallback's. The screen's shared code reads it with `layout!("<screen>")`.

## Fallbacks

`build.rs` holds the one table (`FALLBACK`): which UIs a UI's screens fall back to, in order, where it has no file
for a screen.

```rust
const FALLBACK: &[(&str, &[&str])] = &[("rt950", &[]), ("rm08", &["rt950"]), ("rt950xl", &["rt950"])];
```

Ferrite XL falls back to the RT-950's files only (Alex, Dec 13, 2026): it is the RT-950 Pro's portrait screen, and
the RM-08's files are landscape layouts. Where XL's 16 px text doesn't fit an RT-950 layout it cuts off (the clip
check says where) until XL has its own file for that screen; home is the first. The RM-08's landscape-only code
(`ui/rm08/land.rs`, the drive view, the Bluetooth pages) builds on the RM-08 alone.

## The per-screen contract

- **The layout module** is `layout_<screen>` (crate-visible, so a UI's own tests reach it as
  `crate::screens::<screen>::layout_<screen>::...`), aliased privately as `layout` in its screen: a glob import of one
  screen into another (`use super::lists::*`) then brings no second `layout`.
- **A UI's drawing** (`ui/<ui>/<screen>.rs`) starts with `use crate::screens::<screen>::*;`, so it sees the shared
  code without listing imports. It provides exactly the items the shared code lists in its contract comment next to
  `layout!`. Every screen's includes its drawing (`render`, or the parts it draws); some add named consts or fns the
  logic needs.
- **Shared code** never names a radio or UI, never tests `LARGE` or `W > H`, and never writes a literal screen size.
  Helpers other screens call stay there and never depend on the layout. A per-UI number such a helper needs goes in
  `ferrite_ui::fonts`'s `pick` (as `TAG_EXTRA` did for `home::head_right_w`).
- **Tests.** A UI's test files are built only in that UI, never as a fallback, as `ui::<screen>` under their
  harness. A test of one UI's drawing goes there whole. A shared test whose setup is the same everywhere but whose
  pixel checks differ calls a probe every UI's test file provides (`ui::home::receiving_drawn(&fb)`,
  `ui::home::hint_area(layout)`), or asks the screen's contract (home's `slot_rect`). Never another UI's items, and
  never `W > H`: what a build has is asked of its features (`cfg!(feature = "drive-view")`).
- **Texts.** `build.rs` numbers the text pack's texts in reading order, and reads a UI's files right after their
  screen's shared code (`ui/rm08/z_*` last, as the RM-08's own texts), so moving drawing into `ui/` renumbers
  nothing. A text kept in shared code stays where it was; one moved into a UI's file moves to after its screen's
  shared texts (a renumbering: record it as an RT-950 delta, or leave the text in shared code).
- **Rules** (ferrite-checks): `ui_cfg_stays_in_its_places` (`feature = "ui-` only in `fonts.rs`, `cfg(ui = ...)`
  only in `screens/mod.rs`, where it builds `land.rs` for the RM-08 only); `split_screens_share_no_screen_size` (no 240, 320, `LARGE`, `SHORT` or `W > H` in a split
  screen's shared code); `ui_folders_are_the_uis` (`src/ui/` holds the three UIs' folders and this file); the RT-950's
  folder may name the 12 px fonts.

Home (`screens/home/mod.rs`): `render(app, band, cx)` after the shared page change, `uncover(app, lcd, rect)`,
`hint_strip(app, lcd, cx)` (asked before the hints are drawn: the RM-08 draws C's strip there), and for tests
`slot_rect(s, active)`. Probes: `receiving_drawn`, `hint_area`, `off_slot_drawn`, `muted_rx_drawn`, `a_border_px`
(`home_tests.rs`), `meter_at` (`home_cov.rs`).

Crossband (`screens/xb.rs`): `render_start(s, app, lcd, batt)`, `render_running(app, lcd, live, slots)` (`slots`: the slots' live state, for the one-way side's S-meter, XB-21).

Satellites (`screens/sat.rs`): `list`, `pass_page`, `point`, `opts_page`, `picker`, and `ROWS` (the list's rows on a
page, which the readback's top row needs).

Setup (`screens/setup.rs`): `render(setup, app, lcd, cx)` (a page; `View::render`'s body, moved) and
`render_extend_tx(app, lcd)`.

Transmit (`screens/transmit.rs`): `render_transmit`, `render_refused`, `render_emergency` (the three screens'
render bodies), `NOT_SENT_HEADS` (how many heads `not_sent` tries: one more, "Not sent" alone, in 16 px).

Groups (`screens/groups.rs`): `draw(group, app, lcd, cx)` (a group's rows and help, after the shared page change).

Shared (`screens/shared.rs`, the helpers every screen calls): `message(lcd, head, line, text, c)`, a message page's
drawing (`App::message` keeps the region check). The RM-08's centres the page on its short screen and ends a long
text at its last whole line (`screens::land::wrap_prefix`, the RM-08's alone).

Help (`screens/help.rs`): `rows(lcd, head, rows, h)`, `manual(lcd)`, and for tests `QR_AT`, `ACTION_X`,
`ACTION_W`. The key cards (`CARD_HOME`, `CARD_SIDE`, `CARD_HOLDS`) stay in shared code, picked by radio
(`by_radio!`), not by UI: Ferrite XL draws with the RM-08's layout but is an RT-950 with the RT-950's keys.

## Splitting a screen

1. Take the drawing out of `screens/<screen>.rs`: upstream's into `ui/rt950/<screen>.rs` as it was, the RM-08's into
   `ui/rm08/<screen>.rs`, Ferrite XL's (if it needs its own) into `ui/rt950xl/<screen>.rs`. Prefer a `fonts` constant
   to a whole file where the difference is a number.
2. Add `layout!("<screen>")` to the shared code and list the contract in a comment beside it.
3. Move tests that check one UI's geometry into `ui/<ui>/<screen>_tests.rs`; make shared tests ask through the
   contract or a probe. Add the new files to the font-coverage tests' source lists.
4. Check the RT-950's code (below), run `just test` and `just test rm08`; the RM-08's goldens must not change, and
   the RT-950's are never re-blessed.

## Adding a UI

1. **Features.** `ui-<name> = []` in `crates/ferrite-ui/Cargo.toml`, its line in ferrite-ui's `build.rs`, and
   `ui-<name> = ["ferrite-ui/ui-<name>"]` in `sim/Cargo.toml` and `firmware/Cargo.toml`. Add it to the one-UI
   `compile_error!` in `fonts.rs`.
2. **Fonts and bars.** A `mod pick` block in `fonts.rs` with `UI = "<name>"`, the role fonts and the metrics.
3. **Fallback.** A line in `build.rs`'s `FALLBACK`, and `ui/<name>/` (empty until it has its own drawing; add it to
   `ui_folders_are_the_uis`).
4. **Tests and goldens.** A line in the justfile's `_radio_features` for `just test <name>`. The goldens go in
   `sim/golden/<name>/` by themselves (`fonts::UI`); write them with `FERRITE_BLESS=1 just golden <name>` once the
   screens pass the clip check.

## The clip check

The simulator's clip check (`ferrite-ui`'s `clipcheck`, host builds only) fails a test on text that doesn't fit:

- **cut:** a field's or widget's room. **lines:** `w::wrap` with lines left over. **region**, **screen:** past a banded
  region's edge or the screen's.
- **word:** a wrapped word longer than its line, split inside it ("transmissi ons").
- **hint:** a screen's drawing in the hint bar's rows, in a frame that drew the hint bar or a toast. The hint bar and
  toasts draw inside `w::hint_own()`, a zero-sized guard; the simulator marks each frame (`w::clip_frame()`).
- **wrap:** the app's own `screens::parts::wrap` with lines left over (noted through `w::clip_note`).

The overlap check (`ferrite-ui`'s `overlap`, the same feature) sees one thing drawn over another. After every render
that changed something the App draws its whole screen again from blank into a recording, and each primitive is painted
with every pixel's owner kept:

- **over**, **hidden:** a text's, an icon's or a line's ink partly or wholly under something drawn later.
- **nick:** a text's background over a part of a box or a bar (a text paints its font's whole line box: give
  `text4_rows` or `w::field` its own rows).
- **touch:** a text's ink against something else with no clear pixel between. **close:** two texts on one line with
  less than 2 px and no space between them, unless one widget draws both.
- **edge:** a box or a tag without an edge: its `banded` region ends inside it.
- **rows:** letters without their top or bottom rows. In 16 px a line needs 13 rows over its baseline (12 for capitals)
  and 3 under it.
- **left:** the panel isn't the screen drawn from blank: an earlier frame's pixels stayed. Compared after every key in the
  coverage tests (`screens/cov`'s `T::draw`) and in the simulator's monkey, sweep and repaint walks (`sim/tests/common`).

- **out:** something drawn wholly outside its `banded` region: it never shows (the RT-950's squelch bar, from 0.8.0 to
  0.9.18). **boxcut:** a badge, a chip or a tag whose first or last row something later took.

The same recording is measured for faults where nothing overlaps (`overlap/rules.rs`; the numbers are per font size):

- **short:** a text shown as the start of a longer one: cut by `w::fit`, or by a `Buf` too small for it. `w::fit_name` is
  the way to cut on purpose (names, message previews, a line's last parts): it ends at a word or a part, and fails
  only where a number, a call or a unit is cut, or four letters are left. The survey lists what it cut as **fitted**.
  `w::start_of` cuts without a check, for a caller that shows the rest itself (a scrolling name, a second line).
- **ended:** a help text with lines left over (`help_box`, notes; measure with `wrap_start`, which notes nothing, not
  `wrap_prefix`). **dropped:** a table's row, a chip or a hint's item the
  screen offers and doesn't draw. **hintword:** a hint's key drawn without its word (BACK and EXIT may go without), or a bar
  too long (`hints!` settles each set when it is built: `screens/hintplan.rs`). **unit:** a text wrapped between a
  number and its unit ("10.0" / "ms").
- **margin**, **marginv:** a text's ink too near the screen's edge. **tightx**, **tighty:** 1 px from a box or a bar.
  **near:** two calls' texts closer than a space. **row:** two texts side by side with baselines 1-2 px apart (2 px in the 12 px
  UI). **centrey**, **centrex:** the one text of a box 4 px or more off its middle.
- **words:** a key the RM-08 hasn't ("OK", "BACK", "PTT B") in a text on its screen.

Tried and left out: texts of neighbouring rows starting at nearly the same x, even row steps, and patches of a wrong
ground. Each named several hundred places that were as meant.

Deliberate overlaps say so at the call site: `w::over_screen()` for a box or tag meant to cover what is under it,
`w::overlap_ok()` for a drawing whose own parts overlap (what is outside the guard is still checked). Popups, toasts and
the quick menu cover without either. A test that writes over many screens for another reason turns it off
(`ferrite_ui::overlap::off()`). `FERRITE_OVERLAP_SURVEY=FILE` lists every finding of a run in FILE and fails none;
`FERRITE_OVERLAP_DUMP=DIR` keeps each **left** screen's two pictures (raw RGB565, the panel then the one from blank).
`screens/cov/crowded.rs` draws the screens at their fullest (long names, 23 cm, -123 dBm, every tag). The boot screen, its
self-test and its owner card are drawn step by step in `boot.rs` (`every_step_draws_clean`).

**The render walk** (`screens/cov/walk.rs`) looks for the states no test was written for. It starts from every
destination the app lists, presses and holds every key, turns the knob and keys PTT, and keeps each new state (about
1,850); each is drawn over a few of the "worlds": records and names at their longest, 23 cm and 1.25 m, signals from
-123 dBm to S9+60, empty and full lists, units, clocks, toasts and popups, tags and themes, every pair of them somewhere.
`every_value_of_every_setting` steps each setting through all its values. A failure prints the shortest keys and the
world's parts that matter. `every_screen_and_page_is_reached` reads `enum Screen` and each screen's own state from the
source and fails for one the walk doesn't draw: add the way there to `PLACES`. The same walk each run; for a longer one:
`FERRITE_WALK_EVERY=1` (every key drawn), `FERRITE_WALK_WORLDS=N` (worlds a state, 2), `FERRITE_WALK_STATES=N` (states a
screen, 40); `FERRITE_WALK_SHOTS=DIR` keeps a picture of each fault. `FERRITE_DRAWN=FILE` lists every state a run of the
suite draws. The simulator's monkey has `FERRITE_FUZZ_SCALE=N`.

Not seen: a wrong place or a wrong word that touches nothing, a cut that `w::fit` makes on purpose, and what only the
radio's own tasks draw.

`clip_frame`, `clip_note`, `hint_own`, `overlap_frame`, `over_screen` and `overlap_ok` are empty, inlined functions and a zero-sized type without the
`clipcheck` feature: nothing on the radio. Every kind fails the tests of all three
UIs (the RM-08's too since Dec 23, 2026); only **fitted**, what was shortened on purpose, is just listed. A screen that draws its own band at the
foot instead of the hint bar says where it starts with `w::hint_from(y)` (Low Power Mode).

The golden walk includes every setup page (`setup_pages_match_their_goldens`: the RM-08's 7, the RT-950's 8, the
owner card among them).

## The RT-950's cost: zero, except listed deltas

The rule: **every function of the RT-950 Pro's image has the same instructions** (branch offsets and literal-pool
addresses aside: the linker orders functions by symbol name, so moving a function into a layout module moves it in
the image), **and the image is no bigger**, except for the deltas listed below. A delta is allowed only when it buys
cleaner separation: a clearer contract, less duplication, a helper moved behind the layout boundary, or the
RT-950's drawing no longer having to stay upstream's code verbatim. Each one is recorded here with its commit, its
bytes and what it bought.

The check, per split (builds with a fixed build id, `FERRITE_COMMIT=cmp0000`):

1. Build both trees' RT-950 images (tx and receive) and keep the ELFs.
2. Compare each symbol's size (`llvm-nm -S`, with the layout module's path segment normalised away).
3. Compare the disassembly per function with addresses, immediates and data words stripped: only branch-target
   labels may differ.
4. The SPI parts (`target/parts/`, the text pack among them) are identical.

| Commit | Bytes (tx and receive images) | Functions | Separation bought |
|---|---|---|---|
| 811a4852 | +48 | `Home::render` +116, `home::render` (the layout's) −68 | home's page change (HOME-3.1) back in shared code once, not copied into every UI's `render` |
| save, alert, pin, permit, forms | 0 (images the same size) | none: every function's instructions the same; the text numbers in them change | the text pack renumbered (203 bytes of `text-en.bin` reordered, its size the same): save's drawing texts are now read after its shared code |

| smartbeacon, scanlists, samecodes, entry, text, opts, confirm, shortcut, qmenu, table | −96 | `Screen::render` −96 (one of these screens' upstream drawing, used as it is, inlines smaller than the rm08 branch's generalised version did) | the drawing split itself; the RT-950's code moves toward upstream's |

| info, keytest, squelch, advanced, log, aprs, layouts | +8 | `Log::render` +8 | the RT-950's log drawing is upstream's (`detail`, `long_page`, `note` together); with only `detail` moved it was +76 B, the helpers' inlining following them |

| edit, browse, scope, msgs | −36 | `Compose::render` −28, `Screen::render` −8 (upstream's drawing, used as it is) | the drawing split itself; edit's landscape list keys and hints became contract items (`list_key`, `hints_override`: no-ops inlined away on the RT-950) |

| zones, lists, sstv, quick, chedit | 0 (images no bigger) | none: renames (`GEO` into `geometry::lists`) | the drawing split itself |

| hf, lowpower, tones, probe | 0 (tx image +8 B alignment) | none: renames | the drawing split itself |

| scan, gps, acars, status, shared | −8 | `Acars::render` −8 (upstream's drawing) | the drawing split itself |

| the clip check's word and hint kinds, the RM-08's overflow fixes, "Push or MENU" | 0 (images the same size, SPI parts identical) | none: `hint_own`, `clip_note` and `clip_frame` compile to nothing; the RM-08's wordings are its own texts | the RM-08's screens checked for split words and text in the hint bar |

| merge rm08 (0.9.14 so far) | tx −8, receive −16 against rm08 (f365d7d3) | +12 B of functions against rm08: the merge's own moves (the message page, the station icon, `rx_border`, `ONE_LINE_AT_ROW_H`) are the same size; rm08's newer code compiled a little differently inside the layouts (`home::render` +12 where it was −68, `Acars::render` +20 where −8, `Compose::render` −48 where −28) | none: code generation, gone again after the next merge |

| merge rm08-merge-0914 (0.9.15) | tx −200, receive −192 against rm08-merge-0914 (eb99484c) | `Screen::render` −128; `home::render` −128 and `Home::render` +112 (811a4852's page change); `Compose::render` −48; `Log::render` +12; `Acars::render` +20; the crossband's drawing −26 (upstream's, without the RM-08's branches) | the drawing split itself |

| Ferrite XL's own drawing (Dec 16, 2026) | 0 (tx image 803,036 B before and after; SPI parts identical) | none: renames (closures renumbered, `value::render` and `squelch` moved into the layout); the seams are constants the RT-950 keeps its old values in | XL's screens drawn in its own files, the RT-950's untouched |

| the overlap check's kinds failing on the RT-950 too (Dec 23, 2026) | tx +2,456 against main 685deb93 (768,052 to 770,508 B), XL tx +6,352 (797,500 to 803,852 B) | `fit_name` (cuts at a word) and its callers; the squelch page's taller region; `field`'s ground in night red; text rows in setup, lists, chedit, xb, transmit | the faults those kinds found, fixed: this delta changes the drawing on purpose |

| the render walk's findings (Dec 23, 2026) | tx +1,120 (to 771,628 B), XL tx +1,272 (to 805,124 B); with the row above +3,576 and +7,624 against main | longer "gone" page keys, HF mode's strip under a popup, the status bar's order of marks, whole-or-nothing lines; the settings' help got shorter in the text pack | drawing changed on purpose |

| main with the map and #825's flash savings merged, then the hint bars and short names (Dec 23, 2026) | against main 26d29a2c (tx 759,780 B, XL tx 790,692 B): merged +3,608 and +6,552, then +2,984 and +3,664 (762,764 and 794,356 B) | XL's hint plan and word list left the image (each `hints!` set is worked out in a const, `screens/hintplan.rs`); `squeeze_name`'s names are a table read by one loop; `fit_name` smaller; fixed texts not measured (`w::fixed`) | no picture changed but the scope's info line in XL and an ACARS frequency on the RM-08 (a unit alone on its line) |

A split that moves a screen's texts into its UI files renumbers the pack once (texts are numbered in reading
order); that costs no bytes, and each such split is listed here.

Running total: **−186 B** of functions against rm08-merge-0914 (0.9.15), the images 200 B (tx) and 192 B (receive)
smaller; −84 B against 0.9.13 before the merges. The text pack renumbered by the splits marked above (its size the same).

## Ferrite XL today

Status (Dec 16, 2026, 0.9.15): every test passes in all three UIs (`just test rt950`, `just test rm08`, `just test
rt950xl`), the clip check finds nothing in XL, and XL has its goldens (`sim/golden/rt950xl/`, `just golden rt950xl`
with `FERRITE_BLESS=1`). Its image builds and passes the flash, stack, stall and register checks: `just image tx
rt950xl` -> `target/ferrite-xl-tx.btf` and `.ffw` (its parts built with it: the XL text pack). It is 34,016 B bigger
than the RT-950's tx image (837,052 B against 803,036). The RT-950's image is the same size with every function the
same (renames only) and its SPI parts identical: XL costs the RT-950 nothing.

How XL is drawn:

- **Its own files** (`ui/rt950xl/`): home (and `home/layouts.rs`, the single and activity layouts), quick, value,
  forms, transmit, setup, confirm, chedit, info, keytest, shared (the message page), gps, opts, sat, pin, edit, zones,
  groups, advanced, shortcut, scope, probe, entry, save, aprs, browse, log, lists, scanlists, samecodes, help, hf, xb,
  acars; and the RM-08's portrait-safe drawing copied and fitted for alert, lowpower, msgs, scan, squelch, sstv, text
  and tones (copies, not a fallback: FALLBACK stays `rt950xl -> rt950`). Shared helpers: `ui/rt950xl/xl.rs`
  (`screens::xl`: the slot line, word wrapping, the key/value row with its value under the label, the note box, a
  table that leaves out the rows that don't fit).
- **Numbers only** (`ui/rt950xl/geometry.rs`): permit, dtmf, coming, qgrid (two columns), qmenu, lists, table, zones, map,
  status (its rows wrap: `STYLE`), layouts, posentry.
- **Seams in shared code, folded away elsewhere**: layout constants the RT-950 and the RM-08 define with their old
  values (`layout::HIT_HELP`, `geometry::dtmf::MEM_HELP`, `geometry::posentry::HELP`, `geometry::table::ONE_LINE_H`,
  `layout::REGION_VIS`, `layout::OWN_ROW2` with XL's own two-line list row), and `ferrite_ui::fonts` constants that
  only XL sets: `POPUP_X`, `CLOCK_HALF`, `SBAR_GAP`, `SBAR_SQUEEZE` (the status bar drops the watch mark, then SPK,
  then the scan mark when its left half is full; on the right Bluetooth, then GPS, for DRY, LOW or the pass alarm),
  `TOAST_TALL` (a toast too long for the hint bar takes two lines over the content's bottom 20 rows; a popup's long
  value two lines), `KV_WORDS` (a two-line key/value value breaks only between words, else goes under its label),
  `NUM_X`, `ROW_GAP`. `boot.rs` puts "IF FOUND, PLEASE CONTACT" on two lines where the column is narrower.
- **The text pack.** A literal may carry an XL wording (`txt!("…", xl = "…")`, after any `rm08 =`); build.rs writes
  `text_en_xl.bin`, and XL's text.rs reads it. No new literal outside `ui/rt950xl/` copies of existing ones (a new
  one, or a `txt!` in a test, renumbers the RT-950's pack). Policy: a text too long for its line wraps whole rather
  than being reworded.
- **12 px kept** (`ferrite-checks` rules.rs, `XL_SMALL`): help (the key tables), sat, hf, xb and acars keep the
  RT-950's 12 px in their dense tables, and scope for the marker box's "dBm"; their boxes and cells are drawn at 12 px too (the shared 16 px ones didn't fit).
- **Tests.** Shared tests that measured RT-950 pixels read the UI's own numbers (`tests::ui::home::{STRIP_ROWS,
  COUNTDOWN_AT, PRIO_BESIDE_MUTED, PLACE_ON_ACTIVITY}`, `cov::ui::home::{meter_pitch, HEAD_DROPS_VFO}`,
  `layout_setup::RESPONSIBLE`, `layout_groups::REASON_ON_ROW`); the overdraw test has XL budgets (`BUDGET_XL`) where
  the 16 px rows write more.

Decisions for Alex (each the least invasive choice I could find; all reversible):

1. Toasts and popup values too long for one line take two lines, the toast over the content's bottom 20 rows (an
   exception to UI-RULES 7's one-line toast).
2. The status bar drops marks when full (watch, SPK, scan on the left; Bluetooth, GPS on the right) instead of cutting.
3. Left out where 240 px of 16 px text has no room: the channel editor's other-slot lines; a channel's place on the
   activity cards (HOME-19 "where it fits"); the compact card's last hit; the quick grid's help box (two columns);
   a greyed row's reason beside its name (the help says it when the row is picked); "APRS first" beside a muted APRS
   card's state (APRS-21: the state wins); a log row's time where its title needs the room (the detail has it); an
   APRS station page's last rows when its wrapped rows fill the page; scan's last hits beyond the newest two (OK's
   list has all); "Heard " before a heard tone, "VFO · " before a broadcast slot's programme type and "SCAN · "
   before a scan's band in a header; "Format: " before SMSGTE's format.
4. Moved: a menu value its row has no room for goes first in the help when the row is picked (as the More menu's);
   the region picker shows four rows (the RT-950's nine); the status page scrolls about ten rows of up to two lines;
   the tone picker's rows take two lines (label and kind, value under) with its note beside the picker; the SSTV
   picture is two thirds (as the RM-08's) so its three lines fit under it.
5. Reworded: Extend TX's warning uses the RM-08's shorter wording (the RT-950's doesn't fit the page at 16 px); three
   `xl =` wordings in setup and the calibration confirm. About with a changed calibration shows the licence in four
   lines so the Calibration and Transmit rows stay in sight.
6. The transmit screen shows RX only when it differs from TX; a satellite's key-up card goes on top, as HF mode's.
7. Cut on purpose (ends at a whole word or `w::fit`): the direct entry's tip under a note, the scan page's Position
   ("137 to 156 MH"), long list heads, a quick message's head.
