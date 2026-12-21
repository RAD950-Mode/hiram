# Promo video claims and their sources

Every claim in the stories (Oct 25, 2026; refreshed for 0.9.17 on Dec 20, 2026 against the manual's rules; `foxhunt.story` Dec 20, 2026), with where it comes from, so a block can be cut or defended. Stock claims come from our own analysis of V0.27/V0.29. nicFW claims come only from nicFW's public wiki, as recorded in `docs/research/nicfw-feature-comparison.md` (Oct 7, 2026), never from anything about nicFW's firmware itself.

## preview.story

| Block | Claim | Source |
| --- | --- | --- |
| Intro | Free firmware, written from scratch | licence decision 228; the clean-room rules |
| Three slots | Three slots, each with its own frequency, mode, tones and power | manual ch 6, ch 9 |
| Band scope | Hold 1, live; the knob moves the marker; strongest named; OK tunes to it | ch 21 (SCOPE rules) |
| A channel on one page | MENU 8 opens every field of a channel on one screen | ch 10 |
| Crossband repeater | A to B and back; timeout; 30 minutes of activity | ch 19: XB-9, XB-16 |
| Messages | contacts, recent, heard and services as recipients; predictive text; acks and retries; stop or send again | ch 25 (APRS-6, APRS-13.1, APRS-13.2), decision 284; TEXT-12 |
| APRS on slot C | MENU 0 5 3; counts since power-on and in the last hour; the last station; C every other turn | APRS-13, APRS-17.2 (decision 282, option C), WATCH-17.2 (decision 279) |
| Event log | every decode and alert, newest first, kept through a restart; filter, open, Go; heard list back after a restart | INBOX-6, INBOX-6.1 (decision 281), INBOX-9, INBOX-10; APRS-4 (decision 282) |
| Shortwave and SSB | HF mode at MENU 0 3 3; AM on LW, MW and SW; USB, LSB and CW with the SSB patch imported from the owner's own stock firmware | ch 20a: HF-1, HF-3, HF-9, HF-17, HF-18, HF-20 (the patch is never shipped) |
| Ferrite Console | browser, cable or Bluetooth; channels, settings, APRS messages, heard list on a map; backup before install | Console README; decisions 218, 261, 285; Alex tried Console over Bluetooth on black Oct 24 |
| Outro | Free firmware, source public | licence memory; modest-tone rule |

## launch.story (overview, no keycaps)

The blocks it shares with preview.story have the same sources (its squelch block: SQL-12). Its own:

| Block | Claim | Source |
| --- | --- | --- |
| Satellites | passes predicted from position and orbits loaded from Console; track plot; Doppler both ways; pointing page; SSTV and APRS downlinks decoded during a pass | ch 28a: SAT-14, SAT-14.1, SAT-21; 0.9.17 release notes |
| More to hear | ACARS (on trial), POCSAG, SSTV, CW IDs, DTMF, SAME; each to the event log | ch 27b (ACARS, "on trial"), DEC-4, DEC-20, DEC-25, DEC-25.3, ch 27a, ch 23; INBOX-6 |
| Make it yours | five themes, the colour theme's colour; Ferrite XL (larger text) picked in Console | A-settings 0 7 1 1, 0 7 1 2 (ch 31); 0.9.16 release notes (Ferrite XL, early access) |
| Ferrite Console | adds satellites and updates to the old list | SAT-21; ch 30 |

## aprs.story

| Block | Claim | Source |
| --- | --- | --- |
| APRS on slot C | MENU 0 5 3; 2 m or 70 cm | APRS-15, APRS-29.3; 0.9.12 release notes (70 cm) |
| The APRS card | counts, rate, newest station with age, distance, bearing; unread messages; last beacon's digipeater; OK heard list, hold MENU the APRS list | APRS-17.2 – APRS-17.2.3, APRS-17.3.1, APRS-17.7 |
| Who's around | symbols as icons; distance, direction, path; station page fields; # waypoint | APRS-3, APRS-3.3, APRS-5.3, APRS-28; ch 25 "Station" |
| Beacons | timed (0 5 6 1) or smart with presets; hold V/M is Beacon now; Sent page is the APRS list's 3, last 20 with who repeated each | APRS-24, 0 5 6 6 (0.9.12 notes); APRS-17.8; APRS-53 |
| Telemetry | 0 5 6 4: battery, temperature, power in the comment of an ordinary report | APRS-54; the packet card from the firmware's own builder (unchanged format, `values_follow_the_comment`) |
| FX.25 | heard beside AX.25, sent with 16 check bytes by default (0 5 9 5); station page says FX.25 and bytes fixed | APRS-44; the screen |
| Messages | states new, pending, acked, retrying, failed; predictive text, quick messages, punctuation on 1 | APRS-6, APRS-13; TEXT-1 – TEXT-11 |
| A message to you | card on home, sender, distance and direction, whole text; waits for home; OK replies | APRS-6.6 (on main it follows Popups; its own setting 0 4 8 is APRS-6.7, not yet merged, so no menu number is claimed) |
| Traffic | the APRS list's 8; every packet heard lately, every kind | APRS-59, APRS-59.1 |
| And more | Mic-E status, digipeater, KISS over BT or cable, Hybrid mode, auto reply, query answers, satellite APRS | APRS-52, 0 5 7, ch 26, LINK-83 (0.9.17 notes), APRS-57, APRS-33, SAT-14.1 |
| Decoder cards | 411/394 off the air vs Dire Wolf 353/367; WA8LMF 1,011/1,007 vs 1,005/982; ~1.7 KB RAM | `docs/showcase/aprs-decoder.md` |

## pager.story

| Block | Claim | Source |
| --- | --- | --- |
| Pager on slot C | 0 5 3's fifth value; 512, 1200 or 2400 baud; the chip's own modem | DEC-20, DEC-4, DEC-23, DEC-23.2 |
| The pager card | header, count, newest page; empty, tone-only and repeated pages hidden and counted | DEC-20.1, DEC-4.2, DEC-4.3 |
| Read the pages | OK opens the pager list, OK again the pages; PTT on C never transmits | DEC-21, DEC-22 |
| In Messages too | pages among the messages | DEC-22 |
| Only your capcode | 0 4 2 4 filter, # clears; names for 16 capcodes in Console; Named only 0 4 2 6; 0 4 2 3 frequency, 0 4 2 5 speed | DEC-4, DEC-24, DEC-24.1, DEC-24.2 |

## keys.story

| Block | Claim | Source |
| --- | --- | --- |
| # help | holds first, then home keys, side keys and PTT, menu numbers, LEDs, manual | HOME-10, HELP-1, HELP-4; the screens |
| Hold * | quick menu: brightness, reverse, night red then daylight then back, GPS, Bluetooth | HOME-17; 0.9.8 release notes (PTT B steps night red, daylight) |
| Tap * / * * / hold # | mute, slot off, key lock | HOME-15, ch 7 (KEY rules) |

## lowpower.story

| Block | Claim | Source |
| --- | --- | --- |
| One switch | 0 7 7 2; one VFO; scan, watch, APRS, GPS, Bluetooth off | PWR-24, PWR-24.4 |
| Or by itself | Auto the default, below 20 % (10, 30, 40 at 0 7 7 3); out at 80 % on the charger | PWR-24.1, PWR-24.3 |
| Still a radio / Out | tune, edit, transmit at any power; hold SIDE1 + SIDE2 | PWR-24.4 |
| About 107 hours at rest | dynamic clocking, 18.6 mA idle | PWR-26.7; `docs/showcase/dynamic-clocking.md` |

## rm08.story (the RM-08, recorded from the simulator built with `radio-rm08`)

The manual has no RM-08 chapter yet; the RM-08's own rules are in `UI-RULES.md` and the code's model constants
(`crates/ferrite-core/src/model.rs`). The radio isn't released (0.9.17 notes: "Improvements for the RM-08, ahead of
its release"), so the video says "coming".

| Block | Claim | Source |
| --- | --- | --- |
| Intro / outro | the RT-950 Pro's firmware coming to the RM-08; its landscape screen | 0.9.16 notes (Console: "the RM-08 coming soon"), 0.9.17 notes; `model.rs` (320 x 240) |
| Home, drawn for a mobile | two slots as large rows, the third along the bottom; larger text; the supply in the battery's place, volts only when low | `ui/rm08/home/land.rs`; UI-LAYERS.md (16/18/20 px); SBAR-9.4 |
| Drive view | MENU 0 7 3 5; one big card, green while receiving; Auto while the GPS says moving; MENU + EXIT hides it for a passenger | UI-RULES rule 5's RM-08 exception; `drive.rs`, `ui/rm08/home/drive.rs`, `z_drive.rs` |
| Menus you can read | large rows, help line and number; the same numbers on both radios | UI-RULES rule 2 and its "A feature one radio lacks" bullet |
| Band scope | hold 1; marker, strongest named, OK tunes | ch 21 (as preview.story) |
| Shortwave and SSB | the same SI4732; AM LW/MW/SW; USB, LSB, CW with the patch imported from the radio's own stock firmware | `firmware/src/board/rm08.rs` (SI4732 at 0x11); the stock RM-08 analysis (the same patch in its firmware); ch 20a HF-17, HF-18 |
| APRS | APRS mode on C, along the bottom; heard list with symbols, distance, direction | APRS-15, APRS-3, APRS-3.3 |
| A message to you | card on home; Push replies (Push is OK on the RM-08) | APRS-6.6; UI-RULES rule 1's RM-08 bullet |
| Bluetooth audio | MENU 0 3 9: search, connect, volume; a number the RT-950 Pro shows greyed | `ui/rm08/z_bluetooth.rs`; the stock RM-08 analysis (a dual-mode audio module); UI-RULES rule 2 bullets |
| Sneak peek: Ferrite Touch | 7" panel as a remote head on one USB cable; slot cards, keypad, the radio's screen, audio, web page; theme follows the radio's. Screenshots `img/touch-*.png` are the site's own ("drawn by the firmware's own code at the panel's 1024×600"), shown 1:1 | touch.ferritefw.dev; FerriteFW/touch README |

## compare.story: against stock

| Block | Claim | Source |
| --- | --- | --- |
| A repeater that times out | Stock: no timeout in repeat mode, so a stuck carrier keeps it keyed | `analysis/crossband_repeat.md` §6 item 1 (0x08024CAE returns early in mode 2) [verified in the disassembly] |
| | Ferrite: a timeout per pass, a duty limit, 30 minutes of activity | XB-9, XB-10, XB-16 |
| A scope that keeps looking | Stock: a muted stepped sweep that stops on the first point above a threshold and plays it | `analysis/scope_stock.md` (top summary) |
| | Ferrite: live sweep, marker, strongest named, Go | ch 21 |
| Transmit, in a safer order | Stock writes the APC (PA drive) before the TX select; Ferrite sets and reads back the path before any drive, 4 ms ramp | `docs/research/tx-vs-stock.md` §1 Verdict; `analysis/tx-gotchas.md` item 11 |
| Calibration left alone | Stock falls back to built-in TX windows when calibration's are blank; Ferrite locks transmit; never writes calibration; checks at power-on | `docs/research/calibration-vs-stock.md` line 117; CAL-4, TX-14; CLAUDE.md rules |

## compare.story: beside nicFW (its wiki)

| Block | nicFW claim (wiki) | Ferrite claim | Source |
| --- | --- | --- | --- |
| Saved as you go | deferred writes, red icon, Shut Down needed | saved within 2 s, power-cut safe | comparison doc "Storage" row (Superior) |
| Key lock | LP-\*, only PTT works | hold #; monitor, squelch, volume still work; PTT lockable | "Key lock" row; ch 7 |
| GPS | lat/long/alt/sats/grid/speed/course/time | accuracy, fix age, sky plot, nearest waypoint; go-to dial with distance, ETA, arrival alarm | "GPS data" and "Navigation" rows; ch 28 |
| Smarter beacons | time and distance, ambiguity, Mic-E, Beacon NOW | timed or smart (paced by speed) with walking, cycling and driving presets, Mic-E, beacon after voice | "Beaconing" row; APRS-24 (decision 272 dropped distance), 0 5 6 6 presets (0.9.12 notes), APRS-52 (Mic-E, decision 275) |
| KISS in the background | a modal screen, cable or BT | runs in the background over Bluetooth or the cable | "KISS TNC" row; ch 26 |
| Programming in a browser | RMS (Windows) | Ferrite Console in Chrome or Edge, cable or Bluetooth, live view, backup first | "PC programming" row; Console |
| Where nicFW goes further | ~40 assignable key functions, editable band plan, DSB and AM transmit, its own power table | (credit) | rows "User keys", "Editable band plan", "Modulation and bandwidth", "AM transmit", "Power levels". SSB/CW on HF dropped from this list (Dec 2026): Ferrite has USB, LSB and CW receive with the patch (ch 20a); no claim is made about which goes further there |

## unique.story ("Things we haven't seen in stock's menus or in nicFW's wiki")

| Block | Claim | Source | How sure it's unique |
| --- | --- | --- | --- |
| Idles at 19 mA | 24 MHz at rest, full speed on need; ~19 mA vs ~65 mA at full speed always | power bench Oct 22 (memory "power-strategy": 64.7 to 18.6 mA); user guide ch 8 | No stock or nicFW idle figure measured: the comparison is Ferrite against itself |
| APRS that isn't missed | C every other turn, never deaf more than 70 ms | WATCH-17.2, decision 279 | Not checked against nicFW (its APRS page wasn't read) |
| A decoder that holds its own | WA8LMF tracks 1 and 2: 1,011 and 1,007; Dire Wolf 1.8.1 defaults 1,005 and 982; ~1.7 KB RAM | `docs/firmware-design.md` line 753 (Oct 22); Dire Wolf figures as in `aprs.story` (udigimodes scoring) | A measured result, not a comparison with stock or nicFW |
| Messages you can stop | stop, send again, delete stops tries | APRS-13.1, 13.2, 13.4; decision 284 | Not checked against nicFW's APRS page or stock's message handling |
| Nothing lost at power-off | heard list and event log survive a restart; real times or "earlier" | decisions 281, 282 | nicFW's wiki heard list: "50, browse, set target, wipe" (no persistence stated) |
| FX.25 | sent and received; plain receivers still decode | APRS-44; aprs.story | Not in stock's menu list; nicFW's APRS page not read |
| Bluetooth ~12 times faster | home 3.4 s to ~0.3 s; 176 channels ~33 s to ~6 s | decisions 285, 286; `docs/research/ble-speed.md` (black, Oct 24) | Ferrite against its own earlier link |
| Built not to brick | calibration never written; full backup before install; back to stock from the same page | decision 261 (BACKUP-7, BACKUP-9.3); CLAUDE.md rules | |
| Squelch you can see | live signal against the opening level | SQL-12 | nicFW: "noise floor on the squelch screen" is Ferrite's own row; not a firm unique |
| Low Power Mode | one setting; on at 20 % by default, off on the charger at 80 %; status bar shows it | PWR-24 (Auto), user guide ch 8 | |

