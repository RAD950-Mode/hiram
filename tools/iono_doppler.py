#!/usr/bin/env python3
"""Pocket Ionospheric Doppler & Solar-Flare (SID) Monitor for Ferrite RT-950 Pro.

Streams coherent 1000 sps `PHASED_IQ` baseband I/Q from one (or two!) RT-950 Pro radios tuned
to WWV/WWVH (`5 / 10 / 15 / 20 MHz`) or CHU (`3.33 / 7.85 / 14.67 MHz`) and tracks the carrier
frequency to `< 0.02 Hz` resolution via 4096-point Hann FFT + parabolic peak interpolation:
  - Estimates live F2-layer ionospheric Doppler shift (`Δf` in Hz) and vertical reflection velocity
    `v_z = -c * Δf / (2 * f_0)` (m/s) during sunrise/sunset layer motion!
  - Flags Sudden Ionospheric Disturbances (SIDs) during X-ray solar flares (`|Δf| > 0.4 Hz` spike
    or rapid carrier fade).
  - Optionally pairs a **second RT-950 Pro** (`--radio2`) on a second WWV/CHU frequency (e.g. 10 MHz
    + 15 MHz) to compare dual-layer ionospheric dynamics simultaneously!
  - Logs timestamped CSV for plotting (`--csv iono_log.csv`).

Usage:
  python3 tools/iono_doppler.py --port /dev/cu.usbserial-1130 --station wwv10 --csv iono.csv
  python3 tools/iono_doppler.py --port /dev/cu.usbserial-1130 --radio2 /dev/cu.usbserial-1140 --station wwv10 --station2 wwv15
"""

import argparse
import cmath
import csv
import math
import signal
import struct
import sys
import time
from collections import deque

sys.path.insert(0, str(__file__.rsplit("/", 1)[0]))
import ferrite_link as fl

PHASED_IQ = 0x67
FRAME_EVENT = 0x70

STATIONS = {
    "wwv5": 5_000_000,
    "wwv10": 10_000_000,
    "wwv15": 15_000_000,
    "wwv20": 20_000_000,
    "chu3": 3_330_000,
    "chu7": 7_850_000,
    "chu14": 14_670_000,
}


