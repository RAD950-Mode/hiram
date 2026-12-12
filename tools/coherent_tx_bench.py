#!/usr/bin/env python3
"""Live Closed-Loop Coherent TX Beamforming Bench Verification (2x RT-950 Pro + HackRF Monitor).

Demonstrates two unmodified RT-950 Pro handhelds transmitting simultaneously at 144.2 MHz
(`SUBHZ_TX`, `flea_only=True`, `DAC2 = 0 V` bench-safe flea power!) while a HackRF One
monitor receiver closes a real-time USB `REG_40` phase-lock loop:
  - Phase 0: Measures each transmitter's individual RF amplitude and crystal offset (`f1`, `f2`).
  - Phase 1: Locks both transmitters to `0 deg` (CONSTRUCTIVE BEAM at the HackRF monitor).
  - Phase 2: Electronically steers target phase to `180 deg` (DESTRUCTIVE NULL at the monitor).

Because frequency is the derivative of phase (`dphi/dt = 2*pi*df`), pulsing Radio #2's
`REG_40` mantissa (`~0.355 Hz/LSB`) acts as a continuous, glitch-free electronic RF phase
shifter with zero coax combiners and zero external RF phase shifters.
"""

import argparse
import cmath
import math
import struct
import subprocess
import sys
import threading
import time
from collections import deque

from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ferrite_link as fl  # noqa: E402

PHASED_IQ = 0x67
SLOPE_HZ_PER_LSB = 0.355


def subhz_tx(lk: fl.Link, freq_hz: int, m: int, gain: int = 64, pa: int = 0, on: bool = True, flea: bool = True):
    if not on:
        lk.ok(PHASED_IQ, bytes([8, 0]))
    else:
        flags = 1 | (2 if flea else 0)
        pl = struct.pack("<BIBBBB", 8, freq_hz, m & 0xFF, gain & 0x7F, pa & 0xFF, flags)
        lk.ok(PHASED_IQ, pl)


class HackRfMonitor:
    """Streams 2 Msps I/Q from HackRF One, mixes `if_hz` down to DC, and emits 1 kHz complex baseband."""

    def __init__(self, rf_hz: int, if_hz: float = 5000.0, lna_db: int = 32, vga_db: int = 32):
        # Tune HackRF LO `if_hz` below target RF (plus ~+2062 Hz for -14.3 ppm HackRF crystal)
        # so the RT-950 Pro carriers land near `+if_hz` (cleanly away from HackRF DC spike!).
        self.lo_hz = int(round((rf_hz - if_hz) * (1.0 + 14.3e-6)))
        self.if_hz = if_hz
        self.lna_db = lna_db
        self.vga_db = vga_db
        self.fs_out = 1000.0
        self.buf: deque[complex] = deque(maxlen=4000)
        self.lock = threading.Lock()
        self.running = False
        self.proc = None
        self.thread = None

    def start(self):
        self.running = True
        self.proc = subprocess.Popen(
            [
                "hackrf_transfer",
                "-r", "-",
                "-f", str(self.lo_hz),
                "-s", "2000000",
                "-a", "1",
                "-l", str(self.lna_db),
                "-g", str(self.vga_db),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            bufsize=262144,
        )
        self.thread = threading.Thread(target=self._reader, daemon=True)
        self.thread.start()

    def _reader(self):
        # Read 2000 complex samples (= 4000 bytes = 1.000 ms @ 2 Msps) per step.
        # At 2 Msps, `if_hz = 5000 Hz` has exact 5 cycles per 1 ms!
        # Wait: decimate by 2000 directly after mixing at 100-sample (50 us = 20 kHz) sub-blocks -> fast in pure Python!
        # Even faster: use `if_hz = 5000 Hz`, decimate in 100-sample (= 50 us = 20 kHz, 4 steps/cycle of 5 kHz!) chunks:
        # At 20 kHz, mixing by 5 kHz is literally multiplying by `[1, -j, -1, +j]` (ZERO trig!!)!
        # 2000 samples = 20 sub-blocks of 100 samples (200 bytes) -> 1 complex sample @ 1 kHz!
        chunk_bytes = 4000 * 10  # 10 ms = 10 output samples @ 1 kHz
        raw_out = []
        while self.running and self.proc and self.proc.stdout:
            data = self.proc.stdout.read(chunk_bytes)
            if len(data) < chunk_bytes:
                break
            mv = memoryview(data)
            # Process 10 ms -> 10 complex samples @ 1000 sps
            out_10 = []
            for ms in range(10):
                base = ms * 4000
                re_acc = 0.0
                im_acc = 0.0
                # 20 sub-blocks of 50 us (100 I/Q pairs = 200 bytes); phase steps by -pi/2 each sub-block (`-5 kHz`)!
                # Subsample stride 10 inside each 100-sample block (10 samples/sub-block -> 200 kHz effective, zero alias for narrowband!)
                for sb in range(20):
                    off = base + sb * 200
                    s_re = 0
                    s_im = 0
                    for j in range(0, 200, 20):
                        iv = mv[off + j]
                        qv = mv[off + j + 1]
                        s_re += iv - 256 if iv >= 128 else iv
                        s_im += qv - 256 if qv >= 128 else qv
                    q = sb & 3
                    if q == 0:
                        re_acc += s_re
                        im_acc += s_im
                    elif q == 1:
                        re_acc += s_im
                        im_acc -= s_re
                    elif q == 2:
                        re_acc -= s_re
                        im_acc -= s_im
                    else:
                        re_acc -= s_im
                        im_acc += s_re
                out_10.append(complex(re_acc / 25400.0, im_acc / 25400.0))
            with self.lock:
                self.buf.extend(out_10)

    def grab(self, n_samples: int, wait_s: float = 1.0) -> list[complex]:
        t0 = time.monotonic()
        while time.monotonic() - t0 < wait_s:
            with self.lock:
                if len(self.buf) >= n_samples:
                    return list(self.buf)[-n_samples:]
            time.sleep(0.01)
        with self.lock:
            return list(self.buf)

    def clear(self):
        with self.lock:
            self.buf.clear()

    def stop(self):
        self.running = False
        if self.proc:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=2)
            except Exception:
                self.proc.kill()
            self.proc = None


