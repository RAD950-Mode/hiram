#!/usr/bin/env python3
"""
RT-950 Pro Multi-Radio 160m CW / 630m / HF Phased-Array Desktop App.

Runs a local (or LAN-accessible) real-time SDR phasing console with:
- Multi-radio Ferrite Link control (USB or Bluetooth BLE) & simultaneous HF tuning
- Live Spectrum + Scrolling Waterfall (Single-Radio vs Phased-Array overlay)
- Interactive 360-deg Polar Null / Beam Dial + NCC-2 manual Phase/Gain sliders
- One-click Crystal LO Calibration (coarse + fine SI4732 offset/phase lock)
- Adaptive Auto-Null QRM (MVDR/LMS) & Coherent MRC Combining
- Live Web Audio CW demodulator with selectable 100/250/500/Wide CW audio filter

Usage:
  # Demo / 160m CW + QRM simulator (no radios required):
  python3 tools/phased_app.py --sim --open

  # Live 2-radio USB or Bluetooth BLE array:
  python3 tools/phased_app.py --ports /dev/ttyUSB0 /dev/ttyUSB2 --freq 1.825e6 --rate 1000 --open
  python3 tools/phased_app.py --ports ble:rt950-1 ble:rt950-2 --freq 1.825e6 --rate 500 --open
"""

import argparse
import asyncio
import base64
import glob
import json
import math
import os
import queue
import shutil
import struct
import subprocess
import sys
import threading
import time
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Dict, List, Optional, Tuple

try:
    import numpy as np
except ImportError:
    sys.exit("phased_app.py requires numpy (pip install numpy)")

THIS_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, THIS_DIR)
import phased_rx as pr  # noqa: E402

MSG_PHASED_IQ = 0x67
WHAT_RADIO = 14
C_MPS = 299_792_458.0
GPS_FIX_NAMES = {0: "NO FIX", 2: "2D", 3: "3D", 4: "PHONE"}

# Morse code table for the built-in 160m CW + QRM simulator
MORSE = {
    "A": ".-", "B": "-...", "C": "-.-.", "D": "-..", "E": ".", "F": "..-.",
    "G": "--.", "H": "....", "I": "..", "J": ".---", "K": "-.-", "L": ".-..",
    "M": "--", "N": "-.", "O": "---", "P": ".--.", "Q": "--.-", "R": ".-.",
    "S": "...", "T": "-", "U": "..-", "V": "...-", "W": ".--", "X": "-..-",
    "Y": "-.--", "Z": "--..", "0": "-----", "1": ".----", "2": "..---",
    "3": "...--", "4": "....-", "5": ".....", "6": "-....", "7": "--...",
    "8": "---..", "9": "----.", " ": " ",
}


def make_cw_envelope(text: str, rate_hz: float, wpm: float = 18.0) -> np.ndarray:
    """Generate a smooth raised-cosine Morse envelope at `rate_hz`."""
    dot_s = 1.2 / wpm
    dot_n = max(4, int(round(dot_s * rate_hz)))
    edge = max(2, int(round(0.005 * rate_hz)))
    seq: List[float] = []
    for ch in text.upper():
        code = MORSE.get(ch, "")
        if ch == " ":
            seq.extend([0.0] * (4 * dot_n))
            continue
        for sym in code:
            dur = dot_n if sym == "." else 3 * dot_n
            seq.extend([1.0] * dur)
            seq.extend([0.0] * dot_n)
        seq.extend([0.0] * (2 * dot_n))
    env = np.array(seq, dtype=np.float64)
    if len(env) > edge * 2:
        kern = np.hanning(edge * 2)
        kern /= np.sum(kern)
        env = np.convolve(env, kern, mode="same")
    return env


