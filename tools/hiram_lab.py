#!/usr/bin/env python3
"""Hiram Lab v1 USB Instrument Controller (`PHASED_IQ` 0x67 subcommand 24).

All Hiram Lab v1 instruments run strictly at internal flea power (`DAC2 = 0 V`,
external PA off, T/R relay unmoved), safe with or without an antenna.

Examples:
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 status
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 sweep --start 425.0 --step 0.5 --count 49 --tx-chip 1 --agc 3 --repeats 5
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 scope --freq 144.200 --src reg40-sine --exp 8 --mod-hz 500 --dev 32
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 scope --freq 144.200 --src reg40-step --exp 8 --dev 32
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 rxdiag --freq 144.200
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 gen --freq 144.200 --mode cw
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 stop
    python3 tools/hiram_lab.py /dev/cu.usbserial-2110 fingerprint --json fp.json
"""
import argparse
import json
import math
import os
import statistics
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ferrite_link as fl  # noqa: E402

PHASED_IQ = 0x67
SUBCMD_LAB = 24

KIND_NAMES = {0: "Idle", 1: "RfGen", 2: "Sweep", 3: "ModScope", 4: "RxDiag"}
STATUS_NAMES = {0: "Idle", 1: "Running", 2: "Done", 3: "Error"}
SRC_MAP = {"tone1": 0, "reg40-sine": 1, "reg40-step": 2, "cw": 3, "dual": 4, "reg30-blank": 5}
SRC_NAMES = {0: "Tone1", 1: "Reg40Sine", 2: "Reg40Step", 3: "CW", 4: "DualTone", 5: "Reg30Blank"}


def complex_dft(pcm, fs_hz: float, f_hz: float):
    """Hann-windowed complex Fourier coefficient (re, im) referenced to cos/sin(2*pi*f*i/fs)."""
    n = len(pcm)
    if n < 16 or fs_hz <= 0:
        return 0j
    mean = sum(pcm) / n
    re = 0.0
    im = 0.0
    wsum = 0.0
    for i, v in enumerate(pcm):
        w = 0.5 * (1.0 - math.cos(2.0 * math.pi * i / (n - 1)))
        s = (v - mean) * w
        ang = 2.0 * math.pi * f_hz * i / fs_hz
        re += s * math.cos(ang)
        im -= s * math.sin(ang)
        wsum += w
    return complex(2.0 * re / wsum, 2.0 * im / wsum)


def complex_h_of_f(pcm, fs_hz: float, f_hz: float, pre: int, phase_8: int = 0):
    """Complex modulation transfer function H(f) = Y(f)/X(f) referenced to exact REG_40 stimulus
    x[i] = sin(2*pi*f*(i + pre)/fs + phase_8 * pi/4). Returns (mag, phase_rad)."""
    # Stimulus x[i] = sin(2*pi*f*i/fs + phi_start) = cos(2*pi*f*i/fs + phi_start - pi/2)
    # Its complex DFT coefficient at +f is exp(j*(phi_start - pi/2)).
    phi_start = 2.0 * math.pi * f_hz * pre / fs_hz + (phase_8 & 7) * (math.pi / 4.0)
    y = complex_dft(pcm, fs_hz, f_hz)
    x_ref = complex(math.cos(phi_start - math.pi / 2.0), math.sin(phi_start - math.pi / 2.0))
    h = y / x_ref
    return abs(h), math.atan2(h.imag, h.real)


def unwrap_rad(phases):
    out = []
    for i, p in enumerate(phases):
        if i == 0:
            out.append(p)
        else:
            d = p - out[-1]
            while d > math.pi:
                d -= 2.0 * math.pi
            while d < -math.pi:
                d += 2.0 * math.pi
            out.append(out[-1] + d)
    return out


