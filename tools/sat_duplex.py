#!/usr/bin/env python3
"""Seamless Two-Radio Full-Duplex CW/SSB Linear Satellite Coordinator for Ferrite RT-950 Pro.

Connects two RT-950 Pro radios over USB serial (`/dev/cu.usbserial-*`) and/or Bluetooth (`ble:walkie-talkie`):
  - Radio A (`--rx`): Runs Ferrite's Dual-BK4829 Internal BFO continuously on the satellite downlink
    (zero TX interruption — listen to your own echoed CW/SSB signal live on headphones!).
  - Radio B (`--tx`): Dedicated uplink CW transmitter driven by `PHASED_IQ` `subcmd 8` (`SUBHZ_TX`)
    for glitch-free sub-Hz CDCSS+`REG_40` Doppler tracking (`< 0.4 Hz`, zero PLL clicks!).

Usage examples:
  # Bench dry-run (flea power, DAC2 = 0 V, safe indoors) following RS-44 inverting V/U transponder:
  python3 tools/sat_duplex.py --rx /dev/cu.usbserial-1130 --tx ble:walkie-talkie --sat rs44 --flea

  # Live pass following Radio A's onboard SGP4 Satellite screen (Doppler read from Radio A UI):
  python3 tools/sat_duplex.py --rx /dev/cu.usbserial-1130 --tx /dev/cu.usbserial-1140 --follow-rx-sat --pa 40

  # Interactive terminal commands while running:
  #   type CW text + Enter  -> sends Morse on Radio B while Radio A stays live in full-duplex RX
  #   +100 / -100           -> trim inverting passband (Hz) on BOTH radios simultaneously
  #   q / Ctrl-C            -> cleanly unkeys Radio B and turns off Radio A BFO
"""

import argparse
import re
import select
import signal
import struct
import sys
import threading
import time

sys.path.insert(0, str(__file__.rsplit("/", 1)[0]))
import ferrite_link as fl

PHASED_IQ = 0x67

# Popular amateur linear CW/SSB transponders (downlink Hz, uplink Hz, inverting)
PRESETS = {
    "rs44": (435_640_000, 145_965_000, True),    # RS-44 (DOSAAF-85) V/U inverting linear
    "ao7b": (145_950_000, 432_150_000, True),    # AO-7 Mode B U/V inverting linear
    "fo29": (435_850_000, 145_950_000, True),    # FO-29 V/U inverting linear
    "cas4a": (145_870_000, 435_220_000, True),   # CAS-4A U/V inverting linear
    "cas4b": (145_925_000, 435_280_000, True),   # CAS-4B U/V inverting linear
    "jo97": (145_865_000, 435_110_000, True),    # JO-97 U/V inverting linear
}

MORSE = {
    "A": ".-", "B": "-...", "C": "-.-.", "D": "-..", "E": ".", "F": "..-.",
    "G": "--.", "H": "....", "I": "..", "J": ".---", "K": "-.-", "L": ".-..",
    "M": "--", "N": "-.", "O": "---", "P": ".--.", "Q": "--.-", "R": ".-.",
    "S": "...", "T": "-", "U": "..-", "V": "...-", "W": ".--", "X": "-..-",
    "Y": "-.--", "Z": "--..", "0": "-----", "1": ".----", "2": "..---",
    "3": "...--", "4": "....-", "5": ".....", "6": "-....", "7": "--...",
    "8": "---..", "9": "----.", "/": "-..-.", "?": "..--..", "=": "-...-",
}


def default_bfo_reg36(freq_hz: int) -> int:
    if freq_hz < 64_000_000:
        return 0x00BF
    if freq_hz < 200_000_000:
        return 0x009B
    if freq_hz < 300_000_000:
        return 0x04BF
    return 0xFFBF


