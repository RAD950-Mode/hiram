#!/usr/bin/env python3
"""Auxiliary Sub-Hz & Polar Digital TX CLI for Ferrite RT-950 Pro (`PHASED_IQ` subcmds 9–11).

Triggers the on-radio `TMR5` BK4829 sub-Hz / polar modulator directly over USB or BLE:
  - bpsk31    : Polar BPSK31 (31.25 baud; DAC2 cosine envelope + REG_40 180° phase flip)
  - ft4       : FT4 (7.5 s, 4-GFSK 20.83 Hz spacing, 105 symbols, LDPC(174, 91))
  - fmhell    : FM-Hell 105 (5×7 waterfall-painting bitmap text, 105 Hz shift)
  - rtty      : RTTY 45.45 baud (170 Hz shift, authentic ITA2 Baudot LTRS/FIGS)
  - qrss      : QRSS / DFCW grabber beacon (4 Hz shift, 1–10 s/unit via --param)
  - polar-ssb : 6 kHz Polar EER SSB test on the live voice DSP chain
  - polar-mic : Live Microphone Polar EER SSB voice (idle BK4829 mic codec -> PA2 -> DAC2 + REG_40 exp=7)

Also supports:
  - `--status`        : Read live `REG_40` slope (Hz/LSB), on-radio `ToneCal` frequency, & WSPR drift (`subcmd 11`)
  - `--wspr-drift N`  : Set WSPR PA thermal drift linear pre-compensation in mHz/min (`subcmd 11`)
  - `--hf-prealign F` : Trigger zero-RF PA-off BK4829->SI4732 leakage pre-align pulse (`subcmd 10`, 18–30 MHz)
  - `--stop`          : Abort any active auxiliary digital burst immediately (`[9, 0]`)

Usage:
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --mode bpsk31 --freq 28120000 --text "CQ DE NQ6N" --flea
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --mode ft4 --freq 144170000 --text "CQ NQ6N CM87" --flea
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --mode rtty --freq 28085000 --text "RYRY DE NQ6N" --flea
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --mode polar-ssb --freq 144200000 --profile 1 --flea
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --status
  python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-1130 --wspr-drift -220
"""

import argparse
import struct
import sys
import time

sys.path.insert(0, str(__file__.rsplit("/", 1)[0]))
import ferrite_link as fl

PHASED_IQ = 0x67

MODES = {
    "bpsk31": 0,
    "ft4": 1,
    "fmhell": 2,
    "rtty": 3,
    "qrss": 4,
    "polar-ssb": 5,
    "polar-mic": 6,
    "msk144": 7,
    "iscat-a": 8,
    "iscat-b": 8,
    "jt4a": 9,
    "jt4f": 9,
    "jt4g": 9,
    "hscw": 10,
}


def read_cal_status(lk: fl.Link) -> tuple[float, float, int]:
    ans = lk.ok(PHASED_IQ, bytes([11]))
    if len(ans) < 6:
        raise RuntimeError(f"unexpected subcmd 11 reply len={len(ans)}")
    slope_1e4, tone_dhz, wspr_drift = struct.unpack("<HHh", ans[:6])
    return slope_1e4 / 10_000.0, tone_dhz / 10.0, wspr_drift


def polar_status(lk):
    # This also rejects pre-6 kHz firmware before it can misinterpret the profile.
    return struct.unpack("<BBH", lk.ok(PHASED_IQ, b"\x17"))


def verify_polar(lk, previous, profile, param):
    duration = max(200, param or 4000) / 2000
    deadline = time.monotonic() + duration + 3
    time.sleep(duration)
    while time.monotonic() < deadline:
        serial, status, missed = polar_status(lk)
        if serial != previous:
            if serial != ((previous + 1) & 255) or status & 0x3F != profile:
                raise RuntimeError("unexpected polar run or profile")
            if not status & 0x40:
                if not status & 0x80 or missed:
                    raise RuntimeError(f"invalid run {serial}: status={status:#x}, missed={missed}")
                # The timer stops before the PA release and RX restore finish.
                if b"keyed=-" not in lk.ok(fl.UI, bytes([2])).split():
                    time.sleep(0.1)
                    continue
                print(f"Verified run {serial}, profile={profile:#x}, missed=0")
                return
        time.sleep(0.1)
    raise RuntimeError("radio did not confirm a completed, unkeyed polar test")


