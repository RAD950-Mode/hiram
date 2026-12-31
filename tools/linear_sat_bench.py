#!/usr/bin/env python3
"""Two-radio over-the-air pre-release smoke test for Linear Satellite BFO RX.

Catches all four regressions found on v0.9.20 d700768:
  1. Frozen/untuneable BFO (REG_38/39 without tx_on VCO re-latch)
  2. Half-width 6.25 kHz REG_43 IF filter starving the BFO carrier (splatter/spurs)
  3. Speaker AF gain rail clipping (af_gain saturation on noise or signal)
  4. Skipped sat_tick() on linear satellites (dead S-meter: rssi=-127, open=0)

TX radio (local serial): emits a pure unmodulated SubHzTx CW carrier (pa=0, DAC2=0 V,
no external PA bias) and always unkeys in `finally:`.
RX radio (Hiram Web Remote URL + PIN): opens a linear satellite pass (e.g. FO-29),
auto-locates its live SGP4 RX frequency, and verifies trim tracking, SNR, H2, clipping,
and live S-meter telemetry across bw=0 (SSB), bw=1 (NAR), and bw=2 (WID).

Usage:
  python3 tools/linear_sat_bench.py \\
    --tx-port /dev/cu.usbserial-210 \\
    --rx-url https://hiramfirmware.org/remote/<SESSION_ID> \\
    --rx-pin <PIN>
"""
from __future__ import annotations

import argparse
import asyncio
import cmath
import json
import math
import struct
import sys
import time
import urllib.parse
import urllib.request
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS_DIR))
import ferrite_link as fl
from hiram_remote import SimpleWsClient

PHASED_IQ = 0x67


def _fft_rad2(buf: list[complex]) -> list[complex]:
    n = len(buf)
    j = 0
    for i in range(1, n):
        bit = n >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j ^= bit
        if i < j:
            buf[i], buf[j] = buf[j], buf[i]
    length = 2
    while length <= n:
        ang = -2.0 * math.pi / length
        wlen = cmath.rect(1.0, ang)
        half = length >> 1
        for i in range(0, n, length):
            w = 1.0 + 0.0j
            for k in range(half):
                u = buf[i + k]
                v = buf[i + k + half] * w
                buf[i + k] = u + v
                buf[i + k + half] = u - v
                w *= wlen
        length <<= 1
    return buf


