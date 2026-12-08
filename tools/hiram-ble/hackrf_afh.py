#!/usr/bin/env python3
"""
HackRF 2.4 GHz BLE Lab Analyzer & Optimal AFH Channel-Map Generator.

Sweeps the 2402-2480 MHz BLE ISM band in 4 x 20 MHz hops via `hackrf_transfer`,
measures per-channel average & peak RF power across all 37 BLE data channels
(and 3 advertising channels 37/38/39), prints an ASCII spectrum map, and computes
an optimal 5-byte AFH Channel Map (`--afh-map`) for `hiram-ble`.

Usage:
    python3 hackrf_afh.py [--dwell-ms 120] [--keep 24] [--lna 24] [--vga 24]
"""
import argparse
import math
import os
import subprocess
import sys
import tempfile

# BLE physical channel index (0..39, freq = 2402 + 2*rf_idx MHz) -> BLE logical channel (0..39)
def rf_to_ble_ch(rf_idx: int) -> int:
    if rf_idx == 0:
        return 37  # 2402 MHz adv
    if rf_idx == 12:
        return 38  # 2426 MHz adv
    if rf_idx == 39:
        return 39  # 2480 MHz adv
    if rf_idx < 12:
        return rf_idx - 1  # 0..10
    return rf_idx - 2      # 11..36


def capture_window(center_hz: int, sr_hz: int, n_samples: int, lna: int, vga: int) -> bytes:
    with tempfile.NamedTemporaryFile(prefix="hackrf_ble_", suffix=".cs8", delete=False) as tf:
        path = tf.name
    try:
        cmd = [
            "hackrf_transfer",
            "-r", path,
            "-f", str(center_hz),
            "-s", str(sr_hz),
            "-n", str(n_samples),
            "-a", "0",
            "-l", str(lna),
            "-g", str(vga),
        ]
        p = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        if p.returncode != 0:
            raise RuntimeError(f"hackrf_transfer failed ({p.returncode}): {p.stderr.strip()}")
        with open(path, "rb") as f:
            return f.read()
    finally:
        if os.path.exists(path):
            os.unlink(path)


def measure_channels_numpy(raw: bytes, center_mhz: int, sr_hz: int, n_fft: int = 256):
    import numpy as np
    iq = np.frombuffer(raw, dtype=np.int8).astype(np.float32)
    z = (iq[0::2] + 1j * iq[1::2]) / 128.0
    n_blk = len(z) // n_fft
    if n_blk < 1:
        return {}
    z = z[: n_blk * n_fft].reshape(n_blk, n_fft)
    # Remove DC spike per block
    z -= z.mean(axis=1, keepdims=True)
    win = np.hanning(n_fft).astype(np.float32)
    spec = np.fft.fftshift(np.fft.fft(z * win, axis=1), axes=1)
    pwr = (spec.real ** 2 + spec.imag ** 2) / (n_fft ** 2)
    avg_db = 10.0 * np.log10(np.maximum(pwr.mean(axis=0), 1e-12))
    p95_db = 10.0 * np.log10(np.maximum(np.percentile(pwr, 95, axis=0), 1e-12))
    freqs_mhz = center_mhz + np.fft.fftshift(np.fft.fftfreq(n_fft, d=1.0 / (sr_hz / 1e6)))

    res = {}
    for rf_idx in range(40):
        f_mhz = 2402 + 2 * rf_idx
        if abs(f_mhz - center_mhz) <= 9.0:
            mask = np.abs(freqs_mhz - f_mhz) <= 0.65
            if mask.any():
                res[rf_idx] = (float(avg_db[mask].mean()), float(p95_db[mask].max()))
    return res


def main():
    ap = argparse.ArgumentParser(description="HackRF 2.4 GHz BLE occupancy & AFH channel map generator")
    ap.add_argument("--dwell-ms", type=int, default=80, help="Capture dwell per 20 MHz window (ms)")
    ap.add_argument("--keep", type=int, default=24, help="Number of cleanest BLE data channels to keep enabled (min 2, max 37)")
    ap.add_argument("--lna", type=int, default=24, help="HackRF LNA gain (0-40 dB, step 8)")
    ap.add_argument("--vga", type=int, default=24, help="HackRF VGA gain (0-62 dB, step 2)")
    args = ap.parse_args()

    sr_hz = 20_000_000
    n_samples = int(sr_hz * (args.dwell_ms / 1000.0))
    # 4 x 20 MHz windows cleanly cover 2402..2480 MHz (avoiding DC at center of each window)
    windows_mhz = [2411, 2431, 2451, 2471]

    readings = {}
    for w in windows_mhz:
        raw = capture_window(w * 1_000_000, sr_hz, n_samples, args.lna, args.vga)
        for k, v in measure_channels_numpy(raw, w, sr_hz).items():
            if k not in readings:
                readings[k] = v

    # Rank 37 BLE data channels (0..36) by composite score (p95 burstiness + avg noise)
    data_scores = []
    print("=== HackRF 2.4 GHz BLE Spectrum Occupancy (2402-2480 MHz) ===")
    print(" RF#  Freq   BLE  Avg(dB)  P95(dB)  Occupancy")
    for rf_idx in range(40):
        ble_ch = rf_to_ble_ch(rf_idx)
        avg_db, p95_db = readings.get(rf_idx, (-99.0, -99.0))
        bars = int(max(0, min(32, (p95_db + 75.0) * 0.7)))
        kind = f"ADV{ble_ch}" if ble_ch >= 37 else f"D{ble_ch:02d}  "
        print(f" {rf_idx:2d}  {2402 + 2 * rf_idx}M  {kind} {avg_db:6.1f}   {p95_db:6.1f}  {'#' * bars}")
        if ble_ch < 37:
            data_scores.append((0.6 * p95_db + 0.4 * avg_db, ble_ch, avg_db, p95_db))

    keep = max(2, min(37, args.keep))
    data_scores.sort(key=lambda x: x[0])
    chosen = {ch for _, ch, _, _ in data_scores[:keep]}
    afh = bytearray(5)
    for ch in chosen:
        afh[ch // 8] |= 1 << (ch % 8)
    afh_hex = afh.hex().upper()
    worst = sorted(ch for ch in range(37) if ch not in chosen)
    print(f"\nCleanest {keep}/37 BLE data channels selected (masked {37 - keep} busiest: {worst})")
    print(f"AFH_MAP={afh_hex}")
    print(f"Use with: sudo ./hiram-ble probe <MAC> --dev 1 --afh-map {afh_hex}")


if __name__ == "__main__":
    main()