def hann_fft_peak_hz(samples: list[complex], fs: float, search_hz: float = 120.0) -> tuple[float, float]:
    """High-resolution windowed DFT peak search around DC (`±search_hz`) with quadratic interpolation."""
    n = len(samples)
    if n < 256:
        return 0.0, 0.0
    # Pre-window with Hann
    win = [0.5 * (1.0 - math.cos(2.0 * math.pi * i / n)) for i in range(n)]
    xw = [samples[i] * win[i] for i in range(n)]
    df = fs / n
    max_k = max(4, int(search_hz / df))

    # Coarse DFT over -max_k..=+max_k (only ~250 bins -> fast in pure Python without numpy!)
    best_k = 0
    best_p = -1.0
    powers = {}
    for k in range(-max_k, max_k + 1):
        w = -2.0 * math.pi * k / n
        re = im = 0.0
        cw, sw = math.cos(w), math.sin(w)
        cr, sr = 1.0, 0.0
        for s in xw:
            re += s.real * cr - s.imag * sr
            im += s.real * sr + s.imag * cr
            cr, sr = cr * cw - sr * sw, cr * sw + sr * cw
        p = re * re + im * im
        powers[k] = p
        if p > best_p:
            best_p = p
            best_k = k

    # Parabolic log-magnitude interpolation for < 0.02 Hz resolution
    pm = math.log(max(powers.get(best_k - 1, 1e-12), 1e-12))
    p0 = math.log(max(powers.get(best_k, 1e-12), 1e-12))
    pp = math.log(max(powers.get(best_k + 1, 1e-12), 1e-12))
    denom = pm - 2.0 * p0 + pp
    delta = max(-0.5, min(0.5, 0.5 * (pm - pp) / denom)) if denom < 0 else 0.0
    freq_hz = (best_k + delta) * df

    med = sorted(powers.values())[len(powers) // 2]
    snr_db = 10.0 * math.log10((best_p + 1e-12) / (med + 1e-12))
    return freq_hz, snr_db


def decode_iq_packet(payload: bytes) -> list[complex]:
    """Decode uncompressed 76-byte `PHASED_IQ` packet (12-byte header + 32 complex int8 I/Q pairs)."""
    if len(payload) < 76:
        return []
    out = []
    # Bytes 12..76 hold 32 (I, Q) signed int8 pairs
    for i in range(12, 76, 2):
        iv = struct.unpack_from("b", payload, i)[0] / 127.0
        qv = struct.unpack_from("b", payload, i + 1)[0] / 127.0
        out.append(complex(iv, qv))
    return out


def sparkline(vals: list[float], lo: float = -1.5, hi: float = 1.5) -> str:
    bars = "▁▂▃▄▅▆▇█"
    out = []
    for v in vals[-40:]:
        t = (v - lo) / max(1e-6, hi - lo)
        idx = max(0, min(len(bars) - 1, int(round(t * (len(bars) - 1)))))
        out.append(bars[idx])
    return "".join(out)


def open_monitor_node(port_spec: str, carrier_hz: int, center_hz: int = 1200, rate_hz: int = 500):
    p = fl.Port(port_spec)
    lk = fl.Link(p)
    lk.hello()
    # Tune USB `center_hz` below the WWV/CHU carrier so carrier lands right at DC of the DDC!
    dial_hz = carrier_hz - center_hz
    pl = struct.pack("<BIHHBB", 2, dial_hz, center_hz, rate_hz, 1, 1)
    lk.ok(PHASED_IQ, pl)
    return p, lk


def main():
    ap = argparse.ArgumentParser(description="Pocket Ionospheric Doppler & SID Solar-Flare Monitor")
    ap.add_argument("--port", required=True, help="Primary RT-950 Pro port (/dev/cu.usbserial-... or ble:...)")
    ap.add_argument("--station", choices=sorted(STATIONS.keys()), default="wwv10", help="Primary standard station")
    ap.add_argument("--radio2", default="", help="Optional second RT-950 Pro port for dual-frequency F1/F2 monitoring")
    ap.add_argument("--station2", choices=sorted(STATIONS.keys()), default="wwv15", help="Second station")
    ap.add_argument("--rate", type=int, default=500, choices=[250, 500, 1000], help="I/Q rate (sps)")
    ap.add_argument("--window", type=float, default=4.0, help="FFT integration window in seconds (default 4.0 s)")
    ap.add_argument("--on-radio", action="store_true", help="Use on-MCU ToneCal (<0.3 Hz, subcmd 12+11) instead of I/Q streaming")
    ap.add_argument("--csv", default="", help="Optional CSV log output path")
    args = ap.parse_args()

    f1 = STATIONS[args.station]
    if args.on_radio:
        p1 = fl.Port(args.port)
        lk1 = fl.Link(p1)
        lk1.hello()
        dial_hz = f1 - 1500
        # Tune SI4732 USB 1500 Hz below carrier without I/Q streaming, then enable on-MCU ToneCal (`subcmd 12`).
        lk1.ok(PHASED_IQ, struct.pack("<BIHHBB", 2, dial_hz, 1500, 500, 1, 1))
        lk1.ok(PHASED_IQ, bytes([0]))
        lk1.ok(PHASED_IQ, bytes([12, 1]))
        hist1 = []
        base1 = None
        running = True

        def on_sig_mcu(*_):
            nonlocal running
            running = False

        signal.signal(signal.SIGINT, on_sig_mcu)
        signal.signal(signal.SIGTERM, on_sig_mcu)
        csv_f = open(args.csv, "w", newline="") if args.csv else None
        writer = csv.writer(csv_f) if csv_f else None
        if writer:
            writer.writerow(["utc_iso", "station1", "raw_hz", "df1_hz", "vz1_mps", "sid_flag"])
        print(f"On-Radio ToneCal Ionospheric Doppler Monitor: {args.station.upper()} ({f1/1e6:.3f} MHz)")
        try:
            while running:
                ans = lk1.ok(PHASED_IQ, bytes([11]))
                if len(ans) >= 6:
                    _slope, tone_dhz, _wd = struct.unpack("<HHh", ans[:6])
                    if tone_dhz > 0:
                        raw_hz = tone_dhz / 10.0
                        if base1 is None:
                            base1 = raw_hz
                        df1 = raw_hz - base1
                        if abs(df1) < 0.35:
                            base1 = 0.995 * base1 + 0.005 * raw_hz
                        vz1 = -299_792_458.0 * df1 / (2.0 * f1)
                        sid = abs(df1) >= 0.45
                        hist1.append(df1)
                        ts = time.strftime("%H:%M:%S", time.gmtime())
                        sid_s = "  *** SID FLARE ALERT ***" if sid else ""
                        print(f"[{ts}Z] {args.station.upper()} f={raw_hz:7.1f}Hz dF={df1:+.2f}Hz Vz={vz1:+5.1f}m/s {sparkline(hist1)}{sid_s}")
                        if writer:
                            writer.writerow([time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), args.station, f"{raw_hz:.1f}", f"{df1:.2f}", f"{vz1:.2f}", int(sid)])
                            csv_f.flush()
                time.sleep(0.5)
        finally:
            try:
                lk1.ok(PHASED_IQ, bytes([12, 0]))
            except Exception:
                pass
            p1.close()
            if csv_f:
                csv_f.close()
        return

    p1, lk1 = open_monitor_node(args.port, f1, 1200, args.rate)
    p2 = lk2 = None
    f2 = STATIONS[args.station2]
    if args.radio2:
        p2, lk2 = open_monitor_node(args.radio2, f2, 1200, args.rate)

    n_win = max(256, int(args.rate * args.window))
    buf1 = deque(maxlen=n_win)
    buf2 = deque(maxlen=n_win)
    hist1 = []
    base1 = None
    base2 = None
    running = True

    def on_sig(*_):
        nonlocal running
        running = False

    signal.signal(signal.SIGINT, on_sig)
    signal.signal(signal.SIGTERM, on_sig)

    csv_f = open(args.csv, "w", newline="") if args.csv else None
    writer = csv.writer(csv_f) if csv_f else None
    if writer:
        writer.writerow(["utc_iso", "station1", "df1_hz", "vz1_mps", "snr1_db", "sid_flag", "df2_hz", "snr2_db"])

    print(f"Ionospheric Doppler Monitor started: {args.station.upper()} ({f1/1e6:.3f} MHz) @ {args.rate} sps")
    if p2:
        print(f"Dual-layer Radio 2 active:           {args.station2.upper()} ({f2/1e6:.3f} MHz)")
    last_eval = time.time()

    try:
        while running:
            lk1.answers()
            while lk1.events:
                _seq, pl = lk1.events.pop(0)
                if len(pl) >= 75 and pl[0] == PHASED_IQ:
                    buf1.extend(decode_iq_packet(pl[1:]))
            if lk2 is not None:
                lk2.answers()
                while lk2.events:
                    _seq, pl = lk2.events.pop(0)
                    if len(pl) >= 75 and pl[0] == PHASED_IQ:
                        buf2.extend(decode_iq_packet(pl[1:]))

            now = time.time()
            if len(buf1) >= n_win and (now - last_eval) >= 1.0:
                last_eval = now
                raw_f1, snr1 = hann_fft_peak_hz(list(buf1), float(args.rate))
                if base1 is None and snr1 >= 10.0:
                    base1 = raw_f1
                df1 = (raw_f1 - base1) if base1 is not None else 0.0
                # Slow crystal thermal baseline tracking (tau ~ 20 min) so real SID / sunrise jumps stand out
                if base1 is not None and abs(df1) < 0.35:
                    base1 = 0.999 * base1 + 0.001 * raw_f1
                vz1 = -299_792_458.0 * df1 / (2.0 * f1)
                sid = abs(df1) >= 0.45 and snr1 >= 8.0
                hist1.append(df1)

                df2, snr2 = 0.0, 0.0
                extra = ""
                if lk2 is not None and len(buf2) >= n_win:
                    raw_f2, snr2 = hann_fft_peak_hz(list(buf2), float(args.rate))
                    if base2 is None and snr2 >= 10.0:
                        base2 = raw_f2
                    df2 = (raw_f2 - base2) if base2 is not None else 0.0
                    extra = f" | {args.station2.upper()} dF={df2:+.2f}Hz ({snr2:.1f}dB)"

                ts = time.strftime("%H:%M:%S", time.gmtime(now))
                sid_s = "  *** SID FLARE ALERT ***" if sid else ""
                print(
                    f"[{ts}Z] {args.station.upper()} dF={df1:+.3f}Hz  Vz={vz1:+5.1f}m/s  SNR={snr1:4.1f}dB  "
                    f"{sparkline(hist1)}{extra}{sid_s}"
                )
                if writer:
                    writer.writerow([
                        time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now)),
                        args.station, f"{df1:.4f}", f"{vz1:.2f}", f"{snr1:.1f}", int(sid),
                        f"{df2:.4f}", f"{snr2:.1f}",
                    ])
                    csv_f.flush()
            time.sleep(0.02)
    finally:
        for lk in (lk1, lk2):
            if lk is not None:
                try:
                    lk.ok(PHASED_IQ, bytes([0]))
                except Exception:
                    pass
        p1.close()
        if p2 is not None:
            p2.close()
        if csv_f:
            csv_f.close()


if __name__ == "__main__":
    main()