class HackRfBeacon:
    """Flea-power GPSDO-ready HackRF One CW reference beacon for continuous LO/phase lock."""

    IQ_PATH = "/tmp/phased_beacon_cw.iq8"

    def __init__(self) -> None:
        self.proc: Optional[subprocess.Popen] = None
        self.freq_hz: int = 0
        self.vga_db: int = 0
        self.available: bool = shutil.which("hackrf_transfer") is not None
        self.status: str = "OFF (ready)" if self.available else "hackrf_transfer not found"

    def _ensure_iq_file(self) -> None:
        if not os.path.exists(self.IQ_PATH):
            # Constant DC complex carrier (I=+90, Q=0) -> pure CW at -f with zero loop glitch
            n = 262_144
            buf = np.empty(2 * n, dtype=np.int8)
            buf[0::2] = 90
            buf[1::2] = 0
            buf.tofile(self.IQ_PATH)

    def start(self, freq_hz: int, vga_db: int = 0) -> None:
        self.stop()
        if not self.available:
            self.status = "hackrf_transfer not installed"
            return
        self._ensure_iq_file()
        vga = max(0, min(47, int(vga_db)))
        f_int = max(100_000, int(freq_hz))
        try:
            self.proc = subprocess.Popen(
                [
                    "hackrf_transfer",
                    "-t", self.IQ_PATH,
                    "-f", str(f_int),
                    "-s", "2000000",
                    "-x", str(vga),
                    "-R",
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            self.freq_hz = f_int
            self.vga_db = vga
            self.status = f"TX {f_int/1e6:.6f} MHz (VGA {vga} dB)"
        except Exception as e:
            self.proc = None
            self.status = f"TX error: {e}"

    def stop(self) -> None:
        if self.proc is not None:
            try:
                self.proc.terminate()
                self.proc.wait(timeout=1.5)
            except Exception:
                try:
                    self.proc.kill()
                except Exception:
                    pass
            self.proc = None
        self.status = "OFF (ready)" if self.available else "hackrf_transfer not found"

    @property
    def active(self) -> bool:
        return self.proc is not None and self.proc.poll() is None


def array_positions(
    n_ant: int,
    spacing_m: float,
    layout: str,
    gps_xy: Optional[np.ndarray] = None,
) -> np.ndarray:
    """Return `(N, 2)` antenna (x=East, y=North) coordinates in meters."""
    if layout == "gps" and gps_xy is not None and gps_xy.shape == (n_ant, 2):
        return gps_xy.copy()
    pos = np.zeros((n_ant, 2), dtype=np.float64)
    if layout == "square" and n_ant >= 4:
        if n_ant == 4:
            pos[0] = [0.0, 0.0]
            pos[1] = [spacing_m, 0.0]
            pos[2] = [spacing_m, spacing_m]
            pos[3] = [0.0, spacing_m]
        else:
            r = spacing_m / (2.0 * math.sin(math.pi / n_ant))
            for k in range(n_ant):
                ang = 2.0 * math.pi * k / n_ant
                pos[k] = [r * math.cos(ang), r * math.sin(ang)]
    else:
        for k in range(n_ant):
            pos[k, 0] = k * spacing_m
    return pos


class PhasedEngine:
    """Real-time multi-radio DSP & phasing engine (live Ferrite Link or 160m CW sim)."""

    def __init__(
        self,
        ports: List[str],
        sim: bool = False,
        freq_hz: float = 1.825e6,
        center_hz: int = 1200,
        rate_hz: int = 1000,
        spacing_m: float = 40.0,
        layout: str = "line",
        sim_n: int = 2,
    ):
        if ports:
            self.ports = ports
        elif sim:
            n_s = max(2, min(8, sim_n))
            self.ports = [f"sim:RT950-{i+1}" for i in range(n_s)]
        else:
            self.ports = []
        self.sim = sim or not ports
        self.n_ant = max(2, len(self.ports))

        self.lock = threading.Lock()
        self.running = False
        self.thread: Optional[threading.Thread] = None

        # User-controllable parameters
        self.freq_hz = float(freq_hz)
        self.center_hz = int(center_hz)
        self.rate_hz = int(rate_hz)
        self.spacing_m = float(spacing_m)
        self.layout = layout if layout in ("line", "square", "gps") else "line"
        self.mode = "manual"  # "manual" | "auto_null" | "mvdr_steer" | "mrc" | "bypass"
        self.null_az_deg = 45.0   # Polar target / null azimuth (45° NE = Europe from Chicago)
        self.polar_mode = "beam"  # "null" | "beam"
        self.manual_phase_deg = 0.0  # NCC-2 phase knob (-180..+180)
        self.manual_gain_db = 0.0    # NCC-2 gain balance (-20..+20 dB)
        self.cw_offset_hz = 0.0      # Selected CW signal offset in passband (Hz)
        self.cw_pitch_hz = 700.0     # Audio sidetone pitch (Hz)
        self.cw_bw_hz = 250.0        # CW filter bandwidth (100, 250, 500, 1000)
        self.ref_track = False       # Continuous reference-beacon phase tracking
        self.ref_offset_hz = -250.0  # Reference carrier offset in passband (Hz, well outside CW filter)
        self.beacon_az_deg = 90.0    # Known compass bearing to HackRF reference beacon
        self.beacon_on = False       # Flea-power HackRF reference beacon TX
        self.beacon_vga = 0          # HackRF TX VGA gain (0..47 dB; 0 = flea power)
        self.beacon_dirty = False
        self.rdf_enabled = True      # Live 360-deg RDF / DOA overlay
        self.audio_enabled = False
        self.cal_request = False
        self.gps_request = True
        self.tune_request: Optional[float] = None
        self.restart_stream = False
        self.switch_ports_req: Optional[List[str]] = None

        self.beacon = HackRfBeacon()

        # GPS PNT survey state (running average of lat/lon per radio)
        self._gps_sum_lat = np.zeros(self.n_ant, dtype=np.float64)
        self._gps_sum_lon = np.zeros(self.n_ant, dtype=np.float64)
        self._gps_cnt = np.zeros(self.n_ant, dtype=np.int32)
        self._gps_xy: Optional[np.ndarray] = None
        self._last_gps_poll = 0.0

        # Calibration state (per radio relative to radio 0)
        self.cal_df_hz = np.zeros(self.n_ant, dtype=np.float64)
        self.cal_phase_rad = np.zeros(self.n_ant, dtype=np.float64)
        self.cal_gain = np.ones(self.n_ant, dtype=np.float64)
        self.cal_status = "Uncalibrated"
        self.auto_weights = np.ones(self.n_ant, dtype=np.complex128) / self.n_ant

        # Per-radio telemetry
        self.radio_stats = [
            {
                "port": p,
                "connected": self.sim,
                "packets": 0,
                "drops": 0,
                "rate_hz": float(self.rate_hz),
                "rms": 0.0,
                "df_hz": 0.0,
                "phase_deg": 0.0,
                "gps_fix": "NO FIX",
                "lat": None,
                "lon": None,
                "gps_age_s": None,
                "gps_avg": 0,
                "pnt_fix": "OFF",
                "pnt_sats": 0,
                "agc_fixed": True,
                "clipped": False,
                "clip_count": 0,
                "tx_blank": False,
                "gps_stat": False,
                "batt_pct": 0,
                "flags": 0,
            }
            for p in self.ports
        ]

        # Connected SSE clients
        self.clients: List[queue.Queue] = []
        self.clients_lock = threading.Lock()

        # Audio phase accumulator & slow Radio-0 reference RMS for honest A/B null loudness
        self._audio_phase = 0.0
        self._ref_audio_rms = 0.15
        self._sim_t = 0.0
        self._sim_cw_env = make_cw_envelope("CQ CQ DE W9XYZ W9XYZ K   ", float(self.rate_hz), wpm=18.0)
        self._sim_cw_idx = 0
        self._lo_phase = np.zeros(self.n_ant, dtype=np.float64)
        self._radios = []

    def add_client(self) -> queue.Queue:
        q: queue.Queue = queue.Queue(maxsize=8)
        with self.clients_lock:
            self.clients.append(q)
        return q

    def remove_client(self, q: queue.Queue) -> None:
        with self.clients_lock:
            if q in self.clients:
                self.clients.remove(q)

    def _broadcast(self, payload: dict) -> None:
        raw = f"data: {json.dumps(payload, separators=(',', ':'))}\n\n".encode("utf-8")
        with self.clients_lock:
            dead = []
            for q in self.clients:
                try:
                    q.put_nowait(raw)
                except queue.Full:
                    try:
                        q.get_nowait()
                        q.put_nowait(raw)
                    except Exception:
                        dead.append(q)
            for q in dead:
                self.clients.remove(q)

    def get_state(self) -> dict:
        with self.lock:
            pos = array_positions(self.n_ant, self.spacing_m, self.layout, self._gps_xy)
            # Center coordinates around centroid for clean diagram rendering
            c = np.mean(pos, axis=0)
            rel = pos - c[None, :]
            return {
                "sim": self.sim,
                "freq_hz": self.freq_hz,
                "center_hz": self.center_hz,
                "rate_hz": self.rate_hz,
                "spacing_m": self.spacing_m,
                "layout": self.layout,
                "gps_ready": self._gps_xy is not None,
                "elements_xy": [[round(float(x), 2), round(float(y), 2)] for x, y in rel],
                "mode": self.mode,
                "polar_mode": self.polar_mode,
                "null_az_deg": self.null_az_deg,
                "manual_phase_deg": self.manual_phase_deg,
                "manual_gain_db": self.manual_gain_db,
                "cw_offset_hz": self.cw_offset_hz,
                "cw_pitch_hz": self.cw_pitch_hz,
                "cw_bw_hz": self.cw_bw_hz,
                "ref_track": self.ref_track,
                "ref_offset_hz": self.ref_offset_hz,
                "beacon_az_deg": self.beacon_az_deg,
                "beacon_on": self.beacon_on,
                "beacon_vga": self.beacon_vga,
                "beacon_status": self.beacon.status,
                "beacon_available": self.beacon.available,
                "rdf_enabled": self.rdf_enabled,
                "audio_enabled": self.audio_enabled,
                "cal_status": self.cal_status,
                "ports": list(self.ports),
                "radios": self.radio_stats,
            }

    def update_params(self, data: dict) -> dict:
        with self.lock:
            if "freq_hz" in data:
                f = max(150_000.0, min(30_000_000.0, float(data["freq_hz"])))
                if abs(f - self.freq_hz) > 0.5:
                    self.freq_hz = f
                    self.tune_request = f
                    if self.beacon_on:
                        self.beacon_dirty = True
            if "center_hz" in data:
                c = max(400, min(2800, int(data["center_hz"])))
                if c != self.center_hz:
                    self.center_hz = c
                    self.restart_stream = True
                    if self.beacon_on:
                        self.beacon_dirty = True
            if "rate_hz" in data:
                rv = int(data["rate_hz"])
                r = 1000 if rv >= 1000 else (500 if rv >= 500 else 250)
                if r != self.rate_hz:
                    self.rate_hz = r
                    self._sim_cw_env = make_cw_envelope("CQ CQ DE W9XYZ W9XYZ K   ", float(r), wpm=18.0)
                    self.restart_stream = True
            if "spacing_m" in data:
                self.spacing_m = max(1.0, min(500.0, float(data["spacing_m"])))
            if "layout" in data and data["layout"] in ("line", "square", "gps"):
                self.layout = data["layout"]
            if "mode" in data and data["mode"] in ("manual", "auto_null", "mvdr_steer", "mrc", "bypass"):
                self.mode = data["mode"]
            if "polar_mode" in data and data["polar_mode"] in ("null", "beam"):
                self.polar_mode = data["polar_mode"]
            if "null_az_deg" in data:
                self.null_az_deg = float(data["null_az_deg"]) % 360.0
                # Sync manual phase slider to polar geometry for 2-element array
                lam = C_MPS / max(self.freq_hz, 1.0)
                d_rad = 2.0 * math.pi * (self.spacing_m / lam) * math.sin(math.radians(self.null_az_deg))
                if self.polar_mode == "null":
                    d_rad += math.pi
                deg = ((math.degrees(d_rad) + 180.0) % 360.0) - 180.0
                self.manual_phase_deg = round(deg, 1)
            if "manual_phase_deg" in data:
                self.manual_phase_deg = max(-180.0, min(180.0, float(data["manual_phase_deg"])))
            if "manual_gain_db" in data:
                self.manual_gain_db = max(-20.0, min(20.0, float(data["manual_gain_db"])))
            if "cw_offset_hz" in data:
                self.cw_offset_hz = max(-450.0, min(450.0, float(data["cw_offset_hz"])))
            if "cw_pitch_hz" in data:
                self.cw_pitch_hz = max(350.0, min(1200.0, float(data["cw_pitch_hz"])))
            if "cw_bw_hz" in data:
                self.cw_bw_hz = max(50.0, min(1000.0, float(data["cw_bw_hz"])))
            if "ref_track" in data:
                self.ref_track = bool(data["ref_track"])
            if "ref_offset_hz" in data:
                self.ref_offset_hz = max(-450.0, min(450.0, float(data["ref_offset_hz"])))
                if self.beacon_on:
                    self.beacon_dirty = True
            if "beacon_az_deg" in data:
                self.beacon_az_deg = float(data["beacon_az_deg"]) % 360.0
            if "beacon_vga" in data:
                self.beacon_vga = max(0, min(47, int(data["beacon_vga"])))
                if self.beacon_on:
                    self.beacon_dirty = True
            if "beacon_on" in data:
                want = bool(data["beacon_on"])
                if want != self.beacon_on:
                    self.beacon_on = want
                    self.beacon_dirty = True
                    if want:
                        self.ref_track = True
                        self.cal_request = True
            if "rdf_enabled" in data:
                self.rdf_enabled = bool(data["rdf_enabled"])
            if "ports" in data and isinstance(data["ports"], list):
                cleaned = [str(p).strip() for p in data["ports"] if str(p).strip()]
                if cleaned:
                    self.switch_ports_req = cleaned
                    if any(p.startswith("ble:") for p in cleaned) and self.rate_hz > 250:
                        self.rate_hz = 250
            if "audio_enabled" in data:
                self.audio_enabled = bool(data["audio_enabled"])
            if data.get("action") == "calibrate":
                self.cal_request = True
            if data.get("action") == "poll_gps":
                self.gps_request = True
            if data.get("action") == "reset_gps":
                self._gps_sum_lat[:] = 0.0
                self._gps_sum_lon[:] = 0.0
                self._gps_cnt[:] = 0
                self._gps_xy = None
                for st in self.radio_stats:
                    st["gps_avg"] = 0
                self.gps_request = True
            if data.get("action") == "reset_cal":
                self.cal_df_hz[:] = 0.0
                self.cal_phase_rad[:] = 0.0
                self.cal_gain[:] = 1.0
                self.cal_status = "Calibration reset"
                for st in self.radio_stats:
                    st["df_hz"] = 0.0
                    st["phase_deg"] = 0.0
        return self.get_state()

    def start(self) -> None:
        self.running = True
        self.thread = threading.Thread(target=self._loop, daemon=True)
        self.thread.start()

    def stop(self) -> None:
        self.running = False
        self.beacon.stop()
        if self.thread:
            self.thread.join(timeout=2.0)

    def _open_live_radios(self) -> None:
        import ferrite_link

        self._close_live_radios()
        self._radios = []
        for idx, port in enumerate(self.ports):
            r = ferrite_link.Radio(port)
            r.link.answers()
            r.link.events.clear()
            self._radios.append((port, r))
            with self.lock:
                self.radio_stats[idx]["connected"] = True
        # Atomic subcmd 2 in _start_live_streams() tunes + opens Phased Node + starts DSP in one shot.
        self._start_live_streams()
        time.sleep(0.35)

    def _close_live_radios(self) -> None:
        for _port, r in self._radios:
            try:
                r._ok(MSG_PHASED_IQ, bytes([0]))
            except Exception:
                pass
            try:
                r.close()
            except Exception:
                pass
        self._radios = []

    def _start_live_streams(self) -> None:
        with self.lock:
            f_hz = int(round(self.freq_hz))
            c_hz, r_hz = self.center_hz, self.rate_hz
        # Subcommand 2: atomic binary Phased Node tune + Fixed 1 AGC + speaker mute + open B2/B3 screen!
        pl = struct.pack("<BIHHBB", 2, f_hz, c_hz, r_hz, 1, 1)
        for _port, r in self._radios:
            r.link.events.clear()
            r._ok(MSG_PHASED_IQ, pl)

    def _tune_live_radios(self, freq_hz: float) -> None:
        """Atomically tune all connected Hiram radios into Phased Node USB mode at `freq_hz` (< 50 ms)."""
        with self.lock:
            c_hz, r_hz = self.center_hz, self.rate_hz
        pl = struct.pack("<BIHHBB", 2, int(round(freq_hz)), c_hz, r_hz, 1, 1)
        for _port, r in self._radios:
            try:
                r._ok(MSG_PHASED_IQ, pl)
            except Exception:
                pass
        # Wait briefly if SI4732 SSB patch is loading on first entry
        time.sleep(0.35)

    def _push_node_status(self) -> None:
        """Push Ref-Beacon lock state, LO offset (0.1 Hz), SNR, and BLE RSSI to each radio's B2/B3 screen."""
        if self.sim or not self._radios:
            return
        with self.lock:
            ref_track = self.ref_track or self.beacon_on
            locked = ref_track and ("Locked" in self.cal_status)
            flags = (1 if locked else 0) | (2 if (ref_track and not locked) else 0)
            dfs = self.cal_df_hz.copy()
            # Parse SNR from cal_status if present
            snr = 0
            if "SNR " in self.cal_status:
                try:
                    snr = max(0, min(99, int(round(float(self.cal_status.split("SNR ")[1].split()[0])))))
                except Exception:
                    snr = 0
        for idx, (_port, r) in enumerate(self._radios):
            df_01 = max(-32000, min(32000, int(round(float(dfs[idx]) * 10.0)))) if idx < len(dfs) else 0
            pl = struct.pack("<BBhBB", 3, flags, df_01, snr, 0)
            try:
                r._ok(MSG_PHASED_IQ, pl)
            except Exception:
                pass

    def _poll_gps(self) -> None:
        """Read LINK-66 radio_record (lat/lon/fix/age) from each radio and update averaged local ENU (x, y) meters."""
        self._last_gps_poll = time.monotonic()
        if self.sim:
            # Synthesize Hyde Park, Chicago GPS fixes matching the simulated array + ~0.8 m jitter
            lat0, lon0 = 41.7940, -87.5910
            m_per_lat = 111_132.95
            m_per_lon = 111_319.49 * math.cos(math.radians(lat0))
            with self.lock:
                lay = "square" if self.n_ant >= 4 and self.layout != "line" else "line"
                true_pos = array_positions(self.n_ant, self.spacing_m, lay)
            rng = np.random.default_rng()
            for k in range(self.n_ant):
                jx, jy = rng.normal(0.0, 0.8, 2)
                lat = lat0 + (true_pos[k, 1] + jy) / m_per_lat
                lon = lon0 + (true_pos[k, 0] + jx) / m_per_lon
                self._record_gps(k, 3, lat, lon, 1)
            return

        for idx, (_port, r) in enumerate(self._radios):
            try:
                rec = r.link.read(WHAT_RADIO, 0)
                if len(rec) >= 14:
                    _w, _bs, kind, _snd, lat_i, lon_i, age_s = struct.unpack_from("<BBBBiiH", rec, 0)
                    if lat_i != 0 or lon_i != 0:
                        self._record_gps(idx, kind, lat_i * 1e-7, lon_i * 1e-7, age_s)
                    else:
                        with self.lock:
                            self.radio_stats[idx]["gps_fix"] = GPS_FIX_NAMES.get(kind, "NO FIX")
                            self.radio_stats[idx]["gps_age_s"] = None if age_s == 0xFFFF else int(age_s)
            except Exception:
                pass

    def _record_gps(self, idx: int, kind: int, lat: float, lon: float, age_s: int) -> None:
        with self.lock:
            self.radio_stats[idx]["gps_fix"] = GPS_FIX_NAMES.get(kind, str(kind))
            self.radio_stats[idx]["gps_age_s"] = None if age_s == 0xFFFF else int(age_s)
            if kind in (2, 3, 4) or (lat != 0.0 or lon != 0.0):
                self._gps_sum_lat[idx] += lat
                self._gps_sum_lon[idx] += lon
                self._gps_cnt[idx] += 1
                avg_lat = float(self._gps_sum_lat[idx] / self._gps_cnt[idx])
                avg_lon = float(self._gps_sum_lon[idx] / self._gps_cnt[idx])
                self.radio_stats[idx]["lat"] = round(avg_lat, 7)
                self.radio_stats[idx]["lon"] = round(avg_lon, 7)
                self.radio_stats[idx]["gps_avg"] = int(self._gps_cnt[idx])
                if np.all(self._gps_cnt > 0):
                    lats = self._gps_sum_lat / self._gps_cnt
                    lons = self._gps_sum_lon / self._gps_cnt
                    lat0, lon0 = float(lats[0]), float(lons[0])
                    m_per_lat = 111_132.95
                    m_per_lon = 111_319.49 * math.cos(math.radians(lat0))
                    xy = np.zeros((self.n_ant, 2), dtype=np.float64)
                    for k in range(self.n_ant):
                        xy[k, 0] = (lons[k] - lon0) * m_per_lon
                        xy[k, 1] = (lats[k] - lat0) * m_per_lat
                    self._gps_xy = xy

    def _gen_sim_block(self, n_samp: int) -> np.ndarray:
        """Synthesize realistic 160m CW + strong directional SMPS QRM + drifting SI4732 crystals."""
        with self.lock:
            fs = float(self.rate_hz)
            f_rf = self.freq_hz
            d = self.spacing_m
            ref_off = self.ref_offset_hz
            cw_off = 35.0  # Desired 160m CW station at +35 Hz

        t = self._sim_t + np.arange(n_samp, dtype=np.float64) / fs
        self._sim_t += n_samp / fs

        # Array geometry (line or 2x2 square)
        with self.lock:
            layout = self.layout
            b_az = self.beacon_az_deg
        pos = array_positions(self.n_ant, d, layout)

        a_cw = pr.steering_vector(pos, f_rf, az_deg=45.0)   # Europe (45° NE from Chicago!)
        a_qrm = pr.steering_vector(pos, f_rf, az_deg=145.0) # Strong local SMPS QRM @ 145° SSE
        a_ref = pr.steering_vector(pos, f_rf, az_deg=b_az)  # Local HackRF GPSDO beacon

        # Wrap CW Morse envelope
        env = np.empty(n_samp, dtype=np.float64)
        L = len(self._sim_cw_env)
        for i in range(n_samp):
            env[i] = self._sim_cw_env[(self._sim_cw_idx + i) % L]
        self._sim_cw_idx = (self._sim_cw_idx + n_samp) % L

        rng = np.random.default_rng()
        s_cw = 0.22 * env * np.exp(2j * np.pi * cw_off * t)
        # Broad + tonal SMPS QRM centered near +25 Hz (smothering the CW on a single radio!)
        qrm_mod = 1.0 + 0.35 * np.sin(2.0 * np.pi * 120.0 * t)
        s_qrm = 1.45 * qrm_mod * np.exp(2j * np.pi * 22.0 * t + 1j * rng.normal(0, 0.12, n_samp))
        s_ref = 0.40 * np.exp(2j * np.pi * ref_off * t)

        # Realistic uncalibrated SI4732 crystal offsets (Hz) + slow thermal drift
        true_df = np.array([0.0, 42.3, -28.7, 19.4][: self.n_ant], dtype=np.float64)
        true_phi0 = np.array([0.0, 1.15, -0.82, 2.04][: self.n_ant], dtype=np.float64)

        X = np.zeros((self.n_ant, n_samp), dtype=np.complex128)
        for k in range(self.n_ant):
            noise = 0.08 * (rng.normal(0, 1, n_samp) + 1j * rng.normal(0, 1, n_samp))
            clean = a_cw[k] * s_cw + a_qrm[k] * s_qrm + a_ref[k] * s_ref + noise
            X[k] = clean * np.exp(1j * (2.0 * np.pi * true_df[k] * t + true_phi0[k]))
        return X

    def _calibrate(self, X_raw: np.ndarray, fs: float) -> None:
        """
        2-stage coarse + fine calibration across all radios:
        1. Finds the strongest shared carrier (reference beacon or strong QRM) on Radio 0
           and within +/- 320 Hz on Radio 1..N to cancel uncalibrated SI4732 crystal offsets.
        2. Locks carrier phase & normalizes gain balance so a clean null can be formed immediately.
        """
        n_ant, n_samp = X_raw.shape
        t = np.arange(n_samp, dtype=np.float64) / fs
        with self.lock:
            ref_hint = self.ref_offset_hz
            use_ref = self.ref_track

        if use_ref:
            f0, snr0 = pr._peak_tone(X_raw[0], fs, ref_hint - 40.0, ref_hint + 40.0)
        else:
            f0, snr0 = pr._peak_tone(X_raw[0], fs)

        new_df = np.zeros(n_ant, dtype=np.float64)
        new_phi = np.zeros(n_ant, dtype=np.float64)
        new_gain = np.ones(n_ant, dtype=np.float64)

        lo0 = np.exp(-2j * np.pi * f0 * t)
        b0 = np.mean(X_raw[0] * lo0)
        mag0 = abs(b0) + 1e-12

        for k in range(1, n_ant):
            fk, _ = pr._peak_tone(X_raw[k], fs, f0 - 320.0, f0 + 320.0)
            df = fk - f0
            zk = X_raw[k] * np.exp(-2j * np.pi * df * t)
            bk = np.mean(zk * lo0)
            rel_phi = float(np.angle(bk * np.conj(b0)))
            new_df[k] = df
            new_phi[k] = rel_phi
            new_gain[k] = mag0 / (abs(bk) + 1e-12)

        with self.lock:
            self.cal_df_hz = new_df
            self.cal_phase_rad = new_phi
            self.cal_gain = np.clip(new_gain, 0.1, 10.0)
            self._lo_phase[:] = 0.0
            # Auto-enable continuous carrier phase tracking at the locked carrier f0
            # so Manual (NCC-2) nulls stay rock-solid even with residual SI4732 thermal drift.
            self.ref_offset_hz = round(float(f0), 1)
            self.ref_track = True
            self.cal_status = (
                f"Locked @ {f0:+.1f} Hz (SNR {snr0:.1f} dB) | "
                f"Δf={[round(float(x), 2) for x in new_df[1:]]} Hz"
            )
            for k in range(n_ant):
                self.radio_stats[k]["df_hz"] = round(float(new_df[k]), 3)
                self.radio_stats[k]["phase_deg"] = round(math.degrees(float(new_phi[k])), 1)

    def _compute_weights(self, X_cal: np.ndarray, fs: float) -> Tuple[np.ndarray, float]:
        """Compute complex array weights `w` (output = conj(w) @ X_cal) and polar null depth estimate."""
        n_ant = X_cal.shape[0]
        with self.lock:
            mode = self.mode
            phase_deg = self.manual_phase_deg
            gain_db = self.manual_gain_db
            polar_mode = self.polar_mode
            cw_off = self.cw_offset_hz
            f_rf = self.freq_hz
            d = self.spacing_m
            layout = self.layout
            az = self.null_az_deg
            gxy = self._gps_xy

        pos = array_positions(n_ant, d, layout, gxy)

        if mode == "bypass":
            w = np.zeros(n_ant, dtype=np.complex128)
            w[0] = 1.0
            return w, 0.0

        if mode == "manual":
            w = np.zeros(n_ant, dtype=np.complex128)
            w[0] = 1.0
            g = 10.0 ** (gain_db / 20.0)
            phi = math.radians(phase_deg)
            if n_ant == 2:
                # Note: y = conj(w) @ X -> w[1] = g * exp(-j*phi) gives R0 + g*exp(+j*phi)*R1
                w[1] = g * np.exp(-1j * phi)
            else:
                a = pr.steering_vector(pos, f_rf, az)
                if polar_mode == "null":
                    P = np.eye(n_ant) - np.outer(a, a.conj()) / n_ant
                    w = P @ np.ones(n_ant, dtype=np.complex128)
                else:
                    w = a
            w /= (np.linalg.norm(w) + 1e-12)
            return w, 0.0

        if mode == "mrc":
            _, w = pr.combine_mrc(X_cal)
            return w, 0.0

        # Adaptive MVDR: either "mvdr_steer" (simultaneous Beam toward `az` + Auto-Null QRM!)
        # or "auto_null" (minimum-variance QRM nuller anchored on element 0).
        X_win = X_cal[:, -128:]
        # Notch out the local reference beacon before estimating QRM covariance so MVDR nulls QRM, not the beacon!
        with self.lock:
            ref_on = self.ref_track or self.beacon_on
            ref_off = self.ref_offset_hz
        if ref_on and X_win.shape[1] >= 32:
            n_w = X_win.shape[1]
            freqs = np.fft.fftfreq(n_w, d=1.0 / fs)
            keep = np.abs(freqs - ref_off) > 25.0
            X_cov = np.fft.ifft(np.fft.fft(X_win, axis=1) * keep[None, :], axis=1)
        else:
            X_cov = X_win

        R = (X_cov @ X_cov.conj().T) / max(1, X_cov.shape[1])
        tr = float(np.real(np.trace(R)))
        R_reg = R + (5e-4 * tr / n_ant + 1e-9) * np.eye(n_ant)
        R_inv = np.linalg.inv(R_reg)
        if mode == "mvdr_steer":
            c_vec = pr.steering_vector(pos, f_rf, az)
        else:
            c_vec = np.zeros(n_ant, dtype=np.complex128)
            c_vec[0] = 1.0
        w = (R_inv @ c_vec) / (np.real(c_vec.conj() @ R_inv @ c_vec) + 1e-12)
        w /= (np.linalg.norm(w) + 1e-12)
        self.auto_weights = 0.5 * self.auto_weights + 0.5 * w
        self.auto_weights /= (np.linalg.norm(self.auto_weights) + 1e-12)
        return self.auto_weights, 0.0

    def _demod_cw_audio(self, y_iq: np.ndarray, r0_iq: np.ndarray, fs: float) -> str:
        """Filter around `cw_offset_hz`, mix to `cw_pitch_hz`, upsample to 8 kHz Int16 base64.
        Uses Radio-0's slow-averaged RMS as gain reference so phased nulls are genuinely audible!"""
        with self.lock:
            cw_off = self.cw_offset_hz
            pitch = self.cw_pitch_hz
            bw = self.cw_bw_hz

        n = len(y_iq)
        # Frequency-domain brick-wall CW filter centered at cw_off
        freqs = np.fft.fftfreq(n, d=1.0 / fs)
        mask = np.abs(freqs - cw_off) <= (bw * 0.5)
        filt = np.fft.ifft(np.fft.fft(y_iq) * mask)
        r0_filt = np.fft.ifft(np.fft.fft(r0_iq) * mask)
        r0_rms = float(np.sqrt(np.mean(np.abs(r0_filt) ** 2)) + 1e-6)
        self._ref_audio_rms = 0.90 * self._ref_audio_rms + 0.10 * r0_rms

        # Upsample to 8,000 Hz audio
        out_fs = 8000.0
        n_out = max(1, int(round(n * out_fs / fs)))
        t_in = np.linspace(0.0, 1.0, n, endpoint=False)
        t_out = np.linspace(0.0, 1.0, n_out, endpoint=False)
        re = np.interp(t_out, t_in, filt.real)
        im = np.interp(t_out, t_in, filt.imag)
        z_up = re + 1j * im

        # Shift from cw_off to audio CW pitch (continuous phase across blocks!)
        df_shift = pitch - cw_off
        dphi = 2.0 * math.pi * df_shift / out_fs
        phases = self._audio_phase + dphi * np.arange(n_out, dtype=np.float64)
        self._audio_phase = float((self._audio_phase + dphi * n_out) % (2.0 * math.pi))

        audio = np.real(z_up * np.exp(1j * phases))
        # Reference-locked gain (based on Radio 0, NOT y_iq) so nulls drop volume honestly!
        gain = min(8.0, 0.25 / max(self._ref_audio_rms, 1e-5))
        pcm = np.clip(np.round(audio * gain * 32767.0), -32767, 32767).astype("<i2")
        return base64.b64encode(pcm.tobytes()).decode("ascii")

    def _compute_pattern(self, w: np.ndarray) -> List[float]:
        """Compute 72-point (5-deg step) polar array factor in dB (-35..0 dB)."""
        with self.lock:
            f_rf = self.freq_hz
            d = self.spacing_m
            layout = self.layout
            gxy = self._gps_xy
        pos = array_positions(len(w), d, layout, gxy)
        vals = []
        for deg in range(0, 360, 5):
            a = pr.steering_vector(pos, f_rf, float(deg))
            g = abs(np.vdot(w, a))
            vals.append(g)
        mx = max(vals) + 1e-12
        return [round(max(-35.0, 20.0 * math.log10(v / mx + 1e-12)), 1) for v in vals]

    def _compute_doa(self, X_cal: np.ndarray, fs: float) -> Tuple[List[float], float]:
        """Compute 72-point (5-deg step) Capon MVDR RDF/DOA spectrum (excluding ref beacon)."""
        with self.lock:
            f_rf = self.freq_hz
            d = self.spacing_m
            layout = self.layout
            ref_on = self.ref_track or self.beacon_on
            ref_off = self.ref_offset_hz
            cw_off = self.cw_offset_hz
            cw_bw = self.cw_bw_hz
            gxy = self._gps_xy
        X_win = X_cal[:, -256:]
        n_w = X_win.shape[1]
        if n_w < 32:
            return [-35.0] * 72, 0.0
        # Filter to the CW passband (or full passband minus ref beacon) for clean RDF on target signal
        freqs = np.fft.fftfreq(n_w, d=1.0 / fs)
        mask = np.abs(freqs - cw_off) <= max(60.0, cw_bw * 0.5)
        if ref_on:
            mask &= np.abs(freqs - ref_off) > 25.0
        X_f = np.fft.ifft(np.fft.fft(X_win, axis=1) * mask[None, :], axis=1)
        pos = array_positions(X_f.shape[0], d, layout, gxy)
        angles, p_db = pr.doa_spectrum(X_f, pos, f_rf, step_deg=5.0)
        peak_az = float(angles[int(np.argmax(p_db))])
        return [round(max(-35.0, float(v)), 1) for v in p_db], round(peak_az, 1)

    def _loop(self) -> None:
        if not self.sim:
            try:
                self._open_live_radios()
            except Exception as e:
                with self.lock:
                    self.cal_status = f"Radio connect error: {e}"
                return

        # Rolling 1024-sample history for sharp 1 Hz FFT & calibration
        hist_len = 1024
        X_hist_raw = np.zeros((self.n_ant, hist_len), dtype=np.complex128)
        X_hist_cal = np.zeros((self.n_ant, hist_len), dtype=np.complex128)
        Y_hist = np.zeros(hist_len, dtype=np.complex128)

        # Live packet buffers per radio
        live_bufs: List[List[np.ndarray]] = [[] for _ in range(self.n_ant)]
        prev_seq: List[Optional[int]] = [None] * self.n_ant

        try:
            while self.running:
                with self.lock:
                    fs = float(self.rate_hz)
                    tune_req = self.tune_request
                    self.tune_request = None
                    restart = self.restart_stream
                    self.restart_stream = False
                    do_cal = self.cal_request
                    self.cal_request = False
                    do_gps = self.gps_request or (time.monotonic() - self._last_gps_poll > 6.0)
                    self.gps_request = False
                    want_audio = self.audio_enabled
                    b_dirty = self.beacon_dirty
                    self.beacon_dirty = False
                    b_on = self.beacon_on
                    b_vga = self.beacon_vga
                    b_freq = int(round(self.freq_hz + self.center_hz + self.ref_offset_hz))
                    want_rdf = self.rdf_enabled
                    sw_ports = self.switch_ports_req
                    self.switch_ports_req = None

                if sw_ports is not None:
                    self._close_live_radios()
                    is_sim = len(sw_ports) == 1 and sw_ports[0].lower() == "sim"
                    new_ports = ["sim:RT950-1", "sim:RT950-2", "sim:RT950-3", "sim:RT950-4"] if is_sim else sw_ports
                    n_new = max(2, len(new_ports)) if is_sim else len(new_ports)
                    with self.lock:
                        self.ports = new_ports
                        self.sim = is_sim
                        self.n_ant = max(1, n_new)
                        self.cal_df_hz = np.zeros(self.n_ant, dtype=np.float64)
                        self.cal_phase_rad = np.zeros(self.n_ant, dtype=np.float64)
                        self.cal_gain = np.ones(self.n_ant, dtype=np.float64)
                        self.auto_weights = np.ones(self.n_ant, dtype=np.complex128) / self.n_ant
                        self._lo_phase = np.zeros(self.n_ant, dtype=np.float64)
                        self._gps_sum_lat = np.zeros(self.n_ant, dtype=np.float64)
                        self._gps_sum_lon = np.zeros(self.n_ant, dtype=np.float64)
                        self._gps_cnt = np.zeros(self.n_ant, dtype=np.int32)
                        self._gps_xy = None
                        self.cal_status = "Connecting..." if not is_sim else "Switched to 160m CW Simulator"
                        self.radio_stats = [
                            {
                                "port": p, "connected": is_sim, "packets": 0, "drops": 0,
                                "rate_hz": float(self.rate_hz), "rms": 0.0, "df_hz": 0.0,
                                "phase_deg": 0.0, "gps_fix": "NO FIX", "lat": None, "lon": None,
                                "gps_age_s": None, "gps_avg": 0,
                            }
                            for p in self.ports
                        ]
                    X_hist_raw = np.zeros((self.n_ant, hist_len), dtype=np.complex128)
                    X_hist_cal = np.zeros((self.n_ant, hist_len), dtype=np.complex128)
                    live_bufs = [[] for _ in range(self.n_ant)]
                    prev_seq = [None] * self.n_ant
                    if not is_sim:
                        try:
                            self._open_live_radios()
                            with self.lock:
                                self.cal_status = f"Connected ({', '.join(self.ports)})"
                        except Exception as e:
                            with self.lock:
                                self.cal_status = f"Connect error: {e}"
                    do_gps = True

                if do_gps:
                    self._poll_gps()
                    self._push_node_status()

                if b_dirty:
                    if self.sim:
                        self.beacon.status = f"SIM TX {b_freq/1e6:.6f} MHz (VGA {b_vga} dB)" if b_on else "OFF (sim)"
                    elif b_on:
                        self.beacon.start(b_freq, b_vga)
                    else:
                        self.beacon.stop()

                if not self.sim and tune_req is not None:
                    self._tune_live_radios(tune_req)
                    for _port, r in self._radios:
                        r.link.events.clear()
                    live_bufs = [[] for _ in range(self.n_ant)]
                    prev_seq = [None] * self.n_ant
                    with self.lock:
                        for st in self.radio_stats:
                            st["drops"] = 0
                elif not self.sim and restart:
                    self._start_live_streams()
                    live_bufs = [[] for _ in range(self.n_ant)]
                    prev_seq = [None] * self.n_ant
                    with self.lock:
                        for st in self.radio_stats:
                            st["drops"] = 0

                # Block size ~ 128 ms (128 @ 1000 sps, 64 @ 500 sps, 32 @ 250 sps -> ~8 fps)
                blk_n = 128 if fs >= 1000 else (64 if fs >= 500 else 32)

                if self.sim:
                    t0 = time.monotonic()
                    X_blk = self._gen_sim_block(blk_n)
                    for k in range(self.n_ant):
                        with self.lock:
                            self.radio_stats[k]["packets"] += blk_n // 32
                            self.radio_stats[k]["rate_hz"] = fs
                            self.radio_stats[k]["rms"] = round(float(np.sqrt(np.mean(np.abs(X_blk[k]) ** 2))), 4)
                    # Pace simulator to real time
                    sleep_s = (blk_n / fs) - (time.monotonic() - t0)
                    if sleep_s > 0:
                        time.sleep(sleep_s)
                else:
                    # Drain packets from all live radios until every radio has >= blk_n samples
                    t_wait = time.monotonic() + 1.5
                    while self.running and time.monotonic() < t_wait:
                        for idx, (_port, r) in enumerate(self._radios):
                            r.link.answers()
                            if r.link.events:
                                evs = r.link.events[:]
                                r.link.events.clear()
                                for _cnt, pl in evs:
                                    if len(pl) >= 1 + pr.PACKET_BYTES and pl[0] == MSG_PHASED_IQ:
                                        pkt = pr.IqPacket.decode(pl[1 : 1 + pr.PACKET_BYTES])
                                        live_bufs[idx].append(pkt.iq)
                                        with self.lock:
                                            st = self.radio_stats[idx]
                                            st["packets"] += 1
                                            st["flags"] = pkt.flags
                                            st["pnt_fix"] = pr.PNT_FIX_NAMES.get(pkt.pnt_fix, "OFF")
                                            st["pnt_sats"] = pkt.pnt_sats
                                            st["agc_fixed"] = pkt.agc_fixed
                                            st["clipped"] = pkt.clipped
                                            if pkt.clipped:
                                                st["clip_count"] = st.get("clip_count", 0) + 1
                                            st["tx_blank"] = pkt.tx_blank
                                            st["gps_stat"] = pkt.gps_stat
                                            st["batt_pct"] = pkt.batt_pct
                                            if prev_seq[idx] is not None:
                                                dseq = (pkt.seq - prev_seq[idx]) & 0xFFFF
                                                if dseq > 1:
                                                    st["drops"] += dseq - 1
                                            prev_seq[idx] = pkt.seq
                        if all(sum(len(a) for a in b) >= blk_n for b in live_bufs):
                            break
                        time.sleep(0.003)

                    if not all(sum(len(a) for a in b) >= blk_n for b in live_bufs):
                        continue

                    X_blk = np.zeros((self.n_ant, blk_n), dtype=np.complex128)
                    for idx in range(self.n_ant):
                        cat = np.concatenate(live_bufs[idx])
                        # Keep all radios aligned to the freshest samples (prevent QSY startup lag)
                        if len(cat) > blk_n * 2:
                            cat = cat[-blk_n:]
                        X_blk[idx] = cat[:blk_n]
                        rem = cat[blk_n:]
                        live_bufs[idx] = [rem] if len(rem) else []
                        with self.lock:
                            self.radio_stats[idx]["rms"] = round(float(np.sqrt(np.mean(np.abs(X_blk[idx]) ** 2))), 4)

                # Remove tiny DC bias per block
                X_blk = X_blk - np.mean(X_blk, axis=1, keepdims=True)

                # Push into raw rolling buffer
                X_hist_raw = np.roll(X_hist_raw, -blk_n, axis=1)
                X_hist_raw[:, -blk_n:] = X_blk

                if do_cal:
                    self._calibrate(X_hist_raw, fs)

                # Apply continuous LO frequency + phase + gain calibration to X_blk
                with self.lock:
                    df = self.cal_df_hz.copy()
                    phi0 = self.cal_phase_rad.copy()
                    gain = self.cal_gain.copy()
                    ref_track = self.ref_track
                    ref_off = self.ref_offset_hz

                X_cal = np.empty_like(X_blk)
                idx_t = np.arange(blk_n, dtype=np.float64) / fs
                for k in range(self.n_ant):
                    phases = self._lo_phase[k] + 2.0 * math.pi * df[k] * idx_t + phi0[k]
                    self._lo_phase[k] = float((self._lo_phase[k] + 2.0 * math.pi * df[k] * (blk_n / fs)) % (2.0 * math.pi))
                    X_cal[k] = X_blk[k] * gain[k] * np.exp(-1j * phases)

                # Optional continuous reference-beacon micro-phase lock
                if ref_track:
                    lo = np.exp(-2j * np.pi * ref_off * idx_t)
                    r0 = np.mean(X_cal[0] * lo)
                    for k in range(1, self.n_ant):
                        rk = np.mean(X_cal[k] * lo)
                        err = float(np.angle(rk * np.conj(r0)))
                        with self.lock:
                            self.cal_phase_rad[k] = float((self.cal_phase_rad[k] + 0.15 * err + math.pi) % (2 * math.pi) - math.pi)
                            self.radio_stats[k]["phase_deg"] = round(math.degrees(self.cal_phase_rad[k]), 1)
                    # Restore true compass geometry by re-applying the beacon's known arrival phase a(beacon_az_deg)
                    with self.lock:
                        b_az = self.beacon_az_deg
                        f_rf = self.freq_hz
                        d_sp = self.spacing_m
                        lay = self.layout
                        gxy = self._gps_xy
                    pos = array_positions(self.n_ant, d_sp, lay, gxy)
                    a_ref = pr.steering_vector(pos, f_rf, b_az)
                    for k in range(1, self.n_ant):
                        X_cal[k] *= a_ref[k] / a_ref[0]

                X_hist_cal = np.roll(X_hist_cal, -blk_n, axis=1)
                X_hist_cal[:, -blk_n:] = X_cal

                # Compute beamforming / nulling weights & apply
                w, _ = self._compute_weights(X_hist_cal[:, -512:], fs)
                y_blk = np.conj(w) @ X_cal

                Y_hist = np.roll(Y_hist, -blk_n)
                Y_hist[-blk_n:] = y_blk

                # Compute crisp 512-bin spectrum for UI (rate-adaptive ~0.4-0.5 s window so 250 sps isn't blurred!)
                win_n = 512 if fs >= 1000 else (256 if fs >= 500 else 128)
                n_fft = 512
                win = np.hanning(win_n)
                s0 = np.fft.fftshift(np.fft.fft(X_hist_cal[0, -win_n:] * win, n=n_fft))
                sy = np.fft.fftshift(np.fft.fft(Y_hist[-win_n:] * win, n=n_fft))
                p0_db = 20.0 * np.log10(np.abs(s0) / win_n + 1e-6)
                py_db = 20.0 * np.log10(np.abs(sy) / win_n + 1e-6)
                spec0 = [round(float(v), 1) for v in p0_db]
                specy = [round(float(v), 1) for v in py_db]

                # Measure live QRM suppression (peak power drop vs Radio 0)
                p0_tot = float(np.mean(np.abs(X_hist_cal[0, -256:]) ** 2)) + 1e-12
                py_tot = float(np.mean(np.abs(Y_hist[-256:]) ** 2)) + 1e-12
                delta_db = round(10.0 * math.log10(py_tot / p0_tot), 1)

                # Polar pattern & live 360-deg RDF/DOA spectrum
                pattern = self._compute_pattern(w)
                doa, rdf_peak = self._compute_doa(X_hist_cal, fs) if want_rdf else ([], 0.0)

                # CW audio block (only encode if client requested audio)
                audio_b64 = self._demod_cw_audio(y_blk, X_cal[0], fs) if want_audio else ""

                msg = {
                    "t": round(time.time(), 3),
                    "rate_hz": int(fs),
                    "spec0": spec0,
                    "specy": specy,
                    "delta_db": delta_db,
                    "pattern": pattern,
                    "doa": doa,
                    "rdf_peak_deg": rdf_peak,
                    "audio_b64": audio_b64,
                    "state": self.get_state(),
                }
                self._broadcast(msg)
        finally:
            self.beacon.stop()
            self._close_live_radios()


def scan_available_ports() -> dict:
    """Discover local USB serial ports and nearby RT-950 Pro BLE radios (service FFE0 / walkie-talkie)."""
    usb = sorted(
        set(
            glob.glob("/dev/ttyUSB*")
            + glob.glob("/dev/cu.usbserial*")
            + glob.glob("/dev/cu.usbmodem*")
        )
    )
    ble = []
    bleak_ok = False
    ble_err = ""
    try:
        import bleak

        bleak_ok = True

        async def _discover():
            devs = await bleak.BleakScanner.discover(timeout=4.0, return_adv=True)
            found = []
            for addr, (dev, adv) in sorted(devs.items(), key=lambda kv: kv[1][1].rssi or -120, reverse=True):
                name = dev.name or adv.local_name or ""
                uuids = adv.service_uuids or []
                if (
                    "walkie" in name.lower()
                    or "rt950" in name.lower()
                    or "ferrite" in name.lower()
                    or any("ffe0" in u.lower() for u in uuids)
                ):
                    found.append({
                        "port": f"ble:{addr}",
                        "name": name or "RT-950 Pro",
                        "rssi": adv.rssi,
                    })
            return found

        ble = asyncio.run(_discover())
    except Exception as e:
        ble_err = str(e)
    return {"usb": usb, "ble": ble, "bleak_ok": bleak_ok, "ble_err": ble_err}


def make_handler(engine: PhasedEngine, html_path: str):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass  # Quiet HTTP logs

        def _send_json(self, obj: dict, code: int = 200):
            body = json.dumps(obj).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path == "/" or self.path.startswith("/?"):
                with open(html_path, "rb") as f:
                    body = f.read()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            elif self.path == "/api/state":
                self._send_json(engine.get_state())
            elif self.path == "/api/scan_ports":
                self._send_json(scan_available_ports())
            elif self.path == "/events":
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "keep-alive")
                self.end_headers()
                q = engine.add_client()
                try:
                    while engine.running:
                        try:
                            chunk = q.get(timeout=1.0)
                            self.wfile.write(chunk)
                            self.wfile.flush()
                        except queue.Empty:
                            self.wfile.write(b": keepalive\n\n")
                            self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError):
                    pass
                finally:
                    engine.remove_client(q)
            else:
                self.send_error(404)

        def do_POST(self):
            if self.path == "/api/control":
                n = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(n) if n > 0 else b"{}"
                try:
                    data = json.loads(raw.decode("utf-8"))
                except Exception:
                    return self._send_json({"error": "invalid json"}, 400)
                st = engine.update_params(data)
                return self._send_json(st)
            self.send_error(404)

    return Handler