def analyze_pcm(samples: list[int], sr: int = 12000) -> dict[str, float | int]:
    """Hann-windowed radix-2 FFT spectrum analyzer (1.46 Hz bin spacing, zero blind spots)."""
    if not samples:
        return {"n": 0, "rms": 0.0, "peak_hz": 0, "amp": 0.0, "snr_db": 0.0, "h2_db": 0.0, "clip_pct": 0.0}
    n_raw = len(samples)
    mean = sum(samples) / n_raw
    xs = [s - mean for s in samples]
    rms = math.sqrt(sum(x * x for x in xs) / n_raw)
    clip_pct = 100.0 * sum(1 for s in samples if abs(s) > 30000) / n_raw
    # Zero-pad to >= 8192 (df <= 1.46 Hz) so no narrow tone can ever fall between bins
    n_fft = 8192
    while n_fft < n_raw:
        n_fft <<= 1
    twopi_n = 2.0 * math.pi / n_raw
    buf = [0j] * n_fft
    win_sum = 0.0
    for i, x in enumerate(xs):
        w = 0.5 - 0.5 * math.cos(twopi_n * i)
        buf[i] = complex(x * w, 0.0)
        win_sum += w
    spec = _fft_rad2(buf)
    scale = 2.0 / max(win_sum, 1.0)
    df = sr / n_fft
    lo_k = max(1, int(300.0 / df))
    hi_k = min(n_fft // 2 - 1, int(3100.0 / df))
    mags = [abs(spec[k]) * scale for k in range(n_fft // 2)]
    best_k = max(range(lo_k, hi_k + 1), key=lambda k: mags[k])
    # Parabolic interpolation around peak bin for sub-Hz frequency accuracy
    if 1 <= best_k < n_fft // 2 - 1:
        y0, y1, y2 = mags[best_k - 1], mags[best_k], mags[best_k + 1]
        denom = (y0 - 2.0 * y1 + y2)
        delta = 0.5 * (y0 - y2) / denom if abs(denom) > 1e-12 else 0.0
        best_f = (best_k + max(-0.5, min(0.5, delta))) * df
    else:
        best_f = best_k * df
    best_a = mags[best_k]
    # Median noise floor across 300..3100 Hz excluding fundamental & harmonics (±120 Hz)
    nf_vals = sorted(
        mags[k]
        for k in range(lo_k, hi_k + 1)
        if all(abs(k * df - h * best_f) > 120.0 for h in (1, 2, 3))
    )
    nf = nf_vals[len(nf_vals) // 2] if nf_vals else 1e-6
    snr_db = 20.0 * math.log10(max(best_a, 1e-6) / max(nf, 1e-6))
    if 2.0 * best_f < sr * 0.45:
        k2 = int(round(2.0 * best_f / df))
        h2_a = max(mags[max(1, k2 - 3) : min(n_fft // 2, k2 + 4)])
        h2_db = 20.0 * math.log10(max(h2_a, 1e-6) / max(best_a, 1e-6))
    else:
        h2_db = -99.0
    return {
        "n": n_raw,
        "rms": round(rms, 1),
        "peak_hz": int(round(best_f)),
        "amp": round(best_a, 1),
        "snr_db": round(snr_db, 1),
        "h2_db": round(h2_db, 1),
        "clip_pct": round(clip_pct, 2),
    }


def parse_remote_url(url: str) -> tuple[str, str]:
    p = urllib.parse.urlparse(url.strip())
    parts = [s for s in p.path.split("/") if s]
    if len(parts) >= 2 and parts[0] == "remote":
        room_id = parts[1]
    elif parts:
        room_id = parts[-1]
    else:
        raise ValueError(f"Could not extract room ID from URL: {url}")
    base = f"{p.scheme}://{p.netloc}"
    return base, room_id


def tx_key(lk: fl.Link, freq_hz: int, pa: int = 0) -> None:
    lk.send(PHASED_IQ, struct.pack("<BIBBBB", 8, int(freq_hz), 0, 0, pa & 0xFF, 1))


def tx_stop(lk: fl.Link) -> None:
    lk.send(PHASED_IQ, bytes([8, 0]))
    time.sleep(0.35)
    end = time.time() + 1.2
    while time.time() < end:
        if not list(lk.answers()):
            time.sleep(0.05)


class RemoteRxClient:
    def __init__(self, ws: SimpleWsClient):
        self.ws = ws
        self.pcm: list[int] = []
        self.recording = False
        self.state: dict = {}
        self.acks: list[dict] = []
        self._task: asyncio.Task | None = None

    async def start(self) -> None:
        self._task = asyncio.create_task(self._reader())

    async def _reader(self) -> None:
        while True:
            msg = await self.ws.recv()
            if msg is None:
                break
            if isinstance(msg, (bytes, bytearray)):
                if len(msg) >= 2 and msg[0] == 0x02 and self.recording:
                    n = (len(msg) - 2) // 2
                    if n > 0:
                        self.pcm.extend(struct.unpack(f"<{n}h", msg[2 : 2 + 2 * n]))
            else:
                try:
                    obj = json.loads(msg)
                except Exception:
                    continue
                t = obj.get("type")
                if t == "state":
                    self.state = obj
                elif t == "ack":
                    self.acks.append(obj)

    async def cmd(self, payload: dict) -> dict | None:
        self.acks.clear()
        await self.ws.send_text(json.dumps({"type": "cmd", **payload}))
        t0 = time.time()
        while time.time() - t0 < 5.0:
            for a in list(self.acks):
                if a.get("cmd") == payload.get("cmd"):
                    return a
            await asyncio.sleep(0.04)
        return None

    async def record(self, dur_s: float) -> list[int]:
        self.pcm = []
        self.recording = True
        want_min = max(1200, int(dur_s * 12000 * 0.55))
        t0 = time.monotonic()
        await asyncio.sleep(dur_s)
        while len(self.pcm) < want_min and (time.monotonic() - t0) < max(dur_s + 2.0, 2.5):
            await asyncio.sleep(0.05)
        self.recording = False
        return list(self.pcm)

    async def close(self) -> None:
        if self._task:
            self._task.cancel()
        await self.ws.close()


async def run_bench(args: argparse.Namespace) -> int:
    base_url, room_id = parse_remote_url(args.rx_url)
    auth_req = urllib.request.Request(
        f"{base_url}/api/remote/{room_id}/auth",
        data=json.dumps({"pin": args.rx_pin}).encode(),
        headers={"Content-Type": "application/json", "User-Agent": "hiram-sat-bench/1.0"},
        method="POST",
    )
    tok = json.loads(urllib.request.urlopen(auth_req, timeout=10).read().decode())["token"]
    ws_base = base_url.replace("https://", "wss://").replace("http://", "ws://")
    ws = await SimpleWsClient.connect(
        f"{ws_base}/api/remote/{room_id}/client?token={tok}",
        headers={"User-Agent": "hiram-sat-bench/1.0"},
    )
    rx = RemoteRxClient(ws)
    await rx.start()

    tx_port = fl.Port(args.tx_port)
    tx_lk = fl.Link(tx_port)
    tx_lk.hello(b"sat_bench_tx")
    failures: list[str] = []

    try:
        for _ in range(40):
            if rx.state:
                break
            await asyncio.sleep(0.1)

        # Open target linear satellite pass on RX radio (handle already-open pass cleanly)
        want_name = args.sat.upper()
        cur_sat = rx.state.get("sat") or {}
        if want_name not in (cur_sat.get("name") or "").upper() or cur_sat.get("open") is None:
            rx.state = {}
            await rx.cmd({"cmd": "switch_mode", "mode": "sat"})
            for _ in range(60):
                s = rx.state.get("sat") or {}
                if s.get("state") == "ready" and s.get("done") == s.get("all") and s.get("pass_list"):
                    break
                await asyncio.sleep(0.25)
            passes = (rx.state.get("sat") or {}).get("pass_list") or []
            sat_idx = next((p["idx"] for p in passes if want_name in (p.get("name") or "").upper()), None)
            if sat_idx is None:
                sat_idx = next((p["idx"] for p in passes if p.get("lin")), None)
            if sat_idx is None:
                print("FAIL: no linear satellite found in pass list")
                return 1
            await rx.cmd({"cmd": "sat_set", "open_pass": sat_idx})

        await rx.cmd({"cmd": "sat_set", "hd": 0})
        await rx.cmd({"cmd": "sat_set", "trim_hz": 0})
        await rx.cmd({"cmd": "audio_enable", "enabled": True})
        await asyncio.sleep(1.0)

        sat = rx.state.get("sat") or {}
        sat_name = sat.get("name") or "?"
        dn_nom_hz = round(float(sat.get("dn_nom") or sat.get("down") or 435.85) * 1e6)
        rssi = sat.get("rssi", -127)
        sq_open = sat.get("open", 0)
        print(f"[RX] Tracking {sat_name} (dn_nom={dn_nom_hz/1e6:.5f} MHz, live rssi={rssi} dBm, open={sq_open})")

        # Check 1: sat_tick() active (S-meter not dead at -127/open=0)
        if sq_open != 1 or rssi <= -125:
            msg = f"S-meter/sat_tick dead on linear sat: rssi={rssi}, open={sq_open}"
            print(f"  FAIL: {msg}")
            failures.append(msg)
        else:
            print(f"  PASS: sat_tick live telemetry (rssi={rssi} dBm, open={sq_open})")

        # Check 2: TX OFF baseline audio headroom (no rail clipping)
        base = analyze_pcm(await rx.record(0.8))
        print(f"[Baseline TX OFF] rms={base['rms']} clip={base['clip_pct']}% peak={base['peak_hz']}Hz")
        if base["clip_pct"] > 0.5:
            msg = f"TX-OFF noise floor clipping: {base['clip_pct']}% > 0.5%"
            print(f"  FAIL: {msg}")
            failures.append(msg)
        else:
            print(f"  PASS: clean noise floor headroom (clip={base['clip_pct']}%)")

        # Auto-locate exact live suppressed-carrier BFO around dn_nom ± 12 kHz (works even below horizon),
        # then place f_tx = f_bfo + 1400 Hz (dead-center in the USB passband, never on an IF image spur).
        print(f"[Scan] Locating live SSB BFO around {dn_nom_hz/1e6:.3f} MHz ±12 kHz...")
        best_coarse = None
        for off_hz in range(-12000, 12001, 1000):
            f_try = dn_nom_hz + off_hz
            tx_key(tx_lk, f_try, pa=args.tx_pa)
            await asyncio.sleep(0.20)
            st = analyze_pcm(await rx.record(0.30))
            tx_stop(tx_lk)
            if st["snr_db"] >= 35.0 and 400 <= st["peak_hz"] <= 2400 and (best_coarse is None or st["snr_db"] > best_coarse[1]):
                best_coarse = (f_try, st["snr_db"], st["peak_hz"])
        if best_coarse is None:
            print("FAIL: could not detect TX carrier in ±12 kHz around dn_nom")
            return 1

        # Measure two points 300 Hz apart to solve exact f_bfo and verify 1:1 RF-to-AF beat slope
        f_a = best_coarse[0]
        tx_key(tx_lk, f_a, pa=args.tx_pa); await asyncio.sleep(0.22); st_a = analyze_pcm(await rx.record(0.38)); tx_stop(tx_lk)
        f_b = f_a + 300
        tx_key(tx_lk, f_b, pa=args.tx_pa); await asyncio.sleep(0.22); st_b = analyze_pcm(await rx.record(0.38)); tx_stop(tx_lk)
        if st_b["snr_db"] < 30.0 or abs(abs(st_b["peak_hz"] - st_a["peak_hz"]) - 300) > 60:
            f_b = f_a - 300
            tx_key(tx_lk, f_b, pa=args.tx_pa); await asyncio.sleep(0.22); st_b = analyze_pcm(await rx.record(0.38)); tx_stop(tx_lk)
        slope_pos = (st_b["peak_hz"] - st_a["peak_hz"]) * (1 if f_b > f_a else -1) > 0
        f_bfo = (f_a - st_a["peak_hz"]) if slope_pos else (f_a + st_a["peak_hz"])
        f_tx = f_bfo + 1400  # Dead-center in USB passband (1400 Hz above suppressed carrier)
        print(f"  Live SSB BFO={f_bfo/1e6:.6f} MHz -> Locked USB TX={f_tx/1e6:.6f} MHz (BFO + 1400 Hz)")

        # Check 3: SSB Voice (hd=0, 0 Hz pitch) vs CW (hd=1, +-700 Hz pitch) exact 700 Hz shift
        await rx.cmd({"cmd": "sat_set", "hd": 0})
        await rx.cmd({"cmd": "sat_set", "trim_hz": 0})
        tx_key(tx_lk, f_tx, pa=args.tx_pa)
        await asyncio.sleep(0.45)
        st_ssb = analyze_pcm(await rx.record(0.50))
        await rx.cmd({"cmd": "sat_set", "hd": 1})
        await asyncio.sleep(0.55)
        st_cw = analyze_pcm(await rx.record(0.50))
        await rx.cmd({"cmd": "sat_set", "hd": 0})
        await asyncio.sleep(0.55)
        st_ssb2 = analyze_pcm(await rx.record(0.50))
        tx_stop(tx_lk)
        await asyncio.sleep(0.40)
        pitch_shift = abs(st_cw["peak_hz"] - st_ssb["peak_hz"])
        back_err = abs(st_ssb2["peak_hz"] - st_ssb["peak_hz"])
        print(
            f"[SSB vs CW Pitch] hd=0 (SSB): {st_ssb['peak_hz']} Hz | "
            f"hd=1 (CW): {st_cw['peak_hz']} Hz (delta={st_cw['peak_hz'] - st_ssb['peak_hz']:+d} Hz) | "
            f"hd=0 back: {st_ssb2['peak_hz']} Hz"
        )
        if not (650 <= pitch_shift <= 750) or back_err > 50:
            msg = f"SSB vs CW BFO pitch delta={pitch_shift} Hz, back_err={back_err} Hz (expected ~700 Hz / <50 Hz)"
            print(f"  FAIL: {msg}")
            failures.append(msg)
        else:
            print(f"  PASS: exact ~700 Hz CW pitch offset (0 Hz in SSB voice mode) and clean return")

        # Sweep all 3 BW modes with a fresh TX key per sweep so each 9-step sweep (~7.5 s)
        # stays well inside the 15 s TX watchdog without mid-capture keepalive glitches.
        bw_modes = [("bw0_SSB_0x2408", 0), ("bw1_NAR_0x1208", 1), ("bw2_WID_0x4808", 2)]
        trims = [0, 100, 200, 300, 400, 500, -200, -400, 0]

        for label, _ in bw_modes:
            print(f"\n=== {label} (TX={f_tx/1e6:.6f} MHz) ===")
            tx_key(tx_lk, f_tx, pa=args.tx_pa)
            await asyncio.sleep(0.45)
            prev_f: int | None = None
            prev_tr: int | None = None
            bad_steps = 0
            for idx_tr, tr in enumerate(trims):
                if idx_tr > 0 and idx_tr % 4 == 0:
                    # Zero-glitch in-place SubHzTx watchdog refresh (`s.last_ms = now`)
                    tx_key(tx_lk, f_tx, pa=args.tx_pa)
                await rx.cmd({"cmd": "sat_set", "trim_hz": tr})
                await asyncio.sleep(0.32)
                st = analyze_pcm(await rx.record(0.45))
                err_str = "   ref"
                step_ok = True
                if prev_f is not None and prev_tr is not None:
                    d_got = abs(st["peak_hz"] - prev_f)
                    d_exp = abs(tr - prev_tr)
                    track_err = d_got - d_exp
                    err_str = f"d={st['peak_hz']-prev_f:+5d}Hz (err={track_err:+4d}Hz)"
                    if abs(track_err) > args.max_track_err_hz:
                        step_ok = False
                if st["snr_db"] < args.min_snr_db or st["h2_db"] > args.max_h2_db or st["clip_pct"] > 0.5:
                    step_ok = False
                flag = "OK" if step_ok else "FAIL"
                if not step_ok:
                    bad_steps += 1
                print(
                    f"  trim={tr:+5d}Hz | peak={st['peak_hz']:4d}Hz {err_str:24s} | "
                    f"snr={st['snr_db']:4.1f}dB H2={st['h2_db']:+5.1f}dB clip={st['clip_pct']:4.1f}% "
                    f"n={st['n']:4d} rms={st['rms']:6.1f} [{flag}]"
                )
                prev_f, prev_tr = int(st["peak_hz"]), tr
            tx_stop(tx_lk)
            await asyncio.sleep(0.45)
            if bad_steps > 0:
                failures.append(f"{label}: {bad_steps}/{len(trims)} steps failed quality/tracking checks")
            # Advance to next BW mode (key '7')
            await rx.cmd({"cmd": "key", "key": "7"})
            await asyncio.sleep(0.35)

        await rx.cmd({"cmd": "sat_set", "trim_hz": 0})
        await rx.cmd({"cmd": "audio_enable", "enabled": False})
    finally:
        try:
            tx_stop(tx_lk)
        except Exception:
            pass
        tx_port.close()
        await rx.close()

    print("\n" + "=" * 60)
    if failures:
        print(f"BENCH FAILED ({len(failures)} issue(s)):")
        for f in failures:
            print(f"  - {f}")
        return 1
    print("BENCH PASSED: all 3 IF filters, 1:1 BFO tracking, SNR, H2, headroom & S-meter verified!")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Two-radio Linear Satellite BFO RX pre-release smoke check")
    ap.add_argument("--tx-port", required=True, help="Local serial port for TX RT-950 Pro (e.g. /dev/cu.usbserial-210)")
    ap.add_argument("--rx-url", required=True, help="Hiram Web Remote URL for RX RT-950 Pro")
    ap.add_argument("--rx-pin", required=True, help="6-digit Web Remote PIN for RX RT-950 Pro")
    ap.add_argument("--sat", default="FO-29", help="Linear satellite name to open (default: FO-29)")
    ap.add_argument("--tx-pa", type=int, default=0, help="SubHzTx DAC2 PA level (default: 0 = 0 V PA, ~-55 dBm)")
    ap.add_argument("--min-snr-db", type=float, default=30.0, help="Minimum CW SNR in dB (default: 30.0)")
    ap.add_argument("--max-h2-db", type=float, default=-20.0, help="Maximum 2nd harmonic distortion in dB (default: -20.0)")
    ap.add_argument("--max-track-err-hz", type=int, default=35, help="Max step tracking error in Hz (default: 35)")
    return asyncio.run(run_bench(ap.parse_args()))


if __name__ == "__main__":
    raise SystemExit(main())