def parse_summary(raw: bytes) -> dict:
    if len(raw) < 44:
        raise ValueError(f"short LabSummary ({len(raw)} B)")
    (
        seq, kind, status, tx_chip, rx_chip, agc_idx, reg7d_hi, n_pts, min_idx, max_idx, mode,
        min_rssi, max_rssi, start_freq, step_10hz,
        a1_1f_x10, a1_3f_x10, snr_1f_db10, snr_3f_db10,
        thd_1f_x100, thd_3f_x100, ratio_x100, step_rise_us, step_settle_us,
    ) = struct.unpack("<IBBBBBBBBBBHHIIHHhhHHHHH", raw[:44])
    reg13_last = struct.unpack("<H", raw[44:46])[0] if len(raw) >= 46 else 0
    return {
        "seq": seq,
        "kind": kind,
        "kind_name": KIND_NAMES.get(kind, str(kind)),
        "status": status,
        "status_name": STATUS_NAMES.get(status, str(status)),
        "tx_chip": tx_chip,
        "rx_chip": rx_chip,
        "agc_idx": agc_idx,
        "reg7d_hi": reg7d_hi,
        "n_pts": n_pts,
        "min_idx": min_idx,
        "max_idx": max_idx,
        "mode": mode,
        "min_rssi": min_rssi,
        "max_rssi": max_rssi,
        "min_dbm": min_rssi / 2.0 - 160.0,
        "max_dbm": max_rssi / 2.0 - 160.0,
        "start_freq": start_freq,
        "step_10hz": step_10hz,
        "a1_1f": a1_1f_x10 / 10.0,
        "a1_3f": a1_3f_x10 / 10.0,
        "snr_1f_db": snr_1f_db10 / 10.0,
        "snr_3f_db": snr_3f_db10 / 10.0,
        "thd_1f_pct": None if thd_1f_x100 == 0xFFFF else thd_1f_x100 / 100.0,
        "thd_3f_pct": None if thd_3f_x100 == 0xFFFF else thd_3f_x100 / 100.0,
        "ratio": ratio_x100 / 100.0,
        "step_rise_us": step_rise_us,
        "step_settle_us": step_settle_us,
        "reg13_last": reg13_last,
    }


def parse_chip(val: str) -> int:
    if val == "auto":
        return 0xFF
    return int(val)


def mhz_to_f10(mhz: float) -> int:
    return int(round(mhz * 100_000.0))