def main() -> int:
    ap = argparse.ArgumentParser(description="RT-950 Pro 160m CW / HF Phased-Array Desktop App")
    ap.add_argument("--ports", nargs="+", default=[], help="Radio ports (e.g. /dev/ttyUSB0 /dev/ttyUSB2 or ble:...)")
    ap.add_argument("--sim", action="store_true", help="Run built-in 160m CW + SMPS QRM simulator")
    ap.add_argument("--freq", type=float, default=1.825e6, help="Initial RF frequency in Hz (default 1.825 MHz / 160m CW)")
    ap.add_argument("--center", type=int, default=1200, help="DDC audio center frequency in Hz (default 1200)")
    ap.add_argument("--rate", type=int, choices=[250, 500, 1000], default=1000, help="Complex I/Q rate (250 zero-drop BLE / 500 / 1000 USB)")
    ap.add_argument("--spacing", type=float, default=40.0, help="Antenna element spacing in meters (default 40 m)")
    ap.add_argument("--layout", choices=["line", "square"], default="line", help="Array layout: line (2+) or square (4+)")
    ap.add_argument("--sim-n", type=int, default=4, help="Number of simulated radios when --sim is used (default 4)")
    ap.add_argument("--host", default="0.0.0.0", help="Listen host (default 0.0.0.0 for local + LAN)")
    ap.add_argument("--port", type=int, default=8770, help="HTTP port (default 8770)")
    ap.add_argument("--open", action="store_true", help="Open the desktop UI in default browser")
    args = ap.parse_args()

    html_path = os.path.join(THIS_DIR, "phased_ui.html")
    if not os.path.exists(html_path):
        sys.exit(f"Missing UI file: {html_path}")

    engine = PhasedEngine(
        ports=args.ports,
        sim=args.sim or not args.ports,
        freq_hz=args.freq,
        center_hz=args.center,
        rate_hz=args.rate,
        spacing_m=args.spacing,
        layout=args.layout,
        sim_n=args.sim_n,
    )
    engine.start()

    class ReuseHTTPServer(ThreadingHTTPServer):
        allow_reuse_address = True

    srv = ReuseHTTPServer((args.host, args.port), make_handler(engine, html_path))
    url = f"http://127.0.0.1:{args.port}"
    mode_str = "160m CW + QRM SIMULATOR" if engine.sim else f"LIVE ({', '.join(engine.ports)})"
    print(f"=== RT-950 Pro Phased-Array Console [{mode_str}] ===")
    print(f"Open in browser: {url}  (LAN: http://<this-host>:{args.port})")
    if args.open:
        threading.Timer(0.4, lambda: webbrowser.open(url)).start()

    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        print("\nShutting down...")
    finally:
        engine.stop()
        srv.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
