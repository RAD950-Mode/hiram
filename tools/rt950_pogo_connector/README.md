# Radtel RT-950 Pro 13-Pin Pogo Connector (3D-Printable)

Parametric 2-piece clamshell pogo-pin side accessory connector for the **Radtel RT-950 / RT-950 Pro** (Motorola M3 13-pad side port), designed to fit tighter than commercial plugs with a downward zip-tie strain-relieved cable exit and support-free printing.

## Files
- `rt950_pogo_connector.scad` — Parametric OpenSCAD source (adjust `pin_hole_d`, `rear_thick`, `cable_d`, `hook_x`, etc.)
- `rt950_pogo_test_plate.stl` — **Print this first (~5 min):** 2 mm flat alignment gauge to verify all 13 gold pads, M3 screw, and top locating hook on the radio
- `rt950_pogo_front.stl` — Radio-facing 13-pin block with `7.5 mm` angled top hook, alignment rim, and M3 thumbscrew hole
- `rt950_pogo_rear.stl` — Rear strain-relief cap enclosing the pin tails & solder joints, with downward cable channel + zip-tie slot
- `rt950_pogo_preview.png` — 3D render of all three parts

## Measured RT-950 Pro Side Port Geometry
- **Pad grid:** 13 gold pads in 2 staggered rows (Row A: 6 pads, Row B: 7 pads) on a **`2.42 mm` equilateral/hexagonal grid** (`2.10 mm` row-to-row spacing, `~1.4 mm` pad diameter)
- **M3 brass insert:** `9.81 mm` from nearest pad (`B1`), `~0.17 mm` above Row A
- **Top locating hook:** `7.63 mm` slot width (modeled at `7.50 mm`), `3.0 mm` protrusion

## Hardware & Pogo Pins
- **Pogo pins (ordered):** `P75-D2` spring test probes (`1.02 mm` barrel OD, `1.3 mm` rounded dome tip, `16.5 mm` length, `~2.65 mm` stroke) — https://www.amazon.com/dp/B0GY3X1RS6
- **Optional receptacles (for replaceable pins):** `R75-3S` solder-cup sleeves (`1.32 mm` OD, `17.5 mm` length; change `pin_hole_d = 1.42` in `.scad` if using receptacles) — https://www.amazon.com/dp/B071HHFGD4
- **Fasteners:** 1× `M3×12 mm` thumbscrew/socket-head cap screw (radio mount), 4× `M2.5×10 mm` screws (clamshell), 1× small zip-tie (strain relief)
- **Pinout reference:** See [`docs/hiram-dock-design.md`](../../docs/hiram-dock-design.md) for the active 8-pin UART/PTT/audio mapping (`PC10`, `PC11`, `PE6`, `PC15`, `EXT_MIC`, `SIG_GND`, `EXT_SPK+`, `EXT_SPK−`).

## Printing Notes (Anycubic Photon Mono 4 — 10K Resin)
- **Resin:** Use **ABS-Like / Tough resin** (avoid brittle standard resin for the `1.55 mm` top locating hook).
- **Slicing:** Export `.pm4n` via Anycubic Photon Workshop / Lychee / Chitubox onto a USB flash drive (Photon Mono 4 is USB-only).
  - `rt950_pogo_test_plate.stl`: print flat on the build plate.
  - `rt950_pogo_front.stl` & `rt950_pogo_rear.stl`: tilt `20–30°` on light supports placed on non-mating faces.
- **Post-processing:** Wash in 91–99% IPA and **flush all 13 pin holes** (syringe or compressed air) *before* UV curing so uncured resin doesn't seal them.
- **Hole fit:** Default `pin_hole_d = 1.15 mm` gives a light slip/press fit for `1.02 mm` `P75-D2` pins (on 10K resin, tighten to `1.08–1.10 mm` if you want a firmer press fit).

## Re-exporting STLs after Parameter Tweaks
```bash
cd tools/rt950_pogo_connector
openscad -D 'part="test_plate"' -o rt950_pogo_test_plate.stl rt950_pogo_connector.scad
openscad -D 'part="front"'      -o rt950_pogo_front.stl      rt950_pogo_connector.scad
openscad -D 'part="rear"'       -o rt950_pogo_rear.stl       rt950_pogo_connector.scad
```
