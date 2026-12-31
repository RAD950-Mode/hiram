#!/usr/bin/env python3
"""Two-radio over-the-air pre-release smoke test for Linear Satellite BFO RX.

Catches regressions across linear-satellite BFO reception:
  1. Frozen/untuneable or wrong-sign BFO (REG_38/39 without tx_on VCO re-latch)
  2. Half-width 6.25 kHz REG_43 IF filter starving the BFO carrier (splatter/spurs)
  3. Speaker AF gain / PA2 rail clipping on noise or signal
  4. Skipped sat_tick() on linear satellites (dead S-meter: rssi=-127, open=0)
  5. Residual 700 Hz CW pitch offset in SSB voice mode (checks signed hd=0 -> hd=1 -> hd=0 shift)

Safety & verification guarantees:
  - Requires exact match on the requested linear satellite pass and fresh telemetry (`dn_nom`).
  - Rejects invalid PA drive (`0..=255` only; `--tx-pa 0` required with `--flea`) and refuses
    to key outside `dn_nom ± 15 kHz` or outside amateur 2m/70cm satellite bands.
  - Tracks every TX frame sequence number, verifies correlated `Status::Ok` replies, and
    confirms observed TX idle (`keyed=-`) via `UI status` after every stop and before exit.
    An unverified final stop raises an explicit OPERATOR ALERT and non-zero exit code.
  - Verifies every remote command ACK, non-empty PCM windows, signed 1:1 trim tracking,
    measurable H2, and filter toast readback on each `key 7` cycle.

Note: Reported `snr_db` is fundamental peak relative to the median FFT bin across 300..3100 Hz.
The CW carrier test verifies relative SSB↔CW pitch delta (`±700 Hz`); absolute SSB voice pitch
and speech linearity are verified separately with modulated Polar EER two-tone/speech captures.

Usage:
  python3 tools/linear_sat_bench.py \\
    --tx-port /dev/cu.usbserial-110 \\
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
PHASED_IQ_ANS = PHASED_IQ | 0x80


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


def analyze_pcm(samples: list[int], sr: int = 12000) -> dict[str, float | int | None]:
    """Hann-windowed radix-2 FFT spectrum analyzer (<=1.46 Hz bin spacing, zero blind spots)."""
    if not samples:
        return {
            "n": 0,
            "rms": 0.0,
            "peak_hz": 0,
            "amp": 0.0,
            "snr_db": 0.0,
            "h2_db": None,
            "clip_pct": 0.0,
            "rail_hits": 0,
        }
    n_raw = len(samples)
    mean = sum(samples) / n_raw
    xs = [s - mean for s in samples]
    rms = math.sqrt(sum(x * x for x in xs) / n_raw)
    clip_pct = 100.0 * sum(1 for s in samples if abs(s) > 30000) / n_raw
    rail_hits = sum(1 for s in samples if s in (-32768, 32752))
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
    if 1 <= best_k < n_fft // 2 - 1:
        y0, y1, y2 = mags[best_k - 1], mags[best_k], mags[best_k + 1]
        denom = y0 - 2.0 * y1 + y2
        delta = 0.5 * (y0 - y2) / denom if abs(denom) > 1e-12 else 0.0
        best_f = (best_k + max(-0.5, min(0.5, delta))) * df
    else:
        best_f = best_k * df
    best_a = mags[best_k]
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
        h2_db: float | None = round(20.0 * math.log10(max(h2_a, 1e-6) / max(best_a, 1e-6)), 1)
    else:
        h2_db = None
    return {
        "n": n_raw,
        "rms": round(rms, 1),
        "peak_hz": int(round(best_f)),
        "amp": round(best_a, 1),
        "snr_db": round(snr_db, 1),
        "h2_db": h2_db,
        "clip_pct": round(clip_pct, 2),
        "rail_hits": rail_hits,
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


def validate_tx_freq(freq_hz: int, dn_nom_hz: int, max_offset_hz: int = 15_000) -> None:
    in_sat_band = (144_000_000 <= freq_hz <= 148_000_000) or (430_000_000 <= freq_hz <= 440_000_000)
    if not in_sat_band:
        raise ValueError(f"Refusing to key outside 2m/70cm amateur satellite bands: {freq_hz/1e6:.6f} MHz")
    if abs(freq_hz - dn_nom_hz) > max_offset_hz:
        raise ValueError(
            f"Refusing to key {freq_hz/1e6:.6f} MHz: outside dn_nom {dn_nom_hz/1e6:.6f} MHz ±{max_offset_hz} Hz"
        )


def validate_tx_pa(pa: int, flea: bool) -> None:
    if not isinstance(pa, int) or isinstance(pa, bool) or not (0 <= pa <= 255):
        raise ValueError(f"Invalid --tx-pa={pa!r}: must be an integer in 0..=255")
    if flea and pa != 0:
        raise ValueError(f"Invalid --tx-pa={pa} with --flea: flea mode requires --tx-pa 0")


class TxController:
    """Validated SubHzTx lifecycle controller with sequence correlation and observed-idle checks."""

    def __init__(self, lk: fl.Link, dn_nom_hz: int, pa: int, flea: bool):
        validate_tx_pa(pa, flea)
        self.lk = lk
        self.dn_nom_hz = dn_nom_hz
        self.pa = pa
        self.flea = flea
        self.pending_seqs: list[int] = []
        self.keyed = False
        self.verified_idle = True

    def key(self, freq_hz: int) -> int:
        validate_tx_freq(int(freq_hz), self.dn_nom_hz)
        flags = 3 if self.flea else 1
        seq = self.lk.send(PHASED_IQ, struct.pack("<BIBBBB", 8, int(freq_hz), 0, 0, self.pa, flags))
        if not isinstance(seq, int):
            raise RuntimeError(f"TX link did not return a frame sequence number: {seq!r}")
        self.pending_seqs.append(seq & 0xFF)
        self.keyed = True
        self.verified_idle = False
        return seq & 0xFF

    def stop_and_verify(self) -> None:
        stop_seq = self.lk.send(PHASED_IQ, bytes([8, 0]))
        if not isinstance(stop_seq, int):
            raise RuntimeError(f"TX stop did not return a frame sequence number: {stop_seq!r}")
        stop_seq &= 0xFF
        want_seqs = list(self.pending_seqs) + [stop_seq]
        got: dict[int, int] = {}
        time.sleep(0.35)
        deadline = time.monotonic() + 2.0
        while True:
            for item in self.lk.answers():
                if len(item) >= 3 and item[0] == PHASED_IQ_ANS:
                    got[item[1] & 0xFF] = item[2]
            if all(s in got for s in want_seqs) or time.monotonic() >= deadline:
                break
            time.sleep(0.05)
        self.pending_seqs.clear()
        missing = [s for s in want_seqs if s not in got]
        bad = {s: got[s] for s in want_seqs if s in got and got[s] != 0}
        if missing or bad:
            raise RuntimeError(
                f"TX stop correlation failed: missing_seqs={missing}, non_ok_status={bad}, seen={got}"
            )
        # Confirm observed idle on the TX radio via LINK-19 UI status (`keyed=-`)
        ui_ok = getattr(self.lk, "ok", None)
        if ui_ok is None:
            raise RuntimeError("TX link missing ok() method; cannot verify observed TX idle state")
        st_raw = ui_ok(fl.UI, bytes([2]))
        st_txt = st_raw.decode("utf-8", "replace").strip() if isinstance(st_raw, (bytes, bytearray)) else str(st_raw)
        if "keyed=-" not in st_txt:
            raise RuntimeError(f"TX radio did not report observed idle (keyed=-): {st_txt!r}")
        self.keyed = False
        self.verified_idle = True


class RemoteRxClient:
    def __init__(self, ws: SimpleWsClient):
        self.ws = ws
        self.pcm: list[int] = []
        self.recording = False
        self.state: dict = {}
        self.state_seq = 0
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
                    self.state_seq += 1
                elif t == "ack":
                    self.acks.append(obj)

    async def cmd(self, payload: dict) -> dict | None:
        self.acks.clear()
        await self.ws.send_text(json.dumps({"type": "cmd", **payload}))
        t0 = time.monotonic()
        while time.monotonic() - t0 < 5.0:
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


async def require_cmd(rx: RemoteRxClient, payload: dict, label: str) -> dict:
    ack = await rx.cmd(payload)
    if not ack or not ack.get("ok"):
        raise RuntimeError(f"RX command failed ({label}): payload={payload!r} ack={ack!r}")
    return ack


def require_samples(samples: list[int], dur_s: float, label: str) -> None:
    min_n = max(1200, int(dur_s * 12000 * 0.45))
    if len(samples) < min_n:
        raise RuntimeError(f"Insufficient PCM samples for {label}: got {len(samples)}, need >= {min_n}")


async def run_bench(args: argparse.Namespace) -> int:
    try:
        validate_tx_pa(args.tx_pa, getattr(args, "flea", False))
    except ValueError as exc:
        print(f"FAIL: {exc}")
        return 1

    base_url, room_id = parse_remote_url(args.rx_url)
    auth_req = urllib.request.Request(
        f"{base_url}/api/remote/{room_id}/auth",
        data=json.dumps({"pin": args.rx_pin}).encode(),
        headers={"Content-Type": "application/json", "User-Agent": "hiram-sat-bench/2.0"},
        method="POST",
    )
    tok = json.loads(urllib.request.urlopen(auth_req, timeout=10).read().decode())["token"]
    ws_base = base_url.replace("https://", "wss://").replace("http://", "ws://")
    ws = await SimpleWsClient.connect(
        f"{ws_base}/api/remote/{room_id}/client?token={tok}",
        headers={"User-Agent": "hiram-sat-bench/2.0"},
    )
    rx = RemoteRxClient(ws)
    await rx.start()

    tx_port = fl.Port(args.tx_port)
    tx_lk = fl.Link(tx_port)
    tx_lk.hello(b"sat_bench_tx")
    failures: list[str] = []
    tx_ctrl: TxController | None = None
    orig_hd: int | None = None
    orig_trim_hz: int | None = None
    bw_presses = 0
    exit_alert = False

    try:
        for _ in range(40):
            if rx.state:
                break
            await asyncio.sleep(0.1)
        if not rx.state:
            print("FAIL: timed out waiting for initial RX state")
            return 1

        # Open EXACT requested linear satellite pass (never silently substitute another satellite)
        want_name = args.sat.strip().upper()
        cur_sat = rx.state.get("sat") or {}
        if want_name != (cur_sat.get("name") or "").strip().upper() or cur_sat.get("open") is None:
            rx.state = {}
            await require_cmd(rx, {"cmd": "switch_mode", "mode": "sat"}, "switch_mode sat")
            for _ in range(60):
                s = rx.state.get("sat") or {}
                if s.get("state") == "ready" and s.get("done") == s.get("all") and s.get("pass_list"):
                    break
                await asyncio.sleep(0.25)
            passes = (rx.state.get("sat") or {}).get("pass_list") or []
            sat_entry = next(
                (p for p in passes if (p.get("name") or "").strip().upper() == want_name and p.get("lin")),
                None,
            )
            if sat_entry is None:
                print(f"FAIL: exact linear satellite {args.sat!r} not found in pass list")
                return 1
            await require_cmd(rx, {"cmd": "sat_set", "open_pass": sat_entry["idx"]}, f"open_pass {args.sat}")

        # Capture original prefs for clean exit restoration
        sat0 = rx.state.get("sat") or {}
        orig_hd = int(sat0["hd"]) if sat0.get("hd") is not None else 0
        orig_trim_hz = int(sat0["trim_hz"]) if sat0.get("trim_hz") is not None else 0

        await require_cmd(rx, {"cmd": "sat_set", "hd": 0}, "set hd=0 (SSB)")
        await require_cmd(rx, {"cmd": "sat_set", "trim_hz": 0}, "set trim_hz=0")
        await require_cmd(rx, {"cmd": "audio_enable", "enabled": True}, "audio_enable True")
        await asyncio.sleep(1.0)

        sat = rx.state.get("sat") or {}
        sat_name = (sat.get("name") or "").strip()
        if sat_name.upper() != want_name or not sat.get("lin", True):
            print(f"FAIL: RX did not confirm linear pass {args.sat!r} (got sat={sat!r})")
            return 1
        dn_nom_raw = sat.get("dn_nom")
        if dn_nom_raw is None:
            print(f"FAIL: missing dn_nom in RX telemetry (refusing fallback): sat={sat!r}")
            return 1
        dn_nom_hz = round(float(dn_nom_raw) * 1e6)
        validate_tx_freq(dn_nom_hz, dn_nom_hz)

        rssi = sat.get("rssi", -127)
        sq_open = sat.get("open", 0)
        print(f"[RX] Tracking {sat_name} (dn_nom={dn_nom_hz/1e6:.5f} MHz, live rssi={rssi} dBm, open={sq_open})")

        # Preflight Check 1: sat_tick() active (abort before keying if dead)
        if sq_open != 1 or rssi <= -125:
            print(f"FAIL: S-meter/sat_tick dead on linear sat: rssi={rssi}, open={sq_open} (aborting before TX)")
            return 1
        print(f"  PASS: sat_tick live telemetry (rssi={rssi} dBm, open={sq_open})")

        # Preflight Check 2: TX OFF baseline audio headroom (abort before keying if empty or clipping)
        base_pcm = await rx.record(0.8)
        require_samples(base_pcm, 0.8, "TX-OFF baseline")
        base = analyze_pcm(base_pcm)
        print(
            f"[Baseline TX OFF] n={base['n']} rms={base['rms']} clip={base['clip_pct']}% "
            f"rail_hits={base['rail_hits']} peak={base['peak_hz']}Hz"
        )
        if base["clip_pct"] > 0.5 or base["rail_hits"] > 0:
            print(f"FAIL: TX-OFF noise floor clipping: >30k={base['clip_pct']}%, rail_hits={base['rail_hits']}")
            return 1
        print(f"  PASS: clean noise floor headroom (clip={base['clip_pct']}%, rail_hits={base['rail_hits']})")

        tx_ctrl = TxController(tx_lk, dn_nom_hz=dn_nom_hz, pa=args.tx_pa, flea=getattr(args, "flea", False))

        # Auto-locate exact live suppressed-carrier BFO around dn_nom ± 12 kHz, verifying 1:1 RF-to-AF slope
        print(f"[Scan] Locating live SSB BFO around {dn_nom_hz/1e6:.3f} MHz ±12 kHz...")
        best_coarse = None
        for off_hz in range(-12000, 12001, 1000):
            f_try = dn_nom_hz + off_hz
            tx_ctrl.key(f_try)
            await asyncio.sleep(0.20)
            pcm = await rx.record(0.30)
            tx_ctrl.stop_and_verify()
            if len(pcm) < 1200:
                continue
            st = analyze_pcm(pcm)
            if st["snr_db"] >= 35.0 and 400 <= st["peak_hz"] <= 2400 and (best_coarse is None or st["snr_db"] > best_coarse[1]):
                best_coarse = (f_try, st["snr_db"], st["peak_hz"])
        if best_coarse is None:
            print("FAIL: could not detect TX carrier in ±12 kHz around dn_nom")
            return 1

        # Measure two points 300 Hz apart and strictly validate 1:1 RF-to-AF slope (rejects 2x low-IF spurs!)
        f_a = best_coarse[0]
        tx_ctrl.key(f_a); await asyncio.sleep(0.22); pcm_a = await rx.record(0.38); tx_ctrl.stop_and_verify()
        require_samples(pcm_a, 0.38, "slope point A")
        st_a = analyze_pcm(pcm_a)
        slope_valid = False
        f_b = f_a + 300
        st_b = st_a
        for df_probe in (300, -300):
            f_b = f_a + df_probe
            tx_ctrl.key(f_b); await asyncio.sleep(0.22); pcm_b = await rx.record(0.38); tx_ctrl.stop_and_verify()
            require_samples(pcm_b, 0.38, f"slope point B ({df_probe:+d}Hz)")
            st_b = analyze_pcm(pcm_b)
            if st_a["snr_db"] >= 30.0 and st_b["snr_db"] >= 30.0 and abs(abs(st_b["peak_hz"] - st_a["peak_hz"]) - 300) <= 60:
                slope_valid = True
                break
        if not slope_valid:
            print(f"FAIL: could not confirm 1:1 RF-to-AF slope (f_a={f_a} -> {st_a['peak_hz']}Hz, f_b={f_b} -> {st_b['peak_hz']}Hz)")
            return 1

        slope_pos = (st_b["peak_hz"] - st_a["peak_hz"]) * (1 if f_b > f_a else -1) > 0
        f_bfo = (f_a - st_a["peak_hz"]) if slope_pos else (f_a + st_a["peak_hz"])
        # Place f_tx = f_bfo + 1400 Hz (USB passband; peak stays ~800..2100 Hz so 2*f <= 4200 Hz < 5400 Hz)
        f_tx = f_bfo + 1400
        validate_tx_freq(f_tx, dn_nom_hz)
        print(f"  Live SSB BFO={f_bfo/1e6:.6f} MHz -> Locked USB TX={f_tx/1e6:.6f} MHz (BFO + 1400 Hz)")

        # Check 3: Signed SSB (hd=0) -> CW (hd=1) -> SSB (hd=0) pitch shift (+700 Hz expected for USB)
        await require_cmd(rx, {"cmd": "sat_set", "hd": 0}, "hd=0 pre-check")
        await require_cmd(rx, {"cmd": "sat_set", "trim_hz": 0}, "trim=0 pre-check")
        tx_ctrl.key(f_tx)
        await asyncio.sleep(0.45)
        pcm_ssb = await rx.record(0.50); require_samples(pcm_ssb, 0.50, "SSB hd=0")
        st_ssb = analyze_pcm(pcm_ssb)
        await require_cmd(rx, {"cmd": "sat_set", "hd": 1}, "set hd=1 (CW)")
        await asyncio.sleep(0.55)
        pcm_cw = await rx.record(0.50); require_samples(pcm_cw, 0.50, "CW hd=1")
        st_cw = analyze_pcm(pcm_cw)
        await require_cmd(rx, {"cmd": "sat_set", "hd": 0}, "restore hd=0 (SSB)")
        await asyncio.sleep(0.55)
        pcm_ssb2 = await rx.record(0.50); require_samples(pcm_ssb2, 0.50, "SSB hd=0 return")
        st_ssb2 = analyze_pcm(pcm_ssb2)
        tx_ctrl.stop_and_verify()
        await asyncio.sleep(0.35)

        signed_shift = int(st_cw["peak_hz"]) - int(st_ssb["peak_hz"])
        back_err = abs(int(st_ssb2["peak_hz"]) - int(st_ssb["peak_hz"]))
        print(
            f"[SSB vs CW Pitch] hd=0 (SSB): {st_ssb['peak_hz']} Hz | "
            f"hd=1 (CW): {st_cw['peak_hz']} Hz (signed delta={signed_shift:+d} Hz, exp +700 Hz) | "
            f"hd=0 back: {st_ssb2['peak_hz']} Hz"
        )
        if not (650 <= signed_shift <= 750) or back_err > 50:
            msg = f"SSB->CW signed BFO shift={signed_shift:+d} Hz, back_err={back_err} Hz (expected +700±50 Hz / <=50 Hz)"
            print(f"  FAIL: {msg}")
            failures.append(msg)
        else:
            print("  PASS: exact signed +700 Hz CW pitch offset and clean return to SSB")

        # Sweep all 3 BW modes with fresh verified TX key/stop per sweep, signed tracking, and toast readback
        bw_modes = [
            ("bw0_SSB_0x2408", "IF Filter: NAR"),
            ("bw1_NAR_0x1208", "IF Filter: WID"),
            ("bw2_WID_0x4808", "IF Filter: SSB"),
        ]
        trims = [0, 100, 200, 300, 400, 500, -200, -400, 0]

        for label, next_filter_toast in bw_modes:
            print(f"\n=== {label} (TX={f_tx/1e6:.6f} MHz) ===")
            tx_ctrl.key(f_tx)
            await asyncio.sleep(0.45)
            prev_f: int | None = None
            prev_tr: int | None = None
            bad_steps = 0
            for idx_tr, tr in enumerate(trims):
                if idx_tr > 0 and idx_tr % 4 == 0:
                    tx_ctrl.key(f_tx)  # Zero-glitch in-place SubHzTx watchdog refresh
                await require_cmd(rx, {"cmd": "sat_set", "trim_hz": tr}, f"{label} trim={tr}")
                await asyncio.sleep(0.32)
                pcm = await rx.record(0.45)
                require_samples(pcm, 0.45, f"{label} trim={tr}")
                st = analyze_pcm(pcm)
                err_str = "   ref"
                step_ok = True
                if prev_f is not None and prev_tr is not None:
                    # Signed tracking for USB (`f_tx > f_bfo`): increasing trim raises BFO -> lowers beat tone
                    d_got = int(st["peak_hz"]) - prev_f
                    d_exp = -(tr - prev_tr)
                    track_err = d_got - d_exp
                    err_str = f"d={d_got:+5d}Hz (exp {d_exp:+5d}, err={track_err:+4d}Hz)"
                    if abs(track_err) > args.max_track_err_hz:
                        step_ok = False
                h2_val = st["h2_db"]
                if (
                    st["snr_db"] < args.min_snr_db
                    or h2_val is None
                    or h2_val > args.max_h2_db
                    or st["clip_pct"] > 0.5
                    or st["rail_hits"] > 0
                ):
                    step_ok = False
                flag = "OK" if step_ok else "FAIL"
                if not step_ok:
                    bad_steps += 1
                h2_s = f"{h2_val:+5.1f}dB" if h2_val is not None else "  N/A "
                print(
                    f"  trim={tr:+5d}Hz | peak={st['peak_hz']:4d}Hz {err_str:34s} | "
                    f"snr={st['snr_db']:4.1f}dB H2={h2_s} clip={st['clip_pct']:4.1f}% "
                    f"rail={st['rail_hits']:2d} n={st['n']:4d} rms={st['rms']:6.1f} [{flag}]"
                )
                prev_f, prev_tr = int(st["peak_hz"]), tr
            tx_ctrl.stop_and_verify()
            await asyncio.sleep(0.40)
            if bad_steps > 0:
                failures.append(f"{label}: {bad_steps}/{len(trims)} steps failed quality/signed-tracking checks")
            # Advance to next BW mode (key '7') and verify BOTH ACK and toast/state readback!
            await require_cmd(rx, {"cmd": "key", "key": "7"}, f"key 7 after {label}")
            bw_presses += 1
            toast_seen = ""
            for _ in range(15):
                await asyncio.sleep(0.10)
                t_val = str(rx.state.get("toast") or "")
                if next_filter_toast in t_val:
                    toast_seen = t_val
                    break
            if not toast_seen:
                msg = f"Filter cycle after {label} did not confirm toast {next_filter_toast!r} (last toast={rx.state.get('toast')!r})"
                print(f"  FAIL: {msg}")
                failures.append(msg)
            else:
                print(f"  PASS: confirmed filter cycle -> {toast_seen}")

    except Exception as exc:
        print(f"FAIL: {exc}")
        failures.append(str(exc))
    finally:
        # Always guarantee TX unkey & verified idle — never swallow an unresolved stop!
        if tx_ctrl is not None and (tx_ctrl.keyed or not tx_ctrl.verified_idle):
            try:
                tx_ctrl.stop_and_verify()
            except Exception as stop_exc:
                exit_alert = True
                print(
                    f"\n*** OPERATOR ALERT: TX RADIO UNKEY UNVERIFIED ({stop_exc}) — "
                    f"VERIFY {args.tx_port} IS UNKEYED IMMEDIATELY! ***",
                    file=sys.stderr,
                )
        # Restore RX state cleanly (filter cycle back to start, original trim/hd, audio off)
        try:
            rem = (3 - (bw_presses % 3)) % 3
            for _ in range(rem):
                await rx.cmd({"cmd": "key", "key": "7"})
                await asyncio.sleep(0.20)
            if orig_trim_hz is not None:
                await rx.cmd({"cmd": "sat_set", "trim_hz": orig_trim_hz})
            if orig_hd is not None:
                await rx.cmd({"cmd": "sat_set", "hd": orig_hd})
            await rx.cmd({"cmd": "audio_enable", "enabled": False})
        except Exception as rest_exc:
            print(f"WARNING: RX restore incomplete: {rest_exc}", file=sys.stderr)
        tx_port.close()
        await rx.close()

    print("\n" + "=" * 60)
    if exit_alert:
        print("BENCH ABORTED: TX UNKEY VERIFICATION FAILED (EXIT 2)")
        return 2
    if failures:
        print(f"BENCH FAILED ({len(failures)} issue(s)):")
        for f in failures:
            print(f"  - {f}")
        return 1
    print("BENCH PASSED: all 3 IF filters, signed 1:1 BFO tracking, SNR, H2, headroom, TX idle & S-meter verified!")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Two-radio Linear Satellite BFO RX pre-release smoke check")
    ap.add_argument("--tx-port", required=True, help="Local serial port for TX RT-950 Pro (e.g. /dev/cu.usbserial-110)")
    ap.add_argument("--rx-url", required=True, help="Hiram Web Remote URL for RX RT-950 Pro")
    ap.add_argument("--rx-pin", required=True, help="6-digit Web Remote PIN for RX RT-950 Pro")
    ap.add_argument("--sat", default="FO-29", help="Exact linear satellite name to open (default: FO-29)")
    ap.add_argument("--tx-pa", type=int, default=0, help="SubHzTx DAC2 PA level 0..=255 (default: 0)")
    ap.add_argument("--flea", action="store_true", help="Use flea-power TX (flags=3, TX antenna switch open, requires --tx-pa 0)")
    ap.add_argument("--min-snr-db", type=float, default=30.0, help="Minimum peak-to-median-bin CW SNR in dB (default: 30.0)")
    ap.add_argument("--max-h2-db", type=float, default=-20.0, help="Maximum 2nd harmonic distortion in dB (default: -20.0)")
    ap.add_argument("--max-track-err-hz", type=int, default=35, help="Max signed step tracking error in Hz (default: 35)")
    return asyncio.run(run_bench(ap.parse_args()))


if __name__ == "__main__":
    raise SystemExit(main())