class HiramLab:
    def __init__(self, link: fl.Link):
        self.link = link

    def status(self) -> dict:
        return parse_summary(self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 0])))

    def wait_done(self, prev_seq: int, timeout: float = 10.0) -> dict:
        deadline = time.time() + timeout
        while time.time() < deadline:
            s = self.status()
            if s["seq"] != prev_seq and s["status"] in (2, 3):
                return s
            time.sleep(0.05)
        raise TimeoutError(f"Lab instrument timed out waiting for seq > {prev_seq}")

    def stop(self) -> dict:
        prev = self.status()["seq"]
        self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 6]))
        deadline = time.time() + 3.0
        while time.time() < deadline:
            s = self.status()
            if s["seq"] != prev and s["status"] == 0:
                return s
            time.sleep(0.05)
        raise TimeoutError(f"Lab stop timed out waiting for seq > {prev}")

    def gen(self, freq_mhz: float, mode: str = "cw", freq2_mhz: float = 0.0,
            mod_hz: int = 1000, dev: int = 25, tx_chip: int = 0xFF, reg36: int = 0x0057) -> dict:
        prev = self.status()["seq"]
        payload = struct.pack(
            "<BBBBIIHHH",
            SUBCMD_LAB, 1, tx_chip, SRC_MAP[mode],
            mhz_to_f10(freq_mhz), mhz_to_f10(freq2_mhz) if freq2_mhz > 0 else 0,
            mod_hz, dev, reg36,
        )
        self.link.ok(PHASED_IQ, payload)
        return self.wait_done(prev, timeout=3.0)

    def sweep(self, start_mhz: float, step_mhz: float, count: int, tx_chip: int = 1,
              harm: int = 1, agc: int = 3, reg7d_hi: int = 0xFF, reg36: int = 0x0057,
              rx_path: bool = False) -> dict:
        prev = self.status()["seq"]
        start_f10 = mhz_to_f10(start_mhz)
        step_f10 = max(100, mhz_to_f10(step_mhz))
        mode_byte = (harm & 0x7F) | (0x80 if rx_path else 0)
        payload = struct.pack(
            "<BBBBBBBIIH",
            SUBCMD_LAB, 2, tx_chip, mode_byte, agc, reg7d_hi, count, start_f10, step_f10, reg36,
        )
        self.link.ok(PHASED_IQ, payload)
        s = self.wait_done(prev, timeout=10.0)
        pts = []
        idx = 0
        while idx < s["n_pts"]:
            chunk = min(32, s["n_pts"] - idx)
            raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 4, idx, chunk]))
            for j in range(len(raw) // 6):
                f1, h2, r13 = struct.unpack("<HHH", raw[j * 6 : j * 6 + 6])
                f_mhz = (start_f10 + (idx + j) * step_f10) / 100_000.0
                pts.append({
                    "idx": idx + j,
                    "freq_mhz": round(f_mhz, 6),
                    "f1_raw": f1,
                    "f1_dbm": f1 / 2.0 - 160.0,
                    "h2_raw": h2,
                    "h2_dbm": (h2 / 2.0 - 160.0) if h2 > 0 else None,
                    "reg13": r13,
                })
            idx += chunk
        return {"summary": s, "points": pts}

    def scope(self, freq_mhz: float, src: str = "reg40-sine", exp: int = 8, mod_hz: int = 500,
              dev: int = 32, tx_chip: int = 0, agc: int = 3, reg7d_hi: int = 0xFF,
              reg36: int = 0x0057, read_pcm: bool = True, fs12k: bool = False,
              upd12k: bool = False, phase_8: int = 0) -> dict:
        prev = self.status()["seq"]
        exp_flag = {8: 0, 7: 1, 6: 2}.get(exp, 0)
        count_byte = (exp_flag & 0x03) | ((phase_8 & 0x07) << 2)
        if fs12k:
            count_byte |= 0x80
        if upd12k:
            count_byte |= 0xC0
        payload = struct.pack(
            "<BBBBBBBIHHH",
            SUBCMD_LAB, 3, tx_chip, SRC_MAP[src], agc, reg7d_hi, count_byte,
            mhz_to_f10(freq_mhz), mod_hz & 0xFFFF, dev & 0xFFFF, reg36,
        )
        self.link.ok(PHASED_IQ, payload)
        s = self.wait_done(prev, timeout=6.0)
        res = {"summary": s}
        if read_pcm:
            for pass_idx, key in ((0, "pcm_1f"), (1, "pcm_3f")):
                samples = []
                idx = 0
                while idx < 128:
                    chunk = min(64, 128 - idx)
                    raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 5, pass_idx, idx, chunk]))
                    samples.extend(struct.unpack(f"<{len(raw) // 2}h", raw))
                    idx += chunk
                res[key] = samples
        return res

    def rxdiag(self, freq_mhz: float = 144.200, tx_chip: int = 0, reg36: int = 0x0057) -> dict:
        prev = self.status()["seq"]
        payload = struct.pack("<BBBIH", SUBCMD_LAB, 7, tx_chip, mhz_to_f10(freq_mhz), reg36)
        self.link.ok(PHASED_IQ, payload)
        s = self.wait_done(prev, timeout=6.0)
        raw = self.link.ok(PHASED_IQ, bytes([SUBCMD_LAB, 4, 0, 10]))
        rows = []
        for i in range(len(raw) // 6):
            rssi, rms10, r13 = struct.unpack("<HHH", raw[i * 6 : i * 6 + 6])
            rows.append({
                "agc": (i % 5) + 1,
                "reg7d_hi": "0xE9" if i < 5 else "0x00",
                "rssi_raw": rssi,
                "rssi_dbm": rssi / 2.0 - 160.0,
                "pa2_rms": rms10 / 10.0,
                "reg13": r13,
            })
        return {"summary": s, "rows": rows}


def open_lab(port: str):
    radio = fl.Radio(port, name=b"hiram_lab.py")
    return radio, HiramLab(radio.link)


def main():
    ap = argparse.ArgumentParser(description="Hiram Lab v1 USB Instrument Controller")
    ap.add_argument("port", help="Serial port (e.g. /dev/cu.usbserial-2110) or tcp:HOST:PORT")
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("status", help="Read current LabSummary")
    sub.add_parser("stop", help="Stop active flea-power RF generator")

    p_gen = sub.add_parser("gen", help="Start flea-power RF generator (DAC2=0V)")
    p_gen.add_argument("--freq", type=float, default=144.200)
    p_gen.add_argument("--freq2", type=float, default=0.0)
    p_gen.add_argument("--mode", choices=["cw", "tone1", "dual"], default="cw")
    p_gen.add_argument("--mod-hz", type=int, default=1000)
    p_gen.add_argument("--dev", type=int, default=25)
    p_gen.add_argument("--tx-chip", default="auto")
    p_gen.add_argument("--reg36", type=lambda x: int(x, 0), default=0x0057)

    p_sw = sub.add_parser("sweep", help="Synchronized fixed-gain coupling & notch sweep")
    p_sw.add_argument("--start", type=float, default=425.0)
    p_sw.add_argument("--step", type=float, default=0.5)
    p_sw.add_argument("--count", type=int, default=49)
    p_sw.add_argument("--tx-chip", default="1")
    p_sw.add_argument("--harm", type=int, default=1)
    p_sw.add_argument("--agc", type=int, default=3)
    p_sw.add_argument("--reg7d-hi", type=lambda x: int(x, 0), default=0xFF)
    p_sw.add_argument("--reg36", type=lambda x: int(x, 0), default=0x0057)
    p_sw.add_argument("--rx-path", action="store_true", help="Enable RX front-end path (antenna/filter coupled interferometer)")
    p_sw.add_argument("--repeats", type=int, default=1)
    p_sw.add_argument("--json", default=None)

    p_sc = sub.add_parser("scope", help="Modulation analyzer & 3x harmonic phase microscope")
    p_sc.add_argument("--freq", type=float, default=144.200)
    p_sc.add_argument("--src", choices=["reg40-sine", "reg40-step", "tone1", "reg30-blank"], default="reg40-sine")
    p_sc.add_argument("--exp", type=int, choices=[6, 7, 8], default=8)
    p_sc.add_argument("--mod-hz", type=int, default=500)
    p_sc.add_argument("--dev", type=int, default=32)
    p_sc.add_argument("--tx-chip", default="0")
    p_sc.add_argument("--agc", type=int, default=5)
    p_sc.add_argument("--reg7d-hi", type=lambda x: int(x, 0), default=0xFF)
    p_sc.add_argument("--reg36", type=lambda x: int(x, 0), default=0x0057)
    p_sc.add_argument("--fs12k", action="store_true", help="12 kHz ADC capture (6 kHz REG_40 updates)")
    p_sc.add_argument("--upd12k", action="store_true", help="12 kHz ADC capture AND 12 kHz REG_40 updates")
    p_sc.add_argument("--phase-8", type=int, default=0, help="Starting phase 0..7 in 45 deg steps")
    p_sc.add_argument("--blank-ticks", type=int, default=4, help="For reg30-blank: REG_30[3] blank width in ticks")
    p_sc.add_argument("--flip-off", type=int, default=0, help="For reg30-blank: signed REG_40 pulse offset in ticks")
    p_sc.add_argument("--pulse-ticks", type=int, default=4, help="For reg30-blank: REG_40 pulse ticks (255=step)")
    p_sc.add_argument("--json", default=None)

    p_tf = sub.add_parser("tf", help="Complex modulation transfer function H(f) and group delay tau_g(f)")
    p_tf.add_argument("--freq", type=float, default=144.200)
    p_tf.add_argument("--start-hz", type=int, default=300)
    p_tf.add_argument("--end-hz", type=int, default=2200)
    p_tf.add_argument("--step-hz", type=int, default=100)
    p_tf.add_argument("--exp", type=int, choices=[6, 7, 8], default=8)
    p_tf.add_argument("--dev", type=int, default=32)
    p_tf.add_argument("--agc", type=int, default=4)
    p_tf.add_argument("--fs12k", action="store_true")
    p_tf.add_argument("--upd12k", action="store_true")
    p_tf.add_argument("--json", default=None)

    p_rx = sub.add_parser("rxdiag", help="Receiver fixed-AGC ladder & REG_7D attenuator diag")
    p_rx.add_argument("--freq", type=float, default=144.200)
    p_rx.add_argument("--tx-chip", default="0")
    p_rx.add_argument("--reg36", type=lambda x: int(x, 0), default=0x0057)
    p_rx.add_argument("--json", default=None)

    p_fp = sub.add_parser("fingerprint", help="Run full internal RF characterization fingerprint")
    p_fp.add_argument("--json", default=None)

    args = ap.parse_args()
    port, lab = open_lab(args.port)
    try:
        if args.cmd == "status":
            print(json.dumps(lab.status(), indent=2))
        elif args.cmd == "stop":
            print(json.dumps(lab.stop(), indent=2))
        elif args.cmd == "gen":
            s = lab.gen(
                args.freq, args.mode, args.freq2, args.mod_hz, args.dev,
                parse_chip(args.tx_chip), args.reg36,
            )
            print(json.dumps(s, indent=2))
        elif args.cmd == "sweep":
            runs = []
            for r in range(args.repeats):
                runs.append(lab.sweep(
                    args.start, args.step, args.count, parse_chip(args.tx_chip),
                    args.harm, args.agc, args.reg7d_hi, args.reg36, args.rx_path,
                ))
            pts0 = runs[0]["points"]
            r13_set = sorted({f"0x{p['reg13']:04X}" for run in runs for p in run["points"]})
            print(f"Sweep {args.start:.3f} MHz + {args.count}x{args.step:.3f} MHz | TX=BK{runs[0]['summary']['tx_chip']} -> RX=BK{runs[0]['summary']['rx_chip']} | AGC={args.agc} | REG_13={r13_set} | repeats={args.repeats}")
            print(f"{'Freq MHz':>9}  {'1f mean':>8} {'1f sd':>6}  {'2f mean':>8} {'2f sd':>6}  {'1f-2f':>7}  {'REG_13':>6}")
            for i, p0 in enumerate(pts0):
                f1s = [run["points"][i]["f1_dbm"] for run in runs]
                h2s = [run["points"][i]["h2_dbm"] for run in runs if run["points"][i]["h2_dbm"] is not None]
                m1 = statistics.mean(f1s)
                s1 = statistics.stdev(f1s) if len(f1s) > 1 else 0.0
                m2 = statistics.mean(h2s) if h2s else float("nan")
                s2 = statistics.stdev(h2s) if len(h2s) > 1 else 0.0
                diff = m1 - m2 if h2s else float("nan")
                print(f"{p0['freq_mhz']:9.3f}  {m1:8.2f} {s1:6.3f}  {m2:8.2f} {s2:6.3f}  {diff:7.2f}  0x{p0['reg13']:04X}")
            if args.json:
                with open(args.json, "w") as fp:
                    json.dump(runs, fp, indent=2)
        elif args.cmd == "scope":
            mod_word = args.mod_hz
            dev_word = args.dev
            if args.src == "reg30-blank":
                mod_word = (args.blank_ticks & 0xFF) | (((args.flip_off & 0xFF)) << 8)
                dev_word = (args.dev & 0xFF) | ((args.pulse_ticks & 0xFF) << 8)
            res = lab.scope(
                args.freq, args.src, args.exp, mod_word, dev_word,
                parse_chip(args.tx_chip), args.agc, args.reg7d_hi, args.reg36, True,
                args.fs12k, args.upd12k, args.phase_8,
            )
            s = res["summary"]
            h = s["n_pts"]
            fs_hz = 12000.0 if (args.fs12k or args.upd12k) else 6000.0
            def fmt_thd(v):
                if v is None:
                    return "   N/A"
                suffix = "% (H2)" if (not (args.fs12k or args.upd12k) and args.mod_hz >= 960) else "%"
                return f"{v:5.2f}{suffix}"
            print(f"ModScope {args.src} @ {args.freq:.3f} MHz (exp={args.exp}, fs={int(fs_hz)} Hz, mod={args.mod_hz} Hz, dev={args.dev}, phi={args.phase_8*45}deg, AGC={args.agc}, REG_13=0x{s['reg13_last']:04X})")
            print(f"  1f : amp={s['a1_1f']:6.1f}  NB-SNR={s['snr_1f_db']:5.1f} dB  THD={fmt_thd(s['thd_1f_pct'])}")
            print(f"  {h}f : amp={s['a1_3f']:6.1f}  NB-SNR={s['snr_3f_db']:5.1f} dB  THD={fmt_thd(s['thd_3f_pct'])}")
            print(f"  {h}f/1f ratio = {s['ratio']:.2f}x  |  e2e peak = {s['step_rise_us']} us, settle = {s['step_settle_us']} us")
            if args.src == "reg40-sine" and "pcm_3f" in res:
                pre = 48 if (args.fs12k or args.upd12k) else 24
                m1, p1 = complex_h_of_f(res["pcm_1f"], fs_hz, args.mod_hz, pre, args.phase_8)
                m3, p3 = complex_h_of_f(res["pcm_3f"], fs_hz, args.mod_hz, pre, args.phase_8)
                h3_4500 = abs(complex_dft(res["pcm_3f"], fs_hz, 3.0 * args.mod_hz)) if 3.0 * args.mod_hz < fs_hz * 0.49 else None
                extra = f"  H3({3*args.mod_hz}Hz)={h3_4500:.2f}" if h3_4500 is not None else ""
                print(f"  Complex H(f): 1f={m1:5.1f}@{math.degrees(p1):+6.1f}deg  {h}f={m3:5.1f}@{math.degrees(p3):+6.1f}deg{extra}")
            if args.json:
                with open(args.json, "w") as fp:
                    json.dump(res, fp, indent=2)
        elif args.cmd == "tf":
            fs_hz = 12000.0 if (args.fs12k or args.upd12k) else 6000.0
            pre = 48 if (args.fs12k or args.upd12k) else 24
            freqs = list(range(args.start_hz, args.end_hz + 1, args.step_hz))
            rows = []
            for hz in freqs:
                res = lab.scope(
                    args.freq, "reg40-sine", args.exp, hz, args.dev, 0, args.agc,
                    0xFF, 0x0057, True, args.fs12k, args.upd12k, 0,
                )
                m1, p1 = complex_h_of_f(res["pcm_1f"], fs_hz, hz, pre, 0)
                m3, p3 = complex_h_of_f(res["pcm_3f"], fs_hz, hz, pre, 0)
                rows.append({"hz": hz, "m1": m1, "p1": p1, "m3": m3, "p3": p3, "ratio": res["summary"]["ratio"]})
            u1 = unwrap_rad([r["p1"] for r in rows])
            u3 = unwrap_rad([r["p3"] for r in rows])
            print(f"Complex Modulation H(f) @ {args.freq:.3f} MHz (exp={args.exp}, dev={args.dev}, fs={int(fs_hz)} Hz, upd12k={args.upd12k}, AGC={args.agc})")
            print(f"{'Freq Hz':>8}  {'|H1|':>6} {'|H3|':>6} {'3f/1f':>6}  {'phi1 deg':>9} {'phi3 deg':>9}  {'tau1 us':>8} {'tau3 us':>8}")
            for i, r in enumerate(rows):
                r["u1"], r["u3"] = u1[i], u3[i]
                if i > 0:
                    df_hz = rows[i]["hz"] - rows[i - 1]["hz"]
                    t1 = -(u1[i] - u1[i - 1]) / (2.0 * math.pi * df_hz) * 1e6
                    t3 = -(u3[i] - u3[i - 1]) / (2.0 * math.pi * df_hz) * 1e6
                else:
                    t1 = t3 = float("nan")
                r["tau1_us"], r["tau3_us"] = t1, t3
                t1s = f"{t1:8.1f}" if not math.isnan(t1) else "     ---"
                t3s = f"{t3:8.1f}" if not math.isnan(t3) else "     ---"
                print(f"{r['hz']:8d}  {r['m1']:6.1f} {r['m3']:6.1f} {r['ratio']:5.2f}x  {math.degrees(u1[i]):+9.1f} {math.degrees(u3[i]):+9.1f}  {t1s} {t3s}")
            if args.json:
                with open(args.json, "w") as fp:
                    json.dump(rows, fp, indent=2)
        elif args.cmd == "rxdiag":
            res = lab.rxdiag(args.freq, parse_chip(args.tx_chip), args.reg36)
            print(f"RX Gain & REG_7D Diag @ {args.freq:.3f} MHz (TX=BK{res['summary']['tx_chip']} -> RX=BK{res['summary']['rx_chip']})")
            print(f"{'AGC':>3}  {'0xE9 dBm':>9} {'PA2 rms':>8}  {'0x00 dBm':>9} {'PA2 rms':>8}  {'Delta dB':>9}  {'REG_13':>6}")
            rows = res["rows"]
            for i in range(5):
                a, b = rows[i], rows[i + 5]
                print(f"{a['agc']:3d}  {a['rssi_dbm']:9.1f} {a['pa2_rms']:8.1f}  {b['rssi_dbm']:9.1f} {b['pa2_rms']:8.1f}  {b['rssi_dbm']-a['rssi_dbm']:9.1f}  0x{a['reg13']:04X}")
            if args.json:
                with open(args.json, "w") as fp:
                    json.dump(res, fp, indent=2)
        elif args.cmd == "fingerprint":
            out = {
                "notch_425_449": lab.sweep(425.0, 0.5, 49, tx_chip=1, agc=3),
                "mod_tone1_144": lab.scope(144.200, "tone1", 8, 500, 25, tx_chip=0, agc=3, read_pcm=False),
                "mod_reg40_sine_e8": lab.scope(144.200, "reg40-sine", 8, 500, 32, tx_chip=0, agc=3, read_pcm=True),
                "mod_reg40_sine_e7": lab.scope(144.200, "reg40-sine", 7, 500, 64, tx_chip=0, agc=3, read_pcm=True),
                "mod_reg40_step_e8": lab.scope(144.200, "reg40-step", 8, 500, 32, tx_chip=0, agc=3, read_pcm=True),
                "rxdiag_144": lab.rxdiag(144.200, tx_chip=0),
            }
            print("Hiram Lab v1 Fingerprint complete:")
            print(f"  444MHz notch: min={out['notch_425_449']['summary']['min_dbm']:.1f} dBm @ {out['notch_425_449']['points'][out['notch_425_449']['summary']['min_idx']]['freq_mhz']:.3f} MHz")
            for k in ("mod_tone1_144", "mod_reg40_sine_e8", "mod_reg40_sine_e7", "mod_reg40_step_e8"):
                s = out[k]["summary"]
                t3 = "N/A" if s["thd_3f_pct"] is None else f"{s['thd_3f_pct']:.2f}%"
                print(f"  {k:20s}: 1f={s['a1_1f']:5.1f} 3f={s['a1_3f']:5.1f} ratio={s['ratio']:.2f}x NB-SNR3={s['snr_3f_db']:.1f}dB THD3={t3} peak={s['step_rise_us']}us settle={s['step_settle_us']}us")
            if args.json:
                with open(args.json, "w") as fp:
                    json.dump(out, fp, indent=2)
    finally:
        port.close()


if __name__ == "__main__":
    main()