def main():
    ap = argparse.ArgumentParser(description="Ferrite RT-950 Pro Auxiliary Sub-Hz & Polar Digital TX")
    ap.add_argument("--port", required=True, help="Radio port (/dev/cu.usbserial-... or ble:...)")
    ap.add_argument("--mode", choices=sorted(MODES.keys()), default="", help="Digital TX mode to transmit")
    ap.add_argument("--freq", type=int, default=0, help="RF carrier frequency in Hz (18..520 MHz)")
    ap.add_argument("--text", default="", help="Message text to encode on-MCU (up to 48 ASCII bytes)")
    ap.add_argument("--power", type=int, default=0, choices=[0, 1, 2], help="PA power level (0=Low, 1=Mid, 2=High)")
    ap.add_argument("--flea", action="store_true", help="DAC2 = 0 V, zero TX selects (RF leakage possible)")
    ap.add_argument("--m0", type=int, default=-1, help="Base REG_40 mantissa (default: automatic for polar modes)")
    ap.add_argument("--param", type=int, default=0, help="Mode param (QRSS dot sec 1..10, or polar-ssb 0.5 ms ticks)")
    ap.add_argument("--profile", type=int, default=0, choices=range(6), help="Polar SSB Hz (0=700, 1=500+900, 2=700 LSB, 3=700+900, 4=700+1900, 5=1000)")
    ap.add_argument("--lsb", action="store_true", help="Use LSB for polar-ssb or polar-mic")
    ap.add_argument("--test-cessb", action="store_true", help="Run polar-ssb through CESSB+ (default linear)")
    ap.add_argument("--gain", type=int, default=10, help="Digital mic gain (1..32) for --mode polar-mic")
    ap.add_argument("--gate", type=int, default=10, help="Silence noise gate (0..64) for --mode polar-mic")
    ap.add_argument("--inject-hz", type=int, default=0, help="Internal DAC1+PC12 electrical test tone Hz (0=real mic)")
    ap.add_argument("--inject-level", type=int, default=4, help="DAC1 tone level 1..11 (default 4)")
    ap.add_argument("--codec-flags", type=int, default=0, help="Diagnostic codec flags (0x10=af_mute, 0x20=af_hot, 0x80=no_cessb)")
    ap.add_argument("--no-cessb", action="store_true", help="Disable CESSB+ controlled-envelope speech processing for A/B comparison")
    ap.add_argument("--stop", action="store_true", help="Abort active AuxDigTx immediately")
    ap.add_argument("--status", action="store_true", help="Read REG_40 slope, ToneCal live freq, and WSPR drift")
    ap.add_argument("--wspr-drift", type=int, default=None, help="Set WSPR thermal drift pre-comp (mHz/min, e.g. -220)")
    ap.add_argument("--hf-prealign", type=int, default=0, help="Trigger PA-off HF leakage pulse at freq Hz (18..30 MHz)")
    args = ap.parse_args()

    if args.test_cessb and (args.mode != "polar-ssb" or args.no_cessb):
        ap.error("--test-cessb requires polar-ssb and conflicts with --no-cessb")
    if args.codec_flags & 0x40:
        ap.error("0x40 selects USB streaming, which requires a voice sender")
    if not 0 <= args.param <= 65535 or not -1 <= args.m0 <= 255:
        ap.error("parameter or mantissa outside wire range")
    if args.mode == "polar-ssb" and args.m0 == 128:
        ap.error("128 is reserved for legacy automatic centering, use --m0 0")

    p = fl.Port(args.port)
    lk = fl.Link(p)
    try:
        lk.hello()
        if args.stop:
            lk.ok(PHASED_IQ, bytes([9, 0]))
            print("AuxDigTx aborted cleanly.")
            return
        if args.wspr_drift is not None:
            d = max(-2000, min(2000, args.wspr_drift))
            lk.ok(PHASED_IQ, struct.pack("<Bh", 11, d))
            print(f"WSPR thermal drift pre-comp set to {d:+d} mHz/min.")
        if args.hf_prealign:
            lk.ok(PHASED_IQ, struct.pack("<BI", 10, args.hf_prealign))
            print(f"Triggered PA-off HF leakage pre-align pulse at {args.hf_prealign / 1e6:.6f} MHz.")
        if args.status:
            slope, tone_hz, wspr_drift = read_cal_status(lk)
            print(
                f"REG_40 slope : {slope:.4f} Hz/LSB\n"
                f"ToneCal live : {tone_hz:.1f} Hz\n"
                f"WSPR drift   : {wspr_drift:+d} mHz/min"
            )
        if args.mode:
            if not (18_000_000 <= args.freq <= 520_000_000):
                raise SystemExit("--freq must be in 18_000_000..520_000_000 Hz")
            mode_id = MODES[args.mode]
            pf = (args.power & 3) | (0x80 if args.flea else 0)
            m0 = args.m0 if args.m0 >= 0 else (
                0 if mode_id in (5, 6) else (30 if mode_id == 7 else (20 if mode_id in (8, 9) else 10))
            )
            if mode_id == 6:
                inj_10 = max(0, min(255, (args.inject_hz + 5) // 10))
                fl_lvl = ((args.codec_flags | (0x80 if args.no_cessb else 0)) & 0xF0) | max(1, min(11, args.inject_level))
                payload_text = bytes([
                    1 if args.lsb else 0,
                    max(1, min(32, args.gain)),
                    max(0, min(64, args.gate)),
                    inj_10,
                    fl_lvl,
                ])
            elif mode_id == 5:
                profile = args.profile | (0x10 if args.lsb else 0) | (0x20 if args.test_cessb else 0)
                previous, status, _ = polar_status(lk)
                if status & 0x40:
                    raise RuntimeError("polar test already active")
                payload_text = bytes([profile])
            else:
                payload_text = args.text.encode("ascii", errors="ignore")[:48]
            if args.param > 0:
                param = args.param
            elif mode_id == 6:
                param = 10_000
            elif mode_id == 7:
                param = 14
            elif args.mode == "iscat-a":
                param = 300
            elif args.mode == "iscat-b":
                param = 0x8000 | 600
            elif args.mode == "jt4a":
                param = 0
            elif args.mode == "jt4f":
                param = 1
            elif args.mode == "jt4g":
                param = 2
            elif mode_id == 10:
                param = 14
            else:
                param = 0
            frame = struct.pack("<BBBIBH", 9, mode_id, pf, args.freq, m0 & 0xFF, param & 0xFFFF) + payload_text
            lk.ok(PHASED_IQ, frame)
            tag = "FLEA (DAC2=0V)" if args.flea else f"PA power={args.power}"
            print(f"Requested {args.mode.upper()} on {args.freq / 1e6:.6f} MHz [{tag}] m0={m0} len={len(payload_text)} B")
            if mode_id == 5:
                verify_polar(lk, previous, profile, param)
    finally:
        p.close()


if __name__ == "__main__":
    main()