## foxhunt.story (a YouTube Short, Dec 20, 2026)

The screen was contributed by Olgierd (ferrite#693). The hunted signal is the simulator's `event fox`, a made-up
level sweep: the video shows how the screen reacts, not a real hunt.

| Block | Claim | Source |
| --- | --- | --- |
| Intro | Find a hidden transmitter with your RT-950 Pro | FOX-1 (the screen is for finding a transmitter) |
| MENU 0 4 7 | Fox hunt at MENU 0 4 7; the signal level big, in dBm; ▲▼ set the history, 5 to 60 s | FOX-1, FOX-2 (decision 600) |
| Turn the antenna | the number green while the squelch is open; the peak holds the strongest | FOX-1 |
| Keep hunting | 2 clears the peak; 1 starts over; the screen stays lit all hunt | FOX-2, FOX-3 |
| Outro | Ferrite, free firmware for the Radtel RT-950 Pro; ferritefw.dev | licence decision 228 |

Not claimed: anything about range, accuracy or a real directional antenna (no on-air hunt recorded), and Battery
Save held off (FOX-3, true but not shown).

## Left out (no source, or not true today)

- Receive audio to the PC: built (decisions 288, 290) but not yet checked on a radio.
- SAME weather alerts: named only in launch's list of decoders (ch 23), never shown or described in detail.
- Anything about nicFW's APRS messaging, FX.25 or heard-list persistence: its APRS page wasn't in the wiki copy we read.
- Stock idle current: never measured, so no stock power comparison.
- Faster screens than stock: no stock timings measured.
- Experimental SSB above 18 MHz (HF-10.1) and ACARS beyond "on trial" (ch 27b).
- Fox hunt (0 4 7) and the 0 4 8 Message card setting: not in the videos yet (0 4 8 is on an unmerged branch).