def dft_peak(samples: list[complex], fs: float = 1000.0, max_hz: float = 450.0) -> tuple[float, float, float]:
    n = len(samples)
    if n < 32:
        return 0.0, 0.0, 0.0
    mean = sum(samples) / n
    xs = [s - mean for s in samples]
    xw = [xs[i] * 0.5 * (1.0 - math.cos(2.0 * math.pi * i / (n - 1))) for i in range(n)]
    df = fs / n
    max_k = min(n // 2 - 2, int(max_hz / df))
    powers = {}
    best_k, best_p = 0, -1.0
    for k in range(-max_k, max_k + 1):
        w = -2.0 * math.pi * k / n
        cw, sw = math.cos(w), math.sin(w)
        cr, sr = 1.0, 0.0
        re = im = 0.0
        for s in xw:
            re += s.real * cr - s.imag * sr
            im += s.real * sr + s.imag * cr
            cr, sr = cr * cw - sr * sw, cr * sw + sr * cw
        p = re * re + im * im
        powers[k] = p
        if p > best_p:
            best_p, best_k = p, k
    pm = math.log(max(powers.get(best_k - 1, 1e-18), 1e-18))
    p0 = math.log(max(powers.get(best_k, 1e-18), 1e-18))
    pp = math.log(max(powers.get(best_k + 1, 1e-18), 1e-18))
    denom = pm - 2.0 * p0 + pp
    delta = max(-0.5, min(0.5, 0.5 * (pm - pp) / denom)) if denom < 0 else 0.0
    f_hz = (best_k + delta) * df
    med = sorted(powers.values())[len(powers) // 2]
    snr_db = 10.0 * math.log10((best_p + 1e-18) / (med + 1e-18))
    amp_db = 10.0 * math.log10(best_p / (n * n) + 1e-18)
    return f_hz, snr_db, amp_db


def measure_power_at(samples: list[complex], f_hz: float, fs: float = 1000.0) -> float:
    n = len(samples)
    if n < 16:
        return -120.0
    w = -2.0 * math.pi * f_hz / fs
    acc = sum(samples[i] * cmath.exp(1j * w * i) for i in range(n))
    return 10.0 * math.log10((acc.real * acc.real + acc.imag * acc.imag) / (n * n) + 1e-18)


def main():
    ap = argparse.ArgumentParser(description="Live 2-Radio Coherent TX Beamforming Bench Test")
    ap.add_argument("--r1", default="/dev/cu.usbserial-1130")
    ap.add_argument("--r2", default="/dev/cu.usbserial-1140")
    ap.add_argument("--freq", type=int, default=144_201_200, help="Carrier frequency in Hz")
    ap.add_argument("--flea", action="store_true", default=True, help="Keep DAC2=0V flea-power (safe indoors)")
    args = ap.parse_args()

    p1 = fl.Port(args.r1); lk1 = fl.Link(p1); lk1.hello()
    p2 = fl.Port(args.r2); lk2 = fl.Link(p2); lk2.hello()
    mon = HackRfMonitor(args.freq + 137, if_hz=5000.0)
    mon.start()
    time.sleep(0.5)

    try:
        # Phase 0: Individual element baseline
        print("=== PHASE 0: Individual Transmitter Baselines (Flea DAC2=0V @ 144.2012 MHz) ===", flush=True)
        m1_base = 128
        subhz_tx(lk1, args.freq, m=m1_base, gain=64, pa=0, on=True, flea=args.flea)
        time.sleep(0.25); mon.clear()
        f1, snr1, p1_db = dft_peak(mon.grab(500, 1.0))
        subhz_tx(lk1, 0, 0, on=False)
        print(f"  Radio #1 alone: f1={f1:+7.2f} Hz  SNR={snr1:5.1f} dB  P1={p1_db:+6.1f} dBFS", flush=True)

        m2_base = 128
        subhz_tx(lk2, args.freq, m=m2_base, gain=64, pa=0, on=True, flea=args.flea)
        time.sleep(0.25); mon.clear()
        f2, snr2, p2_db = dft_peak(mon.grab(500, 1.0))
        subhz_tx(lk2, 0, 0, on=False)
        print(f"  Radio #2 alone: f2={f2:+7.2f} Hz  SNR={snr2:5.1f} dB  P2={p2_db:+6.1f} dBFS", flush=True)

        df0 = f2 - f1
        m2_match = max(20, min(235, int(round(m2_base - df0 / SLOPE_HZ_PER_LSB))))
        print(f"  Initial Δf (R2-R1) = {df0:+.2f} Hz -> pre-matched R2 mantissa m2={m2_match}", flush=True)

        # Phase 1: Both TX ON simultaneously -> hill-climb + closed-loop dither to MAXIMIZE constructive beam (0 deg)!
        print("\n=== PHASE 1: Closed-Loop Constructive TX Beamforming (Target: 0 deg MAX) ===", flush=True)
        subhz_tx(lk1, args.freq, m=m1_base, gain=64, pa=0, on=True, flea=args.flea)
        subhz_tx(lk2, args.freq, m=m2_match, gain=64, pa=0, on=True, flea=args.flea)
        time.sleep(0.25)

        def run_phase_loop(mode: str, duration_s: float) -> tuple[float, list[float]]:
            """Closed-loop dithered phase hill-climber (`max` = 0 deg beam, `min` = 180 deg null) via REG_40."""
            m_cur = m2_match
            # Small ±1.0 Hz (~3 LSB) phase-slew nudge for 80 ms shifts phase by ~30 deg!
            readings = []
            t_end = time.monotonic() + duration_s
            step_dir = 1
            mon.clear()
            prev_p = measure_power_at(mon.grab(100, 0.3), f1)
            while time.monotonic() < t_end:
                # Apply a brief 70 ms frequency nudge (+4 or -4 LSB = ±1.4 Hz -> ±35 deg phase slew)
                nudge = step_dir * 4
                subhz_tx(lk2, args.freq, m=max(0, min(255, m_cur + nudge)), gain=64, pa=0, on=True, flea=args.flea)
                time.sleep(0.07)
                subhz_tx(lk2, args.freq, m=m_cur, gain=64, pa=0, on=True, flea=args.flea)
                time.sleep(0.03)
                mon.clear()
                p_now = measure_power_at(mon.grab(80, 0.25), f1)
                readings.append(p_now)
                improved = (p_now > prev_p) if mode == "max" else (p_now < prev_p)
                if not improved:
                    step_dir = -step_dir
                prev_p = p_now
            return (max(readings) if mode == "max" else min(readings)), readings

        p_beam, beam_hist = run_phase_loop("max", 3.5)
        print(f"  Constructive Beam peak P_beam = {p_beam:+6.1f} dBFS (gain over best single = {p_beam - max(p1_db, p2_db):+.1f} dB)", flush=True)

        # Phase 2: Electronic 180 deg Destructive Null Steering!
        print("\n=== PHASE 2: Electronic Destructive Null Steering (Target: 180 deg NULL) ===", flush=True)
        p_null, null_hist = run_phase_loop("min", 3.5)
        print(f"  Destructive Null min  P_null  = {p_null:+6.1f} dBFS", flush=True)
        print(f"\n==> LIVE 2-RADIO COHERENT TX BEAM-TO-NULL RATIO: {p_beam - p_null:+.1f} dB (ZERO coax combiners, DAC2=0V)!", flush=True)

    finally:
        subhz_tx(lk1, 0, 0, on=False)
        subhz_tx(lk2, 0, 0, on=False)
        mon.stop()
        p1.close()
        p2.close()


if __name__ == "__main__":
    main()