def plan_subhz_pll_m(target_hz: float, gain: int = 64) -> tuple[int, int]:
    """Exact 10 Hz PLL + REG_40 mantissa for `< 0.4 Hz` glitch-free BK4829 carrier placement."""
    g = max(1, gain) / 64.0
    base_off = 91.1 * g
    slope = max(1e-4, 0.3612 * g)
    mid_off = base_off + slope * 128.0
    pll_10hz = max(1_800_000, int((target_hz - mid_off) // 10))
    rem_hz = target_hz - pll_10hz * 10.0
    m = max(0, min(255, int(round((rem_hz - base_off) / slope))))
    return pll_10hz * 10, m


def set_rx_bfo(lk: fl.Link, down_hz: int, pitch_hz: int = 700, on: bool = True):
    if not on:
        lk.ok(PHASED_IQ, bytes([6, 0]))
        return
    # Place BFO `pitch_hz` below `down_hz` so CW carrier on `down_hz` lands at `pitch_hz` audio!
    rx_center = down_hz - pitch_hz + 1500
    reg36 = default_bfo_reg36(rx_center)
    pl = struct.pack("<BIhH", 6, rx_center, -1500, reg36)
    lk.ok(PHASED_IQ, pl)


def set_tx_subhz(lk: fl.Link, up_hz: float, pa_dac: int, on: bool, flea_only: bool, gain: int = 64):
    if not on:
        lk.ok(PHASED_IQ, bytes([8, 0]))
        return
    pll_hz, m = plan_subhz_pll_m(up_hz, gain)
    flags = 1 | (2 if flea_only else 0)
    pl = struct.pack("<BIBBBB", 8, pll_hz, m, gain & 0x7F, pa_dac & 0xFF, flags)
    lk.ok(PHASED_IQ, pl)


def send_morse_cw(lk_tx: fl.Link, text: str, get_up_hz, pa_dac: int, flea_only: bool, wpm: int = 18):
    """Key smooth Morse code on Radio B using live Doppler-tracked `SUBHZ_TX` while Radio A receives full-duplex."""
    dit = 1.2 / max(5, min(45, wpm))
    text = text.upper().strip()
    if not text:
        return
    print(f"  [TX CW @ {wpm} WPM] {text}")
    try:
        for wi, word in enumerate(text.split()):
            if wi > 0:
                time.sleep(dit * 4.0)
            for ci, ch in enumerate(word):
                code = MORSE.get(ch)
                if not code:
                    continue
                for ei, sym in enumerate(code):
                    up_hz = get_up_hz()
                    set_tx_subhz(lk_tx, up_hz, pa_dac, True, flea_only)
                    time.sleep(dit * (3.0 if sym == "-" else 1.0))
                    set_tx_subhz(lk_tx, up_hz, 0, False, flea_only)
                    if ei + 1 < len(code):
                        time.sleep(dit)
                if ci + 1 < len(word):
                    time.sleep(dit * 3.0)
    finally:
        set_tx_subhz(lk_tx, 0, 0, False, flea_only)


def main():
    ap = argparse.ArgumentParser(description="Two-Radio Full-Duplex CW/SSB Linear Satellite Coordinator")
    ap.add_argument("--rx", required=True, help="Radio A (RX Downlink) port: /dev/cu.usbserial-... or ble:walkie-talkie")
    ap.add_argument("--tx", required=True, help="Radio B (TX Uplink) port: /dev/cu.usbserial-... or ble:walkie-talkie")
    ap.add_argument("--sat", choices=sorted(PRESETS.keys()), default="rs44", help="Linear transponder preset")
    ap.add_argument("--down", type=int, default=0, help="Override nominal downlink frequency (Hz)")
    ap.add_argument("--up", type=int, default=0, help="Override nominal uplink frequency (Hz)")
    ap.add_argument("--non-inverting", action="store_true", help="Non-inverting transponder (default: inverting)")
    ap.add_argument("--follow-rx-sat", action="store_true", help="Read live SGP4 Doppler from Radio A's Satellite screen")
    ap.add_argument("--pitch", type=int, default=700, help="CW pitch in Hz (default 700)")
    ap.add_argument("--wpm", type=int, default=18, help="CW keyer speed in WPM (default 18)")
    ap.add_argument("--pa", type=int, default=32, help="Radio B PA DAC2 drive (0..255, clamped by radio cal)")
    ap.add_argument("--flea", action="store_true", help="Safe desktop dry-run: DAC2=0V, TX selects off on Radio B")
    args = ap.parse_args()

    p_down, p_up, p_inv = PRESETS[args.sat]
    nom_down = args.down or p_down
    nom_up = args.up or p_up
    inverting = not args.non_inverting if (args.down or args.up) else p_inv

    print(f"Connecting Radio A (RX): {args.rx}")
    prx = fl.Port(args.rx)
    lk_rx = fl.Link(prx)
    lk_rx.hello()
    print(f"Connecting Radio B (TX): {args.tx}")
    ptx = fl.Port(args.tx)
    lk_tx = fl.Link(ptx)
    lk_tx.hello()

    state = {"down": nom_down, "up": float(nom_up), "trim": 0}
    stop_ev = threading.Event()
    tx_lock = threading.Lock()

    def cleanup(*_):
        stop_ev.set()

    signal.signal(signal.SIGINT, cleanup)
    signal.signal(signal.SIGTERM, cleanup)

    try:
        if not args.follow_rx_sat:
            set_rx_bfo(lk_rx, state["down"], args.pitch, True)
        print(
            f"Full-Duplex Linear Sat READY ({args.sat.upper()}, {'inverting' if inverting else 'non-inv'}): "
            f"RX {state['down']/1e6:.6f} MHz (Dual-BK4829 BFO) | TX {state['up']/1e6:.6f} MHz "
            f"({'FLEA DAC2=0V' if args.flea else f'PA={args.pa}'})"
        )
        print("Commands: type CW text + Enter to send | +100 / -100 to trim passband (Hz) | q to quit")

        while not stop_ev.is_set():
            if args.follow_rx_sat:
                # Poll Radio A's Satellite screen UI for SGP4 Doppler-corrected frequencies
                try:
                    raw = lk_rx.ok(0x28, bytes([0]))  # UI_READBACK
                    txt = raw.decode("utf-8", errors="ignore")
                    md = re.search(r"down=(\d+)", txt)
                    mu = re.search(r"up=(\d+)", txt)
                    if md and mu:
                        state["down"] = int(md.group(1)) * 10
                        state["up"] = float(int(mu.group(1)) * 10)
                except Exception:
                    pass

            rlist, _, _ = select.select([sys.stdin], [], [], 0.25)
            if not rlist:
                continue
            line = sys.stdin.readline()
            if not line:
                break
            line = line.strip()
            if not line:
                continue
            if line.lower() in ("q", "quit", "exit"):
                break
            if re.fullmatch(r"[+-]\d+", line):
                delta = int(line)
                state["trim"] += delta
                state["down"] += delta
                state["up"] += (-delta if inverting else delta)
                if not args.follow_rx_sat:
                    set_rx_bfo(lk_rx, state["down"], args.pitch, True)
                print(
                    f"  [TRIM {state['trim']:+d} Hz] RX={state['down']/1e6:.6f} MHz  TX={state['up']/1e6:.6f} MHz"
                )
                continue
            with tx_lock:
                send_morse_cw(lk_tx, line, lambda: state["up"], args.pa, args.flea, args.wpm)
    finally:
        print("Stopping TX and restoring RX...")
        try:
            set_tx_subhz(lk_tx, 0, 0, False, args.flea)
        except Exception:
            pass
        if not args.follow_rx_sat:
            try:
                set_rx_bfo(lk_rx, 0, args.pitch, False)
            except Exception:
                pass
        prx.close()
        ptx.close()


if __name__ == "__main__":
    main()
